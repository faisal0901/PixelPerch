//! When game mode warns of heat. Not at the first hot second: a graphics card
//! at work is kept just below its limit on purpose, and a processor jumps up
//! and down. What it advises is only what helps: Low slows the processor down,
//! but does nothing for the graphics card.

use super::meter::Reading;
use super::power::Mode;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Cpu,
    Gpu,
}

/// Above what a card holds itself at (83 is usual), and well before a
/// processor slows down at 100.
const CPU_FROM: f32 = 92.0;
const GPU_FROM: f32 = 87.0;
/// A laptop made for games works in the nineties, and that is no fault.
const CPU_FROM_LAPTOP: f32 = 97.0;
const GPU_FROM_LAPTOP: f32 = 90.0;
/// It is over once this much cooler.
const COOLER: f32 = 5.0;
/// Readings in a row, one a second.
const HOT_FOR: u32 = 8;
const COOL_FOR: u32 = 6;
/// The words come for so many readings, and again after so many.
const WORDS_FOR: u32 = 8;
const WORDS_EVERY: u32 = 40;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Alarm {
    pub part: Part,
    /// In degrees now.
    pub at: f32,
    /// The words stand in place of the numbers for now.
    pub says: bool,
}

/// What it knows of the last seconds.
#[derive(Clone, Copy, Debug, Default)]
pub struct Watch {
    hot: u32,
    cool: u32,
    on: Option<Part>,
    since: u32,
}

impl Watch {
    /// The next reading; what to warn of, if anything.
    pub fn see(&mut self, r: &Reading, laptop: bool) -> Option<Alarm> {
        let over = |t: Option<f32>, from: f32| t.is_some_and(|t| t >= from);
        // The processor first: there is a button for that.
        let hot = if over(r.cpu_temp, of(Part::Cpu, r, laptop).1) {
            Some(Part::Cpu)
        } else if over(r.gpu_temp, of(Part::Gpu, r, laptop).1) {
            Some(Part::Gpu)
        } else {
            None
        };
        match self.on {
            None => {
                self.hot = if hot.is_some() { self.hot + 1 } else { 0 };
                if self.hot >= HOT_FOR {
                    *self = Watch { on: hot, ..Watch::default() };
                }
            }
            Some(part) => {
                self.since += 1;
                let (t, from) = of(part, r, laptop);
                self.cool = if over(t, from - COOLER) { 0 } else { self.cool + 1 };
                if self.cool >= COOL_FOR {
                    *self = Watch::default();
                }
            }
        }
        let part = self.on?;
        Some(Alarm { part, at: of(part, r, laptop).0.unwrap_or_default(), says: self.since % WORDS_EVERY < WORDS_FOR })
    }
}

fn of(part: Part, r: &Reading, laptop: bool) -> (Option<f32>, f32) {
    match part {
        Part::Cpu => (r.cpu_temp, if laptop { CPU_FROM_LAPTOP } else { CPU_FROM }),
        Part::Gpu => (r.gpu_temp, if laptop { GPU_FROM_LAPTOP } else { GPU_FROM }),
    }
}

/// What is hot, and what helps. `key` switches to Low; empty when another
/// program has it.
pub fn words(a: &Alarm, mode: Option<Mode>, key: &str) -> (String, String) {
    let name = if a.part == Part::Cpu { "CPU" } else { "GPU" };
    let what = format!("{name} kepanasan {:.0}°", a.at);
    let help = match (a.part, can_cool(a, mode)) {
        (Part::Gpu, _) => "Turunin grafik atau batasi FPS".to_string(),
        (Part::Cpu, true) if key.is_empty() => "Pindah ke Low".into(),
        (Part::Cpu, true) => format!("{key}: ke Low"),
        (Part::Cpu, false) => "Cek kipas dan debunya".into(),
    };
    (what, help)
}

/// Whether Low is still to be had, and would help.
pub fn can_cool(a: &Alarm, mode: Option<Mode>) -> bool {
    a.part == Part::Cpu && mode != Some(Mode::Low)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(cpu: f32, gpu: f32) -> Reading {
        Reading { cpu_temp: Some(cpu), gpu_temp: Some(gpu), ..Reading::default() }
    }

    fn after(w: &mut Watch, r: Reading, n: u32) -> Option<Alarm> {
        (0..n).map(|_| w.see(&r, false)).last().flatten()
    }

    #[test]
    fn a_laptop_may_be_hotter() {
        let (mut desk, mut lap) = (Watch::default(), Watch::default());
        for _ in 0..HOT_FOR {
            desk.see(&at(95.0, 70.0), false);
            lap.see(&at(95.0, 70.0), true);
        }
        assert!(desk.on.is_some() && lap.on.is_none());
    }

    #[test]
    fn a_hot_moment_is_no_alarm_but_staying_hot_is() {
        let mut w = Watch::default();
        assert_eq!(after(&mut w, at(97.0, 70.0), HOT_FOR - 1), None);
        assert_eq!(after(&mut w, at(80.0, 70.0), 1), None);
        assert_eq!(after(&mut w, at(97.0, 70.0), HOT_FOR - 1), None, "counted from the start again");
        assert_eq!(after(&mut w, at(97.0, 70.0), 1), Some(Alarm { part: Part::Cpu, at: 97.0, says: true }));
    }

    #[test]
    fn a_card_that_holds_itself_at_its_usual_limit_is_fine() {
        let mut w = Watch::default();
        assert_eq!(after(&mut w, at(75.0, 84.0), 600), None);
        assert_eq!(after(&mut w, at(75.0, 89.0), HOT_FOR).unwrap().part, Part::Gpu);
    }

    #[test]
    fn it_stays_until_it_is_clearly_cooler_for_a_while() {
        let mut w = Watch::default();
        after(&mut w, at(95.0, 60.0), HOT_FOR);
        assert!(after(&mut w, at(90.0, 60.0), 30).is_some(), "just below isn't cool");
        assert!(after(&mut w, at(70.0, 60.0), COOL_FOR - 1).is_some());
        assert!(after(&mut w, at(95.0, 60.0), 1).is_some());
        assert_eq!(after(&mut w, at(70.0, 60.0), COOL_FOR), None);
        assert_eq!(after(&mut w, Reading::default(), 50), None, "nothing measured, nothing hot");
    }

    #[test]
    fn the_words_come_and_go_so_the_numbers_can_be_read_too() {
        let mut w = Watch::default();
        after(&mut w, at(95.0, 60.0), HOT_FOR - 1);
        let says: Vec<bool> = (0..WORDS_EVERY * 2).map(|_| w.see(&at(95.0, 60.0), false).unwrap().says).collect();
        assert!(says[0] && !says[WORDS_FOR as usize] && says[WORDS_EVERY as usize]);
        assert_eq!(says.iter().filter(|s| **s).count() as u32, WORDS_FOR * 2);
    }

    #[test]
    fn it_advises_only_what_helps() {
        let a = |part| Alarm { part, at: 93.4, says: true };
        assert_eq!(words(&a(Part::Cpu), Some(Mode::Performance), "Ctrl+Alt+L"), ("CPU kepanasan 93°".into(), "Ctrl+Alt+L: ke Low".into()));
        assert_eq!(words(&a(Part::Cpu), Some(Mode::Low), "Ctrl+Alt+L").1, "Cek kipas dan debunya");
        assert!(!words(&a(Part::Gpu), Some(Mode::Performance), "Ctrl+Alt+L").1.contains("Low"), "Low does nothing for the card");
        assert!(can_cool(&a(Part::Cpu), None) && !can_cool(&a(Part::Gpu), None));
    }
}
