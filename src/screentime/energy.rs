//! What the PC took from the socket, day by day, and what that comes to in a
//! month. Only the processor and the graphics card are measured (see
//! `game/watts.rs`); the rest is an estimate, and so is the time in which
//! nothing was measured.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

const JOULES_A_KWH: f64 = 3_600_000.0;

/// A day of the PC.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Energy {
    /// Milliseconds awake, and those of them with watts to go by.
    pub on: u64,
    pub measured: u64,
    /// Joules of the whole PC while measured; the highest watts.
    joules: f64,
    pub most: f32,
    /// Joules by the app in front.
    apps: BTreeMap<String, f64>,
    /// The first and last minute of the day it was awake.
    pub from: u16,
    pub to: u16,
}

impl Energy {
    /// `watts`: of the whole PC.
    pub fn add(&mut self, minute: u16, ms: u64, watts: Option<f32>, front: Option<&str>) {
        if self.on == 0 {
            self.from = minute;
        }
        self.to = minute;
        self.on += ms;
        let Some(all) = watts else { return };
        let joules = f64::from(all) * ms as f64 / 1000.0;
        self.measured += ms;
        self.joules += joules;
        self.most = self.most.max(all);
        if let Some(name) = front {
            *self.apps.entry(name.into()).or_default() += joules;
        }
    }

    /// Of the whole day; time without watts counts like the rest of it.
    /// None when nothing was measured at all.
    pub fn kwh(&self) -> Option<f64> {
        (self.measured > 0).then(|| self.joules / JOULES_A_KWH * self.share())
    }

    pub fn app_kwh(&self, name: &str) -> Option<f64> {
        self.apps.get(name).map(|j| j / JOULES_A_KWH * self.share())
    }

    /// What went by with no app in front: nobody there, mostly.
    pub fn idle_kwh(&self) -> Option<f64> {
        let apps: f64 = self.apps.values().sum();
        self.kwh().map(|all| (all - apps / JOULES_A_KWH * self.share()).max(0.0))
    }

    pub fn average_watts(&self) -> Option<f64> {
        (self.measured > 0).then(|| self.joules / (self.measured as f64 / 1000.0))
    }

    fn share(&self) -> f64 {
        self.on as f64 / self.measured.max(1) as f64
    }
}

/// What to expect of a day.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Usual {
    pub kwh: f64,
    /// Whole days it is the average of; 0: only a first day, not over yet
    /// when counting began.
    pub days: i64,
}

/// The average of the days before `today`, those on which the PC stayed off
/// too. The first day is left out, as counting began somewhere in it.
pub fn usual(days: &BTreeMap<i64, Energy>, today: i64) -> Option<Usual> {
    let kwh = |d: &Energy| d.kwh().unwrap_or(0.0);
    let first = days.range(..=today).find(|(_, d)| d.measured > 0).map(|(n, _)| *n)?;
    let whole = today - first - 1;
    if whole >= 1 {
        let sum: f64 = days.range(first + 1..today).map(|(_, d)| kwh(d)).sum();
        return Some(Usual { kwh: sum / whole as f64, days: whole });
    }
    let most = days.range(first..=today).map(|(_, d)| kwh(d)).fold(0.0, f64::max);
    Some(Usual { kwh: most, days: 0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: u64 = 3_600_000;
    const PLAY: f32 = 200.0;

    fn near(a: Option<f64>, b: f64) -> bool {
        a.is_some_and(|a| (a - b).abs() < 1e-4)
    }

    fn day(hours: u64) -> Energy {
        let mut e = Energy::default();
        e.add(600, hours * HOUR, Some(PLAY), None);
        e
    }

    #[test]
    fn hours_at_some_watts_are_kilowatt_hours() {
        let mut e = Energy::default();
        e.add(480, 2 * HOUR, Some(PLAY), Some("Game"));
        e.add(600, 3 * HOUR, Some(PLAY), None);
        assert!(near(e.kwh(), 1.0) && near(e.app_kwh("Game"), 0.4) && near(e.idle_kwh(), 0.6), "{e:?}");
        assert!(near(e.average_watts(), 200.0) && (e.from, e.to) == (480, 600));
        assert_eq!(e.app_kwh("Other"), None);
    }

    #[test]
    fn time_without_watts_counts_like_the_rest_and_none_at_all_is_not_zero() {
        let mut e = Energy::default();
        e.add(0, HOUR, None, Some("Game"));
        assert_eq!((e.kwh(), e.average_watts(), e.idle_kwh()), (None, None, None));
        e.add(60, HOUR, Some(PLAY), Some("Game"));
        assert!(near(e.kwh(), 0.4) && near(e.app_kwh("Game"), 0.4) && e.measured == HOUR);
    }

    #[test]
    fn a_usual_day_counts_days_off_but_not_the_first_or_today() {
        let days = BTreeMap::from([(100, day(1)), (101, day(5)), (104, day(10)), (105, day(20))]);
        // 101 to 104: 1 + 0 + 0 + 2 kWh.
        assert_eq!(usual(&days, 105).map(|u| (u.days, (u.kwh * 1000.0).round())), Some((4, 750.0)));
        assert_eq!(usual(&BTreeMap::new(), 105), None);
    }

    #[test]
    fn at_first_the_fullest_day_there_is_has_to_do() {
        let two = BTreeMap::from([(100, day(2)), (101, day(5))]);
        assert_eq!(usual(&two, 101).map(|u| (u.days, (u.kwh * 1000.0).round())), Some((0, 1000.0)));
        assert_eq!(usual(&two, 100).map(|u| (u.days, (u.kwh * 1000.0).round())), Some((0, 400.0)));
    }
}
