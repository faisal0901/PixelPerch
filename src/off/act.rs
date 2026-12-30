//! Asks Windows to go off or to sleep, as its Start menu does: never by force, so
//! an app with something unsaved can hold it up, and Windows says so.

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Security::{AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED, SE_SHUTDOWN_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY};
use windows::Win32::System::Power::{IsPwrHibernateAllowed, IsPwrSuspendAllowed, SetSuspendState};
use windows::Win32::System::Shutdown::{EWX_POWEROFF, ExitWindowsEx, SHTDN_REASON_FLAG_PLANNED, SHTDN_REASON_MAJOR_OTHER};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use super::News;
use super::plan::End;
use crate::events::{AppEvent, EventSender};
use crate::net;

/// When this PC was started (Unix, ms).
pub fn boot(now: i64) -> i64 {
    now - unsafe { GetTickCount64() } as i64
}

/// Whether this PC can do that: many laptops have no real sleep any more, and
/// hibernating may be switched off.
pub fn can(end: End) -> bool {
    match end {
        End::Off => true,
        End::Sleep => unsafe { IsPwrSuspendAllowed() != 0 },
        End::Hibernate => unsafe { IsPwrHibernateAllowed() != 0 },
    }
}

/// Every user has this right, but a program has to take it up.
fn take_right() -> windows::core::Result<()> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token)?;
        let mut rights = TOKEN_PRIVILEGES { PrivilegeCount: 1, Privileges: [LUID_AND_ATTRIBUTES { Attributes: SE_PRIVILEGE_ENABLED, ..Default::default() }] };
        let took = LookupPrivilegeValueW(None, SE_SHUTDOWN_NAME, &mut rights.Privileges[0].Luid).and_then(|_| AdjustTokenPrivileges(token, false, Some(&rights), 0, None, None));
        let _ = CloseHandle(token);
        took
    }
}

fn act(end: End) -> windows::core::Result<()> {
    // No test may ever switch off the PC it runs on.
    if cfg!(test) {
        return Ok(());
    }
    take_right()?;
    match end {
        End::Off => unsafe { ExitWindowsEx(EWX_POWEROFF, SHTDN_REASON_MAJOR_OTHER | SHTDN_REASON_FLAG_PLANNED) },
        // Comes back once the PC is awake again.
        _ => match unsafe { SetSuspendState(u8::from(end == End::Hibernate), 0, 0) } {
            0 => Err(windows::core::Error::from_thread()),
            _ => Ok(()),
        },
    }
}

/// Does it, on a thread of its own.
pub fn go(end: End, tx: EventSender) {
    net::spawn("off", move || {
        if let Err(e) = act(end) {
            crate::log::debug(&format!("going off failed: {e}"));
            tx.send(AppEvent::Off(News::Failed(e.message())));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_right_to_go_off_can_be_taken_up() {
        // Only the right: nothing is done with it.
        take_right().unwrap();
        assert!(can(End::Off) && act(End::Off).is_ok());
        println!("sleep: {}, hibernate: {}", can(End::Sleep), can(End::Hibernate));
    }
}
