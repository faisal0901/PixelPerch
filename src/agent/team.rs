//! A team: Claude leads, and the members the user has set up do what it hands
//! them. The leading Claude Code reaches its team through a small MCP server on
//! this PC (`Desk`), which only answers to a token made for this one run. A
//! member is a run of its own, of the unmodified `claude` or `agy`, that knows
//! nothing but its task.
//!
//! Claude Code also asks the user at this desk before it does something that
//! needs a yes, with a team or without one; the members do so too.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use windows::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};

use super::ask::{Answer, Asked, Question};
use super::models::{Engine, Pick};
use super::run::{self, Hold, Leave, News, Task};
use super::stream::{Kind, Update};
use crate::events::{AppEvent, EventSender};
use crate::log;
use crate::net;

/// As Claude Code calls what the desk offers.
pub const TOOL: &str = "mcp__tim__kerjakan";
pub const ASKING: &str = "mcp__tim__izin";
pub const MOST_MEMBERS: usize = 5;
/// Handed out in one run, at most: a lead that goes round in circles stops here
/// and not at the end of the user's quota.
const MOST_TASKS: u64 = 20;
/// Of an answer, so much goes back to the lead.
const MOST_ANSWER: usize = 30_000;
const MOST_HEAD: u64 = 16 * 1024;
const MOST_BODY: usize = 1024 * 1024;
/// Deleting is always asked about. Where edits are accepted, Claude Code would
/// else run `rm` in the folder without a word.
const DELETES: [&str; 11] = [
    "Bash(rm *)", "Bash(rmdir *)", "Bash(unlink *)", "PowerShell(Remove-Item *)", "PowerShell(rm *)", "PowerShell(ri *)", "PowerShell(rd *)", "PowerShell(del *)", "PowerShell(erase *)", "PowerShell(rmdir *)",
    "PowerShell(Clear-Content *)",
];
/// While the members work the lead hears that they do, this often.
const SIGN_OF_LIFE: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Member {
    pub name: String,
    /// What it is for, in the user's words.
    pub job: String,
    pub engine: Engine,
    pub model: String,
    pub effort: String,
    /// May change files; else it only reads.
    pub edit: bool,
}

impl Default for Member {
    fn default() -> Self {
        Member { name: "Baru".into(), job: String::new(), engine: Engine::Claude, model: "sonnet".into(), effort: String::new(), edit: false }
    }
}

impl Member {
    pub fn pick(&self) -> Pick {
        Pick { engine: self.engine, model: self.model.clone(), effort: self.effort.clone() }
    }

    /// What it may do when the whole team works with `leave`. A Gemini can't
    /// ask: where the user wants to be asked about edits, it makes none.
    fn leave(&self, leave: Leave) -> Leave {
        match leave {
            Leave::Plan | Leave::Read => Leave::Read,
            _ if !self.edit => Leave::Read,
            Leave::Ask if self.engine == Engine::Agy => Leave::Read,
            other => other,
        }
    }

    pub fn letter(&self) -> String {
        self.name.trim().chars().next().map_or("?".into(), |c| c.to_uppercase().collect())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Team {
    /// "opus" or "sonnet": Google's terms leave no room for a Gemini that leads.
    pub lead: String,
    pub members: Vec<Member>,
}

impl Default for Team {
    fn default() -> Self {
        let member = |name: &str, job: &str, model: &str, edit| Member { name: name.into(), job: job.into(), model: model.into(), edit, ..Member::default() };
        Team {
            lead: "opus".into(),
            members: vec![
                member("Riset", "Baca kode, cari file yang kena", "haiku", false),
                member("Koding", "Tulis dan ubah kodenya", "sonnet", true),
                member("Review", "Cek bug dan hal yang kelewat", "sonnet", false),
            ],
        }
    }
}

impl Team {
    /// Whatever the file says: only these two lead.
    pub fn lead(&self) -> &'static str {
        if self.lead == "sonnet" { "sonnet" } else { "opus" }
    }

    /// What the lead is told, together with the desk's tool.
    fn brief(&self, leave: Leave) -> String {
        let members: Vec<String> = self
            .members
            .iter()
            .map(|m| {
                let may = match (m.leave(leave), m.engine) {
                    (Leave::Read, _) => "only reads",
                    (_, Engine::Agy) => "may edit files, can't run commands",
                    _ => "may edit files, and run commands the user allows",
                };
                let google = if m.engine == Engine::Agy { "; runs at Google: hand it no secrets" } else { "" };
                format!("- {}: {} ({may}{google})", m.name, if m.job.is_empty() { "helps out" } else { &m.job })
            })
            .collect();
        format!(
            "You lead a small team that the user has put together. You plan, hand out the work with the tool `kerjakan`, check what comes back, and put it together.\n\nMembers:\n{}\n\nHow to work:\n- Hand out what fits a member's job. Only do small things yourself.\n- A member knows nothing of this conversation. Give it the goal, the paths, and what to report.\n- The tasks of one call run at the same time. Put only independent ones into one call, and never two that change the same files; what builds on something else goes into a later call.\n- No member can put a question to the user. Check important claims yourself: a member can be wrong.\n- The user may be asked before a command runs. If one is refused, don't try it another way: do as the user says, or say in the end what is left to run.\n- At most {MOST_TASKS} tasks in one turn.\n- Finish with one short answer to the user, in the user's language.",
            members.join("\n")
        )
    }
}

/// How a member gets on.
#[derive(Debug)]
pub enum Crew {
    Began { member: usize },
    Said(Update),
    Ended { ok: bool },
}

struct Shared {
    /// Without one, the desk is only there to ask at.
    team: Option<Team>,
    folder: PathBuf,
    files: Option<PathBuf>,
    leave: Leave,
    run: u64,
    tx: EventSender,
    dir: PathBuf,
    /// The file with settings for all who work here.
    rules: Option<PathBuf>,
    token: String,
    port: u16,
    stopped: AtomicBool,
    /// Tasks handed out so far.
    tasks: AtomicU64,
    holds: Mutex<Vec<Arc<Mutex<Hold>>>>,
}

/// Open while the lead works. When it goes, every member ends with it.
pub struct Desk {
    shared: Arc<Shared>,
    config: PathBuf,
}

impl Drop for Desk {
    fn drop(&mut self) {
        self.shared.stopped.store(true, Ordering::SeqCst);
        if let Ok(holds) = self.shared.holds.lock() {
            holds.iter().for_each(|h| run::stop(h));
        }
        for file in [Some(&self.config), self.shared.rules.as_ref()].into_iter().flatten() {
            let _ = std::fs::remove_file(file);
        }
        // The one that waits for visitors has to see that it is over.
        let _ = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, self.shared.port).into(), Duration::from_millis(200));
    }
}

fn token() -> Result<String, String> {
    let mut b = [0u8; 32];
    unsafe { BCryptGenRandom(None, &mut b, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }.ok().map_err(|e| e.to_string())?;
    Ok(b.iter().map(|b| format!("{b:02x}")).collect())
}

/// Settings for the runs of one desk. With only a plan asked for, the user is
/// asked about commands too, where Claude Code would else decide by itself. In
/// the mode "auto" that is what the user wants.
fn rules(leave: Leave) -> Option<Value> {
    (leave != Leave::Auto).then(|| json!({"useAutoModeDuringPlan": false, "permissions": {"ask": DELETES}}))
}

impl Shared {
    /// Writes down the way to the desk, for the lead or for the member who does
    /// `call`. In a file and not on the command line, which any program may read.
    fn way(&self, call: Option<u64>) -> std::io::Result<PathBuf> {
        let (name, path) = call.map_or_else(|| (String::new(), String::new()), |c| (format!("-{c}"), format!("/{c}")));
        let file = self.dir.join(format!("tim-{}-{}{name}.json", std::process::id(), self.port));
        let way = json!({"mcpServers": {"tim": {"type": "http", "url": format!("http://127.0.0.1:{}/mcp{path}", self.port), "headers": {"Authorization": format!("Bearer {}", self.token)}}}});
        std::fs::create_dir_all(&self.dir)?;
        std::fs::write(&file, way.to_string())?;
        Ok(file)
    }
}

impl Desk {
    /// `dir`: where the files go that tell Claude Code the way.
    pub fn open(dir: &Path, team: Option<Team>, folder: PathBuf, files: Option<PathBuf>, leave: Leave, run: u64, tx: EventSender) -> Result<Desk, String> {
        let says = |e: &dyn std::fmt::Display| format!("Tempat Claude nanya nggak bisa dibuka: {e}");
        let door = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|e| says(&e))?;
        let port = door.local_addr().map_err(|e| says(&e))?.port();
        let token = token().map_err(|e| says(&e))?;
        let mut file = None;
        if let Some(rules) = rules(leave) {
            let at = dir.join(format!("aturan-{}-{port}.json", std::process::id()));
            std::fs::create_dir_all(dir).and_then(|_| std::fs::write(&at, rules.to_string())).map_err(|e| says(&e))?;
            file = Some(at);
        }
        let shared = Arc::new(Shared { team, folder, files, leave, run, tx, dir: dir.to_path_buf(), rules: file, token, port, stopped: AtomicBool::new(false), tasks: AtomicU64::new(0), holds: Mutex::default() });
        let config = shared.way(None).map_err(|e| says(&e))?;
        let theirs = shared.clone();
        net::spawn("team-desk", move || {
            for visitor in door.incoming() {
                if theirs.stopped.load(Ordering::SeqCst) {
                    break;
                }
                let (Ok(visitor), s) = (visitor, theirs.clone()) else { continue };
                net::spawn("team-visitor", move || {
                    if let Err(e) = serve(&s, visitor) {
                        log::debug(&format!("the team's desk: {e}"));
                    }
                });
            }
        });
        Ok(Desk { shared, config })
    }

    pub fn config(&self) -> &Path {
        &self.config
    }

    pub fn rules(&self) -> Option<&Path> {
        self.shared.rules.as_deref()
    }

    /// Somebody works for the lead, who has to be there for them.
    pub fn leads(&self) -> bool {
        self.shared.team.is_some()
    }
}

struct Request {
    post: bool,
    /// The task of the member who comes; `None`: the lead.
    call: Option<u64>,
    token: String,
    host: String,
    /// A web page asks: nobody else sends this.
    origin: bool,
    body: Vec<u8>,
}

/// The next request of a visitor; `None` when it has gone.
fn request(from: &mut BufReader<TcpStream>) -> std::io::Result<Option<Request>> {
    let bad = |why: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, why);
    let mut head = from.by_ref().take(MOST_HEAD);
    let mut line = String::new();
    if head.read_line(&mut line)? == 0 {
        return Ok(None);
    }
    let path = line.strip_prefix("POST /mcp").and_then(|rest| rest.split(' ').next());
    let call = path.and_then(|p| p.strip_prefix('/')).map(str::parse::<u64>);
    let mut r = Request { post: path == Some("") || matches!(call, Some(Ok(_))), call: call.and_then(Result::ok), token: String::new(), host: String::new(), origin: false, body: Vec::new() };
    let mut length = 0;
    loop {
        line.clear();
        if head.read_line(&mut line)? == 0 {
            return Err(bad("the head has no end"));
        }
        let Some((name, value)) = line.split_once(':') else { break };
        let value = value.trim();
        match name.to_ascii_lowercase().as_str() {
            "content-length" => length = value.parse().map_err(|_| bad("length"))?,
            "authorization" => r.token = value.strip_prefix("Bearer ").unwrap_or_default().into(),
            "host" => r.host = value.into(),
            "origin" => r.origin = true,
            "transfer-encoding" => return Err(bad("chunks")),
            _ => {}
        }
    }
    if length > MOST_BODY {
        return Err(bad("too long"));
    }
    r.body.resize(length, 0);
    from.read_exact(&mut r.body)?;
    Ok(Some(r))
}

/// The same time for every wrong token.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |all, (a, b)| all | (a ^ b)) == 0
}

fn serve(s: &Arc<Shared>, visitor: TcpStream) -> std::io::Result<()> {
    visitor.set_read_timeout(Some(Duration::from_secs(120)))?;
    visitor.set_write_timeout(Some(Duration::from_secs(20)))?;
    let mut out = visitor.try_clone()?;
    let mut from = BufReader::new(visitor);
    while let Some(r) = request(&mut from)? {
        let simple = |out: &mut TcpStream, status: &str| out.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\n\r\n").as_bytes());
        // By this name and with this token only: a page that found the port by
        // another name gets nothing.
        if r.origin || r.host != format!("127.0.0.1:{}", s.port) || !same(&r.token, &s.token) {
            simple(&mut out, "403 Forbidden")?;
            return Ok(());
        }
        if !r.post {
            simple(&mut out, "405 Method Not Allowed")?;
            continue;
        }
        let Ok(asked) = serde_json::from_slice::<Value>(&r.body) else {
            simple(&mut out, "400 Bad Request")?;
            continue;
        };
        if asked["id"].is_null() {
            simple(&mut out, "202 Accepted")?;
            continue;
        }
        if asked["method"] == "tools/call" {
            return match (&s.team, r.call, asked["params"]["name"].as_str()) {
                (_, call, Some("izin")) => ask(s, call, &asked, &mut out),
                (Some(team), None, _) => self::call(s, team, &asked, &mut out),
                _ => simple(&mut out, "400 Bad Request"),
            };
        }
        let mut answer = json!({"jsonrpc": "2.0", "id": asked["id"]});
        match reply(s.team.as_ref().filter(|_| r.call.is_none()), s.leave, &asked) {
            Some(result) => answer["result"] = result,
            None => answer["error"] = json!({"code": -32601, "message": "Method not found"}),
        }
        let body = answer.to_string();
        out.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len()).as_bytes())?;
    }
    Ok(())
}

/// The answer to all that isn't work.
fn reply(team: Option<&Team>, leave: Leave, asked: &Value) -> Option<Value> {
    match asked["method"].as_str()? {
        "initialize" => {
            let mut hello = json!({
                "protocolVersion": asked["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "tim", "version": env!("CARGO_PKG_VERSION")},
            });
            if let Some(team) = team {
                hello["instructions"] = team.brief(leave).into();
            }
            Some(hello)
        }
        "ping" => Some(json!({})),
        "tools/list" => {
            // Claude Code itself uses this one; the model doesn't see it.
            let izin = json!({"name": "izin", "description": "Asks the user whether a tool may be used.", "inputSchema": {"type": "object"}});
            let Some(team) = team else { return Some(json!({"tools": [izin]})) };
            let names: Vec<&str> = team.members.iter().map(|m| m.name.as_str()).collect();
            // Said truthfully: with a plan, or a team that only reads, nothing changes.
            let reads = team.members.iter().all(|m| m.leave(leave) == Leave::Read);
            Some(json!({"tools": [{
                "name": "kerjakan",
                "description": "Hands tasks to members of your team and waits for their reports. The tasks of one call run at the same time.",
                "inputSchema": {
                    "type": "object",
                    "properties": {"tugas": {"type": "array", "minItems": 1, "maxItems": MOST_MEMBERS, "items": {
                        "type": "object",
                        "properties": {
                            "anggota": {"type": "string", "enum": names, "description": "Who does it"},
                            "tugas": {"type": "string", "description": "All it needs to know: the goal, the paths, and what to report"},
                        },
                        "required": ["anggota", "tugas"],
                    }}},
                    "required": ["tugas"],
                },
                "annotations": {"readOnlyHint": reads},
                "_meta": {"anthropic/alwaysLoad": true},
            }, izin]}))
        }
        _ => None,
    }
}

/// Who gets what, by the member's place; or what is wrong with it.
fn handed_out(team: &Team, asked: &Value) -> Result<Vec<(usize, String)>, String> {
    let all = asked["params"]["arguments"]["tugas"].as_array().filter(|a| !a.is_empty()).ok_or("`tugas` must be a list with at least one task")?;
    if all.len() > MOST_MEMBERS {
        return Err(format!("At most {MOST_MEMBERS} tasks in one call"));
    }
    all.iter()
        .map(|t| {
            let (who, what) = (t["anggota"].as_str().unwrap_or_default().trim(), t["tugas"].as_str().unwrap_or_default().trim());
            let member = team.members.iter().position(|m| m.name.trim().eq_ignore_ascii_case(who)).ok_or_else(|| format!("There is no member \"{who}\""))?;
            if what.is_empty() { Err(format!("The task for {who} is empty")) } else { Ok((member, what.to_string())) }
        })
        .collect()
}

const EVENTS: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n";

fn say(out: &mut TcpStream, m: &Value) -> std::io::Result<()> {
    out.write_all(format!("event: message\ndata: {m}\n\n").as_bytes())?;
    out.flush()
}

/// Says that the answer to `asked` is still to come.
fn sign(asked: &Value, beats: u64) -> Value {
    json!({"jsonrpc": "2.0", "method": "notifications/progress", "params": {"progressToken": asked["params"]["_meta"]["progressToken"], "progress": beats}})
}

/// Puts a question to the user, and waits as long as it takes.
fn ask(s: &Arc<Shared>, call: Option<u64>, asked: &Value, out: &mut TcpStream) -> std::io::Result<()> {
    out.write_all(EVENTS)?;
    let q = Question::read(&asked["params"]["arguments"], &s.folder.to_string_lossy(), call);
    let answer = |said: Value| json!({"jsonrpc": "2.0", "id": asked["id"], "result": {"content": [{"type": "text", "text": said.to_string()}]}});
    if s.leave == Leave::Plan && q.kind == Kind::Edit {
        return say(out, &answer(json!({"behavior": "deny", "message": "The user only wants a plan for now: change no files."})));
    }
    let (reply, said) = mpsc::channel();
    s.tx.send(AppEvent::Agent(News::Asks { run: s.run, asked: Asked { q: q.clone(), reply } }));
    let mut beats = 0;
    let said = loop {
        match said.recv_timeout(SIGN_OF_LIFE) {
            Ok(a) => break a,
            // Thrown away without an answer: the run is over, or stopped.
            Err(mpsc::RecvTimeoutError::Disconnected) => break Answer::No(String::new()),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                beats += 1;
                if let Err(e) = say(out, &sign(asked, beats)) {
                    // Who asked has gone: the question goes too.
                    s.tx.send(AppEvent::Agent(News::Unasked { run: s.run, id: q.id }));
                    return Err(e);
                }
            }
        }
    };
    say(out, &answer(q.answer(&said)))
}

/// Has the members do their tasks, all at once, and reports to the lead.
fn call(s: &Arc<Shared>, team: &Team, asked: &Value, out: &mut TcpStream) -> std::io::Result<()> {
    out.write_all(EVENTS)?;
    let mut tell = |m: Value| say(out, &m);
    let answer = |text: String, failed: bool| json!({"jsonrpc": "2.0", "id": asked["id"], "result": {"content": [{"type": "text", "text": text}], "isError": failed}});
    let tasks = match handed_out(team, asked) {
        Ok(t) => t,
        Err(why) => return tell(answer(why, true)),
    };
    let first = s.tasks.fetch_add(tasks.len() as u64, Ordering::SeqCst);
    if first + tasks.len() as u64 > MOST_TASKS {
        return tell(answer(format!("The team has had its {MOST_TASKS} tasks for this turn. Finish with what you have."), true));
    }
    let (done, reports) = mpsc::channel();
    let holds: Vec<_> = tasks.iter().map(|_| Arc::new(Mutex::new(Hold::default()))).collect();
    if let Ok(mut all) = s.holds.lock() {
        all.extend(holds.iter().cloned());
    }
    // It may have been closed just now, before these were on its list.
    if s.stopped.load(Ordering::SeqCst) {
        return Ok(());
    }
    let n = tasks.len();
    for (i, (member, task)) in tasks.into_iter().enumerate() {
        let (s, done, hold, m) = (s.clone(), done.clone(), holds[i].clone(), team.members[member].clone());
        net::spawn("team-member", move || {
            let report = work(&s, first + i as u64, (member, m), task, &hold);
            let _ = done.send((i, member, report));
        });
    }
    drop(done);
    let mut all: Vec<Option<(usize, Result<String, String>)>> = (0..n).map(|_| None).collect();
    let (mut left, mut beats) = (n, 0);
    while left > 0 {
        match reports.recv_timeout(SIGN_OF_LIFE) {
            Ok((i, member, report)) => {
                all[i] = Some((member, report));
                left -= 1;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                beats += 1;
                if let Err(e) = tell(sign(asked, beats)) {
                    // The lead has gone: nobody waits for these any more.
                    holds.iter().for_each(|h| run::stop(h));
                    return Err(e);
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    let failed = all.iter().all(|r| !matches!(r, Some((_, Ok(_)))));
    let text: Vec<String> = all
        .into_iter()
        .flatten()
        .map(|(member, report)| {
            let name = &team.members[member].name;
            match report {
                Ok(text) => format!("## {name}\n{}", text.chars().take(MOST_ANSWER).collect::<String>()),
                Err(why) => format!("## {name}\nThis one failed: {why}"),
            }
        })
        .collect();
    tell(answer(text.join("\n\n"), failed))
}

/// One task, from beginning to end; the member's report.
fn work(s: &Shared, call: u64, (member, m): (usize, Member), task: String, hold: &Mutex<Hold>) -> Result<String, String> {
    let news = |what| s.tx.send(AppEvent::Agent(News::Crew { run: s.run, call, what }));
    news(Crew::Began { member });
    let leave = m.leave(s.leave);
    let job = if m.job.is_empty() { String::new() } else { format!(" Your part in the team: {}.", m.job) };
    // A Gemini has nobody to ask, and one that only reads no commands to run.
    let desk = if m.engine == Engine::Claude { s.way(Some(call)).ok() } else { None };
    let runs = if desk.is_some() && leave != Leave::Read { "Run a command only when the task needs it: the user is asked first, and if they refuse, don't try it another way. You can't ask questions." } else { "You can't run commands or ask questions." };
    let prompt = format!("You are \"{}\", one member of a small team.{job} {runs} Do only the task below, and end with a short report for the one who leads the team: what you found or changed, with paths.\n\nTask:\n{task}", m.name);
    let task = Task { engine: m.engine, prompt, folder: s.folder.clone(), files: s.files.clone(), model: m.model.clone(), effort: m.effort.clone(), leave, resume: None, desk: desk.clone(), leads: false, rules: s.rules.clone(), member: true };
    let mut report = None;
    let ended = run::work(task, hold, &mut |u| {
        if let Update::Done { text, failed } = &u {
            report = Some(if *failed { Err(text.clone()) } else { Ok(text.clone()) });
        }
        news(Crew::Said(u));
    });
    if let Some(file) = desk {
        let _ = std::fs::remove_file(file);
    }
    let report = report.unwrap_or_else(|| Err(ended.err().unwrap_or_else(|| "it ended without a report".into())));
    news(Crew::Ended { ok: report.is_ok() });
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(tasks: Value) -> Value {
        json!({"params": {"arguments": {"tugas": tasks}}})
    }

    #[test]
    fn only_claude_leads_whatever_the_file_says() {
        for (kept, leads) in [("opus", "opus"), ("sonnet", "sonnet"), ("gemini-4-neon-high", "opus"), ("", "opus"), ("haiku", "opus")] {
            assert_eq!(Team { lead: kept.into(), members: Vec::new() }.lead(), leads);
        }
    }

    #[test]
    fn tasks_go_to_those_they_are_for() {
        let t = Team::default();
        assert_eq!(handed_out(&t, &asked(json!([{"anggota": "review", "tugas": " cek "}, {"anggota": "Riset", "tugas": "cari"}]))), Ok(vec![(2, "cek".into()), (0, "cari".into())]));
        for odd in [json!([]), json!("x"), json!([{"anggota": "Siapa", "tugas": "x"}]), json!([{"anggota": "Riset", "tugas": " "}]), json!(vec![json!({"anggota": "Riset", "tugas": "x"}); 6])] {
            assert!(handed_out(&t, &asked(odd.clone())).is_err(), "{odd}");
        }
    }

    #[test]
    fn the_lead_hears_who_may_do_what() {
        let mut t = Team::default();
        t.members[0].engine = Engine::Agy;
        let brief = t.brief(Leave::Edit);
        assert!(brief.contains("- Riset: Baca kode, cari file yang kena (only reads; runs at Google") && brief.contains("- Koding: Tulis dan ubah kodenya (may edit files, and run commands the user allows)"));
        // With only a plan asked for, nobody changes anything, and that is what is said.
        assert!(!t.brief(Leave::Plan).contains("may edit"));
        let list = |team: Option<&Team>, leave| reply(team, leave, &json!({"method": "tools/list"})).unwrap()["tools"].clone();
        let reads = |leave| list(Some(&t), leave)[0]["annotations"]["readOnlyHint"].clone();
        assert_eq!((reads(Leave::Edit), reads(Leave::Plan)), (json!(false), json!(true)));
        assert!(reply(Some(&t), Leave::Edit, &json!({"method": "resources/list"})).is_none());
        // Without a team there is only the place to ask, and nothing to be told.
        assert_eq!((list(None, Leave::Edit).as_array().unwrap().len(), list(None, Leave::Edit)[0]["name"].as_str()), (1, Some("izin")));
        assert!(reply(None, Leave::Edit, &json!({"method": "initialize"})).unwrap().get("instructions").is_none());
        // A Gemini can't ask about its edits, so it makes none where they are asked about.
        t.members[1].engine = Engine::Agy;
        assert_eq!([Leave::Edit, Leave::Auto, Leave::Ask, Leave::Plan].map(|l| t.members[1].leave(l)), [Leave::Edit, Leave::Auto, Leave::Read, Leave::Read]);
        assert_eq!(t.members[2].leave(Leave::Auto), Leave::Read);
    }

    /// Sends one request and reads all of the answer.
    fn ask(port: u16, head: &str, body: &str) -> String {
        let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        c.write_all(format!("{head}Content-Length: {}\r\n\r\n{body}", body.len()).as_bytes()).unwrap();
        c.shutdown(std::net::Shutdown::Write).unwrap();
        let mut said = String::new();
        let _ = c.read_to_string(&mut said);
        said
    }

    #[test]
    fn the_desk_only_answers_who_has_its_token() {
        let dir = std::env::temp_dir().join(format!("pixelperch-desk-{}", std::process::id()));
        let (tx, _rx) = EventSender::new(Default::default());
        let desk = Desk::open(&dir, Some(Team::default()), PathBuf::from(r"C:\none"), None, Leave::Edit, 1, tx).unwrap();
        let (port, token, file) = (desk.shared.port, desk.shared.token.clone(), desk.config().to_path_buf());
        assert!(token.len() == 64 && std::fs::read_to_string(&file).unwrap().contains(&token));
        let list = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#;
        let host = format!("POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n");
        assert!(ask(port, &format!("{host}Authorization: Bearer {token}\r\n"), list).contains("kerjakan"));
        for wrong in [host.clone(), format!("{host}Authorization: Bearer {}\r\n", "0".repeat(64)), format!("{host}Origin: http://x\r\nAuthorization: Bearer {token}\r\n"), format!("POST /mcp HTTP/1.1\r\nHost: evil.example:{port}\r\nAuthorization: Bearer {token}\r\n")] {
            let said = ask(port, &wrong, list);
            assert!(said.starts_with("HTTP/1.1 403") && !said.contains("kerjakan"), "{said}");
        }
        // Work that can't begin is told, not left hanging.
        let work = r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"kerjakan","arguments":{"tugas":[{"anggota":"Riset","tugas":"x"}]}}}"#;
        let said = ask(port, &format!("{host}Authorization: Bearer {token}\r\n"), work);
        assert!(said.contains("text/event-stream") && said.contains("This one failed") && said.contains(r#""isError":true"#), "{said}");
        drop(desk);
        assert!(!file.exists());
        std::thread::sleep(Duration::from_millis(300));
        assert!(TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, port).into(), Duration::from_millis(300)).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_question_waits_for_the_user_and_a_member_gets_no_work_to_hand_out() {
        let dir = std::env::temp_dir().join(format!("pixelperch-desk-ask-{}", std::process::id()));
        let (tx, rx) = EventSender::new(Default::default());
        let desk = Desk::open(&dir, Some(Team::default()), PathBuf::from(r"C:\none"), None, Leave::Plan, 7, tx).unwrap();
        let (port, token) = (desk.shared.port, desk.shared.token.clone());
        let rules = std::fs::read_to_string(desk.rules().unwrap()).unwrap();
        assert!(rules.contains("useAutoModeDuringPlan") && rules.contains("Bash(rm *)"));
        let head = move |path: &str| format!("POST /mcp{path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\n");
        let wants = |tool: &str, input: &str| format!(r#"{{"id":3,"method":"tools/call","params":{{"name":"izin","arguments":{{"tool_name":"{tool}","input":{input},"tool_use_id":"t"}}}}}}"#);
        let (h, command) = (head("/4"), wants("Bash", r#"{"command":"npm test"}"#));
        let visitor = std::thread::spawn(move || ask(port, &h, &command));
        let AppEvent::Agent(News::Asks { run, asked }) = rx.recv_timeout(Duration::from_secs(5)).unwrap() else { panic!() };
        assert_eq!((run, asked.q.call, asked.q.what.as_str()), (7, Some(4), "npm test"));
        assert!(!visitor.is_finished());
        asked.reply.send(Answer::Once).unwrap();
        let said = visitor.join().unwrap();
        assert!(said.contains(r#"\"behavior\":\"allow\""#), "{said}");
        // Thrown away unanswered, it counts as a no.
        let (h, command) = (head(""), wants("Bash", r#"{"command":"npm test"}"#));
        let visitor = std::thread::spawn(move || ask(port, &h, &command));
        drop(rx.recv_timeout(Duration::from_secs(5)).unwrap());
        assert!(visitor.join().unwrap().contains(r#"\"behavior\":\"deny\""#));
        // With only a plan asked for, nobody is even asked about a change.
        let said = ask(port, &head(""), &wants("Write", r#"{"file_path":"C:/none/a","content":""}"#));
        assert!(said.contains("only wants a plan") && rx.try_recv().is_err(), "{said}");
        let list = r#"{"id":1,"method":"tools/list"}"#;
        assert!(ask(port, &head(""), list).contains("kerjakan") && !ask(port, &head("/4"), list).contains("kerjakan"));
        assert!(ask(port, &head("/4"), r#"{"id":2,"method":"tools/call","params":{"name":"kerjakan","arguments":{}}}"#).starts_with("HTTP/1.1 400"));
        assert!(ask(port, &head("/x"), list).starts_with("HTTP/1.1 405"));
        drop(desk);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A whole team at work in NP_FOLDER. Claude Code is asked for real unless
    /// its address is set to another; with NP_AGY, a model of Antigravity's,
    /// the first member is one of its. With NP_STOP it is stopped that many
    /// seconds after the first member began, and nothing may be left running.
    #[test]
    #[ignore = "starts a team, which counts against the user's plans"]
    fn live_team() {
        let dir = std::env::temp_dir().join(format!("pixelperch-live-team-{}", std::process::id()));
        let folder = PathBuf::from(std::env::var("NP_FOLDER").unwrap());
        let mut team = Team::default();
        if let Ok(model) = std::env::var("NP_AGY") {
            (team.members[0].engine, team.members[0].model) = (Engine::Agy, model);
        }
        let (tx, rx) = EventSender::new(Default::default());
        let desk = Desk::open(&dir, Some(team.clone()), folder.clone(), None, Leave::Edit, 1, tx.clone()).unwrap();
        let task = Task { engine: Engine::Claude, prompt: "Apa isi src/a.rs?".into(), folder, files: None, model: team.lead().into(), effort: String::new(), leave: Leave::Edit, resume: None, desk: Some(desk.config().to_path_buf()), leads: true, rules: None, member: false };
        let running = || {
            let ask = format!("@(Get-CimInstance Win32_Process | ? {{ $_.Name -notmatch 'powershell' -and $_.CommandLine -match '--strict-mcp-config|--no-server|tim-{}-' }}).Count", std::process::id());
            let out = std::process::Command::new("powershell").args(["-NoProfile", "-Command", &ask]).output().unwrap();
            String::from_utf8_lossy(&out.stdout).trim().parse::<usize>().unwrap()
        };
        let stop = std::env::var("NP_STOP").ok().and_then(|s| s.parse().ok()).map(Duration::from_secs);
        let before = stop.map(|_| running());
        let run = run::start(1, task, tx);
        let since = std::time::Instant::now();
        for e in rx {
            println!("{:5.1} {e:?}", since.elapsed().as_secs_f32());
            if let (Some(wait), AppEvent::Agent(News::Crew { what: Crew::Began { .. }, .. })) = (stop, &e) {
                std::thread::sleep(wait);
                let during = running();
                drop((run, desk));
                std::thread::sleep(Duration::from_secs(1));
                let after = running();
                println!("running before, during, after: {before:?} {during} {after}");
                assert!(during > before.unwrap() + 1 && after == before.unwrap());
                let _ = std::fs::remove_dir_all(dir);
                return;
            }
            if matches!(e, AppEvent::Agent(News::Ended { .. })) {
                break;
            }
        }
        drop(desk);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Claude Code at work in NP_FOLDER with the mode NP_LEAVE, and what it asks
    /// answered with NP_SAYS, one after the other ("once,chat,folder,no"). It is
    /// asked for real unless its address is set to another.
    #[test]
    #[ignore = "starts Claude Code, which counts against the user's plan"]
    fn live_questions() {
        let dir = std::env::temp_dir().join(format!("pixelperch-live-ask-{}", std::process::id()));
        let folder = PathBuf::from(std::env::var("NP_FOLDER").unwrap());
        let leave = match std::env::var("NP_LEAVE").as_deref() {
            Ok("ask") => Leave::Ask,
            Ok("auto") => Leave::Auto,
            Ok("plan") => Leave::Plan,
            _ => Leave::Edit,
        };
        let says = std::env::var("NP_SAYS").unwrap_or_default();
        let mut says = says.split(',');
        let (tx, rx) = EventSender::new(Default::default());
        let team = std::env::var_os("NP_TEAM").map(|_| Team::default());
        let leads = team.is_some();
        let desk = Desk::open(&dir, team, folder.clone(), None, leave, 1, tx.clone()).unwrap();
        let prompt = std::env::var("NP_ASK").unwrap_or("kerjain".into());
        let task = Task { engine: Engine::Claude, prompt, folder, files: None, model: "sonnet".into(), effort: String::new(), leave, resume: None, desk: Some(desk.config().to_path_buf()), leads, rules: desk.rules().map(Path::to_path_buf), member: false };
        let _run = run::start(1, task, tx);
        for e in rx {
            match e {
                AppEvent::Agent(News::Asks { asked, .. }) => {
                    let answer = match says.next() {
                        Some("once") => Answer::Once,
                        Some("chat") => Answer::Chat,
                        Some("folder") => Answer::Folder,
                        _ => Answer::No("pakai pnpm aja".into()),
                    };
                    println!("ASKS {:?} {} | {} | {:?} -> {answer:?}", asked.q.call, asked.q.title(), asked.q.what, asked.q.danger);
                    let _ = asked.reply.send(answer);
                }
                AppEvent::Agent(News::Ended { why, .. }) => {
                    println!("ENDED {why}");
                    break;
                }
                e => println!("{e:?}"),
            }
        }
        drop(desk);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_turn_has_only_so_many_tasks() {
        let dir = std::env::temp_dir().join(format!("pixelperch-desk-most-{}", std::process::id()));
        let (tx, _rx) = EventSender::new(Default::default());
        let desk = Desk::open(&dir, Some(Team::default()), PathBuf::from(r"C:\none"), None, Leave::Edit, 1, tx).unwrap();
        desk.shared.tasks.store(MOST_TASKS, Ordering::SeqCst);
        let head = format!("POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {}\r\n", desk.shared.port, desk.shared.token);
        let said = ask(desk.shared.port, &head, r#"{"id":2,"method":"tools/call","params":{"arguments":{"tugas":[{"anggota":"Riset","tugas":"x"}]}}}"#);
        assert!(said.contains("Finish with what you have"), "{said}");
        drop(desk);
        let _ = std::fs::remove_dir_all(dir);
    }
}
