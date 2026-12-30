//! A day of the PC as a text file: how long it was on, which apps were used,
//! and what the electricity comes to. In `data\laporan`, one file a day.
//! Indonesian only, like the rest of this fork's own parts.

use std::fmt::Write as _;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use super::energy::usual;
use super::recap::{self, KINDS, Recap};
use super::{Log, MINUTE};
use crate::calendar::dates::Day;
use crate::config::ScreenTimeCfg;
use crate::{kept, log};

/// Files kept: a year.
const FILES: usize = 366;
const WEEKS: usize = 53;
const WEEK: &str = "minggu-";
const APPS: usize = 15;
const NAME_W: usize = 30;

pub const DAYS: [&str; 7] = ["Senin", "Selasa", "Rabu", "Kamis", "Jumat", "Sabtu", "Minggu"];
pub const MONTHS: [&str; 12] =
    ["Januari", "Februari", "Maret", "April", "Mei", "Juni", "Juli", "Agustus", "September", "Oktober", "November", "Desember"];

/// The settings, for the counting thread too.
static CFG: Mutex<Option<ScreenTimeCfg>> = Mutex::new(None);

pub fn set(cfg: &ScreenTimeCfg) {
    if let Ok(mut c) = CFG.lock() {
        *c = Some(cfg.clone());
    }
}

pub fn cfg() -> ScreenTimeCfg {
    CFG.lock().ok().and_then(|c| c.clone()).unwrap_or_default()
}

fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push('.');
        }
        out.push(c);
    }
    out
}

/// "Rp1.930": no more exact than the estimate is.
pub fn rupiah(v: f64) -> String {
    let step = if v < 10_000.0 { 10.0 } else if v < 100_000.0 { 100.0 } else { 1000.0 };
    format!("Rp{}", grouped(((v / step).round() * step).max(0.0) as u64))
}

/// "1,33 kWh", "36,4 kWh", "438 kWh".
pub fn kwh(v: f64) -> String {
    let digits = if v < 10.0 { 2 } else if v < 100.0 { 1 } else { 0 };
    format!("{} kWh", format!("{v:.digits$}").replace('.', ","))
}

fn time(ms: u64) -> String {
    let m = ms / MINUTE;
    match (m / 60, m % 60) {
        (0, 0) => "di bawah 1 menit".into(),
        (0, m) => format!("{m} menit"),
        (h, 0) => format!("{h} jam"),
        (h, m) => format!("{h} jam {m} menit"),
    }
}

fn clock(minute: u16) -> String {
    format!("{:02}.{:02}", minute / 60, minute % 60)
}

/// At most `NAME_W` letters, and filled up to that.
fn name(n: &str) -> String {
    let short: String = if n.chars().count() > NAME_W { n.chars().take(NAME_W - 3).chain("...".chars()).collect() } else { n.into() };
    format!("{short:<NAME_W$}")
}

/// The day in words; None when there is nothing to tell.
pub fn text(log: &Log, day: i64, price: f64, laptop: bool) -> Option<String> {
    let used = log.total(day..=day);
    let none = Default::default();
    let e = log.energy.get(&day).unwrap_or(&none);
    if used == 0 && e.on == 0 {
        return None;
    }
    let d = Day::from_number(day);
    let mut t = format!("LAPORAN PEMAKAIAN PC\n{}, {} {} {}\n\n", DAYS[d.weekday() as usize], d.day, MONTHS[usize::from(d.month) - 1], d.year);
    let mut line = |a: &str, b: &str| {
        let _ = writeln!(t, "{}", format!("{a:<22}{b}").trim_end());
    };
    if e.on > 0 {
        line("PC nyala", &format!("{} ({} sampai {})", time(e.on), clock(e.from), clock(e.to)));
    }
    line("Dipakai", &time(used));
    // On the day it began, the apps have been counted for longer.
    let whole = e.on >= used;
    if e.on > 0 && whole {
        line("Tidak dipakai", &time(e.on - used));
    }
    line("", "");
    line("LISTRIK (perkiraan)", "");
    match (e.kwh(), e.average_watts()) {
        (Some(all), Some(average)) => {
            line("Hari ini", &format!("{}, sekitar {}", kwh(all), rupiah(all * price)));
            line("Rata-rata", &format!("{average:.0} W"));
            line("Tertinggi", &format!("{:.0} W", e.most));
            if let Some(idle) = e.idle_kwh().filter(|_| whole) {
                line("Saat tidak dipakai", &format!("{}, sekitar {}", kwh(idle), rupiah(idle * price)));
            }
        }
        _ => line("Belum bisa dihitung.", "Watt CPU atau GPU tidak terbaca. Coba jalankan MSI Afterburner."),
    }
    if let Some(u) = usual(&log.energy, day) {
        line("", "");
        line("PROYEKSI KALAU BEGINI TERUS", "");
        for (what, days) in [("Seminggu", 7.0), ("Sebulan (30 hari)", 30.0), ("Setahun", 365.0)] {
            line(what, &format!("{:<12}{}", kwh(u.kwh * days), rupiah(u.kwh * days * price)));
        }
        let from = match u.days {
            0 => "Masih kasar: baru dari satu hari. Makin lama dicatat, makin pas.".to_string(),
            n => format!("Dari rata-rata {n} hari sebelumnya: {} sehari.", kwh(u.kwh)),
        };
        line(&from, "");
    }
    let apps = log.apps(day..=day);
    if !apps.is_empty() {
        line("", "");
        line("APLIKASI", "");
        for (i, a) in apps.iter().filter(|a| a.front >= MINUTE).take(APPS).enumerate() {
            let power = e.app_kwh(&a.name).map(kwh).unwrap_or_default();
            line(&format!("{:>2}. {}  {:<18}{power}", i + 1, name(&a.name), time(a.front)), "");
        }
    }
    line("", "");
    line("CATATAN", "");
    let how = if laptop {
        [
            "- Pakai baterai: dibaca langsung dari baterainya. Dicolok: yang diukur cuma CPU",
            "  dan GPU, sisanya (layar, motherboard, RAM, kipas, charger) perkiraan.",
            "- Mengisi baterai tidak dihitung lagi: sudah terhitung waktu baterainya dipakai.",
        ]
        .as_slice()
    } else {
        [
            "- Yang diukur cuma CPU dan GPU. Sisanya (motherboard, RAM, kipas, power supply)",
            "  perkiraan. Monitor dan speaker tidak dihitung.",
        ]
        .as_slice()
    };
    how.iter().for_each(|l| line(l, ""));
    if e.measured > 0 && e.measured + MINUTE < e.on {
        line(&format!("- Watt terbaca {} dari {}. Sisanya dianggap sama rata.", time(e.measured), time(e.on)), "");
    }
    if e.on > 0 && !whole {
        line(&format!("- Listrik baru dicatat sejak {}.", clock(e.from)), "");
    }
    line("- Listrik per aplikasi: seluruh PC selama aplikasi itu di depan.", "");
    line(&format!("- Tarif Rp{} per kWh, belum termasuk pajak.", tariff(price)), "");
    line("  Gantinya di config.toml: price di bagian [screentime].", "");
    Some(t.replace('\n', "\r\n"))
}

fn tariff(price: f64) -> String {
    let cents = (price * 100.0).round() as u64;
    match cents % 100 {
        0 => grouped(cents / 100),
        c => format!("{},{c:02}", grouped(cents / 100)),
    }
}

fn file(dir: &Path, day: i64) -> PathBuf {
    let d = Day::from_number(day);
    dir.join(format!("{:04}-{:02}-{:02}.txt", d.year, d.month, d.day))
}

/// "Senin, 21 Desember".
fn long_date(day: i64) -> String {
    let d = Day::from_number(day);
    format!("{}, {} {}", DAYS[d.weekday() as usize], d.day, MONTHS[usize::from(d.month) - 1])
}

/// How it stands to the week before, in brackets.
fn against(now: f64, before: Option<f64>) -> String {
    match before.map(|b| recap::change(now, b)) {
        Some(Some(c)) if c == "sama" => " (sama seperti minggu sebelumnya)".into(),
        Some(Some(c)) => format!(" ({c} dari minggu sebelumnya)"),
        _ => String::new(),
    }
}

/// The week in words.
pub fn week_text(r: &Recap, price: f64) -> String {
    const BAR: f32 = 24.0;
    let mut t = String::from("REKAP MINGGUAN\n");
    let mut line = |a: &str, b: &str| {
        let _ = writeln!(t, "{}", format!("{a:<22}{b}").trim_end());
    };
    let year = Day::from_number(*r.days.end()).year;
    line(&format!("{} sampai {} {year}", long_date(*r.days.start()), long_date(*r.days.end())), "");
    line("", "");
    line("Dipakai", &format!("{}{}", time(r.used), against(r.used as f64, r.before.map(|b| b as f64))));
    for (k, ms) in KINDS.into_iter().zip(r.kinds) {
        line(k.title(), &format!("{} ({:.0}%)", time(ms), ms as f64 / r.used.max(1) as f64 * 100.0));
    }
    line("", "");
    match r.best_hours() {
        Some((a, b, true)) => line("Jam paling produktif", &format!("{a:02}.00 sampai {b:02}.00")),
        Some((a, b, false)) => line("Paling sering dipakai", &format!("{a:02}.00 sampai {b:02}.00")),
        None => line("Jam paling produktif", "belum cukup data"),
    }
    if let Some(d) = r.best_day() {
        line("Hari paling produktif", &format!("{} ({} kerja)", DAYS[d], time(r.by_day[d].1)));
    }
    line("", "");
    line("PER HARI", "");
    let most = r.by_day.iter().map(|d| d.0).max().unwrap_or(0).max(1) as f32;
    for (d, (all, _)) in r.by_day.iter().enumerate().take((r.days.end() - r.days.start() + 1) as usize) {
        line(DAYS[d], format!("{:<18}{}", if *all == 0 { "-".into() } else { time(*all) }, "#".repeat((*all as f32 / most * BAR).round() as usize)).trim_end());
    }
    line("", "");
    line("APLIKASI PALING MAKAN WAKTU", "");
    for (i, a) in r.apps.iter().filter(|a| a.ms >= MINUTE).take(APPS).enumerate() {
        let was = match a.before {
            Some(0) => "baru minggu ini".to_string(),
            Some(b) => recap::change(a.ms as f64, b as f64).unwrap_or_default(),
            None => String::new(),
        };
        line(&format!("{:>2}. {}  {:<18}{:<10}{was}", i + 1, name(&a.name), time(a.ms), a.kind.title()), "");
    }
    if let Some(k) = r.kwh {
        line("", "");
        line("LISTRIK (perkiraan)", &format!("{}, sekitar {}{}", kwh(k), rupiah(k * price), against(k, r.kwh_before)));
    }
    line("", "");
    line("CATATAN", "");
    if r.before.is_none() {
        line("- Belum dibandingkan: minggu sebelumnya belum dicatat penuh.", "");
    }
    line("- Kerja, Hiburan, atau Lainnya ditebak dari aplikasinya. Browser masuk Lainnya.", "");
    line("  Bisa diganti di tab Screen time, Rekap: klik nama aplikasinya.", "");
    t.replace('\n', "\r\n")
}

/// Writes the week's file, named after its Monday.
pub fn write_week(dir: &Path, r: &Recap) -> io::Result<PathBuf> {
    let d = Day::from_number(*r.days.start());
    let to = dir.join(format!("{WEEK}{:04}-{:02}-{:02}.txt", d.year, d.month, d.day));
    std::fs::create_dir_all(dir)?;
    kept::write_plain(&to, week_text(r, cfg().price).as_bytes())?;
    let all = ours(dir, WEEK);
    for old in &all[..all.len().saturating_sub(WEEKS)] {
        let _ = std::fs::remove_file(old);
    }
    Ok(to)
}

/// Our own files in `dir` whose name starts so, the oldest first; anything
/// else there is let be.
fn ours(dir: &Path, start: &str) -> Vec<PathBuf> {
    let is_date = |n: &str| n.len() == 14 && n.ends_with(".txt") && n[..10].bytes().enumerate().all(|(i, b)| if i == 4 || i == 7 { b == b'-' } else { b.is_ascii_digit() });
    let is = |n: &str| n.strip_prefix(start).is_some_and(is_date);
    let mut all: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_str().is_some_and(|n| n.is_ascii() && is(n)))
        .map(|e| e.path())
        .collect();
    all.sort();
    all
}

/// Writes the day's file; where it is, or None when there is nothing to tell.
pub fn write(dir: &Path, log: &Log, day: i64) -> io::Result<Option<PathBuf>> {
    let Some(t) = text(log, day, cfg().price, crate::game::watts::laptop()) else { return Ok(None) };
    std::fs::create_dir_all(dir)?;
    let to = file(dir, day);
    kept::write_plain(&to, t.as_bytes())?;
    let all = ours(dir, "");
    for old in &all[..all.len().saturating_sub(FILES)] {
        let _ = std::fs::remove_file(old);
    }
    Ok(Some(to))
}

/// The bin in the tab: what was counted goes, and so do the files made of it.
pub fn forget(dir: &Path) {
    for f in ours(dir, "").into_iter().chain(ours(dir, WEEK)) {
        if let Err(e) = std::fs::remove_file(f) {
            log::debug(&format!("deleting a report failed: {e}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screentime::App;

    const HOUR: u64 = 60 * MINUTE;

    fn log() -> Log {
        let mut l = Log::default();
        let day = Day { year: 2026, month: 12, day: 27 }.number();
        for back in 0..=4 {
            l.awake(day - back, 8 * 60, 2 * HOUR, Some(400.0), Some("Space Racer"));
            l.awake(day - back, 14 * 60 + 5, 6 * HOUR, Some(100.0), None);
            l.add(day - back, &App { name: "Space Racer".into(), exe: String::new() }, 2 * HOUR);
        }
        l.add(day, &App { name: "An app with a name that never seems to end".into(), exe: String::new() }, 65 * MINUTE);
        l
    }

    #[test]
    fn numbers_are_written_as_in_indonesia() {
        assert_eq!([rupiah(4.0), rupiah(1925.4), rupiah(52_049.0), rupiah(1_633_400.0)], ["Rp0", "Rp1.930", "Rp52.000", "Rp1.633.000"]);
        assert_eq!([kwh(1.333), kwh(36.44), kwh(438.2)], ["1,33 kWh", "36,4 kWh", "438 kWh"]);
        assert_eq!([tariff(1444.7), tariff(1352.0)], ["1.444,70", "1.352"]);
        assert_eq!([time(0), time(5 * MINUTE), time(HOUR), time(61 * MINUTE)], ["di bawah 1 menit", "5 menit", "1 jam", "1 jam 1 menit"]);
    }

    /// NP_SHOW=1 prints it.
    #[test]
    fn a_day_is_told_with_its_electricity_and_what_a_month_comes_to() {
        let l = log();
        let day = Day { year: 2026, month: 12, day: 27 }.number();
        let laptop = text(&l, day, 1444.7, true).unwrap();
        assert!(laptop.contains("dari baterainya") && !laptop.contains("Monitor") && laptop.lines().all(|l| l.chars().count() <= 90));
        let t = text(&l, day, 1444.7, false).unwrap();
        if std::env::var("NP_SHOW").is_ok() {
            println!("{t}");
        }
        // 2 h at 400 W and 6 h at 100 W: 1.4 kWh a day.
        for part in [
            "Minggu, 27 Desember 2026",
            "8 jam (08.00 sampai 14.05)",
            "1,40 kWh, sekitar Rp2.020",
            "Tertinggi             400 W",
            "Saat tidak dipakai    0,60 kWh",
            "Sebulan (30 hari)     42,0 kWh    Rp60.700",
            "rata-rata 3 hari",
            " 1. Space Racer ",
            " 2. An app with a name that nev...",
            "Rp1.444,70 per kWh",
        ] {
            assert!(t.contains(part), "{part:?} is not in\n{t}");
        }
        assert!(t.lines().all(|l| l.chars().count() <= 90 && l.trim_end() == l), "{t}");
        assert_eq!(text(&l, day + 1, 1444.7, false), None);
    }

    /// NP_SHOW=1 prints it.
    #[test]
    fn a_week_is_told_with_its_best_hours_and_the_one_before() {
        use recap::tests::{MONDAY, log};
        let r = Recap::of(&log(), MONDAY, MONDAY + 7, &["racer.exe".into()]);
        let t = week_text(&r, 1444.7);
        if std::env::var("NP_SHOW").is_ok() {
            println!("{t}");
        }
        for part in [
            "Senin, 21 Desember sampai Minggu, 27 Desember 2026",
            "Dipakai               18 jam 20 menit (turun 4% dari minggu sebelumnya)",
            "Kerja                 11 jam 15 menit (61%)",
            "Jam paling produktif  09.00 sampai 11.00",
            "Hari paling produktif Senin (2 jam 15 menit kerja)",
            "Minggu                -",
            " 1. Editor ",
            "naik 8%",
            "LISTRIK (perkiraan)",
        ] {
            assert!(t.contains(part), "{part:?} is not in\n{t}");
        }
        assert!(!t.contains("Belum dibandingkan") && t.lines().all(|l| l.chars().count() <= 90 && l.trim_end() == l), "{t}");
        let dir = std::env::temp_dir().join(format!("pixelperch-rekap-{}", std::process::id()));
        assert!(write_week(&dir, &r).unwrap().ends_with("minggu-2026-12-21.txt"));
        write(&dir, &super::tests::log(), Day { year: 2026, month: 12, day: 27 }.number()).unwrap();
        assert_eq!((ours(&dir, "").len(), ours(&dir, WEEK).len()), (1, 1));
        forget(&dir);
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn without_watts_it_says_so_instead_of_nothing_used() {
        let mut l = Log::default();
        l.awake(100, 600, HOUR, None, None);
        let t = text(&l, 100, 1444.7, false).unwrap();
        assert!(t.contains("Belum bisa dihitung") && !t.contains("PROYEKSI") && !t.contains("Hari ini"), "{t}");
    }

    #[test]
    fn a_year_of_files_is_kept_and_other_files_are_let_be() {
        let dir = std::env::temp_dir().join(format!("pixelperch-laporan-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("catatan.txt"), "mine").unwrap();
        for d in 0..FILES as i64 {
            std::fs::write(file(&dir, 1000 + d), "").unwrap();
        }
        let l = log();
        let day = Day { year: 2026, month: 12, day: 27 }.number();
        let to = write(&dir, &l, day).unwrap().unwrap();
        assert!(to.ends_with("2026-12-27.txt") && !file(&dir, 1000).exists() && file(&dir, 1001).exists());
        assert_eq!(write(&dir, &l, day + 1).unwrap(), None);
        forget(&dir);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
