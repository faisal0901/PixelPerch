//! How many frames a second the app in front shows. Windows reports every
//! frame handed over for the screen (ETW, what Intel's PresentMon reads too),
//! so nothing is put into the game, which anti-cheat programs would mind.
//! Windows lets only administrators and the group "Performance Log Users"
//! listen: `allow` puts the user into that group, once, after they asked.

use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;

use windows::Win32::Foundation::{CloseHandle, ERROR_ACCESS_DENIED, ERROR_SUCCESS, HANDLE, HLOCAL, LocalFree};
use windows::Win32::NetworkManagement::NetManagement::{LOCALGROUP_MEMBERS_INFO_0, MAX_PREFERRED_LENGTH, NetApiBufferFree, NetLocalGroupAddMembers, NetLocalGroupGetMembers};
use windows::Win32::Security::Authorization::{ConvertSidToStringSidW, ConvertStringSidToSidW};
use windows::Win32::Security::{CreateWellKnownSid, EqualSid, GetTokenInformation, LookupAccountSidW, PSID, SID_NAME_USE, TOKEN_QUERY, TOKEN_USER, TokenUser, WinBuiltinPerfLoggingUsersSid};
use windows::Win32::System::Diagnostics::Etw::{
    CONTROLTRACE_HANDLE, CloseTrace, ControlTraceW, ENABLE_TRACE_PARAMETERS, ENABLE_TRACE_PARAMETERS_VERSION_2, EVENT_CONTROL_CODE_ENABLE_PROVIDER, EVENT_FILTER_DESCRIPTOR,
    EVENT_FILTER_TYPE_EVENT_ID, EVENT_RECORD, EVENT_TRACE_CONTROL_STOP, EVENT_TRACE_LOGFILEW, EVENT_TRACE_PROPERTIES, EVENT_TRACE_REAL_TIME_MODE, EnableTraceEx2, OpenTraceW,
    PROCESS_TRACE_MODE_EVENT_RECORD, PROCESS_TRACE_MODE_REAL_TIME, PROCESSTRACE_HANDLE, ProcessTrace, StartTraceW, WNODE_FLAG_TRACED_GUID,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
use windows::core::{GUID, HSTRING, PCWSTR, PWSTR};

use crate::log;

/// Windows keeps a session after its program has crashed; under one name the
/// next start finds and ends it.
const SESSION: &str = "PixelPerch FPS";
const SECOND: i64 = 10_000_000;
/// Windows hands events over about once a second.
const STALE: i64 = 3 * SECOND;
const NO_TRACE: u64 = u64::MAX;

/// Who reported a frame, the surest first: one frame of a DirectX game is
/// told by DXGI and by the kernel, and must count once.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Source {
    Dxgi,
    D3d9,
    /// Vulkan and OpenGL are heard of only here.
    Kernel,
}

const SOURCES: [Source; 3] = [Source::Dxgi, Source::D3d9, Source::Kernel];

impl Source {
    /// Its provider, the kind of events asked for, and their numbers. From
    /// Windows' own list: `(Get-WinEvent -ListProvider Microsoft-Windows-DXGI).Events`.
    fn asks(self) -> (GUID, u64, &'static [u16]) {
        match self {
            // Present, and PresentMultiplaneOverlay.
            Source::Dxgi => (GUID::from_u128(0xca11c036_0102_4a2d_a6ad_f03cfed5d3c9), 0x2, &[42, 55]),
            Source::D3d9 => (GUID::from_u128(0x783aca0a_790e_4d7f_8451_aa850511c6b9), 0x2, &[1]),
            Source::Kernel => (GUID::from_u128(0x802ec45a_1e99_4b83_9920_87c98277ba9d), 0x800_0000, &[184]),
        }
    }
}

/// When each program handed its last frames over.
#[derive(Default)]
struct Frames(HashMap<(u32, Source), VecDeque<i64>>);

impl Frames {
    fn add(&mut self, pid: u32, from: Source, at: i64) {
        let q = self.0.entry((pid, from)).or_default();
        q.push_back(at);
        while q.front().is_some_and(|t| at - t > SECOND) {
            q.pop_front();
        }
    }

    /// Frames a second of `pid` over its last second.
    fn rate(&self, pid: u32, now: i64) -> Option<f32> {
        SOURCES.iter().find_map(|s| {
            let q = self.0.get(&(pid, *s))?;
            let (first, last) = (*q.front()?, *q.back()?);
            (now - last < STALE && last > first).then(|| ((q.len() - 1) as f64 * SECOND as f64 / (last - first) as f64) as f32)
        })
    }

    fn forget_old(&mut self, now: i64) {
        self.0.retain(|_, q| q.back().is_some_and(|t| now - t < STALE));
    }
}

/// Why there is no number, if so.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Access {
    #[default]
    Allowed,
    /// The user isn't in the group.
    Ask,
    /// They are, but Windows looks at groups only when signing in.
    SignIn,
    /// Windows didn't start it for another reason.
    Failed,
}

/// Only one at a time: a second one would end the first one's session.
static ONE: Mutex<()> = Mutex::new(());

/// Listens while it is there.
pub struct Counter {
    session: CONTROLTRACE_HANDLE,
    trace: PROCESSTRACE_HANDLE,
    reader: Option<JoinHandle<()>>,
    /// Boxed: Windows is given its address.
    frames: Box<Mutex<Frames>>,
    _one: MutexGuard<'static, ()>,
}

/// The session's settings with room for its name behind them.
#[repr(C)]
struct Session {
    settings: EVENT_TRACE_PROPERTIES,
    name: [u16; 64],
}

fn session() -> Session {
    let mut s = Session { settings: EVENT_TRACE_PROPERTIES::default(), name: [0; 64] };
    s.settings.Wnode.BufferSize = size_of::<Session>() as u32;
    s.settings.Wnode.Flags = WNODE_FLAG_TRACED_GUID;
    // Times from the clock with fine steps; they arrive as file times.
    s.settings.Wnode.ClientContext = 1;
    s.settings.LogFileMode = EVENT_TRACE_REAL_TIME_MODE;
    s.settings.FlushTimer = 1;
    s.settings.LoggerNameOffset = std::mem::offset_of!(Session, name) as u32;
    s
}

fn end(handle: CONTROLTRACE_HANDLE, name: PCWSTR) {
    let mut s = session();
    unsafe {
        let _ = ControlTraceW(handle, name, (&raw mut s).cast(), EVENT_TRACE_CONTROL_STOP);
    }
}

unsafe extern "system" fn on_event(record: *mut EVENT_RECORD) {
    unsafe {
        let r = &*record;
        let frames = &*(r.UserContext as *const Mutex<Frames>);
        let id = r.EventHeader.EventDescriptor.Id;
        let Some(from) = SOURCES.into_iter().find(|s| {
            let (provider, _, ids) = s.asks();
            provider == r.EventHeader.ProviderId && ids.contains(&id)
        }) else {
            return;
        };
        frames.lock().unwrap_or_else(PoisonError::into_inner).add(r.EventHeader.ProcessId, from, r.EventHeader.TimeStamp);
    }
}

impl Counter {
    pub fn start() -> Result<Counter, Access> {
        let one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
        let name = HSTRING::from(SESSION);
        end(CONTROLTRACE_HANDLE::default(), PCWSTR(name.as_ptr()));
        let mut s = session();
        let mut handle = CONTROLTRACE_HANDLE::default();
        let started = unsafe { StartTraceW(&mut handle, &name, (&raw mut s).cast()) };
        if started == ERROR_ACCESS_DENIED {
            return Err(if in_group() { Access::SignIn } else { Access::Ask });
        }
        if started != ERROR_SUCCESS {
            log::debug(&format!("fps: no session ({})", started.0));
            return Err(Access::Failed);
        }
        // From here on, dropping it ends the session.
        let mut c = Counter { session: handle, trace: PROCESSTRACE_HANDLE { Value: NO_TRACE }, reader: None, frames: Box::default(), _one: one };
        for source in SOURCES {
            c.listen_to(source);
        }
        let mut file = EVENT_TRACE_LOGFILEW { LoggerName: PWSTR(name.as_ptr() as *mut u16), Context: (&raw const *c.frames) as *mut c_void, ..Default::default() };
        file.Anonymous1.ProcessTraceMode = PROCESS_TRACE_MODE_REAL_TIME | PROCESS_TRACE_MODE_EVENT_RECORD;
        file.Anonymous2.EventRecordCallback = Some(on_event);
        c.trace = unsafe { OpenTraceW(&mut file) };
        if c.trace.Value == NO_TRACE {
            log::debug("fps: the session can't be read");
            return Err(Access::Failed);
        }
        let trace = c.trace.Value;
        // Returns once the session has ended.
        c.reader = std::thread::Builder::new()
            .name("fps".into())
            .spawn(move || unsafe {
                let _ = ProcessTrace(&[PROCESSTRACE_HANDLE { Value: trace }], None, None);
            })
            .ok();
        Ok(c)
    }

    fn listen_to(&self, source: Source) {
        let (provider, keyword, ids) = source.asks();
        // EVENT_FILTER_EVENT_ID: only these events are made at all.
        let filter: Vec<u16> = [1, ids.len() as u16].into_iter().chain(ids.iter().copied()).collect();
        let mut which = EVENT_FILTER_DESCRIPTOR { Ptr: filter.as_ptr() as u64, Size: size_of_val(filter.as_slice()) as u32, Type: EVENT_FILTER_TYPE_EVENT_ID };
        let how = ENABLE_TRACE_PARAMETERS { Version: ENABLE_TRACE_PARAMETERS_VERSION_2, EnableFilterDesc: &mut which, FilterDescCount: 1, ..Default::default() };
        const EVERY_LEVEL: u8 = 5;
        let e = unsafe { EnableTraceEx2(self.session, &provider, EVENT_CONTROL_CODE_ENABLE_PROVIDER.0 as u32, EVERY_LEVEL, keyword, 0, 0, Some(&how)) };
        if e != ERROR_SUCCESS {
            log::debug(&format!("fps: {source:?} isn't heard ({})", e.0));
        }
    }

    /// The rate of the app in front; None when it draws nothing by itself.
    pub fn in_front(&self) -> Option<f32> {
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid)) };
        let now = now();
        let mut frames = self.frames.lock().unwrap_or_else(PoisonError::into_inner);
        frames.forget_old(now);
        frames.rate(pid, now)
    }
}

impl Drop for Counter {
    fn drop(&mut self) {
        end(self.session, PCWSTR::null());
        if self.trace.Value != NO_TRACE {
            unsafe {
                let _ = CloseTrace(self.trace);
            }
        }
        // The callback uses `frames`: it must be over before they go.
        if let Some(t) = self.reader.take() {
            let _ = t.join();
        }
    }
}

fn now() -> i64 {
    let t = unsafe { windows::Win32::System::SystemInformation::GetSystemTimePreciseAsFileTime() };
    (i64::from(t.dwHighDateTime) << 32) | i64::from(t.dwLowDateTime)
}

/// The group's own id, the same on every PC; its name is another in each language.
fn group_sid() -> Option<[u64; 9]> {
    // SECURITY_MAX_SID_SIZE is 68 bytes.
    let mut sid = [0u64; 9];
    let mut len = size_of_val(&sid) as u32;
    unsafe { CreateWellKnownSid(WinBuiltinPerfLoggingUsersSid, None, Some(PSID(sid.as_mut_ptr().cast())), &mut len) }.ok()?;
    Some(sid)
}

fn group_name() -> Option<HSTRING> {
    let mut sid = group_sid()?;
    let (mut name, mut domain) = ([0u16; 256], [0u16; 256]);
    let (mut n, mut d) = (name.len() as u32, domain.len() as u32);
    let mut kind = SID_NAME_USE::default();
    unsafe { LookupAccountSidW(PCWSTR::null(), PSID(sid.as_mut_ptr().cast()), Some(PWSTR(name.as_mut_ptr())), &mut n, Some(PWSTR(domain.as_mut_ptr())), &mut d, &mut kind) }.ok()?;
    Some(HSTRING::from_wide(&name[..n as usize]))
}

/// Runs `f` with the user's own id.
fn with_user<T>(f: impl FnOnce(PSID) -> Option<T>) -> Option<T> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
        let mut buf = [0u64; 32];
        let mut len = 0;
        let read = GetTokenInformation(token, TokenUser, Some(buf.as_mut_ptr().cast()), size_of_val(&buf) as u32, &mut len);
        let _ = CloseHandle(token);
        read.ok()?;
        f((*(buf.as_ptr() as *const TOKEN_USER)).User.Sid)
    }
}

/// Whether the user is in the group, signed in with it or not.
fn in_group() -> bool {
    let Some(name) = group_name() else { return false };
    with_user(|me| unsafe {
        let mut list: *mut u8 = std::ptr::null_mut();
        let (mut read, mut total) = (0, 0);
        let e = NetLocalGroupGetMembers(PCWSTR::null(), &name, 0, &mut list, MAX_PREFERRED_LENGTH, &mut read, &mut total, None);
        if list.is_null() {
            return Some(false);
        }
        let members = std::slice::from_raw_parts(list as *const LOCALGROUP_MEMBERS_INFO_0, if e == 0 { read as usize } else { 0 });
        let there = members.iter().any(|m| EqualSid(m.lgrmi0_sid, me).is_ok());
        NetApiBufferFree(Some(list as *const c_void));
        Some(there)
    })
    .unwrap_or(false)
}

/// The user's id as text, for the copy that runs as administrator: that one
/// may be another account.
pub fn user_sid() -> Option<String> {
    with_user(|me| unsafe {
        let mut text = PWSTR::null();
        ConvertSidToStringSidW(me, &mut text).ok()?;
        let s = text.to_string().ok();
        LocalFree(Some(HLOCAL(text.0.cast())));
        s
    })
}

/// As an administrator: puts the user `sid` into the group.
pub fn allow(sid: &str) -> Result<(), String> {
    const ALREADY_IN: u32 = 1378;
    let name = group_name().ok_or("no such group")?;
    unsafe {
        let mut who = PSID::default();
        ConvertStringSidToSidW(&HSTRING::from(sid), &mut who).map_err(|e| e.to_string())?;
        let member = LOCALGROUP_MEMBERS_INFO_0 { lgrmi0_sid: who };
        let e = NetLocalGroupAddMembers(PCWSTR::null(), &name, 0, (&raw const member).cast(), 1);
        LocalFree(Some(HLOCAL(who.0)));
        if e == 0 || e == ALREADY_IN { Ok(()) } else { Err(format!("group: {e}")) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn steady(f: &mut Frames, pid: u32, from: Source, fps: i64, seconds: i64) -> i64 {
        let n = fps * seconds;
        (0..=n).for_each(|i| f.add(pid, from, i * SECOND / fps));
        seconds * SECOND
    }

    #[test]
    fn the_rate_is_that_of_the_last_second() {
        let mut f = Frames::default();
        let at = steady(&mut f, 7, Source::Dxgi, 60, 3);
        assert_eq!(f.rate(7, at).unwrap().round(), 60.0);
        // It gets faster: a second later only the new speed counts.
        (1..=144).for_each(|i| f.add(7, Source::Dxgi, at + i * SECOND / 144));
        assert_eq!(f.rate(7, at + SECOND).unwrap().round(), 144.0);
    }

    #[test]
    fn a_frame_told_twice_counts_once() {
        let mut f = Frames::default();
        steady(&mut f, 7, Source::Kernel, 120, 2);
        let at = steady(&mut f, 7, Source::Dxgi, 60, 2);
        assert_eq!(f.rate(7, at).unwrap().round(), 60.0);
        // Vulkan: only the kernel tells.
        steady(&mut f, 8, Source::Kernel, 90, 2);
        assert_eq!(f.rate(8, at).unwrap().round(), 90.0);
    }

    #[test]
    fn who_draws_nothing_has_no_rate_and_is_forgotten() {
        let mut f = Frames::default();
        let at = steady(&mut f, 7, Source::Dxgi, 60, 1);
        assert_eq!(f.rate(8, at), None, "another program");
        assert_eq!(f.rate(7, at + STALE), None, "it stopped drawing");
        f.forget_old(at + STALE);
        assert!(f.0.is_empty());
        f.add(9, Source::Dxgi, at);
        assert_eq!(f.rate(9, at), None, "one frame is no rate");
    }

    #[test]
    fn the_group_is_found_by_its_number_in_any_language() {
        assert!(group_name().is_some_and(|n| !n.is_empty()));
        assert!(user_sid().is_some_and(|s| s.starts_with("S-1-")));
    }

    /// Says who may listen, and the rate of the app in front if we may:
    /// cargo test live_fps -- --ignored --nocapture
    #[test]
    #[ignore = "listens to this PC's frames for some seconds"]
    fn live_fps() {
        match Counter::start() {
            Err(e) => println!("no: {e:?}"),
            Ok(c) => (0..5).for_each(|_| {
                std::thread::sleep(std::time::Duration::from_secs(1));
                let sizes: Vec<_> = c.frames.lock().unwrap().0.iter().map(|((pid, s), q)| (*pid, *s, q.len())).collect();
                println!("in front {:?}, heard {sizes:?}", c.in_front());
            }),
        }
    }
}
