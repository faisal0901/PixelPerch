//! Runs Claude Code (`claude -p`) or Antigravity (`agy -p`) unseen in the user's
//! folder and passes on what it says, line by line. The task goes in through its
//! input, never through the command line. Both are the programs as the user
//! installed them, with the user's own login.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;
use windows::Win32::UI::Shell::{FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog, IShellItem, SIGDN_FILESYSPATH};
use windows::core::w;

use super::agy;
use super::files::Attached;
use super::models::Engine;
use super::stream::{self, Update};
use crate::events::{AppEvent, EventSender};
use crate::log;
use crate::net;
use crate::tools::libre::Job;

/// Of what it complains about, this much is kept.
const MOST_ERRORS: u64 = 4000;

#[derive(Debug)]
pub enum News {
    Said { run: u64, update: Update },
    /// The process is gone; why, when it says so.
    Ended { run: u64, why: String },
    /// A folder was picked in Windows' dialog.
    Folder(PathBuf),
    /// Files were.
    Files(Vec<PathBuf>),
    /// One of the files to go along was copied, or not.
    File(Attached),
    /// What Antigravity offers, or why that is not known, and how much is left.
    Models { models: Result<Vec<agy::Model>, String>, left: Option<String> },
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
    /// Only makes a plan, and changes nothing.
    pub plan: bool,
    /// The conversation to go on with.
    pub resume: Option<String>,
}

#[derive(Default)]
struct Hold {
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
        if let Ok(mut h) = self.hold.lock() {
            h.stopped = true;
            h.job = None;
        }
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
            a.extend(["--permission-mode", if t.plan { "plan" } else { "acceptEdits" }]);
            a.extend(model.iter().flat_map(|m| ["--model", m]));
            a.extend(Some(t.effort.as_str()).filter(|e| plain(e)).iter().flat_map(|e| ["--effort", e]));
            a.extend(resume.iter().flat_map(|id| ["--resume", id]));
        }
        Engine::Agy => {
            // Its shared server would end with our job, under other sessions.
            a = vec!["--output-format", "stream-json", "--input-format", "stream-json", "--no-server", "--settings", agy::SETTINGS];
            a.extend(["--mode", if t.plan { "plan" } else { "accept-edits" }]);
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
        let why = work(id, task, &tx, &theirs).err().unwrap_or_default();
        tx.send(AppEvent::Agent(News::Ended { run: id, why }));
    });
    Run { id, hold }
}

fn work(id: u64, task: Task, tx: &EventSender, hold: &Mutex<Hold>) -> Result<(), String> {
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
    let mut child = Command::new(program)
        .args(arguments(&task))
        .current_dir(&task.folder)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW.0)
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
        for update in updates {
            tx.send(AppEvent::Agent(News::Said { run: id, update }));
        }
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
        Task { engine: Engine::Claude, prompt: "\" & del".into(), folder: PathBuf::new(), files: None, model: model.into(), effort: String::new(), plan: true, resume: resume.map(String::from) }
    }

    #[test]
    fn the_task_is_never_on_the_command_line() {
        let t = task("opus", Some("c323468c-3d27"));
        assert_eq!(arguments(&t).join(" "), "-p --output-format stream-json --verbose --include-partial-messages --permission-mode plan --model opus --resume c323468c-3d27");
        let t = Task { effort: "xhigh".into(), plan: false, ..task("opus", None) };
        assert!(arguments(&t).join(" ").ends_with("--permission-mode acceptEdits --model opus --effort xhigh"));
        assert!(!arguments(&task("", None)).contains(&"--model"));
        // The flag for the files takes more than one folder: another flag has to end it.
        let with = Task { files: Some(r"C:\a b".into()), ..task("", None) };
        assert!(arguments(&with).join("|").contains(r"--add-dir|C:\a b|--permission-mode|plan"));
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
        assert!(arguments(&Task { plan: false, ..t }).join("|").contains("--mode|accept-edits"));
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
        let t = Task { prompt, folder: std::env::temp_dir(), files, engine, model: agy.unwrap_or("haiku".into()), effort: String::new(), plan: true, resume: std::env::var("NP_RESUME").ok() };
        let _run = start(1, t, tx);
        for e in rx {
            println!("{e:?}");
            if matches!(e, AppEvent::Agent(News::Ended { .. })) {
                break;
            }
        }
    }
}
