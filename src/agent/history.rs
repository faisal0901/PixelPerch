//! The conversations Claude Code keeps on this PC, whoever began them: VS Code,
//! a terminal, Claude's desktop app or this tab. Each is one file in
//! `~\.claude\projects`, a JSON object a line, and may be larger than 100 MB: only
//! its two ends are read. Nothing is written there, and nothing is sent.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use chrono::{DateTime, Datelike, Local, TimeZone};
use serde_json::Value;

use super::run::News;
use super::stream::{self, Step, Update, str_of};
use crate::config::Rgba;
use crate::events::{AppEvent, EventSender};
use crate::net;
use crate::taskmgr::endtask::proc_id;

/// So much of a file's beginning (who began it, and where) and of its end (what
/// it is called now) is read for the list.
const HEAD: u64 = 256 * 1024;
const TAIL: u64 = 160 * 1024;
/// So much of the end to show one, and more while that holds too few turns.
const ENDS: [u64; 3] = [1 << 20, 6 << 20, 24 << 20];
/// So many of the user's messages are shown again, with what followed.
const TURNS: usize = 10;
const MOST_TITLE: usize = 90;
/// A process that began this much later than its note (ms) is another one, with
/// the same number.
const SLACK_MS: u64 = 10_000;

/// Where a conversation was begun.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Code,
    Terminal,
    Desktop,
    /// This tab, or another program that runs `claude -p`.
    Own,
    Other,
}

impl Origin {
    fn of(entrypoint: &str) -> Origin {
        match entrypoint {
            "claude-vscode" => Origin::Code,
            "cli" => Origin::Terminal,
            "claude-desktop" => Origin::Desktop,
            "sdk-cli" => Origin::Own,
            _ => Origin::Other,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Origin::Code => "VS Code",
            Origin::Terminal => "Terminal",
            Origin::Desktop => "Claude Desktop",
            Origin::Own => "PixelPerch",
            Origin::Other => "Claude Code",
        }
    }

    pub fn color(self) -> Rgba {
        match self {
            Origin::Code => Rgba(0x4F, 0xA3, 0xFF, 0xFF),
            Origin::Terminal => Rgba(0x6F, 0xE3, 0x94, 0xFF),
            Origin::Desktop => Rgba(0xF0, 0x9A, 0x7C, 0xFF),
            Origin::Own => Rgba(0xC2, 0x9B, 0xFF, 0xFF),
            Origin::Other => Rgba(0x98, 0x98, 0x9F, 0xFF),
        }
    }
}

/// Whether some program has it open now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Live {
    #[default]
    No,
    Open,
    Working,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Talk {
    pub id: String,
    pub title: String,
    pub folder: PathBuf,
    pub from: Origin,
    /// When the last words were said (Unix, ms).
    pub at: i64,
    pub live: Live,
    pub file: PathBuf,
    /// The file's size and time when it was read: while they stay, so does this.
    stamp: (u64, i64),
}

/// One thing in a conversation from before.
#[derive(Clone, Debug, PartialEq)]
pub enum Past {
    You(String),
    Said(String),
    Step(Step),
    Outcome(Update),
}

/// A conversation, to be shown.
#[derive(Debug)]
pub struct Opened {
    pub talk: Talk,
    pub past: Vec<Past>,
    /// Its folder is still there.
    pub there: bool,
}

/// Claude Code's own folder.
fn home() -> Option<PathBuf> {
    let set = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|d| !d.is_empty()).map(PathBuf::from);
    set.or_else(|| std::env::var_os("USERPROFILE").map(|h| PathBuf::from(h).join(".claude")))
}

/// The name Claude Code gives the folder where it keeps what was said in `dir`.
fn folder_of(dir: &str) -> String {
    dir.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect()
}

/// A name like "0a1b2c3d-…": not the files of helpers, nor anything else.
fn is_id(s: &str) -> bool {
    s.len() == 36 && s.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

fn part(file: &Path, from: u64, len: u64) -> std::io::Result<String> {
    let mut f = File::open(file)?;
    f.seek(SeekFrom::Start(from))?;
    let mut bytes = Vec::new();
    f.take(len).read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// What stands between `<name>` and its end.
fn between<'a>(s: &'a str, name: &str) -> Option<&'a str> {
    let from = s.find(&format!("<{name}>"))? + name.len() + 2;
    Some(&s[from..from + s[from..].find(&format!("</{name}>"))?])
}

/// What a project in Claude's app hands on to the one who works on it: the
/// messages, each with who wrote it and when around it.
fn handed_on(s: &str) -> String {
    let each = s.split("<message ").skip(1).filter_map(|m| m.split_once('>')?.1.split_once("</message>"));
    let words: Vec<String> = each.map(|(words, _)| words.trim().replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&amp;", "&")).collect();
    words.join("\n")
}

/// The user's own words in `s`, without what programs put before them, such as
/// what is marked in the editor.
fn own_words(s: &str) -> String {
    if let Some(command) = between(s, "command-name") {
        return format!("{command} {}", between(s, "command-args").unwrap_or_default()).trim().into();
    }
    let mut s = s.trim();
    if s.starts_with("<wake ") {
        return handed_on(s);
    }
    while let Some(rest) = s.strip_prefix('<') {
        let name: String = rest.chars().take_while(|c| c.is_ascii_lowercase() || "-_".contains(*c)).collect();
        // One of theirs has a mark in its name; "<div>" is the user's.
        let end = format!("</{name}>");
        match s.find(&end) {
            Some(at) if name.contains(['-', '_']) => s = s[at + end.len()..].trim_start(),
            _ => break,
        }
    }
    if s.starts_with("[Request interrupted") { String::new() } else { s.trim().into() }
}

/// Said to the user or by them, and not between programs.
fn is_shown(v: &Value) -> bool {
    !["isMeta", "isSidechain", "isCompactSummary", "isVisibleInTranscriptOnly"].iter().any(|k| v[*k].as_bool() == Some(true))
}

/// What the user wrote in this line, if it is one of theirs.
fn typed(v: &Value) -> Option<String> {
    if v["type"] != "user" || !is_shown(v) {
        return None;
    }
    let words = match &v["message"]["content"] {
        Value::String(s) => own_words(s),
        Value::Array(parts) => {
            let words: Vec<String> = parts.iter().filter_map(|p| p["text"].as_str()).map(own_words).filter(|w| !w.is_empty()).collect();
            if words.is_empty() && parts.iter().any(|p| p["type"] == "image") { "(gambar)".into() } else { words.join("\n") }
        }
        _ => String::new(),
    };
    (!words.is_empty()).then_some(words)
}

fn lines(s: &str) -> impl DoubleEndedIterator<Item = Value> + '_ {
    s.lines().filter(|l| l.starts_with('{')).filter_map(|l| serde_json::from_str(l).ok())
}

fn is_talk(v: &Value) -> bool {
    v["type"] == "user" || v["type"] == "assistant"
}

/// What there is to say about a conversation from the two ends of its file.
/// `kept_in` is the name of the folder the file is in.
fn about(id: &str, kept_in: &str, head: &str, tail: &str) -> Option<Talk> {
    let (mut from, mut first, mut dir, mut fits, mut talks) = (None, None, None, None, false);
    let mut place = |v: &Value| {
        let cwd = str_of(v, "cwd");
        if !cwd.is_empty() {
            // It may have moved on: it is kept where it began.
            if fits.is_none() && folder_of(cwd).eq_ignore_ascii_case(kept_in) {
                fits = Some(cwd.to_string());
            }
            dir.get_or_insert_with(|| cwd.to_string());
        }
    };
    for v in lines(head) {
        place(&v);
        talks |= is_talk(&v);
        if from.is_none() {
            from = v["entrypoint"].as_str().map(Origin::of);
        }
        if first.is_none() {
            first = typed(&v);
        }
    }
    // The user's own name for it goes before Claude's; the newest one counts.
    let (mut given, mut made, mut at, mut newest) = (None, None, None, None);
    for v in lines(tail).rev() {
        place(&v);
        talks |= is_talk(&v);
        let name = |key: &str| v[key].as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from);
        if given.is_none() {
            given = name("customTitle");
        }
        if made.is_none() {
            made = name("aiTitle");
        }
        if newest.is_none() {
            newest = typed(&v);
        }
        if at.is_none() && is_talk(&v) {
            at = v["timestamp"].as_str().and_then(|t| DateTime::parse_from_rfc3339(t).ok()).map(|t| t.timestamp_millis());
        }
    }
    // Names may stand at the beginning too.
    if given.is_none() && made.is_none() {
        for v in lines(head) {
            given = v["customTitle"].as_str().map(String::from).or(given);
            made = v["aiTitle"].as_str().map(String::from).or(made);
        }
    }
    let title = given.or(made).or(first).or(newest).filter(|_| talks)?;
    let title: String = title.lines().map(str::trim).find(|l| !l.is_empty())?.chars().filter(|c| !c.is_control()).take(MOST_TITLE).collect();
    let folder = fits.or(dir)?.into();
    Some(Talk { id: id.into(), title, folder, from: from.unwrap_or(Origin::Other), at: at.unwrap_or(0), live: Live::No, file: PathBuf::new(), stamp: (0, 0) })
}

/// One note about a program that has a conversation open: which one, the
/// program's number, when it began (Unix, ms), and whether it is at work.
fn note(json: &str) -> Option<(String, u32, u64, Live)> {
    let v: Value = serde_json::from_str(json).ok()?;
    // Runs like ours end with their answer.
    if v["entrypoint"] == "sdk-cli" {
        return None;
    }
    let live = if v["status"] == "busy" { Live::Working } else { Live::Open };
    Some((str_of(&v, "sessionId").into(), u32::try_from(v["pid"].as_u64()?).ok()?, v["startedAt"].as_u64()?, live))
}

/// The same note, when Claude is at work there or waits for an answer: what it
/// works on.
fn busy(json: &str) -> Option<(u32, u64, String)> {
    let v: Value = serde_json::from_str(json).ok()?;
    if v["entrypoint"] == "sdk-cli" || matches!(str_of(&v, "status"), "" | "idle") {
        return None;
    }
    let name = Some(str_of(&v, "name").trim()).filter(|n| !n.is_empty());
    let name = name.unwrap_or_else(|| str_of(&v, "cwd").rsplit(['\\', '/']).next().unwrap_or_default());
    Some((u32::try_from(v["pid"].as_u64()?).ok()?, v["startedAt"].as_u64()?, name.chars().filter(|c| !c.is_control()).take(MOST_TITLE).collect()))
}

/// The conversations of other programs in which Claude is at work now.
pub fn at_work() -> Vec<String> {
    let Some(home) = home() else { return Vec::new() };
    let notes = notes(&home).filter_map(|n| busy(&n));
    notes.filter(|(pid, began, _)| proc_id(*pid).is_some_and(|p| same(p.create_time, *began))).map(|(_, _, name)| name).collect()
}

/// Whether the process that began at `made` (100 ns since 1601) can be the one
/// that wrote at `began` that it is there.
fn same(made: u64, began: u64) -> bool {
    made / 10_000 <= began + 11_644_473_600_000 + SLACK_MS
}

/// The notes of programs that have a conversation open. What else is in that
/// folder is not ours to read.
fn notes(home: &Path) -> impl Iterator<Item = String> {
    let files = std::fs::read_dir(home.join("sessions")).into_iter().flatten().flatten().map(|e| e.path());
    files.filter(|p| p.extension().is_some_and(|x| x == "json")).filter_map(|p| std::fs::read_to_string(p).ok())
}

/// The conversations that are open in a program now. Claude Code keeps a note
/// for each, which stays when the program crashed.
fn open_now(home: &Path) -> HashMap<String, Live> {
    let read = notes(home).filter_map(|n| note(&n));
    read.filter(|(_, pid, began, _)| proc_id(*pid).is_some_and(|p| same(p.create_time, *began))).map(|(id, _, _, live)| (id, live)).collect()
}

/// Whether another program has conversation `id` open: what is said here then
/// goes into a copy, as two would write over each other.
pub fn is_open(id: &str) -> bool {
    home().is_some_and(|h| open_now(&h).contains_key(id))
}

fn stamp(file: &Path) -> Option<(u64, i64)> {
    let m = std::fs::metadata(file).ok()?;
    Some((m.len(), m.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_millis() as i64))
}

fn read(file: &Path, kept_in: &str) -> Option<Talk> {
    let id = file.file_stem()?.to_str().filter(|s| is_id(s))?;
    let stamp = stamp(file)?;
    let head = part(file, 0, HEAD).ok()?;
    let from = stamp.0.saturating_sub(TAIL);
    let tail = part(file, from, TAIL).ok()?;
    let t = about(id, kept_in, &head, &tail)?;
    Some(Talk { at: if t.at == 0 { stamp.1 } else { t.at }, file: file.into(), stamp, ..t })
}

/// All of them, the newest first. What `known` tells of files that did not
/// change is not read again.
fn all(home: &Path, known: Vec<Talk>) -> Vec<Talk> {
    let mut known: HashMap<PathBuf, Talk> = known.into_iter().map(|t| (t.file.clone(), t)).collect();
    let open = open_now(home);
    let mut found = Vec::new();
    for dir in std::fs::read_dir(home.join("projects")).into_iter().flatten().flatten() {
        let kept_in = dir.file_name().to_string_lossy().into_owned();
        for f in std::fs::read_dir(dir.path()).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "jsonl")) {
            let old = known.remove(&f).filter(|t| stamp(&f) == Some(t.stamp));
            if let Some(mut t) = old.or_else(|| read(&f, &kept_in)) {
                t.live = open.get(&t.id).copied().unwrap_or_default();
                found.push(t);
            }
        }
    }
    found.sort_by_key(|t| std::cmp::Reverse(t.at));
    found
}

/// Looks for them, and tells the panel.
pub fn look(known: Vec<Talk>, tx: EventSender) {
    net::spawn("agent-talks", move || {
        let talks = home().map(|h| all(&h, known)).unwrap_or_default();
        tx.send(AppEvent::Agent(News::Talks(talks)));
    });
}

/// What was said in these lines, and done.
fn told(text: &str, folder: &str) -> Vec<Past> {
    let mut out = Vec::new();
    for v in lines(text).filter(is_shown) {
        if let Some(words) = typed(&v) {
            out.push(Past::You(words));
            continue;
        }
        for p in v["message"]["content"].as_array().into_iter().flatten().filter(|_| is_talk(&v)) {
            match (str_of(&v, "type"), str_of(p, "type")) {
                ("assistant", "text") if !str_of(p, "text").trim().is_empty() => out.push(Past::Said(str_of(p, "text").trim().into())),
                ("assistant", "tool_use") => out.push(Past::Step(stream::step(p, folder))),
                ("user", "tool_result") => out.push(Past::Outcome(stream::outcome(p, &v["toolUseResult"]))),
                _ => {}
            }
        }
    }
    out
}

/// The end of a conversation: the user's last few messages, and all after them.
fn last_of(talk: &Talk) -> Vec<Past> {
    let size = stamp(&talk.file).map_or(0, |s| s.0);
    let folder = talk.folder.to_string_lossy();
    let mut past = Vec::new();
    for len in ENDS {
        past = told(&part(&talk.file, size.saturating_sub(len), len).unwrap_or_default(), &folder);
        if len >= size || past.iter().filter(|p| matches!(p, Past::You(_))).count() > TURNS {
            break;
        }
    }
    let yours: Vec<usize> = past.iter().enumerate().filter(|(_, p)| matches!(p, Past::You(_))).map(|(i, _)| i).collect();
    if yours.len() > TURNS {
        past.drain(..yours[yours.len() - TURNS]);
    }
    past
}

/// Reads the end of `talk`, and tells the panel.
pub fn open(mut talk: Talk, tx: EventSender) {
    net::spawn("agent-talk", move || {
        let past = last_of(&talk);
        talk.live = home().and_then(|h| open_now(&h).get(&talk.id).copied()).unwrap_or_default();
        let there = talk.folder.is_dir();
        tx.send(AppEvent::Agent(News::Talk(Opened { talk, past, there })));
    });
}

/// How long ago that was, in a word or two.
pub fn when(at: i64, now: i64) -> String {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "Mei", "Jun", "Jul", "Agu", "Sep", "Okt", "Nov", "Des"];
    let minutes = (now - at).max(0) / 60_000;
    let (Some(day), Some(today)) = (Local.timestamp_millis_opt(at).single(), Local.timestamp_millis_opt(now).single()) else { return String::new() };
    let days = today.num_days_from_ce() - day.num_days_from_ce();
    match minutes {
        0 => "barusan".into(),
        1..60 => format!("{minutes} mnt"),
        _ if days <= 0 || minutes < 6 * 60 => format!("{} jam", minutes / 60),
        _ if days == 1 => "kemarin".into(),
        _ if day.year() == today.year() => format!("{} {}", day.day(), MONTHS[day.month0() as usize]),
        _ => format!("{} {} {}", day.day(), MONTHS[day.month0() as usize], day.year()),
    }
}

/// Whether every word of `find` is in its title, its folder or where it began.
pub fn matches(t: &Talk, find: &str) -> bool {
    let all = format!("{} {} {}", t.title, t.folder.display(), t.from.name()).to_lowercase();
    find.to_lowercase().split_whitespace().all(|w| all.contains(w))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::agent::stream::{Kind, State};

    const ID: &str = "0a1b2c3d-0000-4000-8000-000000000001";

    /// Made up, in the order the list has them.
    pub fn some(now: i64) -> Vec<Talk> {
        let t = |n: usize, title: &str, folder: &str, from, minutes: i64, live| Talk { id: format!("0a1b2c3d-0000-4000-8000-{n:012}"), title: title.into(), folder: folder.into(), from, at: now - minutes * 60_000, live, file: PathBuf::from(format!("{n}.jsonl")), stamp: (0, 0) };
        vec![
            t(1, "Benerin tombol kirim di form", r"D:\Projects\toko-online", Origin::Code, 0, Live::Working),
            t(2, "Rapihin tabel laporan bulanan yang kolomnya kepotong kalau dicetak di kertas A4", r"D:\Projects\laporan", Origin::Code, 12, Live::Open),
            t(3, "Kenapa build gagal di server", r"D:\Projects\toko-online", Origin::Terminal, 180, Live::No),
            t(4, "Ringkas catatan rapat", r"D:\Projects\catatan", Origin::Desktop, 60 * 30, Live::No),
            t(5, "Bikin skrip ganti nama foto", r"D:\Projects\foto", Origin::Own, 60 * 24 * 5, Live::No),
        ]
    }

    /// Lines as Claude Code 2.1.358 writes them, cut down to what matters here.
    fn file() -> String {
        [
            r#"{"type":"mode","mode":"default","sessionId":"x"}"#,
            r#"{"type":"user","isMeta":true,"entrypoint":"claude-vscode","cwd":"D:\\Kerja\\App","message":{"role":"user","content":"Caveat: made by a program"}}"#,
            r#"{"type":"user","isSidechain":false,"entrypoint":"claude-vscode","cwd":"D:\\Kerja\\App","timestamp":"2026-12-20T03:00:00.000Z","message":{"role":"user","content":[{"type":"text","text":"<ide_opened_file>a.rs</ide_opened_file>"},{"type":"text","text":"Benerin tombolnya\ndong"}]}}"#,
            r#"{"type":"assistant","entrypoint":"claude-vscode","cwd":"D:\\Kerja\\App\\src","timestamp":"2026-12-20T03:00:05.000Z","message":{"content":[{"type":"thinking","thinking":"secret"},{"type":"text","text":"Gw cek dulu."},{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"D:\\Kerja\\App\\src\\a.rs"}}]}}"#,
            r#"{"type":"user","cwd":"D:\\Kerja\\App","timestamp":"2026-12-20T03:00:06.000Z","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"x"}]},"toolUseResult":{"file":{"totalLines":6}}}"#,
            r#"{"type":"assistant","isSidechain":true,"message":{"content":[{"type":"text","text":"a helper's words"}]}}"#,
            r#"{"type":"assistant","timestamp":"2026-12-20T03:00:09.000Z","message":{"content":[{"type":"text","text":"Beres."}]}}"#,
            r#"{"type":"system","subtype":"turn_duration","timestamp":"2026-12-21T00:00:00.000Z"}"#,
        ]
        .join("\n")
    }

    #[test]
    fn a_file_tells_what_it_is_about() {
        let f = file();
        let t = about(ID, "d--Kerja-App", &f, &f).unwrap();
        assert_eq!((t.title.as_str(), t.folder.to_str().unwrap(), t.from), ("Benerin tombolnya", r"D:\Kerja\App", Origin::Code));
        assert_eq!(t.at, DateTime::parse_from_rfc3339("2026-12-20T03:00:09Z").unwrap().timestamp_millis());
        // Claude's name for it, the newest, and before that the user's own.
        let named = format!("{f}\n{}\n{}", r#"{"type":"ai-title","aiTitle":"Lama"}"#, r#"{"type":"ai-title","aiTitle":"Tombol kirim"}"#);
        assert_eq!(about(ID, "", &f, &named).unwrap().title, "Tombol kirim");
        let own = format!("{}\n{named}", r#"{"type":"custom-title","customTitle":"Punya gw"}"#);
        assert_eq!(about(ID, "", &f, &own).unwrap().title, "Punya gw");
        // Kept where it began, also when it went on elsewhere first.
        assert_eq!(about(ID, "D--Kerja-App-src", &f, "").unwrap().folder.to_str(), Some(r"D:\Kerja\App\src"));
        for nothing in ["", "{", r#"{"type":"ai-title","aiTitle":"Kosong"}"#, "[]\nnull"] {
            assert_eq!(about(ID, "", nothing, nothing), None, "{nothing}");
        }
    }

    #[test]
    fn it_is_shown_as_it_went_without_what_programs_said_to_each_other() {
        let past = told(&file(), r"D:\Kerja\App");
        assert_eq!(past.len(), 5, "{past:?}");
        assert_eq!(past[0], Past::You("Benerin tombolnya\ndong".into()));
        assert_eq!(past[1], Past::Said("Gw cek dulu.".into()));
        assert!(matches!(&past[2], Past::Step(s) if s.kind == Kind::Read && s.what == "src/a.rs"));
        assert!(matches!(&past[3], Past::Outcome(Update::Outcome { state: State::Done, meta, .. }) if meta == "6 baris"));
        assert_eq!(past[4], Past::Said("Beres.".into()));
    }

    #[test]
    fn only_the_users_own_words_are_theirs() {
        assert_eq!(own_words("<ide_selection>x</ide_selection>\n<system-reminder>y</system-reminder> Halo"), "Halo");
        assert_eq!(own_words("<command-message>loop</command-message>\n<command-name>/loop</command-name>\n<command-args>5m cek</command-args>"), "/loop 5m cek");
        assert_eq!(own_words("<div>punya gw</div>"), "<div>punya gw</div>");
        assert_eq!(own_words("<wake reason=\"x\">\n<project id=\"1\">\n<message from=\"a\">Cek A &amp; B</message>\n<message from=\"a\">lalu C</message>\n</project>\n</wake>"), "Cek A & B\nlalu C");
        assert_eq!(own_words("<never-closed halo"), "<never-closed halo");
        assert_eq!(own_words("[Request interrupted by user]"), "");
        let picture: Value = serde_json::from_str(r#"{"type":"user","message":{"content":[{"type":"image","source":{}}]}}"#).unwrap();
        assert_eq!(typed(&picture).as_deref(), Some("(gambar)"));
    }

    #[test]
    fn a_note_counts_only_while_its_program_runs() {
        let of = |entry: &str, status: &str| note(&format!(r#"{{"pid":7,"sessionId":"a","startedAt":1000,"entrypoint":"{entry}","status":"{status}"}}"#));
        assert_eq!(of("claude-vscode", "busy"), Some(("a".into(), 7, 1000, Live::Working)));
        assert_eq!(of("cli", "idle").unwrap().3, Live::Open);
        assert_eq!(of("sdk-cli", "busy"), None);
        assert_eq!(note("{}"), None);
        let at = |ms: u64| (ms + 11_644_473_600_000) * 10_000;
        assert!(same(at(500), 1000) && same(at(1000 + SLACK_MS), 1000));
        // The number went to another program later.
        assert!(!same(at(1001 + SLACK_MS), 1000));
    }

    #[test]
    fn claude_is_at_work_until_it_is_idle() {
        let of = |entry: &str, status: &str, name: &str| busy(&format!(r#"{{"pid":7,"startedAt":1000,"entrypoint":"{entry}","status":"{status}","name":"{name}","cwd":"D:\\\\Kerja\\\\App"}}"#));
        assert_eq!(of("claude-vscode", "busy", "Tabel"), Some((7, 1000, "Tabel".into())));
        // It waits for an answer: what it does isn't done. Without a name, where.
        assert_eq!(of("cli", "waiting", "").unwrap().2, "App");
        assert!(of("cli", "idle", "x").is_none() && of("cli", "", "x").is_none() && of("sdk-cli", "busy", "x").is_none());
    }

    #[test]
    fn a_program_that_runs_has_its_conversation_open() {
        let home = std::env::temp_dir().join(format!("np-open-{}", std::process::id()));
        std::fs::create_dir_all(home.join("sessions")).unwrap();
        let now = std::time::SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis();
        for (id, began) in [("ours", now), ("crashed", 1000)] {
            let words = format!(r#"{{"pid":{},"sessionId":"{id}","startedAt":{began},"entrypoint":"cli","status":"idle"}}"#, std::process::id());
            std::fs::write(home.join("sessions").join(format!("{id}.json")), words).unwrap();
        }
        // What stands beside the notes is none of ours to read.
        std::fs::write(home.join("sessions").join("7.key"), "{}").unwrap();
        let open = open_now(&home);
        std::fs::remove_dir_all(&home).unwrap();
        assert_eq!(open, HashMap::from([("ours".to_string(), Live::Open)]));
    }

    #[test]
    fn the_newest_comes_first_and_what_did_not_change_is_not_read_again() {
        let home = std::env::temp_dir().join(format!("np-talks-{}", std::process::id()));
        let dir = home.join("projects").join("D--Kerja-App");
        std::fs::create_dir_all(&dir).unwrap();
        let second = ID.replace("01", "02");
        std::fs::write(dir.join(format!("{ID}.jsonl")), file()).unwrap();
        std::fs::write(dir.join(format!("{second}.jsonl")), file().replace("2026-12-20", "2026-12-22")).unwrap();
        std::fs::write(dir.join("agent-1.jsonl"), file()).unwrap();
        let mut got = all(&home, Vec::new());
        assert_eq!(got.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), [second.as_str(), ID]);
        assert_eq!(last_of(&got[0]).len(), 5);
        got[1].title = "dari sebelumnya".into();
        std::fs::write(dir.join(format!("{second}.jsonl")), file()).unwrap();
        got[0].title = "dari sebelumnya".into();
        let again = all(&home, got);
        std::fs::remove_dir_all(&home).unwrap();
        let title = |id: &str| again.iter().find(|t| t.id == id).unwrap().title.clone();
        assert_eq!((title(ID).as_str(), title(&second).as_str()), ("dari sebelumnya", "Benerin tombolnya"));
    }

    #[test]
    fn only_the_last_turns_are_shown_again() {
        let f = std::env::temp_dir().join(format!("np-talk-{}.jsonl", std::process::id()));
        std::fs::write(&f, vec![file(); 40].join("\n")).unwrap();
        let mut t = some(0).remove(0);
        t.file = f.clone();
        let past = last_of(&t);
        std::fs::remove_file(&f).unwrap();
        assert_eq!(past.iter().filter(|p| matches!(p, Past::You(_))).count(), TURNS);
        assert!(matches!(past[0], Past::You(_)));
    }

    #[test]
    fn times_are_told_shortly_and_words_find_it() {
        let at = |d: u32, h: u32| Local.with_ymd_and_hms(2026, 12, d, h, 0, 0).unwrap().timestamp_millis();
        let now = at(29, 13);
        for (t, says) in [(now, "barusan"), (now + 5000, "barusan"), (now - 12 * 60_000, "12 mnt"), (at(29, 9), "4 jam"), (at(28, 23), "kemarin"), (at(24, 1), "24 Des")] {
            assert_eq!(when(t, now), says);
        }
        // Just past midnight it isn't "yesterday" yet.
        assert_eq!(when(at(28, 23), at(29, 1)), "2 jam");
        let all = some(now);
        let found = |s: &str| all.iter().filter(|t| matches(t, s)).count();
        assert_eq!((found(""), found("vs code"), found("TOKO build"), found("tidak ada")), (5, 2, 1, 0));
    }

    #[test]
    #[ignore = "reads this PC's conversations, and prints only numbers"]
    fn live_talks() {
        let home = home().unwrap();
        let begun = std::time::Instant::now();
        let got = all(&home, Vec::new());
        println!("{} in {:?}; open {}", got.len(), begun.elapsed(), got.iter().filter(|t| t.live != Live::No).count());
        for o in [Origin::Code, Origin::Terminal, Origin::Desktop, Origin::Own, Origin::Other] {
            println!("  {}: {}", o.name(), got.iter().filter(|t| t.from == o).count());
        }
        println!("folders that are there: {}", got.iter().filter(|t| t.folder.is_dir()).count());
        let begun = std::time::Instant::now();
        let again = all(&home, got.clone());
        println!("again in {:?}", begun.elapsed());
        for t in &again {
            let begun = std::time::Instant::now();
            let past = last_of(t);
            println!("{:>7} KB: {:>4} things, {:>2} of the user's, {:?}", t.stamp.0 / 1024, past.len(), past.iter().filter(|p| matches!(p, Past::You(_))).count(), begun.elapsed());
        }
    }
}
