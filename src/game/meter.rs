//! Reads load, temperatures and FPS once a second, on a thread of its own,
//! only while game mode is on or its tab is open.

use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::time::Duration;

use windows::Win32::Foundation::LUID;

use super::{afterburner, watts};
use super::found::{self, Game};
use super::heat::Alarm;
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
    /// Of the whole PC, estimated (`watts::whole`).
    pub total: Option<f32>,
    /// Turns a minute.
    pub gpu_fan: Option<f32>,
    pub fps: Option<f32>,
    pub access: Access,
    /// The mode in use; None with a plan of the user's own.
    pub mode: Option<Mode>,
    /// What game mode warns of; the tab works it out, not the meter.
    pub alarm: Option<Alarm>,
}

impl Reading {
    /// `total` as it is shown: no more exact than the estimate is.
    pub fn total_power(&self) -> Option<f32> {
        self.total.map(|w| {
            let step = if w < 100.0 { 5.0 } else { 10.0 };
            (w / step).round() * step
        })
    }
}

/// What game mode's threads tell the tab.
#[derive(Debug)]
pub enum News {
    Reading(Reading),
    /// The game that was followed has closed its window.
    Ended,
    /// The power plan was switched, or why not.
    Switched(Result<(), String>),
    /// Programs the user picked as games.
    Picked(Vec<String>),
    /// The administrator's answer about FPS; true: it was given.
    Asked(bool),
}

/// Looks in a row without the game's window that mean it is over: between its
/// menu and a round, a game can close one and open another.
const GONE_LOOKS: u32 = 5;

/// Ends when dropped.
pub struct Meter(Sender<Option<Game>>);

impl Meter {
    pub fn start(tx: EventSender) -> Meter {
        let (tell, rx) = channel::<Option<Game>>();
        let spawned = std::thread::Builder::new().name("game-meter".into()).spawn(move || {
            let mut st = State::new();
            let mut wait = FIRST;
            let mut game: Option<Game> = None;
            let mut gone = 0;
            loop {
                match rx.recv_timeout(wait) {
                    Ok(g) => {
                        (game, gone) = (g, 0);
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                    Err(RecvTimeoutError::Timeout) => {}
                }
                tx.send(AppEvent::Game(News::Reading(st.read())));
                wait = EVERY;
                if let Some(g) = &game {
                    gone = if found::still_shows(g) { 0 } else { gone + 1 };
                    if gone >= GONE_LOOKS {
                        game = None;
                        tx.send(AppEvent::Game(News::Ended));
                    }
                }
            }
        });
        if let Err(e) = spawned {
            crate::log::debug(&format!("game meter failed to start: {e}"));
        }
        Meter(tell)
    }

    /// Says when `game` is over (`News::Ended`); None: no longer.
    pub fn follow(&self, game: Option<Game>) {
        let _ = self.0.send(game);
    }
}

struct State {
    fps: Result<Counter, Access>,
    pdh: Option<Pdh>,
    npus: Vec<u32>,
    nvidia: Option<LUID>,
    times: Option<(u64, u64)>,
    processor: watts::Processor,
}

impl State {
    fn new() -> State {
        let pdh = Pdh::open();
        if let Some(p) = &pdh {
            p.collect();
        }
        State { fps: Counter::start(), pdh, npus: sys::npu_luids(), nvidia: sys::nvidia_luid(), times: sys::system_times(), processor: watts::Processor::open() }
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
        let card = self.nvidia.map(|l| watts::card(l, luid_busy(&engines, l.LowPart))).unwrap_or_default();
        let (cpu_power, gpu_power) = (self.processor.read().or(shared.cpu_power), card.power.or(shared.gpu_power));
        Reading {
            cpu,
            gpu: engines_percent(&engines, |low| low.is_none_or(|l| !self.npus.contains(&l))),
            cpu_temp: shared.cpu_temp,
            gpu_temp: shared.gpu_temp.or(card.temp),
            cpu_power,
            gpu_power,
            total: watts::whole(cpu_power, gpu_power, watts::laptop(), watts::battery_draw()),
            gpu_fan: shared.gpu_fan.or(card.fan),
            fps: shared.fps.or_else(|| self.fps.as_ref().ok().and_then(Counter::in_front)),
            access: self.fps.as_ref().err().copied().unwrap_or_default(),
            mode: power::active().and_then(Mode::of),
            alarm: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_whole_pcs_watts_are_shown_roughly() {
        let shown = |w| Reading { total: Some(w), ..Reading::default() }.total_power();
        assert_eq!((shown(294.1), shown(27.3), Reading::default().total_power()), (Some(290.0), Some(25.0), None));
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
