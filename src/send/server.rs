//! The door phones on the same Wi-Fi come through: a small web server with one
//! page (`page.html`). It stands open only while the tab is in use, on the
//! PC's home address alone, and its address holds a secret made anew each time,
//! which only the QR code on the screen tells. A phone may send something only
//! after somebody at the PC has said yes to it. What comes is written to
//! Download\Dari HP, never over another file, and never opened.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use windows::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::core::HSTRING;

use super::{Batch, News};
use crate::events::{AppEvent, EventSender};
use crate::{log, net};

/// The same one every time if it is free, for a page kept on the phone.
const PORTS: std::ops::Range<u16> = 47110..47120;
const MOST_HEAD: u64 = 16 * 1024;
const MOST_WORDS: usize = 256 * 1024;
const MOST_VISITORS: usize = 24;
/// Wrong addresses from one phone before it isn't answered any more.
const MOST_WRONG: u32 = 20;
/// A phone that was refused this often isn't asked about again.
const MOST_REFUSED: u32 = 3;
const ANSWER_S: u64 = 120;
/// A page asks what is new this often at least (it is answered at once when
/// something is).
const NEWS_S: u64 = 15;
/// After the tab was closed: without any phone, and since one was last heard.
const NOBODY_S: u64 = 120;
const QUIET_S: u64 = 300;
const PIECE: usize = 256 * 1024;
/// Left free on the disk.
const SPARE: u64 = 200 * 1024 * 1024;
const TOLD_EVERY: Duration = Duration::from_millis(90);

/// Something the PC has for the phone.
#[derive(Clone, Debug, PartialEq)]
pub struct Offer {
    pub id: u64,
    pub name: String,
    pub size: u64,
    pub what: What,
    pub taken: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum What {
    File(PathBuf),
    Text(String),
}

#[derive(Default)]
struct State {
    /// Counts up with every change a page has to hear of.
    version: u64,
    offers: Vec<Offer>,
    next: u64,
    /// Phones (their cookie) somebody has said yes to.
    welcome: HashSet<String>,
    refused: HashMap<String, u32>,
    /// Questions somebody has to answer, and their answers.
    asks: HashMap<u64, Option<bool>>,
    batches: HashMap<u64, Batch>,
    wrong: HashMap<IpAddr, u32>,
    heard: Option<Instant>,
}

struct Shared {
    token: String,
    host: String,
    to: SocketAddr,
    dir: PathBuf,
    tx: EventSender,
    stopped: AtomicBool,
    /// The tab is on the screen, or phones are remembered.
    open: AtomicBool,
    closed_at: Mutex<Instant>,
    visitors: AtomicUsize,
    moving: AtomicUsize,
    state: Mutex<State>,
    changed: Condvar,
}

/// Closes when dropped.
pub struct Door(Arc<Shared>);

pub fn secret() -> Option<String> {
    let mut b = [0u8; 16];
    unsafe { BCryptGenRandom(None, &mut b, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }.ok().ok()?;
    Some(b.iter().map(|b| format!("{b:02x}")).collect())
}

impl Door {
    /// `token`: that of phones that are remembered, with who was `welcome`.
    pub fn open(at: Ipv4Addr, dir: PathBuf, token: Option<String>, welcome: HashSet<String>, tx: EventSender) -> std::io::Result<Door> {
        let door = PORTS.map(|p| TcpListener::bind((at, p))).find_map(Result::ok).map_or_else(|| TcpListener::bind((at, 0)), Ok)?;
        let to = door.local_addr()?;
        let token = token.or_else(secret).ok_or_else(|| std::io::Error::other("no random numbers"))?;
        let shared = Arc::new(Shared {
            token,
            host: to.to_string(),
            to,
            dir,
            tx,
            stopped: AtomicBool::new(false),
            open: AtomicBool::new(true),
            closed_at: Mutex::new(Instant::now()),
            visitors: AtomicUsize::new(0),
            moving: AtomicUsize::new(0),
            state: Mutex::new(State { welcome, version: 1, ..State::default() }),
            changed: Condvar::new(),
        });
        let s = shared.clone();
        net::spawn("phone-door", move || {
            for visitor in door.incoming() {
                if s.stopped.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(visitor) = visitor else { continue };
                if s.visitors.fetch_add(1, Ordering::SeqCst) >= MOST_VISITORS {
                    s.visitors.fetch_sub(1, Ordering::SeqCst);
                    continue;
                }
                let s = s.clone();
                net::spawn("phone-visitor", move || {
                    if let Err(e) = serve(&s, visitor) {
                        log::debug(&format!("phone: {e}"));
                    }
                    s.visitors.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });
        let s = shared.clone();
        net::spawn("phone-door-idle", move || s.close_when_quiet());
        Ok(Door(shared))
    }

    /// What the QR code says.
    pub fn address(&self) -> String {
        format!("http://{}/{}/", self.0.host, self.0.token)
    }

    pub fn is_at(&self, a: Ipv4Addr) -> bool {
        self.0.to.ip() == IpAddr::V4(a)
    }

    pub fn token(&self) -> &str {
        &self.0.token
    }

    pub fn welcome(&self) -> HashSet<String> {
        self.0.locked().welcome.clone()
    }

    /// The tab is seen, or no longer; `stay`: phones are remembered.
    pub fn watched(&self, on: bool, stay: bool) {
        self.0.open.store(on || stay, Ordering::SeqCst);
        if let Ok(mut at) = self.0.closed_at.lock() {
            *at = Instant::now();
        }
    }

    pub fn answer(&self, ask: u64, yes: bool) {
        let mut s = self.0.locked();
        if let Some(a) = s.asks.get_mut(&ask) {
            *a = Some(yes);
        }
        self.0.changed.notify_all();
    }

    pub fn offers(&self) -> Vec<Offer> {
        self.0.locked().offers.clone()
    }

    /// Gives the phone files; how many of `paths` were none (folders).
    pub fn offer_files(&self, paths: &[String]) -> usize {
        let files: Vec<(PathBuf, u64)> = paths.iter().filter_map(|p| std::fs::metadata(p).ok().filter(|m| m.is_file()).map(|m| (PathBuf::from(p), m.len()))).collect();
        let left = paths.len() - files.len();
        for (path, size) in files {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            self.0.offer(name, size, What::File(path));
        }
        left
    }

    pub fn offer_text(&self, text: String) {
        let name = text.lines().next().unwrap_or_default().chars().take(60).collect();
        self.0.offer(name, text.len() as u64, What::Text(text));
    }

    pub fn take_back(&self, id: u64) {
        self.0.change(|s| s.offers.retain(|o| o.id != id));
    }
}

impl Drop for Door {
    fn drop(&mut self) {
        self.0.close();
    }
}

impl Shared {
    fn locked(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Something pages show has changed.
    fn change(&self, f: impl FnOnce(&mut State)) {
        let mut s = self.locked();
        f(&mut s);
        s.version += 1;
        self.changed.notify_all();
    }

    fn offer(&self, name: String, size: u64, what: What) {
        self.change(|s| {
            // The same file again is not another one.
            s.offers.retain(|o| o.what != what);
            s.next += 1;
            let id = s.next;
            s.offers.insert(0, Offer { id, name, size, what, taken: false });
        });
    }

    fn close(&self) {
        if !self.stopped.swap(true, Ordering::SeqCst) {
            // It waits for a visitor: here is one.
            let _ = TcpStream::connect_timeout(&self.to, Duration::from_millis(200));
            self.changed.notify_all();
        }
    }

    fn close_when_quiet(&self) {
        while !self.stopped.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_secs(3));
            if self.open.load(Ordering::SeqCst) || self.moving.load(Ordering::SeqCst) > 0 {
                continue;
            }
            let since = self.closed_at.lock().map_or(0, |a| a.elapsed().as_secs());
            let heard = self.locked().heard.map(|h| h.elapsed().as_secs());
            if quiet(since, heard) {
                self.close();
                self.tx.send(AppEvent::Send(News::Closed));
            }
        }
    }
}

/// Whether it can close: seconds since the tab was, and since a phone was heard.
fn quiet(since: u64, heard: Option<u64>) -> bool {
    match heard {
        None => since >= NOBODY_S,
        Some(h) => since.min(h) >= QUIET_S,
    }
}

#[derive(Debug, Default, PartialEq)]
struct Request {
    post: bool,
    path: String,
    query: HashMap<String, String>,
    length: u64,
    host: String,
    origin: Option<String>,
    phone: Option<String>,
    /// The first byte wanted, and the last one.
    range: Option<(u64, Option<u64>)>,
}

fn bad(why: &str) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, why)
}

/// "%20" and the like; what isn't UTF-8 is replaced.
fn decoded(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = (b[i] == b'%').then(|| b.get(i + 1..i + 3)).flatten().and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(hex.unwrap_or(b[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn request(from: &mut impl BufRead) -> std::io::Result<Option<Request>> {
    let mut head = from.by_ref().take(MOST_HEAD);
    let mut line = String::new();
    if head.read_line(&mut line)? == 0 {
        return Ok(None);
    }
    let mut parts = line.split_ascii_whitespace();
    let (method, target) = (parts.next().unwrap_or_default().to_string(), parts.next().unwrap_or_default().to_string());
    if !matches!(method.as_str(), "GET" | "POST") {
        return Err(bad("method"));
    }
    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
    let query = query.split('&').filter_map(|q| q.split_once('=')).map(|(k, v)| (k.to_string(), decoded(v))).collect();
    let mut r = Request { post: method == "POST", path: path.to_string(), query, ..Request::default() };
    loop {
        line.clear();
        if head.read_line(&mut line)? == 0 {
            return Err(bad("the head has no end"));
        }
        let Some((name, value)) = line.split_once(':') else { break };
        let value = value.trim();
        match name.to_ascii_lowercase().as_str() {
            "content-length" => r.length = value.parse().map_err(|_| bad("length"))?,
            "host" => r.host = value.into(),
            "origin" => r.origin = Some(value.into()),
            "cookie" => r.phone = value.split(';').filter_map(|c| c.trim().strip_prefix("hp=")).find(|c| c.len() == 32 && c.bytes().all(|b| b.is_ascii_hexdigit())).map(String::from),
            "range" => r.range = value.strip_prefix("bytes=").and_then(|v| v.split_once('-')).and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()))),
            "transfer-encoding" => return Err(bad("chunks")),
            _ => {}
        }
    }
    Ok(Some(r))
}

/// The same time for every wrong secret.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |all, (a, b)| all | (a ^ b)) == 0
}

fn from_home(ip: IpAddr) -> bool {
    matches!(ip, IpAddr::V4(v) if v.is_private() || v.is_link_local() || v.is_loopback())
}

const COMMON: &str = "Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n";

fn say(out: &mut TcpStream, status: &str, kind: &str, more: &str, body: &[u8]) -> std::io::Result<()> {
    out.write_all(format!("HTTP/1.1 {status}\r\nContent-Type: {kind}; charset=utf-8\r\nContent-Length: {}\r\n{COMMON}{more}\r\n", body.len()).as_bytes())?;
    out.write_all(body)
}

fn say_json(out: &mut TcpStream, status: &str, v: &Value) -> std::io::Result<()> {
    say(out, status, "application/json", "", v.to_string().as_bytes())
}

const OLD: &str = "<!doctype html><html lang=\"id\"><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width\"><title>Scan ulang</title><body style=\"font:18px/1.5 system-ui;padding:32px\"><h1>Halaman ini udah nggak berlaku</h1><p>Buka tab HP di PixelPerch, terus scan QR yang baru.</p>";

fn serve(s: &Shared, visitor: TcpStream) -> std::io::Result<()> {
    let ip = visitor.peer_addr()?.ip();
    if !from_home(ip) || s.locked().wrong.get(&ip).is_some_and(|w| *w >= MOST_WRONG) {
        return Ok(());
    }
    visitor.set_read_timeout(Some(Duration::from_secs(30)))?;
    visitor.set_write_timeout(Some(Duration::from_secs(60)))?;
    let mut out = visitor.try_clone()?;
    let mut from = BufReader::with_capacity(PIECE, visitor);
    let Some(r) = request(&mut from)? else { return Ok(()) };
    let mut way = r.path.trim_start_matches('/').splitn(2, '/');
    let (token, rest) = (way.next().unwrap_or_default(), way.next());
    // By this address only: a web page that found it by another name gets
    // nothing, nor does one that isn't ours.
    if r.host != s.host || r.origin.as_ref().is_some_and(|o| *o != format!("http://{}", s.host)) {
        return say(&mut out, "403 Forbidden", "text/plain", "", b"");
    }
    let Some(rest) = rest.filter(|_| same(token, &s.token)) else {
        // Browsers ask for this one by themselves.
        if token != "favicon.ico" {
            *s.locked().wrong.entry(ip).or_default() += 1;
        }
        return say(&mut out, "404 Not Found", "text/html", "", OLD.as_bytes());
    };
    let first = {
        let mut st = s.locked();
        let first = st.heard.is_none();
        st.heard = Some(Instant::now());
        first
    };
    if first {
        s.tx.send(AppEvent::Send(News::Came));
    }
    if rest.is_empty() && !r.post {
        return page(&r, &mut out, &s.token);
    }
    // The page gave it one.
    let Some(phone) = &r.phone else { return say_json(&mut out, "403 Forbidden", &json!({"ok": false, "why": "stop"})) };
    match (r.post, rest) {
        (false, "state") => news(s, &r, &mut out),
        (false, g) if g.starts_with("get/") => give(s, &r, g[4..].split('/').next().unwrap_or_default(), &mut out),
        (true, "ask") => ask(s, phone, &words(&mut from, &r)?, &mut out),
        (true, "text") => {
            let v = words(&mut from, &r)?;
            let text = v["text"].as_str().filter(|t| !t.trim().is_empty());
            let ok = s.locked().welcome.contains(phone) && text.is_some();
            if let Some(t) = text.filter(|_| ok) {
                s.tx.send(AppEvent::Send(News::Text(t.to_string())));
            }
            say_json(&mut out, "200 OK", &json!({"ok": ok}))
        }
        (true, "up") => receive(s, phone, &r, &mut from, &mut out),
        _ => say(&mut out, "404 Not Found", "text/plain", "", b""),
    }
}

fn page(r: &Request, out: &mut TcpStream, token: &str) -> std::io::Result<()> {
    let (Some(nonce), Some(new)) = (secret(), secret()) else { return Err(bad("no random numbers")) };
    let id = r.phone.clone().unwrap_or(new);
    let more = format!(
        "Set-Cookie: hp={id}; Path=/{token}/; Max-Age=31536000; HttpOnly; SameSite=Strict\r\nContent-Security-Policy: default-src 'none'; style-src 'nonce-{nonce}'; script-src 'nonce-{nonce}'; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'\r\n"
    );
    say(out, "200 OK", "text/html", &more, include_str!("page.html").replace("@NONCE@", &nonce).as_bytes())
}

/// A short body as JSON.
fn words(from: &mut impl Read, r: &Request) -> std::io::Result<Value> {
    if r.length > MOST_WORDS as u64 {
        return Err(bad("too long"));
    }
    let mut b = vec![0; r.length as usize];
    from.read_exact(&mut b)?;
    serde_json::from_slice(&b).map_err(|_| bad("no JSON"))
}

/// What the PC offers, as soon as it differs from what the page has.
fn news(s: &Shared, r: &Request, out: &mut TcpStream) -> std::io::Result<()> {
    let has: u64 = r.query.get("v").and_then(|v| v.parse().ok()).unwrap_or(0);
    let st = s.locked();
    let (mut st, _) = s.changed.wait_timeout_while(st, Duration::from_secs(NEWS_S), |st| st.version == has && !s.stopped.load(Ordering::SeqCst)).unwrap_or_else(PoisonError::into_inner);
    st.heard = Some(Instant::now());
    let offers: Vec<Value> = st
        .offers
        .iter()
        .map(|o| match &o.what {
            What::File(_) => json!({"id": o.id, "name": o.name, "size": o.size}),
            What::Text(t) => json!({"id": o.id, "text": t}),
        })
        .collect();
    let v = json!({"v": st.version, "offers": offers});
    drop(st);
    say_json(out, "200 OK", &v)
}

/// May this phone send? Whoever is at the PC says so, once.
fn ask(s: &Shared, phone: &str, v: &Value, out: &mut TcpStream) -> std::io::Result<()> {
    let (files, bytes) = (v["n"].as_u64().unwrap_or(0).min(100_000) as u32, v["bytes"].as_u64().unwrap_or(0));
    let no = |why: &str| json!({"ok": false, "why": why});
    if files > 0 && room(&s.dir).is_some_and(|r| r < bytes.saturating_add(SPARE)) {
        return say_json(out, "200 OK", &no("full"));
    }
    let (mut st, id) = {
        let mut st = s.locked();
        st.next += 1;
        let id = st.next;
        (st, id)
    };
    if !st.welcome.contains(phone) {
        if st.refused.get(phone).is_some_and(|r| *r >= MOST_REFUSED) {
            drop(st);
            return say_json(out, "200 OK", &no("no"));
        }
        st.asks.insert(id, None);
        drop(st);
        s.tx.send(AppEvent::Send(News::Asked { id, files, bytes }));
        let waits = s.changed.wait_timeout_while(s.locked(), Duration::from_secs(ANSWER_S), |st| st.asks.get(&id) == Some(&None) && !s.stopped.load(Ordering::SeqCst));
        st = waits.unwrap_or_else(PoisonError::into_inner).0;
        match st.asks.remove(&id).flatten() {
            Some(true) => {
                st.welcome.insert(phone.to_string());
                s.tx.send(AppEvent::Send(News::Welcomed));
            }
            said => {
                if said.is_some() {
                    *st.refused.entry(phone.to_string()).or_default() += 1;
                }
                drop(st);
                s.tx.send(AppEvent::Send(News::Unasked(id)));
                return say_json(out, "200 OK", &no(if said.is_some() { "no" } else { "late" }));
            }
        }
    }
    if files > 0 {
        st.batches.insert(id, Batch { id, files, bytes, ..Batch::default() });
    }
    drop(st);
    say_json(out, "200 OK", &json!({"ok": true, "batch": id}))
}

/// Free bytes where files go.
fn room(dir: &Path) -> Option<u64> {
    let there = dir.ancestors().find(|d| d.is_dir())?;
    let mut free = 0;
    unsafe { GetDiskFreeSpaceExW(&HSTRING::from(there.as_os_str()), Some(&mut free), None, None) }.ok()?;
    Some(free)
}

/// A file's name as a phone gave it, made fit for this PC: only a name, no way
/// to another folder, and nothing that makes it look like another kind of file.
pub fn clean_name(name: &str) -> String {
    const MOST: usize = 150;
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let turns = |c: char| matches!(c, '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}');
    let plain: String = last.chars().filter(|c| !turns(*c) && !c.is_control()).map(|c| if "<>:\"|?*".contains(c) { '_' } else { c }).collect();
    let plain = plain.trim().trim_end_matches(['.', ' ']);
    let (stem, ending) = match plain.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() && e.chars().count() <= 12 => (s, format!(".{e}")),
        _ => (plain, String::new()),
    };
    let stem: String = stem.chars().take(MOST).collect();
    let device = plain.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&device.as_str())
        || (device.chars().count() == 4 && (device.starts_with("COM") || device.starts_with("LPT")) && device.ends_with(|c: char| c.is_ascii_digit() || "¹²³".contains(c)));
    match (stem.is_empty(), reserved) {
        (true, _) => format!("file{ending}"),
        (_, true) => format!("_{stem}{ending}"),
        _ => format!("{stem}{ending}"),
    }
}

/// Makes a new, empty file for `name` in `dir`: "a (2).jpg" when "a.jpg" is there.
fn new_file(dir: &Path, name: &str) -> std::io::Result<PathBuf> {
    let (stem, ending) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, format!(".{e}")),
        _ => (name, String::new()),
    };
    for n in 1..10_000 {
        let at = dir.join(if n == 1 { name.to_string() } else { format!("{stem} ({n}){ending}") });
        match File::options().write(true).create_new(true).open(&at) {
            Ok(_) => return Ok(at),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            // A folder of that name.
            Err(_) if at.exists() => {}
            Err(e) => return Err(e),
        }
    }
    Err(bad("too many of that name"))
}

/// Counts what is on its way, and tells the tab.
struct Moving<'a> {
    s: &'a Shared,
    batch: u64,
    told: Instant,
}

impl Moving<'_> {
    fn tell(&mut self, now: bool, f: impl FnOnce(&mut Batch)) {
        let mut st = self.s.locked();
        let Some(b) = st.batches.get_mut(&self.batch) else { return };
        f(b);
        if now || self.told.elapsed() >= TOLD_EVERY {
            self.told = Instant::now();
            let b = b.clone();
            st.heard = Some(self.told);
            drop(st);
            self.s.tx.send(AppEvent::Send(News::Moves(b)));
        }
    }
}

impl Drop for Moving<'_> {
    fn drop(&mut self) {
        self.s.moving.fetch_sub(1, Ordering::SeqCst);
    }
}

fn receive(s: &Shared, phone: &str, r: &Request, from: &mut impl Read, out: &mut TcpStream) -> std::io::Result<()> {
    let batch: u64 = r.query.get("b").and_then(|b| b.parse().ok()).unwrap_or(0);
    let may = {
        let st = s.locked();
        st.welcome.contains(phone) && st.batches.get(&batch).is_some_and(|b| b.done < b.files)
    };
    if !may {
        return say(out, "403 Forbidden", "text/plain", "", b"");
    }
    if room(&s.dir).is_some_and(|free| free < r.length.saturating_add(SPARE)) {
        return say(out, "507 Insufficient Storage", "text/plain", "", b"");
    }
    s.moving.fetch_add(1, Ordering::SeqCst);
    let mut m = Moving { s, batch, told: Instant::now() - TOLD_EVERY };
    let name = clean_name(r.query.get("name").map_or("", String::as_str));
    match store(s, &name, r.length, from, &mut m) {
        Ok(at) => {
            m.tell(true, |b| {
                b.done += 1;
                b.last = Some(at);
            });
            say_json(out, "200 OK", &json!({"ok": true}))
        }
        Err(e) => {
            m.tell(true, |b| b.cut = true);
            Err(e)
        }
    }
}

/// Written beside its place first, so that half a file never looks whole.
fn store(s: &Shared, name: &str, length: u64, from: &mut impl Read, m: &mut Moving) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(&s.dir)?;
    let half = s.dir.join(format!("{}.sebagian", secret().ok_or_else(|| bad("no random numbers"))?));
    let copied = (|| {
        let mut to = File::options().write(true).create_new(true).open(&half)?;
        let mut piece = vec![0u8; PIECE];
        let mut left = length;
        while left > 0 {
            if s.stopped.load(Ordering::SeqCst) {
                return Err(bad("closed"));
            }
            let most = left.min(PIECE as u64) as usize;
            let n = from.read(&mut piece[..most])?;
            if n == 0 {
                return Err(bad("it ends too soon"));
            }
            to.write_all(&piece[..n])?;
            left -= n as u64;
            m.tell(false, |b| b.got += n as u64);
        }
        to.flush()
    })();
    let done = copied.and_then(|()| {
        let at = new_file(&s.dir, name)?;
        // Its place was made by us a moment ago, and is empty.
        std::fs::rename(&half, &at).inspect_err(|_| {
            let _ = std::fs::remove_file(&at);
        })?;
        Ok(at)
    });
    match &done {
        // As for anything from outside: Windows asks before it runs a program.
        Ok(at) => {
            let mut mark = at.clone().into_os_string();
            mark.push(":Zone.Identifier");
            let _ = std::fs::write(mark, "[ZoneTransfer]\r\nZoneId=3\r\n");
        }
        Err(_) => {
            let _ = std::fs::remove_file(&half);
        }
    }
    done
}

fn kind_of(name: &str) -> &'static str {
    match name.rsplit('.').next().unwrap_or_default().to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "heic" => "image/heic",
        "mp4" => "video/mp4",
        "mov" => "video/quicktime",
        "mp3" => "audio/mpeg",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        _ => "application/octet-stream",
    }
}

fn encoded(name: &str) -> String {
    name.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { char::from(b).to_string() } else { format!("%{b:02X}") }).collect()
}

/// Which bytes of `size` are asked for; None: none that are there.
fn span(range: Option<(u64, Option<u64>)>, size: u64) -> Option<(u64, u64)> {
    match range {
        None => Some((0, size)),
        Some((a, b)) => {
            let end = b.map_or(size, |b| b.saturating_add(1).min(size));
            (a < end).then_some((a, end))
        }
    }
}

fn give(s: &Shared, r: &Request, id: &str, out: &mut TcpStream) -> std::io::Result<()> {
    let offer = id.parse::<u64>().ok().and_then(|id| s.locked().offers.iter().find(|o| o.id == id).cloned());
    let Some((offer, path)) = offer.and_then(|o| match o.what.clone() {
        What::File(p) => Some((o, p)),
        What::Text(_) => None,
    }) else {
        return say(out, "404 Not Found", "text/plain", "", b"");
    };
    // It may have changed or gone since.
    let Ok(mut file) = File::open(&path) else { return say(out, "404 Not Found", "text/plain", "", b"") };
    let size = file.metadata()?.len();
    let Some((a, b)) = span(r.range, size) else { return say(out, "416 Range Not Satisfiable", "text/plain", &format!("Content-Range: bytes */{size}\r\n"), b"") };
    let (status, part) = if r.range.is_some() { ("206 Partial Content", format!("Content-Range: bytes {a}-{}/{size}\r\n", b - 1)) } else { ("200 OK", String::new()) };
    out.write_all(
        format!(
            "HTTP/1.1 {status}\r\nContent-Type: {}\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nContent-Disposition: attachment; filename*=UTF-8''{}\r\n{part}{COMMON}\r\n",
            kind_of(&offer.name),
            b - a,
            encoded(&offer.name)
        )
        .as_bytes(),
    )?;
    file.seek(SeekFrom::Start(a))?;
    s.moving.fetch_add(1, Ordering::SeqCst);
    let sent = std::io::copy(&mut file.take(b - a), out);
    s.moving.fetch_sub(1, Ordering::SeqCst);
    if sent? == b - a && b == size {
        // The page needn't draw anything for that.
        if let Some(o) = s.locked().offers.iter_mut().find(|o| o.id == offer.id) {
            o.taken = true;
        }
        s.tx.send(AppEvent::Send(News::Taken));
    }
    Ok(())
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::sync::mpsc::Receiver;

    /// On this PC alone, where Windows' firewall asks nobody.
    pub fn open(name: &str) -> (Door, Receiver<AppEvent>, PathBuf) {
        let dir = std::env::temp_dir().join(format!("pixelperch-hp-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (tx, rx) = EventSender::new(Default::default());
        (Door::open(Ipv4Addr::LOCALHOST, dir.clone(), None, HashSet::new(), tx).unwrap(), rx, dir)
    }

    /// Sends one request; the answer's head and body.
    fn call(d: &Door, method: &str, rest: &str, more: &str, body: &[u8]) -> (String, Vec<u8>) {
        raw(d, &format!("{method} /{}/{rest} HTTP/1.1\r\nHost: {}\r\n{more}Content-Length: {}\r\n\r\n", d.0.token, d.0.host, body.len()), body)
    }

    fn raw(d: &Door, head: &str, body: &[u8]) -> (String, Vec<u8>) {
        let mut c = TcpStream::connect(d.0.to).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        c.write_all(head.as_bytes()).unwrap();
        let _ = c.write_all(body);
        let mut all = Vec::new();
        let _ = c.read_to_end(&mut all);
        let at = all.windows(4).position(|w| w == b"\r\n\r\n").map_or(all.len(), |i| i + 4);
        (String::from_utf8_lossy(&all[..at]).into_owned(), all[at..].to_vec())
    }

    const PHONE: &str = "Cookie: hp=0123456789abcdef0123456789abcdef\r\n";

    /// Asks, with somebody at the PC who says `yes`.
    fn asked(d: &Door, rx: &Receiver<AppEvent>, yes: bool, body: &str) -> Value {
        std::thread::scope(|t| {
            let a = t.spawn(|| call(d, "POST", "ask", PHONE, body.as_bytes()));
            while !a.is_finished() {
                if let Ok(AppEvent::Send(News::Asked { id, .. })) = rx.recv_timeout(Duration::from_millis(50)) {
                    d.answer(id, yes);
                }
            }
            serde_json::from_slice(&a.join().unwrap().1).unwrap()
        })
    }

    #[test]
    fn names_from_a_phone_lead_nowhere_else() {
        for (given, kept) in [
            ("IMG_1.jpg", "IMG_1.jpg"), ("../../Windows/x.dll", "x.dll"), ("C:\\a\\b.txt", "b.txt"), ("a:b.txt", "a_b.txt"), ("foto?.png ", "foto_.png"), ("x.txt...", "x.txt"),
            ("..", "file"), ("", "file"), (".jpg", ".jpg"), ("con", "_con"), ("NUL.txt", "_NUL.txt"), ("com1.jpg", "_com1.jpg"), ("console.txt", "console.txt"),
            ("gambar\u{202E}gpj.exe", "gambargpj.exe"), ("a\r\nb.txt", "ab.txt"), ("Foto Ibu ❤.heic", "Foto Ibu ❤.heic"),
        ] {
            assert_eq!(clean_name(given), kept, "{given:?}");
        }
        let long = clean_name(&format!("{}.jpeg", "é".repeat(400)));
        assert!(long.ends_with(".jpeg") && long.chars().count() == 155);
    }

    #[test]
    fn nobody_gets_in_without_the_whole_address() {
        let (d, _rx, dir) = open("door");
        let host = format!("Host: {}\r\n", d.0.host);
        let status = |head: String| raw(&d, &head, b"").0.lines().next().unwrap_or_default().to_string();
        assert!(call(&d, "GET", "", "", b"").0.starts_with("HTTP/1.1 200"));
        assert!(status(format!("GET / HTTP/1.1\r\n{host}\r\n")).contains("404"));
        assert!(status(format!("GET /{}/ HTTP/1.1\r\n{host}\r\n", "0".repeat(32))).contains("404"));
        let way = format!("/{}/", d.0.token);
        assert!(status(format!("GET {way} HTTP/1.1\r\nHost: evil.example\r\n\r\n")).contains("403"), "found by another name");
        assert!(status(format!("GET {way}state HTTP/1.1\r\n{host}{PHONE}Origin: http://evil.example\r\n\r\n")).contains("403"), "another page asks");
        assert!(status(format!("GET {way}state HTTP/1.1\r\n{host}\r\n")).contains("403"), "without the page's cookie");
        assert!(status(format!("DELETE {way} HTTP/1.1\r\n{host}\r\n")).is_empty());
        // Whoever tries on and on isn't answered any more.
        (0..MOST_WRONG).for_each(|_| drop(status(format!("GET /x/ HTTP/1.1\r\n{host}\r\n"))));
        assert!(status(format!("GET {way} HTTP/1.1\r\n{host}\r\n")).is_empty());
        assert!(!dir.exists(), "nothing was written");
    }

    #[test]
    fn a_file_comes_only_after_a_yes_and_never_over_another() {
        let (d, rx, dir) = open("files");
        assert!(call(&d, "POST", "up?b=1&name=a.txt", PHONE, b"x").0.contains("403"), "nobody was asked");
        assert_eq!(asked(&d, &rx, false, r#"{"n":1,"bytes":5}"#), json!({"ok": false, "why": "no"}));
        assert!(!dir.exists());
        let a = asked(&d, &rx, true, r#"{"n":3,"bytes":9}"#);
        let b = a["batch"].as_u64().unwrap();
        let other = PHONE.replace("0123", "9999");
        assert!(call(&d, "POST", &format!("up?b={b}&name=a.txt"), &other, b"x").0.contains("403"), "another phone was not meant");
        for (body, at) in [(b"one", "a.txt"), (b"two", "a (2).txt"), (b"six", "a (3).txt")] {
            assert!(call(&d, "POST", &format!("up?b={b}&name=..%2F..%2Fa.txt"), PHONE, body).0.contains("200"));
            assert_eq!(std::fs::read(dir.join(at)).unwrap(), body);
        }
        assert!(call(&d, "POST", &format!("up?b={b}&name=b.txt"), PHONE, b"x").0.contains("403"), "more than it said");
        let mark = std::fs::read_to_string(dir.join("a.txt:Zone.Identifier")).unwrap();
        assert!(mark.contains("ZoneId=3"), "Windows knows that it came from outside");
        // Welcome now: it isn't asked about again.
        let again: Value = serde_json::from_slice(&call(&d, "POST", "ask", PHONE, br#"{"n":1,"bytes":4}"#).1).unwrap();
        assert_eq!(again["ok"], true);
        let last = rx.try_iter().filter_map(|e| if let AppEvent::Send(News::Moves(b)) = e { Some(b) } else { None }).last().unwrap();
        assert_eq!((last.done, last.files, last.got, last.cut), (3, 3, 9, false));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn half_a_file_is_not_kept() {
        let (d, rx, dir) = open("half");
        let b = asked(&d, &rx, true, r#"{"n":1,"bytes":100}"#)["batch"].as_u64().unwrap();
        let mut c = TcpStream::connect(d.0.to).unwrap();
        c.write_all(format!("POST /{}/up?b={b}&name=a.bin HTTP/1.1\r\nHost: {}\r\n{PHONE}Content-Length: 100\r\n\r\nonly this", d.0.token, d.0.host).as_bytes()).unwrap();
        drop(c);
        let cut = std::iter::from_fn(|| rx.recv_timeout(Duration::from_secs(3)).ok()).find_map(|e| if let AppEvent::Send(News::Moves(b)) = e { b.cut.then_some(b.done) } else { None });
        assert_eq!(cut, Some(0));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn what_the_pc_offers_is_heard_at_once_and_can_be_fetched() {
        let (d, rx, dir) = open("offers");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("Tugas akhir.pdf");
        std::fs::write(&file, b"0123456789").unwrap();
        let first: Value = serde_json::from_slice(&call(&d, "GET", "state?v=0", PHONE, b"").1).unwrap();
        assert_eq!(first["offers"], json!([]));
        let from = Instant::now();
        let heard: Value = std::thread::scope(|t| {
            let w = t.spawn(|| call(&d, "GET", &format!("state?v={}", first["v"]), PHONE, b""));
            std::thread::sleep(Duration::from_millis(200));
            assert_eq!(d.offer_files(&[file.to_string_lossy().into_owned(), dir.to_string_lossy().into_owned()]), 1, "a folder is no file");
            serde_json::from_slice(&w.join().unwrap().1).unwrap()
        });
        assert!(from.elapsed() < Duration::from_secs(3));
        let o = &heard["offers"][0];
        assert_eq!((o["name"].as_str(), o["size"].as_u64()), (Some("Tugas akhir.pdf"), Some(10)));
        assert!(!heard.to_string().contains("pixelperch-hp"), "where it is on the PC is nobody's business");
        let get = |more: &str| call(&d, "GET", &format!("get/{}/x.pdf", o["id"]), &format!("{PHONE}{more}"), b"");
        let (head, body) = get("");
        assert!(head.contains("attachment; filename*=UTF-8''Tugas%20akhir.pdf") && body == b"0123456789", "{head}");
        let (head, body) = get("Range: bytes=4-6\r\n");
        assert!(head.contains("206") && head.contains("bytes 4-6/10") && body == b"456", "{head}");
        assert!(get("Range: bytes=10-\r\n").0.contains("416"));
        std::thread::sleep(Duration::from_millis(100));
        assert!(d.offers()[0].taken && rx.try_iter().any(|e| matches!(e, AppEvent::Send(News::Taken))));
        d.take_back(o["id"].as_u64().unwrap());
        assert!(get("").0.contains("404"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn words_come_only_from_a_phone_that_is_welcome() {
        let (d, rx, _) = open("words");
        let send = || serde_json::from_slice::<Value>(&call(&d, "POST", "text", PHONE, r#"{"text":"halo\nhttps://a.b"}"#.as_bytes()).1).unwrap()["ok"].clone();
        assert_eq!(send(), false);
        assert_eq!(asked(&d, &rx, true, r#"{"n":0,"bytes":0}"#)["ok"], true);
        assert_eq!(send(), true);
        assert!(rx.try_iter().any(|e| matches!(e, AppEvent::Send(News::Text(t)) if t == "halo\nhttps://a.b")));
    }

    #[test]
    fn it_closes_by_itself_once_nobody_is_there() {
        assert!(!quiet(NOBODY_S - 1, None) && quiet(NOBODY_S, None));
        assert!(!quiet(9999, Some(10)), "a phone still has the page open");
        assert!(!quiet(10, Some(9999)) && quiet(QUIET_S, Some(QUIET_S)));
        let (d, _rx, _) = open("close");
        let (to, way) = (d.0.to, format!("GET /{}/ HTTP/1.1\r\nHost: {}\r\n\r\n", d.0.token, d.0.host));
        drop(d);
        std::thread::sleep(Duration::from_millis(100));
        // Another test may have opened its own door there by now.
        if let Ok(mut c) = TcpStream::connect_timeout(&to, Duration::from_millis(300)) {
            let mut said = String::new();
            let _ = c.write_all(way.as_bytes()).and_then(|()| c.read_to_string(&mut said));
            assert!(!said.contains("200 OK"), "{said}");
        }
    }

    #[test]
    fn parts_of_a_file_are_counted_right() {
        assert_eq!([span(None, 10), span(Some((0, Some(0))), 10), span(Some((4, None)), 10), span(Some((4, Some(99))), 10), span(Some((10, None)), 10), span(None, 0)], [Some((0, 10)), Some((0, 1)), Some((4, 10)), Some((4, 10)), None, Some((0, 0))]);
    }

    /// Stands for a while on this PC alone and says yes to everything, for a
    /// browser to try the page: its address goes into NP_ADDRESS (a file).
    #[test]
    #[ignore = "waits for a browser"]
    fn live_door() {
        let (d, rx, dir) = open("live");
        d.offer_text("Kode WiFi: contoh-123".into());
        let file = std::env::temp_dir().join("Tugas contoh.pdf");
        std::fs::write(&file, vec![7u8; 300_000]).unwrap();
        d.offer_files(&[file.to_string_lossy().into_owned()]);
        std::fs::write(std::env::var("NP_ADDRESS").unwrap(), format!("{}\n{}", d.address(), dir.display())).unwrap();
        let until = Instant::now() + Duration::from_secs(25);
        while Instant::now() < until {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(AppEvent::Send(News::Asked { id, files, bytes })) => {
                    println!("asked: {files} files, {bytes} bytes");
                    std::thread::sleep(Duration::from_millis(900));
                    d.answer(id, true);
                }
                Ok(AppEvent::Send(News::Text(t))) => println!("text: {t}"),
                Ok(AppEvent::Send(News::Moves(b))) if b.done == b.files => println!("got: {b:?}"),
                Ok(AppEvent::Send(News::Taken)) => println!("taken"),
                _ => {}
            }
        }
        let _ = std::fs::remove_file(file);
    }
}
