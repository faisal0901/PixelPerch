//! Panels shown in the expanded island, and their order from config.

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY;

use crate::config::{Config, Rgba};
use crate::events::{AppEvent, EventSender};
use crate::layout::RectF;
use crate::render::device::RenderDevice;
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::Painter;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum PanelId {
    Music,
    Game,
    Ai,
    Calendar,
    Todo,
    Notes,
    Widgets,
    Wallpapers,
    Search,
    Tools,
    Shelf,
    Send,
    TaskMgr,
    ScreenTime,
    Clipboard,
    Notifications,
    Controls,
}

impl PanelId {
    pub fn config_name(self) -> &'static str {
        match self {
            PanelId::Music => "music",
            PanelId::Game => "game",
            PanelId::Ai => "ai",
            PanelId::Calendar => "calendar",
            PanelId::Todo => "todo",
            PanelId::Notes => "notes",
            PanelId::Widgets => "widgets",
            PanelId::Wallpapers => "wallpapers",
            PanelId::Search => "search",
            PanelId::Tools => "tools",
            PanelId::Shelf => "shelf",
            PanelId::Send => "send",
            PanelId::TaskMgr => "taskmgr",
            PanelId::ScreenTime => "screentime",
            PanelId::Clipboard => "clipboard",
            PanelId::Notifications => "notifications",
            PanelId::Controls => "controls",
        }
    }

    pub fn from_config_name(s: &str) -> Option<PanelId> {
        match s.to_ascii_lowercase().as_str() {
            "music" => Some(PanelId::Music),
            "game" => Some(PanelId::Game),
            "ai" => Some(PanelId::Ai),
            "calendar" => Some(PanelId::Calendar),
            "todo" => Some(PanelId::Todo),
            "notes" => Some(PanelId::Notes),
            "widgets" => Some(PanelId::Widgets),
            "wallpapers" => Some(PanelId::Wallpapers),
            "search" => Some(PanelId::Search),
            "tools" => Some(PanelId::Tools),
            "shelf" => Some(PanelId::Shelf),
            "send" => Some(PanelId::Send),
            "taskmgr" => Some(PanelId::TaskMgr),
            "screentime" => Some(PanelId::ScreenTime),
            "clipboard" => Some(PanelId::Clipboard),
            "notifications" => Some(PanelId::Notifications),
            "controls" => Some(PanelId::Controls),
            _ => None,
        }
    }

    /// The tab's name, in English: translate it with `tr` where it is shown.
    pub fn title(self) -> &'static str {
        match self {
            PanelId::Music => k!("Music"),
            PanelId::Game => k!("Game"),
            PanelId::Ai => k!("AI"),
            PanelId::Calendar => k!("Calendar"),
            PanelId::Todo => k!("Todo"),
            PanelId::Notes => k!("Notes"),
            PanelId::Widgets => k!("Widgets"),
            PanelId::Wallpapers => k!("Wallpapers"),
            PanelId::Search => k!("Search"),
            PanelId::Tools => k!("Tools"),
            PanelId::Shelf => k!("File shelf"),
            PanelId::Send => k!("Phone"),
            PanelId::TaskMgr => k!("Task Manager"),
            PanelId::ScreenTime => k!("Screen time"),
            PanelId::Clipboard => k!("Clipboard"),
            PanelId::Notifications => k!("Notifications"),
            PanelId::Controls => k!("Quick Controls"),
        }
    }

    /// Segoe Fluent Icons glyph for the tab.
    pub fn glyph(self) -> char {
        match self {
            PanelId::Music => '\u{E8D6}',
            PanelId::Game => '\u{E7FC}',
            PanelId::Ai => '\u{E99A}',
            PanelId::Calendar => '\u{E787}',
            PanelId::Todo => '\u{E73A}',
            PanelId::Notes => '\u{E70B}',
            PanelId::Widgets => '\u{ECA5}',
            PanelId::Wallpapers => '\u{E91B}',
            PanelId::Search => '\u{E721}',
            PanelId::Tools => '\u{E90F}',
            PanelId::Shelf => '\u{E7B8}',
            PanelId::Send => '\u{E8EA}',
            PanelId::TaskMgr => '\u{E9D9}',
            PanelId::ScreenTime => '\u{E823}',
            PanelId::Clipboard => '\u{E77F}',
            PanelId::Notifications => '\u{EA8F}',
            PanelId::Controls => '\u{E713}',
        }
    }
}

/// Panels in config order; unknown names and duplicates are dropped.
pub fn panel_order(names: &[String]) -> Vec<PanelId> {
    let mut out = Vec::new();
    for id in names.iter().filter_map(|n| PanelId::from_config_name(n)) {
        if !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

/// `names` with the tabs in `shown` put in that order; the others (hidden on
/// this PC, unknown) stay where they are.
pub fn reordered(names: &[String], shown: &[PanelId]) -> Vec<String> {
    let mut next = shown.iter().map(|id| id.config_name().to_string());
    let mut out = Vec::new();
    for name in names {
        match PanelId::from_config_name(name) {
            Some(id) if shown.contains(&id) => out.extend(next.next()),
            _ => out.push(name.clone()),
        }
    }
    out.extend(next);
    out
}

/// What a panel may use while handling input or events.
pub struct Ctx<'a> {
    pub cfg: &'a Config,
    pub tx: &'a EventSender,
    pub hwnd: HWND,
    pub dev: &'a RenderDevice,
}

/// A small live indicator shown on the collapsed strip (music playing, unread dot).
#[derive(Clone, Debug, PartialEq)]
pub struct StripIndicator {
    pub glyph: char,
    pub color: Rgba,
    /// A small count in the accent colour, drawn in place of the glyph (#73).
    pub badge: Option<String>,
}

/// What is left until something happens, for the closed island.
#[derive(Clone, Debug, PartialEq)]
pub struct Countdown {
    pub text: String,
    /// Stands before it when it isn't a plain timer.
    pub glyph: Option<char>,
    /// So long it stays true (ms).
    pub stays: u32,
}

/// One tab of the expanded island. Bool returns mean "needs redraw".
pub trait Panel {
    fn id(&self) -> PanelId;
    fn on_open(&mut self, ctx: &mut Ctx);
    fn on_close(&mut self, ctx: &mut Ctx);
    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>);
    fn on_action(&mut self, a: &Action, ctx: &mut Ctx) -> bool;
    fn on_event(&mut self, e: &AppEvent, ctx: &mut Ctx) -> bool;
    fn strip_indicator(&self) -> Option<StripIndicator> {
        None
    }
    /// How often the open panel needs redrawing (e.g. a moving seek wave);
    /// `None` when it only changes on events.
    fn tick_ms(&self) -> Option<u32> {
        None
    }
    /// A typed character while the panel has keyboard focus.
    fn on_char(&mut self, _c: char, _ctx: &mut Ctx) -> bool {
        false
    }
    /// A key that types nothing (arrows) while the panel has the keyboard.
    fn on_key(&mut self, _key: VIRTUAL_KEY, _ctx: &mut Ctx) -> bool {
        false
    }
    /// The mouse button went down at a point of the island; true: the panel
    /// wants to know where it goes (`on_press_move`) until it is up.
    fn on_press(&mut self, _x: f32, _y: f32, _ctx: &mut Ctx) -> bool {
        false
    }
    fn on_press_move(&mut self, _x: f32, _y: f32) {}
    /// The press `on_press` took is over: let go (`let_go`), or lost to
    /// another window. True: draw again.
    fn on_press_end(&mut self, _let_go: bool, _ctx: &mut Ctx) -> bool {
        false
    }
    /// Where the pointer is (before a wheel turn).
    fn on_hover(&mut self, _x: f32, _y: f32) {}
    /// In use though the pointer is elsewhere: the island stays open.
    fn holds_open(&self) -> bool {
        false
    }
    /// The wheel scrolls smoothly here (a list or strip with a pixel offset
    /// that `on_wheel` may be given in small steps). Such a panel also
    /// reports its extent while drawing (`ui::scroll::report`) and takes
    /// `set_scroll` from the scrollbar.
    fn smooth_wheel(&self) -> bool {
        false
    }
    /// The scrollbar was dragged, or the glide moved: the offset it asks for.
    fn set_scroll(&mut self, _offset: f32) {}
    /// What a click asks of the glide (a month button takes it on), once.
    fn glide_request(&mut self) -> Option<crate::ui::glide::Request> {
        None
    }
    /// Mouse wheel over the open panel (120 per notch, positive = away).
    fn on_wheel(&mut self, _delta: i32) -> bool {
        false
    }
    /// The island was shown or hidden (fullscreen app, paused).
    fn on_visibility(&mut self, _visible: bool) {}
    /// Windows is shutting down or signing out, and ends the app right after.
    fn on_shutdown(&mut self) {}
    /// Popups the panel wants shown (new notifications).
    fn take_popups(&mut self) -> Vec<crate::popups::PopupKind> {
        Vec::new()
    }
    /// What an agent waits to be allowed.
    fn question(&self) -> Option<crate::agent::ask::Question> {
        None
    }
    /// What a phone waits to be allowed to send.
    fn phone(&self) -> Option<crate::send::panel::Ask> {
        None
    }
    /// The PC goes off in a minute.
    fn warning(&self) -> Option<crate::off::page::Warning> {
        None
    }
    /// A countdown to show on the closed island while nothing plays.
    fn countdown(&self) -> Option<Countdown> {
        None
    }
    /// The numbers for the closed island while game mode is on.
    fn game(&self) -> Option<crate::game::meter::Reading> {
        None
    }
    /// Something live to show on the closed island (music playing).
    fn live(&self) -> Option<Live> {
        None
    }
}

/// What goes on in any of `panels`: an agent at work before music.
pub fn live_of(panels: &[Box<dyn Panel>]) -> Option<Live> {
    agent_live(panels).or_else(|| panels.iter().find_map(|p| p.live()))
}

/// The agent at work, if it is.
pub fn agent_live(panels: &[Box<dyn Panel>]) -> Option<Live> {
    panels.iter().filter(|p| p.id() == PanelId::Ai).find_map(|p| p.live())
}

/// What a step works on, and the lines it has added and taken away.
#[derive(Clone, Debug, PartialEq)]
pub struct LiveDetail {
    /// Whose logo turns beside it; with a team their faces stand there.
    pub brand: Option<crate::ui::brand::Brand>,
    pub team: Vec<(String, crate::config::Rgba)>,
    /// It waits for the user to allow something.
    pub asks: bool,
    /// How many of the team are done.
    pub count: String,
    pub what: String,
    pub added: usize,
    pub removed: usize,
    /// A sign for what it does, where there is no room for words.
    pub sign: Option<(char, crate::config::Rgba)>,
}

/// What the closed island shows for a live activity.
pub struct Live {
    pub art: Option<windows::Win32::Graphics::Direct2D::ID2D1Bitmap1>,
    /// Shown while there is no `art`.
    pub glyph: char,
    pub color: crate::config::Rgba,
    pub playing: bool,
    /// The song and who sings it, for the wider closed island.
    pub title: String,
    pub artist: String,
    /// An agent's step, told on one line in place of the title and artist.
    pub detail: Option<LiveDetail>,
    /// Current synced lyric line for the closed island, when enabled.
    pub lyric: Option<String>,
    /// Delay until the next lyric timestamp (ms), for a one-shot redraw.
    pub next_lyric_ms: Option<u32>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_order_keeps_config_order_drops_unknown_and_dupes() {
        let names = ["clipboard", "bogus", "music", "clipboard"].map(String::from);
        assert_eq!(panel_order(&names), [PanelId::Clipboard, PanelId::Music]);
    }

    #[test]
    fn reordering_leaves_tabs_not_shown_in_place() {
        let names = ["music", "controls", "notes"].map(String::from);
        assert_eq!(reordered(&names, &[PanelId::Notes, PanelId::Music]), ["notes", "controls", "music"]);
    }

    #[test]
    fn config_names_round_trip() {
        let names = crate::config::Config::default().panels;
        let order = panel_order(&names);
        assert_eq!(order.len(), names.len());
        assert_eq!(order.iter().map(|id| id.config_name()).collect::<Vec<_>>(), names);
        assert_eq!(PanelId::from_config_name("MUSIC"), Some(PanelId::Music));
    }
}