//! While a game is in front: apps behind it step back (a lower priority, so the
//! game goes first where both want the processor), and it is noted who took much
//! of it all the same. Nothing is closed or paused. Out of the game, by Alt+Tab
//! too, every app has its own priority again; the list of them is in
//! `data\calmed.json` first, so that a crash can't leave them behind.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows::Win32::System::Threading::{
    BELOW_NORMAL_PRIORITY_CLASS, GetPriorityClass, GetProcessTimes, NORMAL_PRIORITY_CLASS, OpenProcess, PROCESS_CREATION_FLAGS, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SET_INFORMATION, SetPriorityClass,
};

use super::found::{self, Game};
use crate::config::data_dir;
use crate::taskmgr::calc::{ProcId, ProcRaw, cpu_percent, display_fallback};
use crate::taskmgr::sys::{ProcReader, exe_path, file_description};
use crate::{kept, log, net};

const EVERY: Duration = Duration::from_secs(3);
/// New apps are looked for at every so many looks.
const LOOKS: u32 = 4;
/// Of the whole processor: about one of twelve threads.
const NOISY: f32 = 8.0;
/// Less than this in a whole game is not worth a word.
const NOISY_S: f32 = 20.0;
/// A shorter game says nothing about who disturbs.
const PLAYED_S: f32 = 120.0;

/// Never slowed: sound and voices, what records or shows the game, what games
/// are started and guarded by, and what brings them the gamepad.
const LEAVE: [&str; 44] = [
    "discord.exe", "discordptb.exe", "discordcanary.exe", "ts3client_win64.exe", "teamspeak.exe", "mumble.exe", "zoom.exe", "ms-teams.exe", "teams.exe", "skype.exe",
    "obs64.exe", "obs32.exe", "streamlabs obs.exe", "voicemeeter.exe", "voicemeeterpro.exe", "voicemeeter8x64.exe", "rtkauduservice64.exe", "spotify.exe",
    "msiafterburner.exe", "rtss.exe", "rtsshooksloader64.exe", "encoderserver.exe", "nvidia overlay.exe", "nvidia broadcast.exe", "nvcontainer.exe", "nvidia share.exe",
    "steam.exe", "steamwebhelper.exe", "steamservice.exe", "epicgameslauncher.exe", "epicwebhelper.exe", "riotclientservices.exe", "vgtray.exe", "vgc.exe",
    "battle.net.exe", "gamingservices.exe", "rustdesk.exe", "parsecd.exe",
    "gameinputredistservice.exe", "gameinputrawinputproxy.exe", "xboxservice.exe", "gamebar.exe", "gamebarftserver.exe", "gamebarpresencewriter.exe",
];
/// Part of showing any game, or no program one could do something about.
const UNCOUNTED: [&str; 8] = ["system", "registry", "memory compression", "secure system", "dwm.exe", "csrss.exe", "audiodg.exe", "robloxcrashhandler.exe"];

fn file_of(path: &str) -> String {
    path.rsplit(['\\', '/']).next().unwrap_or_default().to_lowercase()
}

fn folder_of(path: &str) -> String {
    path.rfind(['\\', '/']).map(|i| path[..=i].to_lowercase()).unwrap_or_default()
}

/// What may be slowed.
#[derive(Clone, Default)]
struct Rules {
    game: String,
    /// The game's own folder: its helpers are part of it.
    folder: String,
    own: String,
    windows: String,
    /// The user's own exceptions.
    leave: Vec<String>,
    /// A test's: these alone.
    only: Vec<String>,
}

impl Rules {
    fn new(game: &Game, leave: &[String]) -> Rules {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
        Rules {
            game: game.exe.clone(),
            folder: exe_path(game.pid).map(|p| folder_of(&p)).unwrap_or_default(),
            own: std::env::current_exe().map(|p| file_of(&p.to_string_lossy())).unwrap_or_default(),
            windows: format!("{}\\", root.to_lowercase()),
            leave: leave.iter().map(|l| file_of(l.trim())).collect(),
            only: Vec::new(),
        }
    }

    fn is_games(&self, path: &str) -> bool {
        file_of(path) == self.game || (!self.folder.is_empty() && path.to_lowercase().starts_with(&self.folder))
    }

    /// `heard`: programs that play something now.
    fn may_calm(&self, path: &str, heard: &HashSet<String>) -> bool {
        let file = file_of(path);
        !file.is_empty()
            && !self.is_games(path)
            && !path.to_lowercase().starts_with(&self.windows)
            && file != self.own
            && !LEAVE.contains(&file.as_str())
            && !self.leave.contains(&file)
            && !heard.contains(&file)
            && (self.only.is_empty() || self.only.contains(&file))
    }
}

/// Who took much of the processor, and for how long.
#[derive(Clone, Debug, Default)]
struct Tally {
    played_s: f32,
    /// By program: seconds above `NOISY`, and percent times seconds.
    loud: HashMap<String, (f32, f32)>,
    /// Seconds in which the game had the screen for itself, and nothing could
    /// be shown over it.
    alone_s: f32,
}

impl Tally {
    fn add(&mut self, dt: f32, busy: &HashMap<String, f32>) {
        self.played_s += dt;
        for (file, cpu) in busy.iter().filter(|(_, c)| **c >= NOISY) {
            let l = self.loud.entry(file.clone()).or_default();
            l.0 += dt;
            l.1 += dt * cpu;
        }
    }

    /// For most of the time.
    fn alone(&self) -> bool {
        self.played_s >= 30.0 && self.alone_s * 2.0 > self.played_s
    }

    /// The loudest one: program, percent on average, seconds.
    fn worst(&self) -> Option<(&str, f32, f32)> {
        let all = self.loud.iter().filter(|(_, (s, _))| *s >= NOISY_S);
        all.max_by(|a, b| a.1.1.total_cmp(&b.1.1)).map(|(f, (s, sum))| (f.as_str(), sum / s, *s))
    }
}

/// How the game went.
#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    Quiet,
    /// The app's name, percent of the processor, seconds.
    Disturbed(String, f32, f32),
}

impl Verdict {
    pub fn words(&self) -> String {
        match self {
            Verdict::Quiet => "nggak ada yang ganggu".into(),
            Verdict::Disturbed(name, cpu, s) if *s < 60.0 => format!("{name} makan {cpu:.0}% CPU selama {s:.0} detik"),
            Verdict::Disturbed(name, cpu, s) => format!("{name} makan {cpu:.0}% CPU selama {:.0} menit", s / 60.0),
        }
    }
}

/// Kept while apps are slowed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Calmed {
    /// Since when (Windows' file time). What slowed apps have started since
    /// is as slow as they are, and has to be given back too.
    since: u64,
    /// Process ids, and when each started: Windows uses ids again.
    apps: Vec<(u32, u64)>,
}

fn file() -> PathBuf {
    data_dir().join("calmed.json")
}

fn now() -> u64 {
    let t = unsafe { GetSystemTimeAsFileTime() };
    u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime)
}

/// Runs `f` on process `id` if it is still the same one and lets us.
fn on_process(id: ProcId, f: impl FnOnce(HANDLE) -> bool) -> bool {
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION, false, id.pid) else { return false };
        let (mut made, mut x, mut y, mut z) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        let same = GetProcessTimes(h, &mut made, &mut x, &mut y, &mut z).is_ok() && (u64::from(made.dwHighDateTime) << 32 | u64::from(made.dwLowDateTime)) == id.create_time;
        let done = same && f(h);
        let _ = CloseHandle(h);
        done
    }
}

/// From one priority to another; one with any other is left alone: its app
/// chose that itself.
fn change(id: ProcId, from: PROCESS_CREATION_FLAGS, to: PROCESS_CREATION_FLAGS) -> bool {
    on_process(id, |h| unsafe { GetPriorityClass(h) == from.0 && SetPriorityClass(h, to).is_ok() })
}

fn calm(id: ProcId) -> bool {
    change(id, NORMAL_PRIORITY_CLASS, BELOW_NORMAL_PRIORITY_CLASS)
}

fn wake(id: ProcId) -> bool {
    change(id, BELOW_NORMAL_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS)
}

/// Every app has its own priority again, and what they started meanwhile.
fn give_back(c: &Calmed) -> usize {
    let mut n = c.apps.iter().filter(|(pid, create_time)| wake(ProcId { pid: *pid, create_time: *create_time })).count();
    if c.since > 0 {
        n += ProcReader::default().read().iter().filter(|p| p.id.create_time >= c.since && wake(p.id)).count();
    }
    n
}

/// After a crash in the middle of a game.
pub fn give_back_what_was_left() {
    let c: Calmed = kept::load(&file());
    if c != Calmed::default() {
        net::spawn("game-guard-back", move || {
            log::debug(&format!("game guard: {} apps were still slowed", give_back(&c)));
            let _ = std::fs::remove_file(file());
        });
    }
}

#[derive(Default)]
struct State {
    off: bool,
    calmed: Calmed,
    tally: Tally,
}

impl State {
    fn relax(&mut self) {
        if self.calmed != Calmed::default() {
            give_back(&self.calmed);
            self.calmed = Calmed::default();
            let _ = std::fs::remove_file(file());
        }
    }

    fn calm(&mut self, ids: Vec<ProcId>) {
        if ids.is_empty() {
            return;
        }
        if self.calmed.since == 0 {
            self.calmed.since = now();
        }
        self.calmed.apps.extend(ids.iter().map(|i| (i.pid, i.create_time)));
        // Written first: whatever happens next, they can go back.
        if let Err(e) = kept::save(&file(), &self.calmed) {
            log::debug(&format!("calmed.json: {e}"));
            return self.relax();
        }
        ids.into_iter().for_each(|i| {
            calm(i);
        });
    }
}

fn locked(s: &Mutex<State>) -> MutexGuard<'_, State> {
    s.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Watches over one game; ends when dropped.
pub struct Guard {
    pub game: Game,
    state: Arc<Mutex<State>>,
}

impl Guard {
    /// `calms`: apps are slowed too, but those the user wants left alone.
    pub fn start(game: Game, calms: bool, leave: &[String]) -> Guard {
        let rules = Rules::new(&game, leave);
        Self::with(game, calms, rules)
    }

    fn with(game: Game, calms: bool, rules: Rules) -> Guard {
        let state = Arc::new(Mutex::new(State::default()));
        let (shared, g) = (state.clone(), game.clone());
        net::spawn("game-guard", move || run(&shared, &g, calms, &rules));
        Guard { game, state }
    }

    /// It is over: everything goes back, and who disturbed (None after a short
    /// one), and whether the game kept the screen for itself.
    pub fn finish(self) -> (Option<Verdict>, bool) {
        let tally = locked(&self.state).tally.clone();
        drop(self);
        let verdict = (tally.played_s >= PLAYED_S).then(|| match tally.worst() {
            None => Verdict::Quiet,
            Some((file, cpu, s)) => Verdict::Disturbed(name_of(file), cpu, s),
        });
        (verdict, tally.alone())
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        let mut s = locked(&self.state);
        s.off = true;
        s.relax();
    }
}

/// The program's own name for people, while it still runs.
fn name_of(file: &str) -> String {
    let path = ProcReader::default().read().into_iter().find(|p| p.image.eq_ignore_ascii_case(file)).and_then(|p| exe_path(p.id.pid));
    path.and_then(|p| file_description(&p)).filter(|d| !d.trim().is_empty()).unwrap_or_else(|| display_fallback(file))
}

/// Programs that can be heard now.
fn heard() -> HashSet<String> {
    let Ok(audio) = crate::controls::audio::Audio::new() else { return HashSet::new() };
    audio.apps().into_iter().filter(|a| a.active).map(|a| file_of(&a.key)).collect()
}

/// Percent of the whole processor by program, the game's own left out.
fn busy(before: &HashMap<ProcId, u64>, now: &[ProcRaw], elapsed_100ns: u64, cpus: u32, game: &str) -> HashMap<String, f32> {
    let mut out: HashMap<String, f32> = HashMap::new();
    for p in now {
        let file = p.image.to_lowercase();
        if file == game || UNCOUNTED.contains(&file.as_str()) {
            continue;
        }
        if let Some(was) = before.get(&p.id) {
            *out.entry(file).or_default() += cpu_percent(*was, p.cpu_100ns, elapsed_100ns, cpus);
        }
    }
    out
}

fn run(state: &Mutex<State>, game: &Game, calms: bool, rules: &Rules) {
    let cpus = std::thread::available_parallelism().map_or(1, |n| n.get() as u32);
    let mut reader = ProcReader::default();
    let mut before: Option<(Instant, HashMap<ProcId, u64>)> = None;
    let mut looked: HashSet<ProcId> = HashSet::new();
    let mut looks = 0;
    loop {
        if locked(state).off {
            return;
        }
        let front = found::pid_in_front();
        let playing = front == game.pid || exe_path(front).is_some_and(|p| rules.is_games(&p));
        if playing {
            let all = reader.read();
            let t = Instant::now();
            let last = before.replace((t, all.iter().map(|p| (p.id, p.cpu_100ns)).collect()));
            let took = last.as_ref().map(|(at, was)| {
                let dt = t - *at;
                (dt.as_secs_f32(), busy(was, &all, (dt.as_nanos() / 100) as u64, cpus, &rules.game))
            });
            // Read before the lock is taken: the tab may be waiting for it.
            let next: Vec<ProcId> = if calms && looks % LOOKS == 0 {
                let heard = heard();
                all.iter().filter(|p| p.id.pid != front && looked.insert(p.id)).filter(|p| exe_path(p.id.pid).is_some_and(|e| rules.may_calm(&e, &heard))).map(|p| p.id).collect()
            } else {
                Vec::new()
            };
            looks += 1;
            let alone = crate::monitors::game_holds_screen();
            let mut s = locked(state);
            if s.off {
                return;
            }
            // A longer gap was sleep.
            if let Some((dt, busy)) = took.filter(|(dt, _)| *dt < 10.0) {
                s.tally.add(dt, &busy);
                s.tally.alone_s += if alone { dt } else { 0.0 };
            }
            s.calm(next);
        } else {
            before = None;
            looked.clear();
            looks = 0;
            locked(state).relax();
        }
        std::thread::sleep(EVERY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules() -> Rules {
        Rules { game: "game.exe".into(), folder: "d:\\games\\it\\".into(), own: "pixelperch.exe".into(), windows: "c:\\windows\\".into(), leave: vec!["render.exe".into()], only: Vec::new() }
    }

    #[test]
    fn apps_step_back_but_never_the_game_windows_or_what_is_heard() {
        let (r, heard) = (rules(), HashSet::from(["music.exe".to_string()]));
        let may = |p: &str| r.may_calm(p, &heard);
        assert!(may("C:\\Users\\a\\Code.exe") && may("C:\\Program Files\\Browser\\browser.exe"));
        assert!(!may("D:\\Games\\It\\game.exe") && !may("D:\\Games\\It\\bin\\helper.exe"), "the game and its helpers");
        assert!(!may("C:\\Windows\\System32\\svchost.exe") && !may("C:\\x\\PixelPerch.exe") && !may(""));
        assert!(!may("C:\\a\\Discord.exe") && !may("C:\\a\\Music.exe") && !may("E:\\b\\Render.exe"), "voices, sound, and the user's own");
    }

    #[test]
    fn every_name_never_slowed_is_written_as_it_is_compared() {
        assert!(LEAVE.iter().chain(&UNCOUNTED).all(|n| *n == n.to_lowercase()));
    }

    #[test]
    fn only_what_took_much_for_long_is_told_and_the_worst_of_it() {
        let mut t = Tally::default();
        let look = |a: f32, b: f32| HashMap::from([("a.exe".to_string(), a), ("b.exe".to_string(), b)]);
        (0..5).for_each(|_| t.add(3.0, &look(30.0, 2.0)));
        assert_eq!(t.worst(), None, "15 seconds are a moment");
        (0..40).for_each(|_| t.add(3.0, &look(1.0, 18.0)));
        assert_eq!(t.worst(), Some(("b.exe", 18.0, 120.0)));
        assert_eq!(t.played_s, 135.0);
        assert_eq!(Verdict::Disturbed("Browser".into(), 18.4, 130.0).words(), "Browser makan 18% CPU selama 2 menit");
        assert_eq!(Verdict::Disturbed("Browser".into(), 9.0, 40.0).words(), "Browser makan 9% CPU selama 40 detik");
    }

    #[test]
    fn a_game_that_keeps_the_screen_is_noticed_but_not_a_moment_of_it() {
        let t = |played_s, alone_s| Tally { played_s, alone_s, ..Tally::default() }.alone();
        assert!(t(300.0, 290.0) && !t(300.0, 60.0) && !t(9.0, 9.0) && !t(0.0, 0.0));
    }

    #[test]
    fn a_programs_processes_count_together_and_the_game_not_at_all() {
        let p = |pid, image: &str, cpu| ProcRaw { id: ProcId { pid, create_time: 1 }, image: image.into(), cpu_100ns: cpu, private_ws: 0 };
        let was = HashMap::from([1, 2, 3, 4].map(|pid| (ProcId { pid, create_time: 1 }, 0)));
        // One second on four threads.
        let all = [p(1, "Browser.exe", 4_000_000), p(2, "browser.exe", 4_000_000), p(3, "Game.exe", 30_000_000), p(4, "dwm.exe", 9_000_000), p(5, "new.exe", 9_000_000)];
        let b = busy(&was, &all, 10_000_000, 4, "game.exe");
        assert_eq!(b.len(), 1, "{b:?}");
        assert!((b["browser.exe"] - 20.0).abs() < 0.1);
    }

    /// Which programs would step back on this PC, and which don't let us.
    /// Changes nothing. cargo test look_who -- --ignored --nocapture
    #[test]
    #[ignore = "reads what runs on this PC"]
    fn look_who_would_step_back() {
        let r = Rules::new(&Game { pid: 0, exe: "none.exe".into() }, &[]);
        let (t, heard) = (Instant::now(), heard());
        let all = ProcReader::default().read();
        let (mut yes, mut no, mut other) = (HashMap::new(), HashMap::new(), HashMap::new());
        for p in &all {
            let Some(path) = exe_path(p.id.pid).filter(|e| r.may_calm(e, &heard)) else { continue };
            let mut class = 0;
            let open = on_process(p.id, |h| {
                class = unsafe { GetPriorityClass(h) };
                true
            });
            let to = if !open { &mut no } else if class == NORMAL_PRIORITY_CLASS.0 { &mut yes } else { &mut other };
            *to.entry(file_of(&path)).or_insert(0) += 1;
        }
        println!("in {:?}; heard: {heard:?}\nstep back: {yes:?}\nrefuse: {no:?}\nhave their own priority: {other:?}", t.elapsed());
    }

    /// Burns some of the processor, and has a child that does nothing.
    #[test]
    #[ignore = "keeps a processor busy for some seconds"]
    fn stand_in_busy() {
        use std::os::windows::process::CommandExt;
        use windows::Win32::System::Threading::CREATE_NO_WINDOW;
        let mut child = std::process::Command::new("cmd.exe").args(["/c", "ping -n 12 127.0.0.1 >nul"]).creation_flags(CREATE_NO_WINDOW.0).spawn().unwrap();
        let busy: Vec<_> = (0..3).map(|_| std::thread::spawn(|| {
            let until = Instant::now() + Duration::from_secs(20);
            let mut x = 1.0f64;
            while Instant::now() < until {
                (0..10_000).for_each(|_| x = (x * 1.000_001).sin() + 1.0);
                std::hint::black_box(x);
            }
        })).collect();
        std::thread::sleep(Duration::from_secs(7));
        // Started while slowed: as slow as this one.
        let mut late = std::process::Command::new("cmd.exe").args(["/c", "ping -n 14 127.0.0.1 >nul"]).creation_flags(CREATE_NO_WINDOW.0).spawn().unwrap();
        busy.into_iter().for_each(|b| b.join().unwrap());
        let _ = (child.kill(), late.kill());
    }

    /// A stand-in for a game in front and a busy one behind it, both ours: that
    /// one alone steps back, is noticed, and is given back with its child.
    /// cargo test live_guard -- --ignored --nocapture
    #[test]
    #[ignore = "shows a small window and keeps the processor busy for some seconds"]
    fn live_guard() {
        let run = |name: &str, test: &str| {
            let exe = std::env::temp_dir().join(name);
            std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
            let c = std::process::Command::new(&exe).args([test, "--ignored"]).stdout(std::process::Stdio::null()).spawn().unwrap();
            (exe, c)
        };
        let (busy_exe, mut busy_one) = run("np-guard-busy.exe", "stand_in_busy");
        std::thread::sleep(Duration::from_millis(800));
        let (game_exe, mut game_one) = run("np-guard-game.exe", "stand_in_game");
        std::thread::sleep(Duration::from_millis(1200));
        let class = |pid: u32| unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).unwrap();
            let c = GetPriorityClass(h);
            let _ = CloseHandle(h);
            c
        };
        // By now both are where the test wants them, or it says so.
        let front = found::pid_in_front() == game_one.id();
        let game = Game { pid: game_one.id(), exe: "np-guard-game.exe".into() };
        // The two are in one folder here, which would make them one game.
        let r = Rules { folder: String::new(), only: vec!["np-guard-busy.exe".into()], ..Rules::new(&game, &[]) };
        let from = now();
        let g = Guard::with(game.clone(), true, r);
        // Who is in front meanwhile: another window would mean nobody plays.
        let mut fronts = Vec::new();
        for _ in 0..17 {
            std::thread::sleep(Duration::from_millis(400));
            let f = found::pid_in_front();
            let who = if f == game.pid { "the game".into() } else { exe_path(f).map(|p| file_of(&p)).unwrap_or_default() };
            if fronts.last() != Some(&who) {
                fronts.push(who);
            }
        }
        let (low, tally, kept_file) = (class(busy_one.id()), locked(&g.state).tally.clone(), file().exists());
        let ours = |p: &ProcRaw| p.image.eq_ignore_ascii_case("cmd.exe") && p.id.create_time >= from;
        let children: Vec<u32> = ProcReader::default().read().iter().filter(|p| ours(p)).map(|p| p.id.pid).collect();
        let before: Vec<u32> = children.iter().map(|p| class(*p)).collect();
        drop(g);
        let (back, after) = (class(busy_one.id()), children.iter().map(|p| class(*p)).collect::<Vec<_>>());
        let gone = !file().exists();
        for (exe, c) in [(busy_exe, &mut busy_one), (game_exe, &mut game_one)] {
            let _ = c.kill();
            let _ = c.wait();
            let _ = std::fs::remove_file(exe);
        }
        println!("in front {fronts:?}, class {low:#x} then {back:#x}, its children {before:x?} then {after:x?}, {tally:?}");
        assert!(front && fronts == ["the game"], "the stand-in wasn't in front all the time");
        assert_eq!((low, back), (BELOW_NORMAL_PRIORITY_CLASS.0, NORMAL_PRIORITY_CLASS.0));
        assert!(before.contains(&BELOW_NORMAL_PRIORITY_CLASS.0) && after.iter().all(|c| *c == NORMAL_PRIORITY_CLASS.0), "{before:x?} {after:x?}");
        assert!(kept_file && gone);
        assert!(tally.loud.get("np-guard-busy.exe").is_some_and(|(s, _)| *s > 2.0));
    }
}
