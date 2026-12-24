//! A team: Claude leads, and the members the user has set up do what it hands
//! them. The leading Claude Code reaches its team through a small MCP server on
//! this PC (`Desk`), which only answers to a token made for this one run. A
//! member is a run of its own, of the unmodified `claude` or `agy`, that knows
//! nothing but its task.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use windows::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};

use super::models::{Engine, Pick};
use super::run::{self, Hold, Leave, News, Task};
use super::stream::Update;
use crate::events::{AppEvent, EventSender};
use crate::log;
use crate::net;

/// As Claude Code calls what the desk offers.
pub const TOOL: &str = "mcp__tim__kerjakan";
pub const MOST_MEMBERS: usize = 5;
/// Handed out in one run, at most: a lead that goes round in circles stops here
/// and not at the end of the user's quota.
const MOST_TASKS: u64 = 20;
/// Of an answer, so much goes back to the lead.
const MOST_ANSWER: usize = 30_000;
const MOST_HEAD: u64 = 16 * 1024;
const MOST_BODY: usize = 1024 * 1024;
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
    fn brief(&self, plan: bool) -> String {
        let members: Vec<String> = self
            .members
            .iter()
            .map(|m| {
                let may = if m.edit && !plan { "may edit files" } else { "only reads" };
                let google = if m.engine == Engine::Agy { "; runs at Google: hand it no secrets" } else { "" };
                format!("- {}: {} ({may}{google})", m.name, if m.job.is_empty() { "helps out" } else { &m.job })
            })
            .collect();
        format!(
            "You lead a small team that the user has put together. You plan, hand out the work with the tool `kerjakan`, check what comes back, and put it together.\n\nMembers:\n{}\n\nHow to work:\n- Hand out what fits a member's job. Only do small things yourself.\n- A member knows nothing of this conversation. Give it the goal, the paths, and what to report.\n- The tasks of one call run at the same time. Put only independent ones into one call, and never two that change the same files; what builds on something else goes into a later call.\n- No member can run commands or ask the user. Check important claims yourself: a member can be wrong.\n- Nobody can be asked for permission. If a command of yours is refused, don't try it another way: say in the end what the user should run.\n- At most {MOST_TASKS} tasks in one turn.\n- Finish with one short answer to the user, in the user's language.",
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
    team: Team,
    folder: PathBuf,
    files: Option<PathBuf>,
    plan: bool,
    run: u64,
    tx: EventSender,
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
        let _ = std::fs::remove_file(&self.config);
        // The one that waits for visitors has to see that it is over.
        let _ = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, self.shared.port).into(), Duration::from_millis(200));
    }
}

fn token() -> Result<String, String> {
    let mut b = [0u8; 32];
    unsafe { BCryptGenRandom(None, &mut b, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }.ok().map_err(|e| e.to_string())?;
    Ok(b.iter().map(|b| format!("{b:02x}")).collect())
}

impl Desk {
    /// `dir`: where the file goes that tells Claude Code the way.
    pub fn open(dir: &Path, team: Team, folder: PathBuf, files: Option<PathBuf>, plan: bool, run: u64, tx: EventSender) -> Result<Desk, String> {
        let says = |e: &dyn std::fmt::Display| format!("Meja kerja tim nggak bisa dibuka: {e}");
        let door = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|e| says(&e))?;
        let port = door.local_addr().map_err(|e| says(&e))?.port();
        let token = token().map_err(|e| says(&e))?;
        let config = dir.join(format!("tim-{}-{port}.json", std::process::id()));
        // In a file and not on the command line, which any program may read.
        let way = json!({"mcpServers": {"tim": {"type": "http", "url": format!("http://127.0.0.1:{port}/mcp"), "headers": {"Authorization": format!("Bearer {token}")}}}});
        std::fs::create_dir_all(dir).and_then(|_| std::fs::write(&config, way.to_string())).map_err(|e| says(&e))?;
        let shared = Arc::new(Shared { team, folder, files, plan, run, tx, token, port, stopped: AtomicBool::new(false), tasks: AtomicU64::new(0), holds: Mutex::default() });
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
}

struct Request {
    post: bool,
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
    let mut r = Request { post: line.starts_with("POST /mcp "), token: String::new(), host: String::new(), origin: false, body: Vec::new() };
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
            return call(s, &asked, &mut out);
        }
        let mut answer = json!({"jsonrpc": "2.0", "id": asked["id"]});
        match reply(&s.team, s.plan, &asked) {
            Some(result) => answer["result"] = result,
            None => answer["error"] = json!({"code": -32601, "message": "Method not found"}),
        }
        let body = answer.to_string();
        out.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len()).as_bytes())?;
    }
    Ok(())
}

/// The answer to all that isn't work.
fn reply(team: &Team, plan: bool, asked: &Value) -> Option<Value> {
    match asked["method"].as_str()? {
        "initialize" => Some(json!({
            "protocolVersion": asked["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "tim", "version": env!("CARGO_PKG_VERSION")},
            "instructions": team.brief(plan),
        })),
        "ping" => Some(json!({})),
        "tools/list" => {
            let names: Vec<&str> = team.members.iter().map(|m| m.name.as_str()).collect();
            // Said truthfully: with a plan, or a team that only reads, nothing changes.
            let reads = plan || team.members.iter().all(|m| !m.edit);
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
            }]}))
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

/// Has the members do their tasks, all at once, and reports to the lead.
fn call(s: &Arc<Shared>, asked: &Value, out: &mut TcpStream) -> std::io::Result<()> {
    out.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n")?;
    let mut tell = |m: Value| {
        out.write_all(format!("event: message\ndata: {m}\n\n").as_bytes())?;
        out.flush()
    };
    let answer = |text: String, failed: bool| json!({"jsonrpc": "2.0", "id": asked["id"], "result": {"content": [{"type": "text", "text": text}], "isError": failed}});
    let tasks = match handed_out(&s.team, asked) {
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
        let (s, done, hold) = (s.clone(), done.clone(), holds[i].clone());
        net::spawn("team-member", move || {
            let report = work(&s, first + i as u64, member, task, &hold);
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
                let sign = json!({"jsonrpc": "2.0", "method": "notifications/progress", "params": {"progressToken": asked["params"]["_meta"]["progressToken"], "progress": beats}});
                if let Err(e) = tell(sign) {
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
            let name = &s.team.members[member].name;
            match report {
                Ok(text) => format!("## {name}\n{}", text.chars().take(MOST_ANSWER).collect::<String>()),
                Err(why) => format!("## {name}\nThis one failed: {why}"),
            }
        })
        .collect();
    tell(answer(text.join("\n\n"), failed))
}

/// One task, from beginning to end; the member's report.
fn work(s: &Shared, call: u64, member: usize, task: String, hold: &Mutex<Hold>) -> Result<String, String> {
    let m = &s.team.members[member];
    let news = |what| s.tx.send(AppEvent::Agent(News::Crew { run: s.run, call, what }));
    news(Crew::Began { member });
    let leave = if m.edit && !s.plan { Leave::Edit } else { Leave::Read };
    let job = if m.job.is_empty() { String::new() } else { format!(" Your part in the team: {}.", m.job) };
    let prompt = format!("You are \"{}\", one member of a small team.{job} You can't run commands or ask questions. Do only the task below, and end with a short report for the one who leads the team: what you found or changed, with paths.\n\nTask:\n{task}", m.name);
    let task = Task { engine: m.engine, prompt, folder: s.folder.clone(), files: s.files.clone(), model: m.model.clone(), effort: m.effort.clone(), leave, resume: None, desk: None, member: true };
    let mut report = None;
    let ended = run::work(task, hold, &mut |u| {
        if let Update::Done { text, failed } = &u {
            report = Some(if *failed { Err(text.clone()) } else { Ok(text.clone()) });
        }
        news(Crew::Said(u));
    });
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
        let brief = t.brief(false);
        assert!(brief.contains("- Riset: Baca kode, cari file yang kena (only reads; runs at Google") && brief.contains("- Koding: Tulis dan ubah kodenya (may edit files)"));
        // With only a plan asked for, nobody changes anything, and that is what is said.
        assert!(!t.brief(true).contains("may edit"));
        let reads = |plan| reply(&t, plan, &json!({"method": "tools/list"})).unwrap()["tools"][0]["annotations"]["readOnlyHint"].clone();
        assert_eq!((reads(false), reads(true)), (json!(false), json!(true)));
        assert!(reply(&t, false, &json!({"method": "resources/list"})).is_none());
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
        let desk = Desk::open(&dir, Team::default(), PathBuf::from(r"C:\none"), None, false, 1, tx).unwrap();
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
        let desk = Desk::open(&dir, team.clone(), folder.clone(), None, false, 1, tx.clone()).unwrap();
        let task = Task { engine: Engine::Claude, prompt: "Apa isi src/a.rs?".into(), folder, files: None, model: team.lead().into(), effort: String::new(), leave: Leave::Edit, resume: None, desk: Some(desk.config().to_path_buf()), member: false };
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

    #[test]
    fn a_turn_has_only_so_many_tasks() {
        let dir = std::env::temp_dir().join(format!("pixelperch-desk-most-{}", std::process::id()));
        let (tx, _rx) = EventSender::new(Default::default());
        let desk = Desk::open(&dir, Team::default(), PathBuf::from(r"C:\none"), None, false, 1, tx).unwrap();
        desk.shared.tasks.store(MOST_TASKS, Ordering::SeqCst);
        let head = format!("POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {}\r\n", desk.shared.port, desk.shared.token);
        let said = ask(desk.shared.port, &head, r#"{"id":2,"method":"tools/call","params":{"arguments":{"tugas":[{"anggota":"Riset","tugas":"x"}]}}}"#);
        assert!(said.contains("Finish with what you have"), "{said}");
        drop(desk);
        let _ = std::fs::remove_dir_all(dir);
    }
}
