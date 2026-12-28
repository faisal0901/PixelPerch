//! Watts without MSI Afterburner. Windows 11 passes on the processor's own
//! count (the "Energy Meter" counters; Intel and AMD, no administrator
//! needed), and an NVIDIA card's driver tells how much of its limit it takes.
//! A processor's temperature nobody gets without a driver: that stays
//! Afterburner's.

use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use windows::Win32::Foundation::LUID;
use windows::Win32::System::Power::{
    CallNtPowerInformation, POWER_PLATFORM_ROLE_V2, PlatformRoleMobile, PlatformRoleSlate, PowerDeterminePlatformRoleEx, SYSTEM_BATTERY_STATE, SystemBatteryState,
};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

use crate::taskmgr::sys::{self, EnergyMeter};

/// Board, memory, drives and fans: nothing measures them. About what they take
/// in a desktop PC, and in a laptop, where the screen is one of them.
const REST_W: f32 = 40.0;
const REST_LAPTOP_W: f32 = 15.0;
/// What a usual power supply or charger passes on; the other part becomes heat.
const SUPPLY: f32 = 0.85;
const CHARGER: f32 = 0.88;

/// Built as a laptop or tablet. Not "has a battery": a desktop's UPS is one too.
pub fn laptop() -> bool {
    static IS: OnceLock<bool> = OnceLock::new();
    *IS.get_or_init(|| [PlatformRoleMobile, PlatformRoleSlate].contains(&unsafe { PowerDeterminePlatformRoleEx(POWER_PLATFORM_ROLE_V2) }))
}

/// What a laptop takes out of its battery now, in watts; None while plugged in.
pub fn battery_draw() -> Option<f32> {
    if !laptop() {
        return None;
    }
    let mut s = SYSTEM_BATTERY_STATE::default();
    let out = Some((&raw mut s).cast());
    unsafe { CallNtPowerInformation(SystemBatteryState, None, 0, out, size_of::<SYSTEM_BATTERY_STATE>() as u32) }.ok().ok()?;
    draw_in(&s)
}

fn draw_in(s: &SYSTEM_BATTERY_STATE) -> Option<f32> {
    // Milliwatts, below zero while it empties; the least number there is when
    // the battery can't tell.
    let watts = -(s.Rate as i32 as f32) / 1000.0;
    (s.Discharging != 0 && (0.5..400.0).contains(&watts)).then_some(watts)
}

/// About what the whole PC takes from the socket, a desktop's screen left out;
/// from a battery, what it will take to charge that again. None unless both
/// big parts are known.
pub fn whole(cpu: Option<f32>, gpu: Option<f32>, laptop: bool, battery: Option<f32>) -> Option<f32> {
    match (battery, laptop) {
        (Some(all), _) => Some(all / CHARGER),
        (None, true) => Some((cpu? + gpu? + REST_LAPTOP_W) / CHARGER),
        (None, false) => Some((cpu? + gpu? + REST_W) / SUPPLY),
    }
}

/// The most a card is made for, in watts. Asked once, of the program its driver
/// brings along: its library in our own process would leave 20 MB behind.
fn card_limit() -> Option<f32> {
    static LIMIT: OnceLock<Option<f32>> = OnceLock::new();
    *LIMIT.get_or_init(|| {
        let root = std::env::var("SystemRoot").ok()?;
        let out = Command::new(format!("{root}/System32/nvidia-smi.exe"))
            .args(["--query-gpu=power.default_limit,enforced.power.limit,power.max_limit", "--format=csv,noheader,nounits"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW.0)
            .output()
            .ok()?;
        limit_in(&String::from_utf8_lossy(&out.stdout))
    })
}

/// Of the first card, the first that it tells: many laptops' say "[N/A]" to some.
fn limit_in(answer: &str) -> Option<f32> {
    answer.lines().next()?.split(',').filter_map(|w| w.trim().parse().ok()).find(|w: &f32| (1.0..2000.0).contains(w))
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Card {
    pub temp: Option<f32>,
    pub power: Option<f32>,
    /// Turns a minute; 0 while it stands still.
    pub fan: Option<f32>,
}

/// Asking a laptop's sleeping card wakes it, so it isn't: it takes nothing.
pub fn card(luid: LUID, awake: bool) -> Card {
    if laptop() && !awake {
        return Card { power: Some(0.0), ..Card::default() };
    }
    let Some(p) = sys::gpu_perf(luid) else { return Card::default() };
    Card {
        temp: p.temperature.map(|t| t as f32),
        power: p.power.and_then(|part| Some(part * card_limit()?)),
        fan: Some(p.fan_rpm as f32),
    }
}

/// The processor's, since the last time it was asked.
pub struct Processor(Option<EnergyMeter>);

impl Processor {
    pub fn open() -> Processor {
        Processor(EnergyMeter::open())
    }

    /// In watts; None the first time and where Windows can't tell.
    pub fn read(&self) -> Option<f32> {
        package(&self.0.as_ref()?.read())
    }
}

/// All packages together, from (name, milliwatts). The other rows are parts of
/// them, or count something else.
fn package(rows: &[(String, f64)]) -> Option<f32> {
    let sum: f64 = rows.iter().filter(|(n, _)| n.to_ascii_lowercase().ends_with("_pkg")).map(|(_, mw)| mw).sum();
    (sum > 0.0).then_some((sum / 1000.0) as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_processor_is_its_packages_and_not_their_parts() {
        let rows = |r: &[(&str, f64)]| r.iter().map(|(n, v)| (n.to_string(), *v)).collect::<Vec<_>>();
        assert_eq!(package(&rows(&[("RAPL_Package0_PKG", 42_000.0), ("RAPL_Package0_PP0", 30_000.0), ("RAPL_Package1_PKG", 8_000.0), ("_Total", 0.0)])), Some(50.0));
        assert_eq!(package(&rows(&[("RAPL_Package0_PKG", 0.0)])), None, "the first look has nothing to compare with");
        assert_eq!(package(&[]), None);
    }

    #[test]
    fn the_whole_pc_is_estimated_only_from_both_big_parts() {
        let near = |a: Option<f32>, b: f32| a.is_some_and(|a| (a - b).abs() < 0.1);
        assert!(near(whole(Some(45.0), Some(165.0), false, None), 294.1));
        assert_eq!(whole(Some(45.0), None, false, None), None, "half of it would look like all");
        // A laptop with its card asleep, plugged in, and out of its battery.
        assert!(near(whole(Some(9.0), Some(0.0), true, None), 27.3));
        assert!(near(whole(None, None, true, Some(22.0)), 25.0), "measured, nothing to estimate");
    }

    #[test]
    fn a_battery_tells_only_while_it_empties() {
        let s = |on: u8, rate: i32| SYSTEM_BATTERY_STATE { Discharging: on, Rate: rate as u32, ..Default::default() };
        assert_eq!(draw_in(&s(1, -18_500)), Some(18.5));
        assert_eq!((draw_in(&s(0, 45_000)), draw_in(&s(1, 0)), draw_in(&s(1, i32::MIN))), (None, None, None));
    }

    #[test]
    fn a_cards_limit_is_read_or_left_out() {
        assert_eq!(limit_in("[N/A], 95.00, 115.00\r\n"), Some(95.0));
        assert_eq!(limit_in("170.00\r\n"), Some(170.0));
        assert_eq!((limit_in("[N/A]\r\n"), limit_in(""), limit_in("0.00")), (None, None, None));
    }

    /// cargo test live_watts -- --ignored --nocapture
    #[test]
    #[ignore = "reads this PC's sensors"]
    fn live_watts() {
        let (cpu, gpu) = (Processor::open(), sys::nvidia_luid());
        println!("limit {:?}, laptop {}, battery {:?}", card_limit(), laptop(), battery_draw());
        if let Some(p) = sys::Pdh::open() {
            for _ in 0..3 {
                std::thread::sleep(std::time::Duration::from_millis(500));
                let t = std::time::Instant::now();
                p.collect();
                println!("engines: {} in {:?}", p.gpu_instances().len(), t.elapsed());
            }
        }
        for _ in 0..8 {
            std::thread::sleep(std::time::Duration::from_secs(1));
            let t = std::time::Instant::now();
            let ours = (cpu.read(), gpu.map(|l| card(l, true)));
            println!("ours {ours:?} in {:?}\n  Afterburner {:?}", t.elapsed(), super::super::afterburner::read());
        }
    }
}
