//! The Game tab: the switch for game mode, the three modes and the numbers,
//! and what the closed island shows while game mode is on (`draw_closed`).

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use windows::core::GUID;

use super::found::Game;
use super::guard::{self, Guard, Verdict};
use super::heat::{self, Watch};
use super::list::{self, Entry};
use super::fps::{self, Access};
use super::meter::{Meter, News, Reading};
use super::power::{self, MODES, Mode};
use super::watts;
use crate::config::{Rgba, Theme, data_dir};
use crate::events::{AppEvent, EventSender};
use crate::layout::RectF;
use crate::panels::{Ctx, Panel, PanelId};
use crate::popups::PopupKind;
use crate::settings::widgets::{SWITCH_W, switch};
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, Painter, TextStyle};
use crate::{kept, log, net};

#[derive(Clone, Debug, PartialEq)]
pub enum GameAction {
    /// Game mode on or off (also by its key).
    Toggle,
    /// This game has come to the front.
    Started(Game),
    /// Whether that switches game mode on.
    Auto,
    Mode(Mode),
    /// Which of the two modes the cards choose.
    View(For),
    /// Low for now, as it is too hot: the next game starts as always.
    Cool,
    /// Asks the administrator, so that FPS can be counted.
    AllowFps,
    /// The page with the games, and back.
    List,
    /// A program is a game from now on, or no longer.
    Add(String),
    Forget(String),
    /// Pick one in Windows' dialog.
    PickGame,
}

/// There are two modes: one for games, and one for everything else.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum For {
    Work,
    Games,
}

impl For {
    fn title(self) -> &'static str {
        match self {
            For::Work => "Sehari-hari",
            For::Games => "Pas main",
        }
    }

    fn short(self) -> &'static str {
        match self {
            For::Work => "Harian",
            For::Games => "Main",
        }
    }
}

const GAP: f32 = 8.0;
const HEAD_H: f32 = 34.0;
const MODE_H: f32 = 58.0;
const TILE_H: f32 = 64.0;
const HINT_H: f32 = 14.0;
const BUTTON_H: f32 = 24.0;
const CHIP_ICON: f32 = 14.0;
const GLYPH_ON: char = '\u{E73E}';
const GLYPH_GAME: char = '\u{E7FC}';
const GLYPH_OFF: char = '\u{E711}';
const C_GPU: Rgba = Rgba(0x5C, 0xE0, 0x8A, 0xFF);
const C_HOT: Rgba = Rgba(0xFF, 0x9F, 0x0A, 0xFF);
/// From here on a temperature is orange: near where they slow themselves down.
const CPU_HOT: f32 = 85.0;
const GPU_HOT: f32 = 80.0;
/// Text on the accent colour.
const INK: Rgba = Rgba(0x10, 0x10, 0x12, 0xFF);
const NOTHING: &str = "–";

/// Kept while game mode is on: after a crash the plan goes back too.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    /// The plan that was in use before; there only while game mode is on.
    before: Option<String>,
    /// The mode it was last used with.
    mode: Option<String>,
    /// Games it was said of once that nothing can be seen over them.
    told: Vec<String>,
}

fn file() -> PathBuf {
    data_dir().join("game.json")
}

pub struct GamePanel {
    tx: EventSender,
    on: bool,
    open: bool,
    /// The plan game mode took the place of.
    before: Option<GUID>,
    /// Which of the two the cards show and choose.
    view: For,
    /// What game mode starts with.
    wanted: Mode,
    /// The mode in use.
    mode: Option<Mode>,
    meter: Option<Meter>,
    reading: Reading,
    /// Windows' question is on the screen.
    asking: bool,
    trouble: Option<String>,
    /// `[game] auto`, as last read.
    auto: bool,
    /// The game being played. It stays when game mode is switched off by hand:
    /// for this one it doesn't come on again.
    playing: Option<Game>,
    heat: Watch,
    /// Keeps other apps out of the game's way while it is played.
    guard: Option<Guard>,
    /// `[game] calm` and `leave`, as last read.
    calm: bool,
    leave: Vec<String>,
    /// How the last game went, and whether it was told yet.
    last: Option<Verdict>,
    untold: bool,
    /// See `Kept`; and whether it is to be said now.
    told: Vec<String>,
    covered: bool,
    /// `[game] games`, as last read, and the page with them while it is open.
    games: Vec<String>,
    list: Option<Vec<Entry>>,
    scroll: f32,
}

/// What games start with until the user picks. A laptop's maker has modes of its
/// own, for its fans and card too (Armoury Crate): we don't argue with those.
fn first_mode(laptop: bool) -> Mode {
    if laptop { Mode::Balance } else { Mode::Performance }
}

/// Switches on a thread, one after the other; of several clicks the last counts.
fn switch_plan(tx: &EventSender, job: impl FnOnce() -> Result<(), String> + Send + 'static) {
    static LAST: AtomicU64 = AtomicU64::new(0);
    static TURN: Mutex<()> = Mutex::new(());
    let mine = LAST.fetch_add(1, Ordering::SeqCst) + 1;
    let tx = tx.clone();
    net::spawn("power-plan", move || {
        let _turn = TURN.lock();
        if LAST.load(Ordering::SeqCst) == mine {
            tx.send(AppEvent::Game(News::Switched(job())));
        }
    });
}

impl GamePanel {
    pub fn new(tx: &EventSender) -> GamePanel {
        let kept: Kept = kept::load(&file());
        let wanted = kept.mode.as_deref().and_then(|t| MODES.into_iter().find(|m| m.title() == t)).unwrap_or(first_mode(watts::laptop()));
        let panel = GamePanel {
            tx: tx.clone(),
            on: false,
            open: false,
            before: None,
            view: For::Work,
            wanted,
            mode: None,
            meter: None,
            reading: Reading::default(),
            asking: false,
            trouble: None,
            auto: false,
            playing: None,
            heat: Watch::default(),
            guard: None,
            calm: true,
            leave: Vec::new(),
            last: None,
            untold: false,
            told: kept.told.clone(),
            covered: false,
            games: Vec::new(),
            list: None,
            scroll: 0.0,
        };
        guard::give_back_what_was_left();
        // It ended without switching game mode off.
        if let Some(plan) = kept.before.as_deref().and_then(power::from_text) {
            switch_plan(tx, move || power::restore(plan));
            panel.keep();
        }
        panel
    }

    fn keep(&self) {
        let kept = Kept { before: self.before.map(power::text_of), mode: Some(self.wanted.title().into()), told: self.told.clone() };
        if let Err(e) = kept::save(&file(), &kept) {
            log::debug(&format!("game.json: {e}"));
        }
    }

    /// Measures while somebody looks.
    fn measure(&mut self) {
        if !self.on && !self.open {
            self.meter = None;
        } else if self.meter.is_none() {
            self.meter = Some(Meter::start(self.tx.clone()));
        }
        self.follow();
        self.stand_guard();
    }

    /// One stands guard over the game that is played, and only while game mode is on.
    fn stand_guard(&mut self) {
        let wanted = self.playing.as_ref().filter(|_| self.on);
        if self.guard.as_ref().map(|g| &g.game) == wanted {
            return;
        }
        let next = wanted.cloned();
        if let Some(g) = self.guard.take() {
            let exe = g.game.exe.clone();
            let (verdict, alone) = g.finish();
            if let Some(v) = verdict {
                self.untold = v != Verdict::Quiet;
                self.last = Some(v);
            }
            if alone && !self.told.contains(&exe) {
                self.told.push(exe);
                self.covered = true;
                self.keep();
            }
        }
        self.guard = next.map(|g| Guard::start(g, self.calm, &self.leave));
    }

    /// Game mode goes with the game, also when it was switched on by hand.
    fn follow(&self) {
        if let Some(m) = self.meter.as_ref().filter(|_| self.on) {
            m.follow(self.playing.clone());
        }
    }

    fn toggle(&mut self) {
        self.on = !self.on;
        self.view = if self.on { For::Games } else { For::Work };
        (self.heat, self.reading.alarm) = Default::default();
        if self.on {
            self.before = power::active();
            // Written first: whatever happens next, the plan can go back.
            self.keep();
            self.apply(self.wanted);
        } else if let Some(plan) = self.before.take() {
            self.mode = Mode::of(plan);
            switch_plan(&self.tx, move || power::restore(plan));
            self.keep();
        }
        self.measure();
    }

    /// A game came to the front: on, unless it is, or was switched off for it.
    fn started(&mut self, game: &Game) -> bool {
        if self.playing.as_ref() == Some(game) {
            return false;
        }
        self.playing = Some(game.clone());
        if self.on {
            // Another one, or the same one as another program.
            self.follow();
            self.stand_guard();
            return false;
        }
        self.toggle();
        true
    }

    fn switch_auto(&mut self) {
        let on = !self.auto;
        match crate::settings::edit::save_key("game", "auto", if on { "true" } else { "false" }) {
            Ok(_) => self.auto = on,
            Err(e) => self.trouble = Some(e.to_string()),
        }
    }

    /// The user says which programs are games. Read again by itself (`ConfigChanged`).
    fn name(&mut self, exes: &[String], add: bool) {
        let games = exes.iter().filter(|e| !add || e.to_lowercase().ends_with(".exe")).fold(self.games.clone(), |g, e| list::changed(&g, e, add));
        match crate::settings::edit::save_key("game", "games", &crate::settings::edit::toml_array(&games)) {
            Ok(_) => self.games = games,
            Err(e) => self.trouble = Some(e.to_string()),
        }
        if self.list.is_some() {
            self.list = Some(list::look(&self.games));
        }
    }

    /// A card: the mode for what is being looked at. It is used at once only if
    /// that is what goes on now.
    fn pick(&mut self, mode: Mode) {
        match (self.view, self.on) {
            (For::Games, on) => {
                self.wanted = mode;
                self.keep();
                if on {
                    self.apply(mode);
                }
            }
            (For::Work, false) => self.apply(mode),
            // It comes when game mode goes, and has to be there by then.
            (For::Work, true) => {
                self.before = Some(mode.plan());
                self.keep();
                net::spawn("power-plan", move || {
                    if let Err(e) = power::make(mode) {
                        log::debug(&format!("power plan: {e}"));
                    }
                });
            }
        }
    }

    fn apply(&mut self, mode: Mode) {
        self.mode = Some(mode);
        switch_plan(&self.tx, move || power::set(mode));
    }

    fn allow_fps(&mut self) {
        if self.asking || crate::store::STORE {
            return;
        }
        let Some(sid) = fps::user_sid() else { return };
        self.asking = true;
        let tx = self.tx.clone();
        // It waits for the user's answer.
        net::spawn("allow-fps", move || {
            let answer = crate::setup::identity::as_admin(&format!("{} {sid}", crate::setup::ALLOW_FPS));
            tx.send(AppEvent::Game(News::Asked(answer == crate::setup::identity::Outcome::Done)));
        });
    }
}

impl Drop for GamePanel {
    /// The app ends, or the tab was switched off.
    fn drop(&mut self) {
        if let Some(plan) = self.before.take() {
            if let Err(e) = power::restore(plan) {
                log::debug(&format!("power plan: {e}"));
                return;
            }
            self.keep();
        }
    }
}

fn faint(c: Rgba, a: u8) -> Rgba {
    Rgba(c.0, c.1, c.2, a)
}

fn percent(v: Option<f32>) -> String {
    v.map_or(NOTHING.into(), |v| format!("{v:.0}%"))
}

fn degrees(v: Option<f32>) -> String {
    v.map_or(NOTHING.into(), |v| format!("{v:.0}°"))
}

fn frames(v: Option<f32>) -> String {
    v.map_or(NOTHING.into(), |v| format!("{v:.0}"))
}

fn in_watts(v: Option<f32>) -> String {
    v.map_or(NOTHING.into(), |v| format!("{v:.0} W"))
}

/// The whole PC's: marked as about right, nothing measures it.
fn about(v: Option<f32>) -> String {
    v.map_or(NOTHING.into(), |v| format!("±{v:.0} W"))
}

fn fan(v: Option<f32>) -> String {
    match v {
        // Cards let their fans stand still while they are cool.
        Some(v) if v < 1.0 => "Kipas GPU diam".into(),
        Some(v) => format!("Kipas GPU {v:.0} RPM"),
        None => String::new(),
    }
}

/// One piece of the closed island's line: what it says, and how.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Ink {
    Bold,
    Soft,
    Hot,
}

/// The closed island's line in groups: time, FPS, CPU, GPU, the whole PC's
/// watts. A temperature or power nobody measures is left out.
fn line(time: &str, r: &Reading) -> Vec<Vec<(String, Ink)>> {
    let part = |name: &str, load, temp: Option<f32>, hot| {
        let mut v = vec![(name.to_string(), Ink::Soft), (percent(load), Ink::Bold)];
        if temp.is_some() {
            v.push((degrees(temp), if temp >= Some(hot) { Ink::Hot } else { Ink::Bold }));
        }
        v
    };
    let mut all = vec![
        vec![(time.to_string(), Ink::Bold)],
        vec![(frames(r.fps), Ink::Bold), ("FPS".into(), Ink::Soft)],
        part("CPU", r.cpu, r.cpu_temp, CPU_HOT),
        part("GPU", r.gpu, r.gpu_temp, GPU_HOT),
    ];
    all.extend(r.total_power().map(|w| vec![(about(Some(w)), Ink::Bold)]));
    all
}

/// The closed island in game mode: one line, smaller when it is too long.
pub fn draw_closed(p: &mut Painter, area: RectF, theme: &Theme, time: &str, r: &Reading) {
    const PAD: f32 = 14.0;
    const INNER: f32 = 4.0;
    const BETWEEN: f32 = 12.0;
    let style = |ink: Ink, k: f32| {
        let (weight, color) = match ink {
            Ink::Bold => (600, theme.text),
            Ink::Soft => (400, theme.subtext),
            Ink::Hot => (600, C_HOT),
        };
        // Digits of one width: the line doesn't shake as they change.
        TextStyle { size: 12.5 * k, weight, color, mono: ink != Ink::Soft, ..TextStyle::default() }
    };
    let groups = match r.alarm.filter(|a| a.says) {
        Some(a) => {
            let (what, help) = heat::words(&a, r.mode, &words_of(&COOL_KEY));
            vec![vec![(time.to_string(), Ink::Bold)], vec![(what, Ink::Hot)], vec![(help, Ink::Bold)]]
        }
        None => line(time, r),
    };
    let widths = |p: &Painter, k: f32| -> Vec<Vec<f32>> { groups.iter().map(|g| g.iter().map(|(s, ink)| p.text_width(s, &style(*ink, k)).ceil() + 1.0).collect()).collect() };
    let room = area.w - 2.0 * PAD;
    let gaps: f32 = groups.iter().map(|g| (g.len() - 1) as f32 * INNER).sum();
    let least = gaps + BETWEEN * (groups.len() - 1) as f32;
    let all: f32 = widths(p, 1.0).iter().flatten().sum();
    let k = ((room - least) / all).min(1.0);
    let widths = widths(p, k);
    let used: f32 = widths.iter().flatten().sum::<f32>() + gaps;
    let between = (room - used) / (groups.len() - 1) as f32;
    let mut x = area.x + PAD;
    for (group, ws) in groups.iter().zip(&widths) {
        for ((s, ink), w) in group.iter().zip(ws) {
            p.text(s, RectF { x, w: *w, ..area }, &style(*ink, k));
            x += w + INNER;
        }
        x += between - INNER;
    }
}

/// The same at a side of the screen: one below the other.
pub fn draw_standing(p: &mut Painter, body: RectF, theme: &Theme, time: &str, r: &Reading) {
    const ROW: f32 = 15.0;
    const NAME: f32 = 11.0;
    const BETWEEN: f32 = 8.0;
    // No room for AM or PM.
    let mut groups = line(time.split(' ').next().unwrap_or_default(), r);
    // Names stand above their numbers.
    groups.iter_mut().for_each(|g| g.sort_by_key(|(_, ink)| *ink != Ink::Soft));
    let height = |ink: Ink| if ink == Ink::Soft { NAME } else { ROW };
    let all: f32 = groups.iter().flatten().map(|(_, ink)| height(*ink)).sum::<f32>() + BETWEEN * (groups.len() - 1) as f32;
    let mut y = body.y + ((body.h - all) / 2.0).round();
    for g in &groups {
        for (s, ink) in g {
            let (size, weight, color) = match ink {
                Ink::Bold => (12.0, 600, theme.text),
                Ink::Soft => (9.0, 400, theme.subtext),
                Ink::Hot => (12.0, 600, C_HOT),
            };
            p.text(s, RectF { y, h: height(*ink), ..body }, &TextStyle { size, weight, color, align: Align::Center, ..TextStyle::default() });
            y += height(*ink);
        }
        y += BETWEEN;
    }
}

/// What the line below the numbers says: what is missing, else when game mode
/// comes, else the key. `idle`: it is off, and whether games switch it on.
fn hint(r: &Reading, measured: bool, trouble: Option<&str>, key: &str, short: bool, idle: Option<bool>) -> String {
    if let Some(t) = trouble {
        return t.into();
    }
    if measured && r.cpu_temp.is_none() {
        return "Suhu CPU butuh MSI Afterburner".into();
    }
    match idle {
        Some(true) => return "Nunggu game: nyala sendiri pas game dibuka".into(),
        Some(false) => return "Otomatis mati: mode game harus dinyalain sendiri".into(),
        None => {}
    }
    let estimate = r.total_power().map(|_| "Total PC itu perkiraan".to_string());
    let key = (!key.is_empty()).then(|| format!("{key}: nyala atau mati dari dalam game"));
    match (estimate, key) {
        // One of them where there is little room.
        (Some(e), _) if short => e,
        (Some(e), Some(k)) => format!("{e}. {k}"),
        (e, k) => e.or(k).unwrap_or_default(),
    }
}

impl GamePanel {
    /// The mode for `of`: the one in use, or the one that is waiting.
    fn mode_of(&self, of: For) -> Option<Mode> {
        match (of, self.on) {
            (For::Work, false) | (For::Games, true) => self.mode,
            (For::Work, true) => self.before.and_then(Mode::of),
            (For::Games, false) => Some(self.wanted),
        }
    }

    /// Which of the two modes the cards below choose, and both of them; whether
    /// games switch it on, and whether it is on.
    fn draw_head(&self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let label = |on: bool| TextStyle { size: 11.0, weight: 600, align: Align::Center, color: if on { theme.text } else { theme.subtext }, ..TextStyle::default() };
        let w = (p.text_width("Otomatis", &label(true)) + CHIP_ICON + 18.0).ceil();
        let chip = RectF { x: r.x + r.w - 2.0 - SWITCH_W - 10.0 - w, y: r.y + (r.h - BUTTON_H) / 2.0, w, h: BUTTON_H };
        switch(p, r.x + r.w - 2.0, r.y + r.h / 2.0, self.on);
        let beside = chip.x + chip.w + 5.0;
        hits.push(HitRegion { rect: RectF { x: beside, w: r.x + r.w - beside, ..r }, action: Action::Game(GameAction::Toggle), drag: false });
        p.round_rect(chip, BUTTON_H / 2.0, faint(theme.text, if self.auto { 0x2E } else { 0x12 }));
        p.icon(if self.auto { GLYPH_ON } else { GLYPH_OFF }, RectF { x: chip.x + 7.0, w: CHIP_ICON, ..chip }, 9.0, label(self.auto).color);
        p.text("Otomatis", RectF { x: chip.x + 7.0 + CHIP_ICON, w: chip.w - CHIP_ICON - 14.0, ..chip }, &label(self.auto));
        hits.push(HitRegion { rect: chip, action: Action::Game(GameAction::Auto), drag: false });

        const INNER: f32 = 3.0;
        let both = [For::Work, For::Games];
        let long = both.map(|f| format!("{}: {}", f.title(), self.mode_of(f).map_or("Windows", Mode::title)));
        let widths = |p: &Painter, words: &[String; 2]| words.each_ref().map(|s| p.text_width(s, &label(true)).ceil() + 22.0);
        let fits = |w: [f32; 2]| w[0] + w[1] + 2.0 * INNER <= chip.x - r.x - 8.0;
        let words = if fits(widths(p, &long)) { long } else { [For::Work.short(), For::Games.short()].map(String::from) };
        let w = widths(p, &words);
        let all = RectF { x: r.x, y: r.y + (r.h - BUTTON_H - 2.0 * INNER) / 2.0, w: w[0] + w[1] + 2.0 * INNER, h: BUTTON_H + 2.0 * INNER };
        p.round_rect(all, all.h / 2.0, faint(theme.text, 0x12));
        let mut x = all.x + INNER;
        for ((of, s), w) in both.into_iter().zip(&words).zip(w) {
            let part = RectF { x, y: all.y + INNER, w, h: BUTTON_H };
            let on = self.view == of;
            if on {
                p.round_rect(part, BUTTON_H / 2.0, faint(theme.text, 0x30));
            }
            p.text(s, part, &label(on));
            hits.push(HitRegion { rect: part, action: Action::Game(GameAction::View(of)), drag: false });
            x += w;
        }
    }

    fn draw_mode(&self, p: &mut Painter, r: RectF, m: Mode, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let on = self.mode_of(self.view) == Some(m);
        p.round_rect(r, 12.0, if on { theme.accent } else { faint(theme.text, 0x12) });
        let (ink, soft) = if on { (INK, INK) } else { (theme.text, theme.subtext) };
        let text = RectF { x: r.x + 12.0, y: r.y + (r.h - 34.0) / 2.0, w: r.w - 20.0, h: 18.0 };
        p.text(m.title(), text, &TextStyle { size: 13.0, weight: 600, color: ink, ..TextStyle::default() });
        p.text(m.words(), RectF { y: text.y + 19.0, h: 15.0, ..text }, &TextStyle { size: 11.0, color: soft, ..TextStyle::default() });
        if m == Mode::Low && self.reading.alarm.is_some_and(|a| heat::can_cool(&a, self.mode)) {
            // The way out of the heat.
            p.round_rect_stroke(r.inset(0.75), 11.25, 1.5, C_HOT);
        }
        hits.push(HitRegion { rect: r, action: Action::Game(GameAction::Mode(m)), drag: false });
    }

    /// The whole PC's power, and the card's fan: the only one that says its speed.
    fn draw_total(&self, p: &mut Painter, r: RectF) {
        let color = p.theme.subtext;
        let inner = tile(p, r, "Total PC");
        big(p, inner, &about(self.reading.total_power()));
        p.text(&fan(self.reading.gpu_fan), RectF { y: r.y + r.h - 18.0, h: 13.0, ..inner }, &TextStyle { size: 9.5, color, ..TextStyle::default() });
    }

    /// CPU or GPU: load large, watts beside it, temperature beside its name, a
    /// bar below.
    #[allow(clippy::too_many_arguments)]
    fn draw_load(&self, p: &mut Painter, r: RectF, name: &str, load: Option<f32>, temp: Option<f32>, power: Option<f32>, hot: f32, c: Rgba) {
        let theme = p.theme.clone();
        let inner = tile(p, r, name);
        let heat = TextStyle { size: 11.0, weight: 600, color: if temp >= Some(hot) { C_HOT } else { theme.text }, align: Align::Right, ..TextStyle::default() };
        p.text(&degrees(temp), RectF { h: 14.0, ..inner }, &heat);
        big(p, inner, &percent(load));
        p.text(&in_watts(power), RectF { y: inner.y + 18.0, h: 22.0, ..inner }, &TextStyle { size: 11.5, color: theme.text, ..heat });
        let bar = RectF { y: r.y + r.h - 12.0, h: 4.0, ..inner };
        p.progress(bar, load.unwrap_or(0.0) / 100.0, c);
    }

    fn draw_fps(&self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let inner = tile(p, r, "FPS");
        let below = RectF { y: r.y + 26.0, h: 30.0, ..inner };
        let words = TextStyle { size: 11.0, color: theme.subtext, ellipsis: false, ..TextStyle::default() };
        match self.reading.access {
            // Another program counts them already.
            _ if self.reading.fps.is_some() => big(p, inner, &frames(self.reading.fps)),
            Access::Allowed => big(p, inner, NOTHING),
            Access::Ask if self.asking => p.text("Tunggu jawaban Windows", below, &words),
            Access::Ask if !crate::store::STORE => {
                let b = RectF { y: r.y + 29.0, h: BUTTON_H, ..inner };
                p.round_rect(b, BUTTON_H / 2.0, faint(theme.text, 0x22));
                p.text("Aktifkan", b, &TextStyle { size: 11.5, weight: 600, color: theme.text, align: Align::Center, ..TextStyle::default() });
                hits.push(HitRegion { rect: b, action: Action::Game(GameAction::AllowFps), drag: false });
            }
            Access::SignIn => p.text("Sign out Windows lalu masuk lagi", below, &words),
            Access::Ask | Access::Failed => p.text("Tidak tersedia", below, &words),
        }
    }
}

/// A tile with its name; gives the room inside its sides.
fn tile(p: &mut Painter, r: RectF, name: &str) -> RectF {
    let theme = p.theme.clone();
    p.round_rect(r, 12.0, faint(theme.text, 0x12));
    let inner = RectF { x: r.x + 12.0, y: r.y + 8.0, w: r.w - 24.0, h: r.h - 8.0 };
    p.text(name, RectF { h: 14.0, ..inner }, &TextStyle { size: 11.0, color: theme.subtext, ..TextStyle::default() });
    inner
}

fn big(p: &mut Painter, inner: RectF, s: &str) {
    let color = p.theme.text;
    p.text(s, RectF { y: inner.y + 15.0, h: 26.0, ..inner }, &TextStyle { size: 19.0, weight: 600, color, mono: true, ..TextStyle::default() });
}

/// Where the head, the modes, the numbers and the line below them go: in rows,
/// or on an island that stands the modes below each other, the numbers in twos.
fn places(area: RectF) -> (RectF, [RectF; 3], [RectF; 4], RectF) {
    let head = RectF { h: HEAD_H, ..area };
    let top = head.y + HEAD_H + GAP;
    let (modes, tiles, end) = if crate::layout::stands(area) {
        // On a low screen the modes give way.
        let room = area.y + area.h - top - 4.0 * GAP - 2.0 * TILE_H - 4.0 - HINT_H;
        let m = (room / 3.0).min(MODE_H);
        let below = top + 3.0 * (m + GAP);
        let w = (area.w - GAP) / 2.0;
        let tile = |i: usize| RectF { x: area.x + (i % 2) as f32 * (w + GAP), y: below + (i / 2) as f32 * (TILE_H + GAP), w, h: TILE_H };
        (std::array::from_fn(|i| RectF { y: top + i as f32 * (m + GAP), h: m, ..area }), std::array::from_fn(tile), below + 2.0 * TILE_H + GAP)
    } else {
        let part = |i: usize, n: usize, y: f32, h: f32| {
            let w = (area.w - (n - 1) as f32 * GAP) / n as f32;
            RectF { x: area.x + i as f32 * (w + GAP), y, w, h }
        };
        let below = top + MODE_H + GAP;
        (std::array::from_fn(|i| part(i, 3, top, MODE_H)), std::array::from_fn(|i| part(i, 4, below, TILE_H)), below + TILE_H)
    };
    (head, modes, tiles, RectF { x: area.x + 2.0, y: end + 4.0, w: area.w - 4.0, h: HINT_H })
}

impl Panel for GamePanel {
    fn id(&self) -> PanelId {
        PanelId::Game
    }

    fn on_open(&mut self, ctx: &mut Ctx) {
        self.open = true;
        self.auto = ctx.cfg.game.auto;
        self.mode = power::active().and_then(Mode::of);
        self.view = if self.on { For::Games } else { For::Work };
        self.measure();
    }

    fn on_close(&mut self, _ctx: &mut Ctx) {
        self.open = false;
        self.list = None;
        self.trouble = None;
        self.measure();
    }

    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        if let Some(all) = &self.list {
            return list::draw(p, area, all, &mut self.scroll, hits);
        }
        let theme = p.theme.clone();
        let (head, modes, [fps, cpu, gpu, total], below) = places(area);
        self.draw_head(p, head, hits);
        for (r, m) in modes.into_iter().zip(MODES) {
            self.draw_mode(p, r, m, hits);
        }
        let r = self.reading;
        self.draw_fps(p, fps, hits);
        self.draw_load(p, cpu, "CPU", r.cpu, r.cpu_temp, r.cpu_power, CPU_HOT, theme.accent);
        self.draw_load(p, gpu, "GPU", r.gpu, r.gpu_temp, r.gpu_power, GPU_HOT, C_GPU);
        self.draw_total(p, total);
        let st = TextStyle { size: 10.5, color: theme.subtext, ..TextStyle::default() };
        let word = TextStyle { size: 11.0, weight: 600, color: theme.text, align: Align::Center, ..TextStyle::default() };
        let w = p.text_width("Daftar game", &word).ceil() + 18.0;
        let y = below.y - 3.0;
        let chip = RectF { x: area.x + area.w - w, y, w, h: 20.0_f32.min(area.y + area.h - y) };
        p.round_rect(chip, chip.h / 2.0, faint(theme.text, 0x26));
        p.text("Daftar game", chip, &word);
        hits.push(HitRegion { rect: chip, action: Action::Game(GameAction::List), drag: false });
        let below = RectF { w: below.w - w - 6.0, ..below };
        if let Some(a) = &r.alarm {
            let (what, help) = heat::words(a, self.mode, &words_of(&COOL_KEY));
            return p.text(&format!("{what}. {help}"), below, &TextStyle { weight: 600, color: C_HOT, ..st });
        }
        let idle = (!self.on).then_some(self.auto);
        let line = match &self.last {
            // Not about the next game, but the last one.
            Some(v) if idle == Some(true) && self.trouble.is_none() => format!("Terakhir main: {}", v.words()),
            _ => hint(&r, r.cpu.is_some(), self.trouble.as_deref(), &words_of(&KEY), crate::layout::stands(area), idle),
        };
        p.text(&line, below, &st);
    }

    fn on_action(&mut self, a: &Action, _ctx: &mut Ctx) -> bool {
        let Action::Game(a) = a else { return false };
        self.trouble = None;
        match a {
            GameAction::Toggle => self.toggle(),
            // The way out of the heat is no choice for the next game.
            GameAction::Mode(Mode::Low) if self.on && self.view == For::Games && self.reading.alarm.is_some_and(|a| heat::can_cool(&a, self.mode)) => self.apply(Mode::Low),
            GameAction::Mode(m) => self.pick(*m),
            GameAction::View(v) => self.view = *v,
            GameAction::Cool => self.apply(Mode::Low),
            GameAction::AllowFps => self.allow_fps(),
            GameAction::Auto => self.switch_auto(),
            GameAction::Started(g) => return self.started(g),
            GameAction::List => {
                self.scroll = 0.0;
                self.list = if self.list.is_some() { None } else { Some(list::look(&self.games)) };
            }
            GameAction::Add(exe) => self.name(std::slice::from_ref(exe), true),
            GameAction::Forget(exe) => self.name(std::slice::from_ref(exe), false),
            GameAction::PickGame => {
                let tx = self.tx.clone();
                crate::tools::choose::any("Pilih program game (.exe)", move |files| tx.send(AppEvent::Game(News::Picked(files))));
            }
        }
        true
    }

    fn on_event(&mut self, e: &AppEvent, ctx: &mut Ctx) -> bool {
        if matches!(e, AppEvent::ConfigChanged) {
            self.auto = ctx.cfg.game.auto;
            (self.calm, self.leave) = (ctx.cfg.game.calm, ctx.cfg.game.leave.clone());
            self.games.clone_from(&ctx.cfg.game.games);
        }
        let AppEvent::Game(news) = e else { return false };
        match news {
            News::Ended => {
                self.playing = None;
                if self.on {
                    self.toggle();
                }
            }
            News::Reading(r) => {
                // One on its way when the meter was stopped.
                if self.meter.is_none() || self.reading == *r {
                    return false;
                }
                let alarm = if self.on { self.heat.see(r, watts::laptop()) } else { None };
                self.reading = Reading { alarm, ..*r };
                // Switched elsewhere, such as in Windows' own settings.
                self.mode = r.mode;
            }
            News::Picked(files) => self.name(files, true),
            News::Switched(Ok(())) => self.mode = power::active().and_then(Mode::of),
            News::Switched(Err(why)) => {
                log::debug(&format!("power plan: {why}"));
                self.mode = power::active().and_then(Mode::of);
                self.trouble = Some("Windows tidak mau mengganti mode daya".into());
            }
            News::Asked(yes) => {
                self.asking = false;
                if *yes {
                    self.reading.access = Access::SignIn;
                    // The counter asks again, and finds the same.
                    self.meter = None;
                    self.measure();
                } else {
                    self.trouble = Some("FPS belum aktif: izinnya tidak diberikan".into());
                }
            }
        }
        true
    }

    fn take_popups(&mut self) -> Vec<PopupKind> {
        // In the tab it stands below the numbers.
        if self.open {
            return Vec::new();
        }
        let told = self.last.as_ref().filter(|_| !self.on && std::mem::take(&mut self.untold));
        let note = told.map(|v| PopupKind::Note { glyph: GLYPH_GAME, title: "Yang ganggu pas main".into(), detail: v.words() });
        let covered = std::mem::take(&mut self.covered).then(|| PopupKind::Reminder { what: "Pil ketutup game tadi".into(), when: "Di game pilih Windowed Fullscreen".into() });
        self.trouble.take().map(PopupKind::Error).into_iter().chain(note).chain(covered).collect()
    }

    fn smooth_wheel(&self) -> bool {
        self.list.is_some()
    }

    fn set_scroll(&mut self, v: f32) {
        self.scroll = v;
    }

    fn on_wheel(&mut self, delta: i32) -> bool {
        self.scroll -= delta as f32 / 120.0 * list::ROW;
        self.list.is_some()
    }

    fn game(&self) -> Option<Reading> {
        self.on.then_some(self.reading)
    }
}

/// The key as people write it, for the line below; empty when it is off.
static KEY: Mutex<String> = Mutex::new(String::new());

/// The one to Low, while it is ours.
static COOL_KEY: Mutex<String> = Mutex::new(String::new());

pub fn set_key(key: crate::window::hotkeys::Hotkey) {
    set_words(&KEY, key);
}

pub fn set_cool_key(key: crate::window::hotkeys::Hotkey) {
    set_words(&COOL_KEY, key);
}

fn set_words(slot: &Mutex<String>, key: crate::window::hotkeys::Hotkey) {
    let words = if key == Default::default() { String::new() } else { key.to_string() };
    if let Ok(mut k) = slot.lock() {
        *k = words;
    }
}

fn words_of(slot: &Mutex<String>) -> String {
    slot.lock().map(|k| k.clone()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::painter::shot;

    fn playing() -> Reading {
        Reading { cpu: Some(38.4), gpu: Some(97.0), cpu_temp: Some(62.0), gpu_temp: Some(83.0), cpu_power: Some(45.0), gpu_power: Some(165.0), total: Some(294.0), gpu_fan: Some(1450.0), fps: Some(143.7), access: Access::Allowed, mode: Some(Mode::Performance), alarm: None }
    }

    fn panel(on: bool, reading: Reading) -> GamePanel {
        let (tx, _) = EventSender::new(Default::default());
        GamePanel { tx, on, open: true, before: None, view: if on { For::Games } else { For::Work }, wanted: Mode::Performance, mode: reading.mode, meter: None, reading, asking: false, trouble: None, auto: true, playing: None, heat: Watch::default(), guard: None, calm: false, leave: Vec::new(), last: None, untold: false, told: Vec::new(), covered: false, games: Vec::new(), list: None, scroll: 0.0 }
    }

    fn said(time: &str, r: &Reading) -> String {
        line(time, r).into_iter().map(|g| g.into_iter().map(|(s, _)| s).collect::<Vec<_>>().join(" ")).collect::<Vec<_>>().join(" | ")
    }

    #[test]
    fn the_closed_island_says_time_fps_load_and_heat() {
        assert_eq!(said("22:47", &playing()), "22:47 | 144 FPS | CPU 38% 62° | GPU 97% 83° | ±290 W");
        let none = Reading::default();
        assert_eq!(said("22:47", &none), "22:47 | – FPS | CPU – | GPU –", "nothing made up");
    }

    #[test]
    fn a_game_switches_it_on_once_and_a_no_by_hand_stands() {
        let game = |pid| Game { pid, exe: "robloxplayerbeta.exe".into() };
        // Only what follows from being on: the plan itself isn't touched here.
        let mut p = panel(true, playing());
        assert!(!p.started(&game(7)) && p.on, "on by hand already: it is only followed");
        p.on = false;
        assert!(!p.started(&game(7)) && !p.on, "switched off for this one");
        assert_eq!(p.playing, Some(game(7)));
    }

    #[test]
    fn the_two_modes_are_never_taken_for_each_other() {
        let mut p = panel(false, Reading { mode: Some(Mode::Low), ..playing() });
        assert_eq!((p.mode_of(For::Work), p.mode_of(For::Games)), (Some(Mode::Low), Some(Mode::Performance)));
        // While a game runs: the one in use is the game's, the other one waits.
        p.on = true;
        p.mode = Some(Mode::Performance);
        p.before = Some(Mode::Low.plan());
        assert_eq!((p.mode_of(For::Work), p.mode_of(For::Games)), (Some(Mode::Low), Some(Mode::Performance)));
        p.before = None;
        assert_eq!(p.mode_of(For::Work), None, "a plan of the user's own");
    }

    #[test]
    fn only_the_switch_itself_switches() {
        let dev = shot::device();
        let mut hits = Vec::new();
        let area = RectF { x: 16.0, y: 46.0, w: 504.0, h: 198.0 };
        shot::drawn(&dev, (536, 260), 1.0, (0, 0), INK, |p| panel(false, playing()).draw(p, area, &mut hits));
        let toggle = hits.iter().find(|h| h.action == Action::Game(GameAction::Toggle)).unwrap().rect;
        assert!(toggle.w < 70.0, "{toggle:?}");
        for v in [For::Work, For::Games] {
            assert!(hits.iter().any(|h| h.action == Action::Game(GameAction::View(v)) && h.rect.x + h.rect.w < toggle.x));
        }
    }

    #[test]
    fn a_fan_that_stands_still_is_not_a_missing_one() {
        assert_eq!((fan(Some(0.0)).as_str(), fan(Some(1450.4)).as_str(), fan(None).as_str()), ("Kipas GPU diam", "Kipas GPU 1450 RPM", ""));
        assert_eq!((about(None), in_watts(Some(44.6))), ("–".to_string(), "45 W".to_string()));
    }

    #[test]
    fn only_what_is_hot_is_orange() {
        let hot = |r: &Reading| line("", r).iter().flatten().filter(|(_, i)| *i == Ink::Hot).map(|(s, _)| s.clone()).collect::<Vec<_>>();
        assert_eq!(hot(&playing()), ["83°"]);
        assert_eq!(hot(&Reading { cpu_temp: Some(91.0), gpu_temp: Some(60.0), ..playing() }), ["91°"]);
        assert!(hot(&Reading::default()).is_empty());
    }

    #[test]
    fn the_line_below_says_what_is_missing_first() {
        let no_heat = Reading { cpu_temp: None, ..playing() };
        assert!(hint(&no_heat, true, None, "Ctrl+Alt+G", false, None).contains("Afterburner"));
        assert!(!hint(&Reading::default(), false, None, "Ctrl+Alt+G", false, None).contains("Afterburner"), "nothing was read yet");
        assert_eq!(hint(&playing(), true, None, "Ctrl+Alt+G", false, None), "Total PC itu perkiraan. Ctrl+Alt+G: nyala atau mati dari dalam game");
        assert_eq!(hint(&playing(), true, None, "Ctrl+Alt+G", true, None), "Total PC itu perkiraan");
        assert_eq!(hint(&Reading { total: None, ..playing() }, true, None, "", false, None), "");
        assert_eq!(hint(&no_heat, true, Some("gagal"), "", false, None), "gagal");
        assert!(hint(&playing(), true, None, "", false, Some(true)).contains("nyala sendiri") && hint(&playing(), true, None, "", false, Some(false)).contains("Otomatis mati"));
    }

    #[test]
    fn everything_in_the_tab_fits_and_can_be_clicked() {
        let dev = shot::device();
        // At the top, narrow and usual; at a side, usual and on a low screen.
        for (w, h) in [(496u32, 260u32), (536, 260), (300, 560), (300, 412)] {
            let mut hits = Vec::new();
            let area = RectF { x: 16.0, y: 46.0, w: w as f32 - 32.0, h: h as f32 - 62.0 };
            let mut p = panel(false, Reading { access: Access::Ask, fps: None, ..playing() });
            shot::drawn(&dev, (w, h), 1.0, (0, 0), INK, |painter| p.draw(painter, area, &mut hits));
            for h in &hits {
                assert!(h.rect.x >= area.x && h.rect.x + h.rect.w <= area.x + area.w + 0.1 && h.rect.y + h.rect.h <= area.y + area.h, "{h:?}");
            }
            let mut listed = panel(false, playing());
            listed.list = Some(list::tests::some());
            let mut there = Vec::new();
            shot::drawn(&dev, (w, h), 1.0, (0, 0), INK, |painter| listed.draw(painter, area, &mut there));
            assert!(there.iter().all(|h| h.rect.x >= area.x && h.rect.x + h.rect.w <= area.x + area.w + 0.1 && h.rect.y + h.rect.h <= area.y + area.h + 0.1), "{there:?}");
            for a in [GameAction::List, GameAction::PickGame, GameAction::Forget("racer.exe".into()), GameAction::Add("blender.exe".into())] {
                assert!(there.iter().any(|h| h.action == Action::Game(a.clone())), "{w}x{h}: {a:?}");
            }
            let has = |a: GameAction| hits.iter().any(|h| h.action == Action::Game(a.clone()));
            assert!(has(GameAction::Toggle) && has(GameAction::Auto) && has(GameAction::AllowFps) && MODES.iter().all(|m| has(GameAction::Mode(*m))));
            let (_, modes, tiles, below) = places(area);
            assert!(below.y + below.h <= area.y + area.h + 0.1, "{w}x{h}");
            assert!(modes[0].h >= 34.0 && tiles[0].h >= TILE_H, "{w}x{h}: too low for their words");
        }
    }

    #[test]
    #[ignore = "a picture for the README"]
    fn picture_game() {
        *KEY.lock().unwrap() = "Ctrl+Alt+G".into();
        shot::tab(PanelId::Game, |p, area, hits| panel(true, playing()).draw(p, area, hits));
        let new = Reading { fps: None, cpu_temp: None, cpu_power: None, gpu_power: None, gpu_fan: None, access: Access::Ask, mode: Some(Mode::Balance), ..playing() };
        shot::tab_as("game-new", PanelId::Game, |p, area, hits| panel(false, new).draw(p, area, hits));
        let mut listed = panel(false, playing());
        listed.list = Some(list::tests::some());
        shot::tab_as("game-list", PanelId::Game, |p, area, hits| listed.draw(p, area, hits));
        let signin = Reading { access: Access::SignIn, fps: None, ..playing() };
        shot::tab_as("game-signin", PanelId::Game, |p, area, hits| panel(true, signin).draw(p, area, hits));
        *COOL_KEY.lock().unwrap() = "Ctrl+Alt+L".into();
        let hot = |part, at| Reading { cpu_temp: Some(94.0), alarm: Some(heat::Alarm { part, at, says: true }), ..playing() };
        shot::tab_as("game-hot", PanelId::Game, |p, area, hits| panel(true, hot(heat::Part::Cpu, 94.0)).draw(p, area, hits));
        let w = crate::layout::GAME_WIDTH;
        for (name, time, r) in [
            ("game-pill", "22:47", playing()),
            ("game-pill-long", "10:47 PM", Reading { cpu: Some(100.0), gpu: Some(100.0), cpu_temp: Some(100.0), gpu_temp: Some(100.0), gpu_power: Some(999.0), fps: Some(1240.0), ..playing() }),
            ("game-pill-hot-cpu", "10:47 PM", hot(heat::Part::Cpu, 94.0)),
            ("game-pill-hot-gpu", "10:47 PM", hot(heat::Part::Gpu, 100.0)),
            ("game-pill-few", "10:47 PM", Reading { cpu_temp: None, cpu_power: None, fps: None, ..playing() }),
        ] {
            shot::take(name, w as u32, 34, |p| {
                let theme = p.theme.clone();
                draw_closed(p, RectF { x: 0.0, y: 0.0, w, h: 34.0 }, &theme, time, &r);
            });
            shot::take(&name.replace("pill", "side"), 50, 206, |p| {
                let theme = p.theme.clone();
                draw_standing(p, RectF { x: 0.0, y: 0.0, w: 50.0, h: 206.0 }, &theme, time, &r);
            });
        }
    }
}
