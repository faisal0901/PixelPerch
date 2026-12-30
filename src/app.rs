//! App: owns config, devices, the island visual, panels and the tray; reacts
//! to window messages and `AppEvent`s on the UI thread.
//!
//! By default the closed island lets clicks through and opens on hover.
//! In click mode only the visible island takes clicks. The cursor poll
//! still follows the pointer between monitors.

use std::sync::mpsc::Receiver;

use windows::Foundation::Numerics::Vector2;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::Input::Ime::{GCS_COMPSTR, GCS_RESULTSTR, IME_COMPOSITION_STRING, ISC_SHOWUICOMPOSITIONWINDOW, ImmGetCompositionStringW, ImmGetContext, ImmReleaseContext};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VIRTUAL_KEY, VK_BACK, VK_LWIN};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, HWND_TOPMOST, KillTimer, PostMessageW, RegisterWindowMessageW, SW_HIDE, SW_SHOWNOACTIVATE,
    SPI_SETDESKWALLPAPER, SW_SHOWNORMAL, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetTimer, SetWindowPos, ShowWindow, WM_CAPTURECHANGED, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_ENDSESSION, WM_SETTINGCHANGE, WM_LBUTTONDOWN,
    WM_LBUTTONUP,
    DefWindowProcW, WM_CHAR, WM_CLIPBOARDUPDATE, WM_IME_COMPOSITION, WM_IME_ENDCOMPOSITION, WM_IME_SETCONTEXT, WM_IME_STARTCOMPOSITION, WM_CLOSE, WM_HOTKEY, WM_KEYDOWN, WM_MOUSEMOVE, WM_SYSCHAR, WM_SYSKEYUP, WM_MOUSEWHEEL, WM_MOUSEHWHEEL, WM_RBUTTONUP, WM_TIMER,
};
use windows::core::{HSTRING, Result, w};

use crate::i18n::{tr, trf};
use crate::config::{self, ClockDate, Config, ConfigHolder, Dodge, FollowMode, IslandSide};
use crate::events::{
    AppEvent, EventSender, WM_APP_ANIM_DONE, WM_APP_EVENT, WM_APP_FOREGROUND, WM_APP_FRAME, WM_APP_GPU_LOST, WM_APP_PICKER, WM_APP_PREVIEW, WM_APP_QUIT, WM_APP_SHOW, WM_APP_TRAY,
};
use crate::ui::painter::mirror_x;
use crate::layout::{RectF, RectI, SizeClass, body_dip, corner_radius, frame_rect, island_rect, island_size_dip, nearest_edge};
use crate::log;
use crate::monitors::{self, MonitorInfo};

use crate::music::panel::MusicPanel;
use crate::panels::{Countdown, Ctx, Panel, PanelId, panel_order};
use crate::popups::sources::{self, AudioWatch, BluetoothWatch, WifiWatch};
use crate::popups::volume_keys::{self, VolumeKeys};
use crate::setup::identity::Outcome;
use crate::popups::{self as popup, PopupKind, PopupQueue};
use crate::preview::{Preview, Signal};
use crate::presence::{HoverDwell, Presence, ToggleDecision, catch_beside, catch_zone, closed_click_through, hover_zone, opens_on_hover, presence, rest_size, toggle_action, unseen};
use crate::render::device::RenderDevice;
use crate::render::island::{Cut, IslandVisual};
use crate::render::shoulder::Edge;
use crate::search::panel::SearchAction;
use crate::taskbar::{self, clock};
use crate::tools::{self, News, capture, picker::{self, Picked, Picker}};
use crate::ui::hit::{Action, HitRegion, drag_action, drag_out, hit_test};
use crate::ui::painter::{Align, Painter, TextCache, TextStyle, draw_on};
use crate::ui::stand;
use crate::ui::tabs::{RAIL_W, TAB_ROW_HEIGHT, TabSlide, TabWheel, draw_rail, draw_tabs, draw_update, step_tab};
use crate::ui::touch::{self, Lift, TouchDrag};
use crate::update::{self, Finished, Status};
use crate::window::tray::{Tray, TrayCommand};
use crate::window::hotkeys::{Hotkeys, JOBS, Job, Refused};
use crate::window::{foreground, overlay};

/// How strong the highlight under the pointer is (alpha of the text colour).
const HOVER_ALPHA: u8 = 0x1C;

const TIMER_COLLAPSE: usize = 1;
const TIMER_POLL: usize = 2;
const TIMER_POPUP: usize = 3;
/// Twice a second while the open panel shows something that moves (seek bar, lyrics).
const TIMER_TICK: usize = 4;
/// Waits after a clipboard change before reading it, so the copying app
/// can finish writing (reading at once makes its write fail).
const TIMER_CLIP: usize = 5;
const CLIP_SETTLE_MS: u32 = 150;
/// The pointer on its way to a scroll bar passes an island at the side of the
/// screen: it has to rest there a little longer.
const SIDE_DWELL_MS: u32 = 200;
/// Close to the middle of an edge a carried island goes to the middle (DIP).
const PULL_DIP: f32 = 45.0;
/// A question stays so long after the pointer was last on it.
const ASK_HOLD_MS: u64 = 3000;
/// Windows' volume popup can come a little after ours.
const OSD_AWAY_MS: u64 = 2500;
/// The idle island's clock moves on.
const TIMER_IDLE: usize = 6;
/// Now and then, with "Change every day" on: is there a new wallpaper?
const TIMER_DAILY: usize = 7;
/// The file preview follows the selection.
const TIMER_PREVIEW: usize = 8;
/// The island closes before a screenshot asked for in it.
const TIMER_SHOT: usize = 9;
const SHOT_WAIT_MS: u32 = 450;
const GLYPH_UPDATE: char = '\u{E896}';
const GLYPH_BELL_OFF: char = '\u{E7ED}';
/// Windows have settled after another one came to the front.
const TIMER_SETTLE: usize = 11;
const SETTLE_MS: u32 = 400;
/// A browser can finish going fullscreen late: look again a few times after
/// each window event, then rest.
const TIMER_RECHECK: usize = 12;
const RECHECK_MS: u32 = 500;
const RECHECK_LOOKS: u32 = 6;
/// Asks again for keys another program had.
const TIMER_KEYS: usize = 10;
/// A second look at the work area: Windows can finish moving it a little later.
const TIMER_AREA: usize = 13;
/// Windows has changed its colours: a look at the accent once they have settled.
const TIMER_ACCENT: usize = 15;
/// The graphics device is gone: starts again once there is one (#189).
const TIMER_GPU: usize = 17;
const GPU_CHECK_MS: u32 = 2000;
/// The island has been closed for a while: spare memory goes back.
const TIMER_REST: usize = 16;
/// How long after it closes (and after the start).
const REST_MS: u32 = 15_000;
const ACCENT_WAIT_MS: u32 = 300;
/// One-shot timer for the next synced lyric line on the closed island.
const TIMER_LYRIC: usize = 18;
/// The pointer moving over a scrolling tab wakes its bar this often at most (ms).
const BAR_WAKE_MS: u64 = 500;
const AREA_AGAIN_MS: u32 = 400;
/// Room between a bar along the top and the island below it (DIP): more
/// than a dock grows under the pointer.
const BAR_CLEAR_DIP: f32 = 6.0;
/// How far below such a bar the closed island catches the pointer (DIP).
const BAR_CATCH_DIP: f32 = 30.0;
/// How near the top edge the pointer makes a hidden island look again (DIP).
const HIDDEN_RECHECK_BAND_DIP: f32 = 40.0;
const DAILY_MS: u32 = 30 * 60_000;
/// The idle island's text (DIP), and the gap between time and day.
const IDLE_TEXT: f32 = 12.5;
const IDLE_GAP: f32 = 8.0;
/// Room kept at each end of the closed clock.
const IDLE_PAD: f32 = 8.0;
/// The clock gets this much smaller at most before the day is left out.
const IDLE_MIN_SCALE: f32 = 0.82;
/// Pointer travel (DIP) with the button down that turns a click into a drag.
const DRAG_START_DIP: f32 = 6.0;
/// Live activity on the closed island: art at the left, bars at the right (DIP).
const LIVE_ART: f32 = 22.0;
const LIVE_BARS_W: f32 = 19.5;
const LIVE_BARS_H: f32 = 14.0;
const LIVE_PAD: f32 = 7.0;
const WM_INPUT: u32 = 0x00FF;
const WM_POWERBROADCAST: u32 = 0x0218;
/// Cursor poll while the island is visible: hover dwell and monitor follow.
const POLL_MS: u32 = 100;
/// From Win32_UI_Controls; defined here to avoid pulling in that whole feature.
const WM_MOUSELEAVE: u32 = 0x02A3;
/// One wheel notch: a finger's swipe turns the tabs by this much.
const WHEEL_NOTCH: i32 = 120;
/// Content fades: out fast when closing, in once the shape has mostly grown.
const FADE_OUT_MS: i64 = 90;
const FADE_IN_MS: i64 = 160;
const FADE_IN_DELAY_MS: i64 = 90;

pub struct App {
    pub cfg: ConfigHolder,
    started: std::time::Instant,
    /// The graphics device is gone, and a new start waits for one.
    gpu_lost: bool,
    config_text: String,
    tx: EventSender,
    rx: Receiver<AppEvent>,
    dev: RenderDevice,
    visual: IslandVisual,
    /// The music's colour the island is tinted with, while it plays.
    tinted: Option<crate::config::Rgba>,
    /// Whether the island is solid now (see `solid_closed`).
    solid_now: bool,
    text: TextCache,
    monitor: MonitorInfo,
    monitor_count: usize,
    size: SizeClass,
    presence: Presence,
    dwell: HoverDwell,
    /// Where the window currently is (physical px).
    window_rect: RectI,
    /// Where the island is heading (physical px).
    target_rect: RectI,
    /// An interrupted spring also posts a completion. Only the last one can restore the clip.
    shape_animations: usize,
    shrinking: bool,
    /// Where the island may sit: the screen less any bar along its top.
    area: RectI,
    /// The strip Windows keeps free for the island, when it does (#28).
    reserved: Option<RectI>,
    paused: bool,
    polling: bool,
    tracking_leave: bool,
    collapse_pending: bool,
    panels: Vec<Box<dyn Panel>>,
    active: usize,
    hits: Vec<HitRegion>,
    /// What the pointer is over in the open island, lit by the compositor.
    hover: crate::ui::hover::Hover,
    /// Where the wheel is taking the open tab's scroll, and the display's beat
    /// that moves it (only while it moves).
    glide: crate::ui::glide::Glide,
    frames: Option<crate::ui::glide::Frames>,
    last_frame: Option<std::time::Instant>,
    /// Where the glide was when the tab was last drawn.
    glide_drawn: f32,
    /// How the open tab scrolls, from its last drawing, and where its bar is.
    scroll: Option<crate::ui::scroll::ScrollInfo>,
    /// The bar being dragged: how far into the thumb it was taken.
    bar_drag: Option<f32>,
    bar_shown: Option<RectF>,
    /// When the bar last woke (ms): moving over the tab wakes it at most this often.
    bar_woke: u64,
    /// The seek bar being dragged (DIP rect), while the button is down.
    /// A slider or seek bar being dragged: its rect and its action.
    dragging: Option<(RectF, Action)>,
    /// Looks left before the re-check timer stops.
    recheck_looks: u32,
    /// A tab pressed in the top row: which, where, and whether it has moved.
    tab_drag: Option<(PanelId, f32, bool)>,
    /// The island is taken hold of, and perhaps carried.
    carry: Option<Carry>,
    #[cfg(test)]
    pretend: Option<POINT>,
    /// The window covers the screen, while the island is carried and until it
    /// has settled at its new place.
    wide: bool,
    /// Something that can be dragged out is pressed (DIP point): moving
    /// 6 DIP does this.
    press: Option<(f32, f32, Action)>,
    /// The wheel over the tabs (or sideways) going from tab to tab.
    tab_wheel: TabWheel,
    tab_slide: TabSlide,
    /// A finger on the open island, from touch-down to lift.
    touch: Option<TouchDrag>,
    /// The active panel follows the pointer until the button is up.
    pressed_in: bool,
    /// The first half of a character that comes in two.
    half_char: Option<u16>,
    /// What a keyboard that composes (Vietnamese Telex, Chinese, Japanese) is
    /// still putting together, as typed into the field so far.
    ime_typed: String,
    popups: PopupQueue,
    /// Popups that wait until the island can show them.
    waiting: Vec<PopupKind>,
    /// The question an agent waits with, by its number.
    asked: Option<u64>,
    /// A phone's question that is waited for.
    phone_asked: Option<u64>,
    /// The last minute that is being shown, and whether the notch was paused
    /// before it.
    off_warned: Option<u64>,
    off_paused: bool,
    audio: Option<AudioWatch>,
    bluetooth: Option<BluetoothWatch>,
    /// Wi-Fi networks joined and left, while their popup is on (#74).
    wifi: Option<WifiWatch>,
    /// Holds the volume keys so only the notch shows the volume popup.
    volume_keys: Option<VolumeKeys>,
    /// Opened from elsewhere: give the pointer until this tick (ms) to arrive.
    held_until: Option<u64>,
    brightness: Option<windows::Win32::System::Power::HPOWERNOTIFY>,
    /// The first brightness broadcast after registering is the current value.
    brightness_primed: bool,
    caps_registered: bool,
    hotkeys: Hotkeys,
    refused: Refused,
    preview: Option<Preview>,
    picker: Option<Picker>,
    /// The screenshot waiting for the island to close is of the whole screen.
    shot_whole: bool,
    /// The wallpaper section a new picture comes from every day.
    daily_from: Option<crate::wallpaper::sources::Section>,
    /// The calendar was opened for want of music, not picked.
    stood_in: bool,
    tray: Tray,
    taskbar_created: u32,
    /// Whether game mode was on when the island last looked.
    in_game: bool,
    /// The program last in front, to ask only once whether it is a game.
    front_pid: u32,
    /// Hears the music for the bars, while they can be seen.
    listener: Option<crate::music::listen::Listener>,
    /// Whether the island glows for heat, and whether the key to Low is ours.
    heat: (bool, bool),
    /// Single-instance mutex; released early on Restart.
    mutex: HANDLE,
}

/// Corner radius (px), whether the top is flush with the screen edge, and
/// shoulder width (px) for a state.
/// Whether an event that changed the panels needs the island redrawn. The slim
/// line only shows the music colour, so it redraws just when that changes.
fn needs_redraw(size: SizeClass, changed: bool, before: Option<crate::config::Rgba>, after: Option<crate::config::Rgba>) -> bool {
    changed && (size != SizeClass::Slim || before != after)
}

fn shape_of(island: &crate::config::IslandCfg, size: SizeClass, scale: f32) -> (f32, Option<crate::render::shoulder::Edge>, f32) {
    let hang = island.shape == crate::config::Shape::Hanging || size == SizeClass::Slim;
    let edge = hang.then_some(match island.side {
        IslandSide::Top => Edge::Top,
        IslandSide::Left => Edge::Left,
        IslandSide::Right => Edge::Right,
    });
    (corner_radius(island, size, scale), edge, crate::layout::shoulder_dip(island, size) * scale)
}

/// Whether the island brings its window in front of other topmost windows
/// at `size`: open or with a popup, a top bar shown since (a dock sliding
/// out, Windows' taskbar) would cover it, but never over a game (#37).
fn comes_to_front(size: SizeClass, game_holds_screen: bool) -> bool {
    !game_holds_screen && (size == SizeClass::Expanded || size.is_popup())
}

/// The button is down on the island's handle, or on the closed island.
#[derive(Clone, Copy)]
struct Carry {
    /// Where on the screen (px).
    from: POINT,
    /// It has gone far enough to be more than a shaky click.
    lifted: bool,
}

/// What fills the closed island between the cover and the bars while
/// something plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LiveMiddle {
    Title,
    Clock,
    Empty,
}

/// The wider island shows the song; the narrow one the time, if chosen (#57).
fn live_middle(size: SizeClass, clock: bool) -> LiveMiddle {
    match (size, clock) {
        (SizeClass::Music, _) => LiveMiddle::Title,
        (_, true) => LiveMiddle::Clock,
        (_, false) => LiveMiddle::Empty,
    }
}

/// Between the cover and the moving bars: where the song's title goes.
fn live_title_area(full: RectF) -> RectF {
    const GAP: f32 = 9.0;
    let x = full.x + LIVE_PAD + LIVE_ART + GAP;
    let end = full.x + full.w - LIVE_PAD - 4.0 - LIVE_BARS_W - GAP;
    RectF { x, w: (end - x).max(0.0), ..full }
}

/// The subtitle line on the wider closed music island: the active lyric when
/// available, otherwise the artist.
fn live_subtitle(l: &crate::panels::Live) -> &str {
    l.lyric.as_deref().filter(|s| !s.is_empty()).unwrap_or(&l.artist)
}

/// One-shot wait (ms) until the closed island's next lyric line, only while
/// closed in `SizeClass::Music`, visible, not paused, and playing.
fn closed_lyric_delay(size: SizeClass, paused: bool, presence: Presence, live: Option<&crate::panels::Live>) -> Option<u32> {
    if size != SizeClass::Music || paused || presence == Presence::Hidden {
        return None;
    }
    live.filter(|l| l.playing)?.next_lyric_ms
}

/// The song's title over its artist (or current synced lyric), each cut short with "…".
fn draw_live_title(p: &mut Painter, area: RectF, l: &crate::panels::Live, theme: &crate::config::Theme) {
    let mid = area.y + area.h / 2.0;
    let title = TextStyle { size: 12.0, weight: 600, color: theme.text, ..TextStyle::default() };
    let sub = live_subtitle(l);
    if sub.is_empty() {
        p.text(&l.title, RectF { y: mid - 8.0, h: 16.0, ..area }, &title);
        return;
    }
    p.text(&l.title, RectF { y: mid - 15.0, h: 15.0, ..area }, &title);
    let artist = TextStyle { size: 11.0, color: theme.subtext, ..TextStyle::default() };
    p.text(sub, RectF { y: mid, h: 14.0, ..area }, &artist);
}

/// The unread count on the closed island (#73): small, in the accent colour.
const STRIP_BADGE_H: f32 = 13.0;
const STRIP_BADGE_TEXT: f32 = 8.5;
/// Dark text on the accent, as on the island's accent buttons.
const STRIP_BADGE_INK: crate::config::Rgba = crate::config::Rgba(0x10, 0x10, 0x12, 0xFF);

/// A badge whose text is `text_w` wide, from `x`, centred on the line at `mid`.
fn strip_badge_rect(x: f32, mid: f32, text_w: f32) -> RectF {
    let w = (text_w + 6.0).max(STRIP_BADGE_H);
    RectF { x, y: mid - STRIP_BADGE_H / 2.0, w, h: STRIP_BADGE_H }
}

fn strip_badge_style() -> TextStyle {
    TextStyle { size: STRIP_BADGE_TEXT, weight: 700, color: STRIP_BADGE_INK, align: Align::Center, ..TextStyle::default() }
}

/// How wide an indicator is drawn: `glyph_w` for a glyph, else its badge.
fn indicator_width(p: &mut Painter, ind: &crate::panels::StripIndicator, glyph_w: f32) -> f32 {
    match &ind.badge {
        Some(n) => strip_badge_rect(0.0, 0.0, p.text_width(n, &strip_badge_style()).ceil()).w,
        None => glyph_w,
    }
}

/// An indicator in `slot`: its glyph at `size`, or its count as a badge.
fn draw_indicator(p: &mut Painter, ind: &crate::panels::StripIndicator, slot: RectF, size: f32, accent: crate::config::Rgba) {
    match &ind.badge {
        Some(n) => {
            let st = strip_badge_style();
            let r = strip_badge_rect(slot.x, slot.y + slot.h / 2.0, p.text_width(n, &st).ceil());
            p.round_rect(r, STRIP_BADGE_H / 2.0, accent);
            p.text(n, r, &st);
        }
        None => p.icon(ind.glyph, slot, size, ind.color),
    }
}

/// The closed island with nothing going on: the time, the day (or what is
/// left of a running timer), and a dot for unread notifications.
fn draw_idle(p: &mut Painter, area: RectF, theme: &crate::config::Theme, date: ClockDate, dot: Option<crate::panels::StripIndicator>, countdown: Option<Countdown>, scale: f32) {
    let time = clock::clock_text().0;
    let soft_color = if countdown.is_some() { theme.accent } else { theme.subtext };
    let sign = countdown.as_ref().and_then(|c| c.glyph);
    let day = countdown.map_or_else(|| clock::day_text(date), |c| c.text);
    let base_text = IDLE_TEXT * scale;
    let base_gap = IDLE_GAP * scale;
    let base_pad = IDLE_PAD * scale;
    let bold = TextStyle { size: base_text, weight: 600, color: theme.text, ..TextStyle::default() };
    let soft = TextStyle { size: base_text, color: soft_color, ..TextStyle::default() };
    let mark = match &dot {
        Some(d) => indicator_width(p, d, 12.0 * scale) + 2.0,
        None => 0.0,
    };
    let width = |p: &mut Painter, s: &str, st: &TextStyle| p.text_width(s, st).ceil() + 1.0;
    let sign_w = if sign.is_some() { 16.0 * scale } else { 0.0 };
    let (tw, dw) = (width(p, &time, &bold), if day.is_empty() { 0.0 } else { width(p, &day, &soft) + sign_w });
    // Longer words in some languages: smaller, then without the day (#47).
    let (k, show_day) = idle_fit_scaled(area.w, tw, dw, mark, base_gap, base_pad);
    let (bold, soft) = (TextStyle { size: base_text * k, ..bold }, TextStyle { size: base_text * k, ..soft });
    let tw = width(p, &time, &bold);
    let sign_w = sign_w * k;
    let (gap, dw) = if show_day { (base_gap * k, width(p, &day, &soft) + sign_w) } else { (0.0, 0.0) };
    let x = area.x + ((area.w - tw - gap - dw - mark) / 2.0).max(base_pad);
    p.text(&time, RectF { x, y: area.y, w: tw, h: area.h }, &bold);
    if show_day {
        if let Some(g) = sign {
            p.icon(g, RectF { x: x + tw + gap, y: area.y, w: sign_w - 4.0 * k, h: area.h }, 11.0 * scale * k, soft_color);
        }
        p.text(&day, RectF { x: x + tw + gap + sign_w, y: area.y, w: dw - sign_w, h: area.h }, &soft);
    }
    if let Some(d) = dot {
        draw_indicator(p, &d, RectF { x: x + tw + gap + dw + 2.0, y: area.y, w: mark - 2.0, h: area.h }, 9.0 * scale, theme.accent);
    }
}

/// How the closed clock fits in `w`: the text's scale, and whether the day
/// still shows. `tw` and `dw` are the time's and day's widths at full size.
fn idle_fit(w: f32, tw: f32, dw: f32, mark: f32) -> (f32, bool) {
    idle_fit_scaled(w, tw, dw, mark, IDLE_GAP, IDLE_PAD)
}

fn idle_fit_scaled(w: f32, tw: f32, dw: f32, mark: f32, gap: f32, pad: f32) -> (f32, bool) {
    let room = w - 2.0 * pad;
    // Only the time is wanted (#163).
    if dw <= 0.0 {
        return ((room / (tw + mark)).min(1.0), false);
    }
    let all = tw + gap + dw + mark;
    if all <= room {
        return (1.0, true);
    }
    let k = room / all;
    if k >= IDLE_MIN_SCALE {
        return (k, true);
    }
    ((room / (tw + mark)).min(1.0), false)
}

fn make_panel(id: PanelId, tx: &EventSender) -> Box<dyn Panel> {
    match id {
        PanelId::Music => Box::new(MusicPanel::new(tx.clone())),
        PanelId::Game => Box::new(crate::game::panel::GamePanel::new(tx)),
        PanelId::Ai => Box::new(crate::agent::panel::AgentPanel::new()),
        PanelId::Calendar => Box::new(crate::calendar::panel::CalendarPanel::new(tx)),
        PanelId::Todo => Box::new(crate::todo::panel::TodoPanel::new()),
        PanelId::Notes => Box::new(crate::notes::panel::NotesPanel::new()),
        PanelId::Shelf => Box::new(crate::shelf::panel::ShelfPanel::new()),
        PanelId::Send => Box::new(crate::send::panel::SendPanel::new()),
        PanelId::ScreenTime => Box::new(crate::screentime::panel::TimePanel::new(tx)),
        PanelId::Widgets => Box::new(crate::widgets::panel::WidgetsPanel::new()),
        PanelId::Wallpapers => Box::new(crate::wallpaper::panel::WallPanel::new()),
        PanelId::Search => Box::new(crate::search::panel::SearchPanel::new()),
        PanelId::Tools => Box::new(tools::panel::ToolsPanel::new()),
        PanelId::TaskMgr => Box::new(crate::taskmgr::panel::TaskPanel::new()),
        PanelId::Clipboard => Box::new(crate::clipboard::panel::ClipPanel::new()),
        PanelId::Notifications => Box::new(crate::notifications::panel::NotifPanel::new(tx)),
        PanelId::Controls => Box::new(crate::controls::panel::ControlsPanel::new(tx)),
    }
}

/// The tab the island opens on: a notification's own while one shows, and the
/// agent's once it says that it is done.
fn tab_on_open(popup: Option<&PopupKind>, ids: &[PanelId], active: usize) -> usize {
    match popup {
        Some(PopupKind::Notification { .. }) => ids.iter().position(|i| *i == PanelId::Notifications).unwrap_or(active),
        Some(PopupKind::Agent { .. } | PopupKind::Ask(_)) => ids.iter().position(|i| *i == PanelId::Ai).unwrap_or(active),
        Some(PopupKind::Phone(_)) => ids.iter().position(|i| *i == PanelId::Send).unwrap_or(active),
        Some(PopupKind::Off(_)) => ids.iter().position(|i| *i == PanelId::Controls).unwrap_or(active),
        _ => active,
    }
}

/// The app (its id and name) a click on `popup` opens: a notification's,
/// when known.
fn app_of_popup(popup: Option<&PopupKind>) -> Option<(&str, &str)> {
    match popup {
        Some(PopupKind::Notification { aumid, app, .. }) if !aumid.is_empty() => Some((aumid, app)),
        _ => None,
    }
}

fn panel_ids(cfg: &Config) -> Vec<PanelId> {
    // The dock's battery opens Windows' quick settings instead.
    let windows_quick = cfg.taskbar.enabled && cfg.taskbar.battery == crate::config::BatteryOpens::Windows;
    let order: Vec<PanelId> = panel_order(&cfg.panels).into_iter().filter(|id| !(windows_quick && *id == PanelId::Controls)).collect();
    if order.is_empty() { vec![PanelId::Music] } else { order }
}

/// Whether the tray icon shows: the setting, or the dock is off. With the
/// dock off there is no other menu, so the icon is the way to Settings,
/// Pause, Restart and Quit. A preview dock counts as on: its menu is there.
/// Without it, a right-click on the island (or the dock) has its menu.
fn tray_visible(cfg: &Config) -> bool {
    cfg.general.show_tray_icon
}

/// Builds panels in config order, reusing existing ones (they keep their
/// state and background services).
fn arrange_panels(ids: &[PanelId], mut old: Vec<Box<dyn Panel>>, tx: &EventSender) -> Vec<Box<dyn Panel>> {
    ids.iter()
        .map(|id| match old.iter().position(|p| p.id() == *id) {
            Some(i) => old.swap_remove(i),
            None => make_panel(*id, tx),
        })
        .collect()
}

fn read_config_text() -> String {
    std::fs::read_to_string(config::config_path()).unwrap_or_default()
}

impl App {
    pub fn new(cfg: Config, tx: EventSender, rx: Receiver<AppEvent>, mutex: HANDLE) -> Result<Self> {
        let hwnd = tx.hwnd();
        let dev = RenderDevice::new()?;
        let mut visual = IslandVisual::new(&dev, hwnd)?;
        visual.content_from_island();
        visual.set_theme(cfg.active_theme())?;
        let monitor = choose_monitor(&cfg).unwrap_or(MonitorInfo {
            id: String::new(),
            rect: RectI { left: 0, top: 0, right: 1920, bottom: 1080 },
            scale: 1.0,
            primary: true,
        });
        let tray = Tray::add(hwnd, tray_visible(&cfg));
        let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        crate::calendar::feeds::set_notes(cfg.calendar.notes);
        crate::music::session::set_player(&cfg.music.player);
        let panels = arrange_panels(&panel_ids(&cfg), Vec::new(), &tx);
        config::watch::spawn(config::data_dir(), tx.clone());
        crate::render::lost::tell(hwnd);
        let mut app = App {
            started: std::time::Instant::now(),
            gpu_lost: false,
            cfg: ConfigHolder { current: cfg },
            config_text: read_config_text(),
            tx,
            rx,
            dev,
            visual,
            tinted: None,
            solid_now: false,
            text: TextCache::default(),
            monitor,
            monitor_count: monitors::enumerate().len(),
            size: SizeClass::Collapsed,
            presence: Presence::Normal,
            dwell: HoverDwell::default(),
            window_rect: RectI::default(),
            target_rect: RectI::default(),
            shape_animations: 0,
            shrinking: false,
            area: RectI::default(),
            reserved: None,
            paused: false,
            polling: false,
            tracking_leave: false,
            collapse_pending: false,
            panels,
            active: 0,
            hits: Vec::new(),
            hover: Default::default(),
            glide: Default::default(),
            frames: None,
            last_frame: None,
            glide_drawn: 0.0,
            scroll: None,
            bar_drag: None,
            bar_shown: None,
            bar_woke: 0,
            dragging: None,
            recheck_looks: 0,
            tab_drag: None,
            carry: None,
            #[cfg(test)]
            pretend: None,
            wide: false,
            press: None,
            tab_wheel: TabWheel::default(),
            tab_slide: TabSlide::default(),
            touch: None,
            pressed_in: false,
            half_char: None,
            ime_typed: String::new(),
            popups: PopupQueue::default(),
            asked: None,
            phone_asked: None,
            off_warned: None,
            off_paused: false,
            waiting: Vec::new(),
            audio: None,
            bluetooth: None,
            wifi: None,
            volume_keys: None,
            held_until: None,
            brightness: None,
            brightness_primed: false,
            caps_registered: false,
            hotkeys: Hotkeys::default(),
            refused: Refused::default(),
            preview: None,
            picker: None,
            shot_whole: false,
            daily_from: None,
            stood_in: false,
            tray,
            taskbar_created,
            in_game: false,
            front_pid: 0,
            listener: None,
            heat: (false, false),
            mutex,
        };
        app.resize_content()?;
        taskbar::sync(&app.cfg.current, &app.dev, &app.tx);
        app.update_foreground_watch();
        app.presence = app.compute_presence();
        app.place(app.rest_size(), false)?;
        app.redraw();
        app.apply_visibility();
        app.update_sources();
        popup::osd::watch();
        app.tell_tabs();
        crate::shelf::drop::accept(hwnd, app.tx.clone());
        if let Err(e) = crate::clipboard::watch::listen(hwnd) {
            log::debug(&format!("clipboard listener failed: {e}"));
        }
        app.apply_autostart();
        app.look_at_wallpaper(false);
        match update::finish() {
            Some(Finished::New) => app.note(GLYPH_UPDATE, tr("Updated"), &trf("This is PixelPerch {}", &[&env!("CARGO_PKG_VERSION")])),
            Some(Finished::Not) => app.push_popup(PopupKind::Error(tr("The update couldn't be put in place. Nothing has changed.").into())),
            None => {}
        }
        Ok(app)
    }

    /// Starts/stops popup sources to match `popups.*` flags.
    fn update_sources(&mut self) {
        let p = self.cfg.current.popups.clone();
        let hwnd = self.hwnd();
        let t = &self.cfg.current.taskbar;
        if p.volume || p.mic || (t.enabled && t.mic) {
            if self.audio.is_none() {
                self.audio = AudioWatch::new(self.tx.clone())
                    .inspect_err(|e| log::debug(&format!("audio watch failed: {e}")))
                    .ok();
            }
        } else {
            self.audio = None;
        }
        if p.caps_lock != self.caps_registered {
            if p.caps_lock {
                self.caps_registered = sources::register_caps_lock(hwnd).is_ok();
            } else {
                sources::unregister_caps_lock();
                self.caps_registered = false;
            }
        }
        if p.brightness && self.brightness.is_none() {
            self.brightness_primed = false;
            self.brightness = sources::register_brightness(hwnd);
        } else if !p.brightness {
            if let Some(h) = self.brightness.take() {
                sources::unregister_brightness(h);
            }
        }
        if p.bluetooth || p.bluetooth_gone {
            if self.bluetooth.is_none() {
                self.bluetooth = BluetoothWatch::new(self.tx.clone())
                    .inspect_err(|e| log::debug(&format!("bluetooth watch failed: {e}")))
                    .ok();
            }
        } else {
            self.bluetooth = None;
        }
        if p.wifi {
            if self.wifi.is_none() {
                self.wifi = WifiWatch::new(self.tx.clone()).inspect_err(|e| log::debug(&format!("wifi watch failed: {e}"))).ok();
            }
        } else {
            self.wifi = None;
        }
        if p.volume {
            if self.volume_keys.is_none() {
                self.volume_keys = VolumeKeys::start().inspect_err(|e| log::debug(e)).ok();
            }
        } else {
            self.volume_keys = None;
        }
        self.update_volume_keys();
        self.update_daily();
        self.rest_later();
        update::sync(self.cfg.current.general.updates, &self.tx);
        self.update_hotkeys();
        if !self.cfg.current.preview.enabled {
            self.preview = None;
        } else if self.preview.is_none() {
            self.preview = Some(Preview::start(self.tx.clone(), TIMER_PREVIEW));
        }
    }

    /// Asks Windows for the keys in the settings.
    fn update_hotkeys(&mut self) {
        let hwnd = self.hwnd();
        crate::game::panel::set_key(self.cfg.current.game.key);
        crate::screentime::report::set(&self.cfg.current.screentime);
        let mut refused = Vec::new();
        for job in JOBS {
            let has = |id| self.panels.iter().any(|p| p.id() == id);
            let key = match job {
                Job::Search if has(PanelId::Search) => self.cfg.current.search.key,
                Job::Screenshot if has(PanelId::Tools) => self.cfg.current.screenshots.key,
                Job::ToggleIsland => self.cfg.current.island.key,
                Job::Game if has(PanelId::Game) => self.cfg.current.game.key,
                Job::Cool if self.heat.1 => self.cfg.current.game.cool_key,
                _ => Default::default(),
            };
            let ours = self.hotkeys.set(hwnd, job, key);
            if job == Job::Cool {
                // Another program's: then only the tab offers it, and nobody is told.
                crate::game::panel::set_cool_key(if ours { key } else { Default::default() });
            } else if !ours {
                refused.push(key);
            }
        }
        for key in self.refused.note(&refused) {
            self.push_popup(PopupKind::Error(trf("{} is taken by another app. Pick other keys in Settings.", &[&key])));
        }
        unsafe {
            match self.refused.wait() {
                Some(ms) => {
                    SetTimer(Some(hwnd), TIMER_KEYS, ms, None);
                }
                None => {
                    let _ = KillTimer(Some(hwnd), TIMER_KEYS);
                }
            }
        }
    }

    fn toggle_island(&mut self) {
        match toggle_action(self.size == SizeClass::Expanded, self.paused) {
            ToggleDecision::Collapse => self.collapse(),
            ToggleDecision::Expand if self.presence != Presence::Hidden => {
                self.open_from_closed();
                if self.size == SizeClass::Expanded {
                    self.held_until = Some(Self::now_ms() + DOCK_HOLD_MS);
                }
            }
            ToggleDecision::Expand | ToggleDecision::Ignore => {}
        }
    }

    /// The search key: opens the Search tab ready to type, or closes it.
    fn toggle_search(&mut self) {
        let Some(idx) = self.panels.iter().position(|p| p.id() == PanelId::Search) else { return };
        if self.size == SizeClass::Expanded && self.active == idx && self.panels[idx].holds_open() {
            self.collapse();
            return;
        }
        if self.show_tab(PanelId::Search) {
            self.panel_action(&Action::Search(SearchAction::Focus));
        }
    }

    /// The screenshot key, or the Tools tab once the island has closed.
    fn take_shot(&mut self, whole: bool) {
        // Pressed again: never mind.
        if self.picker.take().is_some() {
            return;
        }
        let at = if whole { self.monitor.rect } else { capture::whole() };
        let grabbed = capture::grab(at).and_then(|shot| {
            if whole {
                capture::save(shot, self.tx.clone());
            } else {
                self.picker = Some(Picker::open(shot, self.hwnd(), &self.dev, &self.text, self.cfg.current.active_theme())?);
            }
            Ok(())
        });
        if let Err(e) = grabbed {
            log::debug(&format!("screenshot failed: {e}"));
            self.note(tools::panel::GLYPH_TROUBLE, tr("No screenshot"), tr("Windows didn't allow it just now"));
        }
    }

    fn on_picker(&mut self, s: picker::Signal, lparam: LPARAM) {
        let Some(p) = &mut self.picker else { return };
        let Some(end) = p.on_signal(s, lparam, &self.dev, &self.text, self.cfg.current.active_theme()) else { return };
        self.picker = None;
        if let Picked::Part(shot) = end {
            capture::save(shot, self.tx.clone());
        }
    }

    fn note(&mut self, glyph: char, title: &str, detail: &str) {
        self.push_popup(PopupKind::Note { glyph, title: title.into(), detail: detail.into() });
    }

    /// News for the Tools tab: what the island itself does about it.
    fn on_tool(&mut self, n: &News) {
        match n {
            News::DragIn => {
                self.select_tab(PanelId::Tools);
            }
            News::Files(_) => {
                if self.show_tab(PanelId::Tools) {
                    self.held_until = Some(Self::now_ms() + DOCK_HOLD_MS);
                }
            }
            News::Shot(Ok(s)) => {
                use crate::clipboard::watch::{Payload, write};
                let copied = self.cfg.current.screenshots.copy
                    && write(self.hwnd(), Payload::Image { png: &s.png, dib: &s.dib }).inspect_err(|e| log::debug(&format!("screenshot copy failed: {e}"))).is_ok();
                let detail = if copied { tr("Copied, and kept in the Tools tab") } else { tr("Kept in the Tools tab") };
                self.note(tools::panel::GLYPH_SHOT, tr("Screenshot taken"), detail);
            }
            News::Shot(Err(e)) => {
                log::debug(&format!("screenshot not kept: {e}"));
                self.note(tools::panel::GLYPH_TROUBLE, tr("No screenshot"), tr("It couldn't be saved"));
            }
            News::Shots(_) | News::Progress { .. } | News::Converted { .. } => {}
        }
    }

    /// Files dragged over the island: the shelf shows where to drop them.
    fn on_shelf(&mut self, n: &crate::shelf::News) {
        use crate::shelf::News;
        let (News::Over { x, y, .. } | News::Dropped { x, y, .. }) = n else { return };
        if !self.show_tab(PanelId::Shelf) {
            return;
        }
        if matches!(n, News::Dropped { .. }) {
            self.held_until = Some(Self::now_ms() + DOCK_HOLD_MS);
        }
        let s = self.monitor.scale;
        let (x, y) = ((x - self.target_rect.left) as f32 / s, (y - self.target_rect.top) as f32 / s);
        self.with_active(|p, _| p.on_hover(x, y));
    }

    /// Files dragged over the island for a phone.
    fn on_send(&mut self, n: &crate::send::News) {
        use crate::send::News;
        if matches!(n, News::Over { .. } | News::Dropped { .. }) && self.show_tab(PanelId::Send) && matches!(n, News::Dropped { .. }) {
            self.held_until = Some(Self::now_ms() + DOCK_HOLD_MS);
        }
    }

    /// Opens the island on a tab; false when it can't open now.
    fn show_tab(&mut self, id: PanelId) -> bool {
        if self.size == SizeClass::Expanded {
            self.select_tab(id);
        } else if let Some(idx) = self.panels.iter().position(|p| p.id() == id) {
            // Straight onto the tab (expanding opens it).
            self.active = idx;
            self.stood_in = false;
            self.expand();
        }
        self.size == SizeClass::Expanded && self.panels[self.active].id() == id
    }

    /// Looks for the picture of the day now and then while that is on.
    fn update_daily(&mut self) {
        let from = self.cfg.current.wallpapers.section();
        if from == self.daily_from {
            return;
        }
        self.daily_from = from;
        unsafe {
            if from.is_some() {
                SetTimer(Some(self.hwnd()), TIMER_DAILY, DAILY_MS, None);
                self.tx.send(AppEvent::DailyWallpaper);
            } else {
                let _ = KillTimer(Some(self.hwnd()), TIMER_DAILY);
            }
        }
    }

    /// The volume keys are ours exactly while the notch would show their
    /// popup; otherwise Windows handles them and shows its own.
    fn update_volume_keys(&self) {
        let shows = self.cfg.current.popups.volume
            && allows_island_action(self.paused, self.presence)
            && self.size != SizeClass::Expanded;
        volume_keys::set_taking(shows && self.volume_keys.is_some());
    }

    fn now_ms() -> u64 {
        unsafe { GetTickCount64() }
    }

    /// Queues a popup and shows it unless the island is open, hidden or paused.
    fn push_popup(&mut self, k: PopupKind) {
        if !allows_island_action(self.paused, self.presence) || self.size == SizeClass::Expanded {
            if k.can_wait() {
                self.waiting.push(k);
            }
            return;
        }
        let dur = self.cfg.current.popups.duration_ms as u64;
        if k.doubles_windows() {
            popup::osd::keep_away(dur.max(OSD_AWAY_MS));
        }
        self.popups.push(k, Self::now_ms(), dur);
        self.show_current_popup();
    }

    /// An agent's question comes out of the closed island, and goes once it has
    /// its answer, wherever that was given.
    fn sync_question(&mut self) {
        let now = self.panels.iter().find_map(|p| p.question());
        let id = now.as_ref().map(|q| q.id);
        if self.asked == id {
            return;
        }
        self.asked = id;
        self.waiting.retain(|k| !matches!(k, PopupKind::Ask(_)));
        let showed = self.popups.drop_questions();
        // In its own tab it stands in the chat.
        let there = self.size == SizeClass::Expanded && self.panels[self.active].id() == PanelId::Ai;
        match now {
            Some(q) if !there => self.push_popup(PopupKind::Ask(Box::new(q))),
            _ if showed => {
                // Answered there: the island doesn't open under the pointer.
                self.dwell.block_until_leave();
                self.show_current_popup();
            }
            _ => {}
        }
    }

    /// What a phone waits for came, or was answered.
    fn sync_phone(&mut self) {
        let now = self.panels.iter().find_map(|p| p.phone());
        let id = now.as_ref().map(|a| a.id);
        if self.phone_asked == id {
            return;
        }
        self.phone_asked = id;
        self.waiting.retain(|k| !matches!(k, PopupKind::Phone(_)));
        let showed = self.popups.drop_phone();
        let there = self.size == SizeClass::Expanded && self.panels[self.active].id() == PanelId::Send;
        match now {
            Some(a) if !there => self.push_popup(PopupKind::Phone(a)),
            _ if showed => {
                self.dwell.block_until_leave();
                self.show_current_popup();
            }
            _ => {}
        }
    }

    /// The PC's last minute begins, or was called off. It is shown whatever is on
    /// the screen: over a film too, and also when the notch is paused.
    fn sync_off(&mut self) {
        let now = self.panels.iter().find_map(|p| p.warning());
        let id = now.as_ref().map(|w| w.id);
        if self.off_warned == id {
            // Its seconds go on.
            if id.is_some() && matches!(self.popups.current(Self::now_ms()), Some(PopupKind::Off(_))) && self.size == SizeClass::Ask {
                self.redraw();
            }
            return;
        }
        self.off_warned = id;
        self.waiting.retain(|k| !matches!(k, PopupKind::Off(_)));
        let showed = self.popups.drop_off();
        match now {
            Some(w) => {
                if self.paused {
                    self.off_paused = true;
                    self.set_paused(false);
                }
                self.on_foreground();
                if self.size == SizeClass::Expanded {
                    // In its own tab it stands on the page.
                    if self.panels[self.active].id() == PanelId::Controls {
                        return;
                    }
                    self.collapse();
                }
                self.push_popup(PopupKind::Off(w));
            }
            None => {
                if showed {
                    self.dwell.block_until_leave();
                    self.show_current_popup();
                }
                if std::mem::take(&mut self.off_paused) {
                    self.set_paused(true);
                }
                self.on_foreground();
            }
        }
    }

    /// A click on the question's card: one of its buttons, or into the chat.
    fn answer_popup(&mut self, x: f32, y: f32) {
        use crate::agent::ask::Say;
        use crate::agent::panel::AgentAction;
        let action = hit_test(&self.hits, x, y).map(|h| h.action.clone());
        if matches!(self.popups.current(Self::now_ms()), Some(PopupKind::Phone(_))) {
            let Some(a @ Action::Send(_)) = &action else { return self.open_from_closed() };
            for p in self.panels.iter_mut().filter(|p| p.id() == PanelId::Send) {
                let mut ctx = Ctx { cfg: &self.cfg.current, tx: &self.tx, hwnd: self.tx.hwnd(), dev: &self.dev };
                p.on_action(a, &mut ctx);
            }
            return self.sync_phone();
        }
        if matches!(self.popups.current(Self::now_ms()), Some(PopupKind::Off(_))) {
            let Some(a @ Action::Ctl(crate::controls::panel::CtlAction::Off(_))) = &action else { return self.open_from_closed() };
            for p in self.panels.iter_mut().filter(|p| p.id() == PanelId::Controls) {
                let mut ctx = Ctx { cfg: &self.cfg.current, tx: &self.tx, hwnd: self.tx.hwnd(), dev: &self.dev };
                p.on_action(a, &mut ctx);
            }
            return self.sync_off();
        }
        let opens = !matches!(action, Some(Action::Agent(AgentAction::Answer(_, Say::Once | Say::No))));
        if let (Some(a), Some(i)) = (&action, self.panels.iter().position(|p| p.id() == PanelId::Ai)) {
            let mut ctx = Ctx { cfg: &self.cfg.current, tx: &self.tx, hwnd: self.tx.hwnd(), dev: &self.dev };
            self.panels[i].on_action(a, &mut ctx);
        }
        if opens { self.open_from_closed() } else { self.sync_question() }
    }

    /// The island can be seen again, closed: what has waited for that.
    fn show_waiting(&mut self) {
        for k in std::mem::take(&mut self.waiting) {
            self.push_popup(k);
        }
    }

    /// Shows the current popup (growing into popup size if needed) or, when
    /// none is left, returns to the closed island (or opens it if hovered).
    fn show_current_popup(&mut self) {
        let now = Self::now_ms();
        let showing = self.popups.current(now).map(PopupKind::size);
        let Some(size) = showing else {
            unsafe {
                let _ = KillTimer(Some(self.hwnd()), TIMER_POPUP);
            }
            if self.size.is_popup() {
                let answered = self.size == SizeClass::Ask;
                if !answered && opens_on_hover(self.cfg.current.island.open_on) && self.cursor_inside() {
                    self.expand();
                } else {
                    self.close_popup();
                }
            }
            return;
        };
        if self.size != size {
            let _ = self.visual.set_content_opacity(0.0);
            let _ = self.visual.set_bars(None);
            // A shrink (from the music's wider island) would show the popup at
            // its old place, on the left, until the shape settled.
            self.visual.snap_content_next_shape();
            if let Err(e) = self.place(size, true) {
                log::debug(&format!("popup place failed: {e}"));
                return;
            }
            self.redraw();
            let _ = self.visual.fade_content(1.0, FADE_IN_MS, FADE_IN_DELAY_MS);
        } else {
            // A notification can replace a passive popup of the same size.
            self.sync_closed_input(!self.shrinking);
            self.redraw();
        }
        if let Some(deadline) = self.popups.deadline() {
            let wait = deadline.saturating_sub(now).max(1) as u32;
            unsafe {
                SetTimer(Some(self.hwnd()), TIMER_POPUP, wait, None);
            }
        }
    }

    /// Back to the closed island from a popup.
    fn close_popup(&mut self) {
        let _ = self.visual.fade_content(0.0, FADE_OUT_MS, 0);
        if let Err(e) = self.place(self.rest_size(), true) {
            log::debug(&format!("popup close failed: {e}"));
        }
    }

    fn hwnd(&self) -> HWND {
        self.tx.hwnd()
    }

    /// Whether something (music) is going on.
    fn is_live(&self) -> bool {
        self.panels.iter().any(|p| p.live().is_some())
    }

    /// The numbers to show while game mode is on.
    fn game(&self) -> Option<crate::game::meter::Reading> {
        self.panels.iter().find_map(|p| p.game())
    }

    /// Another program came to the front: a game switches game mode on.
    fn look_for_game(&mut self) {
        if self.watches_for_games() {
            self.on_front(crate::game::found::pid_in_front());
        }
    }

    fn on_front(&mut self, pid: u32) {
        if pid == self.front_pid {
            return;
        }
        self.front_pid = pid;
        if let Some(g) = crate::game::found::game(pid, &self.cfg.current.game.games) {
            self.tell_game(crate::game::panel::GameAction::Started(g));
        }
    }

    fn watches_for_games(&self) -> bool {
        self.cfg.current.game.auto && self.panels.iter().any(|p| p.id() == PanelId::Game)
    }

    /// Game mode by its key.
    fn toggle_game(&mut self) {
        self.tell_game(crate::game::panel::GameAction::Toggle);
    }

    fn tell_game(&mut self, what: crate::game::panel::GameAction) {
        let toggle = Action::Game(what);
        let hwnd = self.tx.hwnd();
        for p in self.panels.iter_mut().filter(|p| p.id() == PanelId::Game) {
            let mut ctx = Ctx { cfg: &self.cfg.current, tx: &self.tx, hwnd, dev: &self.dev };
            p.on_action(&toggle, &mut ctx);
        }
        self.sync_game();
        self.redraw();
    }

    /// Game mode was switched: the island may stay over a game, or no longer.
    fn sync_game(&mut self) {
        let on = self.game().is_some();
        if on == self.in_game {
            return;
        }
        self.in_game = on;
        self.update_foreground_watch();
        self.on_foreground();
        self.refresh_rest();
    }

    /// The size the island takes while closed.
    fn rest_size(&self) -> SizeClass {
        if self.in_game {
            return SizeClass::Game;
        }
        let island = &self.cfg.current.island;
        // The thin line is for music alone: an agent's steps are there to be read.
        let agent = crate::panels::agent_live(&self.panels).is_some();
        let wide_music = agent || island.music_title || (self.cfg.current.music.lyrics && self.cfg.current.music.closed_lyrics);
        rest_size(self.presence, self.is_live(), island.idle, island.music_line && !agent, wide_music)
    }

    /// Whether music started or ended while closed, for another size, or to
    /// be seen or not at the same one.
    fn rest_changed(&self) -> bool {
        let closed = self.size != SizeClass::Expanded && !self.size.is_popup();
        let rest = self.rest_size();
        let seen = !unseen(rest, self.is_live(), self.cfg.current.island.idle);
        closed && !self.paused && self.presence != Presence::Hidden && (self.size != rest || self.visual.is_seen() != seen)
    }

    /// The closed island takes its new size.
    fn refresh_rest(&mut self) {
        if !self.rest_changed() {
            return;
        }
        let _ = self.visual.fade_content(0.0, FADE_OUT_MS, 0);
        let _ = self.visual.set_bars(None);
        if let Err(e) = self.place(self.rest_size(), true) {
            log::debug(&format!("rest size failed: {e}"));
        }
    }

    /// The content surface is always expanded-size; the island clip reveals part of it.
    fn resize_content(&mut self) -> Result<()> {
        self.look_at_room();
        let (w, h) = island_size_dip(&self.cfg.current.island, SizeClass::Expanded);
        let s = self.monitor.scale;
        self.visual.split_content(match self.cfg.current.island.side {
            IslandSide::Top => Cut::Top((TAB_ROW_HEIGHT * s).round()),
            // The tabs are beside the edge of the screen.
            IslandSide::Left => Cut::Left((RAIL_W * s).round()),
            IslandSide::Right => Cut::Right((RAIL_W * s).round()),
        })?;
        self.visual.resize_content(&self.dev, (w * s).ceil(), (h * s).ceil())
    }

    /// How high the screen is: the open island at a side is no higher.
    fn look_at_room(&mut self) {
        self.cfg.current.island.room = self.island_area().height() as f32 / self.monitor.scale;
    }

    /// Moves/resizes the island to `size` on the current monitor.
    ///
    /// The window stays where it is (`frame_rect`, room for every size) and
    /// the island springs to its new size and place inside it. The window
    /// moves only for another monitor or island settings.
    pub fn place(&mut self, size: SizeClass, animate: bool) -> Result<()> {
        self.look_at_room();
        let island = &self.cfg.current.island;
        let scale = self.monitor.scale;
        let area = self.island_area();
        let target = island_rect(area, scale, island, size);
        let (radius, hang, shoulder) = shape_of(island, size, scale);
        let seen = !unseen(size, self.is_live(), island.idle);
        let tsize = Vector2 { x: target.width() as f32, y: target.height() as f32 };
        let frame = if self.wide { self.wide_frame() } else { frame_rect(area, scale, island) };
        let moved = self.window_rect != frame;
        if moved {
            self.move_window(frame)?;
        } else if comes_to_front(size, crate::monitors::game_holds_screen()) || self.presence == Presence::FullscreenClock {
            self.come_to_front();
        }
        let offset = Vector2 { x: (target.left - frame.left) as f32, y: (target.top - frame.top) as f32 };
        let animate = animate && !moved;
        self.visual.set_shape(tsize, offset, radius, hang, shoulder, animate)?;
        if animate {
            self.shape_animations += 1;
        }
        self.visual.set_seen(seen, animate)?;
        // Clipping to the smaller target would cut the spring short.
        self.shrinking = animate && size != SizeClass::Expanded
            && (self.shrinking || target.width() < self.target_rect.width() || target.height() < self.target_rect.height());
        self.size = size;
        self.target_rect = target;
        self.area = area;
        self.sync_closed_input(!self.shrinking);
        self.keep_room();
        self.update_volume_keys();
        Ok(())
    }

    /// The screen less any bar along its top (#18).
    fn island_area(&self) -> RectI {
        let screen = self.monitor.rect;
        let clear = (BAR_CLEAR_DIP * self.monitor.scale).round() as i32;
        let island = &self.cfg.current.island;
        crate::layout::island_space(screen, crate::monitors::work_area(screen), clear, island.reserve && island.side == IslandSide::Top, island.side)
    }

    /// All of the screen but a line: a window over all of it counts as a
    /// fullscreen app.
    fn wide_frame(&self) -> RectI {
        RectI { bottom: self.monitor.rect.bottom - 1, ..self.monitor.rect }
    }

    /// Has Windows keep the strip above the closed island free, or stop (#28).
    fn keep_room(&mut self) {
        let island = &self.cfg.current.island;
        let want = (island.reserve && island.side == IslandSide::Top).then(|| crate::layout::reserved_strip(self.monitor.rect, self.monitor.scale, island));
        self.reserved = taskbar::appbar::apply(self.hwnd(), taskbar::geometry::Side::Top, self.reserved, want);
        if want.is_some() && self.reserved.is_none() {
            log::debug("island: Windows wouldn't keep room for it");
        }
    }

    /// A bar came, went or moved: the island goes below it, or back up.
    fn follow_work_area(&mut self) {
        if self.wide {
            return;
        }
        let frame = frame_rect(self.island_area(), self.monitor.scale, &self.cfg.current.island);
        if frame != self.window_rect
            && let Err(e) = self.place(self.size, false)
        {
            log::debug(&format!("place after work area change failed: {e}"));
        }
    }

    /// In front of other topmost windows, where it is.
    fn come_to_front(&self) {
        unsafe {
            let _ = SetWindowPos(self.hwnd(), Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }

    fn move_window(&mut self, r: RectI) -> Result<()> {
        unsafe {
            SetWindowPos(self.hwnd(), Some(HWND_TOPMOST), r.left, r.top, r.width(), r.height(), SWP_NOACTIVATE)?;
        }
        self.window_rect = r;
        Ok(())
    }

    fn idle_hidden(&self) -> bool {
        !allows_island_action(self.paused, self.presence) || unseen(self.size, self.is_live(), self.cfg.current.island.idle)
    }

    /// The window has room for the open island. Only the pill should catch clicks when closed.
    fn sync_closed_input(&mut self, allow_region: bool) {
        let hwnd = self.hwnd();
        let through = if self.size == SizeClass::Expanded || self.carry.is_some() {
            false
        } else if !allow_region {
            true
        } else if self.size.is_popup() {
            !self.popups.asks() && app_of_popup(self.popups.current(Self::now_ms())).is_none()
        } else {
            closed_click_through(self.cfg.current.island.open_on, self.size == SizeClass::Slim, self.idle_hidden())
        };
        let region = (!through && self.carry.is_none() && (self.wide || self.size != SizeClass::Expanded)).then(|| island_region(self.target_rect, self.window_rect));
        overlay::set_click_through(hwnd, through);
        overlay::set_region(hwnd, region);
    }

    /// A shape animation finished: fade the closed island's content back in.
    fn finish_shrink(&mut self) {
        self.shape_animations = self.shape_animations.saturating_sub(1);
        if self.shape_animations != 0 {
            return;
        }
        if self.carry.is_some_and(|c| c.lifted) {
            return;
        }
        self.shrinking = false;
        if std::mem::take(&mut self.wide)
            && let Err(e) = self.place(self.size, false)
        {
            log::debug(&format!("place after carrying failed: {e}"));
        }
        self.sync_closed_input(true);
        if let Err(e) = self.visual.settle_content() {
            log::debug(&format!("content settle failed: {e}"));
        }
        if self.size != SizeClass::Expanded {
            self.redraw();
            let _ = self.visual.fade_content(1.0, FADE_IN_MS, 0);
        }
        self.update_bars();
    }

    /// Redraws the content surface for the current state.
    fn redraw(&mut self) {
        let theme = self.cfg.current.active_theme().clone();
        let (cw, _) = island_size_dip(&self.cfg.current.island, self.size);
        // Draw inside the body: a hanging notch's shoulders take its ends.
        let full = body_dip(&self.cfg.current.island, self.size);
        let side = self.cfg.current.island.side;
        let lifted = self.carry.is_some_and(|c| c.lifted);
        let rail_left = self.rail_left();
        let size = self.size;
        let active = self.active;
        let marker = self.tab_slide.frame(Self::now_ms());
        let order: Vec<PanelId> = self.panels.iter().map(|p| p.id()).collect();
        let popup_kind = self.popups.current(Self::now_ms()).cloned();
        let live = crate::panels::live_of(&self.panels);
        let glow = slim_glow(live.as_ref().map(|l| l.color), self.cfg.current.music.tint);
        // Without a picture there is no colour of its own to take.
        self.follow_music_colour(live.as_ref().filter(|l| l.art.is_some()).map(|l| l.color));
        let clock_on = self.cfg.current.music.clock;
        let date = self.cfg.current.island.clock_date;
        let clock_scale = self.cfg.current.island.clock_scale();
        let panels = &mut self.panels;
        let mut hits = Vec::new();
        let mut shapes = Vec::new();
        let res = draw_on(self.visual.content_surface(), &self.dev.dwrite, &self.text, &theme, self.monitor.scale, |p| {
            if lifted {
                return stand::draw_lifted(p, live.as_ref(), &clock::clock_text().0);
            }
            if crate::i18n::rtl() {
                p.mirror(cw);
            }
            match size {
                SizeClass::Expanded => {
                    p.keep_shapes();
                    let area = match side {
                        IslandSide::Top => draw_tabs(p, full, &order, order[active], marker, &mut hits),
                        _ => draw_rail(p, full, rail_left, &order, order[active], marker, &mut hits),
                    };
                    if side == IslandSide::Top && matches!(update::status(), Status::Ready(_)) {
                        draw_update(p, full, order.len(), &mut hits);
                    }
                    panels[active].draw(p, area, &mut hits);
                    shapes = p.take_shapes();
                }
                SizeClass::Slim => {
                    // No room for art here: the line may glow in the music's colour.
                    if let Some(c) = glow {
                        p.round_rect(full, full.h.min(full.w) / 2.0, c);
                    }
                }
                SizeClass::Idle => {
                    let dot = panels.iter().find_map(|p| p.strip_indicator());
                    let countdown = panels.iter().find_map(|p| p.countdown());
                    if side != IslandSide::Top {
                        // The time, or what is left of a timer: minutes over seconds.
                        // Words don't fit there.
                        let countdown = countdown.filter(|c| c.glyph.is_none());
                        let time = countdown.as_ref().map_or_else(|| clock::clock_text().0, |c| c.text.clone());
                        return stand::draw_clock(p, full, &time, countdown.is_some(), dot, clock_scale);
                    }
                    draw_idle(p, full, &theme, date, dot, countdown, clock_scale);
                }
                SizeClass::Game => {
                    if let Some(r) = panels.iter().find_map(|p| p.game()) {
                        let time = clock::clock_text().0;
                        match side {
                            IslandSide::Top => crate::game::panel::draw_closed(p, full, &theme, &time, &r),
                            _ => crate::game::panel::draw_standing(p, full, &theme, &time, &r),
                        }
                    }
                }
                SizeClass::Level | SizeClass::Popup | SizeClass::Ask if popup_kind.is_some() => match &popup_kind {
                    Some(PopupKind::Ask(q)) => {
                        p.keep_shapes();
                        crate::agent::ask::draw_popup(p, full, q, &mut hits);
                        shapes = p.take_shapes();
                    }
                    Some(PopupKind::Phone(a)) => {
                        p.keep_shapes();
                        crate::send::panel::draw_popup(p, full, a, &mut hits);
                        shapes = p.take_shapes();
                    }
                    Some(PopupKind::Off(w)) => {
                        p.keep_shapes();
                        crate::off::page::draw_popup(p, full, w, &mut hits);
                        shapes = p.take_shapes();
                    }
                    Some(k) => popup::draw(p, full, k),
                    None => {}
                },
                SizeClass::Collapsed | SizeClass::Music if live.is_some() => {
                    if let Some(l) = live.as_ref().filter(|_| side != IslandSide::Top) {
                        stand::draw_live(p, full, l);
                    } else if let Some(l) = &live {
                        let r = RectF { x: full.x + LIVE_PAD, y: (full.h - LIVE_ART) / 2.0, w: LIVE_ART, h: LIVE_ART };
                        match &l.art {
                            Some(bmp) => p.image(bmp, r, 7.0),
                            // The agent's logo is a layer of its own (`update_bars`).
                            None if l.detail.is_some() => {}
                            None => p.icon(l.glyph, r, 13.0, l.color),
                        }
                        match live_middle(size, clock_on) {
                            _ if l.detail.is_some() => {
                                let x = r.x + r.w + 8.0;
                                crate::agent::parts::draw_live(p, RectF { x, w: full.x + full.w - LIVE_PAD - 7.0 - x, ..full }, l, &theme);
                            }
                            LiveMiddle::Title => draw_live_title(p, live_title_area(full), l, &theme),
                            LiveMiddle::Clock => {
                                let dot = panels.iter().find_map(|p| p.strip_indicator());
                                draw_idle(p, live_title_area(full), &theme, date, dot, panels.iter().find_map(|p| p.countdown()), 1.0);
                            }
                            LiveMiddle::Empty => {}
                        }
                    }
                }
                // A popup on its way out has nothing left to show.
                SizeClass::Level | SizeClass::Popup | SizeClass::Ask => {}
                SizeClass::Collapsed | SizeClass::Music => {
                    let indicators: Vec<_> = panels.iter().filter_map(|p| p.strip_indicator()).collect();
                    if side != IslandSide::Top {
                        return stand::draw_marks(p, full, &indicators);
                    }
                    let widths: Vec<f32> = indicators.iter().map(|i| indicator_width(p, i, 16.0).max(16.0)).collect();
                    let mut x = full.x + full.w - 14.0 - widths.iter().sum::<f32>();
                    for (ind, w) in indicators.iter().zip(widths) {
                        draw_indicator(p, ind, RectF { x, y: 0.0, w, h: full.h }, 11.0, theme.accent);
                        x += w;
                    }
                }
            }
        });
        if let Err(e) = res {
            log::debug(&format!("redraw failed: {e}"));
        }
        let seen = crate::ui::scroll::take();
        self.hits = hits;
        self.hover.set_shapes(shapes);
        // What is under a pointer that stands still may have changed.
        self.apply_hover();
        self.sync_scrollbar(seen, false);
        if let Some(i) = seen {
            self.glide.limit(i.max());
            if !self.glide.moving() {
                self.glide.jump(i.offset);
            }
        }
        self.update_tick();
    }

    /// Moves the scrollbar to the tab's thumb. It shows when the tab has been
    /// scrolled (by anything), or the pointer is over the part that scrolls.
    fn sync_scrollbar(&mut self, now: Option<crate::ui::scroll::ScrollInfo>, hovered: bool) {
        let before = self.scroll;
        self.scroll = now;
        let thumb = now.and_then(|i| i.thumb());
        let moved = before.zip(now).is_some_and(|(a, b)| a.offset != b.offset || a.view != b.view);
        let near = now.zip(self.hover.pointer()).is_some_and(|(i, (x, y))| i.over(x, y));
        let wake = thumb.is_some() && (moved || hovered || near || self.bar_drag.is_some());
        if thumb == self.bar_shown && !wake {
            return;
        }
        if wake {
            self.bar_woke = Self::now_ms();
        }
        self.bar_shown = thumb;
        let s = self.monitor.scale;
        let width = island_size_dip(&self.cfg.current.island, self.size).0;
        let px = thumb.map(|t| if crate::i18n::rtl() { mirror_x(t, width) } else { t }).map(|t| RectF { x: t.x * s, y: t.y * s, w: t.w * s, h: t.h * s });
        let text = self.cfg.current.active_theme().text;
        let col = crate::config::Rgba(text.0, text.1, text.2, 0x8C);
        if let Err(e) = self.visual.set_scrollbar(px, crate::ui::scroll::THICK / 2.0 * s, col, wake, crate::ui::hover::animations_on()) {
            log::debug(&format!("scrollbar failed: {e}"));
        }
    }

    /// The display's beat starts, if it isn't running: the glide moves on each frame.
    fn start_glide(&mut self) {
        if self.frames.is_none() {
            self.glide_drawn = self.glide.pos();
            self.last_frame = Some(std::time::Instant::now());
            self.frames = Some(crate::ui::glide::Frames::start(self.hwnd().0 as isize, WM_APP_FRAME));
        }
    }

    /// Nothing glides any more (or the tab changed): the beat ends.
    fn stop_glide(&mut self) {
        self.frames = None;
        self.last_frame = None;
    }

    /// One frame of the glide: the tab is scrolled to where it has got.
    fn glide_frame(&mut self) {
        let now = std::time::Instant::now();
        let dt = self.last_frame.map_or(0.016, |t| now.duration_since(t).as_secs_f32());
        self.last_frame = Some(now);
        if self.size != SizeClass::Expanded || !self.glide.moving() {
            self.glide = Default::default();
            return self.stop_glide();
        }
        let at = self.glide.step(dt);
        // Text sits at whole pixels: a move of less than half of one shows
        // nothing, so the tab isn't drawn again for it.
        if self.glide.moving() && (at - self.glide_drawn).abs() * self.monitor.scale < 0.5 {
            if let Some(f) = &self.frames {
                f.done();
            }
            return;
        }
        self.glide_drawn = at;
        self.panels[self.active].set_scroll(at);
        self.redraw();
        match &self.frames {
            Some(f) if self.glide.moving() => f.done(),
            _ => self.stop_glide(),
        }
    }

    /// A press on the scrollbar's thumb starts dragging it.
    fn grab_bar(&mut self, lparam: LPARAM) -> bool {
        let (x, y) = self.dip_from_lparam(lparam);
        let Some(info) = self.scroll.filter(|i| i.grabs(x, y)) else { return false };
        self.bar_drag = Some(info.along(x, y) - info.thumb_start());
        self.press = None;
        self.touch = None;
        unsafe {
            SetCapture(self.hwnd());
        }
        true
    }

    /// The thumb follows the pointer, and so does the tab.
    fn drag_bar(&mut self, x: f32, y: f32) {
        let (Some(info), Some(into)) = (self.scroll, self.bar_drag) else { return };
        let to = info.offset_for(info.along(x, y) - into);
        self.panels[self.active].set_scroll(to);
        self.glide.jump(to);
        self.redraw();
    }

    /// Lights what the pointer is over (or puts the light out), from the hit
    /// regions of the last drawing.
    fn apply_hover(&mut self) {
        if !matches!(self.size, SizeClass::Expanded | SizeClass::Ask) {
            self.hover.set_pointer(None);
        }
        let (cw, ch) = island_size_dip(&self.cfg.current.island, self.size);
        self.hover.set_area(RectF { x: 0.0, y: 0.0, w: cw, h: ch });
        if !self.hover.sync(&self.hits) {
            return;
        }
        let s = self.monitor.scale;
        let text = self.cfg.current.active_theme().text;
        let lit = self.hover.lit().map(|(r, radius)| {
            let r = if crate::i18n::rtl() { mirror_x(r, cw) } else { r };
            (RectF { x: r.x * s, y: r.y * s, w: r.w * s, h: r.h * s }, radius * s)
        });
        let (r, radius) = lit.unzip();
        if let Err(e) = self.visual.set_hover(r, radius.unwrap_or(0.0), crate::config::Rgba(text.0, text.1, text.2, HOVER_ALPHA), crate::ui::hover::animations_on()) {
            log::debug(&format!("hover failed: {e}"));
        }
    }

    /// Whether the closed island shows the time, which then moves on each
    /// minute: when idle, or beside the music (#57).
    fn shows_clock(&self) -> bool {
        let live = self.panels.iter().any(|p| p.live().is_some());
        self.size == SizeClass::Idle
            || (matches!(self.size, SizeClass::Collapsed | SizeClass::Music) && live && live_middle(self.size, self.cfg.current.music.clock) == LiveMiddle::Clock)
    }

    /// Use the panel rate again as soon as the tab marker settles.
    fn update_tick(&self) {
        let want = if self.size == SizeClass::Expanded {
            let panel = self.panels[self.active].tick_ms();
            if self.tab_slide.running() { Some(panel.unwrap_or(16).min(16)) } else { panel }
        } else {
            None
        };
        unsafe {
            if let Some(ms) = want {
                SetTimer(Some(self.hwnd()), TIMER_TICK, ms, None);
            } else {
                let _ = KillTimer(Some(self.hwnd()), TIMER_TICK);
            }
            if self.shows_clock() {
                let stays = self.panels.iter().find_map(|p| p.countdown()).map_or(u32::MAX, |c| c.stays);
                SetTimer(Some(self.hwnd()), TIMER_IDLE, stays.min(clock::delay_now()), None);
            } else {
                let _ = KillTimer(Some(self.hwnd()), TIMER_IDLE);
            }
            let live = (self.size == SizeClass::Music && !self.paused && self.presence != Presence::Hidden)
                .then(|| crate::panels::live_of(&self.panels))
                .flatten();
            if let Some(ms) = closed_lyric_delay(self.size, self.paused, self.presence, live.as_ref()) {
                SetTimer(Some(self.hwnd()), TIMER_LYRIC, ms, None);
            } else {
                let _ = KillTimer(Some(self.hwnd()), TIMER_LYRIC);
            }
        }
    }

    /// Equaliser bars on the closed pill while something plays.
    fn update_bars(&mut self) {
        let live = crate::panels::live_of(&self.panels);
        let show = matches!(self.size, SizeClass::Collapsed | SizeClass::Music) && allows_island_action(self.paused, self.presence) && !self.carry.is_some_and(|c| c.lifted);
        // An agent's logo turns where a cover would be, in place of the bars.
        let brand = live.as_ref().filter(|_| show).and_then(|l| l.detail.as_ref()).and_then(|d| d.brand);
        let at_work = show && live.as_ref().is_some_and(|l| l.detail.is_some());
        self.update_spinner(brand);
        let place = match (show && !at_work, live) {
            (true, Some(l)) => {
                let (w, h) = island_size_dip(&self.cfg.current.island, self.size);
                let body = body_dip(&self.cfg.current.island, self.size);
                let s = self.monitor.scale;
                let x = body.x + body.w - LIVE_PAD - 4.0 - LIVE_BARS_W;
                let x = if crate::i18n::rtl() { w - x - LIVE_BARS_W } else { x };
                let (x, y) = match self.cfg.current.island.side {
                    IslandSide::Top => (x, (h - LIVE_BARS_H) / 2.0),
                    // Below the cover.
                    _ => ((w - LIVE_BARS_W) / 2.0, stand::signs(body, stand::SIGN).1 - LIVE_BARS_H / 2.0),
                };
                Some((x * s, y * s, LIVE_BARS_H * s, s, l.color))
            }
            _ => None,
        };
        let listens = place.is_some() && !self.cfg.current.music.plain_bars;
        if let Err(e) = self.visual.set_bars(place) {
            log::debug(&format!("bars failed: {e}"));
        }
        if listens != self.listener.is_some() {
            self.listener = listens.then(|| crate::music::listen::Listener::start(self.tx.clone()));
        }
        self.sync_heat();
    }

    /// Game mode warns of heat, or no longer.
    fn sync_heat(&mut self) {
        let hot = self.game().and_then(|r| r.alarm.map(|a| crate::game::heat::can_cool(&a, r.mode)));
        let now = (hot.is_some() && self.size == SizeClass::Game, hot == Some(true));
        let was = std::mem::replace(&mut self.heat, now);
        if was.0 != now.0 {
            let glow = now.0.then_some(crate::config::Rgba(0xFF, 0x9F, 0x0A, 0xFF));
            if let Err(e) = self.visual.set_pulse(glow, crate::ui::hover::animations_on()) {
                log::debug(&format!("glow failed: {e}"));
            }
        }
        if was.1 != now.1 {
            self.update_hotkeys();
        }
    }

    fn update_spinner(&mut self, brand: Option<crate::ui::brand::Brand>) {
        const SIDE: f32 = stand::LOGO;
        let (w, h) = island_size_dip(&self.cfg.current.island, self.size);
        let s = self.monitor.scale;
        let body = body_dip(&self.cfg.current.island, self.size);
        let x = body.x + LIVE_PAD + (LIVE_ART - SIDE) / 2.0;
        let x = if crate::i18n::rtl() { w - x - SIDE } else { x };
        let (x, y) = match self.cfg.current.island.side {
            IslandSide::Top => (x, (h - SIDE) / 2.0),
            _ => {
                let at = stand::signs(body, SIDE).0;
                (at.x, at.y)
            }
        };
        let place = brand.map(|b| ((x * s).round(), (y * s).round(), (SIDE * s).round(), b as u32));
        let theme = self.cfg.current.active_theme().clone();
        let (dev, text) = (&self.dev, &self.text);
        let done = self.visual.set_spinner(dev, place, crate::ui::hover::animations_on(), |surface| {
            draw_on(surface, &dev.dwrite, text, &theme, s, |p| {
                if let Some(b) = brand {
                    crate::ui::brand::Brands::default().draw(p, b, RectF { x: 0.0, y: 0.0, w: SIDE, h: SIDE });
                }
            })
        });
        if let Err(e) = done {
            log::debug(&format!("spinner failed: {e}"));
        }
    }

    /// Gives an event to every panel; redraws if any of them changed.
    fn route_to_panels(&mut self, e: &AppEvent) {
        let hwnd = self.tx.hwnd();
        let before = crate::panels::live_of(&self.panels).map(|l| l.color);
        let mut changed = false;
        for p in self.panels.iter_mut() {
            let mut ctx = Ctx { cfg: &self.cfg.current, tx: &self.tx, hwnd, dev: &self.dev };
            changed |= p.on_event(e, &mut ctx);
        }
        let after = crate::panels::live_of(&self.panels).map(|l| l.color);
        // About to change size: drawn again once it has.
        if !self.rest_changed() {
            if needs_redraw(self.size, changed, before, after) {
                self.redraw();
            }
            self.update_bars();
        }
        self.refresh_rest();
        let popups: Vec<PopupKind> = self.panels.iter_mut().flat_map(|p| p.take_popups()).collect();
        for k in popups {
            self.push_popup(k);
        }
        self.sync_question();
        self.sync_phone();
        self.sync_off();
    }

    fn open_from_closed(&mut self) {
        self.pick_first_tab();
        let ids: Vec<PanelId> = self.panels.iter().map(|p| p.id()).collect();
        self.active = tab_on_open(self.popups.current(Self::now_ms()), &ids, self.active);
        if self.game().is_some_and(|r| r.alarm.is_some()) {
            self.active = ids.iter().position(|i| *i == PanelId::Game).unwrap_or(self.active);
        }
        if self.asked.is_some() {
            // It says so on the closed island: that is what is looked for.
            self.active = ids.iter().position(|i| *i == PanelId::Ai).unwrap_or(self.active);
        }
        self.expand();
    }

    fn expand(&mut self) {
        if !allows_island_action(self.paused, self.presence) || self.size == SizeClass::Expanded {
            return;
        }
        self.tab_slide = TabSlide::default();
        // Reminders behind the one showing come once it is closed again.
        self.waiting.extend(self.popups.clear());
        unsafe {
            let _ = KillTimer(Some(self.hwnd()), TIMER_POPUP);
        }
        let _ = self.visual.set_content_opacity(0.0);
        let _ = self.visual.set_bars(None);
        if let Err(e) = self.place(SizeClass::Expanded, true) {
            log::debug(&format!("expand failed: {e}"));
            return;
        }
        self.with_active(|p, ctx| p.on_open(ctx));
        self.redraw();
        self.look_at_wallpaper(false);
        let _ = self.visual.fade_content(1.0, FADE_IN_MS, FADE_IN_DELAY_MS);
    }

    fn collapse(&mut self) {
        self.collapse_pending = false;
        self.held_until = None;
        if self.size != SizeClass::Expanded {
            return;
        }
        self.sync_question();
        self.sync_phone();
        self.sync_off();
        if self.panels[self.active].id() == PanelId::Ai {
            // Seen in the chat and left for later: the line stays, the card doesn't come again.
            self.waiting.retain(|k| !matches!(k, PopupKind::Ask(_)));
        }
        self.end_tab_drag();
        self.dragging = None;
        self.bar_drag = None;
        self.glide = Default::default();
        self.stop_glide();
        self.press = None;
        self.pressed_in = false;
        self.touch = None;
        unsafe {
            // The toggle key can close the island in the middle of a drag.
            if GetCapture() == self.hwnd() {
                let _ = ReleaseCapture();
            }
            let _ = KillTimer(Some(self.hwnd()), TIMER_TICK);
        }
        let _ = self.visual.fade_content(0.0, FADE_OUT_MS, 0);
        self.with_active(|p, ctx| p.on_close(ctx));
        if let Err(e) = self.place(self.rest_size(), true) {
            log::debug(&format!("collapse failed: {e}"));
        }
        if self.cursor_inside() {
            self.dwell.block_until_leave();
        } else {
            self.dwell = HoverDwell::default();
        }
        self.rest_later();
    }

    fn rest_later(&self) {
        unsafe {
            SetTimer(Some(self.hwnd()), TIMER_REST, REST_MS, None);
        }
    }

    /// Runs `f` on the active panel with a context.
    fn with_active<R>(&mut self, f: impl FnOnce(&mut dyn Panel, &mut Ctx) -> R) -> R {
        let hwnd = self.tx.hwnd();
        let mut ctx = Ctx { cfg: &self.cfg.current, tx: &self.tx, hwnd, dev: &self.dev };
        f(self.panels[self.active].as_mut(), &mut ctx)
    }

    /// The dock's battery was clicked: the notch's Quick Controls, or
    /// Windows' own quick settings when the notch can't show them.
    fn open_controls(&mut self) {
        let tab = self.panels.iter().position(|p| p.id() == PanelId::Controls);
        let can = tab.is_some() && allows_island_action(self.paused, self.presence);
        let open = self.size == SizeClass::Expanded;
        match (controls_action(can), tab) {
            // A second click closes it, like Windows' own quick settings.
            (ControlsAction::Notch, Some(idx)) if open && self.active == idx => self.collapse(),
            (ControlsAction::Notch, Some(_)) if open => self.select_tab(PanelId::Controls),
            (ControlsAction::Notch, Some(idx)) => {
                // Collapsed: open straight onto the tab (expand opens it).
                self.active = idx;
                self.expand();
                if self.size == SizeClass::Expanded {
                    self.held_until = Some(unsafe { GetTickCount64() } + DOCK_HOLD_MS);
                }
            }
            _ => crate::controls::system::send_keys(&[VK_LWIN.0, u16::from(b'A')]),
        }
    }

    /// Show the calendar instead of an empty Music tab.
    fn pick_first_tab(&mut self) {
        let at = |id| self.panels.iter().position(|p| p.id() == id);
        let playing = self.panels.iter().any(|p| p.live().is_some());
        (self.active, self.stood_in) = first_tab(self.active, at(PanelId::Music), at(PanelId::Calendar), playing, self.stood_in);
    }

    /// Wheel steps towards the next tab (`delta` > 0) or the one before.
    fn turn_tabs(&mut self, delta: i32) {
        let step = self.tab_wheel.turn(delta);
        let to = step_tab(self.active, self.panels.len(), step);
        if to != self.active {
            self.select_tab(self.panels[to].id());
        }
    }

    fn select_tab(&mut self, id: PanelId) {
        self.stood_in = false;
        let Some(idx) = self.panels.iter().position(|p| p.id() == id) else { return };
        if idx == self.active {
            return;
        }
        self.with_active(|p, ctx| p.on_close(ctx));
        self.glide = Default::default();
        self.stop_glide();
        if !matches!(self.tab_drag, Some((_, _, true))) {
            self.tab_slide.start(self.active, idx, Self::now_ms());
        }
        // From the side its tab is on.
        let turned = crate::i18n::rtl() && self.cfg.current.island.side == IslandSide::Top;
        let from = if (idx > self.active) == turned { -1.0 } else { 1.0 };
        self.active = idx;
        self.with_active(|p, ctx| p.on_open(ctx));
        self.redraw();
        if self.size == SizeClass::Expanded && crate::ui::hover::animations_on() {
            let _ = self.visual.enter(from, self.monitor.scale);
        }
    }

    /// The tabs' column is at the left of what is drawn. (Mirrored, that is the
    /// right of the screen.)
    fn rail_left(&self) -> bool {
        (self.cfg.current.island.side == IslandSide::Left) != crate::i18n::rtl()
    }

    /// Whether a point of the open island is on its tabs.
    fn over_tabs(&self, x: f32, y: f32) -> bool {
        let island = &self.cfg.current.island;
        match island.side {
            IslandSide::Top => y < TAB_ROW_HEIGHT,
            _ if self.rail_left() => x < RAIL_W,
            _ => x >= island_size_dip(island, SizeClass::Expanded).0 - RAIL_W,
        }
    }

    /// The way the tabs stand: of a point, how far along them it is.
    fn along_tabs(&self, x: f32, y: f32) -> f32 {
        if self.cfg.current.island.side == IslandSide::Top { x } else { y }
    }

    /// Where the pointer is on the screen; in a test, where it would be.
    fn pointer(&self) -> Option<POINT> {
        #[cfg(test)]
        if self.pretend.is_some() {
            return self.pretend;
        }
        let mut at = POINT::default();
        unsafe { GetCursorPos(&mut at) }.is_ok().then_some(at)
    }

    /// Takes hold of the island, to carry it or for a click.
    fn take_hold(&mut self) {
        let Some(from) = self.pointer() else { return };
        self.carry = Some(Carry { from, lifted: false });
        self.press = None;
        self.touch = None;
        unsafe {
            SetCapture(self.hwnd());
        }
    }

    /// The island goes with the pointer, and a mark shows where it would stay.
    fn carry_on(&mut self) {
        let (Some(mut c), Some(at)) = (self.carry, self.pointer()) else { return };
        let s = self.monitor.scale;
        if !c.lifted {
            if ((at.x - c.from.x) as f32).hypot((at.y - c.from.y) as f32) < DRAG_START_DIP * s {
                return;
            }
            // Closing the island lets go of the mouse.
            self.collapse();
            unsafe {
                SetCapture(self.hwnd());
            }
            c.lifted = true;
            self.carry = Some(c);
            self.wide = true;
            let _ = self.visual.set_bars(None);
            self.update_bars();
            if let Err(e) = self.move_window(self.wide_frame()) {
                log::debug(&format!("carrying failed: {e}"));
            }
            self.come_to_front();
            self.sync_closed_input(true);
        }
        let screen = self.monitor.rect;
        let (x, y) = (at.x.clamp(screen.left, screen.right), at.y.clamp(screen.top, screen.bottom));
        let (w, h) = ((stand::LIFTED.0 * s).round(), (stand::LIFTED.1 * s).round());
        let offset = Vector2 { x: (x - screen.left) as f32 - (w / 2.0).round(), y: (y - screen.top) as f32 - (h / 2.0).round() };
        let _ = self.visual.set_shape(Vector2 { x: w, y: h }, offset, h / 2.0, None, 0.0, false);
        let _ = self.visual.set_content_opacity(1.0);
        let (island, area) = self.island_dropped(x, y);
        let to = island_rect(area, s, &island, self.size);
        let rect = RectF { x: (to.left - screen.left) as f32, y: (to.top - screen.top) as f32, w: to.width() as f32, h: to.height() as f32 };
        let a = self.cfg.current.active_theme().accent;
        let _ = self.visual.set_ghost(Some(rect), corner_radius(&island, self.size, s), config::Rgba(a.0, a.1, a.2, 0x99));
        self.redraw();
    }

    /// The settings for an island let go of at a point of the screen, and the
    /// room it then has.
    fn island_dropped(&self, x: i32, y: i32) -> (config::IslandCfg, RectI) {
        let s = self.monitor.scale;
        let mut island = self.cfg.current.island.clone();
        (island.side, island.along) = nearest_edge(self.monitor.rect, x, y, (PULL_DIP * s) as i32);
        let clear = (BAR_CLEAR_DIP * s).round() as i32;
        let screen = self.monitor.rect;
        let area = crate::layout::island_space(screen, crate::monitors::work_area(screen), clear, island.reserve && island.side == IslandSide::Top, island.side);
        island.room = area.height() as f32 / s;
        (island, area)
    }

    /// Lets go of the island; whether it had been carried.
    fn let_go(&mut self) -> bool {
        let Some(c) = self.carry.take() else { return false };
        if !c.lifted {
            return false;
        }
        let at = self.pointer().unwrap_or(c.from);
        let (island, _) = self.island_dropped(at.x, at.y);
        self.settle_at(island.side, island.along);
        let (side, along) = (format!("\"{}\"", island.side.name()), format!("{:.1}", island.along));
        match crate::settings::edit::save_keys("island", &[("side", &side), ("along", &along)]) {
            Ok(_) => {
                // It is there already: no need to put everything in place anew.
                self.config_text = read_config_text();
                crate::settings::window::reread();
            }
            Err(e) => log::debug(&e.to_string()),
        }
        true
    }

    /// The closed island springs to its place at another edge.
    fn settle_at(&mut self, side: IslandSide, along: f32) {
        (self.cfg.current.island.side, self.cfg.current.island.along) = (side, along);
        let _ = self.visual.set_ghost(None, 0.0, config::Rgba(0, 0, 0, 0));
        let _ = self.visual.set_content_opacity(0.0);
        if let Err(e) = self.resize_content() {
            log::debug(&format!("content for another edge failed: {e}"));
        }
        // The pointer is still there: it has to leave before the island opens.
        self.dwell.block_until_leave();
        let size = self.rest_size();
        self.visual.snap_content_next_shape();
        if let Err(e) = self.place(size, true) {
            log::debug(&format!("place at another edge failed: {e}"));
        }
        self.shrinking = true;
        self.redraw();
    }

    /// Moves the pressed tab to the place under the pointer.
    fn drag_tab(&mut self, x: f32) {
        let Some((id, start, moved)) = self.tab_drag else { return };
        // A shaky click is still a click.
        if !moved && (x - start).abs() < 6.0 {
            return;
        }
        self.tab_drag = Some((id, start, true));
        self.tab_slide = TabSlide::default();
        // The dragged tab is the open one, so the island comes back to it.
        if !moved {
            self.select_tab(id);
        }
        let under = self.hits.iter().find_map(|h| match h.action {
            Action::SelectTab(t) if (self.along_tabs(h.rect.x, h.rect.y)..self.along_tabs(h.rect.x + h.rect.w, h.rect.y + h.rect.h)).contains(&x) => Some(t),
            _ => None,
        });
        let at = |t| self.panels.iter().position(|p| p.id() == t);
        let (Some(from), Some(to)) = (at(id), under.and_then(at)) else { return };
        if from == to {
            return;
        }
        let active = self.panels[self.active].id();
        let panel = self.panels.remove(from);
        self.panels.insert(to, panel);
        self.active = self.panels.iter().position(|p| p.id() == active).unwrap_or(0);
        self.redraw();
    }

    /// Lets go of a tab and saves the new order; whether it had been dragged.
    fn end_tab_drag(&mut self) -> bool {
        let Some((_, _, moved)) = self.tab_drag.take() else { return false };
        if moved {
            let shown: Vec<PanelId> = self.panels.iter().map(|p| p.id()).collect();
            let list = crate::panels::reordered(&self.cfg.current.panels, &shown);
            let toml = crate::settings::edit::toml_array(&list);
            let version = config::PANELS_VERSION.to_string();
            match crate::settings::edit::save_keys("", &[("panels", &toml), ("panels_version", &version)]) {
                Ok(_) => {
                    self.cfg.current.panels = list;
                    crate::settings::window::reread();
                }
                Err(e) => log::debug(&e.to_string()),
            }
        }
        moved
    }

    /// A mouse message's point, from the island's top-left (pixels), as what
    /// is drawn counts it: from the right when mirrored.
    fn island_px(&self, lparam: LPARAM) -> (i32, i32) {
        let r = island_region(self.target_rect, self.window_rect);
        let x = (lparam.0 & 0xFFFF) as i16 as i32 - r.left;
        let x = if crate::i18n::rtl() { r.width() - x } else { x };
        (x, ((lparam.0 >> 16) & 0xFFFF) as i16 as i32 - r.top)
    }

    fn dip_from_lparam(&self, lparam: LPARAM) -> (f32, f32) {
        let (x, y) = self.island_px(lparam);
        (x as f32 / self.monitor.scale, y as f32 / self.monitor.scale)
    }

    fn drag_to(&mut self, x: f32, done: bool) {
        let Some((r, base)) = &self.dragging else { return };
        let f = ((x - r.x) / r.w).clamp(0.0, 1.0);
        let a = drag_action(base, f, done);
        self.panel_action(&a);
    }

    fn panel_action(&mut self, a: &Action) {
        if self.with_active(|p, ctx| p.on_action(a, ctx)) {
            self.redraw();
        }
        self.glide_request();
    }

    /// A click that scrolls (the month buttons) glides there.
    fn glide_request(&mut self) {
        use crate::ui::glide::Request;
        match self.panels[self.active].glide_request() {
            Some(Request::By(by)) => {
                let Some(info) = self.scroll else { return };
                if !self.glide.moving() {
                    self.glide.jump(info.offset);
                }
                self.glide.shift(by, info.max());
                self.start_glide();
            }
            Some(Request::Stop) => self.glide = Default::default(),
            None => {}
        }
    }

    fn on_click(&mut self, x_px: i32, y_px: i32) {
        let s = self.monitor.scale;
        let Some(hit) = hit_test(&self.hits, x_px as f32 / s, y_px as f32 / s).cloned() else { return };
        let redraw = match &hit.action {
            Action::SelectTab(id) => {
                self.select_tab(*id);
                // Clicked to search: type at once.
                *id == PanelId::Search && self.with_active(|p, ctx| p.on_action(&Action::Search(SearchAction::Focus), ctx))
            }
            Action::Update => {
                self.install_update();
                false
            }
            #[allow(unreachable_patterns)]
            a => self.with_active(|p, ctx| p.on_action(a, ctx)),
        };
        if redraw {
            self.redraw();
        }
        self.glide_request();
        self.sync_game();
    }

    pub fn on_event(&mut self, e: AppEvent) {
        taskbar::on_event(&e);
        // The Quick Controls tab shows these too.
        if matches!(e, AppEvent::Volume { .. } | AppEvent::MicMuted(_) | AppEvent::Brightness(_)) {
            self.route_to_panels(&e);
        }
        match e {
            AppEvent::ConfigChanged => self.reload_config(),
            AppEvent::WorkArea => {
                self.follow_work_area();
                unsafe {
                    SetTimer(Some(self.hwnd()), TIMER_AREA, AREA_AGAIN_MS, None);
                }
            }
            AppEvent::Run(cmd) => self.run_tray(cmd),
            AppEvent::OpenControls => self.open_controls(),
            AppEvent::CloseIsland => self.collapse(),
            AppEvent::Tool(n) => {
                self.on_tool(&n);
                self.route_to_panels(&AppEvent::Tool(n));
            }
            AppEvent::WeekRecap(w) => self.route_to_panels(&AppEvent::WeekRecap(w)),
            AppEvent::Off(n) => self.route_to_panels(&AppEvent::Off(n)),
            AppEvent::Send(n) => {
                self.on_send(&n);
                self.route_to_panels(&AppEvent::Send(n));
            }
            AppEvent::Shelf(n) => {
                self.on_shelf(&n);
                self.route_to_panels(&AppEvent::Shelf(n));
            }
            AppEvent::Screenshot { whole } => {
                self.collapse();
                self.shot_whole = whole;
                unsafe {
                    SetTimer(Some(self.hwnd()), TIMER_SHOT, SHOT_WAIT_MS, None);
                }
            }
            AppEvent::Preview(n) => {
                if let Some(p) = &mut self.preview {
                    p.on_news(n, &self.dev, self.cfg.current.active_theme());
                }
            }
            AppEvent::WallpaperColours => self.on_wallpaper_colours(),
            AppEvent::AppIcon { aumid, size, pixels } => {
                crate::ui::app_icons::add(&self.dev, aumid, size, &pixels);
                self.redraw();
            }
            AppEvent::Update(s) => self.on_update(s),
            AppEvent::Identity(ref how) => {
                self.on_identity(how);
                self.route_to_panels(&e);
            }
            AppEvent::ShowRequested => self.set_paused(false),
            AppEvent::MusicLevels(l) => {
                if self.listener.is_some() && let Err(e) = self.visual.bar_levels(l) {
                    log::debug(&format!("bars failed: {e}"));
                }
            }
            AppEvent::Game(n) => {
                self.route_to_panels(&AppEvent::Game(n));
                // The game may be over, and game mode with it.
                self.sync_game();
                self.sync_heat();
            }
            AppEvent::ConfigError(e) => {
                log::debug(&format!("config.toml: {e}"));
                self.push_popup(PopupKind::Error(e.to_string()));
            }
            AppEvent::AudioDeviceChanged => {
                // The music goes on elsewhere: heard anew there.
                self.listener = None;
                self.update_bars();
                if let Some(a) = &mut self.audio {
                    a.rebind();
                }
            }
            AppEvent::Volume { level, muted, popup: true } if self.cfg.current.popups.volume => {
                self.push_popup(PopupKind::Volume { level, muted });
            }
            AppEvent::MicMuted(m) if self.cfg.current.popups.mic => self.push_popup(PopupKind::Mic(m)),
            AppEvent::CapsLock(on) if self.cfg.current.popups.caps_lock => self.push_popup(PopupKind::Caps(on)),
            AppEvent::Brightness(b) if self.cfg.current.popups.brightness => {
                self.push_popup(PopupKind::Brightness(b));
            }
            AppEvent::BluetoothConnected { name, battery } if self.cfg.current.popups.bluetooth => {
                self.push_popup(PopupKind::Bluetooth { name, battery });
            }
            AppEvent::BluetoothDisconnected { name } if self.cfg.current.popups.bluetooth_gone => {
                self.push_popup(PopupKind::BluetoothGone { name });
            }
            AppEvent::WifiChanged { name, connected } if self.cfg.current.popups.wifi => {
                self.push_popup(PopupKind::Wifi { name, connected });
            }
            AppEvent::Media(_)
            | AppEvent::Players(_)
            | AppEvent::Lyrics { .. }
            | AppEvent::Weather { .. }
            | AppEvent::Places { .. }
            | AppEvent::TimerEnded(_)
            | AppEvent::ReminderDue
            | AppEvent::CalendarsChanged
            | AppEvent::EventSoon { .. }
            | AppEvent::Wallpaper(_)
            | AppEvent::DailyWallpaper
            | AppEvent::Search(_)
            | AppEvent::TaskSample(_)
            | AppEvent::ClipboardChanged
            | AppEvent::Notifications(_)
            | AppEvent::NotificationAccess(_)
            | AppEvent::Agent(_)
            | AppEvent::Controls(_) => self.route_to_panels(&e),
            AppEvent::Volume { .. }
            | AppEvent::MicMuted(_)
            | AppEvent::CapsLock(_)
            | AppEvent::Brightness(_)
            | AppEvent::BluetoothConnected { .. }
            | AppEvent::BluetoothDisconnected { .. }
            | AppEvent::WifiChanged { .. }
            | AppEvent::TrayChanged => {}
        }
    }

    /// Re-reads config.toml; on a parse error the last good config stays.
    fn reload_config(&mut self) {
        let text = read_config_text();
        if text == self.config_text {
            return;
        }
        self.config_text = text;
        if let Err(e) = self.cfg.reload(&self.config_text) {
            self.on_event(AppEvent::ConfigError(e));
            return;
        }
        self.apply_config();
        self.apply_autostart();
        self.look_at_wallpaper(false);
    }

    /// The desktop's picture has other colours: the config means them now.
    fn on_wallpaper_colours(&mut self) {
        if self.cfg.reload(&self.config_text).is_ok() && self.cfg.current.theme == config::WALLPAPER_THEME {
            self.apply_config();
        }
        crate::settings::window::reread();
    }

    /// Windows' accent colour may have changed: the themes that follow it get
    /// the new one, with no restart.
    fn follow_windows_accent(&mut self) {
        if !self.cfg.current.general.windows_accent || !config::accent::set(config::accent::read()) {
            return;
        }
        if self.cfg.reload(&self.config_text).is_ok() {
            self.apply_config();
            self.redraw();
        }
        crate::settings::window::reread();
    }

    /// Looks whether the island's colours still are the desktop's.
    fn look_at_wallpaper(&self, changed: bool) {
        if self.cfg.current.theme == config::WALLPAPER_THEME {
            crate::wallpaper::colours::look(changed, self.tx.clone());
        }
    }

    fn apply_autostart(&self) {
        // A test's app is never the one Windows starts.
        if cfg!(test) {
            return;
        }
        if let Err(e) = crate::autostart::apply(self.cfg.current.general.start_with_windows) {
            log::debug(&format!("start with windows failed: {e}"));
        }
    }

    /// The island's theme, its tint leaning towards the music's colour
    /// while it plays (with that option on).
    fn island_theme(&self) -> crate::config::Theme {
        let theme = self.cfg.current.active_theme().clone();
        let theme = match self.tinted {
            Some(c) => crate::config::Theme { tint: crate::render::music_tint(theme.tint, c), ..theme },
            None => theme,
        };
        if self.solid_now { solid_of(theme) } else { theme }
    }

    fn set_island_theme(&mut self) {
        if let Err(e) = self.visual.set_theme(&self.island_theme()) {
            log::debug(&format!("theme failed: {e}"));
        }
    }

    /// Tints the island with the playing music's colour, or stops.
    fn follow_music_colour(&mut self, live: Option<crate::config::Rgba>) {
        let want = music_colour(live, self.cfg.current.music.tint, self.size);
        let solid = solid_closed(self.cfg.current.island.solid, self.size);
        if want != self.tinted || solid != self.solid_now {
            self.tinted = want;
            self.solid_now = solid;
            self.set_island_theme();
        }
    }

    fn apply_config(&mut self) {
        // Settings may have switched it already; the words are drawn again below.
        if crate::i18n::apply(&self.cfg.current.general.language) {
            // Changed in the file: an open Settings window follows too.
            crate::settings::window::reread();
        }
        self.set_island_theme();
        crate::calendar::feeds::set_notes(self.cfg.current.calendar.notes);
        crate::music::session::set_player(&self.cfg.current.music.player);
        self.tray.set_visible(tray_visible(&self.cfg.current));
        let cfg = &self.cfg.current;
        taskbar::sync(cfg, &self.dev, &self.tx);
        let new_order = panel_ids(cfg);
        let old_order: Vec<PanelId> = self.panels.iter().map(|p| p.id()).collect();
        if new_order != old_order {
            self.tab_slide = TabSlide::default();
            let active_id = old_order.get(self.active).copied();
            let old = std::mem::take(&mut self.panels);
            self.panels = arrange_panels(&new_order, old, &self.tx);
            self.active = active_id.and_then(|id| self.panels.iter().position(|p| p.id() == id)).unwrap_or(0);
        }
        // Its tab may have been switched off, and game mode with it.
        self.in_game = self.game().is_some();
        self.update_foreground_watch();
        self.tell_tabs();
        let hwnd = self.tx.hwnd();
        for p in self.panels.iter_mut() {
            let mut ctx = Ctx { cfg: &self.cfg.current, tx: &self.tx, hwnd, dev: &self.dev };
            p.on_event(&AppEvent::ConfigChanged, &mut ctx);
        }
        self.presence = self.compute_presence();
        if self.size != SizeClass::Expanded && !self.size.is_popup() {
            self.size = self.rest_size();
        }
        self.refresh_monitor();
        self.apply_visibility();
        self.update_sources();
        self.redraw();
    }

    fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
        taskbar::set_paused(paused);
        if paused {
            self.collapse();
        }
        self.apply_visibility();
        self.refresh_rest();
    }

    /// Shows/hides the window for pause and fullscreen, and runs the poll only
    /// while the island is visible.
    fn apply_visibility(&mut self) {
        let show = !self.paused && self.presence != Presence::Hidden;
        self.sync_closed_input(!self.shrinking);
        self.update_volume_keys();
        let _ = self.visual.set_visible(show);
        unsafe {
            let _ = ShowWindow(self.hwnd(), if show { SW_SHOWNOACTIVATE } else { SW_HIDE });
        }
        let follow = self.cfg.current.general.follow == FollowMode::Follow;
        self.set_polling(polls(show, self.paused, self.presence, follow, self.monitor_count));
        for p in self.panels.iter_mut() {
            p.on_visibility(show);
        }
        self.update_tick();
    }

    fn set_polling(&mut self, on: bool) {
        if on == self.polling {
            return;
        }
        self.polling = on;
        unsafe {
            if on {
                SetTimer(Some(self.hwnd()), TIMER_POLL, POLL_MS, None);
            } else {
                let _ = KillTimer(Some(self.hwnd()), TIMER_POLL);
            }
        }
    }

    fn refresh_monitor(&mut self) {
        self.monitor_count = monitors::enumerate().len();
        if let Some(m) = choose_monitor(&self.cfg.current) {
            self.monitor = m;
        }
        if let Err(e) = self.resize_content().and_then(|_| self.place(self.size, false)) {
            log::debug(&format!("place failed: {e}"));
        }
        self.redraw();
    }

    /// Dragged files go to the tabs there are.
    fn tell_tabs(&self) {
        let has = |id| self.panels.iter().any(|p| p.id() == id);
        crate::shelf::drop::set_tabs(has(PanelId::Shelf), has(PanelId::Tools));
        crate::send::drop::set_tab(has(PanelId::Send));
    }

    /// Foreground hooks run only when something depends on them.
    fn update_foreground_watch(&self) {
        let i = &self.cfg.current.island;
        if self.in_game || self.watches_for_games() || i.hide_in_fullscreen || i.fullscreen_clock || i.dodge != Dodge::Off || taskbar::enabled() {
            foreground::start(self.hwnd());
        } else {
            foreground::stop();
        }
    }

    fn compute_presence(&self) -> Presence {
        let cfg = &self.cfg.current.island;
        let screen = self.monitor.rect;
        if self.off_warned.is_some() {
            return Presence::Normal;
        }
        let (fullscreen, maximized) = foreground::screen_state(&foreground::app_windows(screen), screen);
        if self.in_game {
            return crate::presence::presence_in_game(fullscreen);
        }
        presence(fullscreen, maximized, cfg)
    }

    fn on_foreground(&mut self) {
        let new = self.compute_presence();
        if new == self.presence {
            return;
        }
        let was_hidden = self.presence == Presence::Hidden;
        self.presence = new;
        if new == Presence::Hidden {
            self.collapse();
            self.dwell = HoverDwell::default();
        } else if new == Presence::FullscreenClock {
            self.collapse();
            self.waiting.extend(self.popups.clear());
            unsafe {
                let _ = KillTimer(Some(self.hwnd()), TIMER_POPUP);
            }
            if let Err(e) = self.place(self.rest_size(), !was_hidden) {
                log::debug(&format!("presence place failed: {e}"));
            }
            self.redraw();
            let _ = self.visual.set_content_opacity(1.0);
        } else if self.size != SizeClass::Expanded {
            let _ = self.visual.fade_content(0.0, FADE_OUT_MS, 0);
            // Coming back from hidden: jump, don't animate from a stale shape.
            if let Err(e) = self.place(self.rest_size(), !was_hidden) {
                log::debug(&format!("presence place failed: {e}"));
            }
            if was_hidden {
                if !crate::monitors::game_holds_screen() {
                    self.come_to_front();
                }
                self.redraw();
                let _ = self.visual.set_content_opacity(1.0);
            }
        }
        let _ = self.visual.set_bars(None);
        self.apply_visibility();
    }

    /// Cursor poll: hover dwell opens the island; follows the cursor across
    /// monitors while closed; collapses if the cursor left without a leave event.
    fn on_poll(&mut self) {
        let mut pt = POINT::default();
        if unsafe { GetCursorPos(&mut pt) }.is_err() {
            return;
        }
        if self.presence.blocks_island() {
            // Hidden or clock-only for a fullscreen app: only follow the cursor to a
            // screen without one, and at this screen's top edge look again whether
            // the fullscreen app is still there.
            self.follow_cursor();
            let band = (HIDDEN_RECHECK_BAND_DIP * self.monitor.scale).round() as i32;
            let screen = self.monitor.rect;
            let near = match self.cfg.current.island.side {
                IslandSide::Top => pt.y - screen.top,
                IslandSide::Left => pt.x - screen.left,
                IslandSide::Right => screen.right - pt.x,
            };
            if self.presence.blocks_island() && screen.contains(pt.x, pt.y) && near <= band {
                foreground::refresh_hook();
                self.on_foreground();
            }
            if self.presence.blocks_island() {
                return;
            }
        }
        if self.dragging.is_some() || self.bar_drag.is_some() || self.tab_drag.is_some() || self.carry.is_some() || self.pressed_in || self.picker.is_some() {
            return;
        }
        let inside = self.hot_zone().contains(pt.x, pt.y);
        let now = unsafe { GetTickCount64() };
        let island = &self.cfg.current.island;
        let delay = island.hover_delay_ms + if island.side == IslandSide::Top || self.size == SizeClass::Expanded { 0 } else { SIDE_DWELL_MS };
        if self.size == SizeClass::Expanded {
            self.dwell.update(inside, now, delay);
            if inside {
                self.held_until = None;
            }
            if !inside && !self.collapse_pending && !held_open(self.held_until, now) && !self.panels[self.active].holds_open() {
                self.schedule_collapse();
            }
            return;
        }
        if self.popups.asks() {
            // Its buttons are there to be pressed: it stays below the pointer.
            if inside {
                self.popups.hold(now + ASK_HOLD_MS);
            }
            return;
        }
        if opens_on_hover(self.cfg.current.island.open_on) && self.dwell.update(inside, now, delay) {
            self.open_from_closed();
            return;
        }
        if !self.waiting.is_empty() {
            self.show_waiting();
        }
        if !inside {
            self.follow_cursor();
        }
    }

    /// Moves the island to the cursor's monitor when it follows the cursor.
    fn follow_cursor(&mut self) {
        let follow = self.cfg.current.general.follow == FollowMode::Follow;
        if follow && self.monitor_count > 1 {
            if let Some(m) = monitors::cursor_monitor() {
                if m.id != self.monitor.id {
                    self.refresh_monitor();
                    self.on_foreground();
                }
            }
        }
    }

    fn schedule_collapse(&mut self) {
        self.collapse_pending = true;
        let delay = self.cfg.current.island.collapse_delay_ms;
        unsafe {
            SetTimer(Some(self.hwnd()), TIMER_COLLAPSE, delay, None);
        }
    }

    fn open_settings(&self) {
        crate::settings::window::open(&self.dev);
        // For the card of the theme made from it.
        crate::wallpaper::colours::look(false, self.tx.clone());
    }

    fn run_tray(&mut self, cmd: TrayCommand) {
        match cmd {
            TrayCommand::OpenSettings => self.open_settings(),
            TrayCommand::TogglePause => self.set_paused(!self.paused),
            TrayCommand::Restart => self.restart(),
            TrayCommand::Quit => self.quit(),
            TrayCommand::Update => self.install_update(),
            TrayCommand::ShowWindowsTaskbar | TrayCommand::UsePixelPerchTaskbar => {
                let enabled = cmd == TrayCommand::UsePixelPerchTaskbar;
                let value = if enabled { "true" } else { "false" };
                let saved = if self.cfg.current.taskbar.preview {
                    crate::settings::edit::save_keys("taskbar", &[("preview", "false"), ("enabled", value)])
                } else {
                    crate::settings::edit::save_key("taskbar", "enabled", value)
                };
                match saved {
                    // Act at once; the config watcher's reload then finds nothing to change.
                    Ok(cfg) => taskbar::sync(&cfg, &self.dev, &self.tx),
                    Err(e) => {
                        log::debug(&format!("taskbar switch failed: {e}"));
                        self.push_popup(PopupKind::Error(e.to_string()));
                    }
                }
            }
        }
    }

    fn restart(&mut self) {
        // Release the single-instance mutex so the new copy can start.
        unsafe {
            let _ = CloseHandle(self.mutex);
        }
        self.mutex = HANDLE::default();
        if let Ok(exe) = std::env::current_exe() {
            let _ = std::process::Command::new(exe).spawn();
        }
        self.quit();
    }

    /// Nothing can be drawn any more: starts again as soon as that helps.
    fn on_gpu_timer(&mut self) {
        if !crate::render::lost::may_restart(self.started.elapsed(), crate::render::device::works()) {
            return;
        }
        unsafe {
            let _ = KillTimer(Some(self.hwnd()), TIMER_GPU);
        }
        log::debug("the graphics device is back: starting again");
        self.restart();
    }

    /// The setup takes over, and starts the new version.
    fn install_update(&mut self) {
        match update::install() {
            Ok(()) => self.quit(),
            Err(e) => self.push_popup(PopupKind::Error(e)),
        }
    }

    fn on_update(&mut self, s: Status) {
        let version = match &s {
            Status::Ready(o) => o.version.clone(),
            _ => String::new(),
        };
        if update::note(s) {
            self.note(GLYPH_UPDATE, tr("Update ready"), &trf("{}: open the island and click Update", &[&version]));
        }
        crate::settings::window::refresh();
        self.redraw();
    }

    /// Notifications were set up, or not.
    fn on_identity(&mut self, how: &Outcome) {
        match how {
            // It counts from the next start on.
            Outcome::Done => self.run_tray(TrayCommand::Restart),
            Outcome::Declined => self.note(GLYPH_BELL_OFF, tr("Not set up"), tr("Permission wasn't given")),
            Outcome::Failed(e) => self.push_popup(PopupKind::Error(trf("Notifications couldn't be set up: {}", &[e]))),
        }
    }

    /// Not at once: destroying the window frees what is running here.
    fn quit(&self) {
        unsafe {
            let _ = PostMessageW(Some(self.hwnd()), WM_APP_QUIT, WPARAM(0), LPARAM(0));
        }
    }

    /// The tray icon's menu, at the cursor.
    fn show_app_menu(&mut self) {
        if let Some(cmd) = self.tray.show_menu(self.paused, taskbar::enabled(), matches!(update::status(), Status::Ready(_)), crate::window::tray::wants_dark_menu(self.cfg.current.active_theme())) {
            self.run_tray(cmd);
        }
    }

    fn track_leave(&mut self) {
        if self.tracking_leave {
            return;
        }
        let mut tme = TRACKMOUSEEVENT {
            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE,
            hwndTrack: self.hwnd(),
            dwHoverTime: 0,
        };
        self.tracking_leave = unsafe { TrackMouseEvent(&mut tme).is_ok() };
    }

    /// The area that counts as "on the island" right now.
    fn hot_zone(&self) -> RectI {
        let side = self.cfg.current.island.side;
        let px = |d: f32| (d * self.monitor.scale).round() as i32;
        if self.size == SizeClass::Expanded {
            hover_zone(self.target_rect, self.area, side)
        } else if side != IslandSide::Top {
            catch_beside(self.target_rect, self.area, self.monitor.rect, side, px(BAR_CATCH_DIP))
        } else {
            catch_zone(self.target_rect, self.area.top, self.monitor.rect.top, px(BAR_CLEAR_DIP), px(BAR_CATCH_DIP))
        }
    }

    /// Whether a press here takes hold of the island: on its handle, or on the
    /// closed island.
    fn on_handle(&self, lparam: LPARAM) -> bool {
        let (x, y) = self.dip_from_lparam(lparam);
        match self.size {
            SizeClass::Expanded => hit_test(&self.hits, x, y).is_some_and(|h| h.action == Action::Grip),
            size if size.is_popup() => false,
            _ => !self.idle_hidden() && !self.shrinking && self.presence != Presence::FullscreenClock,
        }
    }

    fn cursor_inside(&self) -> bool {
        self.pointer().is_some_and(|pt| self.hot_zone().contains(pt.x, pt.y))
    }

    /// Returns `Some` when the message was fully handled.
    /// Makes the field show `want` where the composition was: Backspace
    /// over the part that changed, then the rest typed, as keys would.
    fn ime_retype(&mut self, want: &str) {
        let (back, add) = ime_steps(&self.ime_typed, want);
        let mut changed = false;
        for _ in 0..back {
            changed |= self.with_active(|p, ctx| p.on_key(VK_BACK, ctx));
            changed |= self.with_active(|p, ctx| p.on_char('\u{8}', ctx));
        }
        for c in add.chars() {
            changed |= self.with_active(|p, ctx| p.on_char(c, ctx));
        }
        self.ime_typed = want.to_string();
        if changed {
            self.redraw();
        }
    }

    pub fn handle_message(&mut self, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_APP_EVENT => {
                while let Ok(e) = self.rx.try_recv() {
                    self.on_event(e);
                }
                Some(LRESULT(0))
            }
            WM_SETTINGCHANGE => {
                // Transparency effects switched on/off: glass or dense tint.
                self.set_island_theme();
                // The colours changed (the accent too): look again in a moment.
                if colours_changed(lparam) {
                    if self.cfg.current.general.windows_accent {
                        unsafe {
                            SetTimer(Some(self.hwnd()), TIMER_ACCENT, ACCENT_WAIT_MS, None);
                        }
                    } else {
                        // Forgotten, so switching the option on later reads the new one.
                        config::accent::set(None);
                    }
                }
                if wparam.0 == SPI_SETDESKWALLPAPER.0 as usize {
                    self.look_at_wallpaper(true);
                }
                // A bar along the top came, went or moved: the island goes below it.
                if wparam.0 == windows::Win32::UI::WindowsAndMessaging::SPI_SETWORKAREA.0 as usize {
                    self.follow_work_area();
                }
                None
            }
            WM_APP_SHOW => {
                self.set_paused(false);
                // Only an explicit Settings request or a manual relaunch sends this.
                self.open_settings();
                Some(LRESULT(0))
            }
            WM_APP_ANIM_DONE => {
                self.finish_shrink();
                Some(LRESULT(0))
            }
            WM_APP_FOREGROUND => {
                // Once more in a moment: some change after they have said so.
                self.recheck_looks = RECHECK_LOOKS;
                unsafe {
                    SetTimer(Some(self.hwnd()), TIMER_SETTLE, SETTLE_MS, None);
                    SetTimer(Some(self.hwnd()), TIMER_RECHECK, RECHECK_MS, None);
                }
                if self.size != SizeClass::Expanded {
                    self.follow_cursor();
                }
                self.on_foreground();
                self.look_for_game();
                taskbar::on_foreground();
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE if self.carry.is_some() => {
                self.carry_on();
                Some(LRESULT(0))
            }
            WM_LBUTTONUP if self.carry.is_some() => {
                let carried = self.let_go();
                unsafe {
                    let _ = ReleaseCapture();
                }
                // A click on the closed island opens it at once.
                if !carried && self.size != SizeClass::Expanded && !self.idle_hidden() && !self.shrinking {
                    self.open_from_closed();
                }
                Some(LRESULT(0))
            }
            WM_LBUTTONDOWN if self.on_handle(lparam) => {
                self.take_hold();
                Some(LRESULT(0))
            }
            WM_LBUTTONDOWN if self.size == SizeClass::Expanded && self.grab_bar(lparam) => Some(LRESULT(0)),
            WM_MOUSEMOVE if self.bar_drag.is_some() => {
                let (x, y) = self.dip_from_lparam(lparam);
                self.drag_bar(x, y);
                Some(LRESULT(0))
            }
            WM_LBUTTONUP if self.bar_drag.is_some() => {
                self.bar_drag = None;
                unsafe {
                    let _ = ReleaseCapture();
                }
                if !self.cursor_inside() {
                    self.schedule_collapse();
                }
                Some(LRESULT(0))
            }
            WM_LBUTTONDOWN => {
                let (x, y) = self.dip_from_lparam(lparam);
                // A mouse may drag a tab; a finger swipes between them.
                if self.size == SizeClass::Expanded && self.over_tabs(x, y) && !touch::from_finger() {
                    if let Some(Action::SelectTab(id)) = hit_test(&self.hits, x, y).map(|h| h.action.clone()) {
                        self.tab_drag = Some((id, self.along_tabs(x, y), false));
                        self.press = None;
                        self.touch = None;
                        unsafe {
                            SetCapture(self.hwnd());
                        }
                        return Some(LRESULT(0));
                    }
                }
                if let Some(h) = hit_test(&self.hits, x, y).filter(|h| h.drag).cloned() {
                    unsafe {
                        SetCapture(self.hwnd());
                    }
                    self.dragging = Some((h.rect, h.action.clone()));
                    self.drag_to(x, false);
                }
                self.press = hit_test(&self.hits, x, y).and_then(|h| drag_out(&h.action)).map(|a| (x, y, a));
                if self.dragging.is_none() && self.size == SizeClass::Expanded && self.with_active(|p, ctx| p.on_press(x, y, ctx)) {
                    unsafe {
                        SetCapture(self.hwnd());
                    }
                    self.pressed_in = true;
                    self.redraw();
                }
                self.touch = None;
                // A finger may swipe or scroll: it doesn't drag items out.
                if self.size == SizeClass::Expanded && self.dragging.is_none() && !self.pressed_in && touch::from_finger() {
                    self.press = None;
                    self.touch = Some(TouchDrag::new(x, y, self.over_tabs(x, y)));
                    unsafe {
                        SetCapture(self.hwnd());
                    }
                }
                Some(LRESULT(0))
            }
            WM_CLIPBOARDUPDATE => {
                unsafe {
                    SetTimer(Some(self.hwnd()), TIMER_CLIP, CLIP_SETTLE_MS, None);
                }
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_ACCENT => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd()), TIMER_ACCENT);
                }
                self.follow_windows_accent();
                Some(LRESULT(0))
            }
            WM_APP_GPU_LOST => {
                // Every failed drawing says so; the first one is enough.
                if !std::mem::replace(&mut self.gpu_lost, true) {
                    log::debug("the graphics device is gone");
                    unsafe {
                        SetTimer(Some(self.hwnd()), TIMER_GPU, GPU_CHECK_MS, None);
                    }
                }
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_GPU => {
                self.on_gpu_timer();
                Some(LRESULT(0))
            }
            WM_APP_FRAME => {
                self.glide_frame();
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_AREA => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd()), TIMER_AREA);
                }
                self.follow_work_area();
                None
            }
            WM_TIMER if wparam.0 == TIMER_IDLE => {
                // The next minute (redrawing sets the timer again).
                self.redraw();
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_REST => {
                // Open again: it rests once it is closed.
                unsafe {
                    let _ = KillTimer(Some(self.hwnd()), TIMER_REST);
                }
                if self.size != SizeClass::Expanded {
                    self.dev.rest();
                }
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_LYRIC => {
                // One-shot: kill immediately; redraw arms the next boundary if still needed.
                unsafe {
                    let _ = KillTimer(Some(self.hwnd()), TIMER_LYRIC);
                }
                if self.size == SizeClass::Music && !self.paused && self.presence != Presence::Hidden {
                    self.redraw();
                }
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_RECHECK => {
                self.recheck_looks = self.recheck_looks.saturating_sub(1);
                if self.recheck_looks == 0 {
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd()), TIMER_RECHECK);
                    }
                }
                self.on_foreground();
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_SETTLE => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd()), TIMER_SETTLE);
                }
                foreground::refresh_hook();
                self.on_foreground();
                self.look_for_game();
                taskbar::on_foreground();
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_DAILY => {
                self.route_to_panels(&AppEvent::DailyWallpaper);
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_CLIP => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd()), TIMER_CLIP);
                }
                self.route_to_panels(&AppEvent::ClipboardChanged);
                Some(LRESULT(0))
            }
            WM_CHAR if self.size == SizeClass::Expanded => {
                let c = joined(&mut self.half_char, wparam.0 as u16);
                if c.is_some_and(|c| self.with_active(|p, ctx| p.on_char(c, ctx))) {
                    self.redraw();
                }
                Some(LRESULT(0))
            }
            // A keyboard that composes shows what it puts together in a box of
            // its own, away from our drawn field. The box is turned off and
            // the composition is typed into the field as it changes.
            WM_IME_SETCONTEXT => {
                let lp = LPARAM(lparam.0 & !(ISC_SHOWUICOMPOSITIONWINDOW as isize));
                Some(unsafe { DefWindowProcW(self.hwnd(), msg, wparam, lp) })
            }
            WM_IME_STARTCOMPOSITION if self.size == SizeClass::Expanded => {
                self.ime_typed.clear();
                Some(LRESULT(0))
            }
            WM_IME_COMPOSITION if self.size == SizeClass::Expanded => {
                let flags = lparam.0 as u32;
                if flags & GCS_RESULTSTR.0 != 0 {
                    let done = ime_string(self.hwnd(), GCS_RESULTSTR);
                    self.ime_retype(&done);
                    self.ime_typed.clear();
                }
                if flags & GCS_COMPSTR.0 != 0 || flags & GCS_RESULTSTR.0 == 0 {
                    // Nothing named: the composition was taken back.
                    let now = if flags & GCS_COMPSTR.0 != 0 { ime_string(self.hwnd(), GCS_COMPSTR) } else { String::new() };
                    self.ime_retype(&now);
                }
                Some(LRESULT(0))
            }
            WM_IME_ENDCOMPOSITION if self.size == SizeClass::Expanded => {
                // Ended with nothing given: what was shown goes.
                self.ime_retype("");
                Some(LRESULT(0))
            }
            WM_APP_PREVIEW => {
                if let (Some(p), Some(s)) = (&mut self.preview, Signal::from_id(wparam.0)) {
                    p.on_signal(s, lparam, &self.dev, self.cfg.current.active_theme());
                }
                Some(LRESULT(0))
            }
            WM_APP_PICKER => {
                if let Some(s) = picker::Signal::from_id(wparam.0) {
                    self.on_picker(s, lparam);
                }
                Some(LRESULT(0))
            }
            WM_CLOSE => {
                // Alt+F4 while typing in the island.
                self.collapse();
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_KEYS => {
                self.update_hotkeys();
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_SHOT => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd()), TIMER_SHOT);
                }
                self.take_shot(self.shot_whole);
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_PREVIEW => {
                if let Some(p) = &mut self.preview {
                    p.on_timer();
                }
                Some(LRESULT(0))
            }
            WM_HOTKEY => {
                match Job::from_id(wparam.0) {
                    Some(Job::Search) if self.picker.is_none() => self.toggle_search(),
                    Some(Job::Screenshot) => self.take_shot(false),
                    Some(Job::ToggleIsland) if self.picker.is_none() => self.toggle_island(),
                    Some(Job::Game) => self.toggle_game(),
                    Some(Job::Cool) => {
                        self.tell_game(crate::game::panel::GameAction::Cool);
                        self.sync_heat();
                    }
                    _ => {}
                }
                Some(LRESULT(0))
            }
            WM_KEYDOWN if self.size == SizeClass::Expanded => {
                let key = VIRTUAL_KEY(wparam.0 as u16);
                if self.with_active(|p, ctx| p.on_key(key, ctx)) {
                    self.redraw();
                }
                Some(LRESULT(0))
            }
            // Alt let go after Alt+Space: no menu to go into.
            WM_SYSKEYUP | WM_SYSCHAR if self.size == SizeClass::Expanded => Some(LRESULT(0)),
            // Sideways (a tilted wheel, two fingers on a touchpad) goes from tab
            // to tab anywhere on the island: right is the next one.
            WM_MOUSEHWHEEL if self.size == SizeClass::Expanded => {
                self.turn_tabs(((wparam.0 >> 16) & 0xFFFF) as i16 as i32);
                Some(LRESULT(0))
            }
            WM_MOUSEWHEEL if self.size == SizeClass::Expanded => {
                let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as i32;
                // The wheel tells where on the screen, everything else where in the window.
                let (sx, sy) = ((lparam.0 & 0xFFFF) as i16 as i32, ((lparam.0 >> 16) & 0xFFFF) as i16 as i32);
                let s = self.monitor.scale;
                let (x, y) = ((sx - self.target_rect.left) as f32 / s, (sy - self.target_rect.top) as f32 / s);
                // Over the tabs it goes from tab to tab: down is the next one.
                if self.over_tabs(x, y) {
                    self.turn_tabs(-delta);
                    return Some(LRESULT(0));
                }
                self.panels[self.active].on_hover(x, y);
                if let Some(info) = self.scroll.filter(|i| i.over(x, y)).filter(|_| self.panels[self.active].smooth_wheel() && crate::ui::hover::animations_on()) {
                    // The tab glides to where the turn takes it; a turn in the
                    // middle of a glide carries on from the speed it has.
                    if !self.glide.moving() {
                        self.glide.jump(info.offset);
                    }
                    if info.bar {
                        self.glide.wheel(delta, info.step * crate::ui::glide::BOOST, info.max());
                    } else {
                        // Pages (months, Quick Controls' tiles) snap one by one.
                        self.glide.wheel_pages(delta, info.step, info.max(), crate::ui::glide::now_ms());
                    }
                    self.start_glide();
                    return Some(LRESULT(0));
                }
                if self.panels[self.active].on_wheel(delta) {
                    self.redraw();
                }
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE if self.touch.is_some() => {
                // A finger still down keeps the island open.
                self.collapse_pending = false;
                unsafe {
                    let _ = KillTimer(Some(self.hwnd()), TIMER_COLLAPSE);
                }
                let (x, y) = self.dip_from_lparam(lparam);
                let notches = self.touch.as_mut().map_or(0, |t| t.move_to(x, y));
                if notches != 0 && !self.over_tabs(x, y) {
                    self.panels[self.active].on_hover(x, y);
                    if self.panels[self.active].on_wheel(notches) {
                        self.redraw();
                    }
                }
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE if self.press.is_some() => {
                let (x, y) = self.dip_from_lparam(lparam);
                if let Some((_, _, a)) = self.press.take_if(|(px, py, _)| (x - *px).hypot(y - *py) >= DRAG_START_DIP) {
                    self.panel_action(&a);
                }
                Some(LRESULT(0))
            }
            // Taken away (another window came up): no button-up follows.
            WM_CAPTURECHANGED => {
                self.let_go();
                self.end_tab_drag();
                if std::mem::take(&mut self.pressed_in) && self.with_active(|p, ctx| p.on_press_end(false, ctx)) {
                    self.redraw();
                }
                self.dragging = None;
                self.bar_drag = None;
                self.press = None;
                // A finger kept the island open; with it gone, close as a
                // pointer that left would.
                if self.touch.take().is_some() && !self.cursor_inside() {
                    self.schedule_collapse();
                }
                None
            }
            WM_MOUSEMOVE if self.tab_drag.is_some() => {
                let (x, y) = self.dip_from_lparam(lparam);
                self.drag_tab(self.along_tabs(x, y));
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE if self.pressed_in => {
                let (x, y) = self.dip_from_lparam(lparam);
                self.panels[self.active].on_press_move(x, y);
                self.redraw();
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE if self.dragging.is_some() => {
                let (x, _) = self.dip_from_lparam(lparam);
                self.drag_to(x, false);
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE => {
                self.collapse_pending = false;
                unsafe {
                    let _ = KillTimer(Some(self.hwnd()), TIMER_COLLAPSE);
                }
                self.track_leave();
                if matches!(self.size, SizeClass::Expanded | SizeClass::Ask) && !touch::from_finger() {
                    let (x, y) = self.dip_from_lparam(lparam);
                    self.hover.set_pointer(Some((x, y)));
                    self.apply_hover();
                    // The pointer over a scrolling tab shows its bar.
                    if self.scroll.is_some_and(|i| i.over(x, y)) && Self::now_ms().saturating_sub(self.bar_woke) > BAR_WAKE_MS {
                        self.sync_scrollbar(self.scroll, true);
                    }
                }
                Some(LRESULT(0))
            }
            WM_MOUSELEAVE => {
                self.tracking_leave = false;
                self.hover.set_pointer(None);
                self.apply_hover();
                self.schedule_collapse();
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_COLLAPSE => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd()), TIMER_COLLAPSE);
                }
                self.collapse_pending = false;
                if self.tab_drag.is_none() && self.bar_drag.is_none() && !self.cursor_inside()
                    && !held_open(self.held_until, Self::now_ms()) && !self.panels[self.active].holds_open()
                {
                    self.collapse();
                }
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_POLL => {
                self.on_poll();
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_POPUP => {
                self.show_current_popup();
                Some(LRESULT(0))
            }
            WM_INPUT => {
                if let Some(on) = sources::caps_lock_from_raw_input(lparam) {
                    self.on_event(AppEvent::CapsLock(on));
                }
                // DefWindowProc must still run for WM_INPUT cleanup.
                None
            }
            // The app that is replaced by an update goes another way (`is_being_closed`).
            WM_ENDSESSION if wparam.0 != 0 => {
                self.panels.iter_mut().for_each(|p| p.on_shutdown());
                None
            }
            WM_POWERBROADCAST => {
                if let Some(b) = sources::brightness_from_broadcast(wparam, lparam) {
                    if self.brightness_primed {
                        self.on_event(AppEvent::Brightness(b));
                    }
                    self.brightness_primed = true;
                }
                Some(LRESULT(1))
            }
            WM_LBUTTONUP if self.popups.asks() && self.size == SizeClass::Ask => {
                let (x, y) = self.dip_from_lparam(lparam);
                if !self.shrinking {
                    self.answer_popup(x, y);
                }
                Some(LRESULT(0))
            }
            WM_LBUTTONUP if self.size.is_popup() => {
                if let Some((id, name)) = app_of_popup(self.popups.current(Self::now_ms())) {
                    // Checked and opened as a shell item, never as a command line.
                    crate::search::running::go_to(id, name);
                    self.waiting.extend(self.popups.clear());
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd()), TIMER_POPUP);
                    }
                    // The app is coming: the island doesn't open under the pointer.
                    self.dwell.block_until_leave();
                    self.close_popup();
                }
                Some(LRESULT(0))
            }
            WM_LBUTTONUP if self.size != SizeClass::Expanded => {
                let (x, y) = self.island_px(lparam);
                if !opens_on_hover(self.cfg.current.island.open_on) && !self.idle_hidden() && !self.shrinking
                    && (0..self.target_rect.width()).contains(&x) && (0..self.target_rect.height()).contains(&y)
                {
                    self.open_from_closed();
                }
                Some(LRESULT(0))
            }
            WM_LBUTTONUP => {
                if self.tab_drag.is_some() {
                    // Saved before letting go, as with sliders below.
                    let moved = self.end_tab_drag();
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    if !moved {
                        let (x, y) = self.island_px(lparam);
                        self.on_click(x, y);
                    } else if !self.cursor_inside() {
                        self.schedule_collapse();
                    }
                    return Some(LRESULT(0));
                }
                if let Some(t) = self.touch.take() {
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    let (x, y) = self.dip_from_lparam(lparam);
                    let lift = t.lift(x, y);
                    match lift {
                        Lift::Tap => {}
                        Lift::NextTab => self.turn_tabs(WHEEL_NOTCH),
                        Lift::PreviousTab => self.turn_tabs(-WHEEL_NOTCH),
                        Lift::Close => self.collapse(),
                        Lift::Nothing => {}
                    }
                    // The finger held the close back; lifted off the island,
                    // it closes as a pointer that left would.
                    if !matches!(lift, Lift::Close) && !self.cursor_inside() {
                        self.schedule_collapse();
                    }
                    if t.moved() {
                        self.press = None;
                        return Some(LRESULT(0));
                    }
                }
                if self.dragging.is_some() {
                    // Finished before letting go: that runs WM_CAPTURECHANGED
                    // at once, which drops the drag.
                    let (x, _) = self.dip_from_lparam(lparam);
                    self.drag_to(x, true);
                    self.dragging = None;
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    return Some(LRESULT(0));
                }
                self.press = None;
                if std::mem::take(&mut self.pressed_in) {
                    let redraw = self.with_active(|p, ctx| p.on_press_end(true, ctx));
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    if redraw {
                        self.redraw();
                    }
                    return Some(LRESULT(0));
                }
                let (x, y) = self.island_px(lparam);
                self.on_click(x, y);
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_TICK => {
                if self.size == SizeClass::Expanded {
                    self.redraw();
                }
                Some(LRESULT(0))
            }
            // The tray icon's menu, also when that icon is hidden (#22).
            WM_RBUTTONUP => {
                self.show_app_menu();
                Some(LRESULT(0))
            }
            WM_APP_TRAY => {
                let mouse = (lparam.0 as u32) & 0xFFFF;
                if mouse == WM_RBUTTONUP || mouse == WM_LBUTTONUP {
                    self.show_app_menu();
                }
                Some(LRESULT(0))
            }
            WM_DISPLAYCHANGE | WM_DPICHANGED => {
                self.picker = None;
                self.refresh_monitor();
                self.on_foreground();
                taskbar::on_displays_changed();
                Some(LRESULT(0))
            }
            m if m == self.taskbar_created && m != 0 => {
                self.tray.readd();
                popup::osd::watch();
                Some(LRESULT(0))
            }
            _ => None,
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        taskbar::shutdown();
        tools::convert::end();
        foreground::stop();
        popup::osd::stop();
        if let Some(h) = self.brightness.take() {
            sources::unregister_brightness(h);
        }
        if !self.mutex.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.mutex);
            }
        }
    }
}

/// The composing keyboard's string of this kind (what it is putting
/// together, or what it gives).
fn ime_string(hwnd: HWND, kind: IME_COMPOSITION_STRING) -> String {
    unsafe {
        let ctx = ImmGetContext(hwnd);
        if ctx.is_invalid() {
            return String::new();
        }
        let bytes = ImmGetCompositionStringW(ctx, kind, None, 0);
        let mut buf = vec![0u16; (bytes.max(0) as usize).div_ceil(2)];
        if !buf.is_empty() {
            ImmGetCompositionStringW(ctx, kind, Some(buf.as_mut_ptr().cast()), bytes as u32);
        }
        let _ = ImmReleaseContext(hwnd, ctx);
        String::from_utf16_lossy(&buf)
    }
}

/// How to get from what is typed (`shown`) to `want`: how many characters
/// to take back, then what to type. Only the part that differs is redone.
fn ime_steps(shown: &str, want: &str) -> (usize, String) {
    let same = shown.chars().zip(want.chars()).take_while(|(a, b)| a == b).count();
    (shown.chars().count() - same, want.chars().skip(same).collect())
}

/// The character a `WM_CHAR` completes: some (emoji) come as two.
fn joined(half: &mut Option<u16>, unit: u16) -> Option<char> {
    let first = half.take();
    if (0xD800..0xDC00).contains(&unit) {
        *half = Some(unit);
        return None;
    }
    char::decode_utf16(first.into_iter().chain([unit])).last()?.ok()
}

fn choose_monitor(cfg: &Config) -> Option<MonitorInfo> {
    let list = monitors::enumerate();
    let cursor = monitors::cursor_monitor().map(|m| m.id);
    monitors::pick_monitor(cfg.general.follow, cfg.general.fixed_monitor.as_deref(), cursor.as_deref(), &list).cloned()
}

/// Opens config.toml in the default editor, creating an empty one if missing.
fn open_settings_file() {
    let path = config::config_path();
    if !path.exists() {
        let _ = std::fs::write(&path, "# PixelPerch settings. Empty = all defaults. See README for every option.\n");
    }
    unsafe {
        ShellExecuteW(None, w!("open"), &HSTRING::from(path.as_os_str()), None, None, SW_SHOWNORMAL);
    }
}

/// `WM_SETTINGCHANGE` says "ImmersiveColorSet" when Windows' colours change.
fn colours_changed(lparam: LPARAM) -> bool {
    if lparam.0 == 0 {
        return false;
    }
    unsafe { windows::core::PCWSTR(lparam.0 as *const u16).to_string().is_ok_and(|s| s == "ImmersiveColorSet") }
}

/// Loads config at startup; on error returns defaults plus the error.
pub fn load_startup_config() -> (Config, Option<config::ConfigError>) {
    match config::parse(&read_config_text()) {
        Ok(c) => (c, None),
        Err(e) => (Config::default(), Some(e)),
    }
}

/// The clip and mouse messages both use pixels from the window's top-left.
fn island_region(target: RectI, window: RectI) -> RectI {
    RectI { left: target.left - window.left, top: target.top - window.top, right: target.right - window.left, bottom: target.bottom - window.top }
}

/// How long the notch, opened from elsewhere, waits for the pointer.
const DOCK_HOLD_MS: u64 = 5_000;

/// Whether popups, expanding the island, Quick Controls and volume-key capture
/// are allowed: blocked while paused or in fullscreen suppression (`Hidden` or
/// clock-only `FullscreenClock`).
fn allows_island_action(paused: bool, presence: Presence) -> bool {
    !paused && !presence.blocks_island()
}

/// Whether the cursor poll runs: while the island shows, and while a
/// fullscreen app hides it on one screen, so it can follow the cursor to another.
fn polls(shown: bool, paused: bool, presence: Presence, follow: bool, monitors: usize) -> bool {
    shown || (!paused && presence == Presence::Hidden && follow && monitors > 1)
}

/// Whether an island opened from the dock is still waiting for the pointer.
fn held_open(until: Option<u64>, now: u64) -> bool {
    until.is_some_and(|t| now < t)
}

/// The tab to open with `active` last used, and whether the calendar stands
/// in for Music: it does while nothing plays, until music is back.
fn first_tab(active: usize, music: Option<usize>, calendar: Option<usize>, playing: bool, stood_in: bool) -> (usize, bool) {
    match (music, calendar) {
        (Some(m), Some(c)) if active == m && !playing => (c, true),
        (Some(m), Some(c)) if active == c && playing && stood_in => (m, false),
        _ => (active, stood_in),
    }
}

/// What a click on the dock's battery opens.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ControlsAction {
    /// The notch, on its Quick Controls tab.
    Notch,
    /// Windows' quick settings (Win+A).
    WindowsQuickSettings,
}

/// `notch_can`: the notch has its Quick Controls tab and can open now.
fn controls_action(notch_can: bool) -> ControlsAction {
    if notch_can { ControlsAction::Notch } else { ControlsAction::WindowsQuickSettings }
}

/// The music's colour the island takes (`[music] tint`): closed only, so
/// the open island's text stays easy to read whatever the colour.
/// Whether the island is solid: asked for, and closed (open, it stays glass).
fn solid_closed(on: bool, size: SizeClass) -> bool {
    on && size != SizeClass::Expanded
}

/// `theme` with its tint as one solid colour.
fn solid_of(theme: crate::config::Theme) -> crate::config::Theme {
    let crate::config::Rgba(r, g, b, _) = theme.tint;
    crate::config::Theme { backdrop: crate::config::Backdrop::Solid, tint: crate::config::Rgba(r, g, b, 0xFF), ..theme }
}

/// The thin line's glow: the music's colour, only when the island is asked
/// to take it (Settings, Music); otherwise it keeps its own colour (#7).
fn slim_glow(music: Option<crate::config::Rgba>, on: bool) -> Option<crate::config::Rgba> {
    music.filter(|_| on).map(|c| crate::config::Rgba(c.0, c.1, c.2, 0xCC))
}

fn music_colour(live: Option<crate::config::Rgba>, on: bool, size: SizeClass) -> Option<crate::config::Rgba> {
    live.filter(|_| on && size != SizeClass::Expanded)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// When each tab's content has come to rest after it was picked: what
    /// changes later than its entrance looks as if it popped up. NP_CONFIG and
    /// the rest as in `live_typing`.
    #[test]
    #[ignore = "opens an island for some seconds and reads its pixels"]
    fn live_turning_the_tabs() {
        use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, MSG, PM_REMOVE, PeekMessageW};
        let wait = |ms: u64| {
            let end = std::time::Instant::now() + std::time::Duration::from_millis(ms);
            while std::time::Instant::now() < end {
                let mut m = MSG::default();
                while unsafe { PeekMessageW(&mut m, None, 0, 0, PM_REMOVE) }.as_bool() {
                    unsafe { DispatchMessageW(&m) };
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        };
        let mut cfg = std::env::var("NP_CONFIG").ok().map(|f| config::parse(&std::fs::read_to_string(f).unwrap()).unwrap()).unwrap_or_default();
        cfg.taskbar.enabled = false;
        cfg.preview.enabled = false;
        cfg.general.updates = false;
        cfg.general.show_tray_icon = false;
        cfg.popups = crate::config::PopupsCfg {
            volume: false, mic: false, caps_lock: false, brightness: false, bluetooth: false, bluetooth_gone: false, notifications: false, wifi: false, duration_ms: 1500,
        };
        let _queue = crate::ui_thread().unwrap();
        let hwnd = overlay::create().unwrap();
        let (tx, rx) = EventSender::new(hwnd);
        overlay::attach(hwnd, Box::new(App::new(cfg, tx, rx, HANDLE::default()).unwrap()));
        let app = || unsafe { &mut *(windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(hwnd, windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA) as *mut App) };
        wait(1500);
        app().expand();
        app().held_until = Some(u64::MAX);
        wait(900);
        for id in app().panels.iter().map(|p| p.id()).collect::<Vec<_>>().into_iter().cycle().skip(1).take(app().panels.len() * 2) {
            let s = app().monitor.scale;
            let at = app().target_rect;
            let area = RectI { left: at.left + (20.0 * s) as i32, top: at.top + (46.0 * s) as i32, right: at.right - (20.0 * s) as i32, bottom: at.bottom - (6.0 * s) as i32 };
            let see = || tools::capture::grab(area).unwrap().px;
            let start = std::time::Instant::now();
            app().select_tab(id);
            let blocked = start.elapsed().as_millis();
            let (mut last, mut late) = (see(), Vec::new());
            while start.elapsed().as_millis() < 1500 {
                wait(1);
                let now = see();
                let changed = now.chunks_exact(4).zip(last.chunks_exact(4)).filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 24)).count() * 1000 / (now.len() / 4);
                // A clock's second hand or a wave is no pop.
                if start.elapsed().as_millis() > 330 && changed >= 8 {
                    late.push((start.elapsed().as_millis(), changed as f32 / 10.0));
                }
                last = now;
            }
            late.truncate(6);
            println!("{id:?}: picked in {blocked} ms; changed later (ms, % of it): {late:?}");
        }
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd);
        }
    }

    /// The closed island while an agent is at work, and its popup afterwards:
    /// what the screen shows of it goes to NP_SHOTS. Claude Code is asked for
    /// real, unless its address is set to another. NP_ASK is what it is asked,
    /// and NP_SECONDS how long it may take; who does it stands in data\agent.json
    /// beside the test program.
    #[test]
    #[ignore = "opens an island, starts Claude Code and takes pictures of the screen"]
    fn live_closed_island_while_the_agent_works() {
        use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, MSG, PM_REMOVE, PeekMessageW};
        let wait = |ms: u64| {
            let end = std::time::Instant::now() + std::time::Duration::from_millis(ms);
            while std::time::Instant::now() < end {
                let mut m = MSG::default();
                while unsafe { PeekMessageW(&mut m, None, 0, 0, PM_REMOVE) }.as_bool() {
                    unsafe { DispatchMessageW(&m) };
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        };
        let mut cfg = std::env::var("NP_CONFIG").ok().map(|f| config::parse(&std::fs::read_to_string(f).unwrap()).unwrap()).unwrap_or_default();
        cfg.taskbar.enabled = false;
        cfg.preview.enabled = false;
        cfg.general.updates = false;
        cfg.general.show_tray_icon = false;
        cfg.popups = crate::config::PopupsCfg {
            volume: false, mic: false, caps_lock: false, brightness: false, bluetooth: false, bluetooth_gone: false, notifications: false, wifi: false, duration_ms: 1500,
        };
        // The copy in use has these already.
        (cfg.screenshots.key, cfg.search.key, cfg.island.key) = Default::default();
        let _queue = crate::ui_thread().unwrap();
        let hwnd = overlay::create().unwrap();
        let (tx, rx) = EventSender::new(hwnd);
        overlay::attach(hwnd, Box::new(App::new(cfg, tx, rx, HANDLE::default()).unwrap()));
        let app = || unsafe { &mut *(windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(hwnd, windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA) as *mut App) };
        wait(1200);
        app().expand();
        app().held_until = Some(u64::MAX);
        app().select_tab(PanelId::Ai);
        wait(500);
        let s = app().monitor.scale;
        let (w, _) = island_size_dip(&app().cfg.current.island, SizeClass::Expanded);
        assert!(app().with_active(|p, ctx| p.on_press(w / 2.0, 193.0, ctx)));
        app().with_active(|p, ctx| {
            for c in std::env::var("NP_ASK").unwrap_or("hai".into()).chars().chain(['\r']) {
                p.on_char(c, ctx);
            }
        });
        let take = |name: &str| {
            let r = app().target_rect;
            let shot = tools::capture::grab(RectI { left: r.left - 12, top: r.top, right: r.right + 12, bottom: r.bottom + 12 }).unwrap();
            if let Some(dir) = std::env::var_os("NP_SHOTS") {
                std::fs::write(std::path::Path::new(&dir).join(format!("closed-{name}-{}x{}.raw", r.width() + 24, r.height() + 12)), shot.px).unwrap();
            }
        };
        app().redraw();
        wait(900);
        take("0-open");
        app().collapse();
        let start = std::time::Instant::now();
        let mut seen = std::collections::BTreeSet::new();
        let most = std::env::var("NP_SECONDS").ok().and_then(|s| s.parse().ok()).unwrap_or(12);
        while start.elapsed().as_secs() < most && !seen.contains("popup") {
            wait(120);
            let live = crate::panels::agent_live(&app().panels).map(|l| format!("{} {}", l.title, l.detail.as_ref().map_or("", |d| &d.count)).trim().to_string());
            let popup = app().popups.current(App::now_ms()).filter(|k| matches!(k, PopupKind::Agent { .. })).map(|_| "popup".to_string());
            if let Some(what) = popup.or(live)
                && seen.insert(what.clone())
            {
                // The island springs to its new size first.
                wait(800);
                println!("{:4} s: {what}, at {:.0}% of the screen's scale", start.elapsed().as_secs(), s * 100.0);
                take(&format!("{}-{}", seen.len(), what.trim_end_matches('…')));
            }
        }
        app().expand();
        wait(1500);
        take("z-chat");
        assert!(seen.contains("popup"), "{seen:?}");
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd);
        }
    }

    /// Game mode by its key: the closed island takes the numbers' size, the
    /// power plan changes, and both go back. Pictures of the screen go to
    /// NP_SHOTS. NP_CONFIG: settings to use.
    #[test]
    #[ignore = "opens an island for some seconds, switches the power plan and takes pictures of the screen"]
    fn live_game_mode() {
        use crate::game::power::{self, Mode};
        use windows::Win32::UI::WindowsAndMessaging::{DestroyWindow, DispatchMessageW, GWLP_USERDATA, GetWindowLongPtrW, MSG, PM_REMOVE, PeekMessageW, SendMessageW, WM_HOTKEY};
        let mut cfg = std::env::var("NP_CONFIG").ok().map(|f| config::parse(&std::fs::read_to_string(f).unwrap()).unwrap()).unwrap_or_default();
        cfg.taskbar.enabled = false;
        cfg.preview.enabled = false;
        cfg.general.updates = false;
        cfg.general.show_tray_icon = false;
        cfg.panels = vec!["game".into(), "widgets".into()];
        (cfg.screenshots.key, cfg.search.key, cfg.island.key, cfg.game.key) = Default::default();
        let before = power::active().unwrap();
        let _queue = crate::ui_thread().unwrap();
        let hwnd = overlay::create().unwrap();
        let (tx, rx) = EventSender::new(hwnd);
        overlay::attach(hwnd, Box::new(App::new(cfg, tx, rx, HANDLE::default()).unwrap()));
        let app = || unsafe { &mut *(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut App) };
        let wait = |ms: u64| {
            let end = std::time::Instant::now() + std::time::Duration::from_millis(ms);
            while std::time::Instant::now() < end {
                let mut m = MSG::default();
                while unsafe { PeekMessageW(&mut m, None, 0, 0, PM_REMOVE) }.as_bool() {
                    unsafe { DispatchMessageW(&m) };
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        };
        let take = |name: &str| {
            let r = app().target_rect;
            let shot = tools::capture::grab(RectI { left: r.left - 12, top: r.top, right: r.right + 12, bottom: r.bottom + 12 }).unwrap();
            if let Some(dir) = std::env::var_os("NP_SHOTS") {
                std::fs::write(std::path::Path::new(&dir).join(format!("live-{name}-{}x{}.raw", r.width() + 24, r.height() + 12)), shot.px).unwrap();
            }
        };
        let key = || unsafe { SendMessageW(hwnd, WM_HOTKEY, Some(WPARAM(Job::Game as usize)), Some(LPARAM(0))) };
        wait(800);
        let rest = app().size;
        key();
        wait(3000);
        take("1-on");
        assert_eq!((app().size, power::active().and_then(Mode::of)), (SizeClass::Game, Some(Mode::Performance)));
        // Over a game only the presence is another: the numbers stay.
        app().presence = Presence::FullscreenClock;
        assert_eq!(app().rest_size(), SizeClass::Game);
        app().presence = Presence::Normal;
        app().active = 0;
        app().open_from_closed();
        app().held_until = Some(u64::MAX);
        wait(2500);
        take("2-tab");
        app().held_until = None;
        app().collapse();
        wait(900);
        assert_eq!(app().size, SizeClass::Game);
        key();
        wait(1500);
        assert_eq!((app().size, power::active()), (rest, Some(before)));
        // Ended while it is on: the plan goes back all the same.
        key();
        wait(1000);
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        assert_eq!(power::active(), Some(before));
    }

    /// A game's window comes to the front and goes again (a copy of these tests
    /// under a game's name, `found::tests::stand_in_game`): game mode comes on
    /// and goes with it, nobody having touched it.
    #[test]
    #[ignore = "opens an island and a small window for some seconds, and switches the power plan"]
    fn live_a_game_starts() {
        use crate::game::power::{self, Mode};
        use windows::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, DestroyWindow, DispatchMessageW, GWLP_USERDATA, GetWindowLongPtrW, MSG, PM_REMOVE, PeekMessageW};
        let exe = std::env::temp_dir().join("np-stand-in-game.exe");
        std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
        let mut cfg = Config::default();
        (cfg.preview.enabled, cfg.general.updates, cfg.general.show_tray_icon) = (false, false, false);
        cfg.panels = vec!["game".into(), "widgets".into()];
        (cfg.screenshots.key, cfg.search.key, cfg.island.key, cfg.game.key) = Default::default();
        cfg.game.games = vec!["np-stand-in-game.exe".into()];
        // The user's own apps are none of a test's business.
        cfg.game.calm = false;
        let before = power::active().unwrap();
        let _queue = crate::ui_thread().unwrap();
        let hwnd = overlay::create().unwrap();
        let (tx, rx) = EventSender::new(hwnd);
        overlay::attach(hwnd, Box::new(App::new(cfg, tx, rx, HANDLE::default()).unwrap()));
        let app = || unsafe { &mut *(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut App) };
        let until = |what: &str, secs: u64, done: &dyn Fn() -> bool| {
            let from = std::time::Instant::now();
            while from.elapsed().as_secs() < secs {
                let mut m = MSG::default();
                while unsafe { PeekMessageW(&mut m, None, 0, 0, PM_REMOVE) }.as_bool() {
                    unsafe { DispatchMessageW(&m) };
                }
                if done() {
                    println!("{what}: after {:.1} s", from.elapsed().as_secs_f32());
                    return true;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            false
        };
        until("settled", 1, &|| false);
        assert!(!app().in_game);
        let mut game = std::process::Command::new(&exe).args(["stand_in_game", "--ignored"]).stdout(std::process::Stdio::null()).spawn().unwrap();
        unsafe {
            let _ = AllowSetForegroundWindow(game.id());
        }
        if !until("on, by coming to the front", 3, &|| app().in_game) {
            // The screen is locked, or Windows kept another window in front.
            println!("told what is in front");
            app().on_front(game.id());
        }
        assert!(app().in_game, "it didn't come on");
        assert!(until("another plan", 3, &|| power::active().and_then(Mode::of) != Some(Mode::Balance)));
        assert_eq!(app().size, SizeClass::Game);
        assert!(until("off", 20, &|| !app().in_game), "it didn't go with the game");
        game.wait().unwrap();
        until("plan back", 3, &|| power::active() == Some(before));
        assert_eq!(power::active(), Some(before));
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        let _ = std::fs::remove_file(&exe);
    }

    /// A phone (a thread here) wants to send a file: the closed island asks, a
    /// click on "Terima" lets it in, and the file is there. Then a file is dropped
    /// for it. Nothing leaves this PC.
    /// cargo test live_phone -- --ignored --nocapture
    #[test]
    #[ignore = "shows the island for some seconds"]
    fn live_phone() {
        use crate::send::{News, panel::{SendAction, TEST_ADDRESS, folder}};
        use std::io::{Read, Write};
        use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, GetForegroundWindow, MSG, PM_REMOVE, PeekMessageW, SendMessageW};
        let mut cfg = Config::default();
        cfg.taskbar.enabled = false;
        cfg.preview.enabled = false;
        cfg.general.updates = false;
        cfg.general.show_tray_icon = false;
        cfg.game.auto = false;
        cfg.popups.volume = false;
        (cfg.screenshots.key, cfg.search.key, cfg.island.key, cfg.game.key) = Default::default();
        let _queue = crate::ui_thread().unwrap();
        let hwnd = overlay::create().unwrap();
        let (tx, rx) = EventSender::new(hwnd);
        overlay::attach(hwnd, Box::new(App::new(cfg, tx, rx, HANDLE::default()).unwrap()));
        let app = || unsafe { &mut *(windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(hwnd, windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA) as *mut App) };
        let until = |most: u64, done: &dyn Fn() -> bool| {
            let end = std::time::Instant::now() + std::time::Duration::from_millis(most);
            while std::time::Instant::now() < end {
                let mut m = MSG::default();
                while unsafe { PeekMessageW(&mut m, None, 0, 0, PM_REMOVE) }.as_bool() {
                    unsafe { DispatchMessageW(&m) };
                }
                if done() {
                    return true;
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            false
        };
        let take = |name: &str| {
            let r = app().target_rect;
            let shot = tools::capture::grab(RectI { left: r.left, top: r.top, right: r.right, bottom: r.bottom }).unwrap();
            if let Some(dir) = std::env::var_os("NP_SHOTS") {
                std::fs::write(std::path::Path::new(&dir).join(format!("phone-{name}-{}x{}.raw", r.width(), r.height())), shot.px).unwrap();
            }
        };
        until(1000, &|| false);
        let ids: Vec<PanelId> = app().panels.iter().map(|p| p.id()).collect();
        app().active = ids.iter().position(|i| *i == PanelId::Send).unwrap();
        app().with_active(|p, ctx| {
            p.on_open(ctx);
            // Not waited for, as if somebody had stayed on it.
            p.on_action(&Action::Send(SendAction::Again), ctx);
            p.on_close(ctx);
        });
        let way = TEST_ADDRESS.lock().unwrap().clone();
        let (host, path) = way.strip_prefix("http://").unwrap().split_once('/').map(|(h, p)| (h.to_string(), format!("/{p}"))).unwrap();
        let call = move |method: &str, to: &str, cookie: &str, body: &[u8]| {
            let mut c = std::net::TcpStream::connect(&host).unwrap();
            c.write_all(format!("{method} {path}{to} HTTP/1.1\r\nHost: {host}\r\nCookie: {cookie}\r\nContent-Length: {}\r\n\r\n", body.len()).as_bytes()).unwrap();
            c.write_all(body).unwrap();
            let mut all = String::new();
            let _ = c.read_to_string(&mut all);
            all
        };
        let front = unsafe { GetForegroundWindow() };
        let phone = std::thread::spawn(move || {
            let page = call("GET", "", "", b"");
            let cookie = page.split("Set-Cookie: ").nth(1).unwrap().split(';').next().unwrap().to_string();
            let said = call("POST", "ask", &cookie, br#"{"n":1,"bytes":9}"#);
            let batch: String = said.split("\"batch\":").nth(1).unwrap_or_default().chars().take_while(char::is_ascii_digit).collect();
            let sent = call("POST", &format!("up?b={batch}&name=dari%20hp.txt"), &cookie, b"isi  file");
            (said.contains("true") && sent.contains("200 OK"), call("GET", "state?v=1", &cookie, b""))
        });
        assert!(until(4000, &|| app().size == SizeClass::Ask), "nobody was asked: {:?}", app().size);
        until(900, &|| false);
        take("1-asked");
        assert!(unsafe { GetForegroundWindow() } == front, "the question took the keyboard");
        let hit = app().hits.iter().find(|h| matches!(h.action, Action::Send(SendAction::Answer(_, true)))).expect("no Terima").rect;
        let (region, s) = (island_region(app().target_rect, app().window_rect), app().monitor.scale);
        let (x, y) = (region.left + ((hit.x + hit.w / 2.0) * s) as i32, region.top + ((hit.y + hit.h / 2.0) * s) as i32);
        for msg in [WM_LBUTTONDOWN, WM_LBUTTONUP] {
            unsafe { SendMessageW(hwnd, msg, Some(WPARAM(0)), Some(LPARAM(((y << 16) | (x & 0xFFFF)) as isize))) };
        }
        let there = folder().unwrap().join("dari hp.txt");
        assert!(until(4000, &|| there.exists()), "the file didn't come");
        assert!(until(3000, &|| app().size == SizeClass::Popup), "nobody was told: {:?}", app().size);
        until(500, &|| false);
        take("2-there");
        assert_eq!(std::fs::read(&there).unwrap(), b"isi  file");
        assert!(until(6000, &|| !app().size.is_popup()));
        // Dropped on the closed island: the tab opens, and has it for the phone.
        app().on_event(AppEvent::Send(News::Dropped { files: vec![there.to_string_lossy().into_owned()], x: 0, y: 0 }));
        assert!(until(2000, &|| app().size == SizeClass::Expanded));
        until(700, &|| false);
        take("3-dropped");
        assert!(app().hits.iter().any(|h| matches!(h.action, Action::Send(SendAction::TakeBack(_)))), "{:?}", app().hits);
        let end = std::time::Instant::now() + std::time::Duration::from_secs(18);
        assert!(until(18_000, &|| phone.is_finished() || std::time::Instant::now() > end));
        let (sent, offers) = phone.join().unwrap();
        assert!(sent && offers.contains("dari hp.txt"), "{offers}");
        app().collapse();
        until(600, &|| false);
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd);
        }
        std::fs::remove_dir_all(folder().unwrap()).unwrap();
    }

    /// Two questions of an agent on the closed island: the first is allowed on
    /// the card, the second is left alone until it is a line, then opened and
    /// refused in the chat. Pictures of the screen go to NP_SHOTS. Claude Code
    /// is asked for real, unless its address is set to another, and has to want
    /// two commands; who does it stands in data\\agent.json beside the test program.
    #[test]
    #[ignore = "opens an island, starts Claude Code and takes pictures of the screen"]
    fn live_question_on_the_closed_island() {
        use crate::agent::ask::Say;
        use crate::agent::panel::AgentAction;
        use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, GWL_EXSTYLE, GetForegroundWindow, GetWindowLongW, MSG, PM_REMOVE, PeekMessageW, SendMessageW, WS_EX_TRANSPARENT};
        let mut cfg = std::env::var("NP_CONFIG").ok().map(|f| config::parse(&std::fs::read_to_string(f).unwrap()).unwrap()).unwrap_or_default();
        cfg.taskbar.enabled = false;
        cfg.preview.enabled = false;
        cfg.general.updates = false;
        cfg.general.show_tray_icon = false;
        cfg.popups = crate::config::PopupsCfg {
            volume: false, mic: false, caps_lock: false, brightness: false, bluetooth: false, bluetooth_gone: false, notifications: false, wifi: false, duration_ms: 1500,
        };
        (cfg.screenshots.key, cfg.search.key, cfg.island.key) = Default::default();
        let _queue = crate::ui_thread().unwrap();
        let hwnd = overlay::create().unwrap();
        let (tx, rx) = EventSender::new(hwnd);
        overlay::attach(hwnd, Box::new(App::new(cfg, tx, rx, HANDLE::default()).unwrap()));
        let app = || unsafe { &mut *(windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(hwnd, windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA) as *mut App) };
        let until = |most: u64, done: &dyn Fn() -> bool| {
            let end = std::time::Instant::now() + std::time::Duration::from_millis(most);
            while std::time::Instant::now() < end {
                let mut m = MSG::default();
                while unsafe { PeekMessageW(&mut m, None, 0, 0, PM_REMOVE) }.as_bool() {
                    unsafe { DispatchMessageW(&m) };
                }
                if done() {
                    return true;
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            false
        };
        let wait = |ms| { let _ = until(ms, &|| false); };
        let take = |name: &str| {
            let r = app().target_rect;
            let shot = tools::capture::grab(RectI { left: r.left - 12, top: r.top, right: r.right + 12, bottom: r.bottom + 12 }).unwrap();
            if let Some(dir) = std::env::var_os("NP_SHOTS") {
                std::fs::write(std::path::Path::new(&dir).join(format!("ask-live-{name}-{}x{}.raw", r.width() + 24, r.height() + 12)), shot.px).unwrap();
            }
        };
        let click = |say: Say| {
            let hit = app().hits.iter().find(|h| matches!(h.action, Action::Agent(AgentAction::Answer(_, s)) if s == say)).unwrap_or_else(|| panic!("no {say:?}: {:?}", app().hits)).rect;
            let (region, s) = (island_region(app().target_rect, app().window_rect), app().monitor.scale);
            let (x, y) = (region.left + ((hit.x + hit.w / 2.0) * s) as i32, region.top + ((hit.y + hit.h / 2.0) * s) as i32);
            for msg in [WM_LBUTTONDOWN, WM_LBUTTONUP] {
                unsafe { SendMessageW(hwnd, msg, Some(WPARAM(0)), Some(LPARAM(((y << 16) | (x & 0xFFFF)) as isize))) };
            }
        };
        let ai = |app: &App| app.panels.iter().position(|p| p.id() == PanelId::Ai).unwrap();
        wait(1000);
        // Written into the tab without taking the keyboard: nobody clicks.
        let i = ai(app());
        app().active = i;
        app().with_active(|p, ctx| {
            p.on_open(ctx);
            p.on_action(&Action::Agent(AgentAction::Say(std::env::var("NP_ASK").unwrap_or("kerjain".into()))), ctx);
        });
        let front = unsafe { GetForegroundWindow() };
        assert!(until(20_000, &|| app().size == SizeClass::Ask), "no card came");
        wait(900);
        take("1-card");
        assert_eq!(unsafe { GetForegroundWindow() }, front, "the card took the keyboard");
        assert_eq!(unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32 & WS_EX_TRANSPARENT.0, 0, "clicks go through the card");
        let first = app().asked;
        click(Say::Once);
        assert!(until(10_000, &|| app().asked.is_some() && app().asked != first), "the first was not answered");
        assert!(until(3000, &|| app().size == SizeClass::Ask));
        wait(900);
        take("2-next");
        // Left alone it goes on as a line, and Claude still waits.
        assert!(until(25_000, &|| app().size == SizeClass::Music), "{:?}", app().size);
        wait(900);
        take("3-line");
        assert!(app().asked.is_some());
        app().active = 0;
        app().open_from_closed();
        app().held_until = Some(u64::MAX);
        wait(1200);
        take("4-chat");
        assert_eq!(app().active, ai(app()));
        click(Say::Why);
        wait(300);
        take("5-why");
        click(Say::No);
        assert!(app().panels[ai(app())].question().is_none());
        assert!(until(10_000, &|| app().panels[ai(app())].live().is_none()), "it goes on without an end");
        wait(900);
        take("6-end");
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd);
        }
    }

    /// The PC's last minute on the screen, held up by a Claude that is really at
    /// work (when one is), put off, shown over a paused notch, and run to its end.
    /// In a test `off::act` does nothing.
    #[test]
    #[ignore = "opens an island for two minutes and takes pictures of it"]
    fn live_last_minute() {
        use crate::controls::panel::CtlAction;
        use crate::off::page::OffAction;
        use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, GetForegroundWindow, MSG, PM_REMOVE, PeekMessageW, SendMessageW};
        let mut cfg = std::env::var("NP_CONFIG").ok().map(|f| config::parse(&std::fs::read_to_string(f).unwrap()).unwrap()).unwrap_or_default();
        cfg.taskbar.enabled = false;
        cfg.preview.enabled = false;
        cfg.general.updates = false;
        cfg.general.show_tray_icon = false;
        cfg.game.auto = false;
        cfg.panels = vec!["controls".into(), "todo".into()];
        cfg.island.dodge = Dodge::Off;
        cfg.popups = crate::config::PopupsCfg {
            volume: false, mic: false, caps_lock: false, brightness: false, bluetooth: false, bluetooth_gone: false, notifications: false, wifi: false, duration_ms: 1500,
        };
        (cfg.screenshots.key, cfg.search.key, cfg.island.key, cfg.game.key, cfg.game.cool_key) = Default::default();
        let kept = config::data_dir().join("jadwal.json");
        let _ = std::fs::remove_file(&kept);
        let _queue = crate::ui_thread().unwrap();
        let hwnd = overlay::create().unwrap();
        let (tx, rx) = EventSender::new(hwnd);
        overlay::attach(hwnd, Box::new(App::new(cfg, tx, rx, HANDLE::default()).unwrap()));
        let app = || unsafe { &mut *(windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(hwnd, windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA) as *mut App) };
        let until = |most: u64, done: &dyn Fn() -> bool| {
            let end = std::time::Instant::now() + std::time::Duration::from_millis(most);
            while std::time::Instant::now() < end {
                let mut m = MSG::default();
                while unsafe { PeekMessageW(&mut m, None, 0, 0, PM_REMOVE) }.as_bool() {
                    unsafe { DispatchMessageW(&m) };
                }
                if done() {
                    return true;
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            false
        };
        let wait = |ms| { let _ = until(ms, &|| false); };
        // Only the middle of the island: nothing of what is behind it.
        let take = |name: &str| {
            let r = app().target_rect;
            let at = RectI { left: r.left + 16, top: r.top, right: r.right - 16, bottom: r.bottom - 4 };
            if let Some(dir) = std::env::var_os("NP_SHOTS") {
                let shot = tools::capture::grab(at).unwrap();
                std::fs::write(std::path::Path::new(&dir).join(format!("last-{name}-{}x{}.raw", at.width(), at.height())), shot.px).unwrap();
            }
        };
        let act = |a: OffAction| {
            app().active = 0;
            app().with_active(|p, ctx| { p.on_action(&Action::Ctl(CtlAction::Off(a)), ctx); });
            app().sync_off();
            app().redraw();
        };
        let press = |a: OffAction| {
            // On a locked screen Windows moves nothing, and never says that it is done.
            if !until(3000, &|| !app().shrinking) {
                println!("nothing moves: is the screen locked?");
                app().shrinking = false;
            }
            let hit = app().hits.iter().find(|h| h.action == Action::Ctl(CtlAction::Off(a))).unwrap_or_else(|| panic!("no {a:?}: {:?}", app().hits)).rect;
            let (region, s) = (island_region(app().target_rect, app().window_rect), app().monitor.scale);
            let (x, y) = (region.left + ((hit.x + hit.w / 2.0) * s) as i32, region.top + ((hit.y + hit.h / 2.0) * s) as i32);
            for msg in [WM_LBUTTONDOWN, WM_LBUTTONUP] {
                unsafe { SendMessageW(hwnd, msg, Some(WPARAM(0)), Some(LPARAM(((y << 16) | (x & 0xFFFF)) as isize))) };
            }
        };
        let says = || app().panels[0].countdown().map(|c| c.text).unwrap_or_default();
        wait(1200);
        let front = unsafe { GetForegroundWindow() };
        let busy = !crate::agent::history::at_work().is_empty();
        act(OffAction::Minutes(1));
        act(OffAction::Start);
        println!("Claude at work here: {busy}");
        if busy {
            assert!(until(5000, &|| says() == "ditunda"), "{}", says());
            wait(700);
            take("1-held");
        }
        // As if it were done: a folder without notes.
        let none = std::env::temp_dir().join("np-no-claude");
        unsafe { std::env::set_var("CLAUDE_CONFIG_DIR", &none) };
        assert!(until(20_000, &|| app().size == SizeClass::Ask), "no warning came: {:?} {}", app().size, says());
        wait(900);
        take("2-warns");
        let first = app().hits.len();
        wait(2100);
        take("3-goes-on");
        assert_eq!((first, app().hits.len()), (2, 2));
        assert!(unsafe { GetForegroundWindow() } == front, "it took the keyboard");
        press(OffAction::Later);
        assert!(until(2000, &|| app().size == SizeClass::Idle), "{:?}", app().size);
        wait(900);
        take("4-later");
        assert_eq!(says(), "16 mnt");
        // With the notch paused, and the tab of another panel open before that.
        act(OffAction::Cancel);
        assert_eq!(says(), "");
        app().set_paused(true);
        act(OffAction::Start);
        assert!(until(5000, &|| app().size == SizeClass::Ask && !app().paused));
        wait(600);
        press(OffAction::Cancel);
        assert!(app().paused && app().off_warned.is_none());
        app().set_paused(false);
        wait(600);
        app().active = 1;
        app().expand();
        app().held_until = Some(u64::MAX);
        wait(900);
        app().panels[0].on_action(&Action::Ctl(CtlAction::Off(OffAction::Start)), &mut Ctx { cfg: &app().cfg.current, tx: &app().tx, hwnd, dev: &app().dev });
        assert!(until(5000, &|| app().size == SizeClass::Ask), "open on another tab: {:?}", app().size);
        assert!(std::fs::read_to_string(&kept).unwrap().contains("\"due\""));
        // To the end: the plan is gone from the file, and so is the warning.
        assert!(until(65_000, &|| app().off_warned.is_none()), "it never ended");
        assert!(!std::fs::read_to_string(&kept).unwrap().contains("\"due\""));
        assert!(until(3000, &|| app().size == SizeClass::Idle), "{:?}", app().size);
        let _ = std::fs::remove_file(&kept);
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd);
        }
    }

    /// The island is carried from the top to both sides and back, and opened
    /// there; pictures of the screen go to NP_SHOTS. The pointer isn't moved. With
    /// NP_CONFIG, a config.toml to do it with.
    #[test]
    #[ignore = "opens an island on the screen and takes pictures of it"]
    fn live_island_carried_to_the_sides() {
        use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, SendMessageW};
        let mut cfg = std::env::var("NP_CONFIG").ok().map(|f| config::parse(&std::fs::read_to_string(f).unwrap()).unwrap()).unwrap_or_default();
        cfg.taskbar.enabled = false;
        cfg.preview.enabled = false;
        cfg.general.updates = false;
        cfg.general.show_tray_icon = false;
        cfg.popups = crate::config::PopupsCfg {
            volume: false, mic: false, caps_lock: false, brightness: false, bluetooth: false, bluetooth_gone: false, notifications: false, wifi: false, duration_ms: 1500,
        };
        (cfg.screenshots.key, cfg.search.key, cfg.island.key) = Default::default();
        let _queue = crate::ui_thread().unwrap();
        let hwnd = overlay::create().unwrap();
        let (tx, rx) = EventSender::new(hwnd);
        overlay::attach(hwnd, Box::new(App::new(cfg, tx, rx, HANDLE::default()).unwrap()));
        let app = || unsafe { &mut *(windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(hwnd, windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA) as *mut App) };
        let wait = |ms: u64| {
            let end = std::time::Instant::now() + std::time::Duration::from_millis(ms);
            while std::time::Instant::now() < end {
                let mut m = MSG::default();
                while unsafe { PeekMessageW(&mut m, None, 0, 0, PM_REMOVE) }.as_bool() {
                    unsafe { DispatchMessageW(&m) };
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        };
        let screen = app().monitor.rect;
        let take = |name: &str, r: RectI| {
            let r = RectI { left: r.left.max(screen.left), top: r.top.max(screen.top), right: r.right.min(screen.right), bottom: r.bottom.min(screen.bottom) };
            let shot = tools::capture::grab(r).unwrap();
            if let Some(dir) = std::env::var_os("NP_SHOTS") {
                std::fs::write(std::path::Path::new(&dir).join(format!("carry-{name}-{}x{}.raw", r.width(), r.height())), shot.px).unwrap();
            }
        };
        let around = |by: i32| {
            let r = app().target_rect;
            RectI { left: r.left - by, top: r.top - by, right: r.right + by, bottom: r.bottom + by }
        };
        let at = |x: i32, y: i32| app().pretend = Some(POINT { x, y });
        let send = |msg: u32| unsafe {
            let (r, w) = (app().target_rect, app().window_rect);
            let (x, y) = ((r.left + r.right) / 2 - w.left, (r.top + r.bottom) / 2 - w.top);
            SendMessageW(hwnd, msg, Some(WPARAM(0)), Some(LPARAM(((y << 16) | (x & 0xFFFF)) as isize)));
        };
        at(screen.left + 400, screen.bottom - 200);
        wait(1200);
        take("0-top", around(14));
        // To the left, the right, and back to the top.
        for (n, side, x, y) in [("1-left", IslandSide::Left, screen.left + 90, screen.top + screen.height() / 3), ("2-right", IslandSide::Right, screen.right - 60, screen.top + screen.height() / 2 + 20), ("3-top", IslandSide::Top, screen.left + screen.width() / 2 + 20, screen.top + 30)] {
            let r = app().target_rect;
            let from = ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
            at(from.0, from.1);
            send(WM_LBUTTONDOWN);
            assert!(app().carry.is_some(), "{n}: not taken: {:?} {:?} shrinking {} hidden {} {:?} {:?}", app().size, app().presence, app().shrinking, app().idle_hidden(), app().target_rect, app().shape_animations);
            for k in 1..=12 {
                at(from.0 + (x - from.0) * k / 12, from.1 + (y - from.1) * k / 12);
                send(WM_MOUSEMOVE);
                wait(12);
            }
            wait(300);
            let hand = app().pretend.unwrap();
            take(&format!("{n}-a-carried"), RectI { left: hand.x - 330, top: hand.y - 260, right: hand.x + 330, bottom: hand.y + 260 });
            send(WM_LBUTTONUP);
            assert_eq!(app().cfg.current.island.side, side);
            wait(1100);
            assert!(!app().wide && app().carry.is_none() && app().window_rect != app().wide_frame(), "{n}: still wide");
            let r = app().target_rect;
            match side {
                IslandSide::Left => assert_eq!(r.left, screen.left),
                IslandSide::Right => assert_eq!(r.right, screen.right),
                IslandSide::Top => assert_eq!(r.top, screen.top),
            }
            take(&format!("{n}-b-closed"), around(40));
            // The pointer has left; a click then opens it.
            at(screen.left + 400, screen.bottom - 200);
            wait(200);
            send(WM_LBUTTONDOWN);
            send(WM_LBUTTONUP);
            assert_eq!(app().size, SizeClass::Expanded, "{n}: a click opens it");
            app().held_until = Some(u64::MAX);
            wait(900);
            take(&format!("{n}-c-open"), around(30));
            app().select_tab(PanelId::Ai);
            wait(600);
            take(&format!("{n}-d-agent"), around(30));
            app().collapse();
            wait(700);
            app().push_popup(PopupKind::Agent { ok: true, detail: "Export PDF udah ada di halaman laporan".into() });
            wait(700);
            take(&format!("{n}-e-popup"), around(30));
            app().popups.clear();
            app().show_current_popup();
            // Until its spring has settled it can't be taken.
            wait(1400);
        }
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd);
        }
    }

    /// How long a typed letter takes until it is seen, in the whole app. With
    /// NP_CONFIG, a config.toml to do it with; with NP_AGENT also while Claude
    /// Code works (for real, unless its address is set to another). Nothing is typed into other
    /// windows: the letters are posted to the island alone. Run:
    /// cargo test live_typing -- --ignored --nocapture
    #[test]
    #[ignore = "opens an island for some seconds and reads its pixels"]
    fn live_typing() {
        use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, MSG, PM_REMOVE, PeekMessageW};
        let pump = || {
            let mut m = MSG::default();
            while unsafe { PeekMessageW(&mut m, None, 0, 0, PM_REMOVE) }.as_bool() {
                unsafe { DispatchMessageW(&m) };
            }
        };
        let wait = |ms: u64| {
            let end = std::time::Instant::now() + std::time::Duration::from_millis(ms);
            while std::time::Instant::now() < end {
                pump();
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        };
        let mut cfg = std::env::var("NP_CONFIG").ok().map(|f| config::parse(&std::fs::read_to_string(f).unwrap()).unwrap()).unwrap_or_default();
        cfg.taskbar.enabled = false;
        cfg.preview.enabled = false;
        cfg.general.updates = false;
        cfg.general.show_tray_icon = false;
        cfg.popups = crate::config::PopupsCfg {
            volume: false, mic: false, caps_lock: false, brightness: false, bluetooth: false, bluetooth_gone: false, notifications: false, wifi: false, duration_ms: 1500,
        };
        let _queue = crate::ui_thread().unwrap();
        let hwnd = overlay::create().unwrap();
        let (tx, rx) = EventSender::new(hwnd);
        overlay::attach(hwnd, Box::new(App::new(cfg, tx, rx, HANDLE::default()).unwrap()));
        let app = || unsafe { &mut *(windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(hwnd, windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA) as *mut App) };
        wait(1500);
        for (id, y, busy) in [(PanelId::Notes, 150.0, false), (PanelId::Ai, 193.0, false), (PanelId::Ai, 193.0, true)] {
            if busy && std::env::var_os("NP_AGENT").is_none() {
                continue;
            }
            app().expand();
            app().held_until = Some(u64::MAX);
            app().select_tab(id);
            wait(900);
            let s = app().monitor.scale;
            let (w, h) = island_size_dip(&app().cfg.current.island, SizeClass::Expanded);
            if !app().with_active(|p, ctx| p.on_press(w / 2.0, y, ctx)) {
                println!("{id:?}: no box there");
                continue;
            }
            app().redraw();
            wait(300);
            if busy {
                app().with_active(|p, ctx| "hai\r".chars().for_each(|c| {
                    p.on_char(c, ctx);
                }));
                wait(1500);
                app().with_active(|p, ctx| p.on_press(w / 2.0, h - 28.0, ctx));
            }
            let at = app().target_rect;
            let area = RectI { left: at.left + (20.0 * s) as i32, top: at.top + (46.0 * s) as i32, right: at.left + ((w - 20.0) * s) as i32, bottom: at.top + ((h - 6.0) * s) as i32 };
            let see = || tools::capture::grab(area).unwrap().px;
            let (mut handled, mut seen, mut redrawn, mut slow, mut looks) = (Vec::new(), Vec::new(), 0, Vec::new(), Vec::new());
            const PAUSES: [u64; 9] = [70, 500, 120, 900, 250, 350, 85, 700, 180];
            for k in 0..45u64 {
                let before = see();
                let start = std::time::Instant::now();
                let _ = unsafe { PostMessageW(Some(hwnd), WM_CHAR, WPARAM(if k % 7 == 5 { 32 } else { 97 + k as usize % 20 }), LPARAM(0)) };
                pump();
                handled.push(start.elapsed().as_secs_f32() * 1000.0);
                // A space moves the caret, so it is seen too.
                loop {
                    let look = std::time::Instant::now();
                    let same = see() == before;
                    looks.push(look.elapsed().as_secs_f32() * 1000.0);
                    if !same || start.elapsed().as_millis() >= 1500 {
                        break;
                    }
                    pump();
                }
                seen.push(start.elapsed().as_secs_f32() * 1000.0);
                if seen[k as usize] > 30.0 {
                    slow.push((PAUSES[(k as usize + 8) % 9], k % 7 == 5, seen[k as usize].round()));
                }
                let hits = app().hits.as_ptr();
                // Quick, and with the pauses people make.
                wait(PAUSES[k as usize % 9]);
                redrawn += usize::from(app().hits.as_ptr() != hits);
            }
            looks.sort_by(f32::total_cmp);
            println!("  slow (pause before it, a space, ms): {slow:?}; a look: {:.1} middle, {:.1} worst", looks[looks.len() / 2], looks[looks.len() - 1]);
            for v in [&mut handled, &mut seen] {
                v.sort_by(f32::total_cmp);
            }
            let of = |v: &[f32]| format!("{:.1} middle, {:.1} worst tenth, {:.1} worst", v[22], v[40], v[44]);
            println!("{id:?}, busy {busy}: handled ms: {}; seen ms: {}; drawn again without a key after {redrawn} of 45", of(&handled), of(&seen));
            app().with_active(|p, ctx| p.on_close(ctx));
        }
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd);
        }
    }

    /// The whole app for real, opened, its tabs turned quickly, and closed:
    /// what each step does to the memory. Nothing of the installed app's is
    /// touched: the dock, the keys and the popups are off, and the data goes
    /// beside the test. Run:
    /// cargo test --release live_memory_of_the_tabs -- --ignored --nocapture
    #[test]
    #[ignore = "opens an island for a minute"]
    fn live_memory_of_the_tabs() {
        use crate::render::device::tests::memory;
        use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, SendMessageW};
        let wait = |ms: u64| {
            let end = std::time::Instant::now() + std::time::Duration::from_millis(ms);
            while std::time::Instant::now() < end {
                let mut m = MSG::default();
                while unsafe { PeekMessageW(&mut m, None, 0, 0, PM_REMOVE) }.as_bool() {
                    unsafe { DispatchMessageW(&m) };
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        };
        let mut cfg = Config::default();
        cfg.taskbar.enabled = false;
        cfg.preview.enabled = false;
        cfg.general.updates = false;
        cfg.general.show_tray_icon = false;
        cfg.popups = crate::config::PopupsCfg {
            volume: false, mic: false, caps_lock: false, brightness: false, bluetooth: false, bluetooth_gone: false, notifications: false, wifi: false, duration_ms: 1500,
        };
        println!("at first: {}", memory());
        let _queue = crate::ui_thread().unwrap();
        let hwnd = overlay::create().unwrap();
        let (tx, rx) = EventSender::new(hwnd);
        overlay::attach(hwnd, Box::new(App::new(cfg, tx, rx, HANDLE::default()).unwrap()));
        let app = || unsafe { &mut *(windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(hwnd, windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA) as *mut App) };
        wait(3000);
        println!("started: {}", memory());
        let keep = || app().held_until = Some(u64::MAX);
        app().expand();
        keep();
        wait(1500);
        println!("opened: {}", memory());
        let n = app().panels.len();
        for i in 0..n {
            let id = app().panels[i].id();
            if app().size != SizeClass::Expanded {
                app().expand();
            }
            app().select_tab(id);
            let mut most = (0.0f32, 0);
            for at in 0..75 {
                wait(20);
                let mb = memory().split(' ').nth(1).and_then(|v| v.parse().ok()).unwrap_or(0.0);
                if mb > most.0 {
                    most = (mb, at * 20);
                }
            }
            println!("{id:?}: {} (most {} MB after {} ms)", memory(), most.0, most.1);
        }
        let flush = || unsafe {
            let c = app().dev.d3d.GetImmediateContext().unwrap();
            c.ClearState();
            c.Flush();
            app().dev.rest();
        };
        let open = || {
            if app().size != SizeClass::Expanded {
                app().expand();
            }
        };
        flush();
        println!("flushed: {}", memory());
        for id in [PanelId::Notes, PanelId::Music, PanelId::Game, PanelId::Search, PanelId::Ai, PanelId::Calendar, PanelId::Widgets, PanelId::Wallpapers, PanelId::Tools, PanelId::Shelf, PanelId::Send, PanelId::TaskMgr, PanelId::ScreenTime, PanelId::Clipboard, PanelId::Notifications, PanelId::Controls] {
            for _ in 0..40 {
                open();
                app().select_tab(PanelId::Todo);
                wait(50);
                open();
                app().select_tab(id);
                wait(50);
            }
            wait(500);
            flush();
            println!("to {id:?} and back 40 times: {}", memory());
        }
        let turn = |by: i16| unsafe { SendMessageW(hwnd, WM_MOUSEHWHEEL, Some(WPARAM((by as u16 as usize) << 16)), Some(LPARAM(0))) };
        for round in 1..=4 {
            for k in 0..60 {
                // The pointer isn't there, so it closes now and then.
                if app().size != SizeClass::Expanded {
                    app().expand();
                }
                turn(if (k / (n - 1)) % 2 == 0 { -120 } else { 120 });
                wait(60);
            }
            println!("turned {} times: {} (open {})", round * 60, memory(), app().size == SizeClass::Expanded);
            flush();
            println!("   flushed: {}", memory());
        }
        app().held_until = None;
        app().collapse();
        wait(1000);
        println!("closed: {}", memory());
        wait(17_000);
        println!("rested: {}", memory());
        unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd).unwrap() };
    }

    #[test]
    fn only_the_closed_island_catches_clicks_inside_the_larger_window() {
        let frame = RectI { left: -1240, top: 50, right: -680, bottom: 318 };
        let pill = RectI { left: -1060, top: 58, right: -860, bottom: 92 };
        let region = island_region(pill, frame);
        assert_eq!(region, RectI { left: 180, top: 8, right: 380, bottom: 42 });
        assert!(region.contains(180, 8) && region.contains(379, 41));
        assert!(!region.contains(179, 8) && !region.contains(380, 8));
        assert!(!region.contains(180, 7) && !region.contains(180, 42));
    }

    #[test]
    fn fullscreen_clock_suppresses_popups_expansion_controls_and_volume_keys() {
        assert!(allows_island_action(false, Presence::Normal));
        assert!(allows_island_action(false, Presence::Slim));
        assert!(!allows_island_action(false, Presence::Hidden));
        assert!(!allows_island_action(false, Presence::FullscreenClock));
        assert!(!allows_island_action(true, Presence::Normal));
        assert_eq!(controls_action(allows_island_action(false, Presence::FullscreenClock)), ControlsAction::WindowsQuickSettings);
    }

    #[test]
    fn a_fullscreen_hidden_island_still_follows_the_cursor() {
        // Shown: always polls; paused: never; hidden on one of two screens: polls to follow.
        assert!(polls(true, false, Presence::Normal, false, 1));
        assert!(polls(false, false, Presence::Hidden, true, 2));
        assert!(!polls(false, true, Presence::Hidden, true, 2));
        assert!(!polls(false, true, Presence::Normal, true, 2));
        assert!(!polls(false, false, Presence::Hidden, false, 2));
        assert!(!polls(false, false, Presence::Hidden, true, 1));
    }

    #[test]
    fn a_composition_is_retyped_only_where_it_changed() {
        // Telex: "vie" then "viee" shows "viê", then "vieet" gives "viêt".
        assert_eq!(ime_steps("", "vie"), (0, "vie".into()));
        assert_eq!(ime_steps("vie", "viê"), (1, "ê".into()));
        assert_eq!(ime_steps("viê", "viêt"), (0, "t".into()));
        assert_eq!(ime_steps("viêt", "việt"), (2, "ệt".into()));
        assert_eq!(ime_steps("việt", ""), (4, String::new()));
        assert_eq!(ime_steps("abc", "abc"), (0, String::new()));
    }

    #[test]
    fn the_unread_badge_is_a_small_pill_centred_on_its_line() {
        // #73: smaller than the old 11 pt dot's line, round for one digit.
        let one = strip_badge_rect(10.0, 17.0, 5.0);
        assert_eq!((one.w, one.h), (STRIP_BADGE_H, STRIP_BADGE_H));
        assert!((one.y + one.h / 2.0 - 17.0).abs() < 0.01);
        let two = strip_badge_rect(10.0, 17.0, 11.0);
        assert!(two.w > two.h, "\"9+\" is a pill");
        assert_eq!(two.x, 10.0);
    }

    #[test]
    fn the_island_comes_to_the_front_when_it_opens_or_shows_a_popup() {
        // A top dock that slid out (or Windows' taskbar) may be in front of
        // it by now; Store review: it opened behind a taskbar on top.
        assert!(comes_to_front(SizeClass::Expanded, false));
        assert!(comes_to_front(SizeClass::Popup, false));
        assert!(comes_to_front(SizeClass::Level, false));
        assert!(!comes_to_front(SizeClass::Collapsed, false), "closed, it stays put");
        assert!(!comes_to_front(SizeClass::Idle, false));
        assert!(!comes_to_front(SizeClass::Expanded, true), "never over a game holding the screen (#37)");
    }

    #[test]
    fn the_middle_of_the_music_island_shows_the_title_the_clock_or_nothing() {
        // #57: with the title off, the clock may fill the empty middle.
        assert_eq!(live_middle(SizeClass::Music, true), LiveMiddle::Title);
        assert_eq!(live_middle(SizeClass::Music, false), LiveMiddle::Title);
        assert_eq!(live_middle(SizeClass::Collapsed, true), LiveMiddle::Clock);
        assert_eq!(live_middle(SizeClass::Collapsed, false), LiveMiddle::Empty);
    }

    #[test]
    fn the_clock_fits_between_the_cover_and_the_bars_of_the_closed_island() {
        let full = RectF { x: 0.0, y: 0.0, w: crate::config::IslandCfg::default().collapsed_w, h: 34.0 };
        let mid = live_title_area(full);
        let (k, _) = idle_fit(mid.w, 40.0, 30.0, 0.0);
        assert!(k >= IDLE_MIN_SCALE, "the time stays readable");
    }

    #[test]
    fn the_song_title_goes_between_the_cover_and_the_bars() {
        let full = RectF { x: 12.0, y: 0.0, w: 326.0, h: 34.0 };
        let t = live_title_area(full);
        assert!(t.x >= full.x + LIVE_PAD + LIVE_ART, "after the cover");
        assert!(t.x + t.w <= full.x + full.w - LIVE_PAD - LIVE_BARS_W, "before the bars");
        assert!(t.w > 200.0, "room for a title");
    }

    #[test]
    fn closed_music_subtitle_prefers_lyric_and_falls_back_to_artist() {
        let mut live = crate::panels::Live {
            art: None,
            detail: None,
            glyph: '\u{E8D6}',
            color: crate::config::Rgba(0xFF, 0xFF, 0xFF, 0xFF),
            playing: true,
            title: "Song".into(),
            artist: "Artist".into(),
            lyric: Some("Current lyric line".into()),
            next_lyric_ms: Some(2_400),
        };
        assert_eq!(live_subtitle(&live), "Current lyric line");
        live.lyric = Some(String::new());
        assert_eq!(live_subtitle(&live), "Artist");
        live.lyric = None;
        assert_eq!(live_subtitle(&live), "Artist");
    }

    #[test]
    fn closed_lyric_timer_only_arms_while_closed_visible_and_playing() {
        let live = crate::panels::Live {
            art: None,
            detail: None,
            glyph: '\u{E8D6}',
            color: crate::config::Rgba(0xFF, 0xFF, 0xFF, 0xFF),
            playing: true,
            title: "Song".into(),
            artist: "Artist".into(),
            lyric: Some("Line".into()),
            next_lyric_ms: Some(1_800),
        };
        assert_eq!(closed_lyric_delay(SizeClass::Music, false, Presence::Normal, Some(&live)), Some(1_800));
        assert_eq!(closed_lyric_delay(SizeClass::Expanded, false, Presence::Normal, Some(&live)), None);
        assert_eq!(closed_lyric_delay(SizeClass::Collapsed, false, Presence::Normal, Some(&live)), None);
        assert_eq!(closed_lyric_delay(SizeClass::Slim, false, Presence::Slim, Some(&live)), None);
        assert_eq!(closed_lyric_delay(SizeClass::Music, true, Presence::Normal, Some(&live)), None);
        assert_eq!(closed_lyric_delay(SizeClass::Music, false, Presence::Hidden, Some(&live)), None);
        let paused = crate::panels::Live { playing: false, ..live };
        assert_eq!(closed_lyric_delay(SizeClass::Music, false, Presence::Normal, Some(&paused)), None);
    }

    #[test]
    fn a_long_clock_shrinks_to_fit_then_lets_the_day_go() {
        // Fits: as it is.
        assert_eq!(idle_fit(150.0, 50.0, 40.0, 14.0), (1.0, true));
        // A little too long (Spanish "06:43 p. m." and "sab. 12 dic.", #47): smaller.
        let (k, day) = idle_fit(150.0, 70.0, 62.0, 14.0);
        assert!(day && k < 1.0 && k >= IDLE_MIN_SCALE);
        assert!((70.0 + IDLE_GAP + 62.0 + 14.0) * k <= 150.0 - 2.0 * IDLE_PAD + 0.01);
        // Far too long: the day goes, the time and dot stay whole.
        assert_eq!(idle_fit(150.0, 70.0, 140.0, 14.0), (1.0, false));
        // Scaled clock (#62) uses scaled gap and padding, and still drops a very long day.
        assert_eq!(idle_fit_scaled(222.0, 75.0, 60.0, 0.0, IDLE_GAP * 1.5, IDLE_PAD * 1.5), (1.0, true));
        assert_eq!(idle_fit_scaled(222.0, 90.0, 180.0, 14.0, IDLE_GAP * 1.5, IDLE_PAD * 1.5), (1.0, false));
        // Only the time is wanted: no room is kept for a day.
        assert_eq!(idle_fit(150.0, 70.0, 0.0, 14.0), (1.0, false));
    }
    use crate::config::Rgba;

    #[test]
    fn the_tray_icon_can_be_hidden_with_or_without_the_dock() {
        let mut cfg = Config::default();
        cfg.general.show_tray_icon = false;
        // A right-click on the island has its menu (#22).
        assert!(!tray_visible(&cfg));
        cfg.general.show_tray_icon = true;
        assert!(tray_visible(&cfg));
    }

    #[test]
    fn the_thin_line_takes_the_music_colour_only_when_asked() {
        let song = Rgba(0xE0, 0xE0, 0xE0, 0xFF);
        assert_eq!(slim_glow(Some(song), true), Some(Rgba(0xE0, 0xE0, 0xE0, 0xCC)));
        assert_eq!(slim_glow(Some(song), false), None, "off: the line keeps the island's own colour");
        assert_eq!(slim_glow(None, true), None, "nothing playing");
    }

    fn notice(aumid: &str) -> PopupKind {
        PopupKind::Notification { app: "App".into(), title: "Hi".into(), body: String::new(), aumid: aumid.into() }
    }

    #[test]
    fn a_notification_showing_opens_the_island_on_its_tab() {
        let ids = [PanelId::Music, PanelId::Notifications];
        assert_eq!(tab_on_open(Some(&notice("a.b")), &ids, 0), 1);
        assert_eq!(tab_on_open(Some(&PopupKind::Error("x".into())), &ids, 0), 0, "other popups keep the tab");
        assert_eq!(tab_on_open(None, &ids, 0), 0);
        assert_eq!(tab_on_open(Some(&notice("a.b")), &[PanelId::Music], 0), 0, "no tab to show it in");
    }

    #[test]
    fn a_click_on_a_notification_opens_the_app_it_came_from() {
        assert_eq!(app_of_popup(Some(&notice("com.squirrel.Discord.Discord"))), Some(("com.squirrel.Discord.Discord", "App")));
        assert_eq!(app_of_popup(Some(&notice(""))), None, "nothing known to open");
        assert_eq!(app_of_popup(Some(&PopupKind::Error("x".into()))), None);
        assert_eq!(app_of_popup(None), None);
    }

    #[test]
    fn windows_quick_settings_on_the_battery_takes_the_controls_tab_off_the_island() {
        use crate::config::BatteryOpens;
        let mut cfg = Config::default();
        assert!(panel_ids(&cfg).contains(&PanelId::Controls));
        cfg.taskbar.battery = BatteryOpens::Windows;
        // With the dock off, the battery button isn't there: the tab stays.
        assert!(panel_ids(&cfg).contains(&PanelId::Controls));
        cfg.taskbar.enabled = true;
        let ids = panel_ids(&cfg);
        assert!(!ids.contains(&PanelId::Controls));
        assert_eq!(ids.len(), panel_ids(&Config::default()).len() - 1);
    }

    #[test]
    fn a_solid_closed_island_hides_what_is_behind_but_the_open_one_stays_glass() {
        use crate::config::{Backdrop, Rgba, Theme};
        for size in [SizeClass::Slim, SizeClass::Idle, SizeClass::Collapsed] {
            assert!(solid_closed(true, size));
            assert!(!solid_closed(false, size));
        }
        assert!(!solid_closed(true, SizeClass::Expanded));
        let glass = Theme { tint: Rgba(0x20, 0x30, 0x40, 0x80), ..Theme::default() };
        let s = solid_of(glass.clone());
        assert_eq!((s.backdrop, s.tint), (Backdrop::Solid, Rgba(0x20, 0x30, 0x40, 0xFF)));
        assert_eq!(s.text, glass.text);
    }

    #[test]
    fn the_music_colour_is_on_the_closed_island_only() {
        let c = Some(Rgba(250, 250, 250, 255));
        for size in [SizeClass::Slim, SizeClass::Idle, SizeClass::Collapsed, SizeClass::Level, SizeClass::Popup] {
            assert_eq!(music_colour(c, true, size), c, "{size:?}");
        }
        assert_eq!(music_colour(c, true, SizeClass::Expanded), None, "open, the text must stay easy to read");
        assert_eq!(music_colour(c, false, SizeClass::Collapsed), None, "not chosen");
        assert_eq!(music_colour(None, true, SizeClass::Collapsed), None);
    }

    #[test]
    fn notch_opened_from_the_dock_waits_for_the_pointer() {
        assert!(held_open(Some(6_000), 1_000));
        assert!(!held_open(Some(6_000), 6_000));
        assert!(!held_open(None, 1_000));
    }

    #[test]
    fn the_calendar_stands_in_for_silent_music_only() {
        let (m, c) = (Some(0), Some(1));
        assert_eq!(first_tab(0, m, c, false, false), (1, true));
        assert_eq!(first_tab(1, m, c, true, true), (0, false));
        // Picked by hand, it stays; other tabs always do.
        assert_eq!(first_tab(1, m, c, true, false), (1, false));
        assert_eq!(first_tab(4, m, c, false, false), (4, false));
        assert_eq!(first_tab(0, m, None, false, false), (0, false));
    }

    #[test]
    fn battery_opens_the_notch_tab_or_windows_quick_settings() {
        assert_eq!(controls_action(true), ControlsAction::Notch);
        assert_eq!(controls_action(false), ControlsAction::WindowsQuickSettings);
    }

    #[test]
    fn characters_that_come_in_two_are_put_together() {
        let mut half = None;
        assert_eq!(joined(&mut half, u16::from(b'a')), Some('a'));
        assert_eq!(joined(&mut half, 0xD83D), None);
        assert_eq!(joined(&mut half, 0xDC4D), Some('👍'));
        assert_eq!(joined(&mut half, 0xD83D), None);
        assert_eq!(joined(&mut half, u16::from(b'b')), Some('b'));
        assert_eq!(joined(&mut half, 0xDC4D), None);
    }

    #[test]
    fn slim_line_redraws_when_the_music_colour_changes() {
        let (a, b) = (Some(Rgba(1, 2, 3, 255)), Some(Rgba(9, 9, 9, 255)));
        assert!(needs_redraw(SizeClass::Slim, true, a, b));
        assert!(needs_redraw(SizeClass::Slim, true, None, a));
        assert!(!needs_redraw(SizeClass::Slim, true, a, a));
        assert!(needs_redraw(SizeClass::Collapsed, true, a, a));
        assert!(!needs_redraw(SizeClass::Expanded, false, a, b));
    }

    #[test]
    #[ignore = "a picture for the README"]
    fn picture_closed() {
        let theme = crate::config::Theme::default();
        crate::ui::painter::shot::clear("closed", 160, 30, |p| draw_idle(p, RectF { x: 0.0, y: 0.0, w: 160.0, h: 30.0 }, &theme, ClockDate::Day, None, None, 1.0));
    }
}