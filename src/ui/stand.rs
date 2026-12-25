//! The closed island when it stands at the left or right side of the screen:
//! too narrow for words, so it shows signs, one above the other. Also what the
//! island comes down to while it is carried to another place.

use crate::agent::ask::GLYPH_COMMAND;
use crate::agent::parts::{ORANGE, draw_face};
use crate::config::Rgba;
use crate::layout::RectF;
use crate::panels::{Live, StripIndicator};
use crate::popups::PopupContent;
use crate::ui::painter::{Align, Painter, TextStyle};

/// The cover, a logo or a sign, and what stands below it.
pub const SIGN: f32 = 22.0;
pub const LOGO: f32 = 18.0;
const BELOW: f32 = 14.0;
const GAP: f32 = 10.0;
/// Faces of a team that are shown: with more there is still the count.
const MOST_FACES: usize = 3;
/// Carried: how large (DIP).
pub const LIFTED: (f32, f32) = (64.0, 42.0);

/// Where the upper sign goes, `side` large, and the middle of what is below it.
pub fn signs(body: RectF, side: f32) -> (RectF, f32) {
    let top = body.y + (body.h - SIGN - GAP - BELOW) / 2.0;
    (RectF { x: body.x + (body.w - side) / 2.0, y: top + (SIGN - side) / 2.0, w: side, h: side }, top + SIGN + GAP + BELOW / 2.0)
}

/// Hours over minutes, a countdown in place of the day, and a mark for unread.
pub fn draw_clock(p: &mut Painter, body: RectF, time: &str, counting: bool, dot: Option<StripIndicator>, scale: f32) {
    let theme = p.theme.clone();
    let digits: Vec<&str> = time.split(|c: char| !c.is_alphanumeric()).filter(|s| !s.is_empty()).take(2).collect();
    let line = 17.0 * scale;
    let mark = if dot.is_some() || counting { 12.0 } else { 0.0 };
    let mut y = body.y + (body.h - digits.len() as f32 * line - mark) / 2.0;
    for (i, d) in digits.iter().enumerate() {
        let color = if i == 0 { theme.text } else { theme.subtext };
        p.text(d, RectF { y, h: line, ..body }, &TextStyle { size: 14.0 * scale, weight: 600, color, align: Align::Center, ..TextStyle::default() });
        y += line;
    }
    if counting {
        p.icon('\u{E916}', RectF { y, h: mark, ..body }, 9.0, theme.accent);
    } else if let Some(d) = dot {
        p.circle(body.x + body.w / 2.0, y + mark / 2.0 + 1.0, 2.5, if d.badge.is_some() { theme.accent } else { d.color });
    }
}

/// What goes on. The bars beside a song and a logo that turns are layers of
/// their own, moved by Windows.
pub fn draw_live(p: &mut Painter, body: RectF, l: &Live) {
    let theme = p.theme.clone();
    let (sign, mid) = signs(body, SIGN);
    let Some(d) = &l.detail else {
        return match &l.art {
            Some(art) => p.image(art, sign, 6.0),
            None => p.icon(l.glyph, sign, 15.0, l.color),
        };
    };
    let low = RectF { y: mid - BELOW / 2.0, h: BELOW, ..body };
    if d.asks {
        p.icon(GLYPH_COMMAND, sign, 17.0, ORANGE);
        p.circle(body.x + body.w / 2.0, mid, 9.0, ORANGE);
        return p.text("?", RectF { y: mid - 9.0, h: 18.0, ..body }, &TextStyle { size: 12.0, weight: 700, color: Rgba(0, 0, 0, 0xFF), align: Align::Center, ..TextStyle::default() });
    }
    if !d.team.is_empty() {
        const FACE: f32 = 19.0;
        const STEP: f32 = 16.0;
        let n = d.team.len().min(MOST_FACES);
        let all = FACE + (n as f32 - 1.0) * STEP + 5.0 + BELOW;
        let (x, mut y) = (body.x + (body.w - FACE) / 2.0, body.y + (body.h - all) / 2.0);
        let ground = Rgba(theme.tint.0, theme.tint.1, theme.tint.2, 0xFF);
        for (letter, c) in d.team.iter().take(n) {
            p.circle(x + FACE / 2.0, y + FACE / 2.0, FACE / 2.0 + 1.5, ground);
            draw_face(p, x, y, FACE, letter, *c);
            y += STEP;
        }
        let count = d.count.replace(" dari ", "/");
        return p.text(&count, RectF { y: y + FACE - STEP + 5.0, h: BELOW, ..body }, &TextStyle { size: 11.0, weight: 600, color: theme.text, align: Align::Center, ..TextStyle::default() });
    }
    if d.brand.is_none() {
        p.icon(l.glyph, sign, 16.0, l.color);
    }
    if let Some((glyph, tint)) = d.sign {
        p.icon(glyph, low, 13.0, tint);
    }
}

/// Signs of tabs with something to tell, while nothing goes on.
pub fn draw_marks(p: &mut Painter, body: RectF, marks: &[StripIndicator]) {
    let accent = p.theme.accent;
    let mut y = body.y + (body.h - marks.len() as f32 * 18.0) / 2.0;
    for m in marks {
        p.icon(m.glyph, RectF { y, h: 18.0, ..body }, 12.0, if m.badge.is_some() { accent } else { m.color });
        y += 18.0;
    }
}

/// A level as a bar that stands: its number, the bar and what it is of; or a
/// sign with one word.
pub fn draw_level(p: &mut Painter, body: RectF, c: &PopupContent) {
    let theme = p.theme.clone();
    let word = TextStyle { size: 11.5, weight: 600, color: theme.text, align: Align::Center, ..TextStyle::default() };
    let Some(level) = c.level else {
        let mid = body.y + body.h / 2.0;
        p.icon(c.glyph, RectF { y: mid - 26.0, h: 24.0, ..body }, 17.0, theme.text);
        return p.text(&c.detail, RectF { x: body.x + 1.0, y: mid + 6.0, w: body.w - 2.0, h: 16.0 }, &TextStyle { size: 10.5, ..word });
    };
    p.text(c.detail.trim_end_matches('%'), RectF { y: body.y + 13.0, h: 16.0, ..body }, &word);
    p.icon(c.glyph, RectF { y: body.y + body.h - 34.0, h: 22.0, ..body }, 15.0, theme.text);
    let bar = RectF { x: body.x + (body.w - 5.0) / 2.0, y: body.y + 38.0, w: 5.0, h: body.h - 82.0 };
    p.round_rect(bar, 2.5, Rgba(theme.text.0, theme.text.1, theme.text.2, 0x38));
    let h = bar.h * level.clamp(0.0, 1.0);
    if h >= 1.0 {
        let color = if c.muted { theme.subtext } else { theme.accent };
        p.round_rect(RectF { y: bar.y + bar.h - h, h: h.max(5.0), ..bar }, 2.5, color);
    }
}

/// In the hand: only what it is about.
pub fn draw_lifted(p: &mut Painter, l: Option<&Live>, time: &str) {
    let r = RectF { x: 0.0, y: 0.0, w: LIFTED.0, h: LIFTED.1 };
    let theme = p.theme.clone();
    let sign = RectF { x: (r.w - SIGN) / 2.0, y: (r.h - SIGN) / 2.0, w: SIGN, h: SIGN };
    match l {
        Some(Live { art: Some(art), .. }) => p.image(art, sign, 6.0),
        Some(l) => match l.detail.as_ref().and_then(|d| d.brand) {
            Some(b) => crate::ui::brand::Brands::default().draw(p, b, sign.inset(1.0)),
            None => p.icon(l.glyph, sign, 17.0, l.color),
        },
        None => p.text(time, r, &TextStyle { size: 13.0, weight: 600, color: theme.text, align: Align::Center, ..TextStyle::default() }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::parts::{COLORS, GREEN};
    use crate::panels::LiveDetail;
    use crate::popups::{PopupKind, popup_content};
    use crate::ui::painter::shot;

    #[test]
    fn two_signs_stand_in_the_middle_of_the_island() {
        let body = RectF { x: 0.0, y: 12.0, w: 36.0, h: 88.0 };
        let (a, mid) = signs(body, SIGN);
        // As much room above the first as below the second.
        assert_eq!((a.x, a.y - body.y, body.y + body.h - (mid + BELOW / 2.0)), (7.0, 21.0, 21.0));
        assert_eq!(signs(body, LOGO).0.y, a.y + 2.0);
    }

    /// Tabs with nothing in them yet, as they are (NP_SIDE: at a side).
    #[test]
    #[ignore = "pictures"]
    fn picture_empty_tabs() {
        use crate::panels::{Panel, PanelId};
        let tabs: [(PanelId, Box<dyn Panel>); 6] = [
            (PanelId::Shelf, Box::new(crate::shelf::panel::ShelfPanel::new())),
            (PanelId::Search, Box::new(crate::search::panel::SearchPanel::new())),
            (PanelId::Todo, Box::new(crate::todo::panel::TodoPanel::new())),
            (PanelId::Tools, Box::new(crate::tools::panel::ToolsPanel::new())),
            (PanelId::Wallpapers, Box::new(crate::wallpaper::panel::WallPanel::new())),
            (PanelId::Widgets, Box::new(crate::widgets::panel::WidgetsPanel::new())),
        ];
        for (id, mut tab) in tabs {
            shot::tab_as(&format!("empty-{}", id.config_name()), id, |p, area, hits| tab.draw(p, area, hits));
        }
        shot::tab_as("empty-music", PanelId::Music, |p, area, hits| crate::music::empty::draw(p, area, None, &[], &mut Default::default(), hits));
    }

    #[test]
    #[ignore = "pictures"]
    fn picture_stand() {
        let detail = |asks, team: Vec<(String, Rgba)>| LiveDetail { brand: None, team, asks, count: "1 dari 3".into(), what: String::new(), added: 0, removed: 0, sign: Some(('\u{E70F}', GREEN)) };
        let live = |detail| Live { art: None, glyph: '\u{E99A}', color: ORANGE, playing: true, title: "x".into(), artist: String::new(), detail: Some(detail), lyric: None, next_lyric_ms: None };
        let team = ["R", "K", "V"].iter().enumerate().map(|(i, l)| (l.to_string(), COLORS[i])).collect();
        let body = |h| RectF { x: 0.0, y: 0.0, w: 36.0, h };
        shot::clear("stand-a-clock", 36, 62, |p| draw_clock(p, body(62.0), "14:05", false, None, 1.0));
        shot::clear("stand-b-count", 36, 62, |p| draw_clock(p, body(62.0), "2:05 PM", true, None, 1.0));
        shot::clear("stand-c-agent", 36, 88, |p| draw_live(p, body(88.0), &live(detail(false, Vec::new()))));
        shot::clear("stand-d-team", 36, 88, |p| draw_live(p, body(88.0), &live(detail(false, team))));
        shot::clear("stand-e-asks", 36, 88, |p| draw_live(p, body(88.0), &live(detail(true, Vec::new()))));
        let level = RectF { x: 0.0, y: 0.0, w: 44.0, h: 170.0 };
        for (name, k) in [("f-volume", PopupKind::Volume { level: 0.64, muted: false }), ("g-caps", PopupKind::Caps(true)), ("h-mic", PopupKind::Mic(true))] {
            shot::clear(&format!("stand-{name}"), 44, 170, |p| draw_level(p, level, &popup_content(&k)));
        }
        shot::clear("stand-i-lifted", 64, 42, |p| draw_lifted(p, None, "14:05"));
    }
}
