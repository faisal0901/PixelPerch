//! Where the user puts a team together: who leads, who is in it, and what each
//! member is for. And, in the chat, how the members get on.

use super::*;
use crate::agent::parts::{COLORS, GLYPH_TEAM, draw_face};
use crate::agent::team::MOST_MEMBERS;

/// A page's head: back, what it is, and what it is left with.
const HEAD: f32 = 32.0;
const MEMBER_H: f32 = 38.0;
const LEAD_W: f32 = 172.0;
const LEAD_H: f32 = 146.0;
const LABEL_W: f32 = 68.0;
const FIELD_H: f32 = 32.0;
const JOB_H: f32 = 52.0;
/// In the chat: the head of the card and a member's line.
const CARD_HEAD: f32 = 24.0;
const WORK_H: f32 = 24.0;

/// What a member has been given, and how it gets on.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Work {
    pub call: u64,
    pub member: usize,
    pub name: String,
    pub letter: String,
    pub doing: String,
    pub state: State,
}

impl AgentPanel {
    pub(super) fn go_team(&mut self) {
        self.text.keys.release();
        self.go(Page::Team);
    }

    pub(super) fn go_member(&mut self, i: usize) {
        let Some(m) = self.kept.team.members.get(i).cloned() else { return };
        self.go(Page::Member(i));
        self.name = Field::with_room(24);
        self.name.paste(&m.name);
        self.job.set(&m.job);
    }

    /// What was typed about the member stays, also when the page is left in
    /// any other way than by its button.
    pub(super) fn keep_member(&mut self) {
        let Page::Member(i) = self.page else { return };
        self.name.release();
        self.job.keys.release();
        let (name, job) = (self.name.text.trim().to_string(), self.job.text().trim().chars().take(300).collect::<String>());
        // The lead calls them by name: no two share one, and none is without.
        let taken = |n: &str| self.kept.team.members.iter().enumerate().any(|(k, m)| k != i && m.name.trim().eq_ignore_ascii_case(n));
        let name = if name.is_empty() { "Baru".to_string() } else { name };
        let name = (1..).map(|k| if k == 1 { name.clone() } else { format!("{name} {k}") }).find(|n| !taken(n)).unwrap_or(name);
        if let Some(m) = self.kept.team.members.get_mut(i) {
            (m.name, m.job) = (name, job);
            self.keep();
        }
    }

    pub(super) fn add_member(&mut self) {
        if self.kept.team.members.len() < MOST_MEMBERS {
            self.kept.team.members.push(Member::default());
            self.go_member(self.kept.team.members.len() - 1);
        }
    }

    pub(super) fn drop_member(&mut self) {
        let Page::Member(i) = self.page else { return };
        // Without anybody it is no team.
        if self.kept.team.members.len() > 1 && i < self.kept.team.members.len() {
            self.kept.team.members.remove(i);
            self.keep();
        }
        self.name.release();
        self.job.keys.release();
        self.go(Page::Team);
    }

    fn draw_head(&self, p: &mut Painter, r: RectF, title: &str, hits: &mut Vec<HitRegion>) {
        quiet(p, RectF { w: 30.0, h: 30.0, ..r }, '\u{E76B}', AgentAction::Back, hits);
        p.text(title, RectF { x: r.x + 36.0, w: 220.0, h: 30.0, ..r }, &TextStyle { size: 15.0, weight: 600, color: p.theme.text, ..TextStyle::default() });
    }

    pub(super) fn draw_team(&mut self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        self.draw_head(p, r, if self.stands { "Tim" } else { "Tim orchestrator" }, hits);
        let st = TextStyle { size: 13.0, weight: 600, color: INK, align: Align::Center, ..TextStyle::default() };
        let w = p.text_width("Pakai tim ini", &st).ceil() + 30.0;
        let done = RectF { x: r.x + r.w - w, w, h: 30.0, ..r };
        p.round_rect(done, 15.0, WHITE);
        p.text("Pakai tim ini", done, &st);
        hits.push(hit(done, AgentAction::UseTeam));

        let body = RectF { y: r.y + HEAD + 7.0, h: r.h - HEAD - 7.0, ..r };
        // Who leads stands beside the members, or above them.
        let lead = if self.stands { RectF { h: LEAD_H, ..body } } else { RectF { w: LEAD_W, ..body } };
        p.round_rect(lead, 18.0, faint(theme.text, 0x1A));
        let mark = RectF { x: lead.x + 12.0, y: lead.y + 12.0, w: 34.0, h: 34.0 };
        p.round_rect(mark, 17.0, faint(CLAY, 0x33));
        self.brands.draw(p, Brand::Claude, mark.inset(8.0));
        p.text("Yang ngatur", RectF { x: mark.x + 43.0, w: 100.0, ..mark }, &TextStyle { size: 13.5, weight: 600, color: theme.text, ..TextStyle::default() });
        if let Some(l) = p.lines("Selalu Claude. Bagi tugas, cek hasil, lalu gabungin.", lead.w - 24.0, &TextStyle { size: 12.5, ..TextStyle::default() }) {
            p.draw_lines(&l, lead.x + 12.0, mark.y + 43.0, theme.subtext);
        }
        let which = usize::from(self.kept.team.lead() == "sonnet");
        let at = RectF { x: lead.x + 12.0, y: lead.y + lead.h - 46.0, w: lead.w - 24.0, h: 34.0 };
        segments(p, at, ["Opus", "Sonnet"], which, [AgentAction::Lead("opus"), AgentAction::Lead("sonnet")], hits);

        let view = if self.stands {
            RectF { y: body.y + LEAD_H + 10.0, h: body.h - LEAD_H - 10.0, ..body }
        } else {
            RectF { x: body.x + LEAD_W + 12.0, w: body.w - LEAD_W - 12.0, ..body }
        };
        let more = self.kept.team.members.len() < MOST_MEMBERS;
        let all = self.kept.team.members.len() as f32 * (MEMBER_H + 4.0) + if more { 30.0 } else { 0.0 };
        self.scrolls(view, all);
        p.push_clip(view);
        for (i, m) in self.kept.team.members.iter().enumerate() {
            let row = RectF { y: view.y + i as f32 * (MEMBER_H + 4.0) - self.scroll, h: MEMBER_H, ..view };
            let Some(s) = seen(row, view) else { continue };
            p.round_rect(row, 13.0, faint(theme.text, 0x1A));
            draw_face(p, row.x + 9.0, row.y + 7.0, 24.0, &m.letter(), COLORS[i % COLORS.len()]);
            let st = TextStyle { size: 12.5, color: faint(theme.text, 0xC8), align: Align::Right, ..TextStyle::default() };
            let model = short(&models::named(&m.pick(), &self.kept.offered).0);
            let w = (p.text_width(&model, &st).ceil() + 1.0).min(110.0);
            let end = row.x + row.w - 26.0;
            p.text(&model, RectF { x: end - w, w, ..row }, &st);
            p.icon(GLYPH_RIGHT, RectF { x: end + 5.0, w: 12.0, ..row }, 8.0, theme.subtext);
            let words = RectF { x: row.x + 43.0, y: row.y + 3.0, w: end - w - 8.0 - row.x - 43.0, h: 17.0 };
            p.text(&m.name, words, &TextStyle { size: 13.0, weight: 600, color: theme.text, ..TextStyle::default() });
            let job = if m.job.is_empty() { "Belum ada tugasnya" } else { &m.job };
            p.text(job, RectF { y: words.y + 15.0, h: 18.0, ..words }, &TextStyle { size: 12.0, color: theme.subtext, ..TextStyle::default() });
            hits.push(hit(s, AgentAction::Member(i)));
        }
        if more {
            let add = RectF { y: view.y + all - 30.0 - self.scroll, h: 30.0, ..view };
            if let Some(s) = seen(add, view) {
                p.light_as(add, 13.0);
                p.icon(GLYPH_ADD, RectF { x: add.x + 13.0, w: 16.0, ..add }, 13.0, faint(theme.text, 0xC8));
                p.text("Tambah sub-agent", RectF { x: add.x + 43.0, w: add.w - 50.0, ..add }, &TextStyle { size: 13.0, weight: 500, color: faint(theme.text, 0xC8), ..TextStyle::default() });
                hits.push(hit(s, AgentAction::AddMember));
            }
        }
        p.pop_clip();
    }

    pub(super) fn draw_member(&mut self, p: &mut Painter, r: RectF, i: usize, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let Some(m) = self.kept.team.members.get(i).cloned() else { return };
        self.draw_head(p, r, "Sub-agent", hits);
        if self.kept.team.members.len() > 1 {
            quiet(p, RectF { x: r.x + r.w - 30.0, w: 30.0, h: 30.0, ..r }, '\u{E74D}', AgentAction::DropMember, hits);
        }
        let label = |p: &mut Painter, words: &str, y: f32| p.text(words, RectF { x: r.x + 6.0, y, w: LABEL_W, h: FIELD_H }, &TextStyle { size: 13.0, color: theme.subtext, ..TextStyle::default() });
        let back = |p: &mut Painter, b: RectF, on: bool| {
            p.round_rect(b, 12.0, faint(theme.text, 0x1A));
            if on {
                p.round_rect_stroke(b, 12.0, 1.0, faint(CLAY, 0xC0));
            }
        };
        let (x, mut y) = (r.x + LABEL_W + 6.0, r.y + HEAD + 7.0);
        let w = r.x + r.w - 6.0 - x;
        label(p, "Nama", y);
        let now = Member { name: self.name.text.clone(), ..m.clone() };
        draw_face(p, x, y + 3.0, 26.0, &now.letter(), COLORS[i % COLORS.len()]);
        self.name_at = RectF { x: x + 36.0, y, w: w - 36.0, h: FIELD_H };
        back(p, self.name_at, self.name.active());
        self.name.draw(p, RectF { x: self.name_at.x + 12.0, w: self.name_at.w - 24.0, ..self.name_at }, "Misalnya Riset", 13.5);

        y += FIELD_H + 8.0;
        label(p, "Tugasnya", y);
        self.job_at = RectF { x, y, w, h: JOB_H };
        back(p, self.job_at, self.job.keys.active());
        self.job.draw(p, RectF { x: x + 12.0, y: y + 7.0, w: w - 24.0, h: JOB_H - 14.0 }, "Dia bagian apa? Misalnya: cek bug dan hal yang kelewat", 13.5);

        y += JOB_H + 8.0;
        label(p, "Model", y);
        let st = TextStyle { size: 13.0, weight: 500, color: theme.text, ..TextStyle::default() };
        let (name, effort) = models::named(&m.pick(), &self.kept.offered);
        let words = format!("{} {effort}", short(&name)).trim().to_string();
        let model_w = (p.text_width(&words, &st).ceil() + 1.0).min(150.0);
        let model = RectF { x, y, w: model_w + 36.0, h: FIELD_H };
        back(p, model, false);
        p.text(&words, RectF { x: x + 12.0, w: model_w, ..model }, &st);
        p.icon(GLYPH_DOWN, RectF { x: x + model_w + 16.0, w: 12.0, ..model }, 8.0, theme.subtext);
        hits.push(hit(model, AgentAction::Open(Pop::Model)));
        let may = if self.stands { RectF { x, y: y + FIELD_H + 8.0, w, h: 34.0 } } else { RectF { x: r.x + r.w - 6.0 - 184.0, y: y - 1.0, w: 184.0, h: 34.0 } };
        segments(p, may, ["Baca saja", "Boleh edit"], usize::from(m.edit), [AgentAction::May(false), AgentAction::May(true)], hits);
    }

    /// A member has begun, says something, or is done.
    pub(super) fn crew(&mut self, call: u64, what: &Crew) -> bool {
        match what {
            Crew::Began { member } => {
                let Some(m) = self.kept.team.members.get(*member) else { return false };
                let n = self.works.len();
                self.works.push(Work { call, member: *member, name: m.name.clone(), letter: m.letter(), doing: "Mulai kerja".into(), state: State::Running });
                self.open = false;
                match self.rows.last_mut() {
                    Some(Row { item: Item::Crew(all), .. }) => all.push(n),
                    _ => self.add(Item::Crew(vec![n])),
                }
                true
            }
            Crew::Said(update) => {
                let Some(w) = self.works.iter_mut().rev().find(|w| w.call == call && w.state == State::Running) else { return false };
                let doing = match update {
                    Update::Step(s) => format!("{} {}", s.verb, s.what),
                    Update::Begins => "Nulis laporan".into(),
                    _ => return false,
                };
                std::mem::replace(&mut w.doing, doing.clone()) != doing
            }
            Crew::Ended { ok } => {
                let Some(w) = self.works.iter_mut().rev().find(|w| w.call == call) else { return false };
                (w.state, w.doing) = if *ok { (State::Done, "Beres".into()) } else { (State::Failed, "Nggak berhasil".into()) };
                true
            }
        }
    }

    pub(super) fn crew_h(&self, n: usize) -> f32 {
        5.0 + CARD_HEAD + n as f32 * WORK_H + 6.0 + APART
    }

    pub(super) fn draw_crew(&self, p: &mut Painter, row: RectF, all: &[usize]) {
        let theme = p.theme.clone();
        let card = RectF { h: self.crew_h(all.len()) - APART, ..row };
        p.round_rect(card, 14.0, faint(theme.text, 0x14));
        let head = RectF { x: card.x + 12.0, y: card.y + 5.0, w: card.w - 24.0, h: CARD_HEAD };
        p.icon(GLYPH_TEAM, RectF { w: 16.0, ..head }, 14.0, CLAY);
        let done = all.iter().filter(|i| self.works[**i].state != State::Running).count();
        let st = TextStyle { size: 13.0, color: theme.text, ..TextStyle::default() };
        p.text(&format!("Bagi {} tugas ke tim", all.len()), RectF { x: head.x + 23.0, w: head.w - 130.0, ..head }, &TextStyle { weight: 600, ..st });
        p.text(&format!("{done} dari {} beres", all.len()), head, &TextStyle { size: 12.5, color: theme.subtext, align: Align::Right, ..st });
        for (k, i) in all.iter().enumerate() {
            let w = &self.works[*i];
            let line = RectF { y: head.y + CARD_HEAD + k as f32 * WORK_H, h: WORK_H, ..head };
            let color = COLORS[w.member % COLORS.len()];
            draw_face(p, line.x - 1.0, line.y + 3.5, 17.0, &w.letter, color);
            let bold = TextStyle { weight: 600, ..st };
            let name_w = (p.text_width(&w.name, &bold).ceil() + 1.0).min(130.0);
            p.text(&w.name, RectF { x: line.x + 25.0, w: name_w, ..line }, &bold);
            p.text(&w.doing, RectF { x: line.x + 33.0 + name_w, w: line.w - name_w - 60.0, ..line }, &TextStyle { color: theme.subtext, ..st });
            let end = RectF { x: line.x + line.w - 16.0, w: 16.0, ..line };
            match w.state {
                State::Running => {
                    let turns = if animations_on() { (now_ms() % 900) as f32 / 900.0 } else { 0.0 };
                    let arc: Vec<Vector2> = (0..=14)
                        .map(|k| {
                            let a = (turns + k as f32 / 14.0 * 0.72) * std::f32::consts::TAU;
                            Vector2 { x: end.x + 8.0 + 5.5 * a.cos(), y: end.y + WORK_H / 2.0 + 5.5 * a.sin() }
                        })
                        .collect();
                    p.stroke(&arc, 2.0, color);
                }
                State::Done => p.icon(GLYPH_CHECK, end, 12.0, GREEN),
                _ => p.icon(GLYPH_WARN, end, 12.0, ORANGE),
            }
        }
    }
}

/// "Gemini Hydrogen": "Hydrogen", where there is little room.
fn short(name: &str) -> String {
    name.strip_prefix("Claude ").or_else(|| name.strip_prefix("Gemini ")).unwrap_or(name).into()
}

/// Two choices side by side, one of which is on.
fn segments(p: &mut Painter, r: RectF, words: [&str; 2], on: usize, does: [AgentAction; 2], hits: &mut Vec<HitRegion>) {
    let theme = p.theme.clone();
    p.round_rect(r, 13.0, faint(theme.text, 0x14));
    let w = (r.w - 6.0) / 2.0;
    for (i, (words, a)) in words.iter().zip(does).enumerate() {
        let b = RectF { x: r.x + 3.0 + i as f32 * w, y: r.y + 3.0, w, h: r.h - 6.0 };
        if i == on {
            p.round_rect(b, 10.0, faint(theme.text, 0x30));
        } else {
            p.light_as(b, 10.0);
        }
        p.text(words, b, &TextStyle { size: 12.5, weight: 500, color: theme.text, align: Align::Center, ..TextStyle::default() });
        hits.push(hit(b, a));
    }
}
