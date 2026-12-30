//! Which games there are, on a page of the Game tab: those Windows knows by
//! itself, and those the user adds from what runs now or picks as a file.

use std::collections::HashSet;

use super::found;
use super::panel::GameAction;
use crate::config::Rgba;
use crate::layout::RectF;
use crate::taskmgr::sys::{exe_path, file_description};
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, Painter, TextStyle};

const HEAD: f32 = 28.0;
pub const ROW: f32 = 36.0;
const CHIP_H: f32 = 24.0;
const GLYPH_BACK: char = '\u{E72B}';

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum How {
    /// The user has said so.
    Named,
    /// It runs, and isn't known as a game.
    Runs,
    /// Windows knows it.
    Known,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// "game.exe", in small letters.
    pub exe: String,
    pub name: String,
    pub how: How,
}

fn file_of(path: &str) -> String {
    path.trim().rsplit(['\\', '/']).next().unwrap_or_default().to_lowercase()
}

/// Each program once: those the user named, what runs, and what Windows knows.
/// `running`: program and name.
fn entries(named: &[String], running: &[(String, String)], known: &[String]) -> Vec<Entry> {
    let mut seen = HashSet::new();
    let name = |exe: &str| {
        let own = running.iter().find(|(e, _)| e == exe).map(|(_, n)| n.clone());
        own.unwrap_or_else(|| exe.strip_suffix(".exe").unwrap_or(exe).to_string())
    };
    let named: Vec<String> = named.iter().map(|n| file_of(n)).collect();
    let of = |exe: &String, how| Entry { exe: exe.clone(), name: name(exe), how };
    let runs = running.iter().map(|(e, _)| e).filter(|e| !known.contains(e));
    let all = named.iter().map(|e| of(e, How::Named)).chain(runs.map(|e| of(e, How::Runs))).chain(known.iter().map(|e| of(e, How::Known)));
    all.filter(|e| !e.exe.is_empty() && seen.insert(e.exe.clone())).collect()
}

/// As it is now. `named`: `[game] games`.
pub fn look(named: &[String]) -> Vec<Entry> {
    let windows = format!("{}\\", std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into()).to_lowercase());
    let own = std::env::current_exe().map(|p| file_of(&p.to_string_lossy())).unwrap_or_default();
    let mut running: Vec<(String, String)> = Vec::new();
    for path in found::with_windows().into_iter().filter_map(exe_path) {
        let exe = file_of(&path);
        if exe == own || path.to_lowercase().starts_with(&windows) || running.iter().any(|(e, _)| *e == exe) {
            continue;
        }
        let name = file_description(&path).filter(|d| !d.trim().is_empty()).unwrap_or_else(|| exe.trim_end_matches(".exe").to_string());
        running.push((exe, name));
    }
    running.sort_by_key(|(_, n)| n.to_lowercase());
    let mut known = found::known_names();
    known.sort();
    entries(named, &running, &known)
}

/// `[game] games` with `exe`, or without it.
pub fn changed(named: &[String], exe: &str, add: bool) -> Vec<String> {
    let exe = file_of(exe);
    let mut out: Vec<String> = named.iter().filter(|n| file_of(n) != exe).cloned().collect();
    if add && !exe.is_empty() {
        out.push(exe);
    }
    out
}

fn faint(c: Rgba, a: u8) -> Rgba {
    Rgba(c.0, c.1, c.2, a)
}

/// Draws the page; how far it may be scrolled is reported, and `scroll` kept to it.
pub fn draw(p: &mut Painter, area: RectF, all: &[Entry], scroll: &mut f32, hits: &mut Vec<HitRegion>) {
    let theme = p.theme.clone();
    let words = TextStyle { size: 11.5, weight: 600, color: theme.text, align: Align::Center, ..TextStyle::default() };
    let head = RectF { h: HEAD, ..area };
    let back = RectF { w: 28.0, ..head };
    p.icon(GLYPH_BACK, back, 12.0, theme.text);
    hits.push(HitRegion { rect: back, action: Action::Game(GameAction::List), drag: false });
    let pick = "Pilih file .exe";
    let w = p.text_width(pick, &words).ceil() + 22.0;
    let chip = RectF { x: head.x + head.w - w, y: head.y + (HEAD - CHIP_H) / 2.0, w, h: CHIP_H };
    p.text("Game yang dikenali", RectF { x: back.x + back.w + 4.0, w: chip.x - back.x - back.w - 12.0, ..head }, &TextStyle { size: 13.5, align: Align::Left, ..words });
    p.round_rect(chip, CHIP_H / 2.0, faint(theme.text, 0x26));
    p.text(pick, chip, &words);
    hits.push(HitRegion { rect: chip, action: Action::Game(GameAction::PickGame), drag: false });

    let list = RectF { y: area.y + HEAD + 6.0, h: area.h - HEAD - 6.0, ..area };
    let long = all.len() as f32 * ROW;
    *scroll = scroll.min(long - list.h).max(0.0);
    crate::ui::scroll::report(list, *scroll, long, false, ROW);
    p.push_clip(list);
    for (i, e) in all.iter().enumerate() {
        let r = RectF { y: list.y + i as f32 * ROW - *scroll, h: ROW, ..list };
        if r.y + r.h <= list.y || r.y >= list.y + list.h {
            continue;
        }
        let (label, does) = match e.how {
            How::Named => ("Hapus", Some(GameAction::Forget(e.exe.clone()))),
            How::Runs => ("Tambah", Some(GameAction::Add(e.exe.clone()))),
            How::Known => ("Otomatis", None),
        };
        let w = p.text_width(label, &words).ceil() + 22.0;
        let b = RectF { x: r.x + r.w - w - 4.0, y: r.y + (ROW - CHIP_H) / 2.0, w, h: CHIP_H };
        let text = RectF { x: r.x + 4.0, y: r.y + 2.0, w: b.x - r.x - 14.0, h: 17.0 };
        p.text(&e.name, text, &TextStyle { size: 12.5, align: Align::Left, ..words });
        p.text(&e.exe, RectF { y: text.y + 16.0, h: 14.0, ..text }, &TextStyle { size: 10.5, weight: 400, color: faint(theme.text, 0xB0), align: Align::Left, ..words });
        match does {
            Some(does) => {
                p.round_rect(b, CHIP_H / 2.0, faint(theme.text, if e.how == How::Runs { 0x3A } else { 0x1E }));
                p.text(label, b, &words);
                let (top, end) = (b.y.max(list.y), (b.y + b.h).min(list.y + list.h));
                if end > top {
                    hits.push(HitRegion { rect: RectF { y: top, h: end - top, ..b }, action: Action::Game(does), drag: false });
                }
            }
            None => p.text(label, b, &TextStyle { color: theme.subtext, weight: 400, ..words }),
        }
    }
    p.pop_clip();
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn some() -> Vec<Entry> {
        let running = [("blender.exe", "Blender"), ("code.exe", "Visual Studio Code"), ("racer.exe", "Space Racer: Anniversary Edition Remastered and Then Some")].map(|(e, n)| (e.to_string(), n.to_string()));
        entries(&["D:\\Games\\Racer.exe".into(), "minecraft.exe".into()], &running, &["robloxplayerbeta.exe".into(), "valorant-win64-shipping.exe".into(), "racer.exe".into()])
    }

    #[test]
    fn every_program_stands_there_once_and_the_users_own_first() {
        let all: Vec<(String, How)> = some().into_iter().map(|e| (e.exe, e.how)).collect();
        let want = [("racer.exe", How::Named), ("minecraft.exe", How::Named), ("blender.exe", How::Runs), ("code.exe", How::Runs), ("robloxplayerbeta.exe", How::Known), ("valorant-win64-shipping.exe", How::Known)];
        assert_eq!(all, want.map(|(e, h)| (e.to_string(), h)));
        assert_eq!((some()[0].name.as_str().len() > 20, some()[1].name.as_str()), (true, "minecraft"));
    }

    #[test]
    fn a_game_is_added_once_and_taken_out_however_it_was_written() {
        let named = vec!["C:\\Games\\A.exe".to_string(), "b.exe".into()];
        assert_eq!(changed(&named, "D:\\x\\C.exe", true), ["C:\\Games\\A.exe", "b.exe", "c.exe"]);
        assert_eq!(changed(&named, "B.EXE", true), ["C:\\Games\\A.exe", "b.exe"]);
        assert_eq!(changed(&named, "a.exe", false), ["b.exe"]);
        assert_eq!(changed(&named, "", true), named);
    }
}
