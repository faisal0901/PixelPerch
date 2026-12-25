//! The pieces the Agent tab is put together from: files that go along, the
//! user's bubbles, steps and what they changed, and a step on the closed island.

use std::path::{Path, PathBuf};

use windows::Foundation::Numerics::Vector2;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::Graphics::DirectWrite::IDWriteTextLayout;

use super::files;
use super::stream::{self, Kind, Mark, State, Step};
use crate::config::{Rgba, Theme};
use crate::layout::RectF;
use crate::panels::Live;
use crate::ui::painter::{Align, Painter, TextStyle};

pub const GREEN: Rgba = Rgba(0x30, 0xD1, 0x58, 0xFF);
pub const RED: Rgba = Rgba(0xFF, 0x69, 0x61, 0xFF);
pub const ORANGE: Rgba = Rgba(0xFF, 0xB3, 0x40, 0xFF);
const BLUE: Rgba = Rgba(0x5E, 0xB0, 0xFF, 0xFF);
const PURPLE: Rgba = Rgba(0xC2, 0x9B, 0xFF, 0xFF);
/// Claude's own colour, for what is Claude's and what has the keyboard.
pub const CLAY: Rgba = Rgba(0xF0, 0x9A, 0x7C, 0xFF);
const INK: Rgba = Rgba(0x0B, 0x0D, 0x10, 0xFF);
const PAPER: Rgba = Rgba(0xE6, 0xEA, 0xEE, 0xFF);
const WHITE: Rgba = Rgba(0xFF, 0xFF, 0xFF, 0xFF);

/// The words of the chat.
pub const SAID: f32 = 14.0;
/// Files that go along: in the box, and above a bubble.
pub const TILE_H: f32 = 48.0;
const SENT_H: f32 = 40.0;
const TILES_APART: f32 = 8.0;
/// So far a tile's button reaches over its corner.
pub const OVER: f32 = 6.0;
/// Pictures inside a bubble, no more than this many.
const PIC: f32 = 30.0;
const MOST_PICS: usize = 3;
const BUBBLE_R: f32 = 17.0;
/// The corner of a bubble that points to who said it.
const TAIL_R: f32 = 6.0;
/// Below everything in the chat.
pub const APART: f32 = 8.0;
/// More of the user's own words than this are not shown again.
const MOST_YOU: usize = 600;
pub const STEP_H: f32 = 22.0;
pub const CODE_H: f32 = 18.0;

pub const GLYPH_TEAM: char = '\u{E902}';
/// The members of a team, one after the other.
pub const COLORS: [Rgba; 5] = [Rgba(0x7C, 0xC0, 0xFF, 0xFF), Rgba(0x7F, 0xE0, 0xA0, 0xFF), Rgba(0xCD, 0xB0, 0xFF, 0xFF), Rgba(0xFF, 0xCF, 0x70, 0xFF), Rgba(0xFF, 0x9F, 0xB4, 0xFF)];
const GLYPH_AWAY: char = '\u{E711}';

pub fn faint(c: Rgba, a: u8) -> Rgba {
    Rgba(c.0, c.1, c.2, a)
}

/// The theme's own ground, solid and a little lighter: for what lies over
/// other things.
pub fn raised(t: &Theme) -> Rgba {
    let mix = |a: u8, b: u8| (f32::from(a) * 0.86 + f32::from(b) * 0.14) as u8;
    Rgba(mix(t.tint.0, t.text.0), mix(t.tint.1, t.text.1), mix(t.tint.2, t.text.2), 0xFF)
}

/// How wide and tall some words came out, in whole DIPs: what stands below
/// them stays sharp.
pub fn measure(lines: &IDWriteTextLayout) -> (f32, f32) {
    let mut m = Default::default();
    if unsafe { lines.GetMetrics(&mut m) }.is_ok() { (m.width.ceil(), m.height.ceil()) } else { (0.0, 0.0) }
}

/// A file or picture that goes along, as it is shown.
#[derive(Clone, Debug, PartialEq)]
pub struct Chip {
    pub n: u64,
    pub name: String,
    /// Where the copy is, once there is one, or why there is none.
    pub copy: Option<Result<PathBuf, String>>,
    pub bytes: u64,
    pub thumb: Option<ID2D1Bitmap1>,
}

impl Chip {
    pub fn file(&self) -> Option<&Path> {
        self.copy.as_ref()?.as_ref().ok().map(PathBuf::as_path)
    }

    pub fn trouble(&self) -> Option<&str> {
        self.copy.as_ref()?.as_ref().err().map(String::as_str)
    }

    /// The line below its name.
    fn about(&self) -> String {
        match &self.copy {
            None => "Menyalin…".into(),
            Some(Err(why)) => why.clone(),
            Some(Ok(_)) => size(self.bytes),
        }
    }
}

fn size(bytes: u64) -> String {
    let kb = bytes as f64 / 1024.0;
    if kb < 1000.0 { format!("{} KB", kb.ceil()) } else { format!("{:.1} MB", kb / 1024.0).replace('.', ",") }
}

/// What the badge of a file says, and its colour.
fn badge(name: &str) -> (String, Rgba) {
    let kind = Path::new(name).extension().map(|x| x.to_string_lossy().to_uppercase()).filter(|x| x.len() <= 4).unwrap_or_else(|| "FILE".into());
    let color = match kind.as_str() {
        "XLSX" | "XLS" | "CSV" => Rgba(0x1F, 0x7A, 0x4D, 0xFF),
        "PDF" => Rgba(0xB3, 0x37, 0x2F, 0xFF),
        "DOCX" | "DOC" => Rgba(0x2B, 0x5F, 0xAE, 0xFF),
        "PPTX" | "PPT" => Rgba(0xB5, 0x52, 0x2B, 0xFF),
        _ => Rgba(0x52, 0x5E, 0x6B, 0xFF),
    };
    (kind, color)
}

const NAME: TextStyle = TextStyle { size: 12.5, weight: 600, color: WHITE, align: Align::Left, ellipsis: true, mono: false };
const ABOUT: TextStyle = TextStyle { size: 11.5, weight: 400, color: WHITE, align: Align::Left, ellipsis: true, mono: false };

fn tile_w(p: &Painter, c: &Chip, h: f32) -> f32 {
    if c.thumb.is_some() {
        return h;
    }
    let words = p.text_width(&c.name, &NAME).max(p.text_width(&c.about(), &ABOUT)).ceil() + 1.0;
    // Why it can't go along is worth more room than a name.
    h + 1.0 + words.min(if c.trouble().is_some() { 150.0 } else { 112.0 }) + 14.0
}

fn draw_tile(p: &mut Painter, c: &Chip, r: RectF) {
    let theme = p.theme.clone();
    if let Some(bmp) = &c.thumb {
        return p.image(bmp, r, 11.0);
    }
    p.round_rect(r, 11.0, faint(theme.text, 0x18));
    let side = r.h - 16.0;
    let mark = RectF { x: r.x + 8.0, y: r.y + 8.0, w: side, h: side };
    let (kind, color) = badge(&c.name);
    if c.trouble().is_some() {
        p.round_rect(mark, 8.0, faint(ORANGE, 0x30));
        p.icon('\u{E7BA}', mark, 14.0, ORANGE);
    } else {
        p.round_rect(mark, 8.0, color);
        p.text(&kind, mark, &TextStyle { size: if side > 28.0 { 10.0 } else { 8.0 }, weight: 700, color: WHITE, align: Align::Center, ..NAME });
    }
    let words = RectF { x: r.x + r.h + 1.0, w: r.w - r.h - 13.0, y: r.y + r.h / 2.0 - 16.0, h: 17.0 };
    p.text(&c.name, words, &TextStyle { color: theme.text, ..NAME });
    p.text(&c.about(), RectF { y: words.y + 16.0, h: 15.0, ..words }, &TextStyle { color: if c.trouble().is_some() { ORANGE } else { theme.subtext }, ..ABOUT });
}

/// Files side by side in `r`: from the left with a button on each to leave it
/// out (its number and place are given back), or `sent`, from the right. What
/// has no room is counted at the end.
pub fn draw_tiles(p: &mut Painter, chips: &[Chip], r: RectF, sent: bool) -> Vec<(u64, RectF)> {
    const COUNT: f32 = 30.0;
    let theme = p.theme.clone();
    let widths: Vec<f32> = chips.iter().map(|c| tile_w(p, c, r.h)).collect();
    let wide = |n: usize| widths[..n].iter().map(|w| w + TILES_APART).sum::<f32>() - TILES_APART + if n < chips.len() { TILES_APART + COUNT } else { 0.0 };
    let n = (1..=chips.len()).rev().find(|n| wide(*n) <= r.w - OVER).unwrap_or(1);
    let mut x = if sent { r.x + r.w - wide(n) } else { r.x };
    let mut aways = Vec::new();
    for (c, w) in chips.iter().zip(&widths).take(n) {
        let b = RectF { x, w: w.min(r.w - OVER), ..r };
        x += w + TILES_APART;
        draw_tile(p, c, b);
        if !sent {
            let (cx, cy) = (b.x + b.w - 3.0, b.y + 4.0);
            p.circle(cx, cy, 9.5, raised(&theme));
            p.circle(cx, cy, 8.0, PAPER);
            let away = RectF { x: cx - 9.0, y: cy - 9.0, w: 18.0, h: 18.0 };
            p.icon(GLYPH_AWAY, away, 7.5, INK);
            aways.push((c.n, away));
        }
    }
    if n < chips.len() {
        p.text(&format!("+{}", chips.len() - n), RectF { x, w: COUNT, ..r }, &TextStyle { color: theme.subtext, align: Align::Center, ..NAME });
    }
    aways
}

/// What the user wrote and what goes along.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Message {
    pub words: String,
    pub files: Vec<Chip>,
}

impl From<&str> for Message {
    fn from(s: &str) -> Self {
        Message { words: s.into(), files: Vec::new() }
    }
}

impl Message {
    /// As the agent gets it.
    pub fn prompt(&self) -> String {
        let words = if self.words.is_empty() { "Lihat file terlampir." } else { &self.words };
        let files: Vec<String> = self.files.iter().filter_map(Chip::file).map(files::mention).collect();
        if files.is_empty() { words.into() } else { format!("{words}\n\nFile terlampir:\n{}", files.join("\n")) }
    }
}

/// The user's message, laid out at the right: a few pictures stand beside the
/// words, any other files above them.
pub struct Bubble<'a> {
    m: &'a Message,
    pics: bool,
    /// With their width and height.
    words: Option<(IDWriteTextLayout, f32, f32)>,
}

impl<'a> Bubble<'a> {
    /// For a chat `w` wide.
    pub fn new(p: &Painter, m: &'a Message, w: f32) -> Bubble<'a> {
        let mut words: String = m.words.chars().take(MOST_YOU).collect();
        if words.len() < m.words.len() {
            words.push('…');
        }
        let pics = !words.is_empty() && !m.files.is_empty() && m.files.len() <= MOST_PICS && m.files.iter().all(|f| f.thumb.is_some());
        let room = w * 0.8 - 28.0 - if pics { m.files.len() as f32 * (PIC + 5.0) } else { 0.0 };
        let lines = if words.is_empty() { None } else { p.lines(&words, room, &TextStyle { size: SAID, ..TextStyle::default() }) };
        let words = lines.map(|l| {
            let (wide, h) = measure(&l);
            // One more, or the last word may go to another line.
            let _ = unsafe { l.SetMaxWidth(wide + 1.0) };
            (l, wide + 1.0, h)
        });
        Bubble { m, pics, words }
    }

    fn files_h(&self) -> f32 {
        if self.pics || self.m.files.is_empty() { 0.0 } else { SENT_H + 6.0 }
    }

    fn box_h(&self) -> f32 {
        self.words.as_ref().map_or(0.0, |w| if self.pics { w.2.max(PIC) + 12.0 } else { w.2 + 14.0 })
    }

    pub fn h(&self) -> f32 {
        self.files_h() + self.box_h() + APART
    }

    /// `queued`: it waits for its turn.
    pub fn draw(&self, p: &mut Painter, row: RectF, queued: bool) {
        let theme = p.theme.clone();
        if self.files_h() > 0.0 {
            draw_tiles(p, &self.m.files, RectF { h: SENT_H, ..row }, true);
        }
        let Some((lines, words_w, words_h)) = &self.words else { return };
        let pics = if self.pics { self.m.files.len() as f32 * (PIC + 5.0) + 4.0 } else { 0.0 };
        let (left, h) = (if self.pics { 6.0 } else { 14.0 }, self.box_h());
        let w = left + pics + words_w + 14.0;
        let b = RectF { x: row.x + row.w - w, y: row.y + self.files_h(), w, h };
        tailed(p, b, faint(theme.text, if queued { 0x14 } else { 0x2C }));
        if self.pics {
            for (i, f) in self.m.files.iter().enumerate() {
                if let Some(bmp) = &f.thumb {
                    p.image(bmp, RectF { x: b.x + 6.0 + i as f32 * (PIC + 5.0), y: b.y + (h - PIC) / 2.0, w: PIC, h: PIC }, 10.0);
                }
            }
        }
        let color = if queued { theme.subtext } else { theme.text };
        p.draw_lines(lines, b.x + left + pics, b.y + ((h - words_h) / 2.0).round(), color);
        if queued {
            p.text("antre", RectF { x: b.x - 46.0, w: 40.0, ..b }, &TextStyle { color: theme.subtext, align: Align::Right, ..ABOUT });
        }
    }
}

/// A box with round corners, the lower right one less so.
fn tailed(p: &mut Painter, r: RectF, c: Rgba) {
    const STEPS: usize = 8;
    let round = BUBBLE_R.min(r.h / 2.0);
    let (x2, y2) = (r.x + r.w, r.y + r.h);
    // Each corner: the middle of its arc, how round, and where the arc begins
    // (in quarter turns from the right, clockwise).
    let corners = [(r.x + round, r.y + round, round, 2.0), (x2 - round, r.y + round, round, 3.0), (x2 - TAIL_R, y2 - TAIL_R, TAIL_R, 0.0), (r.x + round, y2 - round, round, 1.0)];
    let pts: Vec<Vector2> = corners
        .iter()
        .flat_map(|(cx, cy, k, from)| {
            (0..=STEPS).map(move |i| {
                let a = (from + i as f32 / STEPS as f32) * std::f32::consts::FRAC_PI_2;
                Vector2 { x: cx + k * a.cos(), y: cy + k * a.sin() }
            })
        })
        .collect();
    p.fill_polygon(&pts, c);
}

/// A member's face: the first letter of the name on its colour.
pub fn draw_face(p: &mut Painter, x: f32, y: f32, side: f32, letter: &str, c: Rgba) {
    p.circle(x + side / 2.0, y + side / 2.0, side / 2.0, c);
    p.text(letter, RectF { x, y, w: side, h: side }, &TextStyle { size: (side * 0.52).round(), weight: 700, color: INK, align: Align::Center, ..NAME });
}

/// Faces that overlap a little, on `back`; how wide that came out.
pub fn draw_faces(p: &mut Painter, x: f32, y: f32, side: f32, faces: &[(String, Rgba)], back: Rgba) -> f32 {
    let step = side - 5.0;
    for (i, (letter, c)) in faces.iter().enumerate() {
        let x = x + i as f32 * step;
        p.circle(x + side / 2.0, y + side / 2.0, side / 2.0 + 2.0, back);
        draw_face(p, x, y, side, letter, *c);
    }
    if faces.is_empty() { 0.0 } else { faces.len() as f32 * step + 5.0 }
}

pub fn look(k: Kind) -> (char, Rgba) {
    match k {
        Kind::Read => ('\u{E8A5}', BLUE),
        Kind::Search => ('\u{E721}', PURPLE),
        Kind::Edit => ('\u{E70F}', GREEN),
        Kind::Command => ('\u{E756}', ORANGE),
        Kind::Web => ('\u{E774}', BLUE),
        Kind::Other => ('\u{E945}', PURPLE),
    }
}

/// Steps in a few words ("Baca 2 file, edit 1 file"), and what went wrong.
pub fn summary(steps: &[&Step]) -> (String, String) {
    let of = |k: Kind| steps.iter().filter(move |s| s.kind == k);
    // The same file twice is one file.
    let files = |k: Kind| of(k).map(|s| s.what.as_str()).collect::<std::collections::BTreeSet<_>>().len();
    let said: Vec<String> = [
        (files(Kind::Read), "baca {} file"),
        (of(Kind::Search).count(), "cari {} kali"),
        (files(Kind::Edit), "edit {} file"),
        (of(Kind::Command).count(), "jalanin {} perintah"),
        (of(Kind::Web).count(), "buka web {} kali"),
        (of(Kind::Other).count(), "{} langkah lain"),
    ]
    .iter()
    .filter(|(n, _)| *n > 0)
    .map(|(n, words)| words.replace("{}", &n.to_string()))
    .collect();
    let said = said.join(", ");
    let mut letters = said.chars();
    let said = letters.next().map_or(String::new(), |c| c.to_uppercase().chain(letters).collect());
    let count = |state: State| steps.iter().filter(|s| s.state == state).count();
    let wrong: Vec<String> = [(State::Refused, "butuh izin"), (State::Declined, "lu tolak"), (State::Failed, "gagal")]
        .into_iter()
        .map(|(state, words)| (count(state), words))
        .filter(|(n, _)| *n > 0)
        .map(|(n, words)| format!("{n} {words}"))
        .collect();
    (said, wrong.join(", "))
}

/// One step on a line: what it does, with what, and how it went at the right.
pub fn draw_step(p: &mut Painter, r: RectF, s: &Step) {
    let theme = p.theme.clone();
    let (glyph, tint) = look(s.kind);
    p.icon(glyph, RectF { w: 16.0, ..r }, 13.0, tint);
    let bold = TextStyle { size: 13.0, weight: 600, color: theme.text, ..TextStyle::default() };
    let w = p.text_width(&s.verb, &bold).min(150.0) + 1.0;
    p.text(&s.verb, RectF { x: r.x + 24.0, w, ..r }, &bold);
    let mut end = r.x + r.w;
    let mut right = |p: &mut Painter, words: &str, c: Rgba| {
        if words.is_empty() {
            return;
        }
        let st = TextStyle { size: 12.5, weight: 600, color: c, ..TextStyle::default() };
        let w = p.text_width(words, &st).ceil() + 1.0;
        p.text(words, RectF { x: end - w, w, ..r }, &st);
        end -= w + 8.0;
    };
    match s.state {
        State::Refused => right(p, "Butuh izin", ORANGE),
        State::Declined => right(p, "Lu tolak", ORANGE),
        State::Failed => right(p, "Gagal", RED),
        State::Running if s.kind == Kind::Command => right(p, "berjalan", theme.subtext),
        _ => {}
    }
    right(p, &s.meta, theme.subtext);
    if s.diff.removed > 0 {
        right(p, &format!("-{}", s.diff.removed), RED);
    }
    if s.diff.added > 0 {
        right(p, &format!("+{}", s.diff.added), GREEN);
    }
    let x = r.x + 24.0 + w + 8.0;
    p.text(&s.what, RectF { x, w: (end - x).max(0.0), ..r }, &TextStyle { size: 12.5, mono: true, color: theme.subtext, ..TextStyle::default() });
}

/// Lines of a change or of what a command said, from the top of `r` down.
pub fn draw_code(p: &mut Painter, r: RectF, lines: &[stream::Line]) {
    let theme = p.theme.clone();
    for (n, (mark, text)) in lines.iter().enumerate() {
        let line = RectF { y: r.y + n as f32 * CODE_H, h: CODE_H, ..r };
        let (sign, tint) = match mark {
            Mark::Added => ("+", Some(GREEN)),
            Mark::Removed => ("-", Some(RED)),
            Mark::Plain => ("", None),
        };
        if let Some(c) = tint {
            p.round_rect(line, 0.0, faint(c, 0x28));
        }
        let st = TextStyle { size: 12.0, mono: true, color: theme.text, ..TextStyle::default() };
        p.text(sign, RectF { x: line.x + 11.0, w: 12.0, ..line }, &TextStyle { color: tint.unwrap_or(theme.subtext), ..st });
        let x = if tint.is_some() { 24.0 } else { 11.0 };
        p.text(text, RectF { x: line.x + x, w: line.w - x - 8.0, ..line }, &st);
    }
}

/// The step under way on the closed island, on one line; the logo at its left
/// is a layer of its own, which Windows turns.
pub fn draw_live(p: &mut Painter, r: RectF, l: &Live, theme: &Theme) {
    let Some(d) = &l.detail else { return };
    let mut r = r;
    if !d.team.is_empty() {
        // Their faces stand where the logo would be.
        let w = draw_faces(p, r.x - 28.0, r.y + (r.h - 20.0) / 2.0, 20.0, &d.team, Rgba(theme.tint.0, theme.tint.1, theme.tint.2, 0xFF)) - 20.0;
        r = RectF { x: r.x + w, w: r.w - w, ..r };
        let st = TextStyle { size: 12.5, color: theme.subtext, align: Align::Right, ..TextStyle::default() };
        let w = p.text_width(&d.count, &st).ceil() + 1.0;
        p.text(&d.count, r, &st);
        r.w -= w + 8.0;
    }
    if d.asks {
        p.icon(super::ask::GLYPH_COMMAND, RectF { x: r.x - 28.0, w: 20.0, ..r }, 15.0, ORANGE);
    }
    let st = TextStyle { size: 13.0, weight: 600, color: theme.text, ..TextStyle::default() };
    let w = (p.text_width(&l.title, &st).ceil() + 1.0).min(r.w);
    p.text(&l.title, RectF { w, ..r }, &TextStyle { color: if d.asks { ORANGE } else { theme.text }, ..st });
    let mut end = r.x + r.w;
    for (sign, n, c) in [("-", d.removed, RED), ("+", d.added, GREEN)] {
        if n > 0 {
            let words = format!("{sign}{n}");
            let w = p.text_width(&words, &st).ceil() + 1.0;
            p.text(&words, RectF { x: end - w, w, ..r }, &TextStyle { color: c, ..st });
            end -= w + 6.0;
        }
    }
    let x = r.x + w + 8.0;
    p.text(&d.what, RectF { x, w: (end - x).max(0.0), ..r }, &TextStyle { size: 12.5, weight: 400, mono: d.team.is_empty(), color: theme.subtext, ..st });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_are_told_in_a_few_words() {
        let step = |kind, what: &str, state| Step { id: String::new(), kind, verb: String::new(), what: what.into(), meta: String::new(), diff: Default::default(), state };
        let all = [
            step(Kind::Read, "a.rs", State::Done),
            step(Kind::Read, "b.rs", State::Done),
            step(Kind::Edit, "a.rs", State::Done),
            step(Kind::Edit, "a.rs", State::Failed),
            step(Kind::Command, "cargo test", State::Refused),
            step(Kind::Command, "cargo run", State::Declined),
        ];
        let of = |n: usize| summary(&all[..n].iter().collect::<Vec<_>>());
        assert_eq!(of(1), ("Baca 1 file".into(), String::new()));
        assert_eq!(of(5), ("Baca 2 file, edit 1 file, jalanin 1 perintah".into(), "1 butuh izin, 1 gagal".into()));
        assert_eq!(of(6).1, "1 butuh izin, 1 lu tolak, 1 gagal");
        assert_eq!(of(0), (String::new(), String::new()));
    }

    #[test]
    fn a_file_says_its_kind_and_size() {
        assert_eq!((size(1), size(84 * 1024), size(3 * 1024 * 1024 / 2)), ("1 KB".into(), "84 KB".into(), "1,5 MB".into()));
        assert_eq!((badge("a.xlsx").0, badge("b").0, badge("c.gitignore").0), ("XLSX".into(), "FILE".into(), "FILE".into()));
    }
}
