//! The page "Jadwal mati" in Quick Controls, its button there, and the warning in
//! the last minute.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::plan::{Choice, End, How, LAST_MS, LATER_MIN, Pace, Plan, Schedule, Seen, Stage, Why, clock, left_words, time_of};
use super::watch::Watch;
use super::{News, act};
use crate::clipboard::panel::now_unix_ms;
use crate::config::Rgba;
use crate::controls::panel::CtlAction;
use crate::events::EventSender;
use crate::layout::RectF;
use crate::popups::PopupKind;
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, Painter, TextStyle};
use crate::{kept, log};

pub const GLYPH_POWER: char = '\u{E7E8}';
const GLYPH_BACK: char = '\u{E72B}';
const BLUE: Rgba = Rgba(0x0A, 0x6C, 0xDB, 0xFF);
const SKY: Rgba = Rgba(0x7D, 0xB8, 0xFF, 0xFF);
const ORANGE: Rgba = Rgba(0xFF, 0xB3, 0x40, 0xFF);
const RED: Rgba = Rgba(0xFF, 0x9F, 0x9A, 0xFF);
const CLAY: Rgba = Rgba(0xF0, 0x9A, 0x7C, 0xFF);
const WHITE: Rgba = Rgba(0xFF, 0xFF, 0xFF, 0xFF);
const HEAD: f32 = 28.0;
const SEG: f32 = 32.0;
const PRESS: f32 = 42.0;
const GAP: f32 = 8.0;
const MINUTES: [(u32, &str); 4] = [(30, "30 menit"), (60, "1 jam"), (120, "2 jam"), (180, "3 jam")];
const STEPS: [(i32, &str); 4] = [(-60, "−1 j"), (-15, "−15"), (15, "+15"), (60, "+1 j")];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OffAction {
    /// Opens the page, and closes it.
    Page,
    End(End),
    How(How),
    Minutes(u32),
    /// The time of day, so many minutes on.
    Move(i32),
    Daily,
    Start,
    Later,
    /// Not today, but the next days.
    Skip,
    Cancel,
}

/// The last minute runs: for the closed island.
#[derive(Clone, Debug, PartialEq)]
pub struct Warning {
    pub id: u64,
    pub due: i64,
    pub end: End,
    pub daily: bool,
}

impl Warning {
    pub fn title(&self) -> String {
        format!("PC {} dalam {} detik", self.end.word(), seconds(self.due - now_unix_ms()))
    }

    pub fn detail(&self) -> String {
        "Save dulu kalau ada yang belum".into()
    }
}

/// Kept in `data\jadwal.json`.
#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Kept {
    choice: Choice,
    plan: Option<Plan>,
}

fn seconds(left: i64) -> i64 {
    (left.max(0) + 999) / 1000
}

fn faint(c: Rgba, a: u8) -> Rgba {
    Rgba(c.0, c.1, c.2, a)
}

fn hit(rect: RectF, a: OffAction) -> HitRegion {
    HitRegion { rect, action: Action::Ctl(CtlAction::Off(a)), drag: false }
}

fn words(size: f32, weight: u16, color: Rgba, align: Align) -> TextStyle {
    TextStyle { size, weight: weight.into(), color, align, ..TextStyle::default() }
}

fn press(p: &mut Painter, r: RectF, says: &str, back: Rgba, ink: Rgba, a: OffAction, hits: &mut Vec<HitRegion>) {
    p.round_rect(r, 13.0, back);
    p.text(says, r, &words(13.0, 600, ink, Align::Center));
    hits.push(hit(r, a));
}

/// `n` places side by side.
fn split(r: RectF, n: usize, gap: f32) -> impl Fn(usize) -> RectF {
    let w = (r.w - (n as f32 - 1.0) * gap) / n as f32;
    move |i| RectF { x: r.x + i as f32 * (w + gap), w, ..r }
}

/// Choices in a row, one of them on; one that is greyed out can't be picked.
fn segments(p: &mut Painter, r: RectF, all: &[(&str, bool, bool, OffAction)], size: f32, hits: &mut Vec<HitRegion>) {
    let text = p.theme.text;
    p.round_rect(r, r.h / 2.0, faint(text, 0x1A));
    let at = split(r.inset(3.0), all.len(), 3.0);
    for (i, (says, on, can, a)) in all.iter().enumerate() {
        let b = at(i);
        if *on {
            p.round_rect(b, b.h / 2.0, faint(text, 0x38));
        } else if *can {
            p.light_as(b, b.h / 2.0);
        }
        let ink = if !can { faint(text, 0x50) } else if *on { text } else { faint(text, 0xC8) };
        p.text(says, b, &words(size, 600, ink, Align::Center));
        if *can {
            // As tall as the whole row.
            hits.push(hit(RectF { y: r.y, h: r.h, ..b }, *a));
        }
    }
}

pub struct Off {
    s: Schedule,
    /// The page is on show.
    pub open: bool,
    seen: Seen,
    can: [bool; 3],
    file: Option<PathBuf>,
    tx: Option<EventSender>,
    watch: Option<Watch>,
    paced: Option<Pace>,
    games: Vec<String>,
    popups: Vec<PopupKind>,
}

impl Off {
    /// Nothing planned, and nobody to ask: for a test.
    pub fn idle() -> Off {
        Off { s: Schedule::default(), open: false, seen: Seen::default(), can: [true; 3], file: None, tx: None, watch: None, paced: None, games: Vec::new(), popups: Vec::new() }
    }

    /// Goes on with the plan kept in `file`.
    pub fn load(file: PathBuf, tx: EventSender) -> Off {
        let k: Kept = kept::load(&file);
        let now = now_unix_ms();
        let mut off = Off { file: Some(file), tx: Some(tx), ..Off::idle() };
        off.s.choice = k.choice;
        off.s.take_up(k.plan.clone(), now, act::boot(now));
        if off.s.plan != k.plan {
            off.keep();
        }
        off.pace(now);
        off
    }

    fn keep(&self) {
        let Some(file) = &self.file else { return };
        let k = Kept { choice: self.s.choice, plan: self.s.plan.clone() };
        if let Err(e) = kept::save(file, &k) {
            log::debug(&format!("keeping the plan to go off failed: {e}"));
        }
    }

    /// Tells the watch when to look next; without anything to wait for it ends.
    fn pace(&mut self, now: i64) {
        let Some(tx) = &self.tx else { return };
        let next = self.s.pace(now, self.open);
        if next == self.paced && next.is_none() {
            return;
        }
        self.paced = next;
        match next {
            Some(pace) => self.watch.get_or_insert_with(|| Watch::start(tx.clone())).set(pace, self.games.clone()),
            None => self.watch = None,
        }
    }

    /// Looks at once at who is at work, for the page.
    fn look_now(&mut self) {
        self.pace(now_unix_ms());
        if let Some(w) = &self.watch {
            w.set(Pace { wait: 0, look: true }, self.games.clone());
        }
    }

    pub fn set_games(&mut self, games: &[String]) {
        if self.games != games {
            self.games = games.to_vec();
        }
    }

    pub fn show(&mut self, on: bool) {
        self.open = on;
        if on && self.tx.is_some() {
            self.can = End::ALL.map(act::can);
        }
        if on && !self.can[self.s.choice.end as usize] {
            self.s.choice.end = End::Off;
        }
        if on { self.look_now() } else { self.pace(now_unix_ms()) }
    }

    pub fn act(&mut self, a: OffAction) -> bool {
        let now = now_unix_ms();
        let c = &mut self.s.choice;
        match a {
            OffAction::Page => {
                self.show(!self.open);
                return true;
            }
            OffAction::End(e) => c.end = e,
            OffAction::How(h) => c.how = h,
            OffAction::Minutes(m) => c.minutes = m,
            OffAction::Move(by) => c.move_at(by),
            OffAction::Daily => c.daily = !c.daily,
            OffAction::Start => self.s.start(now, act::boot(now)),
            OffAction::Later => self.s.later(now),
            OffAction::Skip => self.s.skip(now),
            OffAction::Cancel => self.s.cancel(),
        }
        self.keep();
        if a == OffAction::How(How::Claude) || a == OffAction::Start { self.look_now() } else { self.pace(now) }
        true
    }

    /// Whether something is to be drawn again.
    pub fn hear(&mut self, n: &News) -> bool {
        let now = now_unix_ms();
        match n {
            News::Failed(why) => {
                self.popups.push(PopupKind::Note { glyph: GLYPH_POWER, title: "PC-nya nggak bisa dimatiin".into(), detail: why.clone() });
                false
            }
            News::Beat(seen) => {
                let before = (self.s.stage, self.s.plan.clone());
                let end = self.s.step(now, seen.as_ref());
                if let Some(s) = seen {
                    self.seen = s.clone();
                }
                let changed = before != (self.s.stage, self.s.plan.clone());
                if changed {
                    // Kept before it is done: it must not be there again afterwards.
                    self.keep();
                }
                if let (Some(end), Some(tx)) = (end, &self.tx) {
                    act::go(end, tx.clone());
                }
                self.pace(now);
                changed || self.open
            }
        }
    }

    pub fn take_popups(&mut self) -> Vec<PopupKind> {
        std::mem::take(&mut self.popups)
    }

    pub fn warning(&self) -> Option<Warning> {
        let p = self.s.plan.as_ref().filter(|_| self.s.stage == Stage::Last)?;
        Some(Warning { id: self.s.run, due: p.due?, end: p.end, daily: p.daily })
    }

    /// For the closed island.
    pub fn short(&self) -> Option<(String, u32)> {
        self.s.short(now_unix_ms())
    }

    /// The button to the page, with what is left; how wide it is.
    pub fn draw_button(&self, p: &mut Painter, end: f32, r: RectF, room: f32, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let short = self.short().map(|s| s.0);
        let ink = if short.is_some() { SKY } else { theme.subtext };
        let says = short.as_deref().unwrap_or("Jadwal mati");
        let st = words(11.5, 600, ink, Align::Left);
        let w = p.text_width(says, &st).ceil() + 1.0;
        // Only its sign where there is little room.
        let w = if w + 36.0 > room { 0.0 } else { w + 8.0 };
        let b = RectF { x: end - w - 28.0, w: w + 28.0, ..r };
        p.light_as(b, r.h / 2.0);
        p.icon(GLYPH_POWER, RectF { w: 26.0, ..b }, 12.0, ink);
        if w > 0.0 {
            p.text(says, RectF { x: b.x + 26.0, w: w - 6.0, ..b }, &st);
        }
        hits.push(hit(b, OffAction::Page));
    }

    pub fn draw(&self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        let text = p.theme.text;
        let head = RectF { h: HEAD, ..area };
        let back = RectF { w: HEAD, ..head };
        p.light_as(back, HEAD / 2.0);
        p.icon(GLYPH_BACK, back, 12.0, text);
        hits.push(hit(back, OffAction::Page));
        p.text("Jadwal mati", RectF { x: back.x + back.w + 6.0, w: 120.0, ..head }, &words(14.0, 600, text, Align::Left));
        let below = RectF { y: area.y + HEAD + 10.0, h: area.h - HEAD - 10.0, ..area };
        match &self.s.plan {
            Some(plan) => self.draw_plan(p, below, plan, hits),
            None => self.draw_choice(p, head, below, hits),
        }
    }

    fn draw_choice(&self, p: &mut Painter, head: RectF, r: RectF, hits: &mut Vec<HitRegion>) {
        let c = self.s.choice;
        let text = p.theme.text;
        let tall = crate::layout::stands(r);
        let mut y = r.y;
        let mut next = |h: f32, gap: f32| {
            let at = RectF { y, h, ..r };
            y += h + gap;
            at
        };
        let gap = if tall { 12.0 } else { ((r.h - SEG - 2.0 * PRESS) / 2.0).clamp(4.0, 14.0) };
        let ends: Vec<_> = End::ALL.iter().enumerate().map(|(i, e)| (e.verb(), c.end == *e, self.can[i], OffAction::End(*e))).collect();
        let place = if tall { next(SEG, gap) } else { RectF { x: head.x + head.w - 246.0, w: 246.0, ..head } };
        segments(p, place, &ends, 12.0, hits);
        let hows = [("Hitung mundur", How::In), ("Jam tertentu", How::At), ("Setelah Claude beres", How::Claude)].map(|(says, h)| (says, c.how == h, true, OffAction::How(h)));
        if tall {
            // One below the other: their words need the room.
            hows.iter().for_each(|h| segments(p, next(SEG, 5.0), std::slice::from_ref(h), 12.5, hits));
            next(0.0, gap - 5.0);
        } else {
            segments(p, next(SEG, gap), &hows, 12.5, hits);
        }
        let on = (faint(SKY, 0x40), SKY);
        let off = (faint(text, 0x26), text);
        match c.how {
            How::In => {
                let rows = if tall { 2 } else { 1 };
                for some in MINUTES.chunks(MINUTES.len() / rows) {
                    let at = split(next(PRESS, if tall { GAP } else { gap }), some.len(), GAP);
                    for (i, (m, says)) in some.iter().enumerate() {
                        let (back, ink) = if c.minutes == *m { on } else { off };
                        press(p, at(i), says, back, ink, OffAction::Minutes(*m), hits);
                    }
                }
            }
            How::At => {
                let row = next(PRESS, if tall { GAP } else { gap });
                let (w, mid) = (if tall { 44.0 } else { 46.0 }, if tall { row.w - 4.0 * 44.0 - 3.0 * 4.0 } else { 86.0 });
                let mut x = row.x;
                for (i, (by, says)) in STEPS.iter().enumerate() {
                    if i == 2 {
                        p.text(&clock(c.at), RectF { x, w: mid, ..row }, &words(if tall { 21.0 } else { 25.0 }, 700, text, Align::Center));
                        x += mid;
                    }
                    press(p, RectF { x, w, ..row }, says, off.0, off.1, OffAction::Move(*by), hits);
                    x += w + 4.0;
                }
                let (back, ink) = if c.daily { on } else { off };
                let b = if tall { next(PRESS, GAP) } else { RectF { x: row.x + row.w - 116.0, w: 116.0, ..row } };
                press(p, b, if c.daily { "Tiap hari" } else { "Sekali aja" }, back, ink, OffAction::Daily, hits);
            }
            How::Claude => {
                let row = next(PRESS, gap);
                p.round_rect(row, 13.0, faint(text, 0x1A));
                let says = match &self.seen.claude[..] {
                    [] => "Belum ada Claude yang kerja, nunggu dimulai dulu".into(),
                    [one] => format!("Lagi kerja: {one}"),
                    all => format!("{} Claude lagi kerja", all.len()),
                };
                p.circle(row.x + 17.0, row.y + row.h / 2.0, 4.0, if self.seen.claude.is_empty() { faint(text, 0x60) } else { CLAY });
                p.text(&says, RectF { x: row.x + 31.0, w: row.w - 43.0, ..row }, &words(12.5, 600, text, Align::Left));
            }
        }
        let now = now_unix_ms();
        let says = match c.how {
            How::In => format!("{} jam {}", c.end.verb(), time_of(now + i64::from(c.minutes) * 60_000)),
            How::At => format!("{} jam {}{}", c.end.verb(), clock(c.at), if c.daily { " tiap hari" } else { "" }),
            How::Claude => format!("{} setelah Claude beres", c.end.verb()),
        };
        press(p, next(PRESS, 0.0), &says, BLUE, WHITE, OffAction::Start, hits);
    }

    fn draw_plan(&self, p: &mut Painter, r: RectF, plan: &Plan, hits: &mut Vec<HitRegion>) {
        let text = p.theme.text;
        let tall = crate::layout::stands(r);
        let now = now_unix_ms();
        let end = plan.end.word();
        let (big, says) = match (self.s.stage, plan.due) {
            (Stage::Last, Some(due)) => (format!("{} detik", seconds(due - now)), format!("Habis itu PC {end}. Save dulu kalau ada yang belum")),
            (Stage::Held(Why::Claude), _) => ("Ditunda".into(), format!("Claude masih kerja. PC {end} begitu dia beres")),
            (Stage::Held(Why::Game), _) => ("Ditunda".into(), format!("Lagi ada game. PC {end} begitu selesai main")),
            (_, None) if plan.seen => ("Nunggu".into(), format!("PC {end} semenit setelah Claude beres")),
            (_, None) => ("Nunggu".into(), format!("Belum ada Claude yang kerja. PC {end} setelah dia mulai dan beres")),
            (_, Some(due)) => (left_words(due - now), format!("PC {end} jam {}{}", time_of(due), if plan.daily { ", tiap hari" } else { "" })),
        };
        let mut does = Vec::new();
        if plan.due.is_some() {
            does.push((format!("Tunda {LATER_MIN} menit"), text, OffAction::Later));
        }
        if plan.daily {
            does.push(("Lewatin hari ini".into(), text, OffAction::Skip));
        }
        does.push((if plan.daily { "Hapus jadwal" } else { "Batalin" }.into(), RED, OffAction::Cancel));
        let rows = if tall { does.len() } else { 1 };
        let low = rows as f32 * (PRESS + GAP) - GAP;
        let top = RectF { h: r.h - low - GAP, ..r };
        let bold = words(if tall { 34.0 } else { 42.0 }, 700, if self.s.stage == Stage::Last { ORANGE } else { text }, Align::Left);
        let soft = words(13.5, 400, faint(text, 0xC8), Align::Left);
        let w = p.text_width(&big, &bold).ceil() + 2.0;
        let place = if tall { RectF { x: top.x + 4.0, y: top.y + 54.0, w: top.w - 8.0, h: 60.0 } } else { RectF { x: top.x + 4.0 + w + 18.0, w: top.w - w - 26.0, ..top } };
        p.text(&big, if tall { RectF { x: top.x + 4.0, y: top.y, w: top.w - 8.0, h: 46.0 } } else { RectF { x: top.x + 4.0, w, ..top } }, &bold);
        if let Some(l) = p.lines(&says, place.w, &soft) {
            let h = crate::agent::parts::measure(&l).1;
            let y = if tall { place.y } else { place.y + ((place.h - h) / 2.0).floor() };
            p.draw_lines(&l, place.x, y, soft.color);
        }
        let place = |i: usize| {
            if tall {
                RectF { y: r.y + r.h - low + i as f32 * (PRESS + GAP), h: PRESS, ..r }
            } else {
                split(RectF { y: r.y + r.h - PRESS, h: PRESS, ..r }, does.len(), GAP)(i)
            }
        };
        for (i, (says, ink, a)) in does.iter().enumerate() {
            press(p, place(i), says, faint(text, 0x26), *ink, *a, hits);
        }
    }
}

/// The last minute on the closed island.
pub fn draw_popup(p: &mut Painter, r: RectF, w: &Warning, hits: &mut Vec<HitRegion>) {
    const PAD: f32 = 16.0;
    let text = p.theme.text;
    let icon = RectF { x: r.x + PAD, y: r.y + 14.0, w: 40.0, h: 40.0 };
    p.round_rect(icon, 13.0, faint(ORANGE, 0x38));
    p.icon(GLYPH_POWER, icon, 19.0, ORANGE);
    let says = RectF { x: icon.x + icon.w + 13.0, y: icon.y + 1.0, w: r.w - 2.0 * PAD - icon.w - 13.0, h: 20.0 };
    p.text(&w.title(), says, &words(14.5, 600, text, Align::Left));
    p.text(&w.detail(), RectF { y: says.y + 20.0, h: 17.0, ..says }, &words(12.0, 400, faint(text, 0xC0), Align::Left));
    let left = (w.due - now_unix_ms()) as f32 / LAST_MS as f32;
    p.progress(RectF { x: r.x + PAD, y: icon.y + icon.h + 8.0, w: r.w - 2.0 * PAD, h: 4.0 }, left.clamp(0.0, 1.0), ORANGE);
    let row = RectF { x: r.x + PAD, y: r.y + r.h - 14.0 - 38.0, w: r.w - 2.0 * PAD, h: 38.0 };
    let at = split(row, 2, GAP);
    press(p, at(0), &format!("Tunda {LATER_MIN} menit"), faint(text, 0x2C), text, OffAction::Later, hits);
    // One that comes every day is left out today; the page takes it away for good.
    let (says, a) = if w.daily { ("Lewatin hari ini", OffAction::Skip) } else { ("Batalin", OffAction::Cancel) };
    press(p, at(1), says, WHITE, Rgba(0x11, 0x11, 0x13, 0xFF), a, hits);
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::agent::ask::{POPUP_SIZE, SIDE_SIZE};
    use crate::panels::PanelId;
    use crate::ui::painter::shot;

    const WIDE: RectF = RectF { x: 0.0, y: 0.0, w: 528.0, h: 198.0 };
    const TALL: RectF = RectF { x: 0.0, y: 0.0, w: 268.0, h: 530.0 };

    fn off(choice: Choice) -> Off {
        let mut o = Off::idle();
        o.s.choice = choice;
        o.open = true;
        o
    }

    pub fn planned(choice: Choice, stage: Stage, left: i64) -> Off {
        let mut o = off(choice);
        o.act(OffAction::Start);
        o.s.stage = stage;
        if let Some(p) = &mut o.s.plan
            && p.how != How::Claude
        {
            p.due = Some(now_unix_ms() + left);
        }
        o
    }

    fn hits(o: &Off, area: RectF) -> Vec<OffAction> {
        let mut hits = Vec::new();
        shot::take("off-test", area.w as u32, area.h as u32, |p| o.draw(p, area, &mut hits));
        for (i, h) in hits.iter().enumerate() {
            let r = h.rect;
            assert!(r.x >= -0.01 && r.x + r.w <= area.w + 0.01 && r.y >= -0.01 && r.y + r.h <= area.h + 0.01 && r.h >= 26.0, "{h:?}");
            for o in &hits[..i] {
                assert!(r.x + r.w <= o.rect.x + 0.01 || o.rect.x + o.rect.w <= r.x + 0.01 || r.y + r.h <= o.rect.y + 0.01 || o.rect.y + o.rect.h <= r.y + 0.01, "{h:?} lies over {o:?}");
            }
        }
        hits.into_iter().filter_map(|h| if let Action::Ctl(CtlAction::Off(a)) = h.action { Some(a) } else { None }).collect()
    }

    #[test]
    fn everything_can_be_picked_on_an_island_of_any_shape() {
        let at = |how| Choice { how, ..Choice::default() };
        for area in [WIDE, RectF { w: 472.0, ..WIDE }, TALL, RectF { h: 390.0, ..TALL }] {
            for (how, holds) in [(How::In, OffAction::Minutes(180)), (How::At, OffAction::Move(-60)), (How::At, OffAction::Daily), (How::Claude, OffAction::How(How::In))] {
                let got = hits(&off(at(how)), area);
                assert!([holds, OffAction::Start, OffAction::Page, OffAction::End(End::Hibernate), OffAction::How(How::Claude)].iter().all(|a| got.contains(a)), "{how:?} {got:?}");
            }
            let daily = Choice { daily: true, ..at(How::At) };
            let got = hits(&planned(daily, Stage::Far, 3_600_000), area);
            assert_eq!(got, [OffAction::Page, OffAction::Later, OffAction::Skip, OffAction::Cancel]);
            assert_eq!(hits(&planned(at(How::In), Stage::Last, 42_000), area), [OffAction::Page, OffAction::Later, OffAction::Cancel]);
            // There is nothing to put off while Claude is waited for.
            assert_eq!(hits(&planned(at(How::Claude), Stage::Far, 0), area), [OffAction::Page, OffAction::Cancel]);
        }
    }

    #[test]
    fn what_this_pc_can_not_do_can_not_be_picked() {
        let mut o = off(Choice { end: End::Hibernate, ..Choice::default() });
        o.can = [true, false, false];
        let got = hits(&o, WIDE);
        assert!(got.contains(&OffAction::End(End::Off)) && !got.contains(&OffAction::End(End::Sleep)));
        o.show(true);
        assert_eq!(o.s.choice.end, End::Off);
    }

    #[test]
    fn the_warning_comes_with_the_last_minute_and_goes_with_an_answer() {
        let mut o = planned(Choice::default(), Stage::Far, 30_000);
        assert_eq!(o.warning(), None);
        assert!(o.hear(&News::Beat(Some(Seen::default()))));
        let w = o.warning().unwrap();
        assert_eq!((w.id, w.title().as_str()), (1, "PC mati dalam 60 detik"));
        for size in [POPUP_SIZE, SIDE_SIZE] {
            let (r, mut hits) = (RectF { x: 0.0, y: 0.0, w: size.0, h: size.1 }, Vec::new());
            shot::take("off-warns", size.0 as u32, size.1 as u32, |p| draw_popup(p, r, &w, &mut hits));
            assert!(hits.iter().all(|h| h.rect.x >= 0.0 && h.rect.x + h.rect.w <= r.w && h.rect.y + h.rect.h <= r.h));
            assert_eq!(hits.iter().map(|h| h.action.clone()).collect::<Vec<_>>(), [OffAction::Later, OffAction::Cancel].map(|a| Action::Ctl(CtlAction::Off(a))));
        }
        o.act(OffAction::Later);
        assert!(o.warning().is_none() && o.s.plan.is_some());
        o.act(OffAction::Cancel);
        assert!(o.s.plan.is_none() && o.short().is_none());
    }

    #[test]
    fn a_plan_is_kept_and_taken_away_before_it_is_done() {
        let file = kept::test_file("jadwal");
        let mut o = planned(Choice::default(), Stage::Last, 0);
        o.file = Some(file.clone());
        o.keep();
        assert!(kept::load::<Kept>(&file).plan.is_some());
        assert!(o.hear(&News::Beat(Some(Seen::default()))));
        let after: Kept = kept::load(&file);
        std::fs::remove_file(&file).unwrap();
        assert_eq!((after.plan, after.choice), (None, Choice::default()));
        o.hear(&News::Failed("Nggak boleh".into()));
        assert!(matches!(&o.take_popups()[..], [PopupKind::Note { detail, .. }] if detail == "Nggak boleh"));
    }

    #[test]
    #[ignore = "pictures"]
    fn picture_off() {
        let at = |how| Choice { how, ..Choice::default() };
        let mut claude = off(Choice { end: End::Sleep, ..at(How::Claude) });
        claude.seen.claude = vec!["Rapihin tabel laporan".into()];
        let daily = Choice { daily: true, ..at(How::At) };
        for (name, o) in [
            ("a-in", off(at(How::In))),
            ("b-at", off(daily)),
            ("c-claude", claude),
            ("d-set", planned(at(How::In), Stage::Far, 3_600_000)),
            ("e-daily", planned(daily, Stage::Far, 5_000_000)),
            ("f-held", planned(at(How::In), Stage::Held(Why::Claude), 0)),
            ("g-last", planned(at(How::In), Stage::Last, 42_000)),
            ("h-waits", planned(at(How::Claude), Stage::Far, 0)),
        ] {
            shot::tab_as(&format!("off-{name}"), PanelId::Controls, |p, area, hits| o.draw(p, area, hits));
        }
        let w = Warning { id: 1, due: now_unix_ms() + 42_000, end: End::Off, daily: false };
        for (name, size) in [("off-warns", POPUP_SIZE), ("off-warns-side", SIDE_SIZE)] {
            shot::take(name, size.0 as u32, size.1 as u32, |p| draw_popup(p, RectF { x: 0.0, y: 0.0, w: size.0, h: size.1 }, &w, &mut Vec::new()));
        }
    }
}
