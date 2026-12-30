//! The week's recap in the Screen time tab: how much, when, and by what.

use super::panel::TimeAction;
use super::recap::{KINDS, Kind, Recap, Row, change, short};
use super::report::{DAYS, MONTHS};
use crate::calendar::dates::Day;
use crate::config::Rgba;
use crate::layout::RectF;
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, Painter, TextStyle};

const HEAD: f32 = 26.0;
const GAP: f32 = 16.0;
const ROW: f32 = 31.0;
const FIRST_W: f32 = 142.0;
const SECOND_W: f32 = 150.0;

const GLYPH_BACK: char = '\u{E72B}';
const GLYPH_REPORT: char = '\u{E8A5}';

/// Colours of its own: the accent may be Windows', and that may be grey.
fn color_of(k: Kind) -> Rgba {
    match k {
        Kind::Work => Rgba(0x4D, 0xA3, 0xFF, 0xFF),
        Kind::Fun => Rgba(0xFF, 0x7D, 0x6B, 0xFF),
        Kind::Other => Rgba(0x8E, 0x8E, 0x96, 0xFF),
    }
}

fn faint(c: Rgba, a: u8) -> Rgba {
    Rgba(c.0, c.1, c.2, a)
}

/// "21 - 27 Des".
fn dates(r: &Recap) -> String {
    let (a, b) = (Day::from_number(*r.days.start()), Day::from_number(*r.days.end()));
    let month = |d: Day| &MONTHS[usize::from(d.month) - 1][..3];
    match (a == b, a.month == b.month) {
        (true, _) => format!("{} {}", a.day, month(a)),
        (_, true) => format!("{} - {} {}", a.day, b.day, month(b)),
        _ => format!("{} {} - {} {}", a.day, month(a), b.day, month(b)),
    }
}

/// `last`: it is the week before this one.
pub fn draw(p: &mut Painter, area: RectF, r: &Recap, last: bool, hits: &mut Vec<HitRegion>) {
    draw_head(p, RectF { h: HEAD, ..area }, last, hits);
    let body = RectF { y: area.y + HEAD + 10.0, h: area.h - HEAD - 10.0, ..area };
    if crate::layout::stands(area) {
        draw_sum(p, RectF { h: 146.0, ..body }, r, last);
        draw_hours(p, RectF { y: body.y + 158.0, h: 112.0, ..body }, r);
        draw_apps(p, RectF { y: body.y + 284.0, h: body.h - 284.0, ..body }, r, hits);
    } else {
        draw_sum(p, RectF { w: FIRST_W, ..body }, r, last);
        let x = body.x + FIRST_W + GAP;
        draw_hours(p, RectF { x, w: SECOND_W, ..body }, r);
        let x = x + SECOND_W + GAP;
        draw_apps(p, RectF { x, w: body.x + body.w - x, ..body }, r, hits);
    }
}

fn draw_head(p: &mut Painter, r: RectF, last: bool, hits: &mut Vec<HitRegion>) {
    let theme = p.theme.clone();
    let mut hit = |rect, a| hits.push(HitRegion { rect, action: Action::Time(a), drag: false });
    let back = RectF { w: 28.0, ..r };
    p.icon(GLYPH_BACK, back, 12.0, theme.text);
    hit(back, TimeAction::Week);
    let mut x = back.x + back.w + 4.0;
    for (label, on, a) in [("Minggu ini", !last, TimeAction::Recap(false)), ("Minggu lalu", last, TimeAction::Recap(true))] {
        let st = TextStyle { size: 12.0, weight: 600, color: if on { theme.text } else { faint(theme.text, 0xB0) }, align: Align::Center, ..TextStyle::default() };
        let b = RectF { x, w: p.text_width(label, &st).ceil() + 22.0, ..r };
        if on {
            p.round_rect(b, b.h / 2.0, faint(theme.text, 0x26));
        }
        p.text(label, b, &st);
        hit(b, a);
        x += b.w + 4.0;
    }
    let file = RectF { x: r.x + r.w - 28.0, w: 28.0, ..r };
    p.icon(GLYPH_REPORT, file, 12.0, theme.text);
    hit(file, TimeAction::Report);
}

fn label(p: &mut Painter, r: RectF, words: &str) {
    let color = faint(p.theme.text, 0xB0);
    p.text(words, RectF { h: 14.0, ..r }, &TextStyle { size: 11.0, color, ..TextStyle::default() });
}

fn draw_sum(p: &mut Painter, r: RectF, week: &Recap, last: bool) {
    let theme = p.theme.clone();
    label(p, r, &dates(week));
    p.text(&short(week.used), RectF { y: r.y + 15.0, h: 28.0, ..r }, &TextStyle { size: 21.0, weight: 600, color: theme.text, ..TextStyle::default() });
    let words = match week.before {
        // Of the last week, "the last week" would be the wrong one.
        Some(b) => {
            let one = if last { "sebelumnya" } else { "minggu lalu" };
            change(week.used as f64, b as f64).map_or(format!("PC mati {one}"), |c| if c == "sama" { format!("sama kayak {one}") } else { format!("{c} dari {one}") })
        }
        None => "Belum ada pembanding".into(),
    };
    p.text(&capital(&words), RectF { y: r.y + 44.0, h: 16.0, ..r }, &TextStyle { size: 11.5, color: faint(theme.text, 0xC8), ..TextStyle::default() });
    let bar = RectF { y: r.y + 70.0, h: 8.0, ..r };
    p.round_rect(bar, 4.0, faint(theme.text, 0x20));
    let mut x = bar.x;
    for (k, ms) in KINDS.into_iter().zip(week.kinds) {
        let w = bar.w * ms as f32 / week.used.max(1) as f32;
        if w >= 1.0 {
            p.round_rect(RectF { x, w: (w - 1.5).max(1.0), ..bar }, 4.0_f32.min(w / 2.0), color_of(k));
        }
        x += w;
    }
    let mut y = bar.y + 16.0;
    for (k, ms) in KINDS.into_iter().zip(week.kinds) {
        p.round_rect(RectF { x: r.x, y: y + 4.5, w: 7.0, h: 7.0 }, 3.5, color_of(k));
        let st = TextStyle { size: 11.5, color: theme.text, ..TextStyle::default() };
        p.text(k.title(), RectF { x: r.x + 14.0, y, w: 60.0, h: 16.0 }, &st);
        p.text(&short(ms), RectF { y, h: 16.0, ..r }, &TextStyle { align: Align::Right, ..st });
        y += 17.0;
    }
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

fn draw_hours(p: &mut Painter, r: RectF, week: &Recap) {
    let theme = p.theme.clone();
    let best = week.best_hours();
    label(p, r, if best.is_some_and(|b| !b.2) { "Jam paling sering dipakai" } else { "Jam paling produktif" });
    let big = TextStyle { size: 17.0, weight: 600, color: theme.text, ..TextStyle::default() };
    match best {
        Some((a, b, _)) => p.text(&format!("{a:02}.00 - {b:02}.00"), RectF { y: r.y + 16.0, h: 24.0, ..r }, &big),
        None => p.text("Belum cukup data", RectF { y: r.y + 18.0, h: 20.0, ..r }, &TextStyle { size: 13.5, ..big }),
    }
    let day = week.best_day().map_or(String::new(), |d| format!("Hari terbaik: {}", DAYS[d]));
    p.text(&day, RectF { y: r.y + 44.0, h: 16.0, ..r }, &TextStyle { size: 11.5, color: faint(theme.text, 0xC8), ..TextStyle::default() });
    let most = week.by_hour.iter().map(|h| h.0).max().unwrap_or(0).max(1) as f32;
    let foot = 14.0;
    let chart = RectF { y: r.y + 66.0, h: (r.h - 66.0 - foot).min(80.0), ..r };
    let step = chart.w / 24.0;
    for (h, (all, work)) in week.by_hour.iter().enumerate() {
        let x = chart.x + h as f32 * step;
        let bar = |ms: u64| {
            let high = ms as f32 / most * chart.h;
            RectF { x, y: chart.y + chart.h - high, w: step - 1.5, h: high }
        };
        p.round_rect(RectF { x, y: chart.y + chart.h - 2.0, w: step - 1.5, h: 2.0 }, 1.0, faint(theme.text, 0x24));
        if *all > 0 {
            p.round_rect(bar(*all), 1.5, faint(theme.text, 0x4A));
        }
        if *work > 0 {
            p.round_rect(bar(*work), 1.5, color_of(Kind::Work));
        }
    }
    let st = TextStyle { size: 10.0, color: faint(theme.text, 0xB0), ..TextStyle::default() };
    for h in [0, 6, 12, 18] {
        p.text(&format!("{h:02}"), RectF { x: chart.x + h as f32 * step, y: chart.y + chart.h + 2.0, w: 24.0, h: 12.0 }, &st);
    }
}

/// How an app's time has changed: "+2 j", "-15 m", "baru".
fn differs(r: &Row) -> String {
    match r.before {
        None => String::new(),
        Some(0) => "baru".into(),
        Some(b) if r.ms.abs_diff(b) < 60_000 => "sama".into(),
        Some(b) => format!("{}{}", if r.ms > b { '+' } else { '-' }, short(r.ms.abs_diff(b))),
    }
}

fn draw_apps(p: &mut Painter, r: RectF, week: &Recap, hits: &mut Vec<HitRegion>) {
    let theme = p.theme.clone();
    label(p, r, "Paling makan waktu");
    let list = RectF { y: r.y + 18.0, h: r.h - 18.0, ..r };
    if week.apps.is_empty() {
        return p.text("Belum ada yang dicatat", RectF { h: 20.0, ..list }, &TextStyle { size: 12.0, color: theme.subtext, ..TextStyle::default() });
    }
    // The last line says what a click does.
    let n = ((list.h - 14.0) / ROW).floor().max(1.0) as usize;
    for (i, a) in week.apps.iter().take(n).enumerate() {
        let row = RectF { y: list.y + i as f32 * ROW, h: ROW, ..list };
        p.round_rect(RectF { x: row.x, y: row.y + 5.0, w: 8.0, h: 8.0 }, 4.0, color_of(a.kind));
        let st = TextStyle { size: 12.0, weight: 600, color: theme.text, ..TextStyle::default() };
        let time = short(a.ms);
        let w = p.text_width(&time, &st).ceil() + 1.0;
        let text = RectF { x: row.x + 15.0, y: row.y + 1.0, w: row.w - 15.0, h: 16.0 };
        p.text(&a.name, RectF { w: text.w - w - 8.0, ..text }, &st);
        p.text(&time, text, &TextStyle { align: Align::Right, ..st });
        let below = RectF { y: text.y + 15.0, h: 13.0, ..text };
        let small = TextStyle { size: 10.5, color: faint(theme.text, 0xB0), ..TextStyle::default() };
        p.text(a.kind.title(), below, &small);
        p.text(&differs(a), below, &TextStyle { align: Align::Right, ..small });
        hits.push(HitRegion { rect: row, action: Action::Time(TimeAction::Kind(a.name.clone(), a.kind.next())), drag: false });
    }
    let y = list.y + n.min(week.apps.len()) as f32 * ROW;
    if y + 13.0 <= r.y + r.h + 0.1 {
        p.text("Klik buat ganti jenisnya", RectF { y, h: 13.0, ..r }, &TextStyle { size: 10.5, color: theme.subtext, ..TextStyle::default() });
    }
}
