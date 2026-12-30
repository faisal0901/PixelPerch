//! Runs Claude Code (`claude -p`) or Antigravity (`agy -p`) unseen in the user's
//! folder and passes on what it says, line by line. The task goes in through its
//! input, never through the command line. Both are the programs as the user
//! installed them, with the user's own login.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;
use windows::Win32::UI::Shell::{FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog, IShellItem, SIGDN_FILESYSPATH};
use windows::core::w;

use super::agy;
use super::ask::Asked;
use super::files::Attached;
use super::history::{self, Opened, Talk};
use super::models::Engine;
use super::stream::{self, Update};
use super::team::{self, Crew};
use crate::events::{AppEvent, EventSender};
use crate::log;
use crate::net;
use crate::tools::libre::Job;

/// What could change something: not for one that only reads. Commands too, as
/// the user's own settings may allow some that write.
const CHANGES: &str = "Edit,Write,NotebookEdit,Bash,PowerShell";
/// Not for a member: helpers of its own would be work nobody counts or shows.
const HELPERS: &str = "Agent,Task,Workflow,ScheduleWakeup";
/// Not for anybody: questions with answers to pick from, and going into a plan
/// and out of it. It asks in its answer, and the plan is the answer.
const DIALOGS: &str = "AskUserQuestion,EnterPlanMode,ExitPlanMode";
/// What Claude Code tells the programs it starts about itself. When it started
/// us (from its terminal), a run of ours is none of its helpers, and its
/// conversation isn't VS Code's.
const NOT_OURS: [&str; 12] = [
    "CLAUDECODE",
    "CLAUDE_AGENT_SDK_VERSION",
    "CLAUDE_EFFORT",
    "CLAUDE_PID",
    "CLAUDE_CODE_CHILD_NOTES_DIR",
    "CLAUDE_CODE_CHILD_SESSION",
    "CLAUDE_CODE_ENTRYPOINT",
    "CLAUDE_CODE_EXECPATH",
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
    "CLAUDE_CODE_SESSION_ATTENDED",
    "CLAUDE_CODE_SESSION_ID",
];
/// Of what it complains about, this much is kept.
const MOST_ERRORS: u64 = 4000;

#[derive(Debug)]
pub enum News {
    Said { run: u64, update: Update },
    /// The process is gone; why, when it says so.
    Ended { run: u64, why: String },
    /// A member of the team of `run` gets on with its task, the `call`th.
    Crew { run: u64, call: u64, what: Crew },
    /// Somebody in `run` wants to be allowed something, or no longer waits for it.
    Asks { run: u64, asked: Asked },
    Unasked { run: u64, id: u64 },
    /// A folder was picked in Windows' dialog.
    Folder(PathBuf),
    /// Files were.
    Files(Vec<PathBuf>),
    /// One of the files to go along was copied, or not.
    File(Attached),
    /// What Antigravity offers, or why that is not known, and how much is left.
    Models { models: Result<Vec<agy::Model>, String>, left: Option<String> },
    /// The conversations there are on this PC.
    Talks(Vec<Talk>),
    /// One of them was read, to go on with.
    Talk(Opened),
}

/// What it may do with the files of the folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Leave {
    /// Files right away; the user is asked about commands.
    Edit,
    /// The user is asked about both.
    Ask,
    /// Claude Code looks itself at what may be done without asking.
    Auto,
    /// Only makes a plan, and changes nothing.
    Plan,
    /// Does its task, and changes nothing.
    Read,
}

pub struct Task {
    pub engine: Engine,
    pub prompt: String,
    pub folder: PathBuf,
    /// Where the files are that go along: it may look there too.
    pub files: Option<PathBuf>,
    /// An alias like "opus" or an id of Antigravity's; empty: whatever Claude
    /// Code is set to.
    pub model: String,
    /// What `--effort` gets; empty: the model's own.
    pub effort: String,
    pub leave: Leave,
    /// The conversation to go on with.
    pub resume: Option<String>,
    /// The way to the desk where it asks, and which hands out work when it `leads`.
    pub desk: Option<PathBuf>,
    pub leads: bool,
    /// Settings for this run alone, in a file.
    pub rules: Option<PathBuf>,
    /// One of a team: works by itself, with none of the user's other tools.
    pub member: bool,
}

#[derive(Default)]
pub(super) struct Hold {
    stopped: bool,
    job: Option<Job>,
}

/// A run under way. When it goes, Claude Code ends with all it has started.
pub struct Run {
    pub id: u64,
    hold: Arc<Mutex<Hold>>,
}

impl Drop for Run {
    fn drop(&mut self) {
        stop(&self.hold);
    }
}

/// Ends what it holds, now or as soon as it begins.
pub(super) fn stop(hold: &Mutex<Hold>) {
    if let Ok(mut h) = hold.lock() {
        h.stopped = true;
        h.job = None;
    }
}

/// Where the program is: on the PATH, or where its installers put it.
pub fn program(engine: Engine) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let in_folder = |var: &str, sub: &str| std::env::var_os(var).map(|h| PathBuf::from(h).join(sub));
    let (usual, names): (Vec<Option<PathBuf>>, &[&str]) = match engine {
        Engine::Claude => (vec![in_folder("USERPROFILE", r".local\bin"), in_folder("APPDATA", "npm")], &["claude.exe", "claude.cmd"]),
        Engine::Agy => (vec![in_folder("LOCALAPPDATA", r"agy\bin")], &["agy.exe"]),
    };
    let dirs: Vec<PathBuf> = std::env::split_paths(&path).chain(usual.into_iter().flatten()).filter(|d| d.is_absolute()).collect();
    dirs.iter().flat_map(|d| names.iter().map(|n| d.join(n))).find(|f| f.is_file())
}

/// Letters, digits and a few marks: nothing that is a flag or ends a word.
fn plain(s: &str) -> bool {
    !s.is_empty() && !s.starts_with('-') && s.chars().all(|c| c.is_ascii_alphanumeric() || "-._".contains(c))
}

fn arguments(t: &Task) -> Vec<&str> {
    let files = t.files.as_deref().and_then(|d| d.to_str());
    let resume = t.resume.as_deref().filter(|id| plain(id));
    let model = Some(t.model.as_str()).filter(|m| plain(m));
    let mut a;
    match t.engine {
        Engine::Claude => {
            // The partial messages are its words as they are written.
            a = vec!["-p", "--output-format", "stream-json", "--verbose", "--include-partial-messages"];
            // This one takes all that follows up to the next flag.
            a.extend(files.iter().flat_map(|d| ["--add-dir", d]));
            if let Some(desk) = t.desk.as_deref().and_then(|d| d.to_str()) {
                a.extend(["--mcp-config", desk, "--permission-prompt-tool", team::ASKING]);
                if t.leads {
                    a.extend(["--allowedTools", team::TOOL]);
                }
            }
            if let Some(rules) = t.rules.as_deref().and_then(|d| d.to_str()) {
                a.extend(["--settings", rules]);
            }
            a.extend(["--disallowedTools", DIALOGS]);
            if t.member {
                // Nobody goes on with its conversation: it would only fill the list.
                a.extend(["--no-session-persistence", "--strict-mcp-config", "--disallowedTools", HELPERS]);
            }
            if t.leave == Leave::Read {
                a.extend(["--disallowedTools", CHANGES]);
            }
            a.extend(["--permission-mode", match t.leave {
                Leave::Edit => "acceptEdits",
                Leave::Plan => "plan",
                Leave::Auto => "auto",
                Leave::Ask | Leave::Read => "default",
            }]);
            a.extend(model.iter().flat_map(|m| ["--model", m]));
            a.extend(Some(t.effort.as_str()).filter(|e| plain(e)).iter().flat_map(|e| ["--effort", e]));
            a.extend(resume.iter().flat_map(|id| ["--resume", id]));
        }
        Engine::Agy => {
            // Its shared server would end with our job, under other sessions.
            a = vec!["--output-format", "stream-json", "--input-format", "stream-json", "--no-server", "--settings", agy::SETTINGS];
            // It can't ask: what it would have to ask about, it doesn't do.
            a.extend(["--mode", if matches!(t.leave, Leave::Edit | Leave::Auto) { "accept-edits" } else { "plan" }]);
            a.extend(files.iter().flat_map(|d| ["--add-dir", d]));
            a.extend(model.iter().flat_map(|m| ["--model", m]));
            a.extend(resume.iter().flat_map(|id| ["--conversation", id]));
            // Takes what follows as the prompt: that comes through the input.
            a.extend(["-p", ""]);
        }
    }
    a
}

pub fn start(id: u64, task: Task, tx: EventSender) -> Run {
    let hold = Arc::new(Mutex::new(Hold::default()));
    let theirs = hold.clone();
    net::spawn("agent", move || {
        let mut say = |update| tx.send(AppEvent::Agent(News::Said { run: id, update }));
        let why = work(task, &theirs, &mut say).err().unwrap_or_default();
        tx.send(AppEvent::Agent(News::Ended { run: id, why }));
    });
    Run { id, hold }
}

/// How many runs are under way.
static UNDER_WAY: AtomicUsize = AtomicUsize::new(0);

/// Whether an agent of this app is at work, or one of its team.
pub fn working() -> bool {
    UNDER_WAY.load(Ordering::Relaxed) > 0
}

struct Counted;

impl Drop for Counted {
    fn drop(&mut self) {
        UNDER_WAY.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Runs it to its end; what it says goes to `say`.
pub(super) fn work(task: Task, hold: &Mutex<Hold>, say: &mut dyn FnMut(Update)) -> Result<(), String> {
    UNDER_WAY.fetch_add(1, Ordering::Relaxed);
    let _counted = Counted;
    let engine = task.engine;
    let name = engine.program();
    let program = program(engine).ok_or_else(|| {
        let command = if engine == Engine::Claude { "claude" } else { "agy" };
        format!("{name} belum ketemu. Pasang dulu, lalu jalankan \"{command}\" sekali di terminal untuk login.")
    })?;
    if !task.folder.is_dir() {
        return Err(format!("Folder ini tidak ada: {}", task.folder.display()));
    }
    let says = |e: &dyn std::fmt::Display| format!("{name} tidak bisa dijalankan: {e}");
    let job = Job::new().map_err(|e| says(&e))?;
    let mut args = arguments(&task);
    // Two programs in one conversation would write over each other.
    if engine == Engine::Claude && args.contains(&"--resume") && task.resume.as_deref().is_some_and(history::is_open) {
        args.push("--fork-session");
    }
    let mut command = Command::new(program);
    for name in NOT_OURS {
        command.env_remove(name);
    }
    let mut child = command
        .args(args)
        .current_dir(&task.folder)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW.0)
        // The team may take its time, and so may the user (ms).
        .env("MCP_TOOL_TIMEOUT", "7200000")
        .spawn()
        .map_err(|e| says(&e))?;
    if let Err(e) = job.add(&child) {
        let _ = child.kill();
        return Err(says(&e));
    }
    match hold.lock() {
        // Stopped before it began: the job ends it as it goes.
        Ok(h) if h.stopped => return Ok(()),
        Ok(mut h) => h.job = Some(job),
        Err(e) => return Err(says(&e)),
    }
    let (input, out, errors) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    // Each on a thread of its own: a full pipe would hold all of them up.
    let prompt = if engine == Engine::Agy { agy::input(&task.prompt) } else { task.prompt };
    std::thread::spawn(move || {
        if let Some(mut i) = input {
            let _ = i.write_all(prompt.as_bytes());
        }
    });
    let errors = std::thread::spawn(move || {
        let mut said = Vec::new();
        if let Some(mut e) = errors {
            let _ = e.by_ref().take(MOST_ERRORS).read_to_end(&mut said);
            let _ = std::io::copy(&mut e, &mut std::io::sink());
        }
        String::from_utf8_lossy(&said).trim().to_string()
    });
    let folder = task.folder.to_string_lossy().into_owned();
    let mut out = BufReader::new(out.ok_or_else(|| says(&"no output"))?);
    let mut line = Vec::new();
    let mut reader = agy::Reader::default();
    while out.read_until(b'\n', &mut line).map_err(|e| says(&e))? > 0 {
        let said = String::from_utf8_lossy(&line);
        let updates = match engine {
            Engine::Claude => stream::read(&said, &folder),
            Engine::Agy => reader.read(&said, &folder),
        };
        updates.into_iter().for_each(&mut *say);
        line.clear();
    }
    let how = child.wait().map_err(|e| says(&e))?;
    let said = errors.join().unwrap_or_default();
    match (how.success(), said.is_empty()) {
        (true, _) => Ok(()),
        (false, false) => Err(said),
        (false, true) => Err(format!("{name} berhenti ({how}).")),
    }
}

fn path_of(item: &IShellItem) -> windows::core::Result<PathBuf> {
    unsafe {
        let p = item.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = PathBuf::from(p.to_string().unwrap_or_default());
        CoTaskMemFree(Some(p.0 as *const _));
        Ok(path)
    }
}

fn pick(folder: bool) -> windows::core::Result<Vec<PathBuf>> {
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        let what = if folder { FOS_PICKFOLDERS } else { FOS_ALLOWMULTISELECT | FOS_FILEMUSTEXIST };
        dialog.SetOptions(dialog.GetOptions()? | what | FOS_FORCEFILESYSTEM)?;
        dialog.SetTitle(if folder { w!("Folder kerja agent") } else { w!("Lampirkan file") })?;
        // Fails too when it is closed without a choice.
        dialog.Show(None)?;
        let all = dialog.GetResults()?;
        (0..all.GetCount()?).map(|i| path_of(&all.GetItemAt(i)?)).collect()
    }
}

/// Shows Windows' dialog for a folder, or for files to go along (the island
/// goes on meanwhile).
pub fn choose(folder: bool, tx: EventSender) {
    let spawned = std::thread::Builder::new().name("agent-dialog".into()).spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        if let Ok(mut picked) = pick(folder)
            && !picked.is_empty()
        {
            tx.send(AppEvent::Agent(if folder { News::Folder(picked.swap_remove(0)) } else { News::Files(picked) }));
        }
    });
    if let Err(e) = spawned {
        log::debug(&format!("dialog thread failed: {e}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(model: &str, resume: Option<&str>) -> Task {
        Task { engine: Engine::Claude, prompt: "\" & del".into(), folder: PathBuf::new(), files: None, model: model.into(), effort: String::new(), leave: Leave::Plan, resume: resume.map(String::from), desk: None, leads: false, rules: None, member: false }
    }

    #[test]
    fn the_task_is_never_on_the_command_line() {
        let t = task("opus", Some("c323468c-3d27"));
        assert_eq!(arguments(&t).join(" "), "-p --output-format stream-json --verbose --include-partial-messages --disallowedTools AskUserQuestion,EnterPlanMode,ExitPlanMode --permission-mode plan --model opus --resume c323468c-3d27");
        let t = Task { effort: "xhigh".into(), leave: Leave::Edit, ..task("opus", None) };
        assert!(arguments(&t).join(" ").ends_with("--permission-mode acceptEdits --model opus --effort xhigh"));
        assert!(!arguments(&task("", None)).contains(&"--model"));
        // The flag for the files takes more than one folder: another flag has to end it.
        let with = Task { files: Some(r"C:\a b".into()), ..task("", None) };
        assert!(arguments(&with).join("|").contains(r"--add-dir|C:\a b|--disallowedTools|"));
        for odd in ["", "a b", "--help", "x&y"] {
            assert!(!arguments(&task("", Some(odd))).contains(&"--resume"), "{odd}");
            assert!(!arguments(&task(odd, None)).contains(&"--model"), "{odd}");
        }
    }

    #[test]
    fn antigravity_gets_no_leave_to_run_commands() {
        let t = Task { engine: Engine::Agy, files: Some(r"C:\bag".into()), ..task("gemini-4-hydrogen-low", Some("507642bd-b794")) };
        let a = arguments(&t);
        assert_eq!(a[a.iter().position(|x| *x == "--settings").unwrap() + 1], agy::SETTINGS);
        assert!(!a.iter().any(|x| x.contains("skip-permissions") || x.contains("& del")));
        assert!(a.join("|").ends_with(r"--mode|plan|--add-dir|C:\bag|--model|gemini-4-hydrogen-low|--conversation|507642bd-b794|-p|"));
        assert!(arguments(&Task { leave: Leave::Read, ..t }).join("|").contains("--mode|plan"));
        for (leave, mode) in [(Leave::Edit, "accept-edits"), (Leave::Auto, "accept-edits"), (Leave::Ask, "plan"), (Leave::Plan, "plan")] {
            let t = Task { engine: Engine::Agy, leave, ..task("x", None) };
            assert!(arguments(&t).join("|").contains(&format!("--mode|{mode}|")), "{leave:?}");
        }
    }

    #[test]
    fn a_member_that_only_reads_can_not_change_anything() {
        let t = Task { leave: Leave::Read, member: true, ..task("haiku", None) };
        assert!(arguments(&t).join("|").contains("--no-session-persistence|--strict-mcp-config|--disallowedTools|Agent,Task,Workflow,ScheduleWakeup|--disallowedTools|Edit,Write,NotebookEdit,Bash,PowerShell|--permission-mode|default"));
        // The lead knows the way to its team, and the token is not on the command line.
        let t = Task { desk: Some(r"C:\d\tim.json".into()), leads: true, leave: Leave::Edit, ..task("opus", None) };
        assert!(arguments(&t).join("|").contains(r"--mcp-config|C:\d\tim.json|--permission-prompt-tool|mcp__tim__izin|--allowedTools|mcp__tim__kerjakan|"));
    }

    #[test]
    fn each_mode_is_claude_codes_own_and_none_skips_the_questions() {
        for (leave, mode) in [(Leave::Edit, "acceptEdits"), (Leave::Ask, "default"), (Leave::Auto, "auto"), (Leave::Plan, "plan")] {
            let t = Task { desk: Some("d".into()), rules: Some("r".into()), leave, ..task("opus", None) };
            let a = arguments(&t).join("|");
            assert!(a.contains(&format!("--permission-mode|{mode}|")) && a.contains("--permission-prompt-tool|mcp__tim__izin|--settings|r|"), "{a}");
            assert!(!a.contains("kerjakan") && !a.contains("skip-permissions") && !a.contains("bypass"), "{a}");
        }
    }

    #[test]
    #[ignore = "asks the real Claude Code, which counts against the user's plan"]
    fn live_answer() {
        // With NP_AGY, a model of Antigravity's: it answers in its place.
        let agy = std::env::var("NP_AGY").ok();
        let engine = if agy.is_some() { Engine::Agy } else { Engine::Claude };
        println!("{:?}", program(engine));
        let (tx, rx) = EventSender::new(Default::default());
        // With NP_ATTACH, a file that goes along.
        let bag = crate::agent::files::Bag::new(&std::env::temp_dir().join("pixelperch-live-answer"));
        let mut prompt = "Jawab satu kata: halo".to_string();
        if let Ok(file) = std::env::var("NP_ATTACH") {
            crate::agent::files::add(bag.path().to_path_buf(), vec![(1, crate::agent::files::Source::Path(file.into()))], tx.clone());
            let AppEvent::Agent(News::File(a)) = rx.recv().unwrap() else { panic!() };
            println!("a small picture of it: {:?}", a.thumb.as_ref().map(|t| (t.0, t.1)));
            prompt = format!("{prompt}\n\n{}", crate::agent::files::mention(&a.copy.unwrap()));
        }
        let files = Some(bag.path().to_path_buf()).filter(|d| d.is_dir());
        let t = Task { prompt, folder: std::env::temp_dir(), files, engine, model: agy.unwrap_or("haiku".into()), effort: String::new(), leave: Leave::Plan, resume: std::env::var("NP_RESUME").ok(), desk: None, leads: false, rules: None, member: false };
        let _run = start(1, t, tx);
        for e in rx {
            println!("{e:?}");
            if matches!(e, AppEvent::Agent(News::Ended { .. })) {
                break;
            }
        }
    }
}
