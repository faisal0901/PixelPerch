//! Looks every few seconds which app is in front and whether anyone is
//! there, on a thread of its own.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use windows::Win32::Foundation::LUID;
use windows::Win32::System::Power::{CallNtPowerInformation, ES_DISPLAY_REQUIRED, SystemExecutionState};
use windows::Win32::System::SystemInformation::{GetLocalTime, GetTickCount, GetTickCount64};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::Win32::UI::WindowsAndMessaging::{GA_ROOTOWNER, GetAncestor, GetForegroundWindow, GetWindowThreadProcessId};

use super::recap::{self, Kind, Recap};
use super::{App, Log, report};
use crate::events::{AppEvent, EventSender};
use crate::game::found::known_names;
use crate::calendar::dates::Day;
use crate::game::{afterburner, watts};
use crate::taskbar::winwatch::{class_of, process_of};
use crate::taskmgr::calc::{display_fallback, luid_busy};
use crate::taskmgr::sys::{Pdh, ProcReader, exe_path, file_description, nvidia_luid};
use crate::{kept, log, net};

const EVERY: Duration = Duration::from_secs(5);
/// What runs behind the front is looked for at every so many looks.
const LOOKS: u32 = 6;
/// A longer gap was sleep, not use.
const MOST_MS: u64 = 10_000;
/// Nobody is there after this long without keys or mouse, unless something
/// plays.
const AWAY_MS: u32 = 2 * 60_000;
const SAVE_MS: u64 = 60_000;
/// The day's report is written this often, in case the power goes, and once
/// more when Windows shuts down.
const REPORT_MS: u64 = 10 * 60_000;

/// Windows' own surfaces, and the lock screen: no app is used.
const NOT_APPS: [&str; 8] = [
    "lockapp.exe",
    "logonui.exe",
    "searchhost.exe",
    "searchapp.exe",
    "startmenuexperiencehost.exe",
    "shellexperiencehost.exe",
    "textinputhost.exe",
    "screenclippinghost.exe",
];
/// Explorer's folders; its other windows are the desktop and the taskbar.
const FOLDERS: [&str; 2] = ["CabinetWClass", "ExploreWClass"];

#[derive(Default)]
struct State {
    log: Log,
    off: bool,
    dirty: bool,
    saved_at: u64,
}

/// The counting; it ends when this is dropped.
pub struct Counter {
    state: Arc<Mutex<State>>,
    file: PathBuf,
    /// Where the reports go.
    reports: PathBuf,
}

fn locked(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

fn save(s: &mut State, file: &Path) {
    if !s.dirty {
        return;
    }
    s.saved_at = unsafe { GetTickCount64() };
    match kept::save(file, &s.log) {
        Ok(()) => s.dirty = false,
        Err(e) => log::debug(&format!("keeping the screen time failed: {e}")),
    }
}

fn tell(s: &State, reports: &Path, day: i64) {
    if report::cfg().report
        && let Err(e) = report::write(reports, &s.log, day)
    {
        log::debug(&format!("writing the day's report failed: {e}"));
    }
}

/// Once a week, about the one that has ended.
fn tell_week(s: &mut State, reports: &Path, today: i64, tx: &EventSender) {
    let last = recap::monday(today) - 7;
    if s.log.told >= last {
        return;
    }
    s.log.told = last;
    s.dirty = true;
    if !report::cfg().report {
        return;
    }
    let r = Recap::of(&s.log, last, today, &known_names());
    if !r.worth_telling() {
        return;
    }
    if let Err(e) = report::write_week(reports, &r) {
        log::debug(&format!("writing the week's recap failed: {e}"));
    }
    tx.send(AppEvent::WeekRecap(match r.best_hours() {
        Some((a, b, true)) => format!("{}, paling produktif jam {a:02}.00 - {b:02}.00", recap::short(r.used)),
        _ => format!("Dipakai {}", recap::short(r.used)),
    }));
}

impl Counter {
    /// `tx`: who hears on Monday that there is a recap.
    pub fn start(file: PathBuf, reports: PathBuf, tx: Option<EventSender>) -> Counter {
        let mut log: Log = kept::load(&file);
        log.forget(Day::today().number());
        let state = Arc::new(Mutex::new(State { log, saved_at: unsafe { GetTickCount64() }, ..State::default() }));
        let (shared, to, tells) = (state.clone(), file.clone(), reports.clone());
        net::spawn("screen-time", move || run(&shared, &to, &tells, tx));
        Counter { state, file, reports }
    }

    /// The PC is about to go off: nothing after this may come through.
    pub fn finish(&self) {
        let mut s = locked(&self.state);
        save(&mut s, &self.file);
        tell(&s, &self.reports, Day::today().number());
    }

    /// The report of a day as of now, to be opened.
    pub fn report(&self, day: i64) -> Option<PathBuf> {
        let s = locked(&self.state);
        report::write(&self.reports, &s.log, day).inspect_err(|e| log::debug(&format!("the report failed: {e}"))).ok()?
    }

    /// The week's recap as a file, to be opened.
    pub fn week(&self, r: &Recap) -> Option<PathBuf> {
        report::write_week(&self.reports, r).inspect_err(|e| log::debug(&format!("the recap failed: {e}"))).ok()
    }

    pub fn set_kind(&self, name: &str, kind: Kind) {
        let mut s = locked(&self.state);
        s.log.set_kind(name, kind);
        s.dirty = true;
        save(&mut s, &self.file);
    }

    pub fn log(&self) -> Log {
        locked(&self.state).log.clone()
    }

    pub fn clear(&self) {
        let mut s = locked(&self.state);
        // Forgotten is forgotten: nothing of it is told on Monday.
        s.log = Log { told: recap::monday(Day::today().number()) - 7, ..Log::default() };
        s.dirty = true;
        save(&mut s, &self.file);
        report::forget(&self.reports);
    }
}

impl Drop for Counter {
    fn drop(&mut self) {
        self.finish();
        locked(&self.state).off = true;
    }
}

/// The minute of the day.
fn minute() -> u16 {
    let t = unsafe { GetLocalTime() };
    t.wHour * 60 + t.wMinute
}

/// What the PC takes: from Windows and the card's driver, what they can't tell
/// from MSI Afterburner while it runs.
struct Sensors {
    processor: watts::Processor,
    card: Option<LUID>,
    /// Says whether a laptop's card is awake; no other PC needs it.
    engines: Option<Pdh>,
}

impl Sensors {
    fn open() -> Sensors {
        let card = nvidia_luid();
        Sensors { processor: watts::Processor::open(), card, engines: card.filter(|_| watts::laptop()).and_then(|_| Pdh::open()) }
    }

    /// Of the whole PC.
    fn read(&self) -> Option<f32> {
        let cpu = self.processor.read();
        // On battery that tells it all.
        if let Some(all) = watts::battery_draw() {
            return watts::whole(None, None, true, Some(all));
        }
        let gpu = self.card.and_then(|c| {
            let awake = self.engines.as_ref().is_some_and(|e| {
                e.collect();
                luid_busy(&e.gpu_instances(), c.LowPart)
            });
            watts::card(c, awake).power
        });
        let shared = if cpu.is_none() || gpu.is_none() { afterburner::read().unwrap_or_default() } else { Default::default() };
        watts::whole(cpu.or(shared.cpu_power), gpu.or(shared.gpu_power), watts::laptop(), None)
    }
}

fn run(state: &Mutex<State>, file: &Path, reports: &Path, tx: Option<EventSender>) {
    let mut finder = Finder::default();
    let sensors = Sensors::open();
    let mut last = unsafe { GetTickCount64() };
    let (mut running, mut looks) = (BTreeSet::new(), 0);
    let (mut told, mut day) = (last, Day::today().number());
    loop {
        std::thread::sleep(EVERY);
        let now = unsafe { GetTickCount64() };
        let ms = now - std::mem::replace(&mut last, now);
        let awake = ms <= MOST_MS;
        let here = awake && present(idle_ms(), playing());
        let app = if here { finder.in_front() } else { None };
        if here {
            if looks % LOOKS == 0 {
                let known = locked(state).log.known().clone();
                running = finder.running(&known);
            }
            looks = looks.wrapping_add(1);
        }
        // Asked after a sleep too: the next look counts from here.
        let watts = sensors.read().filter(|_| awake);
        let mut s = locked(state);
        if s.off {
            return;
        }
        let today = Day::today().number();
        if today != day {
            // The PC was on past midnight, or slept through it.
            tell(&s, reports, std::mem::replace(&mut day, today));
        }
        if awake {
            s.log.awake(today, minute(), ms, watts, app.as_ref().map(|a| a.name.as_str()));
            s.dirty = true;
        }
        if here {
            let front = app.as_ref().map(|a| a.name.as_str());
            for name in running.iter().filter(|n| Some(n.as_str()) != front) {
                s.log.add_behind(today, name, ms);
                s.dirty = true;
            }
        }
        if let Some(app) = app {
            s.log.add_at(today, usize::from(minute() / 60), &app, ms);
            s.dirty = true;
        }
        // Somebody is there to hear it, not the lock screen on Monday morning.
        if here && let Some(tx) = &tx {
            tell_week(&mut s, reports, today, tx);
        }
        if now - s.saved_at >= SAVE_MS {
            save(&mut s, file);
        }
        if now - told >= REPORT_MS {
            told = now;
            tell(&s, reports, today);
        }
    }
}

fn present(idle: u32, playing: bool) -> bool {
    idle < AWAY_MS || playing
}

fn idle_ms() -> u32 {
    let mut i = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    if unsafe { GetLastInputInfo(&mut i) }.as_bool() { unsafe { GetTickCount() }.wrapping_sub(i.dwTime) } else { 0 }
}

/// Something keeps the screen on: a video, a game, a call.
fn playing() -> bool {
    let mut state = 0u32;
    let out = Some((&mut state as *mut u32).cast());
    let read = unsafe { CallNtPowerInformation(SystemExecutionState, None, 0, out, size_of::<u32>() as u32) };
    read.is_ok() && state & ES_DISPLAY_REQUIRED.0 != 0
}

/// Whether a window of this kind, of this program, is an app in use.
fn is_app(exe: &str, class: &str) -> bool {
    match file_of(exe).as_str() {
        "" => false,
        "explorer.exe" => FOLDERS.contains(&class),
        f => !NOT_APPS.contains(&f),
    }
}

fn file_of(path: &str) -> String {
    Path::new(path).file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// Windows' own programs run all the time, or sleep after they were closed.
fn is_windows_own(exe: &str) -> bool {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into()).to_lowercase();
    exe.to_lowercase().starts_with(&format!("{root}\\")) || file_of(exe) == "explorer.exe"
}

#[derive(Default)]
struct Finder {
    /// The last window looked at, and what it was.
    last: Option<(isize, u32, Option<App>)>,
    names: HashMap<String, String>,
    procs: ProcReader,
}

impl Finder {
    fn in_front(&mut self) -> Option<App> {
        // A dialog belongs to its app's window.
        let front = unsafe { GetAncestor(GetForegroundWindow(), GA_ROOTOWNER) };
        if front.is_invalid() {
            return None;
        }
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(front, Some(&mut pid)) };
        if pid == std::process::id() {
            return None;
        }
        let key = (front.0 as isize, pid);
        if let Some((hwnd, p, app)) = &self.last
            && (*hwnd, *p) == key
        {
            return app.clone();
        }
        let (app_pid, path) = process_of(front);
        let exe = if path.is_empty() { self.image(app_pid) } else { path };
        let app = is_app(&exe, &class_of(front)).then(|| App { name: self.name(&exe), exe });
        self.last = Some((key.0, key.1, app.clone()));
        app
    }

    /// Which of the `known` apps (name, program) run now, with a window or
    /// without. Others are never counted: most of what runs is no app.
    fn running(&mut self, known: &BTreeMap<String, String>) -> BTreeSet<String> {
        let files: HashMap<String, &String> = known.iter().filter(|(_, exe)| !is_windows_own(exe)).map(|(name, exe)| (file_of(exe), name)).collect();
        let mut out = BTreeSet::new();
        for p in self.procs.read() {
            let Some(name) = files.get(&p.image.to_lowercase()) else { continue };
            // Two apps may have programs of the same name; and one that was
            // updated is in another folder.
            let name = exe_path(p.id.pid).map_or_else(|| name.to_string(), |exe| self.name(&exe));
            if known.contains_key(&name) {
                out.insert(name);
            }
        }
        out
    }

    /// Only the program's name: some games don't let anyone look at them.
    fn image(&mut self, pid: u32) -> String {
        self.procs.read().into_iter().find(|p| p.id.pid == pid).map(|p| p.image).unwrap_or_default()
    }

    fn name(&mut self, exe: &str) -> String {
        if let Some(n) = self.names.get(exe) {
            return n.clone();
        }
        let file = Path::new(exe).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let name = file_description(exe).unwrap_or_else(|| display_fallback(&file));
        self.names.insert(exe.into(), name.clone());
        name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn away_means_no_input_and_nothing_playing() {
        assert!(present(0, false) && present(AWAY_MS - 1, false));
        assert!(!present(AWAY_MS, false) && present(AWAY_MS, true));
    }

    #[test]
    fn windows_own_surfaces_are_no_apps() {
        assert!(is_app("C:\\Windows\\explorer.exe", "CabinetWClass"));
        assert!(!is_app("C:\\Windows\\explorer.exe", "Progman"));
        assert!(!is_app("C:\\Windows\\SystemApps\\x\\LockApp.exe", "Windows.UI.Core.CoreWindow"));
        assert!(is_app("D:\\game.exe", "Game") && is_app("game.exe", "Game") && !is_app("", "Game"));
    }

    #[test]
    fn only_known_apps_that_run_are_behind() {
        let exe = std::env::current_exe().unwrap().to_string_lossy().into_owned();
        let mut f = Finder::default();
        let me = f.name(&exe);
        let known = |exe: &str| BTreeMap::from([(me.clone(), exe.to_string()), ("gone".into(), "C:/gone/none.exe".into())]);
        assert_eq!(f.running(&known(&exe)), BTreeSet::from([me.clone()]));
        // After an update it is in another folder.
        assert_eq!(f.running(&known(&format!("C:\\old\\{}", file_of(&exe)))), BTreeSet::from([me.clone()]));
        assert!(f.running(&BTreeMap::new()).is_empty());
        assert!(is_windows_own("C:\\Windows\\explorer.exe") && !is_windows_own(&exe));
    }

    #[test]
    fn what_was_counted_is_kept_when_it_is_switched_off() {
        let file = kept::test_file("screentime");
        let reports = file.with_extension("laporan");
        let c = Counter::start(file.clone(), reports.clone(), None);
        let today = Day::today().number();
        {
            let mut s = locked(&c.state);
            s.log.add(today, &App { name: "a".into(), exe: "a.exe".into() }, 90_000);
            s.dirty = true;
        }
        let state = c.state.clone();
        drop(c);
        assert!(locked(&state).off);
        let files = || std::fs::read_dir(&reports).map_or(0, |d| d.count());
        assert_eq!(files(), 1, "the day's report");
        let c = Counter::start(file.clone(), reports.clone(), None);
        assert_eq!(c.log().total(today..=today), 90_000);
        assert!(c.report(today).is_some_and(|f| f.exists()) && c.report(today - 1).is_none());
        c.clear();
        drop(c);
        assert_eq!(files(), 0, "the bin takes them along");
        std::fs::remove_dir(&reports).unwrap();
        assert_eq!(kept::load::<Log>(&file), Log { told: recap::monday(today) - 7, ..Log::default() });
        std::fs::remove_file(file).unwrap();
    }

    /// Live check (run with --ignored): the calls work here. Names nothing.
    #[test]
    #[ignore]
    fn live_screen_time_calls_work() {
        let app = Finder::default().in_front();
        println!("app found {}, idle {} s, playing {}, {:?}", app.is_some_and(|a| !a.name.is_empty()), idle_ms() / 1000, playing(), {
            let s = Sensors::open();
            std::thread::sleep(Duration::from_secs(1));
            s.read()
        });
    }
}
