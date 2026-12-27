//! Reads load, temperatures and FPS once a second, on a thread of its own,
//! only while game mode is on or its tab is open.

use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::time::Duration;

use windows::Win32::Foundation::LUID;

use super::afterburner;
use super::fps::{Access, Counter};
use super::power::{self, Mode};
use crate::events::{AppEvent, EventSender};
use crate::taskmgr::calc::{engines_percent, luid_busy};
use crate::taskmgr::sys::{self, Pdh};

const EVERY: Duration = Duration::from_secs(1);
/// The first one comes sooner, so the numbers are there almost at once.
const FIRST: Duration = Duration::from_millis(300);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Reading {
    /// In percent.
    pub cpu: Option<f32>,
    pub gpu: Option<f32>,
    /// In degrees Celsius.
    pub cpu_temp: Option<f32>,
    pub gpu_temp: Option<f32>,
    /// In watts.
    pub cpu_power: Option<f32>,
    pub gpu_power: Option<f32>,
    /// Turns a minute.
    pub gpu_fan: Option<f32>,
    pub fps: Option<f32>,
    pub access: Access,
    /// The mode in use; None with a plan of the user's own.
    pub mode: Option<Mode>,
}

/// Board, memory, drives and fans: nothing measures them. About what they take
/// in a desktop PC.
const THE_REST_W: f32 = 40.0;
/// What a usual power supply passes on; the other part becomes heat.
const SUPPLY: f32 = 0.85;

impl Reading {
    /// About what the whole PC takes from the socket, the screen left out. In
    /// tens, as it is an estimate; None unless both big parts are measured.
    pub fn total_power(&self) -> Option<f32> {
        let measured = self.cpu_power? + self.gpu_power?;
        Some(((measured + THE_REST_W) / SUPPLY / 10.0).round() * 10.0)
    }
}

/// What game mode's threads tell the tab.
#[derive(Debug)]
pub enum News {
    Reading(Reading),
    /// The power plan was switched, or why not.
    Switched(Result<(), String>),
    /// The administrator's answer about FPS; true: it was given.
    Asked(bool),
}

/// Ends when dropped.
pub struct Meter(Sender<()>);

impl Meter {
    pub fn start(tx: EventSender) -> Meter {
        let (stop, rx) = channel::<()>();
        let spawned = std::thread::Builder::new().name("game-meter".into()).spawn(move || {
            let mut st = State::new();
            let mut wait = FIRST;
            while let Err(RecvTimeoutError::Timeout) = rx.recv_timeout(wait) {
                tx.send(AppEvent::Game(News::Reading(st.read())));
                wait = EVERY;
            }
        });
        if let Err(e) = spawned {
            crate::log::debug(&format!("game meter failed to start: {e}"));
        }
        Meter(stop)
    }
}

struct State {
    fps: Result<Counter, Access>,
    pdh: Option<Pdh>,
    npus: Vec<u32>,
    nvidia: Option<LUID>,
    times: Option<(u64, u64)>,
}

impl State {
    fn new() -> State {
        let pdh = Pdh::open();
        if let Some(p) = &pdh {
            p.collect();
        }
        State { fps: Counter::start(), pdh, npus: sys::npu_luids(), nvidia: sys::nvidia_luid(), times: sys::system_times() }
    }

    fn read(&mut self) -> Reading {
        let now = sys::system_times();
        let cpu = self.times.zip(now).map(|(a, b)| sys::system_cpu(a, b));
        self.times = now;
        let engines = self.pdh.as_ref().map(|p| {
            p.collect();
            p.gpu_instances()
        });
        let engines = engines.unwrap_or_default();
        let shared = afterburner::read().unwrap_or_default();
        // Asking a laptop's sleeping card would wake it.
        let awake = self.nvidia.filter(|l| luid_busy(&engines, l.LowPart));
        Reading {
            cpu,
            gpu: engines_percent(&engines, |low| low.is_none_or(|l| !self.npus.contains(&l))),
            cpu_temp: shared.cpu_temp,
            gpu_temp: shared.gpu_temp.or_else(|| awake.and_then(sys::gpu_temperature).map(|t| t as f32)),
            cpu_power: shared.cpu_power,
            gpu_power: shared.gpu_power,
            gpu_fan: shared.gpu_fan,
            fps: shared.fps.or_else(|| self.fps.as_ref().ok().and_then(Counter::in_front)),
            access: self.fps.as_ref().err().copied().unwrap_or_default(),
            mode: power::active().and_then(Mode::of),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_whole_pc_is_estimated_only_from_both_big_parts() {
        let r = Reading { cpu_power: Some(45.0), gpu_power: Some(165.0), ..Reading::default() };
        assert_eq!(r.total_power(), Some(290.0));
        assert_eq!(Reading { cpu_power: Some(30.0), gpu_power: Some(67.0), ..r }.total_power(), Some(160.0));
        assert_eq!(Reading { gpu_power: None, ..r }.total_power(), None, "half of it would look like all");
    }

    /// cargo test live_meter -- --ignored --nocapture
    #[test]
    #[ignore = "reads this PC's sensors"]
    fn live_meter() {
        let mut s = State::new();
        for _ in 0..3 {
            std::thread::sleep(EVERY);
            let t = std::time::Instant::now();
            let r = s.read();
            println!("{r:?} in {:?}", t.elapsed());
        }
    }
}
