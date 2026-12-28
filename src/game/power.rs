//! The three modes, as Windows power plans. Balance is Windows' own plan; Low
//! and Performance are two of ours, copied from it (so the screen and sleep
//! times are the user's) and changed only in how the processor works. No
//! administrator is needed, and the user's own plans are never written to.

use windows::Win32::Foundation::{ERROR_SUCCESS, HLOCAL, LocalFree, WIN32_ERROR};
use windows::Win32::System::Power::{
    PowerDeleteScheme, PowerDuplicateScheme, PowerGetActiveScheme, PowerReadACValueIndex, PowerSetActiveScheme, PowerWriteACValueIndex, PowerWriteDCValueIndex, PowerWriteFriendlyName,
};
use windows::core::GUID;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Low,
    Balance,
    Performance,
}

pub const MODES: [Mode; 3] = [Mode::Low, Mode::Balance, Mode::Performance];

const BALANCED: GUID = GUID::from_u128(0x381b4222_f694_41f0_9685_ff5bb260df2e);
/// Ours: made once, the same on every PC.
const LOW: GUID = GUID::from_u128(0x7e1f0c52_6b1d_4c0e_9a57_50495850_4c01);
const PERFORMANCE: GUID = GUID::from_u128(0x7e1f0c52_6b1d_4c0e_9a57_50495850_5001);

const PROCESSOR: GUID = GUID::from_u128(0x54533251_82be_4824_96c1_47b60b740d00);
/// How far the processor leans to saving power: 0 none, 100 all.
const SAVING: GUID = GUID::from_u128(0x36687f9e_e3a5_4dbf_b1dc_15eb381c6863);
/// Turbo: 0 off, 2 aggressive.
const BOOST: GUID = GUID::from_u128(0xbe337238_0d82_4146_a960_4f3749d470c7);
/// The most the processor may do, in percent; 99 keeps it below turbo on
/// PCs that don't know `BOOST`.
const MOST: GUID = GUID::from_u128(0xbc5038f7_23e0_4960_96da_33abaf5935ec);
/// How many cores stay awake, in percent.
const CORES_AWAKE: GUID = GUID::from_u128(0x0cc5b647_c1df_4637_891a_dec35c318583);

const LOW_VALUES: [(GUID, u32); 3] = [(SAVING, 80), (BOOST, 0), (MOST, 99)];
const PERFORMANCE_VALUES: [(GUID, u32); 4] = [(SAVING, 0), (BOOST, 2), (MOST, 100), (CORES_AWAKE, 100)];

impl Mode {
    pub fn plan(self) -> GUID {
        match self {
            Mode::Low => LOW,
            Mode::Balance => BALANCED,
            Mode::Performance => PERFORMANCE,
        }
    }

    /// The mode whose plan `plan` is; None for a plan of the user's own.
    pub fn of(plan: GUID) -> Option<Mode> {
        MODES.into_iter().find(|m| m.plan() == plan)
    }

    pub fn title(self) -> &'static str {
        match self {
            Mode::Low => "Low",
            Mode::Balance => "Balance",
            Mode::Performance => "Performance",
        }
    }

    pub fn words(self) -> &'static str {
        match self {
            Mode::Low => "Adem, tanpa turbo",
            Mode::Balance => "Bawaan Windows",
            Mode::Performance => "Kencang, lebih panas",
        }
    }
}

fn done(e: WIN32_ERROR) -> Result<(), String> {
    if e == ERROR_SUCCESS { Ok(()) } else { Err(e.to_hresult().message().to_string()) }
}

/// The plan in use.
pub fn active() -> Option<GUID> {
    let mut p: *mut GUID = std::ptr::null_mut();
    unsafe {
        done(PowerGetActiveScheme(None, &mut p)).ok()?;
        let plan = p.as_ref().copied();
        LocalFree(Some(HLOCAL(p.cast())));
        plan
    }
}

/// Uses the plan again that was there before.
pub fn restore(plan: GUID) -> Result<(), String> {
    done(unsafe { PowerSetActiveScheme(None, Some(&plan)) })
}

fn exists(plan: GUID) -> bool {
    let mut v = 0;
    unsafe { PowerReadACValueIndex(None, Some(&plan), Some(&PROCESSOR), Some(&MOST), &mut v) == ERROR_SUCCESS }
}

/// Makes the plan if it isn't there, and writes its values either way: the
/// user may have deleted or changed it.
/// `on_battery`: also while a laptop isn't plugged in.
fn prepare(plan: GUID, name: &str, values: &[(GUID, u32)], on_battery: bool) -> Result<(), String> {
    unsafe {
        if !exists(plan) {
            let mut to = plan;
            let mut at: *mut GUID = &mut to;
            done(PowerDuplicateScheme(None, &BALANCED, &mut at))?;
            let wide: Vec<u8> = name.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
            done(PowerWriteFriendlyName(None, &plan, None, None, &wide))?;
        }
        for (what, v) in values {
            // A processor may not know one of them: the others still count.
            if let Err(e) = done(PowerWriteACValueIndex(None, &plan, Some(&PROCESSOR), Some(what), *v)) {
                crate::log::debug(&format!("power plan value: {e}"));
            }
            if on_battery {
                let _ = PowerWriteDCValueIndex(None, &plan, Some(&PROCESSOR), Some(what), *v);
            }
        }
    }
    Ok(())
}

/// Its plan is there to be used.
pub fn make(mode: Mode) -> Result<(), String> {
    match mode {
        Mode::Low => prepare(LOW, "PixelPerch Low", &LOW_VALUES, true),
        Mode::Performance => prepare(PERFORMANCE, "PixelPerch Performance", &PERFORMANCE_VALUES, false),
        Mode::Balance => Ok(()),
    }
}

/// Switches to `mode`.
pub fn set(mode: Mode) -> Result<(), String> {
    make(mode)?;
    restore(mode.plan())
}

/// Uninstalling: our two plans go, and what is in use is Windows' own again.
pub fn remove() {
    if matches!(active().and_then(Mode::of), Some(Mode::Low | Mode::Performance)) {
        let _ = restore(BALANCED);
    }
    for plan in [LOW, PERFORMANCE] {
        unsafe {
            let _ = PowerDeleteScheme(None, &plan);
        }
    }
}

/// As kept in a file.
pub fn text_of(plan: GUID) -> String {
    format!("{:032x}", plan.to_u128())
}

pub fn from_text(s: &str) -> Option<GUID> {
    u128::from_str_radix(s, 16).ok().map(GUID::from_u128)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_mode_is_known_by_its_own_plan() {
        for m in MODES {
            assert_eq!(Mode::of(m.plan()), Some(m));
        }
        assert_eq!(Mode::of(GUID::zeroed()), None, "a plan of the user's own is none of them");
    }

    #[test]
    fn a_plan_comes_back_from_its_text() {
        assert_eq!(from_text(&text_of(LOW)), Some(LOW));
        assert_eq!(from_text(&text_of(BALANCED)), Some(BALANCED));
        assert_eq!(from_text("no plan"), None);
    }

    /// What each mode does to the processor's clock and power, under load.
    /// Puts the plan back and takes ours away, as uninstalling does.
    /// cargo test live_modes -- --ignored --nocapture
    #[test]
    #[ignore = "switches this PC's power plan for some seconds"]
    fn live_modes() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let before = active().unwrap();
        static STOP: AtomicBool = AtomicBool::new(false);
        let busy: Vec<_> = (0..4)
            .map(|_| std::thread::spawn(|| {
                let mut x = 1.0f64;
                while !STOP.load(Ordering::Relaxed) {
                    for _ in 0..10_000 {
                        x = (x * 1.000_001).sin() + 1.0;
                    }
                    std::hint::black_box(x);
                }
            }))
            .collect();
        for m in MODES {
            let ok = set(m);
            std::thread::sleep(std::time::Duration::from_secs(6));
            println!("{m:?}: {ok:?}, active {:?}, {:?}", active().and_then(Mode::of), crate::game::afterburner::read());
        }
        STOP.store(true, Ordering::Relaxed);
        for b in busy {
            b.join().unwrap();
        }
        restore(before).unwrap();
        assert_eq!(active(), Some(before));
        remove();
        assert!(!exists(LOW) && !exists(PERFORMANCE) && active() == Some(before));
    }
}
