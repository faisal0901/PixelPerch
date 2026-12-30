//! Every conversation with Claude there is on this PC, to go on with here. One
//! that another program still has open goes on as a copy.

use super::*;
use crate::agent::history::{self, Live as Use, Opened, Past};

const HEAD: f32 = 28.0;
const ROW: f32 = 40.0;
const FIND_W: f32 = 210.0;
const GLYPH_BACK: char = '\u{E72B}';
pub(super) const GLYPH_TALKS: char = '\u{E81C}';

fn now_unix() -> i64 {
    crate::clipboard::panel::now_unix_ms() as i64
}

impl AgentPanel {
    pub(super) fn go_talks(&mut self, tx: &EventSender) {
        self.text.keys.release();
        self.find = Field::default();
        self.held = false;
        self.go(Page::Talks);
        self.look_for_talks(tx);
    }

    pub(super) fn look_for_talks(&mut self, tx: &EventSender) {
        history::look(self.talks.clone().unwrap_or_default(), tx.clone());
    }

    /// The conversations with what is looked for in their names.
    fn found(&self) -> Vec<&Talk> {
        self.talks.iter().flatten().filter(|t| history::matches(t, &self.find.text)).collect()
    }

    /// The first one there is, for Enter.
    pub(super) fn first_talk(&self) -> Option<String> {
        self.found().first().map(|t| t.id.clone())
    }

    pub(super) fn pick_talk(&mut self, id: &str, tx: &EventSender) {
        if self.session.as_deref() == Some(id) {
            self.find.release();
            return self.go(Page::Task);
        }
        // What is under way would end with its conversation.
        self.held = self.busy;
        if self.busy {
            return;
        }
        if let Some(t) = self.talks.iter().flatten().find(|t| t.id == id) {
            self.opening = Some(id.into());
            history::open(t.clone(), tx.clone());
        }
    }

    /// One was read: it is the conversation now, if it is still wanted.
    pub(super) fn show_talk(&mut self, o: &Opened) -> bool {
        if self.page != Page::Talks || self.busy || self.opening.as_deref() != Some(&o.talk.id) {
            return false;
        }
        self.opening = None;
        self.find.release();
        self.run = None;
        self.desk = None;
        self.bag = None;
        self.files.clear();
        self.wipe();
        // It stays with Claude, whatever was picked for the next task.
        self.engine = Engine::Claude;
        if !self.kept.together && self.kept.engine != Engine::Claude {
            (self.kept.engine, self.kept.model, self.kept.effort) = (Engine::Claude, String::new(), String::new());
        }
        if o.there {
            self.kept.use_folder(o.talk.folder.clone());
        }
        self.keep();
        for p in &o.past {
            match p {
                Past::You(words) => self.add(Item::You(words.as_str().into())),
                Past::Said(words) => self.add(Item::Said(words.clone())),
                Past::Step(s) => drop(self.told(&Update::Step(s.clone()))),
                Past::Outcome(u) => drop(self.told(u)),
            }
        }
        for s in self.steps.iter_mut().filter(|s| s.state == State::Running) {
            s.state = State::Done;
        }
        self.busy = false;
        self.open = false;
        let from = o.talk.from.name();
        self.copy = o.talk.live != Use::No;
        let mut says = if self.copy {
            format!("Masih kebuka di {from}. Balasan lu di sini masuk ke salinannya, yang asli nggak berubah.")
        } else {
            let when = history::when(o.talk.at, now_unix());
            let ago = if when.ends_with("mnt") || when.ends_with("jam") { " lalu" } else { "" };
            format!("Lanjutan dari {from}, {when}{ago}.")
        };
        if !o.there {
            let here = self.kept.folders.first().map_or("folder yang lu pilih".to_string(), |f| folder_name(f));
            says.push_str(&format!(" Folder aslinya udah nggak ada, jadi kerjanya di {here}."));
        }
        self.add(Item::Note(says, false));
        self.session = Some(o.talk.id.clone());
        self.go(Page::Task);
        true
    }

    pub(super) fn draw_talks(&mut self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let bold = TextStyle { size: 13.5, weight: 600, color: theme.text, ..TextStyle::default() };
        let head = RectF { h: HEAD, ..r };
        quiet(p, RectF { w: HEAD, ..head }, GLYPH_BACK, AgentAction::Back, hits);
        let title = "Percakapan";
        let x = r.x + HEAD + 6.0;
        let w = FIND_W.min(r.x + r.w - x - p.text_width(title, &bold).ceil() - 12.0);
        self.find_at = RectF { x: r.x + r.w - w, w, ..head };
        p.text(title, RectF { x, w: self.find_at.x - x - 8.0, ..head }, &bold);
        p.round_rect(self.find_at, HEAD / 2.0, faint(theme.text, 0x1A));
        if self.find.active() {
            p.round_rect_stroke(self.find_at, HEAD / 2.0, 1.0, faint(CLAY, 0xC0));
        }
        let hint = if self.stands { "Cari" } else { "Cari judul, folder, atau app" };
        self.find.draw(p, RectF { x: self.find_at.x + 13.0, w: w - 26.0, ..self.find_at }, hint, 12.5);

        let mut view = RectF { y: r.y + HEAD + 6.0, h: r.h - HEAD - 6.0, ..r };
        if self.held {
            p.text("Agent masih kerja, tunggu beres dulu.", RectF { x: r.x + 9.0, y: view.y - 2.0, w: r.w - 18.0, h: 20.0 }, &TextStyle { size: 12.0, color: ORANGE, ..TextStyle::default() });
            (view.y, view.h) = (view.y + 22.0, view.h - 22.0);
        }
        let now = now_unix();
        let found: Vec<Talk> = self.found().into_iter().cloned().collect();
        if found.is_empty() {
            let says = match &self.talks {
                None => "Lagi dicari…",
                Some(all) if all.is_empty() => "Belum ada percakapan Claude di PC ini",
                _ => "Nggak ada yang cocok",
            };
            return p.text(says, view, &TextStyle { size: 13.0, color: theme.subtext, align: Align::Center, ..TextStyle::default() });
        }
        self.scrolls(view, found.len() as f32 * ROW);
        p.push_clip(view);
        for (i, t) in found.iter().enumerate() {
            let row = RectF { y: view.y + i as f32 * ROW - self.scroll, h: ROW, ..view };
            let Some(s) = seen(row, view) else { continue };
            p.light_as(row, 11.0);
            let c = t.from.color();
            p.circle(row.x + 13.0, row.y + ROW / 2.0, 4.0, c);
            let small = TextStyle { size: 11.0, color: theme.subtext, ..TextStyle::default() };
            // At the right: when, and whether some program has it open.
            let opens = self.opening.as_deref() == Some(&t.id);
            let when = if opens { "Dibuka…".to_string() } else { history::when(t.at, now) };
            let w = p.text_width(&when, &small).ceil() + 1.0;
            let mut end = row.x + row.w - 9.0 - w;
            p.text(&when, RectF { x: end, w, ..row }, &small);
            let (says, color) = match t.live {
                Use::No => ("", GREEN),
                Use::Open => ("Kebuka", GREEN),
                Use::Working => ("Lagi kerja", ORANGE),
            };
            if !says.is_empty() {
                let st = TextStyle { weight: 600, color, align: Align::Center, ..small };
                let w = p.text_width(says, &st).ceil() + 16.0;
                end -= w + 8.0;
                let pill = RectF { x: end, y: row.y + (ROW - 20.0) / 2.0, w, h: 20.0 };
                p.round_rect(pill, 10.0, faint(color, 0x2C));
                p.text(says, pill, &st);
            }
            let words = RectF { x: row.x + 27.0, y: row.y + 3.0, w: end - row.x - 37.0, h: 18.0 };
            p.text(&t.title, words, &TextStyle { size: 13.0, ..bold });
            p.text(&format!("{} · {}", t.from.name(), folder_name(&t.folder)), RectF { y: words.y + 17.0, h: 15.0, ..words }, &small);
            hits.push(hit(s, AgentAction::Talk(t.id.clone())));
        }
        p.pop_clip();
    }
}
