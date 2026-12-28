//! The HP tab: the code to scan, where to drop files for the phone, and what
//! came from it. And the popup in which somebody says yes to a phone.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use windows::Win32::UI::Shell::{FOLDERID_Downloads, KF_FLAG_DEFAULT, SHGetKnownFolderPath};

use super::qr::{self, Code};
use super::server::{Door, Offer, What};
use super::{Batch, News, drop, lan};
use crate::clipboard::secret::protect;
use crate::clipboard::watch::{Payload, read_text, write};
use crate::config::{Rgba, data_dir};
use crate::events::{AppEvent, EventSender};
use crate::layout::RectF;
use crate::panels::{Ctx, Panel, PanelId};
use crate::popups::PopupKind;
use crate::search::shell::show_in_folder;
use crate::settings::widgets::{SWITCH_W, switch};
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, Painter, TextStyle};
use crate::{kept, log, net};

#[derive(Clone, Debug, PartialEq)]
pub enum SendAction {
    /// To the question with this number.
    Answer(u64, bool),
    /// Pick files in Windows' dialog.
    Pick,
    /// What is on the clipboard goes to the phone.
    Clipboard,
    /// Show the last file of that batch where it is.
    Show(u64),
    TakeBack(u64),
    /// The code again, and back to the files.
    Code,
    Remember,
    /// Try once more (there was no network).
    Again,
}

const HEAD: f32 = 30.0;
const GAP: f32 = 8.0;
const DROP_H: f32 = 64.0;
const ROW: f32 = 40.0;
const PRESS_H: f32 = 30.0;
const RADIUS: f32 = 14.0;
/// The light edge a code needs around it, in its own dots.
const QUIET: usize = 3;
/// Batches listed.
const MOST: usize = 20;
/// Turning past the tab opens nothing: Windows' firewall would ask about it.
const SETTLED: Duration = Duration::from_millis(450);
/// How long it is looked for the network at the start of Windows.
const TRIES: u32 = 60;

const GLYPH_PHONE: char = '\u{E8EA}';
const GLYPH_UP: char = '\u{E898}';
const GLYPH_DOWN: char = '\u{E896}';
const GLYPH_DONE: char = '\u{E73E}';
const GLYPH_CUT: char = '\u{E7BA}';
const GLYPH_FOLDER: char = '\u{E8B7}';
const GLYPH_REMOVE: char = '\u{E711}';
const GLYPH_CODE: char = '\u{ED14}';
const GLYPH_PASTE: char = '\u{E77F}';

const BLUE: Rgba = Rgba(0x0A, 0x6C, 0xDB, 0xFF);
const WHITE: Rgba = Rgba(0xFF, 0xFF, 0xFF, 0xFF);
const BLACK: Rgba = Rgba(0x0B, 0x0D, 0x10, 0xFF);
const GREEN: Rgba = Rgba(0x4C, 0xD9, 0x7B, 0xFF);
const ORANGE: Rgba = Rgba(0xFF, 0x9F, 0x0A, 0xFF);

/// Kept while phones are remembered, sealed for this Windows account: whoever
/// has the token may come in.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Known {
    token: Option<String>,
    phones: HashSet<String>,
}

fn known_file() -> PathBuf {
    data_dir().join("hp.dat")
}

impl Known {
    fn load() -> Known {
        std::fs::read(known_file()).ok().and_then(|b| protect(&b, false)).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    fn save(&self) {
        let sealed = serde_json::to_vec(self).ok().and_then(|b| protect(&b, true));
        if let Some(Err(e)) = sealed.map(|b| kept::write_plain(&known_file(), &b)) {
            log::debug(&format!("keeping the phones failed: {e}"));
        }
    }

    fn forget() {
        let _ = std::fs::remove_file(known_file());
    }
}

/// What a phone wants to send.
#[derive(Clone, Debug, PartialEq)]
pub struct Ask {
    pub id: u64,
    pub files: u32,
    pub bytes: u64,
}

impl Ask {
    pub fn title(&self) -> String {
        match self.files {
            0 => "HP mau kirim teks".into(),
            n => format!("HP mau kirim {n} file"),
        }
    }

    pub fn detail(&self) -> String {
        match self.files {
            0 => "Langsung tersalin, tinggal tempel".into(),
            _ => format!("{}, masuk ke folder Download", size(self.bytes)),
        }
    }
}

/// "12,4 MB".
fn size(n: u64) -> String {
    let f = n as f64;
    match n {
        0..1_000 => format!("{n} B"),
        0..1_000_000 => format!("{:.0} KB", f / 1e3),
        0..1_000_000_000 => format!("{:.1} MB", f / 1e6).replace('.', ","),
        _ => format!("{:.2} GB", f / 1e9).replace('.', ","),
    }
}

fn faint(c: Rgba, a: u8) -> Rgba {
    Rgba(c.0, c.1, c.2, a)
}

/// A test's door is on this PC alone, where the firewall asks nobody, and what
/// comes through it doesn't go among the user's downloads.
#[cfg(test)]
pub static TEST_ADDRESS: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

fn address() -> Option<std::net::Ipv4Addr> {
    if cfg!(test) { Some(std::net::Ipv4Addr::LOCALHOST) } else { lan::address() }
}

/// Download\Dari HP, wherever the user has put Download.
pub fn folder() -> Option<PathBuf> {
    if cfg!(test) {
        return Some(std::env::temp_dir().join(format!("pixelperch-dari-hp-{}", std::process::id())));
    }
    unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const _));
        Some(Path::new(&s?).join("Dari HP"))
    }
}

#[derive(Default)]
pub struct SendPanel {
    door: Option<Door>,
    code: Option<Code>,
    /// A phone has opened the page since the door is open.
    came: bool,
    show_code: bool,
    open: bool,
    asks: Vec<Ask>,
    batches: Vec<Batch>,
    offers: Vec<Offer>,
    remember: bool,
    dragged: bool,
    trouble: Option<String>,
    popups: Vec<PopupKind>,
    scroll: f32,
    /// The door opens once somebody has stayed on the tab since then.
    waits: Option<(Instant, EventSender)>,
}

/// One line of the list.
struct Line {
    glyph: char,
    color: Rgba,
    name: String,
    detail: String,
    /// How much is there, while it is on its way.
    part: Option<f32>,
    does: Option<(char, SendAction)>,
}

impl SendPanel {
    pub fn new() -> Self {
        Self::default()
    }

    /// Opens the door, if there is a network to open it on.
    fn start(&mut self, tx: &EventSender) {
        if self.door.is_some() {
            return;
        }
        self.waits = None;
        let (Some(at), Some(dir)) = (address(), folder()) else {
            self.trouble = Some("PC lagi nggak di WiFi atau LAN".into());
            return;
        };
        let known = if self.remember { Known::load() } else { Known::default() };
        match Door::open(at, dir, known.token, known.phones, tx.clone()) {
            Ok(d) => {
                self.trouble = None;
                self.code = qr::encode(&d.address());
                #[cfg(test)]
                TEST_ADDRESS.lock().unwrap().clone_from(&d.address());
                d.watched(self.open, self.remember);
                self.door = Some(d);
                self.keep();
            }
            Err(e) => {
                log::debug(&format!("phone door: {e}"));
                self.trouble = Some("Nggak bisa nerima HP sekarang".into());
            }
        }
    }

    /// Closed, with all that belonged to it.
    fn stop(&mut self) {
        self.door = None;
        self.code = None;
        self.came = false;
        self.show_code = false;
        self.asks.clear();
        self.offers.clear();
        self.set_drop();
    }

    fn keep(&self) {
        if let Some(d) = self.door.as_ref().filter(|_| self.remember) {
            Known { token: Some(d.token().into()), phones: d.welcome() }.save();
        }
    }

    fn set_drop(&self) {
        drop::set_phone(self.came);
    }

    fn set_remember(&mut self, on: bool, tx: &EventSender) {
        if self.remember == on {
            return;
        }
        self.remember = on;
        if on {
            self.start(tx);
            self.keep();
            if let Some(d) = &self.door {
                d.watched(self.open, true);
            } else if !self.open {
                wait_for_network(tx.clone());
            }
        } else {
            // Those that knew the way have to scan again.
            Known::forget();
            self.stop();
            if self.open {
                self.start(tx);
            }
        }
    }

    fn give(&mut self, files: &[String], ctx: &Ctx) {
        self.start(ctx.tx);
        let Some(d) = &self.door else { return };
        if d.offer_files(files) > 0 {
            self.trouble = Some("Folder belum bisa dikirim, jadiin zip dulu".into());
        }
        self.offers = d.offers();
        // Without a phone there is the code to scan first.
        self.show_code = false;
    }

    fn lines(&self) -> Vec<Line> {
        let files = |n: u32| if n == 1 { "1 file".to_string() } else { format!("{n} file") };
        let came = self.batches.iter().rev().map(|b| {
            let whole = b.done == b.files;
            let (glyph, color, detail) = match (whole, b.cut) {
                (true, _) => (GLYPH_DONE, GREEN, format!("Dari HP, {}", size(b.bytes))),
                (_, true) => (GLYPH_CUT, ORANGE, format!("Terputus, {} dari {} masuk", b.done, b.files)),
                _ => (GLYPH_DOWN, BLUE, format!("{} dari {}", size(b.got), size(b.bytes))),
            };
            let name = match &b.last {
                Some(p) if b.files == 1 => p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                _ => files(b.files),
            };
            let part = (!whole && !b.cut).then(|| b.got as f32 / b.bytes.max(1) as f32);
            Line { glyph, color, name, detail, part, does: b.last.is_some().then_some((GLYPH_FOLDER, SendAction::Show(b.id))) }
        });
        let gone = self.offers.iter().map(|o| {
            let text = matches!(o.what, What::Text(_));
            let (glyph, color) = if o.taken { (GLYPH_DONE, GREEN) } else { (GLYPH_UP, BLUE) };
            let detail = match (o.taken, text) {
                (true, _) => "Udah diambil HP".into(),
                (_, true) => "Teks, buka di HP".into(),
                _ => format!("{}, nunggu diambil di HP", size(o.size)),
            };
            Line { glyph, color, name: o.name.clone(), detail, part: None, does: Some((GLYPH_REMOVE, SendAction::TakeBack(o.id))) }
        });
        gone.chain(came).collect()
    }

    fn draw_code(&self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let stands = crate::layout::stands(area);
        let side = if stands { area.w.min(area.h * 0.5).min(210.0) } else { area.h.min(196.0) };
        let box_ = RectF { x: if stands { area.x + (area.w - side) / 2.0 } else { area.x }, y: area.y, w: side, h: side };
        match &self.code {
            Some(c) => {
                p.round_rect(box_, 16.0, WHITE);
                draw_dots(p, box_, c);
            }
            // It is there in a moment.
            None => p.round_rect(box_, 16.0, faint(theme.text, 0x1A)),
        }
        let text = if stands { RectF { y: box_.y + side + 14.0, h: area.h - side - 14.0, ..area } } else { RectF { x: box_.x + side + 20.0, w: area.w - side - 20.0, ..area } };
        let big = TextStyle { size: 17.0, weight: 700, color: theme.text, ..TextStyle::default() };
        let words = TextStyle { size: 12.0, color: faint(theme.text, 0xCC), ..TextStyle::default() };
        let mut y = text.y + if stands { 0.0 } else { 6.0 };
        p.text("Scan pakai kamera HP", RectF { y, h: 24.0, ..text }, &big);
        y += 30.0;
        for line in ["Halamannya kebuka di browser HP.", "Nggak perlu pasang aplikasi.", "HP dan PC di WiFi yang sama."] {
            p.text(line, RectF { y, h: 17.0, ..text }, &words);
            y += 18.0;
        }
        y += 6.0;
        p.text("Nggak kebuka? Izinin PixelPerch di Firewall.", RectF { y, h: 16.0, ..text }, &TextStyle { size: 11.0, color: theme.subtext, ..words });
        let foot = RectF { y: (text.y + text.h - PRESS_H).max(y + 20.0), h: PRESS_H, ..text };
        self.draw_remember(p, foot, hits);
        if self.came {
            press(p, RectF { x: foot.x + foot.w - 74.0, w: 74.0, ..foot }, "Kembali", false, SendAction::Code, hits);
        }
    }

    fn draw_remember(&self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let st = TextStyle { size: 12.0, weight: 600, color: p.theme.text, ..TextStyle::default() };
        let w = p.text_width("Ingat HP ini", &st).ceil() + 1.0;
        switch(p, r.x + SWITCH_W, r.y + r.h / 2.0, self.remember);
        p.text("Ingat HP ini", RectF { x: r.x + SWITCH_W + 10.0, w, ..r }, &st);
        hits.push(HitRegion { rect: RectF { w: SWITCH_W + 10.0 + w, ..r }, action: Action::Send(SendAction::Remember), drag: false });
    }

    fn draw_files(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let head = RectF { h: HEAD, ..area };
        let title = TextStyle { size: 13.5, weight: 600, color: theme.text, ..TextStyle::default() };
        p.icon(GLYPH_PHONE, RectF { w: 20.0, ..head }, 16.0, GREEN);
        p.text("HP tersambung", RectF { x: head.x + 28.0, w: head.w - 70.0, ..head }, &title);
        let code = RectF { x: head.x + head.w - 34.0, w: 34.0, ..head };
        p.icon(GLYPH_CODE, code, 15.0, theme.text);
        hits.push(HitRegion { rect: code, action: Action::Send(SendAction::Code), drag: false });

        let zone = RectF { y: area.y + HEAD + 4.0, h: DROP_H, ..area };
        match self.asks.first() {
            Some(a) => draw_question(p, zone, a, hits),
            None => self.draw_drop(p, zone, hits),
        }
        let list = RectF { y: zone.y + zone.h + GAP, h: area.y + area.h - zone.y - zone.h - GAP, ..area };
        let lines = self.lines();
        if lines.is_empty() {
            let st = TextStyle { size: 12.0, color: theme.subtext, align: Align::Center, ..TextStyle::default() };
            p.text("File dari HP masuk ke Download, folder Dari HP", RectF { h: ROW, ..list }, &st);
            return;
        }
        let all = lines.len() as f32 * ROW;
        self.scroll = self.scroll.min(all - list.h).max(0.0);
        crate::ui::scroll::report(list, self.scroll, all, false, ROW);
        p.push_clip(list);
        for (i, l) in lines.iter().enumerate() {
            let r = RectF { y: list.y + i as f32 * ROW - self.scroll, h: ROW, ..list };
            if r.y + r.h > list.y && r.y < list.y + list.h {
                draw_line(p, r, l, list, hits);
            }
        }
        p.pop_clip();
    }

    fn draw_drop(&self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        p.round_rect(r, RADIUS, if self.dragged { faint(BLUE, 0x70) } else { faint(theme.text, 0x1A) });
        p.round_rect_stroke(r.inset(0.75), RADIUS - 0.75, 1.5, if self.dragged { BLUE } else { faint(theme.text, 0x3A) });
        hits.push(HitRegion { rect: r, action: Action::Send(SendAction::Pick), drag: false });
        let icon = RectF { x: r.x + 14.0, y: r.y + (r.h - 36.0) / 2.0, w: 36.0, h: 36.0 };
        p.round_rect(icon, 11.0, BLUE);
        p.icon(GLYPH_UP, icon, 17.0, WHITE);
        let paste = "Kirim clipboard";
        let st = TextStyle { size: 11.5, weight: 600, color: theme.text, align: Align::Center, ..TextStyle::default() };
        let wide = r.w > 330.0;
        let w = if wide { p.text_width(paste, &st).ceil() + 26.0 } else { 38.0 };
        let b = RectF { x: r.x + r.w - 12.0 - w, y: r.y + (r.h - PRESS_H) / 2.0, w, h: PRESS_H };
        let text = RectF { x: icon.x + icon.w + 12.0, w: b.x - icon.x - icon.w - 20.0, h: 19.0, y: r.y + r.h / 2.0 - 19.0 };
        p.text(if self.dragged { "Lepas di sini" } else { "Seret file ke sini" }, text, &TextStyle { size: 14.0, align: Align::Left, ..st });
        p.text("Atau klik buat milih", RectF { y: text.y + 20.0, h: 16.0, ..text }, &TextStyle { size: 11.5, weight: 400, color: faint(theme.text, 0xB4), align: Align::Left, ..st });
        p.round_rect(b, PRESS_H / 2.0, faint(theme.text, 0x26));
        if wide { p.text(paste, b, &st) } else { p.icon(GLYPH_PASTE, b, 14.0, theme.text) }
        hits.push(HitRegion { rect: b, action: Action::Send(SendAction::Clipboard), drag: false });
    }
}

/// The code, each dot whole pixels wide so that cameras see sharp edges.
fn draw_dots(p: &mut Painter, r: RectF, c: &Code) {
    let n = (c.size + 2 * QUIET) as f32;
    // Half a DIP is a whole pixel from 200% on, and near enough below.
    let dot = ((r.w / n) * 2.0).floor() / 2.0;
    let all = dot * c.size as f32;
    let (x0, y0) = ((r.x + (r.w - all) / 2.0).round(), (r.y + (r.h - all) / 2.0).round());
    for y in 0..c.size {
        // Runs in one piece: no hairlines between dots.
        let mut x = 0;
        while x < c.size {
            let len = (x..c.size).take_while(|x| c.dark(*x, y)).count();
            if len > 0 {
                p.round_rect(RectF { x: x0 + x as f32 * dot, y: y0 + y as f32 * dot, w: len as f32 * dot, h: dot }, 0.0, BLACK);
            }
            x += len.max(1);
        }
    }
}

fn press(p: &mut Painter, r: RectF, words: &str, main: bool, does: SendAction, hits: &mut Vec<HitRegion>) {
    let text = p.theme.text;
    p.round_rect(r, r.h / 2.0, if main { BLUE } else { faint(text, 0x2C) });
    p.text(words, r, &TextStyle { size: 12.5, weight: 600, color: if main { WHITE } else { text }, align: Align::Center, ..TextStyle::default() });
    hits.push(HitRegion { rect: r, action: Action::Send(does), drag: false });
}

/// In the tab: who wants what, and two buttons.
fn draw_question(p: &mut Painter, r: RectF, a: &Ask, hits: &mut Vec<HitRegion>) {
    let theme = p.theme.clone();
    p.round_rect(r, RADIUS, faint(BLUE, 0x50));
    let y = r.y + (r.h - PRESS_H) / 2.0;
    let yes = RectF { x: r.x + r.w - 12.0 - 72.0, y, w: 72.0, h: PRESS_H };
    let no = RectF { x: yes.x - 6.0 - 62.0, w: 62.0, ..yes };
    press(p, yes, "Terima", true, SendAction::Answer(a.id, true), hits);
    press(p, no, "Tolak", false, SendAction::Answer(a.id, false), hits);
    let text = RectF { x: r.x + 14.0, y: r.y + r.h / 2.0 - 19.0, w: no.x - r.x - 22.0, h: 19.0 };
    p.text(&a.title(), text, &TextStyle { size: 13.0, weight: 600, color: theme.text, ..TextStyle::default() });
    p.text(&if a.files > 0 { size(a.bytes) } else { "Langsung tersalin".into() }, RectF { y: text.y + 20.0, h: 16.0, ..text }, &TextStyle { size: 11.5, color: faint(theme.text, 0xCC), ..TextStyle::default() });
}

fn draw_line(p: &mut Painter, r: RectF, l: &Line, list: RectF, hits: &mut Vec<HitRegion>) {
    let theme = p.theme.clone();
    p.icon(l.glyph, RectF { w: 22.0, ..r }, 15.0, l.color);
    let end = r.x + r.w - 34.0;
    let text = RectF { x: r.x + 32.0, y: r.y + 3.0, w: end - r.x - 38.0, h: 17.0 };
    p.text(&l.name, text, &TextStyle { size: 12.5, weight: 600, color: theme.text, ..TextStyle::default() });
    let below = RectF { y: r.y + 20.0, h: 15.0, ..text };
    let st = TextStyle { size: 11.0, color: faint(theme.text, 0xB4), ..TextStyle::default() };
    match l.part {
        Some(part) => {
            let w = p.text_width(&l.detail, &st).ceil() + 2.0;
            p.text(&l.detail, RectF { w, ..below }, &st);
            p.progress(RectF { x: below.x + w + 10.0, y: below.y + 6.0, w: (below.w - w - 10.0).max(0.0), h: 4.0 }, part.clamp(0.0, 1.0), BLUE);
        }
        None => p.text(&l.detail, below, &st),
    }
    if let Some((glyph, does)) = &l.does {
        let b = RectF { x: end, y: r.y + 4.0, w: 32.0, h: 32.0 };
        p.icon(*glyph, b, 13.0, theme.text);
        // Only where it can be seen.
        if b.y + b.h > list.y && b.y < list.y + list.h {
            let top = b.y.max(list.y);
            hits.push(HitRegion { rect: RectF { y: top, h: (b.y + b.h).min(list.y + list.h) - top, ..b }, action: Action::Send(does.clone()), drag: false });
        }
    }
}

/// The popup on the closed island.
pub fn draw_popup(p: &mut Painter, r: RectF, a: &Ask, hits: &mut Vec<HitRegion>) {
    const PAD: f32 = 16.0;
    let theme = p.theme.clone();
    let icon = RectF { x: r.x + PAD, y: r.y + 16.0, w: 42.0, h: 42.0 };
    p.round_rect(icon, 13.0, BLUE);
    p.icon(GLYPH_PHONE, icon, 20.0, WHITE);
    let text = RectF { x: icon.x + icon.w + 13.0, y: icon.y + 2.0, w: r.w - 2.0 * PAD - icon.w - 13.0, h: 20.0 };
    p.text(&a.title(), text, &TextStyle { size: 14.5, weight: 600, color: theme.text, ..TextStyle::default() });
    p.text(&a.detail(), RectF { y: text.y + 21.0, h: 17.0, ..text }, &TextStyle { size: 12.0, color: faint(theme.text, 0xC0), ..TextStyle::default() });
    let (w, h) = ((r.w - 2.0 * PAD - GAP) / 2.0, 38.0);
    let no = RectF { x: r.x + PAD, y: r.y + r.h - 14.0 - h, w, h };
    press(p, no, "Tolak", false, SendAction::Answer(a.id, false), hits);
    press(p, RectF { x: no.x + w + GAP, ..no }, "Terima", true, SendAction::Answer(a.id, true), hits);
}

/// Windows has just started, and Wi-Fi may need a moment.
fn wait_for_network(tx: EventSender) {
    net::spawn("phone-network", move || {
        for _ in 0..TRIES {
            std::thread::sleep(Duration::from_secs(5));
            if address().is_some() {
                return tx.send(AppEvent::Send(News::Network));
            }
        }
    });
}

impl Panel for SendPanel {
    fn id(&self) -> PanelId {
        PanelId::Send
    }

    fn on_open(&mut self, ctx: &mut Ctx) {
        self.open = true;
        self.trouble = None;
        // At home elsewhere since: nobody can reach the old address.
        if let Some(d) = &self.door
            && !address().is_some_and(|a| d.is_at(a))
        {
            self.stop();
        }
        match &self.door {
            Some(d) => d.watched(true, self.remember),
            None => self.waits = Some((Instant::now(), ctx.tx.clone())),
        }
    }

    fn on_close(&mut self, _ctx: &mut Ctx) {
        self.open = false;
        self.waits = None;
        self.dragged = false;
        self.show_code = false;
        if let Some(d) = &self.door {
            d.watched(false, self.remember);
        }
    }

    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        if self.waits.as_ref().is_some_and(|(since, _)| since.elapsed() >= SETTLED)
            && let Some((_, tx)) = self.waits.take()
        {
            self.start(&tx);
        }
        let theme = p.theme.clone();
        // What went wrong stands at the foot, and there is room for it only then.
        let area = match &self.trouble {
            Some(t) if self.door.is_some() => {
                let st = TextStyle { size: 11.5, weight: 600, color: ORANGE, ..TextStyle::default() };
                p.text(t, RectF { y: area.y + area.h - 16.0, h: 16.0, ..area }, &st);
                RectF { h: area.h - 20.0, ..area }
            }
            _ => area,
        };
        if self.door.is_none() && self.waits.is_none() {
            let mid = area.y + area.h / 2.0;
            let st = TextStyle { size: 14.0, weight: 600, color: theme.text, align: Align::Center, ..TextStyle::default() };
            p.icon(GLYPH_PHONE, RectF { y: mid - 62.0, h: 34.0, ..area }, 27.0, theme.subtext);
            p.text(self.trouble.as_deref().unwrap_or("Nggak bisa nerima HP sekarang"), RectF { y: mid - 20.0, h: 20.0, ..area }, &st);
            press(p, RectF { x: area.x + (area.w - 110.0) / 2.0, y: mid + 12.0, w: 110.0, h: PRESS_H }, "Coba lagi", false, SendAction::Again, hits);
            return;
        }
        // Files put here before a phone has come wait for it: that needs the code.
        if self.show_code || !self.came && self.asks.is_empty() && !self.dragged {
            self.draw_code(p, area, hits);
        } else {
            self.draw_files(p, area, hits);
        }
    }

    fn on_action(&mut self, a: &Action, ctx: &mut Ctx) -> bool {
        let Action::Send(a) = a else { return false };
        self.trouble = None;
        match a {
            SendAction::Answer(id, yes) => {
                self.asks.retain(|q| q.id != *id);
                if let Some(d) = &self.door {
                    d.answer(*id, *yes);
                }
            }
            SendAction::Pick => {
                let tx = ctx.tx.clone();
                crate::tools::choose::any("Kirim ke HP", move |files| tx.send(AppEvent::Send(News::Files(files))));
            }
            SendAction::Clipboard => match (read_text(ctx.hwnd).filter(|t| !t.trim().is_empty()), &self.door) {
                (Some(t), Some(d)) => {
                    d.offer_text(t);
                    self.offers = d.offers();
                }
                _ => self.trouble = Some("Clipboard-nya nggak ada teks".into()),
            },
            SendAction::Show(id) => {
                if let Some(at) = self.batches.iter().find(|b| b.id == *id).and_then(|b| b.last.clone()) {
                    show_in_folder(&at.to_string_lossy());
                    ctx.tx.send(AppEvent::CloseIsland);
                }
            }
            SendAction::TakeBack(id) => {
                if let Some(d) = &self.door {
                    d.take_back(*id);
                    self.offers = d.offers();
                }
            }
            SendAction::Code => self.show_code = !self.show_code,
            SendAction::Remember => {
                let on = !self.remember;
                match crate::settings::edit::save_key("send", "remember", if on { "true" } else { "false" }) {
                    Ok(_) => self.set_remember(on, ctx.tx),
                    Err(e) => self.trouble = Some(e.to_string()),
                }
            }
            SendAction::Again => self.start(ctx.tx),
        }
        true
    }

    fn on_event(&mut self, e: &AppEvent, ctx: &mut Ctx) -> bool {
        if matches!(e, AppEvent::ConfigChanged) {
            self.set_remember(ctx.cfg.send.remember, ctx.tx);
        }
        let AppEvent::Send(news) = e else { return false };
        match news {
            News::Came => {
                self.came = true;
                self.show_code = false;
                self.set_drop();
            }
            News::Asked { id, files, bytes } => self.asks.push(Ask { id: *id, files: *files, bytes: *bytes }),
            News::Unasked(id) => self.asks.retain(|a| a.id != *id),
            News::Welcomed => self.keep(),
            News::Moves(b) => {
                match self.batches.iter_mut().find(|o| o.id == b.id) {
                    Some(o) => *o = b.clone(),
                    None => self.batches.push(b.clone()),
                }
                let more = self.batches.len().saturating_sub(MOST);
                self.batches.drain(..more);
                if b.done == b.files && !self.open {
                    self.popups.push(PopupKind::Note { glyph: GLYPH_PHONE, title: format!("{} file udah masuk", b.files), detail: "Di Download, folder Dari HP".into() });
                }
            }
            News::Text(t) => {
                let done = write(ctx.hwnd, Payload::Text(t)).inspect_err(|e| log::debug(&format!("text from the phone: {e}"))).is_ok();
                if !done {
                    self.trouble = Some("Teks dari HP nggak bisa disalin".into());
                }
                self.popups.push(PopupKind::Note { glyph: GLYPH_PHONE, title: if done { "Teks dari HP udah disalin" } else { "Teks dari HP nggak bisa disalin" }.into(), detail: if done { "Tinggal tempel".into() } else { "Coba kirim lagi".into() } });
            }
            News::Taken => self.offers = self.door.as_ref().map(Door::offers).unwrap_or_default(),
            News::Closed => self.stop(),
            News::Network => self.start(ctx.tx),
            News::Over { .. } => self.dragged = true,
            News::Left => self.dragged = false,
            News::Dropped { files, .. } => {
                self.dragged = false;
                self.give(files, ctx);
            }
            News::Files(files) => self.give(files, ctx),
        }
        true
    }

    fn take_popups(&mut self) -> Vec<PopupKind> {
        std::mem::take(&mut self.popups)
    }

    fn phone(&self) -> Option<Ask> {
        self.asks.first().cloned()
    }

    fn tick_ms(&self) -> Option<u32> {
        self.waits.is_some().then_some(120)
    }

    fn smooth_wheel(&self) -> bool {
        self.came && !self.show_code
    }

    fn set_scroll(&mut self, v: f32) {
        self.scroll = v;
    }

    fn on_wheel(&mut self, delta: i32) -> bool {
        self.scroll -= delta as f32 / 120.0 * ROW;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::painter::shot;

    fn panel() -> SendPanel {
        let (door, _rx, _) = super::super::server::tests::open("panel");
        let code = qr::encode("http://192.168.1.20:47110/0123456789abcdef0123456789abcdef/");
        SendPanel { door: Some(door), code, open: true, ..SendPanel::default() }
    }

    fn full() -> SendPanel {
        let b = |id, files, done, got, cut| Batch { id, files, done, bytes: 12_400_000, got, cut, last: (done > 0).then(|| PathBuf::from("C:/x/Foto liburan yang namanya panjang sekali.jpg")) };
        let o = |id, name: &str, taken, what| Offer { id, name: name.into(), size: 2_400_000, what, taken };
        SendPanel {
            came: true,
            batches: vec![b(1, 1, 1, 12_400_000, false), b(2, 5, 2, 3_000_000, true), b(3, 3, 1, 7_700_000, false)],
            offers: vec![o(8, "Tugas akhir.pdf", false, What::File("x".into())), o(9, "https://contoh.id/alamat", true, What::Text("x".into()))],
            ..panel()
        }
    }

    #[test]
    fn turning_past_the_tab_opens_no_door() {
        let dev = shot::device();
        let (tx, _rx) = EventSender::new(Default::default());
        let draw = |s: &mut SendPanel| shot::drawn(&dev, (536, 260), 1.0, (0, 0), BLACK, |p| s.draw(p, RectF { x: 16.0, y: 46.0, w: 504.0, h: 198.0 }, &mut Vec::new()));
        let mut s = SendPanel { open: true, waits: Some((Instant::now(), tx.clone())), ..SendPanel::default() };
        draw(&mut s);
        assert!(s.door.is_none() && s.tick_ms().is_some(), "it looks again");
        s.waits = Some((Instant::now() - SETTLED, tx));
        draw(&mut s);
        assert!(s.door.is_some() && s.code.is_some() && s.tick_ms().is_none());
    }

    #[test]
    fn sizes_are_written_short() {
        assert_eq!([size(950), size(12_300), size(12_400_000), size(2_340_000_000)], ["950 B", "12 KB", "12,4 MB", "2,34 GB"]);
    }

    #[test]
    fn the_tab_shows_the_code_until_a_phone_is_there() {
        let dev = shot::device();
        let acts = |s: &mut SendPanel, (w, h): (u32, u32)| {
            let mut hits = Vec::new();
            let area = RectF { x: 16.0, y: 46.0, w: w as f32 - 32.0, h: h as f32 - 62.0 };
            shot::drawn(&dev, (w, h), 1.0, (0, 0), BLACK, |p| s.draw(p, area, &mut hits));
            for x in &hits {
                assert!(x.rect.x >= area.x - 0.1 && x.rect.x + x.rect.w <= area.x + area.w + 0.1 && x.rect.y + x.rect.h <= area.y + area.h + 0.1, "{w}x{h}: {x:?}");
            }
            hits.into_iter().map(|h| h.action).collect::<Vec<_>>()
        };
        for size in [(496, 260), (536, 260), (300, 560), (300, 412)] {
            let mut s = panel();
            assert_eq!(acts(&mut s, size), [Action::Send(SendAction::Remember)]);
            s.asks.push(Ask { id: 4, files: 3, bytes: 9 });
            let asked = acts(&mut s, size);
            assert!(asked.contains(&Action::Send(SendAction::Answer(4, true))) && asked.contains(&Action::Send(SendAction::Answer(4, false))));
            let mut s = full();
            let there = acts(&mut s, size);
            assert!(there.contains(&Action::Send(SendAction::Pick)) && there.contains(&Action::Send(SendAction::Clipboard)) && there.contains(&Action::Send(SendAction::TakeBack(8))));
            s.show_code = true;
            assert_eq!(acts(&mut s, size).len(), 2, "remember, and back");
        }
    }

    #[test]
    #[ignore = "a picture for the README"]
    fn picture_send() {
        shot::tab(PanelId::Send, |p, area, hits| panel().draw(p, area, hits));
        shot::tab_as("send-files", PanelId::Send, |p, area, hits| full().draw(p, area, hits));
        shot::tab_as("send-new", PanelId::Send, |p, area, hits| SendPanel { came: true, ..panel() }.draw(p, area, hits));
        shot::tab_as("send-asked", PanelId::Send, |p, area, hits| SendPanel { asks: vec![Ask { id: 1, files: 3, bytes: 12_400_000 }], ..full() }.draw(p, area, hits));
        shot::tab_as("send-none", PanelId::Send, |p, area, hits| SendPanel { trouble: Some("PC lagi nggak di WiFi atau LAN".into()), ..SendPanel::default() }.draw(p, area, hits));
        for (name, (w, h)) in [("send-popup", crate::agent::ask::POPUP_SIZE), ("send-popup-side", crate::agent::ask::SIDE_SIZE)] {
            shot::take(name, w as u32, h as u32, |p| draw_popup(p, RectF { x: 0.0, y: 0.0, w, h }, &Ask { id: 1, files: 3, bytes: 12_400_000 }, &mut Vec::new()));
        }
    }
}
