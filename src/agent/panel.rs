//! What the Agent tab looks like: a task to write, then a chat, with the box to
//! write in always at the bottom. What there is to pick (files, the folder, the
//! model, how free the agent is) opens above the box.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use windows::Foundation::Numerics::Vector2;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VIRTUAL_KEY, VK_SHIFT};

use super::files::{self, Attached, Bag, Source};
use super::history::Talk;
use super::agy::Model;
use super::ask::{Allowed, Answer, Asked, GLYPH_COMMAND, Question, Say};
use super::markdown;
use super::models::{self, Engine, Level, Line, Pick};
use super::parts::{COLORS, GLYPH_TEAM, draw_faces, APART, Bubble, CLAY, CODE_H, Chip, GREEN, Message, ORANGE, OVER, SAID, STEP_H, TILE_H, draw_code, draw_step, draw_tiles, faint, look, measure, raised, summary};
use super::run::{self, Leave, News, Run, Task};
use super::stream::{self, Kind, State, Step, Update};
use super::team::{self, Crew, Desk, Member, Team};
use crate::clipboard::watch::{self, Captured};
use crate::config::{Rgba, data_dir};
use crate::controls::system;
use crate::events::{AppEvent, EventSender};
use crate::kept;
use crate::layout::RectF;
use crate::log;
use crate::panels::{Ctx, Live, LiveDetail, Panel, PanelId};
use crate::popups::PopupKind;
use crate::render::image::upload_pbgra;
use crate::ui::brand::{Brand, Brands};
use crate::ui::field::Field;
use crate::ui::glide::now_ms;
use crate::ui::hit::{Action, HitRegion};
use crate::ui::hover::animations_on;
use crate::ui::painter::{Align, Painter, TextStyle};
use crate::ui::textbox::TextBox;

mod ask_card;
mod talks_page;
mod team_pages;
use ask_card::Stage;
use talks_page::GLYPH_TALKS;
use team_pages::Work;

/// How free the agent is.
struct Mode {
    /// As it is kept.
    id: &'static str,
    name: &'static str,
    about: &'static str,
    /// What it comes down to for a Gemini, which can't ask.
    gemini: &'static str,
}

const MODES: [Mode; 4] = [
    Mode { id: "ask", name: "Tanya dulu", about: "Edit file dan perintah nanya dulu", gemini: "Gemini nggak bisa nanya: cuma baca" },
    Mode { id: "auto", name: "Auto", about: "Claude nimbang mana yang aman", gemini: "Edit langsung, perintah ditolak" },
    Mode { id: "plan", name: "Rencana dulu", about: "Cuma baca, lalu kasih rencana", gemini: "Cuma baca, lalu kasih rencana" },
    Mode { id: USUAL, name: "Terima edit", about: "Edit langsung, perintah nanya dulu", gemini: "Edit langsung, perintah ditolak" },
];
const USUAL: &str = "acceptEdits";
/// What Antigravity offers is asked again after so long.
const OFFER_MS: u64 = 10 * 60_000;
const MOST_FOLDERS: usize = 8;

const GAP: f32 = 6.0;
/// The box to write in: how round, and its buttons.
const RADIUS: f32 = 22.0;
const TOOL: f32 = 32.0;
/// A box for words grows with them, up to so many lines: for a task, for one
/// with files above it, and for a reply.
const TASK_LINES: f32 = 5.0;
const FILED_LINES: f32 = 3.0;
const REPLY_LINES: f32 = 3.0;
const TEXT: f32 = 15.0;
/// Files that go along, with the room below them.
const TRAY_H: f32 = TILE_H + 9.0;
/// In a reply's box: a button before the words and three after them.
const BEFORE: f32 = 6.0 + TOOL + 6.0;
const AFTER: f32 = 8.0 + 3.0 * TOOL + 4.0 + 6.0;
/// What finished steps come down to, and the head of the one under way.
const HEAD_H: f32 = 22.0;
const CARD_H: f32 = 32.0;
/// The line that turns while it works.
const DOTS_H: f32 = 26.0;
/// The chat comes out of nothing at its top, over so much.
const FADE_H: f32 = 16.0;
/// A list above the box: its rows, and how many are seen at once.
const ROW_H: f32 = 34.0;
const ROWS_SEEN: usize = 5;
const MENU_W: f32 = 236.0;
/// The list of models, what stands beside it, and their rows.
const MODELS_W: f32 = 274.0;
const LEVELS_W: f32 = 216.0;
const MODELS_H: f32 = 152.0;
const MODEL_H: f32 = 28.0;
const TITLE_H: f32 = 24.0;
const CTRL_V: char = '\u{16}';
const WHEEL_STEP: f32 = 46.0;
const FRAME_MS: u32 = 16;
/// How quickly rows and the scroll get to their place: most of the way in
/// twice this.
const EASE_MS: f32 = 70.0;
/// Words come in bursts; they are shown about this far behind, evenly.
const WORDS_MS: f32 = 180.0;
/// And never slower than this many characters a millisecond.
const LEAST_PACE: f32 = 0.06;
/// Not drawn for longer than this: everything is in its place at once.
const PAUSE_MS: u64 = 250;
/// Lines of a step that are open by themselves while it runs.
const PEEK: usize = 3;

const INK: Rgba = Rgba(0x0B, 0x0D, 0x10, 0xFF);
const WHITE: Rgba = Rgba(0xFF, 0xFF, 0xFF, 0xFF);

/// Beside the logo that turns, another one each time.
const VIBES: [&str; 5] = ["Vibing…", "Ngoprek…", "Meracik…", "Ngulik…", "Merakit…"];

const GLYPH_DOWN: char = '\u{E70D}';
const GLYPH_RIGHT: char = '\u{E76C}';
const GLYPH_SEND: char = '\u{E74A}';
const GLYPH_CHECK: char = '\u{E73E}';
const GLYPH_WARN: char = '\u{E7BA}';
const GLYPH_FOLDER: char = '\u{E8B7}';
const GLYPH_PHOTO: char = '\u{E91B}';
const GLYPH_PEN: char = '\u{E70F}';
const GLYPH_PLAN: char = '\u{E8FD}';
const GLYPH_ASK: char = '\u{E897}';
const GLYPH_MODEL: char = '\u{E945}';
const GLYPH_ADD: char = '\u{E710}';
const GLYPH_CODE: char = '\u{E943}';

/// What can open above the box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pop {
    Menu,
    Model,
    Folder,
}

#[derive(Clone, Debug, PartialEq)]
pub enum AgentAction {
    Open(Pop),
    /// A row of the list that is open.
    Take(usize),
    /// How hard the model beside it thinks.
    Level(usize),
    /// Picks files to go along, and leaves one out again.
    Attach,
    Detach(u64),
    /// Opens the modes, and picks one of them.
    Mode,
    Pick(usize),
    /// A button on the card of question so and so.
    Answer(u64, Say),
    Send,
    Stop,
    /// Shows or hides the finished steps of a row.
    Fold(usize),
    /// Opens or closes what a step changed.
    Step(usize),
    New,
    Editor,
    /// The team: to its page, who leads, one member, one more, one less, what it
    /// may do, and to work with it.
    Team,
    Lead(&'static str),
    Member(usize),
    AddMember,
    DropMember,
    May(bool),
    UseTeam,
    Back,
    /// All conversations, and one of them to go on with.
    Talks,
    Talk(String),
    /// Beside the rows of what is open.
    Nothing,
    /// Sends these words, for a test that has no keyboard.
    #[cfg(test)]
    Say(String),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Page {
    #[default]
    Write,
    Task,
    Team,
    Member(usize),
    Talks,
}

/// Kept in `data\agent.json`.
#[derive(Serialize, Deserialize, Default, Debug, PartialEq)]
#[serde(default)]
struct Kept {
    engine: Engine,
    model: String,
    effort: String,
    /// What Antigravity offered last, to be there at once the next time.
    offered: Vec<Model>,
    /// Works with the team, and not with the model.
    together: bool,
    team: Team,
    mode: String,
    /// The last one used first.
    folders: Vec<PathBuf>,
}

impl Kept {
    fn use_folder(&mut self, dir: PathBuf) {
        self.folders.retain(|f| *f != dir);
        self.folders.insert(0, dir);
        self.folders.truncate(MOST_FOLDERS);
    }
}

/// One thing in the chat.
#[derive(Clone, Debug, PartialEq)]
enum Item {
    You(Message),
    Said(String),
    /// One after the other, by their places in `steps`.
    Steps(Vec<usize>),
    /// Tasks for the team, by their places in `works`.
    Crew(Vec<usize>),
    /// How it ended when it didn't end well; whether that is a complaint.
    Note(String, bool),
}

struct Row {
    item: Item,
    /// How tall it is just now, on its way to what it needs.
    h: f32,
    /// What its words needed, for so many characters at such a width.
    needs: Option<(usize, f32, f32)>,
}

#[derive(Default)]
pub struct AgentPanel {
    text: TextBox,
    page: Page,
    /// What is open above the box, how far it has come out (0 to 100), how far
    /// its list is scrolled, and where it was drawn.
    pop: Option<Pop>,
    popped: f32,
    pop_scroll: f32,
    pop_at: RectF,
    /// The model whose efforts stand beside the list, and where.
    side: Option<usize>,
    side_at: RectF,
    /// The modes stand beside the menu.
    modes: bool,
    /// Whether Antigravity is on this PC, when it was asked what it offers, and
    /// what there is to say about that.
    has_agy: bool,
    asked: Option<u64>,
    offer: String,
    /// Whose the conversation is.
    engine: Engine,
    /// The button went down on the words: moving on selects.
    selecting: bool,
    kept: Kept,
    file: Option<PathBuf>,
    /// What goes along with the words in the box, and the last number given.
    files: Vec<Chip>,
    numbered: u64,
    /// Sent before all of it was copied: goes off as soon as it is.
    eager: bool,
    run: Option<Run>,
    /// Where the team gets its tasks, while the lead works.
    desk: Option<Desk>,
    works: Vec<Work>,
    /// What Claude and its members want to be allowed, the oldest first; when
    /// that one came up, how far it has come in, what it asks for, what is typed
    /// to go with a refusal, and where; how far its command is scrolled.
    asks: VecDeque<Asked>,
    asked_at: u64,
    ask_in: f32,
    stage: Stage,
    why: Field,
    why_at: RectF,
    ask_at: RectF,
    ask_scroll: f32,
    ask_most: f32,
    allowed: Allowed,
    /// Drawn narrow and tall: the box has its buttons below the words.
    stands: bool,
    /// Where the pointer was before the wheel turned.
    pointer: (f32, f32),
    /// The page before the team's.
    before: Page,
    /// What is typed about a member, and where.
    name: Field,
    job: TextBox,
    name_at: RectF,
    job_at: RectF,
    /// The conversation's files (after `run`: it ends first, and lets go of them).
    bag: Option<Bag>,
    runs: u64,
    rows: Vec<Row>,
    steps: Vec<Step>,
    /// Steps opened or closed by hand, by their place.
    turned: Vec<usize>,
    /// The rows whose finished steps are shown.
    unfolded: Vec<usize>,
    /// When the turn began, and how long those before took (s), by the row that
    /// tells it.
    began: Option<u64>,
    took: Vec<(usize, u64)>,
    /// At work: from the user's words to the answer.
    busy: bool,
    /// Written while it was at work; sent once it is done.
    waiting: Vec<Message>,
    /// The next words belong to the last row.
    open: bool,
    /// The row whose words are still coming to light, and how many have.
    reveal: Option<usize>,
    shown_chars: f32,
    /// How tall the line below the last row is just now.
    tail: f32,
    /// How tall the words being written are just now, and where a click goes to
    /// them: the box around them, and they themselves.
    grown: f32,
    /// And what goes along, above them.
    tray: f32,
    boxed: RectF,
    typed: RectF,
    /// Something was not in its place yet when last drawn.
    moving: bool,
    /// When it was last drawn, and the time since (ms) while things move.
    drawn_at: Option<u64>,
    dt: Option<f32>,
    session: Option<String>,
    /// It is known that what is said next goes into a copy.
    copy: bool,
    /// Every conversation on this PC, once they were looked for; what is typed
    /// to find one, and where; the one being read; whether another had to wait
    /// for the agent.
    talks: Option<Vec<Talk>>,
    find: Field,
    find_at: RectF,
    opening: Option<String>,
    held: bool,
    scroll: f32,
    most: f32,
    /// Stay at the end as more comes.
    follow: bool,
    popups: Vec<PopupKind>,
    brands: Brands,
}

/// Where the copies of files that go along are, a folder for each conversation.
fn files_root() -> PathBuf {
    data_dir().join("agent-files")
}

fn folder_name(p: &Path) -> String {
    p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned())
}

/// The first line with something on it.
fn first_line(s: &str) -> &str {
    s.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default()
}

/// The next place on the way from `from` to `to`; without a time, `to` itself.
fn eased(from: f32, to: f32, dt: Option<f32>) -> f32 {
    let at = dt.map_or(to, |ms| to + (from - to) * (-ms / EASE_MS).exp());
    if (at - to).abs() < 0.3 { to } else { at }
}

/// How many of `all` characters are shown after `dt` more.
fn revealed(shown: f32, all: usize, dt: Option<f32>) -> f32 {
    let all = all as f32;
    dt.map_or(all, |ms| (shown + ((all - shown) * (1.0 - (-ms / WORDS_MS).exp())).max(ms * LEAST_PACE)).min(all))
}

impl AgentPanel {
    pub fn new() -> Self {
        Self::default()
    }

    fn load(&mut self, file: PathBuf) {
        self.kept = kept::load(&file);
        self.file = Some(file);
    }

    fn keep(&self) {
        if let Some(file) = &self.file
            && let Err(e) = kept::save(file, &self.kept)
        {
            log::debug(&format!("keeping the agent's choices failed: {e}"));
        }
    }

    fn picked(&self) -> Pick {
        if let Page::Member(i) = self.page
            && let Some(m) = self.kept.team.members.get(i)
        {
            return m.pick();
        }
        if self.kept.together {
            return Pick { engine: Engine::Claude, model: self.kept.team.lead().into(), effort: String::new() };
        }
        Pick { engine: self.kept.engine, model: self.kept.model.clone(), effort: self.kept.effort.clone() }
    }

    fn pick(&mut self, p: Pick) {
        match self.page {
            Page::Member(i) => {
                if let Some(m) = self.kept.team.members.get_mut(i) {
                    (m.engine, m.model, m.effort) = (p.engine, p.model, p.effort);
                }
            }
            _ => {
                (self.kept.engine, self.kept.model, self.kept.effort) = (p.engine, p.model, p.effort);
                self.kept.together = false;
            }
        }
        self.keep();
        self.pop = None;
    }

    /// The rows of the list of models. A conversation stays with its program.
    fn models(&self) -> Vec<Line> {
        let only = (self.page == Page::Task).then_some(self.engine);
        let mut all = models::lines(self.has_agy.then_some(&self.kept.offered[..]), &self.offer, only);
        // Claude leads: not in a conversation with Gemini, and a member has no team.
        if only != Some(Engine::Agy) && !matches!(self.page, Page::Member(_)) {
            all.insert(0, models::team(self.kept.team.lead(), self.kept.team.members.len()));
        }
        all
    }

    /// Looks what Antigravity offers, now and then.
    fn ask_offer(&mut self, tx: &EventSender) {
        self.has_agy = run::program(Engine::Agy).is_some();
        if self.has_agy && self.asked.is_none_or(|at| now_ms().saturating_sub(at) > OFFER_MS) {
            self.asked = Some(now_ms());
            if self.kept.offered.is_empty() {
                self.offer = "Memuat daftar model…".into();
            }
            models::ask(tx.clone());
        }
    }

    fn mode(&self) -> usize {
        let at = |id: &str| MODES.iter().position(|m| m.id == id);
        at(&self.kept.mode).or_else(|| at(USUAL)).unwrap_or(0)
    }

    fn pick_mode(&mut self, i: usize) {
        self.kept.mode = MODES[i.min(MODES.len() - 1)].id.into();
        self.allowed.edits = false;
        self.keep();
        self.pop = None;
    }

    /// What a run may do now.
    fn leave(&self) -> Leave {
        match MODES[self.mode()].id {
            "ask" if !self.allowed.edits => Leave::Ask,
            "auto" => Leave::Auto,
            "plan" => Leave::Plan,
            _ => Leave::Edit,
        }
    }

    fn vibe(&self) -> &'static str {
        VIBES[self.runs as usize % VIBES.len()]
    }

    /// Nothing of the conversation is left.
    fn wipe(&mut self) {
        self.session = None;
        self.copy = false;
        self.rows.clear();
        self.works.clear();
        self.steps.clear();
        self.turned.clear();
        self.unfolded.clear();
        self.took.clear();
        self.waiting.clear();
        self.asks.clear();
        self.allowed = Allowed::default();
        self.busy = false;
        self.open = false;
        self.reveal = None;
        self.shown_chars = 0.0;
        self.tail = 0.0;
    }

    /// Has something to send: words, or a file that goes along.
    fn has_input(&self) -> bool {
        !self.text.text().trim().is_empty() || self.files.iter().any(|f| f.trouble().is_none())
    }

    /// Takes `sources` along with what is being written.
    fn attach(&mut self, sources: Vec<Source>, tx: &EventSender) {
        let room = files::MOST.saturating_sub(self.files.len());
        let more = sources.len() > room;
        let mut taken = Vec::new();
        for s in sources.into_iter().take(room) {
            self.numbered += 1;
            self.files.push(Chip { n: self.numbered, name: s.name(), copy: None, bytes: 0, thumb: None });
            taken.push((self.numbered, s));
        }
        if more && self.files.iter().all(|f| f.n != 0) {
            self.files.push(Chip { n: 0, name: "Sisanya".into(), copy: Some(Err(format!("maksimal {} file", files::MOST))), bytes: 0, thumb: None });
        }
        self.moving = true;
        if !taken.is_empty() {
            let bag = self.bag.get_or_insert_with(|| Bag::new(&files_root()));
            files::add(bag.path().to_path_buf(), taken, tx.clone());
        }
    }

    /// One was copied, or not; whether it is still wanted.
    fn attached(&mut self, a: &Attached, ctx: &Ctx) -> bool {
        let Some(chip) = self.files.iter_mut().find(|f| f.n == a.n) else { return false };
        chip.copy = Some(a.copy.clone());
        chip.bytes = a.bytes;
        chip.thumb = a.thumb.as_ref().and_then(|(w, h, px)| upload_pbgra(ctx.dev, *w, *h, px).ok());
        true
    }

    fn add(&mut self, item: Item) {
        self.rows.push(Row { item, h: 0.0, needs: None });
    }

    fn go(&mut self, page: Page) {
        if matches!(self.page, Page::Write | Page::Task) {
            self.before = self.page;
        }
        self.page = page;
        self.scroll = 0.0;
        self.follow = page == Page::Task;
        self.pop = None;
    }

    fn open(&mut self, what: Pop) {
        self.pop = if self.pop == Some(what) { None } else { Some(what) };
        self.popped = 0.0;
        self.pop_scroll = 0.0;
        self.side = None;
        self.side_at = RectF::default();
        self.modes = false;
        if what == Pop::Model {
            // The one in use is in sight, with its efforts.
            let (lines, now) = (self.models(), self.picked());
            let together = self.kept.together && !matches!(self.page, Page::Member(_));
            self.side = if together { Some(0) } else { None }.or_else(|| lines.iter().position(|l| matches!(l, Line::Model { levels, .. } if levels.iter().any(|l| (l.pick.engine, &l.pick.model) == (now.engine, &now.model)))));
            let above: f32 = lines[..self.side.unwrap_or(0)].iter().map(line_h).sum();
            self.pop_scroll = (above - 2.0 * MODEL_H).max(0.0);
        }
        self.moving = true;
    }

    fn send(&mut self, ctx: &mut Ctx) {
        self.pop = None;
        if !self.has_input() {
            return;
        }
        if self.kept.folders.is_empty() {
            self.text.keys.release();
            return self.open(Pop::Folder);
        }
        self.eager = self.files.iter().any(|f| f.copy.is_none());
        if self.eager {
            return;
        }
        let words = self.text.text().trim().to_string();
        let files = std::mem::take(&mut self.files).into_iter().filter(|f| f.file().is_some()).collect();
        let message = Message { words, files };
        self.text.set("");
        if self.page == Page::Write {
            self.wipe();
            self.go(Page::Task);
        }
        self.follow = true;
        self.moving = true;
        if self.busy || !self.waiting.is_empty() {
            return self.waiting.push(message);
        }
        self.start(vec![message], ctx.tx);
    }

    /// Hands the messages over as one, and shows them in the chat.
    fn start(&mut self, messages: Vec<Message>, tx: &EventSender) {
        let Some(folder) = self.kept.folders.first().cloned() else { return };
        let prompt = messages.iter().map(Message::prompt).collect::<Vec<_>>().join("\n\n");
        // The one before ends first: two in one conversation would mix.
        self.run = None;
        self.desk = None;
        self.begin(messages);
        let files = self.bag.as_ref().map(|b| b.path().to_path_buf()).filter(|d| d.is_dir());
        let Pick { engine, model, effort } = self.picked();
        self.engine = engine;
        let leave = self.leave();
        let team = self.kept.together.then(|| self.kept.team.clone());
        let (mut way, mut rules, leads) = (None, None, team.is_some());
        // A Gemini has nobody to ask, and none to lead.
        if engine == Engine::Claude {
            match Desk::open(&files_root(), team, folder.clone(), files.clone(), leave, self.runs, tx.clone()) {
                Ok(desk) => {
                    way = Some(desk.config().to_path_buf());
                    rules = desk.rules().map(Path::to_path_buf);
                    self.desk = Some(desk);
                }
                Err(why) => return self.finish(&why, Some(true)),
            }
        }
        let task = Task { engine, prompt, folder, files, model, effort, leave, resume: self.session.clone(), desk: way, leads, rules, member: false };
        self.run = Some(run::start(self.runs, task, tx.clone()));
    }

    fn begin(&mut self, messages: Vec<Message>) {
        self.runs += 1;
        self.busy = true;
        self.began = Some(now_ms());
        self.open = false;
        messages.into_iter().for_each(|m| self.add(Item::You(m)));
    }

    /// What was written meanwhile goes off, once the one before has ended.
    fn send_waiting(&mut self, tx: &EventSender) -> bool {
        if self.busy || self.run.is_some() || self.waiting.is_empty() {
            return false;
        }
        let messages = std::mem::take(&mut self.waiting);
        self.start(messages, tx);
        true
    }

    /// The end of a run; `note` when it didn't go well.
    fn finish(&mut self, text: &str, note: Option<bool>) {
        for s in self.steps.iter_mut().filter(|s| s.state == State::Running) {
            s.state = State::Failed;
        }
        self.asks.clear();
        self.why.release();
        // Nobody waits for the team any more. Alone, it may still wake up and ask.
        if note.is_some() || self.desk.as_ref().is_some_and(Desk::leads) {
            self.desk = None;
        }
        for w in self.works.iter_mut().filter(|w| w.state == State::Running) {
            (w.state, w.doing) = (State::Failed, "Dihentikan".into());
        }
        self.busy = false;
        self.moving = true;
        self.open = false;
        let turn = self.rows.iter().rposition(|r| matches!(r.item, Item::You(_))).map_or(0, |i| i + 1);
        // The last steps of the turn say how long all of it took.
        if let (Some(began), Some(row)) = (self.began.take(), self.rows[turn..].iter().rposition(|r| matches!(r.item, Item::Steps(_)))) {
            self.took.push((turn + row, now_ms().saturating_sub(began) / 1000));
        }
        if let Some(complaint) = note {
            self.add(Item::Note(text.into(), complaint));
            // Not sent on after that: back to where they were written.
            if !self.waiting.is_empty() {
                let (mut words, mut files) = (Vec::new(), Vec::new());
                for m in std::mem::take(&mut self.waiting) {
                    words.push(m.words);
                    files.extend(m.files);
                }
                words.push(self.text.text().to_string());
                words.retain(|w| !w.trim().is_empty());
                files.append(&mut self.files);
                self.text.set(&words.join("\n"));
                self.files = files;
            }
        } else {
            // Its last words are the answer: they are there already.
            if !self.rows[turn..].iter().any(|r| matches!(&r.item, Item::Said(s) if s.trim() == text)) {
                self.add(Item::Said(text.into()));
            }
        }
        if self.waiting.is_empty() {
            self.popups.push(PopupKind::Agent { ok: note.is_none(), detail: first_line(&markdown::read(text).text).into() });
        }
    }

    /// Takes in what the agent says; whether it must be drawn again.
    fn told(&mut self, update: &Update) -> bool {
        match update {
            Update::Session(id) => {
                let was = self.session.replace(id.clone());
                // Another program has it open by now, and this is a copy.
                let new = was.is_some_and(|w| w != *id) && !std::mem::take(&mut self.copy);
                if new {
                    self.add(Item::Note("Percakapannya lagi kebuka di tempat lain, jadi ini lanjut di salinannya.".into(), false));
                }
                new
            }
            Update::Done { text, failed } => {
                let text = if text.is_empty() { "Selesai tanpa jawaban." } else { text };
                self.finish(text, failed.then_some(true));
                true
            }
            Update::NoAuto => {
                self.open = false;
                self.add(Item::Note("Mode Auto nggak jalan di sini, jadi perintahnya ditolak. Ganti modenya lewat tombol +.".into(), true));
                true
            }
            Update::Begins => {
                self.open = false;
                // Something it left running may have woken it up again.
                !std::mem::replace(&mut self.busy, true)
            }
            Update::Writes(words) => {
                let first = !self.open;
                if first {
                    self.add(Item::Said(String::new()));
                    self.reveal = Some(self.rows.len() - 1);
                    self.shown_chars = 0.0;
                    self.open = true;
                }
                if let Some(Row { item: Item::Said(s), .. }) = self.rows.last_mut() {
                    s.push_str(words);
                }
                // The next frame shows the rest, and the closed island says no more.
                first || !animations_on()
            }
            Update::Step(s) => {
                self.busy = true;
                self.open = false;
                // The team tells of its tasks itself.
                if s.verb == team::TOOL {
                    return true;
                }
                let n = self.steps.len();
                // Those that follow each other are told together.
                match self.rows.last_mut() {
                    Some(Row { item: Item::Steps(all), .. }) => all.push(n),
                    _ => self.add(Item::Steps(vec![n])),
                }
                stream::apply(&mut self.steps, update.clone())
            }
            Update::Outcome { .. } => stream::apply(&mut self.steps, update.clone()),
        }
    }

    fn hear(&mut self, news: &News) -> bool {
        let ours = |run: &u64| self.run.as_ref().is_some_and(|r| r.id == *run);
        match news {
            News::Said { run, update } if ours(run) => self.told(update),
            News::Crew { run, call, what } if ours(run) => self.crew(*call, what),
            News::Asks { run, asked } if ours(run) => self.asked(asked),
            News::Unasked { run, id } if ours(run) => self.unasked(*id),
            News::Ended { run, why } if ours(run) => {
                self.run = None;
                self.desk = None;
                let was = self.busy;
                if was {
                    let none = format!("{} berhenti tanpa jawaban.", self.engine.program());
                    self.finish(if why.is_empty() { &none } else { why }, Some(true));
                }
                was
            }
            News::Folder(dir) => {
                self.kept.use_folder(dir.clone());
                self.keep();
                self.pop = None;
                true
            }
            _ => false,
        }
    }

    /// Antigravity has said what it offers.
    fn offered(&mut self, models: &Result<Vec<Model>, String>, left: Option<&str>) {
        // The rows move when there are more or fewer: the same one stays open.
        let name = |all: &[Line], i: Option<usize>| match i.and_then(|i| all.get(i)) {
            Some(Line::Model { name, .. }) => Some(name.clone()),
            Some(Line::Team { .. }) => Some(String::new()),
            _ => None,
        };
        let was = name(&self.models(), self.side);
        self.offer = match models {
            Ok(all) if !all.is_empty() => {
                self.kept.offered = all.clone();
                self.keep();
                left.map_or(String::new(), |l| format!("Sisa kuota Gemini {l}"))
            }
            Ok(_) => "Akun ini nggak punya model".into(),
            Err(why) => why.clone(),
        };
        let now = self.models();
        self.side = was.and_then(|w| (0..now.len()).find(|i| name(&now, Some(*i)).as_ref() == Some(&w)));
    }

    /// Whether step `i` shows its lines: the newest does by itself.
    fn is_open(&self, i: usize) -> bool {
        let by_itself = self.busy && i + 1 == self.steps.len();
        by_itself != self.turned.contains(&i) && !self.steps[i].diff.lines.is_empty()
    }

    /// The lines of step `i` on show.
    fn shown(&self, i: usize) -> &[stream::Line] {
        let lines = &self.steps[i].diff.lines;
        if !self.is_open(i) {
            return &[];
        }
        // Only a glance while it goes on; opened by hand, all of it.
        let whole = self.turned.contains(&i) || lines.len() <= PEEK;
        match self.steps[i].kind {
            _ if whole => lines,
            Kind::Command => &lines[lines.len() - PEEK..],
            _ => &lines[..PEEK],
        }
    }

    /// The step of row `row` that is under way: the last of the newest row.
    fn under_way(&self, row: usize) -> Option<usize> {
        match &self.rows[row].item {
            Item::Steps(all) if self.busy && row + 1 == self.rows.len() => all.last().copied(),
            _ => None,
        }
    }

    /// Those of row `row` that are finished.
    fn finished(&self, row: usize) -> &[usize] {
        match &self.rows[row].item {
            Item::Steps(all) => &all[..all.len() - usize::from(self.under_way(row).is_some())],
            _ => &[],
        }
    }

    /// How tall step `i` is in a row of finished ones.
    fn line_h(&self, i: usize) -> f32 {
        let n = self.shown(i).len();
        STEP_H + if n == 0 { 0.0 } else { n as f32 * CODE_H + 6.0 }
    }

    fn steps_h(&self, row: usize) -> f32 {
        let done = self.finished(row);
        let head = if done.is_empty() { 0.0 } else { HEAD_H + if self.unfolded.contains(&row) { done.iter().map(|i| self.line_h(*i)).sum::<f32>() + 4.0 } else { 0.0 } };
        let card = self.under_way(row).map_or(0.0, |i| CARD_H + self.shown(i).len() as f32 * CODE_H + if self.shown(i).is_empty() { 0.0 } else { 7.0 });
        head + card + if head > 0.0 && card > 0.0 { 5.0 } else { 0.0 } + APART
    }

    /// Bounds the scroll and tells the island's scrollbar.
    fn scrolls(&mut self, view: RectF, all: f32) {
        self.most = (all - view.h).max(0.0);
        let at = self.scroll.clamp(0.0, self.most);
        self.scroll = if self.follow { eased(at, self.most, self.dt) } else { at };
        crate::ui::scroll::report(view, self.scroll, all, false, WHEEL_STEP);
    }

    /// How tall the box for what is being written is now, for words `w` wide.
    fn grow(&mut self, p: &Painter, w: f32, size: f32, most: f32) -> f32 {
        let st = TextStyle { size, ..TextStyle::default() };
        let tall = |s: &str| p.lines(s, w, &st).map_or(size * 1.4, |l| measure(&l).1);
        let line = tall("x");
        let to = tall(self.text.text()).clamp(line, line * most);
        self.grown = eased(self.grown, to, self.dt);
        self.moving |= self.grown != to;
        self.grown
    }

    /// How tall the row of what goes along is now.
    fn tray(&mut self) -> f32 {
        let to = if self.files.is_empty() { 0.0 } else { TRAY_H };
        self.tray = eased(self.tray, to, self.dt);
        self.moving |= self.tray != to;
        self.tray
    }

    /// The box itself, lit while it has the keyboard, with the files that go
    /// along and the words in it.
    fn draw_box(&mut self, p: &mut Painter, b: RectF, words: RectF, hint: &str, size: f32, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let on = self.text.keys.active();
        p.round_rect(b, RADIUS, faint(theme.text, 0x1A));
        p.round_rect_stroke(b, RADIUS, 1.0, if on { faint(CLAY, 0xC0) } else { faint(theme.text, 0x1C) });
        self.boxed = b;
        self.typed = words;
        self.text.draw(p, words, hint, size);
        // The box drops its hint with the first click; here it stays until there is a word.
        if on && self.text.text().is_empty() {
            p.text(hint, RectF { x: words.x + 2.0, w: words.w - 2.0, h: size * 1.4, ..words }, &TextStyle { size, color: theme.subtext, ..TextStyle::default() });
        }
        if self.tray <= 0.0 || self.files.is_empty() {
            return;
        }
        let view = RectF { x: b.x + 12.0, y: b.y + 6.0, w: b.w - 24.0, h: self.tray + 4.0 };
        let mut aways = Vec::new();
        p.push_clip(view);
        aways.append(&mut draw_tiles(p, &self.files, RectF { y: view.y + OVER, h: TILE_H, ..view }, false));
        p.pop_clip();
        hits.extend(aways.into_iter().filter_map(|(n, at)| seen(at, view).map(|s| hit(s, AgentAction::Detach(n)))));
    }

    fn draw_write(&mut self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let words_h = self.grow(p, r.w - 32.0, TEXT, if self.files.is_empty() { TASK_LINES } else { FILED_LINES });
        let tray = self.tray();
        let h = 12.0 + tray + words_h + 8.0 + TOOL + 8.0;
        let b = RectF { y: r.y + r.h - h, h, ..r };
        self.draw_greeting(p, RectF { h: r.h - h, ..r }, hits);
        self.draw_box(p, b, RectF { x: b.x + 16.0, y: b.y + 12.0 + tray, w: b.w - 32.0, h: words_h }, "Tulis tugas, atau tempel gambar…", TEXT, hits);

        let low = RectF { x: b.x + 8.0, y: b.y + b.h - TOOL - 8.0, w: TOOL, h: TOOL };
        quiet(p, low, GLYPH_ADD, AgentAction::Open(Pop::Menu), hits);
        let st = TextStyle { size: 13.0, weight: 500, color: faint(theme.text, 0xE0), ..TextStyle::default() };
        let (name, effort) = if self.kept.together { ("Orchestrator".into(), String::new()) } else { models::named(&self.picked(), &self.kept.offered) };
        let mut faces = if self.kept.together { self.faces() } else { Vec::new() };
        let mode = &MODES[self.mode()];
        let mode_w = match mode.id {
            USUAL => 0.0,
            // Only its sign where there is little room.
            _ if self.stands => TOOL,
            _ => p.text_width(mode.name, &TextStyle { size: 12.5, weight: 600, ..TextStyle::default() }).ceil() + 43.0,
        };
        // Its word too, where nothing else needs the room.
        let old = "Percakapan";
        let old_st = TextStyle { size: 12.5, weight: 600, color: faint(theme.text, 0xE0), ..TextStyle::default() };
        let old_w = if self.stands || mode_w > 0.0 { TOOL } else { p.text_width(old, &old_st).ceil() + 45.0 };
        let room = b.w - 2.0 * (TOOL + 8.0) - 10.0 - mode_w - old_w;
        if self.stands && mode_w > 0.0 {
            faces.clear();
        }
        // Room for the sign of a team before the words, and its faces after them.
        let sign = if self.kept.together { 23.0 } else { 0.0 };
        let crowd = if faces.is_empty() { 0.0 } else { faces.len() as f32 * 13.0 + 12.0 };
        let (w, e) = ((p.text_width(&name, &st).ceil() + 1.0).min(170.0), if effort.is_empty() { crowd } else { p.text_width(&effort, &st).ceil() + 7.0 });
        let (w, e) = if sign + w + e + 34.0 > room { (w.min(room - sign - 34.0), 0.0) } else { (w, e) };
        if e == 0.0 {
            faces.clear();
        }
        let model = RectF { x: low.x + TOOL + 2.0, w: sign + w + e + 34.0, ..low };
        p.light_as(model, TOOL / 2.0);
        if sign > 0.0 {
            p.icon(GLYPH_TEAM, RectF { x: model.x + 10.0, w: 16.0, ..model }, 14.0, CLAY);
        }
        if !faces.is_empty() {
            let ground = raised(&theme);
            draw_faces(p, model.x + sign + w + 18.0, model.y + 7.0, 18.0, &faces, ground);
        }
        p.text(&name, RectF { x: model.x + 10.0 + sign, w, ..model }, &st);
        p.text(&effort, RectF { x: model.x + 16.0 + w, w: e, ..model }, &TextStyle { weight: 400, color: theme.subtext, ..st });
        p.icon(GLYPH_DOWN, RectF { x: model.x + sign + w + e + 14.0, w: 12.0, ..model }, 8.0, theme.subtext);
        hits.push(hit(model, AgentAction::Open(Pop::Model)));
        if mode_w > 0.0 {
            // Not the usual way, so it is said.
            let st = TextStyle { size: 12.5, weight: 600, color: CLAY, ..TextStyle::default() };
            let w = mode_w - 42.0;
            let pill = RectF { x: model.x + model.w + 4.0, y: low.y + 2.0, w: mode_w, h: 28.0 };
            p.round_rect(pill, 14.0, faint(CLAY, 0x30));
            let glyph = match mode.id {
                "ask" => GLYPH_ASK,
                "auto" => GLYPH_MODEL,
                _ => GLYPH_PLAN,
            };
            p.icon(glyph, if self.stands { pill } else { RectF { x: pill.x + 11.0, w: 14.0, ..pill } }, 12.0, CLAY);
            p.text(if self.stands { "" } else { mode.name }, RectF { x: pill.x + 30.0, w: w.max(0.0), ..pill }, &st);
            hits.push(hit(pill, AgentAction::Mode));
        }
        let send = RectF { x: b.x + b.w - TOOL - 8.0, ..low };
        let past = RectF { x: send.x - old_w - 4.0, w: old_w, ..low };
        p.light_as(past, TOOL / 2.0);
        p.icon(GLYPH_TALKS, RectF { x: past.x + if old_w > TOOL { 10.0 } else { 8.0 }, w: 16.0, ..past }, 14.0, faint(theme.text, 0xD0));
        if old_w > TOOL {
            p.text(old, RectF { x: past.x + 33.0, w: old_w - 44.0, ..past }, &old_st);
        }
        hits.push(hit(past, AgentAction::Talks));
        self.draw_send(p, send, hits);
    }

    /// In the room above the box, as long as there is some: what to do, and in
    /// which folder.
    fn draw_greeting(&mut self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        const LINE: f32 = 28.0;
        const LOGO: f32 = 26.0;
        if r.h < LINE + 6.0 {
            return;
        }
        let theme = p.theme.clone();
        let logo = r.h >= LOGO + LINE + 17.0;
        let lines = if self.stands { 2.0 } else { 1.0 };
        let all = lines * LINE + if logo { LOGO + 9.0 } else { 0.0 };
        let mut y = r.y + ((r.h - all) / 2.0).floor();
        if logo {
            self.brands.draw(p, self.picked().engine.brand(), RectF { x: r.x + ((r.w - LOGO) / 2.0).round(), y, w: LOGO, h: LOGO });
            y += LOGO + 9.0;
        }
        let st = TextStyle { size: 20.0, weight: 600, color: theme.text, ..TextStyle::default() };
        let folder = self.kept.folders.first().map_or("folder mana".to_string(), |f| folder_name(f));
        let (ask, end) = ("Mau ngerjain apa di", "?");
        let wide = |p: &Painter, s: &str| p.text_width(s, &st).ceil() + 1.0;
        let (a, f, e) = (wide(p, ask), wide(p, &folder).min(190.0), wide(p, end));
        let mut x = r.x + ((r.w - (a + 6.0 + f + 18.0 + e)) / 2.0).round();
        let mut line = RectF { x, y, w: a, h: LINE };
        if self.stands {
            // The folder below the question.
            p.text("Mau ngerjain apa", RectF { x: r.x, w: r.w, ..line }, &TextStyle { align: Align::Center, ..st });
            line.y += LINE;
            let di = wide(p, "di");
            x = r.x + ((r.w - (di + 6.0 + f + 18.0 + e)) / 2.0).round();
            p.text("di", RectF { x, w: di, ..line }, &st);
            x += di + 6.0;
        } else {
            p.text(ask, line, &st);
            x += a + 6.0;
        }
        let name = RectF { x: x - 6.0, w: f + 24.0, ..line };
        p.light_as(name, 9.0);
        p.text(&folder, RectF { x, w: f, ..line }, &TextStyle { color: CLAY, ..st });
        p.icon(GLYPH_DOWN, RectF { x: x + f + 3.0, y: line.y + 2.0, w: 12.0, h: LINE }, 9.0, CLAY);
        hits.push(hit(name, AgentAction::Open(Pop::Folder)));
        p.text(end, RectF { x: x + f + 18.0, w: e, ..line }, &st);
    }

    fn draw_send(&self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let ready = self.has_input();
        if self.busy && !ready {
            p.round_rect(r, r.h / 2.0, WHITE);
            p.round_rect(r.inset(11.0), 2.5, INK);
            return hits.push(hit(r, AgentAction::Stop));
        }
        p.round_rect(r, r.h / 2.0, if ready { WHITE } else { faint(theme.text, 0x24) });
        p.icon(GLYPH_SEND, r, 14.0, if ready { INK } else { theme.subtext });
        hits.push(hit(r, AgentAction::Send));
    }

    /// The rows of a list: name, a word about it, whether it is the one in use.
    fn choices(&self, what: Pop) -> Vec<(String, String, bool)> {
        match what {
            Pop::Menu | Pop::Model => Vec::new(),
            Pop::Folder => {
                let known = self.kept.folders.iter().enumerate().map(|(i, f)| (folder_name(f), f.display().to_string(), i == 0));
                known.chain([("Pilih folder lain…".to_string(), String::new(), false)]).collect()
            }
        }
    }

    /// The menu of the "+": an icon, what it is, how it stands, what it does.
    fn menu(&self) -> [(char, &'static str, String, AgentAction); 4] {
        let folder = self.kept.folders.first().map_or("belum ada".to_string(), |f| folder_name(f));
        // A conversation stays in its folder; there the model is worth a row.
        let second = match self.page {
            Page::Write => (GLYPH_FOLDER, "Folder kerja", folder, AgentAction::Open(Pop::Folder)),
            _ => (GLYPH_MODEL, "Model", if self.kept.together { "Orchestrator".into() } else { models::named(&self.picked(), &self.kept.offered).0 }, AgentAction::Open(Pop::Model)),
        };
        [
            (GLYPH_PHOTO, "Foto atau file", "Ctrl+V".into(), AgentAction::Attach),
            second,
            (GLYPH_PEN, "Mode", MODES[self.mode()].name.into(), AgentAction::Mode),
            (GLYPH_CODE, "Buka di VS Code", String::new(), AgentAction::Editor),
        ]
    }

    /// The team, as it is shown in little room.
    fn faces(&self) -> Vec<(String, Rgba)> {
        self.kept.team.members.iter().enumerate().map(|(i, m)| (m.letter(), COLORS[i % COLORS.len()])).collect()
    }

    /// What is open above the box; it covers what it lies over.
    fn draw_pop(&mut self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let Some(what) = self.pop else { return };
        self.popped = eased(self.popped, 100.0, self.dt);
        self.moving |= self.popped != 100.0;
        if what == Pop::Model {
            return self.draw_models(p, r, hits);
        }
        let choices = self.choices(what);
        let n = if what == Pop::Menu { 4 } else { choices.len() };
        let h = n.min(ROWS_SEEN) as f32 * ROW_H + 10.0;
        let bottom = r.y + r.h - TOOL - 12.0;
        let at = match what {
            Pop::Menu => RectF { x: r.x, y: bottom - h, w: MENU_W, h },
            Pop::Model | Pop::Folder => {
                let w = r.w.min(340.0);
                RectF { x: r.x + ((r.w - w) / 2.0).round(), y: r.y + ((r.h - h) / 2.0).floor(), w, h }
            }
        };
        self.pop_at = at;
        hits.push(hit(at, AgentAction::Nothing));
        let list = RectF { x: at.x + 5.0, y: at.y + 5.0, w: at.w - 10.0, h: h - 10.0 };
        self.pop_scroll = self.pop_scroll.clamp(0.0, n as f32 * ROW_H - list.h);
        let row = |i: usize| RectF { y: list.y + i as f32 * ROW_H - self.pop_scroll, h: ROW_H, ..list };
        let theme = p.theme.clone();
        let (out, menu) = (self.popped / 100.0, self.menu());
        let shift = ((1.0 - out) * 8.0).round();
        p.faded(RectF { x: at.x - 12.0, y: at.y - 12.0, w: at.w + 24.0, h: at.h + 32.0 }, out, |p| {
            draw_card(p, RectF { y: at.y + shift, ..at });
            p.push_clip(RectF { y: list.y + shift, ..list });
            let name = TextStyle { size: 13.5, color: theme.text, ..TextStyle::default() };
            for i in 0..n {
                let line = RectF { y: row(i).y + shift, ..row(i) };
                p.light_as(row(i), 10.0);
                if what == Pop::Menu {
                    let (glyph, words, value, does) = &menu[i];
                    if self.modes && *does == AgentAction::Mode {
                        p.round_rect(line, 10.0, faint(theme.text, 0x1C));
                    }
                    p.icon(*glyph, RectF { x: line.x + 10.0, w: 18.0, ..line }, 15.0, faint(theme.text, 0xC8));
                    p.text(words, RectF { x: line.x + 39.0, w: 120.0, ..line }, &name);
                    p.text(value, RectF { x: line.x + 140.0, w: line.w - 151.0, ..line }, &TextStyle { size: 13.0, color: theme.subtext, align: Align::Right, ..name });
                    continue;
                }
                let (words, about, on) = &choices[i];
                let st = TextStyle { weight: 600, ..name };
                let w = (p.text_width(words, &st).ceil() + 1.0).min(150.0);
                p.text(words, RectF { x: line.x + 11.0, w, ..line }, &st);
                p.text(about, RectF { x: line.x + 19.0 + w, w: line.w - w - 52.0, ..line }, &TextStyle { size: 12.5, color: theme.subtext, ..name });
                if *on {
                    p.icon(GLYPH_CHECK, RectF { x: line.x + line.w - 27.0, w: 18.0, ..line }, 13.0, CLAY);
                }
            }
            p.pop_clip();
        });
        for i in 0..n {
            let a = if what == Pop::Menu { menu[i].3.clone() } else { AgentAction::Take(i) };
            hits.extend(seen(row(i), list).map(|s| hit(s, a)));
        }
        if what == Pop::Menu && self.modes {
            self.draw_modes(p, r, hits);
        }
    }

    /// The models, and beside them how hard the picked one may think.
    fn draw_models(&mut self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let lines = self.models();
        let now = self.picked();
        let all: f32 = lines.iter().map(line_h).sum();
        let bottom = r.y + r.h - TOOL - 12.0;
        let h = (all + 10.0).min(if self.stands { 0.5 * r.h } else { MODELS_H });
        let at = RectF { x: r.x, y: bottom - h, w: MODELS_W.min(r.w), h };
        let list = RectF { x: at.x + 5.0, y: at.y + 5.0, w: at.w - 10.0, h: h - 10.0 };
        self.pop_scroll = self.pop_scroll.clamp(0.0, (all - list.h).max(0.0));
        let (faces, leads) = (self.faces(), matches!(self.side.and_then(|i| lines.get(i)), Some(Line::Team { .. })));
        let together = self.kept.together && !matches!(self.page, Page::Member(_));
        let levels: &[Level] = match self.side.and_then(|i| lines.get(i)) {
            Some(Line::Team { levels, .. }) => levels,
            Some(Line::Model { levels, .. }) if levels.len() > 1 => levels,
            _ => &[],
        };
        let side_h = levels.len() as f32 * MODEL_H + 10.0 + if leads { 42.0 } else { 0.0 };
        let side = match levels {
            [] => RectF::default(),
            // Beside the list, or above it.
            _ if self.stands => RectF { x: r.x, y: at.y - side_h - 6.0, w: LEVELS_W, h: side_h },
            _ => RectF { x: at.x + at.w + 6.0, y: bottom - side_h, w: LEVELS_W.min(r.w - at.w - 6.0), h: side_h },
        };
        (self.pop_at, self.side_at) = (at, side);
        let theme = p.theme.clone();
        let out = self.popped / 100.0;
        let shift = ((1.0 - out) * 8.0).round();
        let mut found = vec![hit(at, AgentAction::Nothing)];
        let top = if self.stands && side.h > 0.0 { side.y } else { at.y };
        p.faded(RectF { x: at.x - 12.0, y: top - 12.0, w: MODELS_W + LEVELS_W + 30.0, h: at.y + h - top + 32.0 }, out, |p| {
            draw_card(p, RectF { y: at.y + shift, ..at });
            let view = RectF { y: list.y + shift, ..list };
            p.push_clip(view);
            let name = TextStyle { size: 13.5, weight: 500, color: theme.text, ..TextStyle::default() };
            let mut y = view.y - self.pop_scroll;
            for (i, line) in lines.iter().enumerate() {
                let row = RectF { y, h: line_h(line), ..view };
                y += row.h;
                match line {
                    Line::Title(t) => p.text(t, RectF { x: row.x + 9.0, y: row.y + 3.0, w: row.w - 18.0, ..row }, &TextStyle { size: 11.5, weight: 600, color: theme.subtext, ..name }),
                    Line::Note(t) => p.text(t, RectF { x: row.x + 9.0, w: row.w - 18.0, ..row }, &TextStyle { size: 12.0, weight: 400, color: theme.subtext, ..name }),
                    Line::Team { about, .. } => {
                        if self.side == Some(i) {
                            p.round_rect(row, 9.0, faint(theme.text, 0x1C));
                        } else {
                            p.light_as(row, 9.0);
                        }
                        p.icon(GLYPH_TEAM, RectF { x: row.x + 9.0, w: 16.0, ..row }, 14.0, CLAY);
                        let w = p.text_width("Orchestrator", &name).ceil() + 1.0;
                        p.text("Orchestrator", RectF { x: row.x + 33.0, w, ..row }, &name);
                        p.text(about, RectF { x: row.x + 41.0 + w, w: row.w - w - 68.0, ..row }, &TextStyle { size: 13.0, weight: 400, color: theme.subtext, ..name });
                        let (glyph, size, c) = if together { (GLYPH_CHECK, 12.0, CLAY) } else { (GLYPH_RIGHT, 8.0, theme.subtext) };
                        p.icon(glyph, RectF { x: row.x + row.w - 25.0, w: 18.0, ..row }, size, c);
                        found.extend(seen(RectF { y: row.y - shift, ..row }, list).map(|s| hit(s, AgentAction::Take(i))));
                    }
                    Line::Model { name: words, levels } => {
                        let on = levels.iter().find(|l| l.pick == now && !together);
                        if self.side == Some(i) && levels.len() > 1 {
                            p.round_rect(row, 9.0, faint(theme.text, 0x1C));
                        } else {
                            p.light_as(row, 9.0);
                        }
                        let w = p.text_width(words, &name).ceil() + 1.0;
                        p.text(words, RectF { x: row.x + 9.0, w, ..row }, &name);
                        let about = on.map_or("", |l| &l.name);
                        let about = if levels.len() == 1 { levels[0].about } else { about };
                        p.text(about, RectF { x: row.x + 17.0 + w, w: (row.w - w - 44.0).max(0.0), ..row }, &TextStyle { size: 13.0, weight: 400, color: theme.subtext, ..name });
                        let end = RectF { x: row.x + row.w - 25.0, w: 18.0, ..row };
                        if on.is_some() {
                            p.icon(GLYPH_CHECK, end, 12.0, CLAY);
                        } else if levels.len() > 1 {
                            p.icon(GLYPH_RIGHT, end, 8.0, theme.subtext);
                        }
                        found.extend(seen(RectF { y: row.y - shift, ..row }, list).map(|s| hit(s, AgentAction::Take(i))));
                    }
                }
            }
            p.pop_clip();
            if levels.is_empty() {
                return;
            }
            draw_card(p, RectF { y: side.y + shift, ..side });
            found.push(hit(side, AgentAction::Nothing));
            for (i, l) in levels.iter().enumerate() {
                let row = RectF { x: side.x + 5.0, y: side.y + 5.0 + shift + i as f32 * MODEL_H, w: side.w - 10.0, h: MODEL_H };
                p.light_as(row, 9.0);
                let w = p.text_width(&l.name, &name).ceil() + 1.0;
                p.text(&l.name, RectF { x: row.x + 9.0, w, ..row }, &name);
                p.text(l.about, RectF { x: row.x + 17.0 + w, w: row.w - w - if l.pick == now { 42.0 } else { 24.0 }, ..row }, &TextStyle { size: 13.0, weight: 400, color: theme.subtext, ..name });
                if l.pick == now && leads == together {
                    p.icon(GLYPH_CHECK, RectF { x: row.x + row.w - 25.0, w: 18.0, ..row }, 12.0, CLAY);
                }
                found.push(hit(RectF { y: row.y - shift, ..row }, AgentAction::Level(i)));
            }
            if leads {
                let row = RectF { x: side.x + 5.0, y: side.y + side.h - 37.0 + shift, w: side.w - 10.0, h: 32.0 };
                p.round_rect(RectF { x: row.x + 9.0, y: row.y - 5.0, w: row.w - 18.0, h: 1.0 }, 0.0, faint(theme.text, 0x24));
                p.light_as(row, 9.0);
                let w = draw_faces(p, row.x + 9.0, row.y + 7.0, 18.0, &faces, raised(&theme));
                p.text("Atur sub-agent", RectF { x: row.x + 15.0 + w, w: row.w - w - 34.0, ..row }, &TextStyle { weight: 600, ..name });
                p.icon(GLYPH_RIGHT, RectF { x: row.x + row.w - 25.0, w: 18.0, ..row }, 8.0, theme.subtext);
                found.push(hit(RectF { y: row.y - shift, ..row }, AgentAction::Team));
            }
        });
        hits.append(&mut found);
    }

    /// The words of row `i` that are out by now.
    fn words(&self, i: usize) -> String {
        match &self.rows[i].item {
            Item::Said(s) if self.reveal == Some(i) => s.chars().take(self.shown_chars as usize).collect::<String>().trim_end().into(),
            Item::Said(s) | Item::Note(s, _) => s.trim_end().into(),
            Item::You(_) | Item::Steps(_) | Item::Crew(_) => String::new(),
        }
    }

    /// How tall row `i` has to be, `w` wide.
    fn needs(&mut self, p: &Painter, i: usize, w: f32) -> f32 {
        if matches!(self.rows[i].item, Item::Steps(_)) {
            return self.steps_h(i);
        }
        if let Item::Crew(all) = &self.rows[i].item {
            return self.crew_h(all.len());
        }
        let chars = if self.reveal == Some(i) { self.shown_chars as usize } else { usize::MAX };
        if let Some((_, _, h)) = self.rows[i].needs.filter(|n| n.0 == chars && n.1 == w) {
            return h;
        }
        let h = match &self.rows[i].item {
            Item::You(m) => Bubble::new(p, m, w).h(),
            _ => match self.words(i) {
                s if s.is_empty() => 0.0,
                s => markdown::lay(p, &s, w - 12.0, SAID).map_or(0.0, |l| measure(&l.lines).1 + APART),
            },
        };
        self.rows[i].needs = Some((chars, w, h));
        h
    }

    fn draw_chat(&mut self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let asks = !self.asks.is_empty();
        let (bar_h, words_h) = if asks {
            self.ask_h(p, r)
        } else {
            let words_h = self.grow(p, r.w - if self.stands { 32.0 } else { BEFORE + AFTER }, SAID, REPLY_LINES);
            (if self.stands { words_h + TOOL + 27.0 } else { (words_h + 24.0).max(TOOL + 12.0) } + self.tray(), words_h)
        };
        let view = RectF { h: (r.h - bar_h - GAP).max(0.0), ..r };
        let mut moving = self.moving;
        if let Some(Item::Said(s)) = self.reveal.and_then(|i| self.rows.get(i)).map(|row| &row.item) {
            let all = s.chars().count();
            self.shown_chars = revealed(self.shown_chars, all, self.dt);
            moving |= self.shown_chars < all as f32;
        }
        for i in 0..self.rows.len() {
            let to = self.needs(p, i, view.w);
            self.rows[i].h = eased(self.rows[i].h, to, self.dt);
            moving |= self.rows[i].h != to;
        }
        // Not beside a step that runs or words that come: those tell it as well.
        let steps = matches!(self.rows.last(), Some(Row { item: Item::Steps(_), .. })) && self.steps.last().is_some_and(|s| s.state == State::Running);
        let crew = self.works.iter().any(|w| w.state == State::Running);
        let dots = if self.busy && !self.open && !steps && !crew { DOTS_H } else { 0.0 };
        self.tail = eased(self.tail, dots, self.dt);
        // Out of the panel while it is drawn; back at the end.
        let queue = std::mem::take(&mut self.waiting);
        let waiting: Vec<Bubble> = queue.iter().map(|m| Bubble::new(p, m, view.w)).collect();
        let all = self.rows.iter().map(|row| row.h).sum::<f32>() + self.tail + waiting.iter().map(Bubble::h).sum::<f32>();
        self.scrolls(view, all);
        self.moving = moving || self.tail != dots || (self.follow && self.scroll != self.most);

        let mut brands = std::mem::take(&mut self.brands);
        let mut rows = |p: &mut Painter| {
            let mut y = view.y - self.scroll;
            for i in 0..self.rows.len() {
                let h = self.rows[i].h;
                let row = RectF { y, h, ..view };
                y += h;
                if h <= 0.0 || row.y + h <= view.y || row.y >= view.y + view.h {
                    continue;
                }
                // A new one opens up, instead of pushing the others away at once.
                p.push_clip(row);
                match &self.rows[i].item {
                    Item::You(m) => Bubble::new(p, m, view.w).draw(p, row, false),
                    Item::Steps(_) => self.draw_steps(p, row, view, i, hits),
                    Item::Crew(all) => self.draw_crew(p, row, all),
                    item => {
                        let c = match item {
                            Item::Note(_, true) => ORANGE,
                            Item::Note(..) => theme.subtext,
                            _ => theme.text,
                        };
                        if let Some(laid) = markdown::lay(p, &self.words(i), view.w - 12.0, SAID) {
                            laid.draw(p, row.x + 6.0, row.y, view.w - 12.0, c);
                        }
                    }
                }
                p.pop_clip();
            }
            if self.tail > 0.0 {
                p.push_clip(RectF { y, h: self.tail, ..view });
                let turns = if animations_on() { (now_ms() % 2400) as f32 / 2400.0 } else { 0.0 };
                let logo = RectF { x: view.x + 6.0, y: y + 3.0, w: 16.0, h: 16.0 };
                p.turned(logo.x + 8.0, logo.y + 8.0, turns, |p| brands.draw(p, self.engine.brand(), logo));
                p.text(self.vibe(), RectF { x: view.x + 31.0, y, w: view.w - 40.0, h: 22.0 }, &TextStyle { size: 13.0, color: theme.subtext, ..TextStyle::default() });
                p.pop_clip();
            }
            y += self.tail;
            for b in &waiting {
                b.draw(p, RectF { y, h: b.h(), ..view }, true);
                y += b.h();
            }
        };
        p.push_clip(view);
        if self.scroll > 0.5 { p.fading_top(view, FADE_H, rows) } else { rows(p) }
        p.pop_clip();
        drop(waiting);
        self.brands = brands;
        self.waiting = queue;
        let low = RectF { y: r.y + r.h - bar_h, h: bar_h, ..r };
        if asks { self.draw_ask(p, low, words_h, hits) } else { self.draw_bar(p, low, words_h, hits) }
    }

    /// A row of steps: the finished ones in a few words, or one by one when
    /// asked, and the one under way on a card.
    fn draw_steps(&self, p: &mut Painter, row: RectF, view: RectF, i: usize, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let done = self.finished(i);
        let mut y = row.y;
        if !done.is_empty() {
            let open = self.unfolded.contains(&i);
            let (mut words, wrong) = summary(&done.iter().map(|s| &self.steps[*s]).collect::<Vec<_>>());
            if let Some((_, secs)) = self.took.iter().find(|t| t.0 == i) {
                words = format!("{words}, {}", if *secs < 60 { format!("{} detik", (*secs).max(1)) } else { format!("{} menit", secs / 60) });
            }
            let head = RectF { x: row.x + 4.0, y, h: HEAD_H, ..row };
            let (glyph, tint) = if wrong.is_empty() { (GLYPH_CHECK, GREEN) } else { (GLYPH_WARN, ORANGE) };
            p.icon(glyph, RectF { w: 16.0, ..head }, 12.0, tint);
            let st = TextStyle { size: 13.0, color: theme.subtext, ..TextStyle::default() };
            let mut x = head.x + 23.0;
            // What went wrong is not what gets cut short.
            let kept = if wrong.is_empty() { 0.0 } else { p.text_width(&wrong, &st).ceil() + 9.0 };
            for (s, c, after) in [(&words, theme.subtext, kept), (&wrong, ORANGE, 0.0)].into_iter().filter(|s| !s.0.is_empty()) {
                let w = (p.text_width(s, &st).ceil() + 1.0).min(row.x + row.w - 24.0 - after - x);
                p.text(s, RectF { x, w, ..head }, &TextStyle { color: c, ..st });
                x += w + 8.0;
            }
            p.icon(if open { GLYPH_DOWN } else { GLYPH_RIGHT }, RectF { x: x - 3.0, w: 14.0, ..head }, 8.0, theme.subtext);
            let all = RectF { w: x + 14.0 - head.x, ..head };
            p.light_as(all, 8.0);
            hits.extend(seen(all, view).map(|v| hit(v, AgentAction::Fold(i))));
            y += HEAD_H;
            if open {
                let list = RectF { x: row.x + 25.0, y: y + 2.0, w: row.w - 31.0, h: 0.0 };
                let tall: f32 = done.iter().map(|s| self.line_h(*s)).sum();
                p.round_rect(RectF { x: row.x + 11.0, y: list.y + 2.0, w: 1.0, h: tall - 4.0 }, 0.0, faint(theme.text, 0x30));
                y += 2.0;
                for s in done {
                    let line = RectF { y, h: STEP_H, ..list };
                    draw_step(p, line, &self.steps[*s]);
                    if !self.steps[*s].diff.lines.is_empty() {
                        hits.extend(seen(line, view).map(|v| hit(v, AgentAction::Step(*s))));
                    }
                    draw_code(p, RectF { y: y + STEP_H, ..list }, self.shown(*s));
                    y += self.line_h(*s);
                }
                y += 2.0;
            }
            y += 5.0;
        }
        let Some(s) = self.under_way(i) else { return };
        let lines = self.shown(s);
        let card = RectF { y, h: CARD_H + lines.len() as f32 * CODE_H + if lines.is_empty() { 0.0 } else { 7.0 }, ..row };
        p.round_rect(card, 12.0, faint(theme.text, 0x12));
        let head = RectF { x: card.x + 11.0, w: card.w - 22.0, h: CARD_H, ..card };
        // It isn't at work yet: it waits for the user.
        let waits = self.asks.iter().any(|a| a.q.step == self.steps[s].id);
        let state = if waits { State::Refused } else { self.steps[s].state };
        draw_step(p, head, &Step { state, ..self.steps[s].clone() });
        if !self.steps[s].diff.lines.is_empty() {
            hits.extend(seen(RectF { h: CARD_H, ..card }, view).map(|v| hit(v, AgentAction::Step(s))));
        }
        draw_code(p, RectF { y: y + CARD_H, ..card }, lines);
    }

    /// Below the chat: the box to write in, and a new chat.
    fn draw_bar(&mut self, p: &mut Painter, r: RectF, words_h: f32, hits: &mut Vec<HitRegion>) {
        let words = if self.stands {
            RectF { x: r.x + 16.0, y: r.y + self.tray + 12.0, w: r.w - 32.0, h: words_h }
        } else {
            RectF { x: r.x + BEFORE, y: r.y + self.tray + ((r.h - self.tray - words_h) / 2.0).floor(), w: r.w - BEFORE - AFTER, h: words_h }
        };
        let hint = if self.busy { "Antrekan pesan lain…".to_string() } else { format!("Balas {}…", self.engine.name()) };
        self.draw_box(p, r, words, &hint, SAID, hits);
        // The buttons stay at the bottom while the box grows.
        let low = RectF { x: r.x + 6.0, y: r.y + r.h - TOOL - 6.0, w: TOOL, h: TOOL };
        let send = RectF { x: r.x + r.w - TOOL - 6.0, ..low };
        quiet(p, low, GLYPH_ADD, AgentAction::Open(Pop::Menu), hits);
        let new = RectF { x: send.x - TOOL - 4.0, ..low };
        p.light_as(new, TOOL / 2.0);
        draw_compose(p, new);
        hits.push(hit(new, AgentAction::New));
        quiet(p, RectF { x: new.x - TOOL, ..low }, GLYPH_TALKS, AgentAction::Talks, hits);
        self.draw_send(p, send, hits);
    }

    fn take(&mut self, i: usize, ctx: &mut Ctx) {
        match self.pop {
            Some(Pop::Model) => {
                match self.models().get(i) {
                    Some(Line::Model { levels, .. }) if levels.len() == 1 => return self.pick(levels[0].pick.clone()),
                    Some(Line::Model { .. } | Line::Team { .. }) => self.side = Some(i),
                    _ => {}
                }
                return;
            }
            Some(Pop::Folder) => match self.kept.folders.get(i).cloned() {
                Some(f) => {
                    self.kept.use_folder(f);
                    self.keep();
                }
                None => run::choose(true, ctx.tx.clone()),
            },
            _ => {}
        }
        self.pop = None;
    }
}

fn line_h(l: &Line) -> f32 {
    if matches!(l, Line::Model { .. } | Line::Team { .. }) { MODEL_H } else { TITLE_H }
}

/// A card that lies over the rest, with a soft shadow made of a few faint boxes
/// one in the other.
fn draw_card(p: &mut Painter, r: RectF) {
    for k in [11.0, 9.0, 7.0, 5.0, 3.5, 2.0, 1.0] {
        p.round_rect(RectF { x: r.x - k, y: r.y - k + 4.0, w: r.w + 2.0 * k, h: r.h + 2.0 * k }, 16.0 + k, Rgba(0, 0, 0, 0x10));
    }
    let theme = p.theme.clone();
    p.round_rect(r, 16.0, raised(&theme));
    p.round_rect_stroke(r, 16.0, 1.0, faint(theme.text, 0x20));
}

fn hit(rect: RectF, a: AgentAction) -> HitRegion {
    HitRegion { rect, action: Action::Agent(a), drag: false }
}

/// The part of `row` that shows in `view`.
fn seen(row: RectF, view: RectF) -> Option<RectF> {
    let top = row.y.max(view.y);
    let h = (row.y + row.h).min(view.y + view.h) - top;
    (h > 0.0).then_some(RectF { y: top, h, ..row })
}

/// A sheet with a pen, for a new chat: Windows' icon font has none that is not
/// also the Notes tab's.
fn draw_compose(p: &mut Painter, r: RectF) {
    let c = faint(p.theme.text, 0xD0);
    let at = |x: f32, y: f32| Vector2 { x: r.x + r.w / 2.0 - 7.5 + x, y: r.y + r.h / 2.0 - 7.5 + y };
    p.stroke(&[at(7.0, 2.0), at(3.0, 2.0), at(2.0, 3.0), at(2.0, 12.0), at(3.0, 13.0), at(12.0, 13.0), at(13.0, 12.0), at(13.0, 8.0)], 1.2, c);
    p.stroke(&[at(6.2, 8.8), at(6.6, 6.8), at(12.2, 1.2), at(13.8, 2.8), at(8.2, 8.4), at(6.2, 8.8)], 1.2, c);
}

/// A round button that is only its icon.
fn quiet(p: &mut Painter, r: RectF, glyph: char, a: AgentAction, hits: &mut Vec<HitRegion>) {
    p.light_as(r, r.h / 2.0);
    p.icon(glyph, r, 15.0, faint(p.theme.text, 0xD0));
    hits.push(hit(r, a));
}

impl Panel for AgentPanel {
    fn id(&self) -> PanelId {
        PanelId::Ai
    }

    fn on_open(&mut self, ctx: &mut Ctx) {
        if self.file.is_none() {
            self.load(data_dir().join("agent.json"));
            // Of conversations from before the app was last closed.
            files::empty(&files_root());
        }
        // What came while it was closed is in its place at once.
        self.moving = false;
        if !self.asks.is_empty() && self.page != Page::Task {
            self.go(Page::Task);
        }
        if self.page == Page::Talks {
            self.look_for_talks(ctx.tx);
        }
    }

    /// The agent goes on working: it is stopped by hand, or with the app.
    fn on_close(&mut self, _ctx: &mut Ctx) {
        self.text.keys.release();
        self.why.release();
        self.find.release();
        self.keep_member();
        self.pop = None;
    }

    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        let now = now_ms();
        let since = self.drawn_at.replace(now).map(|at| now.saturating_sub(at));
        self.dt = match since {
            _ if self.tick_ms().is_none() => None,
            Some(ms) if ms <= PAUSE_MS => Some(ms as f32),
            // Nothing moved for a while, and now something was clicked.
            Some(_) if self.moving => Some(FRAME_MS as f32),
            _ => None,
        };
        self.moving = false;
        self.stands = crate::layout::stands(area);
        match self.page {
            Page::Write => self.draw_write(p, area, hits),
            Page::Task => self.draw_chat(p, area, hits),
            Page::Team => self.draw_team(p, area, hits),
            Page::Member(i) => self.draw_member(p, area, i, hits),
            Page::Talks => self.draw_talks(p, area, hits),
        }
        self.draw_pop(p, area, hits);
    }

    fn on_action(&mut self, a: &Action, ctx: &mut Ctx) -> bool {
        let Action::Agent(a) = a else { return false };
        match a {
            AgentAction::Open(what) => {
                if *what == Pop::Model {
                    self.ask_offer(ctx.tx);
                }
                if *what != Pop::Menu {
                    self.text.keys.release();
                }
                self.open(*what);
            }
            AgentAction::Take(i) => self.take(*i, ctx),
            AgentAction::Level(n) => match self.side.and_then(|i| self.models().into_iter().nth(i)) {
                Some(Line::Model { levels, .. }) => {
                    if let Some(l) = levels.into_iter().nth(*n) {
                        self.pick(l.pick);
                    }
                }
                Some(Line::Team { levels, .. }) => {
                    if let Some(l) = levels.into_iter().nth(*n) {
                        self.kept.team.lead = l.pick.model;
                        self.kept.together = true;
                        self.keep();
                        self.pop = None;
                    }
                }
                _ => {}
            },
            AgentAction::Team => self.go_team(),
            AgentAction::Lead(who) => {
                self.kept.team.lead = (*who).into();
                self.keep();
            }
            AgentAction::Member(i) => self.go_member(*i),
            AgentAction::AddMember => self.add_member(),
            AgentAction::DropMember => self.drop_member(),
            AgentAction::May(edit) => {
                if let Page::Member(i) = self.page
                    && let Some(m) = self.kept.team.members.get_mut(i)
                {
                    m.edit = *edit;
                    self.keep();
                }
            }
            AgentAction::UseTeam => {
                self.kept.together = true;
                self.keep();
                self.go(self.before);
            }
            AgentAction::Back => {
                if matches!(self.page, Page::Member(_)) {
                    self.keep_member();
                    self.go(Page::Team);
                } else {
                    self.find.release();
                    self.opening = None;
                    self.go(self.before);
                }
            }
            AgentAction::Talks => self.go_talks(ctx.tx),
            AgentAction::Talk(id) => self.pick_talk(id, ctx.tx),
            AgentAction::Attach => {
                self.pop = None;
                run::choose(false, ctx.tx.clone());
            }
            AgentAction::Detach(n) => {
                self.files.retain(|f| f.n != *n);
                self.moving = true;
            }
            AgentAction::Mode => {
                let on = self.pop == Some(Pop::Menu) && self.modes;
                if self.pop != Some(Pop::Menu) {
                    self.open(Pop::Menu);
                }
                self.modes = !on;
                self.side_at = RectF::default();
            }
            AgentAction::Pick(i) => self.pick_mode(*i),
            AgentAction::Answer(id, say) => self.say(*id, *say, ctx),
            AgentAction::Send => self.send(ctx),
            AgentAction::Stop => {
                self.run = None;
                self.desk = None;
                self.finish("Dihentikan.", Some(false));
                self.popups.clear();
            }
            AgentAction::Fold(row) => {
                self.follow = false;
                self.moving = true;
                match self.unfolded.iter().position(|r| r == row) {
                    Some(at) => drop(self.unfolded.remove(at)),
                    None => self.unfolded.push(*row),
                }
            }
            AgentAction::Nothing => {}
            #[cfg(test)]
            AgentAction::Say(words) => {
                self.text.set(words);
                self.send(ctx);
            }
            AgentAction::Step(i) => {
                self.follow = false;
                self.moving = true;
                match self.turned.iter().position(|t| t == i) {
                    Some(at) => drop(self.turned.remove(at)),
                    None => self.turned.push(*i),
                }
            }
            AgentAction::New => {
                self.run = None;
                self.desk = None;
                self.files.clear();
                self.bag = None;
                self.wipe();
                self.go(Page::Write);
                self.text.keys.focus(ctx.hwnd);
            }
            AgentAction::Editor => {
                self.pop = None;
                if let Some(f) = self.kept.folders.first() {
                    let path = f.to_string_lossy().replace('\\', "/");
                    system::open(&format!("vscode://file/{}", crate::net::url_encode(&path).replace("%2F", "/").replace("%3A", ":")));
                    ctx.tx.send(AppEvent::CloseIsland);
                }
            }
        }
        true
    }

    fn on_event(&mut self, e: &AppEvent, ctx: &mut Ctx) -> bool {
        match e {
            AppEvent::Agent(news) => {
                let changed = match news {
                    News::Files(picked) => {
                        self.attach(picked.iter().cloned().map(Source::Path).collect(), ctx.tx);
                        true
                    }
                    News::File(a) => {
                        let wanted = self.attached(a, ctx);
                        if self.eager {
                            self.send(ctx);
                        }
                        wanted
                    }
                    News::Models { models, left } => {
                        self.offered(models, left.as_deref());
                        self.pop == Some(Pop::Model)
                    }
                    News::Talks(all) => {
                        self.talks = Some(all.clone());
                        self.page == Page::Talks
                    }
                    News::Talk(o) => self.show_talk(o),
                    news => self.hear(news),
                };
                self.send_waiting(ctx.tx) || changed
            }
            _ => false,
        }
    }

    /// While it works or something is on its way: for the dots, words and rows.
    fn tick_ms(&self) -> Option<u32> {
        // Nothing moves while it waits for the user, but for others at work.
        let works = self.busy && (self.asks.is_empty() || self.works.iter().any(|w| w.state == State::Running));
        ((works || self.moving) && animations_on()).then_some(FRAME_MS)
    }

    fn on_char(&mut self, c: char, ctx: &mut Ctx) -> bool {
        if self.name.active() {
            match c {
                '\u{1b}' | '\r' => self.name.release(),
                '\t' => {
                    self.name.let_go();
                    self.job.keys.focus(ctx.hwnd);
                }
                CTRL_V => drop(watch::read_text(ctx.hwnd).map(|t| self.name.paste(&t))),
                c => self.name.type_char(c),
            }
            return true;
        }
        if self.find.active() {
            match c {
                '\u{1b}' if self.find.text.is_empty() => self.find.release(),
                '\r' => {
                    if let Some(id) = self.first_talk() {
                        self.pick_talk(&id, ctx.tx);
                    }
                }
                CTRL_V => drop(watch::read_text(ctx.hwnd).map(|t| self.find.paste(&t))),
                c => self.find.type_char(c),
            }
            self.scroll = 0.0;
            return true;
        }
        if self.job.keys.active() {
            match c {
                '\u{1b}' | '\t' => self.job.keys.release(),
                c => self.job.on_char(c, ctx.hwnd),
            }
            return true;
        }
        if self.why.active() {
            self.why_char(c, ctx);
            return true;
        }
        if !self.text.keys.active() {
            return false;
        }
        let shift = unsafe { GetKeyState(VK_SHIFT.0.into()) } < 0;
        match c {
            '\u{1b}' if self.pop.is_some() => self.pop = None,
            '\u{1b}' => self.text.keys.release(),
            // A question came up in the middle of a word: what is typed goes on
            // into the box behind it, but nothing is sent.
            '\r' if !self.asks.is_empty() => {}
            '\r' if !shift => self.send(ctx),
            CTRL_V => {
                match watch::read_for_paste(ctx.hwnd) {
                    Some(Captured::Files(f)) => self.attach(f.into_iter().map(|f| Source::Path(f.into())).collect(), ctx.tx),
                    Some(Captured::Image(b)) => self.attach(vec![Source::Picture(b)], ctx.tx),
                    Some(Captured::Text(_)) => self.text.on_char(c, ctx.hwnd),
                    None => {}
                }
                self.moving = true;
            }
            c => {
                self.text.on_char(c, ctx.hwnd);
                // The box may have to grow.
                self.moving = true;
            }
        }
        true
    }

    fn on_key(&mut self, key: VIRTUAL_KEY, _ctx: &mut Ctx) -> bool {
        if self.job.keys.active() {
            return self.job.on_key(key);
        }
        let took = self.text.keys.active() && self.text.on_key(key);
        self.moving |= took;
        took
    }

    fn on_press(&mut self, x: f32, y: f32, ctx: &mut Ctx) -> bool {
        self.selecting = false;
        if self.pop.is_some() {
            if self.pop_at.contains(x, y) || self.side_at.contains(x, y) {
                return false;
            }
            // A click beside it only closes it.
            self.pop = None;
            return true;
        }
        if let Page::Member(_) = self.page {
            let (name, job) = (self.name_at.contains(x, y), self.job_at.contains(x, y));
            if name && !self.name.active() {
                self.job.keys.let_go();
                self.name.focus(ctx.hwnd);
            } else if job {
                self.name.let_go();
                let a = self.job_at.inset(8.0);
                self.job.press(x.clamp(a.x + 5.0, a.x + a.w - 5.0), y.clamp(a.y, a.y + a.h - 0.5));
                self.job.keys.focus(ctx.hwnd);
                self.selecting = true;
            }
            return name || job;
        }
        if self.page == Page::Talks {
            let on = self.find_at.contains(x, y);
            if on && !self.find.active() {
                self.find.focus(ctx.hwnd);
            }
            return on;
        }
        if self.page == Page::Task && !self.asks.is_empty() {
            let on = self.stage == Stage::Why && self.why_at.contains(x, y);
            if on && !self.why.active() {
                self.why.focus(ctx.hwnd);
            }
            return on;
        }
        // Anywhere in the box but on its buttons counts as on the words.
        let (b, w) = (self.boxed, self.typed);
        let room = match self.page {
            Page::Write | Page::Task if self.page == Page::Write || self.stands => RectF { y: b.y + self.tray + 4.0, h: b.h - self.tray - TOOL - 12.0, ..b },
            _ if self.page != Page::Task => return false,
            _ => RectF { x: b.x + BEFORE - 4.0, y: b.y + self.tray + 4.0, w: b.w - BEFORE - AFTER + 8.0, h: b.h - self.tray - 4.0 },
        };
        if !room.contains(x, y) {
            return false;
        }
        self.text.press(x.clamp(w.x, w.x + w.w - 0.5), y.clamp(w.y, w.y + w.h - 0.5));
        self.text.keys.focus(ctx.hwnd);
        self.selecting = true;
        true
    }

    fn on_press_move(&mut self, x: f32, y: f32) {
        if self.selecting {
            let words = if matches!(self.page, Page::Member(_)) { &mut self.job } else { &mut self.text };
            words.drag(x, y);
        }
    }

    /// Not while it works and nothing is being written: then the island may
    /// close, and shows the steps there.
    fn holds_open(&self) -> bool {
        self.name.has_keyboard() || self.find.has_keyboard() || self.why.has_keyboard() || self.job.keys.has_keyboard() || self.text.keys.has_keyboard() && !(self.page == Page::Task && self.busy && self.text.text().is_empty())
    }

    fn smooth_wheel(&self) -> bool {
        matches!(self.page, Page::Task | Page::Team | Page::Talks) && self.pop.is_none()
    }

    fn set_scroll(&mut self, v: f32) {
        self.scroll = v;
        // Back at the end, what comes is followed again.
        self.follow = self.page == Page::Task && v >= self.most - 1.0;
    }

    fn on_hover(&mut self, x: f32, y: f32) {
        self.pointer = (x, y);
    }

    fn on_wheel(&mut self, delta: i32) -> bool {
        if self.page == Page::Task && !self.asks.is_empty() && self.ask_at.contains(self.pointer.0, self.pointer.1) {
            self.ask_scroll = (self.ask_scroll - delta as f32 / 120.0 * CODE_H * 2.0).clamp(0.0, self.ask_most);
        } else if self.pop.is_some() {
            self.pop_scroll = (self.pop_scroll - delta as f32 / 120.0 * ROW_H).max(0.0);
        } else if self.page == Page::Write {
            self.text.on_wheel(delta);
        } else {
            self.set_scroll((self.scroll - delta as f32 / 120.0 * WHEEL_STEP).clamp(0.0, self.most));
        }
        true
    }

    fn take_popups(&mut self) -> Vec<PopupKind> {
        std::mem::take(&mut self.popups)
    }

    fn question(&self) -> Option<Question> {
        self.asks.front().map(|a| a.q.clone())
    }

    /// The step under way, on the closed island, or what it waits for.
    fn live(&self) -> Option<Live> {
        if !self.busy {
            return None;
        }
        let step = match self.rows.last().map(|r| &r.item) {
            Some(Item::Steps(all)) => all.last().and_then(|i| self.steps.get(*i)),
            _ => None,
        };
        let plain = LiveDetail { brand: Some(self.engine.brand()), team: Vec::new(), asks: false, count: String::new(), what: String::new(), added: 0, removed: 0, sign: None };
        if let Some(a) = self.asks.front() {
            let detail = LiveDetail { brand: None, asks: true, what: a.q.short(), ..plain };
            return Some(Live { art: None, glyph: GLYPH_COMMAND, color: ORANGE, playing: false, title: "Butuh izin".into(), artist: String::new(), detail: Some(detail), lyric: None, next_lyric_ms: None });
        }
        // The team, while it works: the newest that is still at it.
        if let Some(Item::Crew(all)) = self.rows.last().map(|r| &r.item)
            && let Some(w) = all.iter().rev().map(|i| &self.works[*i]).find(|w| w.state == State::Running)
        {
            let team = all.iter().map(|i| &self.works[*i]).map(|w| (w.letter.clone(), COLORS[w.member % COLORS.len()])).collect();
            let done = all.iter().filter(|i| self.works[**i].state != State::Running).count();
            let detail = LiveDetail { brand: None, team, count: format!("{done} dari {}", all.len()), what: w.doing.clone(), ..plain };
            return Some(Live { art: None, glyph: '\u{E99A}', color: CLAY, playing: true, title: w.name.clone(), artist: String::new(), detail: Some(detail), lyric: None, next_lyric_ms: None });
        }
        let (title, detail) = match step {
            Some(s) => {
                let name = if s.kind == Kind::Edit || s.kind == Kind::Read { s.what.rsplit('/').next().unwrap_or(&s.what) } else { &s.what };
                (s.verb.clone(), LiveDetail { what: name.into(), added: s.diff.added, removed: s.diff.removed, sign: Some(look(s.kind)), ..plain })
            }
            None => (self.vibe().to_string(), plain),
        };
        Some(Live { art: None, glyph: '\u{E99A}', color: CLAY, playing: true, title, artist: String::new(), detail: Some(detail), lyric: None, next_lyric_ms: None })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::history::{self, Opened, Past};
    use crate::ui::painter::shot;

    const AREA: RectF = RectF { x: 0.0, y: 0.0, w: 528.0, h: 198.0 };
    const TALK: &str = include_str!("talk.jsonl");

    /// As after `n` lines of the recorded conversation.
    fn after(n: usize) -> AgentPanel {
        let mut a = AgentPanel { page: Page::Task, follow: true, ..AgentPanel::default() };
        a.kept.use_folder(PathBuf::from(r"D:\Projects\PixelPerch"));
        a.kept.model = "opus".into();
        a.begin(vec!["Cek kenapa pilnya nggak balik".into()]);
        for u in TALK.lines().take(n).flat_map(|l| stream::read(l, "/tmp/cc/proj")) {
            a.told(&u);
        }
        a
    }

    fn chip(n: u64, name: &str, trouble: Option<&str>) -> Chip {
        Chip { n, name: name.into(), copy: Some(trouble.map_or(Ok(PathBuf::from(format!(r"C:\bag\{n}\{name}"))), |t| Err(t.into()))), bytes: 86_016, thumb: None }
    }

    fn items(a: &AgentPanel) -> Vec<Item> {
        a.rows.iter().map(|r| r.item.clone()).collect()
    }

    /// At a side of the screen.
    const TALL: RectF = RectF { x: 0.0, y: 0.0, w: 272.0, h: 530.0 };

    fn hits(a: &mut AgentPanel) -> Vec<AgentAction> {
        // All of it has to fit there too, with the same buttons.
        let tall = hits_in(a, TALL);
        let wide = hits_in(a, AREA);
        for h in wide.iter().filter(|h| matches!(h, AgentAction::Answer(..) | AgentAction::Send | AgentAction::Stop | AgentAction::Pick(_) | AgentAction::UseTeam | AgentAction::May(_)) && !matches!(h, AgentAction::Answer(_, Say::More))) {
            assert!(tall.contains(h), "{h:?} is missing in {tall:?}");
        }
        wide
    }

    fn hits_in(a: &mut AgentPanel, area: RectF) -> Vec<AgentAction> {
        let mut hits = Vec::new();
        // Each picture has a Direct2D of its own, which refuses another's logos.
        a.brands = Brands::default();
        shot::take("agent-test", area.w as u32, area.h as u32, |p| a.draw(p, area, &mut hits));
        for h in &hits {
            assert!(h.rect.x >= -0.01 && h.rect.x + h.rect.w <= area.w + 0.01 && h.rect.y >= -0.01 && h.rect.y + h.rect.h <= area.h + 0.01, "{h:?}");
        }
        hits.into_iter().filter_map(|h| if let Action::Agent(a) = h.action { Some(a) } else { None }).collect()
    }

    #[test]
    fn everything_fits_on_every_page() {
        let mut a = AgentPanel::new();
        assert!(hits(&mut a).contains(&AgentAction::Send));
        for page in [Page::Write, Page::Task] {
            a.go(page);
            a.kept.model = "opus".into();
            a.kept.folders = (0..8).map(|i| PathBuf::from(format!(r"D:\Kerja\{i}"))).collect();
            for (what, holds) in [(Pop::Menu, AgentAction::Editor), (Pop::Model, AgentAction::Level(3)), (Pop::Folder, AgentAction::Take(0))] {
                a.open(what);
                assert!(hits(&mut a).contains(&holds), "{page:?} {what:?}");
                assert!(a.pop_at.y >= 0.0 && a.pop_at.y + a.pop_at.h <= AREA.h, "{page:?} {what:?} {:?}", a.pop_at);
            }
        }
        assert!(hits(&mut after(8)).contains(&AgentAction::Stop));
        let mut modes = AgentPanel::new();
        modes.open(Pop::Menu);
        modes.modes = true;
        assert!((0..MODES.len()).all(|i| hits(&mut modes).contains(&AgentAction::Pick(i))));
        let mut done = after(usize::MAX);
        assert!(hits(&mut done).contains(&AgentAction::Fold(1)));
        done.unfolded.push(1);
        assert!(hits(&mut done).contains(&AgentAction::Step(5)));
        let mut long = after(3);
        long.told(&Update::Writes("kata ".repeat(400)));
        long.waiting = vec!["panjang ".repeat(200).as_str().into(), "x".repeat(900).as_str().into()];
        long.files = (1..9).map(|n| chip(n, "laporan yang panjang namanya.pdf", None)).collect();
        assert!(hits(&mut long).contains(&AgentAction::Detach(1)));
        long.files.clear();
        assert!(hits(&mut long).contains(&AgentAction::Stop) && long.most > 0.0);
    }

    /// The page with the conversations, after `from`.
    fn talks(mut from: AgentPanel) -> AgentPanel {
        from.go(Page::Talks);
        from.talks = Some(history::tests::some(crate::clipboard::panel::now_unix_ms() as i64));
        from
    }

    fn opened(a: &mut AgentPanel, n: usize, there: bool) -> bool {
        let talk = a.talks.as_ref().unwrap()[n].clone();
        let step = |id: &str| Past::Step(Step { id: id.into(), kind: Kind::Read, verb: "Baca".into(), what: "src/form.tsx".into(), meta: String::new(), diff: stream::Diff::default(), state: State::Running });
        let past = vec![Past::You("Tombol kirimnya nggak bisa diklik di HP".into()), step("a"), Past::Outcome(Update::Outcome { id: "a".into(), state: State::Done, meta: "88 baris".into(), diff: None }), step("b"), Past::Said("**Ketemu.** Tombolnya ketutup sama footer. Mau gw benerin?".into())];
        a.opening = Some(talk.id.clone());
        a.show_talk(&Opened { talk, past, there })
    }

    #[test]
    fn every_conversation_can_be_found_and_opened() {
        let mut a = talks(AgentPanel::new());
        let all = |a: &mut AgentPanel| hits(a).into_iter().filter(|h| matches!(h, AgentAction::Talk(_))).count();
        assert!(hits(&mut a).contains(&AgentAction::Back) && all(&mut a) == 5);
        a.find = Field::typed("terminal");
        assert_eq!((all(&mut a), a.first_talk()), (1, Some("0a1b2c3d-0000-4000-8000-000000000003".into())));
        a.find = Field::typed("nggak ada");
        assert_eq!((all(&mut a), a.first_talk()), (0, None));
        // Before they were found, and when there are none.
        for none in [None, Some(Vec::new())] {
            a.talks = none;
            assert_eq!(all(&mut a), 0);
        }
        // The way there is on both pages.
        assert!(hits(&mut AgentPanel::new()).contains(&AgentAction::Talks));
        assert!(hits(&mut after(3)).contains(&AgentAction::Talks));
    }

    #[test]
    fn a_conversation_from_elsewhere_goes_on_here() {
        let mut a = talks(AgentPanel::new());
        (a.kept.engine, a.kept.model) = (Engine::Agy, "gemini-4-hydrogen-low".into());
        assert!(opened(&mut a, 2, true));
        assert_eq!((a.page, a.busy, a.copy), (Page::Task, false, false));
        assert_eq!(a.session.as_deref(), Some("0a1b2c3d-0000-4000-8000-000000000003"));
        assert_eq!((a.kept.engine, a.kept.folders[0].to_str()), (Engine::Claude, Some(r"D:\Projects\toko-online")));
        assert!(a.steps.iter().all(|s| s.state == State::Done));
        let all = items(&a);
        assert!(matches!(&all[..], [Item::You(_), Item::Steps(s), Item::Said(_), Item::Note(n, false)] if s.len() == 2 && n == "Lanjutan dari Terminal, 3 jam lalu."), "{all:?}");
        assert!(hits(&mut a).contains(&AgentAction::Send));
        // Its id stays, and nothing has to be said about that.
        assert!(!a.told(&Update::Session("0a1b2c3d-0000-4000-8000-000000000003".into())));
        // Somebody opened it meanwhile.
        assert!(a.told(&Update::Session("neu".into())));
        assert!(matches!(items(&a).last(), Some(Item::Note(n, false)) if n.contains("salinan")));
    }

    #[test]
    fn one_that_is_open_elsewhere_goes_on_as_a_copy() {
        let mut a = talks(AgentPanel::new());
        a.kept.use_folder(r"D:\Projects\lain".into());
        assert!(opened(&mut a, 1, false));
        assert!(a.copy);
        assert!(matches!(items(&a).last(), Some(Item::Note(n, false)) if n.contains("Masih kebuka di VS Code") && n.contains("kerjanya di lain")));
        assert_eq!(a.kept.folders.len(), 1);
        // It was said already.
        assert!(!a.told(&Update::Session("neu".into())) && !a.copy);
    }

    #[test]
    fn an_agent_at_work_is_not_stopped_for_another_conversation() {
        let mut a = talks(after(3));
        assert!(a.busy);
        let (tx, _rx) = EventSender::new(Default::default());
        a.pick_talk("0a1b2c3d-0000-4000-8000-000000000003", &tx);
        assert!(a.held && a.opening.is_none());
        assert!(!opened(&mut a, 2, true) && a.page == Page::Talks);
        assert!(hits(&mut a).contains(&AgentAction::Back));
        // Its own is just where it was.
        a.session = Some("0a1b2c3d-0000-4000-8000-000000000001".into());
        a.pick_talk("0a1b2c3d-0000-4000-8000-000000000001", &tx);
        assert_eq!((a.page, a.busy), (Page::Task, true));
    }

    #[test]
    fn the_closed_island_shows_the_step_until_the_answer() {
        assert_eq!(after(0).live().unwrap().title, after(0).vibe());
        let last = (1..TALK.lines().count()).rev().find_map(|n| after(n).live()).unwrap();
        let d = last.detail.unwrap();
        assert_eq!((last.title.as_str(), d.brand, d.what.as_str(), d.added, d.removed), ("Tulis", Some(Brand::Claude), "new.txt", 2, 0));
        let mut done = after(usize::MAX);
        assert!(done.live().is_none());
        assert_eq!(done.take_popups().len(), 1);
    }

    #[test]
    fn the_newest_step_is_open_and_others_when_asked() {
        let mut a = after(usize::MAX);
        a.busy = true;
        let last = a.steps.len() - 1;
        assert!(a.is_open(last) && !a.is_open(2) && !a.is_open(0));
        a.turned.push(2);
        assert!(a.is_open(2));
        a.turned.push(last);
        assert!(!a.is_open(last));
    }

    #[test]
    fn steps_that_follow_each_other_are_told_together() {
        let mut a = after(8);
        // Three so far: two are finished, and the newest is under way.
        assert_eq!(items(&a)[1..], [Item::Steps(vec![0, 1, 2])]);
        assert_eq!((a.finished(1), a.under_way(1)), (&[0, 1][..], Some(2)));
        let folded = a.steps_h(1);
        a.unfolded.push(1);
        assert_eq!(a.steps_h(1), folded + 2.0 * STEP_H + 4.0);
        // Once something else is said, none is under way.
        a.told(&Update::Writes("Oke".into()));
        assert_eq!((a.finished(1).len(), a.under_way(1)), (3, None));
        a.told(&Update::Done { text: "Oke".into(), failed: false });
        assert_eq!(a.took.iter().map(|t| t.0).collect::<Vec<_>>(), [1]);
    }

    /// A conversation in which `q` is asked, long enough ago for a click.
    fn asking(q: Question) -> (AgentPanel, std::sync::mpsc::Receiver<Answer>) {
        let mut a = after(8);
        let (reply, said) = std::sync::mpsc::channel();
        a.asked(&Asked { q, reply });
        a.asked_at = 0;
        (a, said)
    }

    #[test]
    fn a_question_stands_where_the_box_was_with_all_its_buttons() {
        use crate::agent::ask::tests::{command, edit};
        let buttons = |a: &mut AgentPanel| hits(a).into_iter().filter_map(|h| if let AgentAction::Answer(_, say) = h { Some(say) } else { None }).collect::<Vec<_>>();
        let (mut a, _said) = asking(command("npm test -- laporan"));
        assert_eq!(buttons(&mut a), [Say::Why, Say::Always, Say::Once]);
        assert!(!hits(&mut a).contains(&AgentAction::Send));
        a.stage = Stage::Always;
        assert_eq!(buttons(&mut a), [Say::Back, Say::Folder, Say::Chat]);
        a.stage = Stage::Why;
        assert_eq!(buttons(&mut a), [Say::No, Say::Back]);
        assert!(a.why_at.w > 100.0);
        assert_eq!(buttons(&mut asking(command("rm -rf dist")).0), [Say::Why, Say::Once]);
        assert_eq!(buttons(&mut asking(edit(r"D:\Kerja\laporan\a.tsx")).0), [Say::Why, Say::Always, Say::Once]);
        // One that is too long to be seen at once can't be allowed before it was.
        let (mut long, _said) = asking(command(&"echo baris yang lumayan panjang juga isinya\n".repeat(12)));
        assert_eq!(buttons(&mut long), [Say::Why, Say::More]);
        for area in [AREA, TALL] {
            long.ask_scroll = f32::MAX;
            let said: Vec<Say> = hits_in(&mut long, area).into_iter().filter_map(|h| if let AgentAction::Answer(_, say) = h { Some(say) } else { None }).collect();
            assert_eq!(said, [Say::Why, Say::Always, Say::Once]);
        }
    }

    fn offered() -> Vec<Model> {
        let of = |id: &str, name: &str| ["Low", "Medium", "High", "XHigh"].map(|e| Model { id: format!("{id}-{}", e.to_lowercase()), name: name.into(), effort: e.into() });
        [of("gemini-helium", "Gemini Helium"), of("gemini-4-hydrogen", "Gemini Hydrogen")].concat()
    }

    #[test]
    fn a_model_is_picked_with_its_effort_and_a_chat_stays_with_its_program() {
        let mut a = after(0);
        a.go(Page::Write);
        a.has_agy = true;
        a.offered(&Ok(offered()), Some("99%"));
        a.open(Pop::Model);
        // Opus is in use, without an effort of its own; its efforts are there to pick.
        assert!(matches!(&a.models()[a.side.unwrap()], Line::Model { name, .. } if name == "Claude Opus"));
        let at = a.models().iter().position(|l| matches!(l, Line::Model { name, .. } if name == "Gemini Hydrogen")).unwrap();
        a.side = Some(at);
        let shown = hits(&mut a);
        assert!(shown.contains(&AgentAction::Level(3)) && shown.contains(&AgentAction::Take(at)));
        let Line::Model { levels, .. } = a.models().remove(at) else { panic!() };
        a.pick(levels[0].pick.clone());
        assert_eq!((a.kept.engine, a.kept.model.as_str(), a.pop), (Engine::Agy, "gemini-4-hydrogen-low", None));
        // Fewer models than before: the same one stays open.
        a.open(Pop::Model);
        assert_eq!(a.side, Some(at));
        a.offered(&Ok(offered()[4..].to_vec()), None);
        assert_eq!(a.side, Some(at - 1));
        a.offered(&Err("nggak menjawab".into()), None);
        assert_eq!((a.kept.offered.len(), a.offer.as_str()), (4, "nggak menjawab"));
        a.engine = Engine::Agy;
        a.go(Page::Task);
        assert!(!a.models().iter().any(|l| matches!(l, Line::Title(t) if t.starts_with("Claude"))));
        // Nor is there a team for Gemini to lead.
        assert!(!a.models().iter().any(|l| matches!(l, Line::Team { .. })));
    }

    fn working() -> AgentPanel {
        let mut a = after(0);
        a.kept.together = true;
        for i in 0..3 {
            a.crew(i as u64, &Crew::Began { member: i });
        }
        let read = |what: &str| Crew::Said(Update::Step(Step { what: what.into(), ..after(4).steps.remove(0) }));
        a.crew(0, &Crew::Ended { ok: true });
        a.crew(1, &read("src/export.ts"));
        a
    }

    #[test]
    fn the_team_tells_how_each_member_gets_on() {
        let mut a = working();
        assert_eq!(items(&a)[1..], [Item::Crew(vec![0, 1, 2])]);
        assert_eq!(a.works.iter().map(|w| (w.doing.as_str(), w.state)).collect::<Vec<_>>(), [("Beres", State::Done), ("Baca src/export.ts", State::Running), ("Mulai kerja", State::Running)]);
        let live = a.live().unwrap();
        assert_eq!((live.title.as_str(), live.detail.unwrap().count.as_str()), ("Review", "1 dari 3"));
        // The lead's own word for it is not shown a second time.
        a.told(&Update::Step(Step { verb: team::TOOL.into(), ..after(4).steps.remove(0) }));
        assert_eq!(a.steps.len(), 0);
        hits(&mut a);
        a.finish("Dihentikan.", Some(false));
        assert!(a.works.iter().all(|w| w.state != State::Running));
    }

    #[test]
    fn a_team_is_put_together_and_led_by_claude() {
        let mut a = after(0);
        a.go(Page::Write);
        a.go_team();
        let shown = hits(&mut a);
        assert!([AgentAction::Lead("opus"), AgentAction::Lead("sonnet"), AgentAction::Member(2), AgentAction::UseTeam].iter().all(|x| shown.contains(x)), "{shown:?}");
        a.add_member();
        assert_eq!(a.page, Page::Member(3));
        // No two share a name: the lead calls them by it.
        a.name = Field::typed("riset");
        a.job.set("Cari contoh");
        assert!(hits(&mut a).contains(&AgentAction::DropMember));
        a.keep_member();
        assert_eq!((a.kept.team.members[3].name.as_str(), a.kept.team.members[3].job.as_str()), ("riset 2", "Cari contoh"));
        // Its model is its own, and the user's stays.
        a.pick(Pick { engine: Engine::Agy, model: "gemini-4-hydrogen-low".into(), effort: String::new() });
        assert_eq!((a.kept.team.members[3].engine, a.kept.engine, a.kept.model.as_str()), (Engine::Agy, Engine::Claude, "opus"));
        assert!(!a.models().iter().any(|l| matches!(l, Line::Team { .. })));
        a.drop_member();
        assert_eq!((a.kept.team.members.len(), a.page, a.before), (3, Page::Team, Page::Write));
        a.go(Page::Write);
        a.kept.together = true;
        a.kept.team.lead = "gemini-4-neon".into();
        assert_eq!((a.picked().engine, a.picked().model.as_str()), (Engine::Claude, "opus"));
        a.open(Pop::Model);
        assert_eq!(a.side, Some(0));
        assert!(hits(&mut a).contains(&AgentAction::Team));
    }

    #[test]
    fn a_click_beside_a_list_closes_it_and_does_no_more() {
        let mut a = after(0);
        a.go(Page::Write);
        a.open(Pop::Menu);
        hits(&mut a);
        let (inside, beside) = ((a.pop_at.x + 20.0, a.pop_at.y + 20.0), (AREA.w - 10.0, 10.0));
        assert!(a.pop_at.contains(inside.0, inside.1) && !a.pop_at.contains(beside.0, beside.1));
        a.open(Pop::Menu);
        assert_eq!(a.pop, None);
    }

    #[test]
    fn the_answer_stays_where_it_was_written() {
        let mut a = after(0);
        let you = items(&a)[0].clone();
        a.told(&Update::Begins);
        assert!(a.told(&Update::Writes("Oke, ".into())));
        a.told(&Update::Writes("gw baca.".into()));
        assert_eq!(a.live().unwrap().title, a.vibe());
        a.told(&Update::Step(after(4).steps.remove(0)));
        assert_eq!(a.live().unwrap().title, "Baca");
        a.told(&Update::Begins);
        a.told(&Update::Writes("Beres.\n".into()));
        a.told(&Update::Done { text: "Beres.".into(), failed: false });
        assert_eq!(items(&a), [you.clone(), Item::Said("Oke, gw baca.".into()), Item::Steps(vec![0]), Item::Said("Beres.\n".into())]);
        assert!(!a.busy && a.live().is_none());
        // One that was not written piece by piece is there all the same.
        let mut b = after(0);
        b.told(&Update::Done { text: "Beres.".into(), failed: false });
        assert_eq!(items(&b), [you, Item::Said("Beres.".into())]);
    }

    #[test]
    fn words_written_meanwhile_wait_for_their_turn() {
        let (tx, _rx) = EventSender::new(Default::default());
        let mut a = after(4);
        // There is no such folder: nothing is really started.
        a.kept.folders = vec!["?".into()];
        a.waiting = vec!["satu".into(), "dua".into()];
        assert!(!a.send_waiting(&tx));
        a.told(&Update::Done { text: "Beres.".into(), failed: false });
        assert!(a.popups.is_empty());
        assert!(a.send_waiting(&tx) && a.busy && a.waiting.is_empty());
        assert_eq!(items(&a)[3..], [Item::You("satu".into()), Item::You("dua".into())]);
        // After a failure they are not sent, but not lost either.
        a.waiting = vec!["tiga".into()];
        a.finish("Dihentikan.", Some(false));
        a.run = None;
        assert!(!a.send_waiting(&tx));
        assert_eq!(a.text.text(), "tiga");
    }

    #[test]
    fn files_are_named_after_the_words_and_come_back_after_a_failure() {
        let m = Message { words: "Cek ini".into(), files: vec![chip(1, "a b.png", None), chip(2, "besar.zip", Some("lebih dari 30 MB"))] };
        assert_eq!(m.prompt(), "Cek ini\n\nFile terlampir:\n@\"C:\\bag\\1\\a b.png\"");
        assert_eq!(Message { words: String::new(), ..m.clone() }.prompt().lines().next(), Some("Lihat file terlampir."));
        let mut a = after(0);
        assert!(!a.has_input());
        a.files = vec![chip(3, "besar.zip", Some("lebih dari 30 MB"))];
        assert!(!a.has_input());
        a.files = vec![chip(4, "c.txt", None)];
        assert!(a.has_input());
        a.waiting = vec![m.clone()];
        a.finish("Dihentikan.", Some(false));
        assert_eq!(a.files.iter().map(|f| f.n).collect::<Vec<_>>(), [1, 2, 4]);
        assert_eq!(a.text.text(), "Cek ini");
    }

    #[test]
    fn files_are_copied_and_no_more_than_a_message_takes() {
        let (tx, rx) = EventSender::new(Default::default());
        let mut a = after(0);
        a.attach((0..files::MOST + 3).map(|i| Source::Path(format!(r"C:\none\{i}.txt").into())).collect(), &tx);
        assert_eq!((a.files.len(), a.files.last().unwrap().n), (files::MOST + 1, 0));
        // Not there, so none has a copy; each is told of all the same.
        for i in 1..=files::MOST as u64 {
            let AppEvent::Agent(News::File(f)) = rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap() else { panic!() };
            assert!(f.n == i && f.copy.is_err());
        }
    }

    #[test]
    fn a_long_folder_and_the_mode_leave_room_for_the_rest() {
        let mut a = after(0);
        a.go(Page::Write);
        a.kept.mode = "plan".into();
        // The longest name there is.
        a.kept.engine = Engine::Agy;
        a.kept.offered = vec![Model { id: "x".into(), name: "Gemini 4 Hydrogen Extra Panjang".into(), effort: "Medium".into() }];
        a.kept.model = "x".into();
        a.kept.use_folder(format!(r"D:\{}", "panjang-".repeat(12)).into());
        // The narrowest island there is.
        let (area, mut hits) = (RectF { w: 484.0, ..AREA }, Vec::new());
        shot::take("agent-narrow", 484, 198, |p| a.draw(p, area, &mut hits));
        let row: Vec<RectF> = hits.iter().filter(|h| h.action != Action::Agent(AgentAction::Open(Pop::Folder))).map(|h| h.rect).collect();
        assert_eq!((hits.len(), row.len()), (6, 5), "{hits:?}");
        assert!(row.windows(2).all(|two| two[0].x + two[0].w <= two[1].x), "{row:?}");
        assert!(hits.iter().all(|h| h.rect.x >= 0.0 && h.rect.x + h.rect.w <= 484.0), "{hits:?}");
    }

    #[test]
    fn the_box_grows_with_the_words_and_no_further() {
        for page in [Page::Write, Page::Task] {
            let mut a = after(0);
            a.go(page);
            hits(&mut a);
            let (line, bottom) = (a.typed.h, a.boxed.y + a.boxed.h);
            a.text.set("a\nb");
            a.drawn_at = None;
            hits(&mut a);
            assert!((a.typed.h - 2.0 * line).abs() < 3.0, "{page:?}");
            a.text.set(&"a\n".repeat(30));
            a.drawn_at = None;
            hits(&mut a);
            let most = if page == Page::Write { TASK_LINES } else { REPLY_LINES };
            assert!((a.typed.h - most * line).abs() < 0.1 && a.boxed.y >= 0.0, "{page:?}");
            assert_eq!(a.boxed.y + a.boxed.h, bottom);
        }
    }

    #[test]
    fn things_move_to_their_place_and_stay_there() {
        assert_eq!(eased(0.0, 23.0, None), 23.0);
        assert_eq!(revealed(0.0, 40, None), 40.0);
        let (mut h, mut n) = (0.0, 0.0);
        for _ in 0..40 {
            let (h2, n2) = (eased(h, 23.0, Some(16.0)), revealed(n, 40, Some(16.0)));
            assert!(h2 >= h && h2 <= 23.0 && n2 >= n && n2 <= 40.0);
            (h, n) = (h2, n2);
        }
        assert_eq!((h, n), (23.0, 40.0));
    }

    #[test]
    fn choices_are_there_again_and_folders_not_twice() {
        let file = kept::test_file("agent");
        let mut a = AgentPanel::new();
        a.load(file.clone());
        for f in ["a", "b", "a"] {
            a.kept.use_folder(f.into());
        }
        a.kept.model = "haiku".into();
        a.keep();
        let mut b = AgentPanel::new();
        b.load(file.clone());
        assert_eq!(b.kept.folders, [PathBuf::from("a"), PathBuf::from("b")]);
        assert_eq!(models::named(&b.picked(), &[]).0, "Claude Haiku");
        // As it was kept before there was more than one program.
        let old: Kept = serde_json::from_str(r#"{"model":"sonnet","mode":"plan","folders":["a"]}"#).unwrap();
        assert_eq!((old.engine, old.model.as_str(), old.effort.as_str()), (Engine::Claude, "sonnet", ""));
        let _ = std::fs::remove_file(file);
    }

    /// How long the tab takes to draw on the PC's own graphics, as in the app.
    #[test]
    #[ignore = "measures the real graphics, for some seconds"]
    fn live_speed_of_drawing() {
        use crate::ui::painter::{TextCache, draw_on};
        use std::time::Instant;
        let _queue = crate::ui_thread().unwrap();
        let dev = crate::render::device::RenderDevice::new().unwrap();
        let surface = dev.create_surface(1120.0, 520.0).unwrap();
        let (cache, theme) = (TextCache::default(), crate::config::Theme::default());
        let order = crate::panels::panel_order(&crate::config::Config::default().panels);
        let full = RectF { x: 0.0, y: 0.0, w: 536.0, h: 260.0 };
        let time = |name: &str, paced: bool, f: &mut dyn FnMut(&mut Painter, usize)| {
            let mut ms: Vec<f32> = (0..90).map(|i| {
                let at = Instant::now();
                draw_on(&surface, &dev.dwrite, &cache, &theme, 1.5, |p| f(p, i)).unwrap();
                let took = at.elapsed().as_secs_f32() * 1000.0;
                if paced {
                    std::thread::sleep(std::time::Duration::from_millis(12));
                }
                took
            }).skip(10).collect();
            ms.sort_by(f32::total_cmp);
            println!("{name:<28} middle {:6.2} ms, worst tenth {:6.2} ms, worst {:6.2} ms", ms[ms.len() / 2], ms[ms.len() * 9 / 10], ms[ms.len() - 1]);
        };
        let mut hits = Vec::new();
        time("nothing", true, &mut |_, _| {});
        time("tab row", true, &mut |p, _| {
            crate::ui::tabs::draw_tabs(p, full, &order, PanelId::Ai, None, &mut Vec::new());
        });
        let mut brands = Brands::default();
        time("logo", true, &mut |p, _| brands.draw(p, Brand::Claude, RectF { x: 250.0, y: 90.0, w: 28.0, h: 28.0 }));
        let mut write = after(0);
        write.go(Page::Write);
        let mut words = String::new();
        for paced in [true, false] {
            time(if paced { "typing a task" } else { "typing a task, at once" }, paced, &mut |p, i| {
                words.push(if i % 6 == 5 { ' ' } else { 'a' });
                write.text.set(&words);
                hits.clear();
                let area = crate::ui::tabs::draw_tabs(p, full, &order, PanelId::Ai, None, &mut hits);
                write.draw(p, area, &mut hits);
            });
        }
        let mut chat = after(8);
        for k in 0..12 {
            chat.told(&Update::Begins);
            chat.told(&Update::Writes(format!("{k} {}", "kata yang panjang ".repeat(40))));
        }
        words.clear();
        time("typing in a long chat", true, &mut |p, i| {
            words.push(if i % 6 == 5 { ' ' } else { 'a' });
            chat.text.set(&words);
            hits.clear();
            chat.draw(p, full, &mut hits);
        });
    }

    #[test]
    #[ignore = "pictures"]
    fn picture_agent() {
        let page = |words: &str| {
            let mut a = after(0);
            a.go(Page::Write);
            a.busy = false;
            a.kept.use_folder(r"D:\Projects".into());
            a.kept.model = "sonnet".into();
            a.text.set(words);
            a
        };
        let mut focus = page("");
        focus.text.keys.focus(Default::default());
        let mut filed = page("Rapihin tabelnya kayak di screenshot ini");
        filed.files = vec![chip(2, "layar.png", None), chip(1, "laporan-desember.xlsx", None), chip(3, "video.mp4", Some("lebih dari 30 MB"))];
        let mut menu = page("");
        menu.open(Pop::Menu);
        let mut model = page("");
        model.has_agy = true;
        model.offered(&Ok(offered()), Some("99%"));
        (model.kept.engine, model.kept.model) = (Engine::Agy, "gemini-4-hydrogen-medium".into());
        model.open(Pop::Model);
        let mut claude = page("");
        claude.has_agy = true;
        claude.offered(&Ok(offered()), Some("99%"));
        claude.kept.effort = "high".into();
        claude.open(Pop::Model);
        let mut lead = page("");
        lead.has_agy = true;
        lead.offered(&Ok(offered()), Some("99%"));
        lead.kept.together = true;
        lead.open(Pop::Model);
        let mut team = page("");
        (team.kept.team.members[0].engine, team.kept.team.members[0].model) = (Engine::Agy, "gemini-4-hydrogen-low".into());
        team.kept.offered = offered();
        team.go_team();
        let mut member = page("");
        member.go_member(2);
        let mut folder = page("");
        folder.kept.folders = ["Projects", "pixel-perch", "content-creation-mengajar"].map(|f| PathBuf::from(r"D:\Projects").join(f)).into();
        folder.open(Pop::Folder);
        let mut tall = page("Rapihin halaman ini:\n1. header\n2. tabel\n3. tombol kirim\n4. footer\n5. warna");
        tall.kept.mode = "plan".into();
        let mut work = after(8);
        work.rows[0].item = Item::You(Message { words: "Kenapa pilnya hilang habis di-minimize?".into(), files: vec![chip(1, "layar.png", None)] });
        let mut words = after(4);
        words.told(&Update::Writes("Oke, penyebabnya ketemu: pil **nggak digambar ulang** setelah semua window di-minimize. Gw tambahin pengecekan di `a.rs`, lalu".into()));
        let mut queue = after(0);
        queue.waiting = vec!["sekalian rapihin komentarnya ya".into()];
        let mut done = after(12);
        done.told(&Update::Begins);
        let answer = "**Udah beres.** Pilnya sekarang digambar ulang setelah semua window di-minimize. Pengecekannya gw taruh di `layout.rs`:\n- satu di `draw`\n- satu di `restore`";
        done.told(&Update::Done { text: answer.into(), failed: false });
        done.took = vec![(1, 12)];
        let mut open = after(usize::MAX);
        open.unfolded.push(1);
        let mut code = after(0);
        code.told(&Update::Done { text: "Jalanin ini:\n```\ncargo build --release\n```\nLalu buka lagi pilnya.".into(), failed: false });
        code.text.set("Mantap. Sekarang coba jalanin semua tesnya, lalu kasih tahu gw mana yang masih gagal dan kenapa.");
        use crate::agent::ask::tests::{command, edit};
        let asks = |q: Question, stage: Stage| {
            let mut a = asking(q).0;
            a.stage = stage;
            a
        };
        let mut theirs = asks(command("npm install pdf-lib"), Stage::Choose);
        theirs.asks[0].q.who = Some(("Koding".into(), "K".into(), COLORS[1]));
        let twice = theirs.asks[0].clone();
        theirs.asks.push_back(twice);
        let mut modes = page("");
        modes.kept.mode = "ask".into();
        modes.open(Pop::Menu);
        modes.modes = true;
        let mut no = asking(command("npm test -- laporan")).0;
        no.settle(Answer::No(String::new()));
        for (name, a) in [("command", asks(command("npm test -- laporan"), Stage::Choose)), ("always", asks(command("npm test -- laporan"), Stage::Always)), ("why", asks(command("npm test -- laporan"), Stage::Why)), ("danger", asks(command("rm -rf dist && npm run build"), Stage::Choose)), ("edit", asks(edit(r"D:\Kerja\laporan\src\laporan.tsx"), Stage::Choose)), ("long", asks(command(&"node scripts/uji.js --semua --laporan bulanan\n".repeat(9)), Stage::Choose)), ("team", theirs), ("modes", modes), ("no", no)] {
            let mut a = a;
            shot::tab_as(&format!("agent-n-{name}"), PanelId::Ai, |p, area, hits| a.draw(p, area, hits));
        }
        let mut find = talks(page(""));
        find.find = Field::typed("toko");
        let held = {
            let mut a = talks(after(3));
            a.held = true;
            a
        };
        let mut from = talks(page(""));
        opened(&mut from, 2, true);
        let mut copy = talks(page(""));
        opened(&mut copy, 0, true);
        for (name, mut a) in [("ua-talks", talks(page(""))), ("ub-find", find), ("uc-held", held), ("ud-from", from), ("ue-copy", copy), ("a-empty", page("")), ("b-filed", filed), ("c-menu", menu), ("d-work", work), ("e-done", done), ("f-focus", focus), ("g-model", model), ("ga-claude", claude), ("ta-lead", lead), ("tb-team", team), ("tc-member", member), ("td-working", working()), ("h-folder", folder), ("i-tall", tall), ("j-words", words), ("k-queue", queue), ("l-open", open), ("m-code", code)] {
            shot::tab_as(&format!("agent-{name}"), PanelId::Ai, |p, area, hits| {
                let sent = a.rows.iter_mut().filter_map(|r| if let Item::You(m) = &mut r.item { Some(&mut m.files) } else { None });
                for c in sent.chain([&mut a.files]).flatten().filter(|c| c.name == "layar.png") {
                    c.thumb = Some(shot::landscape(p, 128, 80, 1));
                }
                a.draw(p, area, hits)
            });
        }
    }
}
