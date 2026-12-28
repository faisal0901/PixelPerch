//! The compositor visual tree for the island.
//!
//! ```text
//! root (ContainerVisual, window-sized)
//! └── island (ContainerVisual, rounded geometric clip)
//!     ├── backdrop (SpriteVisual: host-backdrop blur, or solid colour)
//!     ├── tint     (SpriteVisual: theme tint colour over the blur)
//!     ├── hl_layer (ContainerVisual, pinned to the window like content)
//!     │   └── hl   (SpriteVisual: rounded hover highlight; taskbar)
//!     └── content  (SpriteVisual: D2D drawing surface; with `split_content`
//!                   two children show it, the tabs' row and what is below)
//! └── shoulders (two corner pieces for the hanging notch; see shoulder.rs)
//! ```
//!
//! Size, offset and corner radius are animated by the compositor itself
//! (spring animations), so the app does no per-frame work.

use windows::Foundation::Numerics::{Vector2, Vector3};
use windows::Foundation::{IReference, TimeSpan, TypedEventHandler};
use windows::UI::Color;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    AnimationIterationBehavior, CompositionBatchTypes, CompositionBrush, CompositionDrawingSurface, CompositionPropertySet, CompositionRoundedRectangleGeometry,
    CompositionStretch, Compositor, ContainerVisual, SpriteVisual, Vector2KeyFrameAnimation, Vector3KeyFrameAnimation,
};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::{HSTRING, Interface, Result};

use crate::config::{Backdrop, Rgba, Theme};
use crate::events::WM_APP_ANIM_DONE;
use crate::render::device::RenderDevice;
use crate::render::shoulder::{Edge, Shoulders, body_clip};

/// Spring feel: slightly under-damped, quick.
const SPRING_DAMPING: f32 = 0.82;
const SPRING_PERIOD_100NS: i64 = 450_000; // 45 ms

pub struct IslandVisual {
    _target: DesktopWindowTarget,
    root: ContainerVisual,
    island: ContainerVisual,
    geometry: CompositionRoundedRectangleGeometry,
    backdrop: SpriteVisual,
    tint: SpriteVisual,
    content: SpriteVisual,
    /// The glass highlight under the hovered taskbar icon.
    hl: SpriteVisual,
    hl_geo: CompositionRoundedRectangleGeometry,
    hl_on: bool,
    /// The thin scrollbar over a scrolling tab.
    bar: SpriteVisual,
    bar_geo: CompositionRoundedRectangleGeometry,
    /// Whether the island is drawn (see `set_seen`).
    seen: bool,
    surface: CompositionDrawingSurface,
    /// Equaliser bars shown on the closed island while music plays; animated
    /// by the compositor so the app does no per-frame work.
    bars: ContainerVisual,
    bar_sprites: Vec<SpriteVisual>,
    bars_on: bool,
    /// A colour over the glass that comes and goes (`set_pulse`).
    pulse: Option<SpriteVisual>,
    /// A small drawing that turns on the closed island, how large it is and
    /// which one.
    spinner: Option<(SpriteVisual, f32, u32)>,
    spinner_on: bool,
    hwnd: isize,
    dev_compositor: windows::UI::Composition::Compositor,
    shoulders: Shoulders,
    /// `at`: where the content's corner is in the window. The content stays
    /// there while the island's offset springs.
    anchor: CompositionPropertySet,
    /// The content is drawn from the island's corner (see
    /// `content_from_island`), not the window's.
    content_from_island: bool,
    /// Where the content goes once a shrink has settled (`settle_content`):
    /// it stays put while it fades out.
    content_after: Option<Vector3>,
    /// The next shape goes with its content at once (see
    /// `snap_content_next_shape`).
    snap_content: bool,
    /// The tabs' part of the content and the rest, and where (physical px) one
    /// ends and the other begins (`split_content`).
    halves: Option<(SpriteVisual, SpriteVisual, Cut)>,
    /// Where a carried island would go.
    ghost: Option<(SpriteVisual, CompositionRoundedRectangleGeometry)>,
    /// The island's size as last set.
    shape_size: Vector2,
    /// How long its animations take next to the usual ones.
    pace: f32,
    /// Popups and slides on soft springs (see `soften`).
    soft: bool,
}

/// The tabs' part of the content: so much of its top, left or right.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cut {
    Top(f32),
    Left(f32),
    Right(f32),
}

fn color(c: Rgba) -> Color {
    Color { A: c.3, R: c.0, G: c.1, B: c.2 }
}

/// The closed island's fade when it is hidden, and back.
const SEEN_IN_MS: i64 = 80;
const SEEN_OUT_MS: i64 = 250;
/// The hover highlight's fade in and out.
const HIGHLIGHT_FADE_MS: i64 = 120;
/// A popup's entrance: it grows from this scale while fading in, and leaves
/// shrinking back to it while fading out (ms).
const POP_SCALE: f32 = 0.92;
const POP_IN_MS: i64 = 140;
const POP_OUT_MS: i64 = 120;
/// The same on soft springs: it comes out of its button, a little past its
/// size and back, and goes back there without swinging.
const SOFT_POP_IN: (f32, f32, f32) = (0.35, 0.42, 0.74);
const SOFT_POP_OUT: (f32, f32, f32) = (0.55, 0.3, 1.0);
const SOFT_POP_OUT_MS: i64 = 170;
/// A dock sliding on soft springs: how long it takes (s), how little it swings.
const SOFT_SLIDE: (f32, f32) = (0.5, 0.84);
/// The shortest an animation can be.
const AT_ONCE: TimeSpan = TimeSpan { duration: 10_000 };
/// Another tab's content: how far it slides (DIP), and how long that and its
/// fade take. The slide lands softly, so the end of it is hardly seen.
const ENTER_BY: f32 = 18.0;
const ENTER_MS: i64 = 260;
const ENTER_FADE_MS: i64 = 170;
/// A sliding dock's fade.
const SLIDE_FADE_MS: i64 = 200;

/// Puts a property somewhere at once. Setting it plainly is ignored while a
/// spring still moves it, even after `StopAnimation`: it stays wherever the
/// spring had taken it. An animation that stands still takes over for sure,
/// but a spring started at once after it starts from the plain value: set
/// both.
fn at_once2(c: &Compositor, v: Vector2) -> Result<Vector2KeyFrameAnimation> {
    let a = c.CreateVector2KeyFrameAnimation()?;
    a.InsertKeyFrame(0.0, v)?;
    a.InsertKeyFrame(1.0, v)?;
    a.SetDuration(AT_ONCE)?;
    Ok(a)
}

fn at_once3(c: &Compositor, v: Vector3) -> Result<Vector3KeyFrameAnimation> {
    let a = c.CreateVector3KeyFrameAnimation()?;
    a.InsertKeyFrame(0.0, v)?;
    a.InsertKeyFrame(1.0, v)?;
    a.SetDuration(AT_ONCE)?;
    Ok(a)
}

/// A spring's period, `pace` times the usual.
fn period(pace: f32) -> TimeSpan {
    TimeSpan { duration: (SPRING_PERIOD_100NS as f32 * pace) as i64 }
}

fn spring2(c: &windows::UI::Composition::Compositor, pace: f32, v: Vector2) -> Result<windows::UI::Composition::SpringVector2NaturalMotionAnimation> {
    let a = c.CreateSpringVector2Animation()?;
    a.SetFinalValue(&IReference::from(v))?;
    a.SetDampingRatio(SPRING_DAMPING)?;
    a.SetPeriod(period(pace))?;
    Ok(a)
}

fn spring3(c: &windows::UI::Composition::Compositor, pace: f32, v: Vector3) -> Result<windows::UI::Composition::SpringVector3NaturalMotionAnimation> {
    let a = c.CreateSpringVector3Animation()?;
    a.SetFinalValue(&IReference::from(v))?;
    a.SetDampingRatio(SPRING_DAMPING)?;
    a.SetPeriod(period(pace))?;
    Ok(a)
}

/// A spring that takes `time` seconds for one swing without damping, as
/// `taskbar::motion::Spring` counts it. Windows' "period" is that over 2 pi:
/// given the whole swing, a dock took seconds to come out.
fn spring3_in(c: &windows::UI::Composition::Compositor, time: f32, damping: f32, v: Vector3) -> Result<windows::UI::Composition::SpringVector3NaturalMotionAnimation> {
    let a = c.CreateSpringVector3Animation()?;
    a.SetFinalValue(&IReference::from(v))?;
    a.SetDampingRatio(damping)?;
    a.SetPeriod(TimeSpan { duration: (time / std::f32::consts::TAU * 10_000_000.0) as i64 })?;
    Ok(a)
}

fn fade(c: &windows::UI::Composition::Compositor, pace: f32, to: f32, ms: i64) -> Result<windows::UI::Composition::ScalarKeyFrameAnimation> {
    let a = c.CreateScalarKeyFrameAnimation()?;
    a.InsertKeyFrame(1.0, to)?;
    a.SetDuration(TimeSpan { duration: ((ms as f32 * pace) as i64).max(1) * 10_000 })?;
    Ok(a)
}

impl IslandVisual {
    pub fn new(dev: &RenderDevice, hwnd: HWND) -> Result<Self> {
        Self::build(dev, hwnd, true)
    }

    /// Drawn beneath what Windows itself puts on the window (live previews
    /// of other windows).
    pub fn beneath(dev: &RenderDevice, hwnd: HWND) -> Result<Self> {
        Self::build(dev, hwnd, false)
    }

    fn build(dev: &RenderDevice, hwnd: HWND, topmost: bool) -> Result<Self> {
        let c = &dev.compositor;
        let interop: ICompositorDesktopInterop = c.cast()?;
        let target = unsafe { interop.CreateDesktopWindowTarget(hwnd, topmost)? };

        let root = c.CreateContainerVisual()?;
        root.SetRelativeSizeAdjustment(Vector2 { x: 1.0, y: 1.0 })?;
        target.SetRoot(&root)?;

        let island = c.CreateContainerVisual()?;
        let geometry = c.CreateRoundedRectangleGeometry()?;
        let clip = c.CreateGeometricClipWithGeometry(&geometry)?;
        island.SetClip(&clip)?;
        root.Children()?.InsertAtTop(&island)?;

        let full = Vector2 { x: 1.0, y: 1.0 };
        let backdrop = c.CreateSpriteVisual()?;
        backdrop.SetRelativeSizeAdjustment(full)?;
        let tint = c.CreateSpriteVisual()?;
        tint.SetRelativeSizeAdjustment(full)?;
        let content = c.CreateSpriteVisual()?;
        let hl_layer = c.CreateContainerVisual()?;
        let hl = c.CreateSpriteVisual()?;
        hl.SetOpacity(0.0)?;
        let hl_geo = c.CreateRoundedRectangleGeometry()?;
        hl.SetClip(&c.CreateGeometricClipWithGeometry(&hl_geo)?)?;
        // The clip follows the highlight's (animated) size.
        let follow = c.CreateExpressionAnimationWithExpression(&HSTRING::from("hl.Size"))?;
        follow.SetReferenceParameter(&HSTRING::from("hl"), &hl)?;
        hl_geo.StartAnimation(&HSTRING::from("Size"), &follow)?;
        hl_layer.Children()?.InsertAtTop(&hl)?;
        let kids = island.Children()?;
        kids.InsertAtTop(&backdrop)?;
        kids.InsertAtTop(&tint)?;
        kids.InsertAtTop(&hl_layer)?;
        kids.InsertAtTop(&content)?;
        let bars = c.CreateContainerVisual()?;
        bars.SetIsVisible(false)?;
        kids.InsertAtTop(&bars)?;
        // The scrollbar lies over the content, in the content's frame.
        let bar_layer = c.CreateContainerVisual()?;
        let bar = c.CreateSpriteVisual()?;
        bar.SetOpacity(0.0)?;
        let bar_geo = c.CreateRoundedRectangleGeometry()?;
        bar.SetClip(&c.CreateGeometricClipWithGeometry(&bar_geo)?)?;
        let follow_bar = c.CreateExpressionAnimationWithExpression(&HSTRING::from("bar.Size"))?;
        follow_bar.SetReferenceParameter(&HSTRING::from("bar"), &bar)?;
        bar_geo.StartAnimation(&HSTRING::from("Size"), &follow_bar)?;
        bar_layer.Children()?.InsertAtTop(&bar)?;
        kids.InsertAtTop(&bar_layer)?;

        let surface = dev.create_surface(1.0, 1.0)?;
        let brush = c.CreateSurfaceBrushWithSurface(&surface)?;
        brush.SetStretch(CompositionStretch::None)?;
        brush.SetHorizontalAlignmentRatio(0.0)?;
        brush.SetVerticalAlignmentRatio(0.0)?;
        content.SetBrush(&brush)?;

        // Keep the content where the island is going while the island's
        // offset animates, so the clip reveals/hides it instead of sliding it.
        let shoulders = Shoulders::new(c, &dev.d2d_factory, &root, &island)?;
        let anchor = c.CreatePropertySet()?;
        anchor.InsertVector3(&HSTRING::from("at"), Vector3::default())?;
        let pin = c.CreateExpressionAnimationWithExpression(&HSTRING::from("anchor.at - island.Offset"))?;
        pin.SetReferenceParameter(&HSTRING::from("island"), &island)?;
        pin.SetReferenceParameter(&HSTRING::from("anchor"), &anchor)?;
        content.StartAnimation(&HSTRING::from("Offset"), &pin)?;
        hl_layer.StartAnimation(&HSTRING::from("Offset"), &pin)?;
        bar_layer.StartAnimation(&HSTRING::from("Offset"), &pin)?;

        Ok(Self {
            _target: target,
            root,
            island,
            geometry,
            backdrop,
            tint,
            content,
            hl,
            hl_geo,
            hl_on: false,
            bar,
            bar_geo,
            seen: true,
            surface,
            bars,
            bar_sprites: Vec::new(),
            bars_on: false,
            pulse: None,
            hwnd: hwnd.0 as isize,
            dev_compositor: c.clone(),
            shoulders,
            anchor,
            content_from_island: false,
            content_after: None,
            snap_content: false,
            halves: None,
            ghost: None,
            spinner: None,
            spinner_on: false,
            shape_size: Vector2 { x: 0.0, y: 0.0 },
            pace: 1.0,
            soft: false,
        })
    }

    /// Makes its animations take `pace` times as long (1 is the usual).
    /// The content is drawn from the island's own corner and goes where the
    /// island goes (the notch, whose window has room for every size). Others
    /// draw from the window's corner.
    pub fn content_from_island(&mut self) {
        self.content_from_island = true;
    }

    /// The next `set_shape` moves the content to its new place at once, even
    /// when the shape shrinks. For new content (a popup) drawn for the new
    /// size: waiting for the shrink would show it at the old place first.
    pub fn snap_content_next_shape(&mut self) {
        self.snap_content = true;
    }

    /// A shrink has settled: the content goes where the island now is.
    pub fn settle_content(&mut self) -> Result<()> {
        match self.content_after.take() {
            Some(at) => self.anchor.InsertVector3(&HSTRING::from("at"), at),
            None => Ok(()),
        }
    }

    /// It pops up and slides on soft springs from here on.
    pub fn soften(&mut self) {
        self.soft = true;
    }

    /// The content is no longer cut off where the island ends, and is drawn
    /// from the window's corner: icons may grow out of the glass.
    pub fn free_content(&self) -> Result<()> {
        let offset = HSTRING::from("Offset");
        self.content.StopAnimation(&offset)?;
        self.island.Children()?.Remove(&self.content)?;
        self.content.SetOffset(Vector3::default())?;
        self.content.StartAnimation(&offset, &at_once3(&self.dev_compositor, Vector3::default())?)?;
        self.root.Children()?.InsertAtTop(&self.content)
    }

    /// Puts all of it at `scale` around `origin` (px, from the window's
    /// corner), this much there: for a caller that moves it frame by frame.
    pub fn pose(&self, origin: Vector2, scale: f32, opacity: f32) -> Result<()> {
        self.root.SetCenterPoint(Vector3 { x: origin.x, y: origin.y, z: 0.0 })?;
        self.root.SetScale(Vector3 { x: scale, y: scale, z: 1.0 })?;
        self.root.SetOpacity(opacity)
    }

    pub fn set_pace(&mut self, pace: f32) {
        self.pace = pace.clamp(0.25, 4.0);
    }

    pub fn set_theme(&mut self, t: &Theme) -> Result<()> {
        let c = &self.dev_compositor;
        match t.backdrop {
            // No blur behind (transparency effects off, or Windows 10): show
            // the desktop through a denser tint instead.
            Backdrop::Glass if !super::blur_behind() => {
                let tint: CompositionBrush = c.CreateColorBrushWithColor(color(super::glass_tint(t.tint, t.chosen)))?.cast()?;
                self.backdrop.SetBrush(None::<&CompositionBrush>)?;
                self.tint.SetBrush(&tint)?;
                self.shoulders.set_brushes(&tint, None)?;
            }
            Backdrop::Glass => {
                let back: CompositionBrush = c.CreateHostBackdropBrush()?.cast()?;
                let tint: CompositionBrush = c.CreateColorBrushWithColor(color(t.tint))?.cast()?;
                self.backdrop.SetBrush(&back)?;
                self.tint.SetBrush(&tint)?;
                self.shoulders.set_brushes(&back, Some(&tint))?;
            }
            Backdrop::Solid => {
                let back: CompositionBrush = c.CreateColorBrushWithColor(color(t.tint))?.cast()?;
                self.backdrop.SetBrush(&back)?;
                self.tint.SetBrush(None::<&CompositionBrush>)?;
                self.shoulders.set_brushes(&back, None)?;
            }
        }
        Ok(())
    }

    /// Shows or hides the whole island (fullscreen apps, tray "Pause").
    pub fn set_visible(&self, visible: bool) -> Result<()> {
        self.root.SetIsVisible(visible)
    }

    pub fn is_seen(&self) -> bool {
        self.seen
    }

    /// Fades the whole island out or in; its window stays, so the pointer can
    /// still call it. Without `animate`, at once.
    pub fn set_seen(&mut self, seen: bool, animate: bool) -> Result<()> {
        if seen == self.seen {
            return Ok(());
        }
        self.seen = seen;
        // Coming back is quick: a popup or the open island is on its way.
        let ms = if !animate { 1 } else if seen { SEEN_IN_MS } else { SEEN_OUT_MS };
        self.root.StartAnimation(&HSTRING::from("Opacity"), &fade(&self.dev_compositor, self.pace, if seen { 1.0 } else { 0.0 }, ms)?)
    }

    /// Sets the island's size, its offset inside the window and its corner
    /// radius (all physical pixels). An island that `hang`s from an edge has
    /// square corners on that edge (flush with the screen) and, with
    /// `shoulder` > 0, curved shoulders at both ends of the body there.
    /// With `animate`, the compositor springs to the new values and
    /// `WM_APP_ANIM_DONE` is posted when it settles.
    pub fn set_shape(&mut self, size: Vector2, offset: Vector2, radius: f32, hang: Option<Edge>, shoulder: f32, animate: bool) -> Result<()> {
        let r = Vector2 { x: radius, y: radius };
        let off3 = Vector3 { x: offset.x, y: offset.y, z: 0.0 };
        let (geo_off, geo_size) = body_clip(hang, size, radius, shoulder);
        let sh = if hang.is_some() { shoulder } else { 0.0 };
        self.shoulders.set_size(hang.unwrap_or(Edge::Top), sh)?;
        let snap = std::mem::take(&mut self.snap_content);
        if self.content_from_island {
            let shrinks = animate && !snap && size.x * size.y < self.shape_size.x * self.shape_size.y;
            if shrinks {
                self.content_after = Some(off3);
            } else {
                self.content_after = None;
                self.anchor.InsertVector3(&HSTRING::from("at"), off3)?;
            }
        }
        self.shape_size = size;
        let c = &self.dev_compositor;
        if !animate {
            self.island.SetSize(size)?;
            self.island.SetOffset(off3)?;
            self.geometry.SetSize(geo_size)?;
            self.geometry.SetOffset(geo_off)?;
            self.geometry.SetCornerRadius(r)?;
            self.island.StartAnimation(&HSTRING::from("Size"), &at_once2(c, size)?)?;
            self.island.StartAnimation(&HSTRING::from("Offset"), &at_once3(c, off3)?)?;
            self.geometry.StartAnimation(&HSTRING::from("Size"), &at_once2(c, geo_size)?)?;
            self.geometry.StartAnimation(&HSTRING::from("Offset"), &at_once2(c, geo_off)?)?;
            return self.geometry.StartAnimation(&HSTRING::from("CornerRadius"), &at_once2(c, r)?);
        }

        let batch = c.CreateScopedBatch(CompositionBatchTypes::Animation)?;
        self.island.StartAnimation(&HSTRING::from("Size"), &spring2(c, self.pace, size)?)?;
        self.island.StartAnimation(&HSTRING::from("Offset"), &spring3(c, self.pace, off3)?)?;
        self.geometry.StartAnimation(&HSTRING::from("Size"), &spring2(c, self.pace, geo_size)?)?;
        self.geometry.StartAnimation(&HSTRING::from("Offset"), &spring2(c, self.pace, geo_off)?)?;
        self.geometry.StartAnimation(&HSTRING::from("CornerRadius"), &spring2(c, self.pace, r)?)?;
        batch.End()?;

        let hwnd = self.hwnd;
        batch.Completed(&TypedEventHandler::new(move |_, _| {
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_APP_ANIM_DONE, WPARAM(0), LPARAM(0));
            }
            Ok(())
        }))?;
        Ok(())
    }

    /// Moves the hover highlight to `r` (physical px, window coordinates),
    /// gliding there with the island's spring if it is already showing;
    /// `None` fades it out.
    pub fn set_highlight(&mut self, r: Option<crate::layout::RectF>, radius: f32, col: Rgba) -> Result<()> {
        self.highlight(r, radius, col, true)
    }

    /// As `set_highlight`, but it jumps to its new place at once instead of
    /// gliding: a menu's row keeps up with a pointer run down its lines.
    pub fn set_highlight_now(&mut self, r: Option<crate::layout::RectF>, radius: f32, col: Rgba) -> Result<()> {
        self.highlight(r, radius, col, false)
    }

    /// The highlight under the pointer in the open island: it appears where
    /// the pointer is and never travels. Without `animate` (Windows' own
    /// animation switch is off) it also appears and goes at once.
    pub fn set_hover(&mut self, r: Option<crate::layout::RectF>, radius: f32, col: Rgba, animate: bool) -> Result<()> {
        self.highlight_fading(r, radius, col, false, if animate { HIGHLIGHT_FADE_MS } else { 1 })
    }

    /// Puts the scrollbar's thumb at `r` (physical px, from the content's
    /// corner), or hides it. With `wake` it shows at once and fades out again
    /// a moment later; without, it keeps what it is doing. The compositor
    /// does the fading, so the app has no timer for it.
    pub fn set_scrollbar(&self, r: Option<crate::layout::RectF>, radius: f32, col: Rgba, wake: bool, animate: bool) -> Result<()> {
        let c = &self.dev_compositor;
        let opacity = HSTRING::from("Opacity");
        let Some(r) = r else {
            return self.bar.StartAnimation(&opacity, &fade(c, self.pace, 0.0, if animate { HIGHLIGHT_FADE_MS } else { 1 })?);
        };
        let off = Vector3 { x: r.x, y: r.y, z: 0.0 };
        let size = Vector2 { x: r.w, y: r.h };
        self.bar.SetBrush(&c.CreateColorBrushWithColor(color(col))?)?;
        self.bar_geo.SetCornerRadius(Vector2 { x: radius, y: radius })?;
        self.bar.SetOffset(off)?;
        self.bar.SetSize(size)?;
        self.bar.StartAnimation(&HSTRING::from("Offset"), &at_once3(c, off)?)?;
        self.bar.StartAnimation(&HSTRING::from("Size"), &at_once2(c, size)?)?;
        if wake {
            // Fully there for a while, then gone.
            let ms = if animate { 1300 } else { 600 };
            let a = c.CreateScalarKeyFrameAnimation()?;
            a.InsertKeyFrame(0.0, 1.0)?;
            a.InsertKeyFrame(if animate { 0.7 } else { 0.999 }, 1.0)?;
            a.InsertKeyFrame(1.0, 0.0)?;
            a.SetDuration(TimeSpan { duration: ms * 10_000 })?;
            self.bar.StartAnimation(&opacity, &a)?;
        }
        Ok(())
    }

    fn highlight(&mut self, r: Option<crate::layout::RectF>, radius: f32, col: Rgba, glide: bool) -> Result<()> {
        self.highlight_fading(r, radius, col, glide, HIGHLIGHT_FADE_MS)
    }

    fn highlight_fading(&mut self, r: Option<crate::layout::RectF>, radius: f32, col: Rgba, glide: bool, fade_ms: i64) -> Result<()> {
        let c = &self.dev_compositor;
        let Some(r) = r else {
            if self.hl_on {
                self.hl_on = false;
                self.hl.StartAnimation(&HSTRING::from("Opacity"), &fade(c, self.pace, 0.0, fade_ms)?)?;
            }
            return Ok(());
        };
        self.hl.SetBrush(&c.CreateColorBrushWithColor(color(col))?)?;
        self.hl_geo.SetCornerRadius(Vector2 { x: radius, y: radius })?;
        let off = Vector3 { x: r.x, y: r.y, z: 0.0 };
        let size = Vector2 { x: r.w, y: r.h };
        if self.hl_on && glide {
            self.hl.StartAnimation(&HSTRING::from("Offset"), &spring3(c, self.pace, off)?)?;
            self.hl.StartAnimation(&HSTRING::from("Size"), &spring2(c, self.pace, size)?)?;
        } else {
            self.hl.SetOffset(off)?;
            self.hl.SetSize(size)?;
            self.hl.StartAnimation(&HSTRING::from("Offset"), &at_once3(c, off)?)?;
            self.hl.StartAnimation(&HSTRING::from("Size"), &at_once2(c, size)?)?;
            if !self.hl_on {
                self.hl.StartAnimation(&HSTRING::from("Opacity"), &fade(c, self.pace, 1.0, fade_ms)?)?;
            }
            self.hl_on = true;
        }
        Ok(())
    }

    /// Springs the whole visual to `by` px from its place, fading to
    /// `opacity`. With `notify`, `WM_APP_ANIM_DONE` is posted when it
    /// settles.
    pub fn slide(&self, by: Vector2, opacity: f32, notify: bool) -> Result<()> {
        let c = &self.dev_compositor;
        let to = Vector3 { x: by.x, y: by.y, z: 0.0 };
        let batch = c.CreateScopedBatch(CompositionBatchTypes::Animation)?;
        let spring = if self.soft { spring3_in(c, SOFT_SLIDE.0 * self.pace, SOFT_SLIDE.1, to)? } else { spring3(c, self.pace, to)? };
        self.root.StartAnimation(&HSTRING::from("Offset"), &spring)?;
        self.root.StartAnimation(&HSTRING::from("Opacity"), &fade(c, self.pace, opacity, SLIDE_FADE_MS)?)?;
        batch.End()?;
        if notify {
            let hwnd = self.hwnd;
            batch.Completed(&TypedEventHandler::new(move |_, _| {
                unsafe {
                    let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_APP_ANIM_DONE, WPARAM(0), LPARAM(0));
                }
                Ok(())
            }))?;
        }
        Ok(())
    }

    /// Springs the whole visual in from `origin` (px, from the window's
    /// corner), growing and fading in; with `open` false, shrinks it back
    /// toward `origin` and fades it out.
    pub fn pop(&self, origin: Vector2, open: bool) -> Result<()> {
        let c = &self.dev_compositor;
        self.root.SetCenterPoint(Vector3 { x: origin.x, y: origin.y, z: 0.0 })?;
        if self.soft {
            let at = |s: f32| Vector3 { x: s, y: s, z: 1.0 };
            let (small, time, damping) = if open { SOFT_POP_IN } else { SOFT_POP_OUT };
            if open {
                self.root.SetOpacity(0.0)?;
                self.root.SetScale(at(small))?;
            }
            let to = at(if open { 1.0 } else { small });
            self.root.StartAnimation(&HSTRING::from("Scale"), &spring3_in(c, time * self.pace, damping, to)?)?;
            let (seen, ms) = if open { (1.0, POP_IN_MS) } else { (0.0, SOFT_POP_OUT_MS) };
            return self.root.StartAnimation(&HSTRING::from("Opacity"), &fade(c, self.pace, seen, ms)?);
        }
        let small = Vector3 { x: POP_SCALE, y: POP_SCALE, z: 1.0 };
        if open {
            self.root.SetOpacity(0.0)?;
            self.root.SetScale(small)?;
            self.root.StartAnimation(&HSTRING::from("Scale"), &spring3(c, self.pace, Vector3 { x: 1.0, y: 1.0, z: 1.0 })?)?;
            self.root.StartAnimation(&HSTRING::from("Opacity"), &fade(c, self.pace, 1.0, POP_IN_MS)?)
        } else {
            self.root.StartAnimation(&HSTRING::from("Scale"), &spring3(c, self.pace, small)?)?;
            self.root.StartAnimation(&HSTRING::from("Opacity"), &fade(c, self.pace, 0.0, POP_OUT_MS)?)
        }
    }

    /// Sets the content layer's opacity at once (stops any running fade).
    pub fn set_content_opacity(&self, v: f32) -> Result<()> {
        self.content.StopAnimation(&HSTRING::from("Opacity"))?;
        self.content.SetOpacity(v)
    }

    /// Fades the content layer to `to` over `duration_ms`, after `delay_ms`.
    pub fn fade_content(&self, to: f32, duration_ms: i64, delay_ms: i64) -> Result<()> {
        let a = self.dev_compositor.CreateScalarKeyFrameAnimation()?;
        a.InsertKeyFrame(1.0, to)?;
        a.SetDuration(TimeSpan { duration: duration_ms * 10_000 })?;
        a.SetDelayTime(TimeSpan { duration: delay_ms * 10_000 })?;
        self.content.StartAnimation(&HSTRING::from("Opacity"), &a)
    }

    /// Shows what `draw` draws at `(x, y)`, `side` wide and high (physical px,
    /// island-relative), and turns it (`turn`); `None` hides it. Windows turns
    /// it: no work of ours while an agent is at work. The last number says which
    /// drawing it is: it is made again only for another.
    pub fn set_spinner(&mut self, dev: &RenderDevice, place: Option<(f32, f32, f32, u32)>, turn: bool, draw: impl FnOnce(&CompositionDrawingSurface) -> Result<()>) -> Result<()> {
        const ROUND_MS: i64 = 2400;
        const ANGLE: &str = "RotationAngleInDegrees";
        let Some((x, y, side, which)) = place else {
            if let Some((s, ..)) = self.spinner.as_ref().filter(|_| self.spinner_on) {
                s.StopAnimation(&HSTRING::from(ANGLE))?;
                s.SetIsVisible(false)?;
                self.spinner_on = false;
            }
            return Ok(());
        };
        let c = &self.dev_compositor;
        if self.spinner.as_ref().is_none_or(|s| (s.1, s.2) != (side, which)) {
            if let Some((old, ..)) = self.spinner.take() {
                self.island.Children()?.Remove(&old)?;
                self.spinner_on = false;
            }
            let surface = dev.create_surface(side, side)?;
            draw(&surface)?;
            let s = c.CreateSpriteVisual()?;
            s.SetBrush(&c.CreateSurfaceBrushWithSurface(&surface)?)?;
            s.SetSize(Vector2 { x: side, y: side })?;
            s.SetCenterPoint(Vector3 { x: side / 2.0, y: side / 2.0, z: 0.0 })?;
            self.island.Children()?.InsertAtTop(&s)?;
            self.spinner = Some((s, side, which));
        }
        let Some((s, ..)) = &self.spinner else { return Ok(()) };
        s.SetOffset(Vector3 { x, y, z: 0.0 })?;
        if !self.spinner_on {
            s.SetIsVisible(true)?;
            if turn {
                let a = c.CreateScalarKeyFrameAnimation()?;
                let even = c.CreateLinearEasingFunction()?;
                a.InsertKeyFrame(0.0, 0.0)?;
                a.InsertKeyFrameWithEasingFunction(1.0, 360.0, &even)?;
                a.SetDuration(TimeSpan { duration: ROUND_MS * 10_000 })?;
                a.SetIterationBehavior(AnimationIterationBehavior::Forever)?;
                s.StartAnimation(&HSTRING::from(ANGLE), &a)?;
            }
            self.spinner_on = true;
        }
        Ok(())
    }

    /// Puts the bars that show at these heights (0 to 1). Windows moves them
    /// there until the next ones come, so they are smooth at any rate.
    pub fn bar_levels(&self, levels: [f32; 4]) -> Result<()> {
        const UNTIL_NEXT_MS: i64 = 45;
        const LOWEST: f32 = 0.16;
        if !self.bars_on {
            return Ok(());
        }
        let c = &self.dev_compositor;
        let even = c.CreateLinearEasingFunction()?;
        for (b, l) in self.bar_sprites.iter().zip(levels) {
            let a = c.CreateScalarKeyFrameAnimation()?;
            a.InsertKeyFrameWithEasingFunction(1.0, LOWEST + (1.0 - LOWEST) * l.clamp(0.0, 1.0), &even)?;
            a.SetDuration(TimeSpan { duration: UNTIL_NEXT_MS * 10_000 })?;
            b.StartAnimation(&HSTRING::from("Scale.Y"), &a)?;
        }
        Ok(())
    }

    /// Lets the whole island glow in `col` and dim again, over and over, or
    /// stops that. Without `animate` it only takes on some of the colour.
    pub fn set_pulse(&mut self, col: Option<Rgba>, animate: bool) -> Result<()> {
        const ROUND_MS: i64 = 1600;
        const MOST: f32 = 0.42;
        let opacity = HSTRING::from("Opacity");
        let c = &self.dev_compositor;
        let Some(col) = col else {
            return self.pulse.as_ref().map_or(Ok(()), |p| p.StartAnimation(&opacity, &fade(c, self.pace, 0.0, HIGHLIGHT_FADE_MS)?));
        };
        if self.pulse.is_none() {
            let p = c.CreateSpriteVisual()?;
            p.SetRelativeSizeAdjustment(Vector2 { x: 1.0, y: 1.0 })?;
            p.SetOpacity(0.0)?;
            self.island.Children()?.InsertAbove(&p, &self.tint)?;
            self.pulse = Some(p);
        }
        let Some(p) = &self.pulse else { return Ok(()) };
        p.SetBrush(&c.CreateColorBrushWithColor(color(col))?)?;
        if !animate {
            return p.StartAnimation(&opacity, &fade(c, self.pace, MOST / 2.0, HIGHLIGHT_FADE_MS)?);
        }
        let a = c.CreateScalarKeyFrameAnimation()?;
        a.InsertKeyFrame(0.0, 0.0)?;
        a.InsertKeyFrame(0.5, MOST)?;
        a.InsertKeyFrame(1.0, 0.0)?;
        a.SetDuration(TimeSpan { duration: ROUND_MS * 10_000 })?;
        a.SetIterationBehavior(AnimationIterationBehavior::Forever)?;
        p.StartAnimation(&opacity, &a)
    }

    /// Shows animated equaliser bars at `(x, y)` (physical px, island-relative),
    /// `h` tall, in `color`; `None` hides and stops them.
    pub fn set_bars(&mut self, place: Option<(f32, f32, f32, f32, Rgba)>) -> Result<()> {
        const DURATIONS_MS: [i64; 4] = [820, 640, 960, 720];
        let Some((x, y, h, scale, col)) = place else {
            if self.bars_on {
                for b in &self.bar_sprites {
                    b.StopAnimation(&HSTRING::from("Scale.Y"))?;
                }
                self.bars.SetIsVisible(false)?;
                self.bars_on = false;
            }
            return Ok(());
        };
        let c = &self.dev_compositor;
        while self.bar_sprites.len() < DURATIONS_MS.len() {
            let b = c.CreateSpriteVisual()?;
            self.bars.Children()?.InsertAtTop(&b)?;
            self.bar_sprites.push(b);
        }
        let (w, gap) = (3.0 * scale, 2.5 * scale);
        self.bars.SetOffset(Vector3 { x, y, z: 0.0 })?;
        for (i, b) in self.bar_sprites.iter().enumerate() {
            b.SetBrush(&c.CreateColorBrushWithColor(color(col))?)?;
            b.SetSize(Vector2 { x: w, y: h })?;
            b.SetOffset(Vector3 { x: i as f32 * (w + gap), y: 0.0, z: 0.0 })?;
            b.SetCenterPoint(Vector3 { x: w / 2.0, y: h / 2.0, z: 0.0 })?;
            if !self.bars_on {
                let a = c.CreateScalarKeyFrameAnimation()?;
                a.InsertKeyFrame(0.0, 0.3)?;
                a.InsertKeyFrame(0.5, 1.0)?;
                a.InsertKeyFrame(1.0, 0.3)?;
                a.SetDuration(TimeSpan { duration: DURATIONS_MS[i] * 10_000 })?;
                a.SetIterationBehavior(AnimationIterationBehavior::Forever)?;
                b.StartAnimation(&HSTRING::from("Scale.Y"), &a)?;
            }
        }
        self.bars.SetIsVisible(true)?;
        self.bars_on = true;
        Ok(())
    }

    /// Resizes the content drawing surface (physical pixels) and the visual showing it.
    pub fn resize_content(&mut self, dev: &RenderDevice, w: f32, h: f32) -> Result<()> {
        self.surface = dev.create_surface(w, h)?;
        let brush = self.dev_compositor.CreateSurfaceBrushWithSurface(&self.surface)?;
        brush.SetStretch(CompositionStretch::None)?;
        brush.SetHorizontalAlignmentRatio(0.0)?;
        brush.SetVerticalAlignmentRatio(0.0)?;
        self.content.SetSize(Vector2 { x: w, y: h })?;
        let Some((above, below, at)) = &self.halves else { return self.content.SetBrush(&brush) };
        // Both show the same drawing, each its own part: nothing is drawn twice.
        let c = &self.dev_compositor;
        // What each leaves out at the left, top, right and bottom.
        let (tabs, rest) = match *at {
            Cut::Top(at) => ([0.0, 0.0, 0.0, h - at], [0.0, at, 0.0, 0.0]),
            Cut::Left(at) => ([0.0, 0.0, w - at, 0.0], [at, 0.0, 0.0, 0.0]),
            Cut::Right(at) => ([w - at, 0.0, 0.0, 0.0], [0.0, 0.0, at, 0.0]),
        };
        for (half, [left, top, right, bottom]) in [(above, tabs), (below, rest)] {
            half.SetBrush(&brush)?;
            half.SetSize(Vector2 { x: w, y: h })?;
            half.SetClip(&c.CreateInsetClipWithInsets(left, top, right, bottom)?)?;
        }
        Ok(())
    }

    /// From the next `resize_content` on, what is beyond the tabs' part `at` can
    /// come in by itself (`enter`), while the tabs stay.
    pub fn split_content(&mut self, at: Cut) -> Result<()> {
        if let Some(halves) = &mut self.halves {
            halves.2 = at;
            return Ok(());
        }
        let c = &self.dev_compositor;
        let (above, below) = (c.CreateSpriteVisual()?, c.CreateSpriteVisual()?);
        let kids = self.content.Children()?;
        kids.InsertAtTop(&above)?;
        kids.InsertAtTop(&below)?;
        self.halves = Some((above, below, at));
        Ok(())
    }

    /// What was just drawn below the tabs slides in from the side (`from`: 1
    /// the right, -1 the left) and fades in. Windows moves it: at the
    /// display's own rate, and with no work of ours.
    pub fn enter(&self, from: f32, scale: f32) -> Result<()> {
        let Some((_, below, cut)) = &self.halves else { return Ok(()) };
        let c = &self.dev_compositor;
        // The way the tabs go: beside a column of them, up and down.
        let by = from * ENTER_BY * scale;
        let start = if matches!(cut, Cut::Top(_)) { Vector3 { x: by, y: 0.0, z: 0.0 } } else { Vector3 { x: 0.0, y: by, z: 0.0 } };
        let soft = c.CreateCubicBezierEasingFunction(Vector2 { x: 0.1, y: 0.9 }, Vector2 { x: 0.2, y: 1.0 })?;
        let slide = c.CreateVector3KeyFrameAnimation()?;
        slide.InsertKeyFrame(0.0, start)?;
        slide.InsertKeyFrameWithEasingFunction(1.0, Vector3::default(), &soft)?;
        slide.SetDuration(TimeSpan { duration: ENTER_MS * 10_000 })?;
        below.StartAnimation(&HSTRING::from("Offset"), &slide)?;
        let show = c.CreateScalarKeyFrameAnimation()?;
        show.InsertKeyFrame(0.0, 0.0)?;
        show.InsertKeyFrame(1.0, 1.0)?;
        show.SetDuration(TimeSpan { duration: ENTER_FADE_MS * 10_000 })?;
        below.StartAnimation(&HSTRING::from("Opacity"), &show)
    }

    /// Marks the place at `r` (physical px in the window) where a carried island
    /// would go; it glides from one to the next. `None` takes the mark away.
    pub fn set_ghost(&mut self, r: Option<crate::layout::RectF>, radius: f32, col: Rgba) -> Result<()> {
        let Some(r) = r else {
            if let Some((g, _)) = self.ghost.take() {
                self.root.Children()?.Remove(&g)?;
            }
            return Ok(());
        };
        let c = &self.dev_compositor;
        let (off, size) = (Vector3 { x: r.x, y: r.y, z: 0.0 }, Vector2 { x: r.w, y: r.h });
        if let Some((g, geo)) = &self.ghost {
            geo.SetCornerRadius(Vector2 { x: radius, y: radius })?;
            g.StartAnimation(&HSTRING::from("Offset"), &spring3(c, self.pace, off)?)?;
            return g.StartAnimation(&HSTRING::from("Size"), &spring2(c, self.pace, size)?);
        }
        let (g, geo) = (c.CreateSpriteVisual()?, c.CreateRoundedRectangleGeometry()?);
        g.SetBrush(&c.CreateColorBrushWithColor(color(col))?)?;
        g.SetClip(&c.CreateGeometricClipWithGeometry(&geo)?)?;
        geo.SetCornerRadius(Vector2 { x: radius, y: radius })?;
        let follow = c.CreateExpressionAnimationWithExpression(&HSTRING::from("ghost.Size"))?;
        follow.SetReferenceParameter(&HSTRING::from("ghost"), &g)?;
        geo.StartAnimation(&HSTRING::from("Size"), &follow)?;
        g.SetOffset(off)?;
        g.SetSize(size)?;
        self.root.Children()?.InsertAtBottom(&g)?;
        self.ghost = Some((g, geo));
        Ok(())
    }

    pub fn content_surface(&self) -> &CompositionDrawingSurface {
        &self.surface
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{RectF, RectI};
    use std::time::{Duration, Instant};
    use windows::Win32::UI::WindowsAndMessaging::*;
    use windows::core::w;

    const W: i32 = 420;
    const H: i32 = 60;

    /// Lets the compositor work for `ms`.
    fn wait(ms: u64) {
        let end = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < end {
            unsafe {
                let mut m = MSG::default();
                while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&m);
                }
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// The box around everything red in the window.
    fn red(at: RectI) -> Option<(i32, i32, i32, i32)> {
        let shot = crate::tools::capture::grab(at).unwrap();
        let mut b: Option<(i32, i32, i32, i32)> = None;
        for (k, p) in shot.px.chunks_exact(4).enumerate() {
            if p[2] > 200 && p[1] < 60 && p[0] < 60 {
                let (x, y) = (k as i32 % W, k as i32 / W);
                b = Some(b.map_or((x, y, x + 1, y + 1), |b| (b.0.min(x), b.1.min(y), b.2.max(x + 1), b.3.max(y + 1))));
            }
        }
        b
    }

    /// A small black window with nothing in it, in the corner of the screen.
    struct Stage {
        dev: RenderDevice,
        hwnd: HWND,
        at: RectI,
        _queue: windows::System::DispatcherQueueController,
    }

    impl Stage {
        fn new() -> (Stage, IslandVisual) {
            let _queue = crate::ui_thread().unwrap();
            let dev = RenderDevice::new().unwrap();
            let at = RectI { left: 40, top: 200, right: 40 + W, bottom: 200 + H };
            let ex = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_NOREDIRECTIONBITMAP;
            let hwnd =
                unsafe { CreateWindowExW(ex, w!("Static"), w!("PixelPerch test"), WS_POPUP, at.left, at.top, W, H, None, None, None, None).unwrap() };
            let mut v = IslandVisual::new(&dev, hwnd).unwrap();
            v.resize_content(&dev, W as f32, H as f32).unwrap();
            unsafe {
                SetWindowPos(hwnd, Some(HWND_TOPMOST), at.left, at.top, W, H, SWP_SHOWWINDOW | SWP_NOACTIVATE).unwrap();
            }
            (Stage { dev, hwnd, at, _queue }, v)
        }
    }

    impl Drop for Stage {
        fn drop(&mut self) {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }

    /// The glow comes and goes and then ends, and the bars are as tall as they
    /// are told. On a locked screen there is nothing to see: only that Windows
    /// takes it all is shown then.
    #[test]
    #[ignore = "shows a window and reads its pixels"]
    fn live_the_glow_and_the_bars_do_as_they_are_told() {
        const BLACK: Rgba = Rgba(0, 0, 0, 0xFF);
        let (stage, mut v) = Stage::new();
        v.set_theme(&solid(RED)).unwrap();
        v.set_shape(Vector2 { x: 200.0, y: 40.0 }, Vector2 { x: 20.0, y: 4.0 }, 0.0, None, 0.0, false).unwrap();
        wait(400);
        let seen = red(stage.at).is_some();
        v.set_theme(&solid(BLACK)).unwrap();
        // How red the middle of the island is.
        let glow = || crate::tools::capture::grab(stage.at).map_or(0, |s| s.px[((24 * W + 60) * 4 + 2) as usize]);
        v.set_pulse(Some(RED), true).unwrap();
        let mut told = Vec::new();
        for _ in 0..80 {
            wait(40);
            told.push(glow());
        }
        v.set_pulse(None, true).unwrap();
        wait(600);
        let after = glow();
        v.set_bars(Some((150.0, 8.0, 32.0, 1.0, RED))).unwrap();
        let tall = |l: f32| {
            v.bar_levels([l; 4]).unwrap();
            wait(200);
            red(stage.at).map_or(0, |b| b.3 - b.1)
        };
        let heights = [tall(0.0), tall(1.0), tall(0.5)];
        v.set_bars(None).unwrap();
        println!("seen {seen}, glow {:?} to {:?}, after {after}, bars {heights:?}", told.iter().min(), told.iter().max());
        if seen {
            assert!(told.iter().any(|g| *g > 80) && told.iter().any(|g| *g < 20) && after < 5, "{told:?}, then {after}");
            assert!(heights[0] < 8 && heights[1] >= 31 && (15..24).contains(&heights[2]), "{heights:?}");
        }
    }

    /// Another tab's content comes in while the tabs above it stay, and ends
    /// up exactly where it was drawn.
    #[test]
    #[ignore = "shows a window and reads its pixels"]
    fn live_new_content_comes_in_and_the_tabs_stay() {
        use crate::ui::painter::{TextCache, draw_on};
        let (stage, mut v) = Stage::new();
        v.split_content(Cut::Top(20.0)).unwrap();
        v.resize_content(&stage.dev, W as f32, H as f32).unwrap();
        v.set_theme(&solid(Rgba(0, 0, 0, 255))).unwrap();
        v.set_shape(Vector2 { x: W as f32, y: H as f32 }, Vector2 { x: 0.0, y: 0.0 }, 0.0, None, 0.0, false).unwrap();
        v.set_content_opacity(1.0).unwrap();
        draw_on(v.content_surface(), &stage.dev.dwrite, &TextCache::default(), &Theme::default(), 1.0, |p| p.round_rect(RectF { x: 100.0, y: 0.0, w: 200.0, h: H as f32 }, 0.0, RED)).unwrap();
        wait(500);
        let whole = Some((100, 0, 300, H));
        assert_eq!(red(stage.at), whole);
        v.enter(1.0, 1.0).unwrap();
        let (start, mut tabs, mut steps) = (Instant::now(), true, std::collections::BTreeSet::new());
        while start.elapsed() < Duration::from_millis(400) {
            let shot = crate::tools::capture::grab(stage.at).unwrap();
            let at = |x: i32, y: i32| shot.px[((y * W + x) * 4 + 2) as usize];
            tabs &= at(150, 10) > 200;
            steps.insert(at(200, 40));
            wait(1);
        }
        assert!(tabs, "the tabs went away");
        assert!(steps.len() > 4, "it did not come in bit by bit: {steps:?}");
        assert_eq!(red(stage.at), whole);
    }

    /// How long a drawing takes to be seen on the screen, after pauses as
    /// people make while typing: ours, and a plain window's to compare.
    #[test]
    #[ignore = "shows a window and reads its pixels"]
    fn live_time_until_it_is_seen() {
        use crate::ui::painter::{TextCache, draw_on};
        use windows::Win32::Graphics::Gdi::{CreateSolidBrush, DeleteObject, FillRect, GdiFlush, GetDC, ReleaseDC};
        const PAUSES: [u64; 9] = [70, 500, 120, 900, 250, 350, 85, 700, 180];
        let (stage, mut v) = Stage::new();
        v.set_theme(&solid(Rgba(0, 0, 0, 255))).unwrap();
        v.set_shape(Vector2 { x: W as f32, y: H as f32 }, Vector2 { x: 0.0, y: 0.0 }, 0.0, None, 0.0, false).unwrap();
        v.set_content_opacity(1.0).unwrap();
        let top = stage.at.bottom + 20;
        let plain = unsafe { CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE, w!("Static"), w!(""), WS_POPUP | WS_VISIBLE, stage.at.left, top, W, H, None, None, None, None).unwrap() };
        wait(500);
        let (cache, theme) = (TextCache::default(), Theme::default());
        println!("{}", crate::render::device::tests::gpu());
        for ours in [true, false].into_iter().take(if std::env::var_os("NP_OURS_ONLY").is_some() { 1 } else { 2 }) {
            let y = if ours { stage.at.top } else { top } + 26;
            let spot = RectI { left: stage.at.left + 200, top: y, right: stage.at.left + 208, bottom: y + 8 };
            let mut ms = vec![Vec::new(); 9];
            for i in 0..45usize {
                let on = i % 2 == 0;
                let start = Instant::now();
                if ours {
                    draw_on(v.content_surface(), &stage.dev.dwrite, &cache, &theme, 1.0, |p| {
                        if on {
                            p.round_rect(RectF { x: 0.0, y: 0.0, w: W as f32, h: H as f32 }, 0.0, RED);
                        }
                    })
                    .unwrap();
                } else {
                    unsafe {
                        let (dc, brush) = (GetDC(Some(plain)), CreateSolidBrush(windows::Win32::Foundation::COLORREF(if on { 0xFF } else { 0 })));
                        FillRect(dc, &windows::Win32::Foundation::RECT { left: 0, top: 0, right: W, bottom: H }, brush);
                        let _ = (GdiFlush(), DeleteObject(brush.into()), ReleaseDC(Some(plain), dc));
                    }
                }
                while (crate::tools::capture::grab(spot).unwrap().px[2] > 200) != on && start.elapsed() < Duration::from_secs(2) {
                    wait(0);
                    unsafe {
                        let mut m = MSG::default();
                        while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                            DispatchMessageW(&m);
                        }
                    }
                }
                if i > 0 {
                    ms[(i + 8) % 9].push(start.elapsed().as_millis());
                }
                wait(PAUSES[i % 9]);
            }
            println!("{}", if ours { "ours" } else { "a plain window" });
            for (pause, ms) in PAUSES.iter().zip(&ms) {
                println!("  after {pause} ms: seen after {ms:?} ms");
            }
        }
        unsafe { DestroyWindow(plain).unwrap() };
    }

    /// Where the memory goes that scrolling takes. Run:
    /// cargo test live_memory_of_scrolling -- --ignored --nocapture
    #[test]
    #[ignore = "measures memory, for a minute"]
    fn live_memory_of_scrolling() {
        use crate::render::device::tests::memory;
        use crate::ui::painter::{TextCache, TextStyle, draw_on};
        println!("at first: {}", memory());
        let (stage, mut v) = Stage::new();
        println!("device: {}", memory());
        v.resize_content(&stage.dev, 1400.0, 620.0).unwrap();
        let (cache, theme) = (TextCache::default(), Theme::default());
        let draw = |from: usize, n: usize, what: u32| {
            for f in from..from + n {
                draw_on(v.content_surface(), &stage.dev.dwrite, &cache, &theme, 2.0, |p| {
                    for k in 0..14 {
                        let y = k as f32 * 22.0 - (f % 97) as f32 * 0.37;
                        let r = RectF { x: 10.0, y, w: 600.0, h: 20.0 };
                        if what & 1 != 0 {
                            p.round_rect(r, 6.0, Rgba(60, 60, 60, 255));
                        }
                        if what & 2 != 0 {
                            p.text(&format!("A line of a list, number {}", k + f / 40), r, &TextStyle { size: 12.5, ..TextStyle::default() });
                        }
                    }
                })
                .unwrap();
                wait(4);
            }
        };
        for (what, name) in [(0, "nothing"), (1, "boxes"), (2, "text"), (3, "both")] {
            for part in 0..3 {
                draw(part * 400, 400, what);
                println!("{name}, {} frames: {}", (part + 1) * 400, memory());
            }
        }
        stage.dev.rest();
        println!("rested: {}", memory());
        wait(3000);
        println!("3 s later: {}", memory());
    }

    fn solid(c: Rgba) -> Theme {
        Theme { backdrop: Backdrop::Solid, tint: c, ..Theme::default() }
    }

    const RED: Rgba = Rgba(255, 0, 0, 255);

    #[test]
    #[ignore = "shows a window and reads its pixels"]
    fn live_highlight_is_where_it_was_put() {
        let (stage, mut v) = Stage::new();
        v.set_theme(&solid(Rgba(0, 0, 0, 255))).unwrap();
        v.set_shape(Vector2 { x: W as f32, y: H as f32 }, Vector2 { x: 0.0, y: 0.0 }, 0.0, None, 0.0, false).unwrap();
        let mut show = |r: Option<(f32, f32, f32)>, ms: u64| {
            v.set_highlight(r.map(|(x, y, side)| RectF { x, y, w: side, h: side }), 8.0, RED).unwrap();
            wait(ms);
        };
        let mut wrong = Vec::new();
        // On one button, on to the next, off it for a moment, on a third.
        for (rest, gap) in [(0, 0), (0, 30), (0, 125), (130, 0), (130, 30), (130, 125), (400, 0), (400, 125)] {
            show(Some((20.0, 4.0, 48.0)), 300);
            show(Some((100.0, 4.0, 48.0)), rest);
            show(None, gap);
            show(Some((170.0, 12.0, 34.0)), 450);
            let seen = red(stage.at);
            if seen != Some((170, 12, 204, 46)) {
                wrong.push((rest, gap, seen));
            }
            show(None, 150);
        }
        assert!(wrong.is_empty(), "(rested, gap, seen): {wrong:?}");
    }

    /// The pointer going along the dock a hundred times at each speed. Takes
    /// six minutes.
    #[test]
    #[ignore = "shows a window and reads its pixels"]
    fn live_highlight_follows_the_pointer_at_every_speed() {
        let (stage, mut v) = Stage::new();
        v.set_theme(&solid(Rgba(0, 0, 0, 255))).unwrap();
        v.set_shape(Vector2 { x: W as f32, y: H as f32 }, Vector2 { x: 0.0, y: 0.0 }, 0.0, None, 0.0, false).unwrap();
        // Xorshift: the same moves every time.
        let mut seed = 0x2545_F491u32;
        let mut pick = |n: u32| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed % n
        };
        let mut wrong = Vec::new();
        // How long it stays on a button, or between two (ms).
        let speeds = [("fast", 0, 60, 12), ("medium", 60, 190, 6), ("slow", 250, 650, 3)];
        for (speed, least, more, steps) in speeds.iter().flat_map(|s| std::iter::repeat_n(*s, 100)) {
            let mut last = None;
            for _ in 0..2 + pick(steps) {
                last = (pick(4) > 0).then(|| {
                    let (k, side) = (pick(8) as i32, if pick(2) == 0 { 34 } else { 48 });
                    (10 + k * 50, (H - side) / 2, side)
                });
                v.set_highlight(last.map(|(x, y, s)| RectF { x: x as f32, y: y as f32, w: s as f32, h: s as f32 }), 8.0, RED).unwrap();
                wait(u64::from(least + pick(more)));
            }
            wait(500);
            let seen = red(stage.at);
            if seen != last.map(|(x, y, s)| (x, y, x + s, y + s)) {
                wrong.push((speed, last, seen));
            }
        }
        assert!(wrong.is_empty(), "(speed, wanted, seen): {wrong:?}");
    }

    /// Put somewhere, then sprung on from there at once (the island opening
    /// from its slim line): it never starts from anywhere else.
    #[test]
    #[ignore = "shows a window and reads its pixels"]
    fn live_a_spring_starts_where_the_shape_was_put() {
        let (stage, mut v) = Stage::new();
        v.set_theme(&solid(RED)).unwrap();
        let mut wrong = Vec::new();
        for settled in [true, false] {
            v.set_shape(Vector2 { x: 60.0, y: 20.0 }, Vector2 { x: 300.0, y: 30.0 }, 0.0, None, 0.0, false).unwrap();
            wait(if settled { 300 } else { 0 });
            v.set_shape(Vector2 { x: 80.0, y: 10.0 }, Vector2 { x: 200.0, y: 40.0 }, 0.0, None, 0.0, false).unwrap();
            v.set_shape(Vector2 { x: 200.0, y: 50.0 }, Vector2 { x: 100.0, y: 5.0 }, 0.0, None, 0.0, true).unwrap();
            let start = Instant::now();
            while start.elapsed() < Duration::from_millis(400) {
                // It goes from 200 to 100, overshooting a little. Until the next
                // frame (60 Hz) the screen may still show what was there.
                let before = settled && start.elapsed() < Duration::from_millis(17);
                if let Some(seen) = red(stage.at).filter(|s| (s.0 < 85 || s.0 > 201) && !(before && s.0 == 300)) {
                    wrong.push((settled, start.elapsed().as_millis(), seen));
                }
                wait(4);
            }
            wait(600);
        }
        assert!(wrong.is_empty(), "(settled, ms, seen): {wrong:?}");
    }

    #[test]
    #[ignore = "shows a window and reads its pixels"]
    fn live_shape_is_where_it_was_put() {
        let (stage, mut v) = Stage::new();
        v.set_theme(&solid(RED)).unwrap();
        let mut shape = |x: f32, y: f32, w: f32, h: f32, animate: bool, ms: u64| {
            v.set_shape(Vector2 { x: w, y: h }, Vector2 { x, y }, 0.0, None, 0.0, animate).unwrap();
            wait(ms);
        };
        let mut wrong = Vec::new();
        for gap in [0, 30, 125, 300, 600] {
            shape(20.0, 4.0, 100.0, 40.0, false, 100);
            shape(120.0, 4.0, 140.0, 40.0, true, gap);
            shape(200.0, 14.0, 90.0, 36.0, false, 450);
            let seen = red(stage.at);
            if seen != Some((200, 14, 290, 50)) {
                wrong.push((gap, seen));
            }
            // To the very place a spring is heading for.
            shape(60.0, 8.0, 120.0, 30.0, true, gap);
            shape(60.0, 8.0, 120.0, 30.0, false, 450);
            let seen = red(stage.at);
            if seen != Some((60, 8, 180, 38)) {
                wrong.push((gap, seen));
            }
        }
        assert!(wrong.is_empty(), "(gap, seen): {wrong:?}");
    }

    /// The running app's island, opened by putting the pointer on it for a
    /// moment (it goes back after): it grows where it is, never first moving
    /// aside. Prints edges only.
    #[test]
    #[ignore = "moves the pointer onto the running app's island"]
    fn live_the_running_island_opens_where_it_is() {
        use windows::Win32::Foundation::{POINT, RECT};
        let hwnd = unsafe { FindWindowW(crate::window::overlay::CLASS_NAME, None) }.expect("PixelPerch is running");
        let mut r = RECT::default();
        unsafe { GetWindowRect(hwnd, &mut r).unwrap() };
        let at = RectI { left: r.left - 40, top: r.top, right: r.right + 40, bottom: r.top + 70 };
        // The island against the wallpaper: brighter than black.
        let edges = || {
            let shot = crate::tools::capture::grab(at).unwrap();
            let w = at.width() as usize;
            let mut cols = (0..w).filter(|x| (0..70usize).any(|y| {
                let p = &shot.px[(y * w + x) * 4..][..4];
                p[0].max(p[1]).max(p[2]) > 14
            }));
            let left = cols.next();
            (left, cols.last().or(left))
        };
        let mut was = POINT::default();
        unsafe { GetCursorPos(&mut was).unwrap() };
        let before = edges();
        let centre = ((r.left + r.right) / 2, r.top + 12);
        unsafe { SetCursorPos(centre.0, centre.1).unwrap() };
        let start = Instant::now();
        let mut seen = Vec::new();
        while start.elapsed() < Duration::from_millis(500) {
            seen.push((start.elapsed().as_millis(), edges()));
        }
        unsafe { SetCursorPos(was.x, was.y).unwrap() };
        println!("closed: {before:?}");
        let (Some(l0), Some(r0)) = before else { panic!("no island seen") };
        let mut jumped = Vec::new();
        for (ms, e) in &seen {
            if let (Some(l), Some(rt)) = e {
                if *rt + 6 < r0 || *l > l0 + 6 {
                    jumped.push((*ms, *l, *rt));
                }
            }
        }
        println!("frames: {}, last: {:?}, aside: {jumped:?}", seen.len(), seen.last());
        assert!(jumped.is_empty(), "moved aside: (ms, left, right) {jumped:?}");
    }
}
