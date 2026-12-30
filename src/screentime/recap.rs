//! A week told together: how much, by which apps, in which hours most work was
//! done, and the week before beside it. Weeks are from Monday to Sunday; the one
//! under way is held against the same days of the last.

use std::ops::RangeInclusive;

use serde::{Deserialize, Serialize};

use super::Log;
use crate::calendar::dates::Day;

const HOUR: u64 = 3_600_000;
/// Hours that are named together as the best ones.
const TOGETHER: usize = 2;
/// Less than this in them is no habit yet.
const LEAST: u64 = HOUR / 2;
/// A week with less is not worth a word on Monday.
const WORTH: u64 = HOUR;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Kind {
    Work,
    Fun,
    Other,
}

pub const KINDS: [Kind; 3] = [Kind::Work, Kind::Fun, Kind::Other];

impl Kind {
    pub fn title(self) -> &'static str {
        match self {
            Kind::Work => "Kerja",
            Kind::Fun => "Hiburan",
            Kind::Other => "Lainnya",
        }
    }

    pub fn next(self) -> Kind {
        match self {
            Kind::Work => Kind::Fun,
            Kind::Fun => Kind::Other,
            Kind::Other => Kind::Work,
        }
    }
}

/// What most people work with, by program. A browser is both, so it is neither
/// until the user says so.
const WORK: [&str; 62] = [
    "code", "code - insiders", "cursor", "windsurf", "antigravity", "devenv", "idea64", "pycharm64", "webstorm64", "phpstorm64", "rider64", "goland64", "clion64", "datagrip64", "studio64", "zed", "sublime_text",
    "notepad++", "windowsterminal", "openconsole", "pwsh", "powershell", "cmd", "warp", "gitextensions", "fork", "sourcetree", "githubdesktop", "gitkraken", "dbeaver", "heidisql", "ssms", "postman", "insomnia", "yaak",
    "docker desktop", "podman desktop", "claude", "codex", "figma", "excel", "winword", "powerpnt", "onenote", "soffice", "soffice.bin", "acrobat", "acrord32", "notion", "obsidian", "photoshop", "illustrator",
    "indesign", "adobe premiere pro", "afterfx", "resolve", "capcut", "audacity", "blender", "obs64", "xmind", "zotero",
];
const FUN: [&str; 20] = [
    "robloxplayerbeta", "steam", "steamwebhelper", "epicgameslauncher", "riotclientux", "riotclientservices", "leagueclientux", "battle.net", "javaw", "minecraft.windows", "spotify", "vlc", "mpc-hc64", "netflix",
    "tiktok", "primevideo", "disneyplus", "itunes", "stremio", "plex",
];

/// The kind of the program at `exe`; `games`: those Windows knows.
pub fn guessed(exe: &str, games: &[String]) -> Kind {
    let file = exe.rsplit(['\\', '/']).next().unwrap_or_default().to_lowercase();
    let stem = file.strip_suffix(".exe").unwrap_or(&file);
    if WORK.contains(&stem) {
        Kind::Work
    } else if FUN.contains(&stem) || (!stem.is_empty() && games.contains(&file)) {
        Kind::Fun
    } else {
        Kind::Other
    }
}

/// The Monday of `day`'s week.
pub fn monday(day: i64) -> i64 {
    day - i64::from(Day::from_number(day).weekday())
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub name: String,
    pub kind: Kind,
    pub ms: u64,
    /// In the days it is held against; None without any to hold against.
    pub before: Option<u64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Recap {
    pub days: RangeInclusive<i64>,
    pub used: u64,
    pub before: Option<u64>,
    /// By weekday from Monday: all, and work.
    pub by_day: [(u64, u64); 7],
    /// By `KINDS`.
    pub kinds: [u64; 3],
    /// By hour of the day, all days together: all, and work.
    pub by_hour: [(u64, u64); 24],
    /// The most used first.
    pub apps: Vec<Row>,
    pub kwh: Option<f64>,
    pub kwh_before: Option<f64>,
}

impl Recap {
    /// The week of `monday`, up to `today`.
    pub fn of(log: &Log, monday: i64, today: i64, games: &[String]) -> Recap {
        let end = (monday + 6).min(today);
        let days = monday..=end;
        let last = monday - 7..=end - 7;
        // Before it was counted there is nothing to hold it against; a day the
        // PC stayed off is another matter.
        let held = log.first_day().is_some_and(|f| f <= *last.start());
        let mut r = Recap {
            used: log.total(days.clone()),
            before: held.then(|| log.total(last.clone())),
            by_day: Default::default(),
            kinds: Default::default(),
            by_hour: Default::default(),
            apps: Vec::new(),
            kwh: log.kwh(days.clone()),
            kwh_before: log.kwh(last.clone()).filter(|_| held),
            days: days.clone(),
        };
        let old = log.apps(last);
        for a in log.apps(days.clone()) {
            let kind = log.kind(&a.name, games);
            r.kinds[kind as usize] += a.front;
            for d in days.clone() {
                let ms = log.front(d, &a.name);
                let at = &mut r.by_day[(d - monday) as usize];
                at.0 += ms;
                at.1 += if kind == Kind::Work { ms } else { 0 };
                for (h, ms) in log.hours(d, &a.name).into_iter().enumerate() {
                    r.by_hour[h].0 += ms;
                    r.by_hour[h].1 += if kind == Kind::Work { ms } else { 0 };
                }
            }
            let before = held.then(|| old.iter().find(|o| o.name == a.name).map_or(0, |o| o.front));
            r.apps.push(Row { name: a.name, kind, ms: a.front, before });
        }
        r
    }

    /// The hours most work is done in (from, to), or those the PC is used most
    /// where nothing counts as work; whether it was work.
    pub fn best_hours(&self) -> Option<(usize, usize, bool)> {
        let best = |of: &dyn Fn(usize) -> u64| {
            let sum = |h: usize| (h..h + TOGETHER).map(of).sum::<u64>();
            (0..=24 - TOGETHER).max_by_key(|h| (sum(*h), std::cmp::Reverse(*h))).filter(|h| sum(*h) >= LEAST)
        };
        let work = best(&|h| self.by_hour[h].1).map(|h| (h, true));
        work.or_else(|| best(&|h| self.by_hour[h].0).map(|h| (h, false))).map(|(h, w)| (h, h + TOGETHER, w))
    }

    /// The weekday (from Monday) with the most work.
    pub fn best_day(&self) -> Option<usize> {
        (0..7).max_by_key(|d| (self.by_day[*d].1, std::cmp::Reverse(*d))).filter(|d| self.by_day[*d].1 >= LEAST)
    }

    pub fn worth_telling(&self) -> bool {
        self.used >= WORTH
    }
}

/// "naik 12%", "turun 8%", "sama"; None when it was nothing before.
pub fn change(now: f64, before: f64) -> Option<String> {
    if before <= 0.0 {
        return None;
    }
    let p = ((now / before - 1.0) * 100.0).round();
    Some(match p {
        p if p > 0.0 => format!("naik {p:.0}%"),
        p if p < 0.0 => format!("turun {:.0}%", -p),
        _ => "sama".into(),
    })
}

/// "12 j 5 m", "45 m".
pub fn short(ms: u64) -> String {
    let m = ms / 60_000;
    match (m / 60, m % 60) {
        (0, m) => format!("{m} m"),
        (h, 0) => format!("{h} j"),
        (h, m) => format!("{h} j {m} m"),
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::screentime::App;

    /// Monday, 21 December 2026.
    pub const MONDAY: i64 = 20_808;
    const MIN: u64 = 60_000;

    /// Three weeks: the one of `MONDAY` is the second.
    pub fn log() -> Log {
        let mut l = Log::default();
        let app = |n: &str, exe: &str| App { name: n.into(), exe: format!("C:/x/{exe}") };
        for week in 0..3 {
            for d in 0..5 {
                let day = MONDAY - 7 + week * 7 + d;
                for (a, h, m) in [(app("Editor", "Code.exe"), 9, 50 + 10 * week as u64), (app("Editor", "Code.exe"), 10, 55), (app("Editor", "Code.exe"), 15, 20), (app("Browser", "chrome.exe"), 13, 45), (app("Space Racer", "racer.exe"), 20, 60 - 20 * week as u64)] {
                    l.add_at(day, h, &a, m * MIN);
                }
                l.awake(day, 540, 6 * HOUR, Some(150.0 + 10.0 * week as f32), None);
            }
        }
        l
    }

    #[test]
    fn a_week_is_told_with_the_one_before_it() {
        assert_eq!((monday(MONDAY), monday(MONDAY + 6), monday(MONDAY + 7)), (MONDAY, MONDAY, MONDAY + 7));
        let r = Recap::of(&log(), MONDAY, MONDAY + 10, &["racer.exe".into()]);
        assert_eq!(r.days, MONDAY..=MONDAY + 6);
        // 60+55+20+45+40 minutes a day, five days; the week before 50 and 60.
        assert_eq!((r.used / MIN, r.before.unwrap() / MIN), (5 * 220, 5 * 230));
        assert_eq!(r.kinds.map(|k| k / MIN), [5 * 135, 5 * 40, 5 * 45]);
        assert_eq!(r.best_hours(), Some((9, 11, true)));
        assert_eq!(r.best_day(), Some(0));
        assert_eq!((r.by_day[0].1 / MIN, r.by_day[6].0), (135, 0));
        let first = &r.apps[0];
        assert_eq!((first.name.as_str(), first.kind, first.ms / MIN, first.before.unwrap() / MIN), ("Editor", Kind::Work, 5 * 135, 5 * 125));
        assert!(r.kwh > r.kwh_before && r.worth_telling());
    }

    #[test]
    fn a_week_under_way_is_held_against_the_same_days() {
        // Wednesday of the third week.
        let r = Recap::of(&log(), MONDAY + 7, MONDAY + 9, &[]);
        assert_eq!((r.days.clone(), r.used / MIN, r.before.unwrap() / MIN), (MONDAY + 7..=MONDAY + 9, 3 * 210, 3 * 220));
    }

    #[test]
    fn what_was_not_counted_yet_is_not_nothing() {
        let mut l = Log::default();
        l.add_at(MONDAY + 3, 9, &App { name: "Editor".into(), exe: "code.exe".into() }, 2 * HOUR);
        // Counted from Thursday on: neither week before can be told.
        assert_eq!(Recap::of(&l, MONDAY, MONDAY + 7, &[]).before, None);
        assert_eq!(Recap::of(&l, MONDAY + 7, MONDAY + 7, &[]).before, None);
        assert!(Recap::of(&l, MONDAY + 14, MONDAY + 15, &[]).before.is_some());
    }

    #[test]
    fn old_days_without_hours_still_count_but_name_none() {
        let mut l = Log::default();
        l.add(MONDAY, &App { name: "Editor".into(), exe: "code.exe".into() }, 5 * HOUR);
        let r = Recap::of(&l, MONDAY, MONDAY, &[]);
        assert_eq!((r.used, r.best_hours(), r.best_day()), (5 * HOUR, None, Some(0)));
    }

    #[test]
    fn hours_are_named_without_work_too() {
        let mut l = Log::default();
        l.add_at(MONDAY, 20, &App { name: "Browser".into(), exe: "chrome.exe".into() }, HOUR);
        assert_eq!(Recap::of(&l, MONDAY, MONDAY, &[]).best_hours(), Some((19, 21, false)));
    }

    #[test]
    fn the_user_says_what_is_work() {
        let mut l = log();
        assert_eq!(l.kind("Browser", &[]), Kind::Other);
        l.set_kind("Browser", Kind::Work);
        assert_eq!(l.kind("Browser", &[]), Kind::Work);
        assert_eq!((guessed("C:\\a\\Code.exe", &[]), guessed("racer.exe", &["racer.exe".into()]), guessed("", &["".into()])), (Kind::Work, Kind::Fun, Kind::Other));
        assert!(WORK.iter().chain(&FUN).all(|n| *n == n.to_lowercase()));
        assert_eq!(KINDS.map(|k| k.next().next().next()), KINDS);
    }

    #[test]
    fn changes_and_times_are_short() {
        assert_eq!([change(112.0, 100.0), change(92.0, 100.0), change(100.0, 100.0), change(5.0, 0.0)], [Some("naik 12%".into()), Some("turun 8%".into()), Some("sama".into()), None]);
        assert_eq!([short(0), short(45 * MIN), short(2 * HOUR), short(725 * MIN)], ["0 m", "45 m", "2 j", "12 j 5 m"]);
    }
}
