//! Which programs are games, so that game mode comes on by itself: those the
//! user names, Roblox, and what Windows' own Game Bar has learnt to be one. Its
//! list is only read. Should a later Windows keep it elsewhere, the names are
//! still there.

use windows::Win32::Foundation::{ERROR_SUCCESS, HWND, LPARAM};
use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, KEY_READ, RRF_RT_REG_SZ, RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW};
use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetForegroundWindow, GetWindowThreadProcessId, IsWindowVisible};
use windows::core::{BOOL, HSTRING, PCWSTR, PWSTR, w};

use crate::taskmgr::sys::exe_path;

const ALWAYS: [&str; 1] = ["robloxplayerbeta.exe"];
/// Windows takes these for games: they make them.
const NEVER: [&str; 1] = ["robloxstudiobeta.exe"];

/// A game that is running.
#[derive(Clone, Debug, PartialEq)]
pub struct Game {
    pub pid: u32,
    /// Its program, "game.exe".
    pub exe: String,
}

/// The program's own name out of its path, in small letters.
fn name_of(path: &str) -> String {
    path.rsplit(['\\', '/']).next().unwrap_or_default().to_lowercase()
}

/// Whether `exe` is a game, with those the user names and those Windows knows.
/// Only names count: Roblox moves to another folder with every update.
fn is_game(exe: &str, named: &[String], known: impl FnOnce() -> Vec<String>) -> bool {
    let exe = name_of(exe);
    if exe.is_empty() {
        return false;
    }
    named.iter().any(|n| name_of(n.trim()) == exe) || ALWAYS.contains(&exe.as_str()) || (!NEVER.contains(&exe.as_str()) && known().iter().any(|k| name_of(k) == exe))
}

/// The paths of the games Windows has seen on this PC.
fn known_to_windows() -> Vec<String> {
    let mut out = Vec::new();
    unsafe {
        let mut all = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, w!("System\\GameConfigStore\\Children"), None, KEY_READ, &mut all) != ERROR_SUCCESS {
            return out;
        }
        for i in 0.. {
            let mut name = [0u16; 256];
            let mut len = name.len() as u32;
            if RegEnumKeyExW(all, i, Some(PWSTR(name.as_mut_ptr())), &mut len, None, None, None, None) != ERROR_SUCCESS {
                break;
            }
            let mut path = [0u16; 1024];
            let mut size = size_of_val(&path) as u32;
            let read = RegGetValueW(all, PCWSTR(name.as_ptr()), w!("MatchedExeFullPath"), RRF_RT_REG_SZ, None, Some(path.as_mut_ptr().cast()), Some(&mut size));
            if read == ERROR_SUCCESS {
                out.push(HSTRING::from_wide(path.split(|c| *c == 0).next().unwrap_or_default()).to_string_lossy());
            }
        }
        let _ = RegCloseKey(all);
    }
    out
}

/// The programs of games by name, in small letters.
pub fn known_names() -> Vec<String> {
    known_to_windows().iter().map(|k| name_of(k)).chain(ALWAYS.map(String::from)).filter(|n| !NEVER.contains(&n.as_str())).collect()
}

/// The program whose window is in front.
pub fn pid_in_front() -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid)) };
    pid
}

/// `pid` as a game, if it is one.
pub fn game(pid: u32, named: &[String]) -> Option<Game> {
    let exe = name_of(&exe_path(pid)?);
    is_game(&exe, named, known_to_windows).then_some(Game { pid, exe })
}

/// Every program with a window that shows (minimised ones do too).
pub fn with_windows() -> Vec<u32> {
    unsafe extern "system" fn each(hwnd: HWND, lp: LPARAM) -> BOOL {
        // SAFETY: lp is the Vec passed below, alive for the call.
        let pids = unsafe { &mut *(lp.0 as *mut Vec<u32>) };
        unsafe {
            if IsWindowVisible(hwnd).as_bool() {
                let mut pid = 0;
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
                if !pids.contains(&pid) {
                    pids.push(pid);
                }
            }
        }
        BOOL(1)
    }
    let mut pids: Vec<u32> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&raw mut pids as isize));
    }
    pids
}

/// Whether the game still shows a window. Its program running on is not
/// enough: Roblox stays beside the clock after its window was closed. It may
/// also go on as another program of the same name.
pub fn still_shows(g: &Game) -> bool {
    let pids = with_windows();
    pids.contains(&g.pid) || pids.iter().any(|p| exe_path(*p).is_some_and(|e| name_of(&e) == g.exe))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known() -> Vec<String> {
        ["D:\\Games\\Riot\\VALORANT-Win64-Shipping.exe", "C:\\R\\version-1\\RobloxStudioBeta.exe", ""].map(String::from).to_vec()
    }

    #[test]
    fn roblox_and_what_windows_knows_are_games_wherever_they_are() {
        let game = |exe: &str| is_game(exe, &[], known);
        assert!(game("C:\\Users\\a\\AppData\\Local\\Roblox\\Versions\\version-9\\RobloxPlayerBeta.exe"));
        assert!(game("E:\\elsewhere\\valorant-win64-shipping.exe"));
        assert!(!game("C:\\R\\version-1\\RobloxStudioBeta.exe"), "making games isn't playing");
        assert!(!game("C:\\Windows\\explorer.exe") && !game(""));
        assert!(is_game("RobloxPlayerBeta.exe", &[], Vec::new), "also when Windows has no list");
    }

    #[test]
    fn the_user_can_name_more_with_or_without_a_path() {
        let named = ["Minecraft.exe".to_string(), " C:\\Emu\\pcsx2.exe ".to_string()];
        assert!(is_game("D:\\m\\minecraft.exe", &named, Vec::new) && is_game("pcsx2.exe", &named, Vec::new));
        assert!(!is_game("notepad.exe", &named, Vec::new));
        let studio = ["robloxstudiobeta.exe".to_string()];
        assert!(is_game("RobloxStudioBeta.exe", &studio, known), "what the user says goes first");
    }

    /// A program with a window for 9 seconds. `live_a_game_starts` in app.rs
    /// runs a copy of the tests under a game's name, with only this one.
    #[test]
    #[ignore = "shows a small window"]
    fn stand_in_game() {
        use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, SetForegroundWindow, WINDOW_EX_STYLE, WS_OVERLAPPEDWINDOW, WS_VISIBLE};
        unsafe {
            let h = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("Stand-in game"), WS_OVERLAPPEDWINDOW | WS_VISIBLE, 200, 500, 320, 200, None, None, None, None).unwrap();
            let _ = SetForegroundWindow(h);
            let until = std::time::Instant::now() + std::time::Duration::from_secs(9);
            while std::time::Instant::now() < until {
                let mut m = MSG::default();
                while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&m);
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
    }
}
