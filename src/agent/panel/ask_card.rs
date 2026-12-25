//! In the chat: what Claude wants to do, in the place of the box to write in
//! until the user has answered. And the list of modes, which says how much is
//! asked about.

use super::*;
use crate::agent::ask::{GLYPH_COMMAND, GLYPH_DANGER, Look, MONO, press, press_w};
use crate::agent::parts::{RED, draw_face};

/// Right after a question has come up a click was meant for what stood there
/// before.
const CALM_MS: u64 = 600;
const TOP: f32 = 9.0;
const LOW: f32 = 10.0;
const BETWEEN: f32 = 7.0;
const HEAD: f32 = 24.0;
const WORDS: f32 = 17.0;
/// A warning's sign takes this much before its words.
const OFF: f32 = 22.0;
const PRESS_H: f32 = 34.0;
const MODE_H: f32 = 36.0;
const MODES_W: f32 = 274.0;
const WHY: &str = "Harusnya gimana? Boleh dikosongin";

/// What the card asks for just now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Stage {
    #[default]
    Choose,
    /// Words to go with a refusal.
    Why,
    /// For how long.
    Always,
}

impl AgentPanel {
    /// Somebody asks; whether it must be drawn again.
    pub(super) fn asked(&mut self, asked: &Asked) -> bool {
        if self.allowed.covers(&asked.q) {
            let _ = asked.reply.send(Answer::Chat);
            return false;
        }
        let mut asked = asked.clone();
        let member = asked.q.call.and_then(|c| self.works.iter().rev().find(|w| w.call == c));
        asked.q.who = member.map(|w| (w.name.clone(), w.letter.clone(), COLORS[w.member % COLORS.len()]));
        self.asks.push_back(asked);
        if self.asks.len() == 1 {
            self.next_question();
        }
        // Nobody sees it from the team's pages.
        if matches!(self.page, Page::Team | Page::Member(_)) && !self.name.active() && !self.job.keys.active() {
            self.keep_member();
            self.go(Page::Task);
        }
        true
    }

    /// The first in line is new.
    fn next_question(&mut self) {
        self.stage = Stage::Choose;
        self.asked_at = now_ms();
        self.ask_scroll = 0.0;
        self.ask_most = 0.0;
        self.ask_in = 0.0;
        self.why.text.clear();
        self.why.release();
        self.pop = None;
        self.moving = true;
    }

    /// Who asked has gone.
    pub(super) fn unasked(&mut self, id: u64) -> bool {
        let first = self.asks.front().map(|a| a.q.id);
        let before = self.asks.len();
        self.asks.retain(|a| a.q.id != id);
        if first == Some(id) {
            self.next_question();
        }
        self.asks.len() != before
    }

    /// A button of question `id` was pressed.
    pub(super) fn say(&mut self, id: u64, say: Say, ctx: &mut Ctx) {
        let Some(asked) = self.asks.front().filter(|a| a.q.id == id) else { return };
        if now_ms().saturating_sub(self.asked_at) < CALM_MS {
            return;
        }
        let seen = !self.is_more();
        match say {
            Say::Once if seen => self.settle(Answer::Once),
            Say::Chat if asked.q.may_always() => self.settle(Answer::Chat),
            Say::Folder if asked.q.may_folder() => self.settle(Answer::Folder),
            Say::No => self.settle(Answer::No(self.why.text.clone())),
            Say::Always if seen && asked.q.may_always() => self.stage = Stage::Always,
            Say::Why => {
                self.stage = Stage::Why;
                self.text.keys.let_go();
                self.why.focus(ctx.hwnd);
            }
            Say::Back => {
                self.stage = Stage::Choose;
                self.why.release();
            }
            Say::More => self.ask_scroll = (self.ask_scroll + self.ask_at.h * 0.4).min(self.ask_most),
            Say::Look | Say::Once | Say::Chat | Say::Folder | Say::Always => {}
        }
        if matches!(say, Say::Look | Say::Always) && self.page != Page::Task {
            self.go(Page::Task);
        }
    }

    /// The first question has its answer.
    pub(super) fn settle(&mut self, answer: Answer) {
        let Some(asked) = self.asks.pop_front() else { return };
        if matches!(answer, Answer::No(_)) {
            if let Some(s) = self.steps.iter_mut().rev().find(|s| s.id == asked.q.step) {
                s.state = State::Declined;
            }
        } else if answer != Answer::Once {
            self.allowed.add(&asked.q);
        }
        let _ = asked.reply.send(answer);
        // Others in line may have asked for the same.
        let allowed = &self.allowed;
        self.asks.retain(|a| {
            let covered = allowed.covers(&a.q);
            if covered {
                let _ = a.reply.send(Answer::Chat);
            }
            !covered
        });
        self.next_question();
    }

    /// There is more of the command below: what isn't seen can't be allowed.
    fn is_more(&self) -> bool {
        self.asks.front().is_some_and(|a| a.q.kind != Kind::Edit) && self.ask_scroll < self.ask_most - 1.0
    }

    /// What stands below the command: a word about it, and its colour.
    fn ask_words(&self, theme: &crate::config::Theme) -> (String, Rgba) {
        let Some(q) = self.asks.front().map(|a| &a.q) else { return (String::new(), theme.subtext) };
        match (self.stage, q.danger) {
            (Stage::Always, _) => (q.always(), theme.subtext),
            (_, Some(why)) => (why.into(), RED),
            _ => (q.about.clone(), theme.subtext),
        }
    }

    /// The same, laid out for a card with room for words `w` wide: a warning is
    /// never cut short.
    fn ask_lines(&self, p: &Painter, w: f32) -> Option<windows::Win32::Graphics::DirectWrite::IDWriteTextLayout> {
        let (words, tint) = self.ask_words(p.theme);
        let risky = tint == RED;
        let st = TextStyle { size: 12.5, weight: if risky { 600 } else { 400 }, ..TextStyle::default() };
        if words.is_empty() { None } else { p.lines(&words, w - if risky { OFF } else { 0.0 }, &st) }
    }

    /// Where there is little room the buttons need two rows: how much more that is.
    fn second_row(&self) -> f32 {
        let folder = self.asks.front().is_some_and(|a| a.q.may_folder());
        if self.stands && (self.stage == Stage::Why || self.stage == Stage::Always && folder) { PRESS_H + 6.0 } else { 0.0 }
    }

    /// How tall the card is, in room `r`, and of that what it shows.
    pub(super) fn ask_h(&mut self, p: &Painter, r: RectF) -> (f32, f32) {
        let Some(q) = self.asks.front().map(|a| &a.q) else { return (0.0, 0.0) };
        let words = self.ask_lines(p, r.w - 28.0).map_or(0.0, |l| measure(&l).1.max(WORDS) + BETWEEN);
        let rest = self.second_row() + TOP + HEAD + BETWEEN + words + BETWEEN + PRESS_H + LOW;
        let need = if q.diff.lines.is_empty() {
            p.lines(&q.what, r.w - 44.0, &MONO).map_or(18.0, |l| measure(&l).1) + 14.0
        } else {
            q.diff.lines.len() as f32 * CODE_H + 8.0
        };
        let most = if self.stands { r.h * 0.62 } else { r.h };
        let shown = need.min((most - rest).max(CODE_H + 8.0));
        self.ask_most = need - shown;
        self.ask_scroll = self.ask_scroll.clamp(0.0, self.ask_most);
        (rest + shown, shown)
    }

    pub(super) fn draw_ask(&mut self, p: &mut Painter, r: RectF, shown: f32, hits: &mut Vec<HitRegion>) {
        let Some(q) = self.asks.front().map(|a| a.q.clone()) else { return };
        let theme = p.theme.clone();
        self.ask_at = r;
        self.ask_in = eased(self.ask_in, 100.0, self.dt);
        self.moving |= self.ask_in != 100.0;
        let more = self.is_more();
        let tint = self.ask_words(&theme).1;
        let words = self.ask_lines(p, r.w - 28.0);
        p.faded(r, self.ask_in / 100.0, |p| {
            p.round_rect(r, RADIUS, faint(theme.text, 0x1A));
            p.round_rect_stroke(r, RADIUS, 1.0, faint(ORANGE, 0x80));
            let head = RectF { x: r.x + 14.0, y: r.y + TOP, w: r.w - 24.0, h: HEAD };
            match &q.who {
                Some((_, letter, c)) => draw_face(p, head.x, head.y + 2.0, 20.0, letter, *c),
                None => p.icon(if q.kind == Kind::Edit { GLYPH_PEN } else { GLYPH_COMMAND }, RectF { w: 18.0, ..head }, 15.0, ORANGE),
            }
            let stop = RectF { x: head.x + head.w - HEAD, w: HEAD, ..head };
            p.round_rect(stop, HEAD / 2.0, faint(theme.text, 0x2C));
            p.light_as(stop, HEAD / 2.0);
            p.round_rect(stop.inset(7.5), 2.5, theme.text);
            hits.push(hit(stop, AgentAction::Stop));
            let small = TextStyle { size: 12.5, color: theme.subtext, ..TextStyle::default() };
            let mut end = stop.x - 8.0;
            if self.asks.len() > 1 {
                let count = if self.stands { format!("1/{}", self.asks.len()) } else { format!("1 dari {}", self.asks.len()) };
                let w = p.text_width(&count, &small).ceil() + 1.0;
                p.text(&count, RectF { x: end - w, w, ..head }, &small);
                end -= w + 8.0;
            }
            let st = TextStyle { size: 14.0, weight: 600, color: theme.text, ..TextStyle::default() };
            let x = head.x + 26.0;
            let w = (p.text_width(&q.title(), &st).ceil() + 1.0).min(end - x);
            p.text(&q.title(), RectF { x, w, ..head }, &st);
            let left = end - x - w - 8.0;
            // Two letters of it are no help.
            if left > 40.0 {
                p.text(&q.place(), RectF { x: x + w + 8.0, w: left, ..head }, &small);
            }

            let field = RectF { x: r.x + 10.0, y: head.y + HEAD + BETWEEN, w: r.w - 20.0, h: shown };
            // Lines of a change go up to its sides.
            p.round_rect(field, if q.diff.lines.is_empty() { 12.0 } else { 6.0 }, Rgba(0, 0, 0, 0x90));
            p.push_clip(field);
            if q.diff.lines.is_empty() {
                if let Some(l) = p.lines(&q.what, r.w - 44.0, &MONO) {
                    p.draw_lines(&l, field.x + 12.0, (field.y + 7.0 - self.ask_scroll).round(), theme.text);
                }
            } else {
                draw_code(p, RectF { y: field.y + 4.0 - self.ask_scroll, ..field }, &q.diff.lines);
            }
            p.pop_clip();
            if self.ask_most > 0.0 {
                // How far down it is.
                let h = (shown * shown / (shown + self.ask_most)).max(12.0);
                let y = field.y + (shown - h) * self.ask_scroll / self.ask_most;
                p.round_rect(RectF { x: field.x + field.w - 6.0, y: y + 3.0, w: 3.0, h: h - 6.0 }, 1.5, faint(theme.text, 0x70));
            }

            let mut y = field.y + shown + BETWEEN;
            if let Some(l) = &words {
                let line = RectF { x: r.x + 14.0, y, w: r.w - 28.0, h: WORDS };
                let risky = tint == RED;
                if risky {
                    p.icon(GLYPH_DANGER, RectF { w: 15.0, ..line }, 13.0, RED);
                }
                p.draw_lines(l, line.x + if risky { OFF } else { 0.0 }, y.round(), tint);
                y += measure(l).1.max(WORDS) + BETWEEN;
            }
            // Above the buttons, over the whole width, when they have two rows.
            let above = RectF { x: r.x + 10.0, y, w: r.w - 20.0, h: PRESS_H };
            let two = self.second_row();
            let row = RectF { y: y + two, ..above };
            let right = |p: &mut Painter, end: f32, words: &str, look: Look, say: Say, hits: &mut Vec<HitRegion>| {
                let w = press_w(p, words, look);
                press(p, RectF { x: end - w, w, ..row }, words, look, q.id, say, hits);
                end - w - 6.0
            };
            let end = row.x + row.w;
            match self.stage {
                Stage::Choose => {
                    let w = press_w(p, "Tolak", Look::Quiet);
                    press(p, RectF { w, ..row }, "Tolak", Look::Quiet, q.id, Say::Why, hits);
                    if q.may_always() && !more {
                        press(p, RectF { x: row.x + w + 6.0, w: press_w(p, "Selalu", Look::Quiet), ..row }, "Selalu", Look::Quiet, q.id, Say::Always, hits);
                    }
                    match (more, q.danger) {
                        (true, _) => right(p, end, "Lihat sisanya", Look::Quiet, Say::More, hits),
                        (_, Some(_)) => right(p, end, "Tetap izinkan", Look::Risk, Say::Once, hits),
                        _ => right(p, end, "Izinkan", Look::Main, Say::Once, hits),
                    };
                }
                Stage::Always => {
                    press(p, RectF { w: press_w(p, "Batal", Look::Quiet), ..row }, "Batal", Look::Quiet, q.id, Say::Back, hits);
                    let end = match q.may_folder() {
                        true if two > 0.0 => {
                            press(p, above, "Selalu di folder ini", Look::Quiet, q.id, Say::Folder, hits);
                            end
                        }
                        true => right(p, end, "Selalu di folder ini", Look::Quiet, Say::Folder, hits),
                        false => end,
                    };
                    right(p, end, "Selama chat ini", Look::Quiet, Say::Chat, hits);
                }
                Stage::Why => {
                    let end = right(p, end, "Tolak", Look::Main, Say::No, hits);
                    let end = right(p, end, "Batal", Look::Quiet, Say::Back, hits);
                    self.why_at = if two > 0.0 { above } else { RectF { w: end - row.x, ..row } };
                    p.round_rect(self.why_at, PRESS_H / 2.0, faint(theme.text, 0x2C));
                    let words = RectF { x: self.why_at.x + 14.0, w: self.why_at.w - 28.0, ..self.why_at };
                    self.why.draw(p, words, WHY, 13.5);
                    // The field drops its hint with the first click; here it stays until there is a word.
                    if self.why.active() && self.why.text.is_empty() {
                        p.text(WHY, RectF { x: words.x + 3.0, w: words.w - 3.0, ..words }, &TextStyle { size: 13.5, color: theme.subtext, ..TextStyle::default() });
                    }
                }
            }
        });
    }

    /// A key while the refusal is being written.
    pub(super) fn why_char(&mut self, c: char, ctx: &mut Ctx) {
        match (c, self.asks.front().map(|a| a.q.id)) {
            ('\r', Some(id)) => self.say(id, Say::No, ctx),
            ('\u{1b}', Some(id)) => self.say(id, Say::Back, ctx),
            (CTRL_V, _) => drop(watch::read_text(ctx.hwnd).map(|t| self.why.paste(&t))),
            (c, _) => self.why.type_char(c),
        }
    }

    /// The modes, beside the menu.
    pub(super) fn draw_modes(&mut self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let menu = self.pop_at;
        let x = menu.x + menu.w + 6.0;
        let h = MODES.len() as f32 * MODE_H + 8.0;
        let at = if self.stands { RectF { x: r.x, y: menu.y - h - 6.0, w: MODES_W.min(r.w), h } } else { RectF { x, y: menu.y + menu.h - h, w: MODES_W.min(r.x + r.w - x), h } };
        self.side_at = at;
        hits.push(hit(at, AgentAction::Nothing));
        let theme = p.theme.clone();
        let (out, now) = (self.popped / 100.0, self.mode());
        let shift = ((1.0 - out) * 8.0).round();
        // A team and Claude can ask; a Gemini by itself can't.
        let mute = !self.kept.together && self.picked().engine == Engine::Agy;
        p.faded(RectF { x: at.x - 12.0, y: at.y - 12.0, w: at.w + 24.0, h: at.h + 32.0 }, out, |p| {
            draw_card(p, RectF { y: at.y + shift, ..at });
            for (i, m) in MODES.iter().enumerate() {
                let row = RectF { x: at.x + 5.0, y: at.y + 4.0 + shift + i as f32 * MODE_H, w: at.w - 10.0, h: MODE_H };
                p.light_as(row, 10.0);
                let name = TextStyle { size: 13.5, weight: 600, color: theme.text, ..TextStyle::default() };
                let words = RectF { x: row.x + 10.0, w: row.w - 36.0, y: row.y + 1.0, h: 18.0 };
                p.text(m.name, words, &name);
                p.text(if mute { m.gemini } else { m.about }, RectF { y: words.y + 16.0, h: 17.0, w: row.w - if i == now { 36.0 } else { 18.0 }, ..words }, &TextStyle { size: 12.0, weight: 400, color: theme.subtext, ..name });
                if i == now {
                    p.icon(GLYPH_CHECK, RectF { x: row.x + row.w - 25.0, w: 18.0, ..row }, 13.0, CLAY);
                }
            }
        });
        for i in 0..MODES.len() {
            hits.push(hit(RectF { x: at.x + 5.0, y: at.y + 4.0 + i as f32 * MODE_H, w: at.w - 10.0, h: MODE_H }, AgentAction::Pick(i)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::ask::tests::{command, edit};
    use std::sync::mpsc::{Receiver, channel};

    /// Asks in `a`, long enough ago for a click to count.
    pub fn ask(a: &mut AgentPanel, q: Question) -> Receiver<Answer> {
        let (reply, said) = channel();
        a.asked(&Asked { q, reply });
        a.asked_at = 0;
        said
    }

    #[test]
    fn an_answer_goes_to_who_asked_and_the_next_one_comes_up() {
        let mut a = AgentPanel { page: Page::Task, busy: true, ..Default::default() };
        let (one, two, same) = (ask(&mut a, command("npm test")), ask(&mut a, command("npm run build")), ask(&mut a, command("npm test")));
        assert_eq!(a.live().unwrap().title, "Butuh izin");
        assert_eq!(a.live().unwrap().detail.unwrap().what, "npm test");
        // For this chat: the one in line that wants the same has its answer too.
        a.settle(Answer::Chat);
        assert_eq!((one.try_recv(), same.try_recv(), two.try_recv().is_err(), a.asks.len()), (Ok(Answer::Chat), Ok(Answer::Chat), true, 1));
        let third = ask(&mut a, command("npm test"));
        assert_eq!((third.try_recv(), a.asks.len()), (Ok(Answer::Chat), 1));
        a.settle(Answer::No("pakai pnpm".into()));
        assert_eq!(two.try_recv(), Ok(Answer::No("pakai pnpm".into())));
        assert_ne!(a.live().unwrap().title, "Butuh izin");
        // Another chat knows nothing of it.
        a.wipe();
        a.busy = true;
        assert!(ask(&mut a, command("npm test")).try_recv().is_err());
    }

    #[test]
    fn a_stop_leaves_no_question_behind() {
        let mut a = AgentPanel { page: Page::Task, busy: true, ..Default::default() };
        let said = ask(&mut a, command("npm test"));
        a.finish("Dihentikan.", Some(false));
        assert!(a.asks.is_empty() && said.recv().is_err());
        let _gone = ask(&mut a, command("npm test"));
        let id = a.asks[0].q.id;
        assert!(a.unasked(id) && !a.unasked(id) && a.asks.is_empty());
    }

    #[test]
    fn edits_allowed_in_a_chat_are_asked_about_again_when_the_mode_is_picked_again() {
        let mut a = AgentPanel { page: Page::Task, busy: true, ..Default::default() };
        a.pick_mode(0);
        assert_eq!(a.leave(), Leave::Ask);
        let _said = ask(&mut a, edit(r"D:\Kerja\laporan\a.ts"));
        a.settle(Answer::Chat);
        assert_eq!(a.leave(), Leave::Edit);
        a.pick_mode(0);
        assert_eq!(a.leave(), Leave::Ask);
        assert_eq!([1, 2, 3].map(|i| { a.pick_mode(i); a.leave() }), [Leave::Auto, Leave::Plan, Leave::Edit]);
    }
}
