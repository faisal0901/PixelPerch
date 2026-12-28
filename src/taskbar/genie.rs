//! A window that is minimised with its dock button is drawn into its icon, and
//! comes out of it again, as on a Mac. Windows can't bend windows, and has no
//! picture of a minimised one to give away, but it does draw both (DWM
//! thumbnails). So one is drawn on a `Stage`, a window of ours nobody sees, and
//! captured from there onto the graphics card, once. That picture is then bent,
//! row by row, in a window over everything but the dock, while Windows' own
//! animation of the real window is switched off.

use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::Instant;

use windows::Foundation::Numerics::{Matrix3x2, Vector2};
use windows::Graphics::Capture::{Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::UI::Composition::CompositionDrawingSurface;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::Direct2D::{D2D1_INTERPOLATION_MODE_LINEAR, ID2D1Bitmap1, ID2D1DeviceContext};
use windows::Win32::Graphics::Direct3D11::ID3D11Multithread;
use windows::Win32::Graphics::Dwm::{
    DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY, DWM_TNP_RECTDESTINATION, DWM_TNP_VISIBLE, DWMWA_CLOAK, DWMWA_EXTENDED_FRAME_BOUNDS, DWMWA_TRANSITIONS_FORCEDISABLED,
    DWMWINDOWATTRIBUTE, DwmGetWindowAttribute, DwmQueryThumbnailSourceSize, DwmRegisterThumbnail, DwmSetWindowAttribute, DwmUnregisterThumbnail,
    DwmUpdateThumbnailProperties,
};
use windows::Win32::Graphics::Dxgi::{IDXGIDevice, IDXGISurface};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::WinRT::Composition::{ICompositionDrawingSurfaceInterop, ICompositorDesktopInterop};
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, FindWindowW, GW_HWNDNEXT, GetWindow, GetWindowPlacement, IsHungAppWindow, SW_MINIMIZE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW,
    SetWindowPos, ShowWindow, ShowWindowAsync, WINDOWPLACEMENT, WPF_RESTORETOMAXIMIZED, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{BOOL, Interface, Result, w};

use super::geometry::Side;
use super::winwatch;
use crate::layout::{RectF, RectI};
use crate::monitors::{self, MonitorInfo};
use crate::render::device::RenderDevice;
use crate::{log, net};

/// From one end to the other (s), at the usual speed.
const TAKES_S: f32 = 0.52;
/// Until its picture has to be there; then the window just goes (ms).
const PATIENCE_MS: u128 = 450;
/// A window that is back needs a moment to draw itself; then ours fades (ms).
const SETTLES_MS: u128 = 90;
const FADES_MS: u128 = 110;
/// The longest an app may take to come back (ms).
const LATEST_MS: u128 = 900;

fn soft(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    v * v * (3.0 - 2.0 * v)
}

fn mix(a: f32, b: f32, k: f32) -> f32 {
    a + (b - a) * k
}

/// A window on its way into its icon, turned so that the dock is below: `y`
/// grows towards it on every side of the screen.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Bend {
    win: RectF,
    /// The icon's middle, how wide it is, and where in it the window ends.
    mid: f32,
    wide: f32,
    end: f32,
}

impl Bend {
    fn new(win: RectF, icon: RectF, side: Side) -> Bend {
        let (win, icon) = (turned(win, side), turned(icon, side));
        Bend { win, mid: icon.x + icon.w / 2.0, wide: icon.w, end: icon.y + icon.h * 0.55 }
    }

    /// Its upper and lower end with `p` of the way done. First the lower one
    /// reaches for the icon, then the rest follows through.
    fn ends(&self, p: f32) -> (f32, f32) {
        (mix(self.win.y, self.end, soft((p - 0.2) / 0.8)), mix(self.win.y + self.win.h, self.end, soft(p / 0.48)))
    }

    /// Its left and right side at `y`.
    fn sides(&self, p: f32, y: f32) -> (f32, f32) {
        let k = soft(p / 0.48) * soft((y - self.win.y) / (self.end - self.win.y).max(1.0));
        (mix(self.win.x, self.mid - self.wide / 2.0, k), mix(self.win.x + self.win.w, self.mid + self.wide / 2.0, k))
    }

    /// Every row of pixels it covers: where, and which part of the picture
    /// (0 to 1) belongs there. Rows are whole, so no seams show between them.
    fn rows(&self, p: f32) -> impl Iterator<Item = (RectF, f32, f32)> {
        let (top, low) = self.ends(p);
        let this = *self;
        let len = (low - top).max(0.01);
        let (from, to) = (top.round() as i32, low.round() as i32);
        (from..to).map(move |y| {
            let y = y as f32;
            let (left, right) = this.sides(p, y + 0.5);
            let part = |y: f32| ((y - top) / len).clamp(0.0, 1.0);
            (RectF { x: left, y, w: right - left, h: 1.0 }, part(y), part(y + 1.0))
        })
    }
}

/// Between the screen and `Bend`'s way of seeing it; its own way back.
fn turned(r: RectF, side: Side) -> RectF {
    match side {
        Side::Bottom => r,
        Side::Top => RectF { y: -r.y - r.h, ..r },
        Side::Right => RectF { x: r.y, y: r.x, w: r.h, h: r.w },
        Side::Left => RectF { x: r.y, y: -r.x - r.w, w: r.h, h: r.w },
    }
}

/// The way back from `turned`.
fn back(r: RectF, side: Side) -> RectF {
    match side {
        Side::Left => RectF { x: -r.y - r.h, y: r.x, w: r.h, h: r.w },
        _ => turned(r, side),
    }
}

/// Rows `from` to `to` (0 to 1, as `Bend` sees it) of a picture `w` by `h`.
fn part_of(from: f32, to: f32, w: f32, h: f32, side: Side) -> D2D_RECT_F {
    let (left, top, right, bottom) = match side {
        Side::Bottom => (0.0, from, 1.0, to),
        Side::Top => (0.0, 1.0 - to, 1.0, 1.0 - from),
        Side::Right => (from, 0.0, to, 1.0),
        Side::Left => (1.0 - to, 0.0, 1.0 - from, 1.0),
    };
    D2D_RECT_F { left: left * w, top: top * h, right: right * w, bottom: bottom * h }
}

fn float(r: RectI) -> RectF {
    RectF { x: r.left as f32, y: r.top as f32, w: r.width() as f32, h: r.height() as f32 }
}

/// Where a minimised window will stand again, given how large it is
/// (`size`): where it `was` when it went, else where Windows keeps its place,
/// or the whole `work` area. None when none of them is that large: a snapped
/// window's place isn't told.
fn home(size: (i32, i32), was: Option<RectI>, normal: RectI, maximised: bool, work: RectI) -> Option<RectI> {
    /// The unseen frame around windows, and what a maximised one hangs over.
    const FRAME: i32 = 24;
    let like = |w: i32, h: i32| (w - size.0).abs() <= FRAME && (h - size.1).abs() <= FRAME;
    if let Some(w) = was.filter(|w| like(w.width(), w.height())) {
        return Some(w);
    }
    if maximised {
        return like(work.width(), work.height()).then_some(work);
    }
    like(normal.width(), normal.height()).then(|| {
        let left = normal.left + (normal.width() - size.0) / 2;
        RectI { left, top: normal.top, right: left + size.0, bottom: normal.top + size.1 }
    })
}

fn set_flag(hwnd: HWND, what: DWMWINDOWATTRIBUTE, on: bool) -> Result<()> {
    let on = BOOL(on.into());
    unsafe { DwmSetWindowAttribute(hwnd, what, (&raw const on).cast(), size_of::<BOOL>() as u32) }
}

/// Now, as frames count it (100 ns).
fn now_100ns() -> i64 {
    let (mut t, mut f) = (0, 1);
    unsafe {
        let _ = QueryPerformanceCounter(&mut t);
        let _ = QueryPerformanceFrequency(&mut f);
    }
    (i128::from(t) * 10_000_000 / i128::from(f.max(1))) as i64
}

/// The device as captures know it. Any thread may use it: it locks itself
/// (`SetMultithreadProtected`).
struct Shared(IDirect3DDevice);

// SAFETY: see above; Direct3D's devices belong to no thread.
unsafe impl Send for Shared {}

struct Capture {
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

/// Where a window is drawn to have its picture taken. Setting it up takes
/// Windows a tenth of a second, so it is there from when the pointer comes to
/// the dock. While nothing is on it, it costs nothing but its memory.
pub struct Stage {
    host: HWND,
    size: (i32, i32),
    coming: Receiver<Option<Capture>>,
    capture: Option<Capture>,
    failed: bool,
}

impl Stage {
    pub fn open(dev: &RenderDevice, screen: RectI) -> Result<Stage> {
        let size = (screen.width(), screen.height());
        let ex = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_LAYERED | WS_EX_NOREDIRECTIONBITMAP;
        unsafe {
            let host = CreateWindowExW(ex, w!("Static"), w!("PixelPerch"), WS_POPUP, screen.left, screen.top, size.0, size.1, None, None, None, None)?;
            let (tx, coming) = channel();
            let stage = Stage { host, size, coming, capture: None, failed: false };
            // Windows draws a cloaked window, but shows it to nobody.
            set_flag(host, DWMWA_CLOAK, true)?;
            let _ = ShowWindow(host, SW_SHOWNOACTIVATE);
            // The capture draws with our device from a thread of its own.
            let _ = dev.d3d.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
            let d3d = Shared(CreateDirect3D11DeviceFromDXGIDevice(&dev.d3d.cast::<IDXGIDevice>()?)?.cast()?);
            let host = host.0 as isize;
            net::spawn("genie-stage", move || {
                let made = capture(host, &d3d, size).inspect_err(|e| log::debug(&format!("genie: no capture: {e}"))).ok();
                let _ = tx.send(made);
            });
            Ok(stage)
        }
    }

    /// There is room for one frame only, and Windows leaves out what doesn't
    /// fit: one of the empty stage must not be in the way of the next.
    fn clear(&mut self) {
        while let Some(f) = self.ready().and_then(|c| c.pool.TryGetNextFrame().ok()) {
            let _ = f.Close();
        }
    }

    fn ready(&mut self) -> Option<&Capture> {
        if self.capture.is_none() && !self.failed {
            match self.coming.try_recv() {
                Ok(Some(c)) => self.capture = Some(c),
                Ok(None) | Err(TryRecvError::Disconnected) => self.failed = true,
                Err(TryRecvError::Empty) => {}
            }
        }
        self.capture.as_ref()
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        self.capture = None;
        unsafe {
            let _ = DestroyWindow(self.host);
        }
    }
}

fn capture(host: isize, d3d: &Shared, size: (i32, i32)) -> Result<Capture> {
    unsafe {
        let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        let item: GraphicsCaptureItem = interop.CreateForWindow(HWND(host as *mut _))?;
        let size = SizeInt32 { Width: size.0, Height: size.1 };
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&d3d.0, DirectXPixelFormat::B8G8R8A8UIntNormalized, 1, size)?;
        let session = pool.CreateCaptureSession(&item)?;
        // Older Windows has neither switch; the frame is around a window nobody sees.
        let _ = session.SetIsCursorCaptureEnabled(false);
        let _ = session.SetIsBorderRequired(false);
        session.StartCapture()?;
        Ok(Capture { pool, session })
    }
}

/// A window as Windows draws it, on the stage; gone when dropped.
struct Actor {
    id: isize,
    size: (i32, i32),
    since: i64,
}

impl Actor {
    fn enter(stage: &Stage, window: HWND) -> Result<Actor> {
        unsafe {
            let id = DwmRegisterThumbnail(stage.host, window)?;
            let mut actor = Actor { id, size: (0, 0), since: 0 };
            let s = DwmQueryThumbnailSourceSize(id)?;
            actor.size = (s.cx, s.cy);
            if s.cx < 1 || s.cy < 1 || s.cx > stage.size.0 + 64 || s.cy > stage.size.1 + 64 {
                return Err(windows::core::Error::empty());
            }
            actor.since = now_100ns();
            actor.stand(255)?;
            Ok(actor)
        }
    }

    fn stand(&self, opacity: u8) -> Result<()> {
        let p = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY,
            rcDestination: RECT { left: 0, top: 0, right: self.size.0, bottom: self.size.1 },
            opacity,
            fVisible: BOOL(1),
            ..Default::default()
        };
        unsafe { DwmUpdateThumbnailProperties(self.id, &p) }
    }
}

impl Drop for Actor {
    fn drop(&mut self) {
        unsafe {
            let _ = DwmUnregisterThumbnail(self.id);
        }
    }
}

/// The picture of a window, on the graphics card; the frame it is in is held
/// as long, and the stage has no other.
struct Picture {
    bitmap: ID2D1Bitmap1,
    size: (f32, f32),
    frame: Direct3D11CaptureFrame,
}

impl Drop for Picture {
    fn drop(&mut self) {
        let _ = self.frame.Close();
    }
}

/// The window over everything but the dock in which the picture bends.
struct Veil {
    hwnd: HWND,
    at: RectI,
    surface: CompositionDrawingSurface,
    root: windows::UI::Composition::SpriteVisual,
    _target: DesktopWindowTarget,
}

impl Veil {
    fn new(dev: &RenderDevice, at: RectI) -> Result<Veil> {
        let ex = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_LAYERED | WS_EX_NOREDIRECTIONBITMAP;
        let (w, h) = (at.width() as f32, at.height() as f32);
        unsafe {
            let hwnd = CreateWindowExW(ex, w!("Static"), w!("PixelPerch"), WS_POPUP, at.left, at.top, at.width(), at.height(), None, None, None, None)?;
            let made = (|| {
                let c = &dev.compositor;
                let target = c.cast::<ICompositorDesktopInterop>()?.CreateDesktopWindowTarget(hwnd, true)?;
                let root = c.CreateSpriteVisual()?;
                root.SetSize(Vector2 { x: w, y: h })?;
                let surface = dev.create_surface(w, h)?;
                root.SetBrush(&c.CreateSurfaceBrushWithSurface(&surface)?)?;
                target.SetRoot(&root)?;
                Ok((surface, root, target))
            })();
            match made {
                Ok((surface, root, target)) => Ok(Veil { hwnd, at, surface, root, _target: target }),
                Err(e) => {
                    let _ = DestroyWindow(hwnd);
                    Err(e)
                }
            }
        }
    }

    fn draw(&self, picture: &Picture, bend: &Bend, p: f32, side: Side) -> Result<()> {
        unsafe {
            let interop: ICompositionDrawingSurfaceInterop = self.surface.cast()?;
            let mut offset = POINT::default();
            let ctx: ID2D1DeviceContext = interop.BeginDraw(None, &mut offset)?;
            ctx.SetDpi(96.0, 96.0);
            let (dx, dy) = (offset.x - self.at.left, offset.y - self.at.top);
            ctx.SetTransform(&Matrix3x2 { m11: 1.0, m12: 0.0, m21: 0.0, m22: 1.0, m31: dx as f32, m32: dy as f32 });
            ctx.Clear(Some(&D2D1_COLOR_F::default()));
            for (r, from, to) in bend.rows(p) {
                let r = back(r, side);
                let to_rect = D2D_RECT_F { left: r.x, top: r.y, right: r.x + r.w, bottom: r.y + r.h };
                let part = part_of(from, to, picture.size.0, picture.size.1, side);
                ctx.DrawBitmap(&picture.bitmap, Some(&to_rect), 1.0, D2D1_INTERPOLATION_MODE_LINEAR, Some(&part), None);
            }
            interop.EndDraw()
        }
    }

    /// Shown right below the dock `dock`, and below the island.
    fn show(&self, dock: HWND) -> Result<()> {
        unsafe { SetWindowPos(self.hwnd, Some(lower(dock)), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW) }
    }
}

/// The lower one of the dock and the island.
fn lower(dock: HWND) -> HWND {
    /// There are never as many above all others.
    const MOST: usize = 300;
    unsafe {
        let Ok(island) = FindWindowW(crate::window::overlay::CLASS_NAME, None) else { return dock };
        let mut next = GetWindow(dock, GW_HWNDNEXT);
        for _ in 0..MOST {
            match next {
                Ok(h) if h == island => return island,
                Ok(h) => next = GetWindow(h, GW_HWNDNEXT),
                Err(_) => break,
            }
        }
    }
    dock
}

impl Drop for Veil {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

/// How far one is.
enum Act {
    /// Its picture is being taken.
    Waits(Actor),
    /// In the veil. `gone`: the real window has been told to go.
    Bends { picture: Picture, veil: Veil, gone: bool },
    /// The real window is told to come back, under the veil.
    Lands { _picture: Picture, veil: Veil, since: Instant },
    Over,
}

/// One window on its way into its icon or out of it.
pub struct Genie {
    pub window: isize,
    /// Where it stands when it isn't minimised (px).
    pub place: RectI,
    icon: RectI,
    side: Side,
    dock: HWND,
    screen: RectI,
    /// 0: a window, 1: in its icon; and which of the two it is on its way to.
    p: f32,
    into: bool,
    began: Instant,
    act: Act,
}

fn hwnd_of(h: isize) -> HWND {
    HWND(h as *mut _)
}

impl Genie {
    /// Starts one, into the icon or out of it. `was`: where the window was when
    /// it was last minimised here. None: Windows is to do it as always.
    pub fn start(stage: &mut Stage, window: isize, into: bool, icon: RectI, side: Side, dock: HWND, screen: &MonitorInfo, was: Option<RectI>) -> Option<Genie> {
        let hwnd = hwnd_of(window);
        // One that hangs can't be told, and a fullscreen one isn't disturbed.
        if unsafe { IsHungAppWindow(hwnd) }.as_bool() || (into && monitors::fills_its_screen(hwnd)) {
            return None;
        }
        stage.clear();
        let actor = Actor::enter(stage, hwnd).ok()?;
        let place = if into { standing(hwnd)? } else { resting(hwnd, actor.size, was)? };
        // On its dock's screen, or most of it.
        let (mx, my) = ((place.left + place.right) / 2, (place.top + place.bottom) / 2);
        if !screen.rect.contains(mx, my) {
            return None;
        }
        // Refused for an administrator's program: its own animation would run along.
        set_flag(hwnd, DWMWA_TRANSITIONS_FORCEDISABLED, true).ok()?;
        let p = if into { 0.0 } else { 1.0 };
        Some(Genie { window, place, icon, side, dock, screen: screen.rect, p, into, began: Instant::now(), act: Act::Waits(actor) })
    }

    /// The other way round, from where it is. False: it has arrived already.
    pub fn turn(&mut self) -> bool {
        match self.act {
            Act::Bends { .. } => self.into = !self.into,
            // A double click: the first one counts.
            Act::Waits(_) => {}
            Act::Lands { .. } | Act::Over => return false,
        }
        true
    }

    /// The next frame, `dt` later; the icon may have moved. Whether it goes on.
    pub fn step(&mut self, dev: &RenderDevice, stage: Option<&mut Stage>, icon: Option<RectI>, dt: f32, pace: f32) -> bool {
        self.icon = icon.unwrap_or(self.icon);
        match self.go(dev, stage, dt, pace) {
            Ok(on) => on,
            Err(e) => {
                log::debug(&format!("genie: {e}"));
                false
            }
        }
    }

    fn go(&mut self, dev: &RenderDevice, stage: Option<&mut Stage>, dt: f32, pace: f32) -> Result<bool> {
        let bend = Bend::new(float(self.place), float(self.icon), self.side);
        match &mut self.act {
            Act::Waits(actor) => {
                let Some(stage) = stage.filter(|s| !s.failed && self.began.elapsed().as_millis() < PATIENCE_MS) else { return Ok(false) };
                let Some(picture) = take(dev, stage, actor)? else { return Ok(true) };
                let veil = Veil::new(dev, veil_rect(self.place, self.icon, self.screen, self.side))?;
                veil.draw(&picture, &bend, self.p, self.side)?;
                veil.show(self.dock)?;
                self.act = Act::Bends { picture, veil, gone: !self.into };
            }
            Act::Bends { picture, veil, gone } => {
                if !*gone {
                    // Now that the veil is seen in its place. Not waited for:
                    // a slow app doesn't hold up the picture.
                    *gone = true;
                    let _ = unsafe { ShowWindowAsync(hwnd_of(self.window), SW_MINIMIZE) };
                    return Ok(true);
                }
                let by = dt / (TAKES_S * pace.max(0.05));
                self.p = (self.p + if self.into { by } else { -by }).clamp(0.0, 1.0);
                if self.into && self.p >= 1.0 {
                    return Ok(false);
                }
                veil.draw(picture, &bend, self.p, self.side)?;
                if !self.into && self.p <= 0.0 {
                    winwatch::activate_from(self.dock, self.window);
                    let Act::Bends { picture, veil, .. } = std::mem::replace(&mut self.act, Act::Over) else { return Ok(false) };
                    self.act = Act::Lands { _picture: picture, veil, since: Instant::now() };
                }
            }
            Act::Lands { veil, since, .. } => {
                let ms = since.elapsed().as_millis();
                if winwatch::is_minimised(self.window) && ms < LATEST_MS {
                    return Ok(true);
                }
                if ms < SETTLES_MS {
                    return Ok(true);
                }
                let left = 1.0 - (ms - SETTLES_MS) as f32 / FADES_MS as f32;
                if left <= 0.0 {
                    return Ok(false);
                }
                veil.root.SetOpacity(left)?;
            }
            Act::Over => return Ok(false),
        }
        Ok(true)
    }
}

impl Drop for Genie {
    /// However far it came: the window ends up where it was sent.
    fn drop(&mut self) {
        let landed = matches!(self.act, Act::Lands { .. });
        // Without a picture Windows does it, with its own animation.
        if matches!(self.act, Act::Waits(_)) {
            let _ = set_flag(hwnd_of(self.window), DWMWA_TRANSITIONS_FORCEDISABLED, false);
        }
        if self.into && !winwatch::is_minimised(self.window) {
            winwatch::minimize(self.window);
        } else if !self.into && !landed {
            winwatch::activate_from(self.dock, self.window);
        }
        let _ = set_flag(hwnd_of(self.window), DWMWA_TRANSITIONS_FORCEDISABLED, false);
    }
}

/// The part of the screen it crosses. Never the whole screen: Windows would
/// take that for a fullscreen app.
fn veil_rect(place: RectI, icon: RectI, screen: RectI, side: Side) -> RectI {
    let all = place.union(&icon);
    let mut r = RectI { left: all.left.max(screen.left), top: all.top.max(screen.top), right: all.right.min(screen.right), bottom: all.bottom.min(screen.bottom) };
    if r == screen {
        match side {
            Side::Bottom => r.bottom -= 1,
            Side::Top => r.top += 1,
            Side::Left => r.left += 1,
            Side::Right => r.right -= 1,
        }
    }
    r
}

/// The picture, once one was taken since the window came onto the stage.
fn take(dev: &RenderDevice, stage: &mut Stage, actor: &Actor) -> Result<Option<Picture>> {
    let Some(c) = stage.ready() else { return Ok(None) };
    let Ok(frame) = c.pool.TryGetNextFrame() else { return Ok(None) };
    if frame.SystemRelativeTime()?.duration < actor.since {
        let _ = frame.Close();
        // The one with the window may have been left out meanwhile: a change
        // nobody sees makes Windows draw it once more.
        actor.stand(254)?;
        return Ok(None);
    }
    unsafe {
        let surface: IDXGISurface = frame.Surface()?.cast::<IDirect3DDxgiInterfaceAccess>()?.GetInterface()?;
        let ctx = dev.d2d.CreateDeviceContext(Default::default())?;
        let bitmap = ctx.CreateBitmapFromDxgiSurface(&surface, None)?;
        let size = (actor.size.0.min(stage.size.0) as f32, actor.size.1.min(stage.size.1) as f32);
        Ok(Some(Picture { bitmap, size, frame }))
    }
}

/// Where a window stands, without the unseen frame around it.
fn standing(hwnd: HWND) -> Option<RectI> {
    let mut r = RECT::default();
    unsafe { DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, (&raw mut r).cast(), size_of::<RECT>() as u32) }.ok()?;
    (r.right > r.left && r.bottom > r.top).then_some(RectI { left: r.left, top: r.top, right: r.right, bottom: r.bottom })
}

/// Where a minimised one will stand.
fn resting(hwnd: HWND, size: (i32, i32), was: Option<RectI>) -> Option<RectI> {
    use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromRect};
    let mut p = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
    unsafe { GetWindowPlacement(hwnd, &mut p) }.ok()?;
    let n = p.rcNormalPosition;
    let screen = monitors::info_for(unsafe { MonitorFromRect(&n, MONITOR_DEFAULTTONEAREST) })?.rect;
    let work = monitors::work_area(screen).unwrap_or(screen);
    // Counted from the work area's corner.
    let (dx, dy) = (work.left - screen.left, work.top - screen.top);
    let normal = RectI { left: n.left + dx, top: n.top + dy, right: n.right + dx, bottom: n.bottom + dy };
    home(size, was, normal, p.flags.contains(WPF_RESTORETOMAXIMIZED), work)
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIN: RectF = RectF { x: 100.0, y: 50.0, w: 600.0, h: 400.0 };
    const ICON: RectF = RectF { x: 380.0, y: 900.0, w: 40.0, h: 40.0 };

    #[test]
    fn it_starts_as_the_window_and_ends_in_the_icon() {
        let b = Bend::new(WIN, ICON, Side::Bottom);
        let all: Vec<_> = b.rows(0.0).collect();
        assert_eq!(all.len(), 400);
        assert!(all.iter().all(|(r, ..)| (r.x, r.w) == (100.0, 600.0)));
        assert_eq!((all[0].0.y, all[0].1, all[399].2), (50.0, 0.0, 1.0));
        assert_eq!(b.rows(1.0).count(), 0, "nothing left of it");
        // Half way it stands on the icon, as wide as that, and still wide above.
        let half: Vec<_> = b.rows(0.5).collect();
        let (first, last) = (half[0].0, half[half.len() - 1].0);
        assert!((last.w - 40.0).abs() < 1.0 && (last.x - 380.0).abs() < 1.0 && (last.y + 1.0 - 922.0).abs() < 1.0, "{last:?}");
        assert!(first.w > 400.0 && first.y > 50.0, "{first:?}");
    }

    #[test]
    fn its_rows_leave_no_gap_and_use_the_whole_picture() {
        let b = Bend::new(WIN, ICON, Side::Bottom);
        for p in [0.0, 0.1, 0.33, 0.5, 0.77, 0.95] {
            let all: Vec<_> = b.rows(p).collect();
            assert!(all.windows(2).all(|w| w[0].0.y + 1.0 == w[1].0.y && w[0].2 == w[1].1 && w[0].1 < w[1].1), "{p}");
            assert!(all[0].1 < 0.02 && all[all.len() - 1].2 > 0.98, "{p}");
        }
    }

    #[test]
    fn on_every_side_it_goes_to_the_dock_the_right_way_up() {
        for (side, icon) in [(Side::Bottom, ICON), (Side::Top, RectF { y: 0.0, ..ICON }), (Side::Left, RectF { x: 0.0, y: 230.0, ..ICON }), (Side::Right, RectF { x: 900.0, y: 230.0, ..ICON })] {
            assert_eq!(back(turned(WIN, side), side), WIN, "{side:?}");
            let b = Bend::new(WIN, icon, side);
            // Untouched, every row lies where that part of the picture belongs.
            for (r, from, to) in b.rows(0.0) {
                let (r, part) = (back(r, side), part_of(from, to, WIN.w, WIN.h, side));
                let near = |a: f32, b: f32| (a - b).abs() < 0.01;
                assert!(near(r.x - WIN.x, part.left) && near(r.y - WIN.y, part.top) && near(r.x + r.w - WIN.x, part.right) && near(r.y + r.h - WIN.y, part.bottom), "{side:?} {r:?} {part:?}");
            }
            let (last, ..) = b.rows(0.9).last().unwrap();
            let last = back(last, side);
            assert!(icon.contains(last.x + last.w / 2.0, last.y + last.h / 2.0), "{side:?} {last:?}");
        }
    }

    #[test]
    fn a_minimised_window_comes_out_to_where_it_will_stand() {
        let r = |left, top, w, h| RectI { left, top, right: left + w, bottom: top + h };
        let work = r(0, 0, 1920, 1040);
        let normal = r(100, 100, 816, 608);
        assert_eq!(home((800, 600), None, normal, false, work), Some(r(108, 100, 800, 600)), "without its unseen frame");
        assert_eq!(home((1920, 1040), None, normal, true, work), Some(work));
        // Snapped to a half: only known when it went from here.
        let half = r(960, 0, 960, 1040);
        assert_eq!(home((960, 1040), None, normal, false, work), None);
        assert_eq!(home((960, 1040), Some(half), normal, false, work), Some(half));
        assert_eq!(home((800, 600), Some(half), normal, false, work), Some(r(108, 100, 800, 600)), "resized since");
    }

    #[test]
    fn the_veil_never_covers_a_whole_screen() {
        let screen = RectI { left: 0, top: 0, right: 1920, bottom: 1080 };
        let icon = RectI { left: 900, top: 1000, right: 950, bottom: 1050 };
        assert_eq!(veil_rect(screen, icon, screen, Side::Bottom).bottom, 1079);
        let small = RectI { left: -50, top: 200, right: 700, bottom: 600 };
        assert_eq!(veil_rect(small, icon, screen, Side::Bottom), RectI { left: 0, top: 200, right: 950, bottom: 1050 });
    }

    /// Another program's window, for the test below.
    #[test]
    #[ignore = "shows a window for some seconds"]
    fn stand_in_window() {
        use windows::Win32::Foundation::COLORREF;
        use windows::Win32::Graphics::Gdi::{CreateSolidBrush, DeleteObject, FillRect, GetDC, ReleaseDC};
        use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, SetForegroundWindow, WINDOW_EX_STYLE, WM_PAINT, WS_OVERLAPPEDWINDOW, WS_VISIBLE};
        unsafe {
            let h = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("Stand-in"), WS_OVERLAPPEDWINDOW | WS_VISIBLE, 420, 160, 900, 560, None, None, None, None).unwrap();
            let _ = SetForegroundWindow(h);
            let paint = || {
                let dc = GetDC(Some(h));
                for (i, c) in [0x008A9D0F, 0x00F67C2F, 0x005A44E8, 0x004FA82F, 0x00E65A6D].into_iter().enumerate() {
                    let b = CreateSolidBrush(COLORREF(c));
                    let i = i as i32;
                    FillRect(dc, &RECT { left: 30 + 40 * i, top: 30 + 95 * i, right: 840 - 60 * i, bottom: 90 + 95 * i }, b);
                    let _ = DeleteObject(b.into());
                }
                ReleaseDC(Some(h), dc);
            };
            let until = Instant::now() + std::time::Duration::from_secs(14);
            while Instant::now() < until {
                let mut m = MSG::default();
                while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&m);
                    if m.message == WM_PAINT {
                        paint();
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
    }

    /// Another program's window goes into a stand-in for the dock's icon and
    /// comes out again, before a dark backdrop. Says how long everything takes.
    /// cargo test live_genie -- --ignored --nocapture
    #[test]
    #[ignore = "shows windows for some seconds and takes pictures of them"]
    fn live_genie() {
        use windows::Win32::Graphics::Dwm::DwmFlush;
        use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, GetWindowThreadProcessId, HWND_TOP, MSG, PM_REMOVE, PeekMessageW};
        let pump = || unsafe {
            let mut m = MSG::default();
            while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&m);
            }
        };
        let wait = |ms: u64| {
            let until = Instant::now() + std::time::Duration::from_millis(ms);
            while Instant::now() < until {
                pump();
                std::thread::sleep(std::time::Duration::from_millis(3));
            }
        };
        let _queue = crate::ui_thread().unwrap();
        let dev = RenderDevice::new().unwrap();
        let screen = monitors::enumerate().into_iter().find(|m| m.primary).unwrap();
        let ground = RectI { left: 300, top: 100, right: 1500, bottom: 1000 };
        let icon = RectI { left: 760, top: 930, right: 810, bottom: 980 };
        // Our own two, drawn dark and blue.
        let plain = |at: RectI, top: bool, c: windows::UI::Color| unsafe {
            let ex = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP | if top { WS_EX_TOPMOST } else { Default::default() };
            let h = CreateWindowExW(ex, w!("Static"), w!("PixelPerch test"), WS_POPUP, at.left, at.top, at.width(), at.height(), None, None, None, None).unwrap();
            let target = dev.compositor.cast::<ICompositorDesktopInterop>().unwrap().CreateDesktopWindowTarget(h, false).unwrap();
            let v = dev.compositor.CreateSpriteVisual().unwrap();
            v.SetSize(Vector2 { x: at.width() as f32, y: at.height() as f32 }).unwrap();
            v.SetBrush(&dev.compositor.CreateColorBrushWithColor(c).unwrap()).unwrap();
            target.SetRoot(&v).unwrap();
            SetWindowPos(h, Some(HWND_TOP), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW).unwrap();
            (h, target)
        };
        let back = plain(ground, false, windows::UI::Color { A: 255, R: 27, G: 43, B: 75 });
        let dock = plain(icon, true, windows::UI::Color { A: 255, R: 90, G: 100, B: 114 });
        let mut child = std::process::Command::new(std::env::current_exe().unwrap()).args(["stand_in_window", "--ignored"]).stdout(std::process::Stdio::null()).spawn().unwrap();
        wait(1500);
        let window = winwatch::enum_tasks().into_iter().map(|t| t.hwnd).find(|h| {
            let mut p = 0;
            unsafe { GetWindowThreadProcessId(hwnd_of(*h), Some(&mut p)) };
            p == child.id()
        });
        let take = |name: &str| {
            let shot = crate::tools::capture::grab(ground).unwrap();
            if let Some(dir) = std::env::var_os("NP_SHOTS") {
                std::fs::write(std::path::Path::new(&dir).join(format!("genie-{name}-{}x{}.raw", ground.width(), ground.height())), &shot.px).unwrap();
            }
            shot.px
        };
        let t = Instant::now();
        let mut stage = Stage::open(&dev, screen.rect).unwrap();
        println!("the stage took {:?} here", t.elapsed());
        wait(300);
        assert!(stage.ready().is_some());
        let window = window.unwrap_or_else(|| {
            let _ = child.kill();
            panic!("no stand-in")
        });
        let before = take("0-window");
        let mut was = None;
        for into in [true, false] {
            let from = Instant::now();
            let mut g = Genie::start(&mut stage, window, into, icon, Side::Bottom, dock.0, &screen, was).expect("it starts");
            was = Some(g.place);
            let (mut steps, mut seen, mut last, mut shots) = (Vec::new(), None, Instant::now(), vec![0.3, 0.5, 0.7]);
            loop {
                pump();
                let _ = unsafe { DwmFlush() };
                let dt = last.elapsed().as_secs_f32().min(0.034);
                last = Instant::now();
                if !g.step(&dev, Some(&mut stage), None, dt, 1.0) {
                    break;
                }
                steps.push(last.elapsed().as_secs_f32() * 1000.0);
                if seen.is_none() && !matches!(g.act, Act::Waits(_)) {
                    seen = Some(from.elapsed());
                }
                let done = if into { g.p } else { 1.0 - g.p };
                if shots.first().is_some_and(|s| done >= *s) && matches!(g.act, Act::Bends { .. }) {
                    take(&format!("{}-{}", if into { "1-into" } else { "2-out" }, shots.remove(0)));
                    last = Instant::now();
                }
            }
            drop(g);
            steps.sort_by(f32::total_cmp);
            println!("into {into}: seen after {seen:?}, over after {:?}; {} steps, usually {:.2} ms, at most {:.2}", from.elapsed(), steps.len(), steps[steps.len() / 2], steps[steps.len() - 1]);
            wait(250);
            assert_eq!(winwatch::is_minimised(window), into);
        }
        let after = take("3-back");
        let _ = child.kill();
        let other = before.chunks_exact(4).zip(after.chunks_exact(4)).filter(|(a, b)| a[..3].iter().zip(&b[..3]).any(|(a, b)| a.abs_diff(*b) > 24)).count();
        println!("pixels unlike before: {other}");
        unsafe {
            let _ = DestroyWindow(back.0);
            let _ = DestroyWindow(dock.0);
        }
    }
}
