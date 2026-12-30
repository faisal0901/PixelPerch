//! When the PC is to go off, and what stands in the way. Only decides: times come
//! in from outside (Unix, ms), and nothing here touches Windows.

use chrono::{Days, Local, NaiveTime, TimeZone};
use serde::{Deserialize, Serialize};

/// The last minute is always shown.
pub const LAST_MS: i64 = 60_000;
/// Nobody has worked for so long: they are done, not between two steps.
const QUIET_MS: i64 = 10_000;
/// Later than this (the PC slept): it isn't meant any more.
const LATE_MS: i64 = 5 * MINUTE;
/// The PC slept for a moment in the last minute, which then begins again.
const GAP_MS: i64 = 15_000;
/// The clock is looked at at least so often: it may be set, or the PC sleep.
const LOOK_MS: i64 = 20_000;
/// The PC was started at the same moment, give or take a clock that was set.
const SAME_BOOT_MS: i64 = 2 * MINUTE;
pub const LATER_MIN: i64 = 15;
pub const MINUTE: i64 = 60_000;
const DAY_MIN: u32 = 24 * 60;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum End {
    #[default]
    Off,
    Sleep,
    Hibernate,
}

impl End {
    pub const ALL: [End; 3] = [End::Off, End::Sleep, End::Hibernate];

    /// On a button.
    pub fn verb(self) -> &'static str {
        match self {
            End::Off => "Matiin",
            End::Sleep => "Sleep",
            End::Hibernate => "Hibernate",
        }
    }

    /// "PC mati jam 23.00".
    pub fn word(self) -> &'static str {
        match self {
            End::Off => "mati",
            End::Sleep => "sleep",
            End::Hibernate => "hibernate",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum How {
    /// After so many minutes.
    #[default]
    In,
    /// At a time of day.
    At,
    /// Once Claude is done.
    Claude,
}

/// What is chosen on the page, there again the next time.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Choice {
    pub end: End,
    pub how: How,
    pub minutes: u32,
    /// Minutes since midnight.
    pub at: u32,
    pub daily: bool,
}

impl Default for Choice {
    fn default() -> Self {
        Choice { end: End::Off, how: How::In, minutes: 60, at: 23 * 60 + 30, daily: false }
    }
}

impl Choice {
    /// `at`, so many minutes later or earlier.
    pub fn move_at(&mut self, by: i32) {
        self.at = (self.at as i32 + by).rem_euclid(DAY_MIN as i32) as u32;
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    pub end: End,
    pub how: How,
    pub at: u32,
    pub daily: bool,
    /// When; not known while Claude is waited for.
    pub due: Option<i64>,
    /// Claude was at work since: only then can it be done.
    pub seen: bool,
    /// When the PC was started. A plan for once ends with that.
    pub boot: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    Claude,
    Game,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stage {
    #[default]
    Far,
    /// Its time has come, but somebody is still at it.
    Held(Why),
    /// The last minute.
    Last,
}

/// What goes on.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Seen {
    /// The conversations in which Claude is at work.
    pub claude: Vec<String>,
    /// A game is in front.
    pub game: bool,
}

impl Seen {
    fn why(&self) -> Option<Why> {
        if !self.claude.is_empty() { Some(Why::Claude) } else { self.game.then_some(Why::Game) }
    }
}

/// How long to wait for the next look, and whether it is also at what goes on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pace {
    pub wait: i64,
    pub look: bool,
}

#[derive(Default, Debug)]
pub struct Schedule {
    pub choice: Choice,
    pub plan: Option<Plan>,
    pub stage: Stage,
    /// Since when nothing has stood in the way.
    quiet: Option<i64>,
    /// The last look.
    beat: i64,
    /// Counts the last minutes, so that a new one is shown anew.
    pub run: u64,
}

/// The next time it is `at` minutes past midnight, after `after`.
pub fn next_at(at: u32, after: i64) -> i64 {
    let far = after + i64::from(DAY_MIN) * MINUTE;
    let (Some(time), Some(day)) = (NaiveTime::from_num_seconds_from_midnight_opt(at % DAY_MIN * 60, 0), Local.timestamp_millis_opt(after).single()) else { return far };
    // One more day than needed: a time may be missing when the clocks change.
    let days = (0..3).filter_map(|n| day.date_naive().checked_add_days(Days::new(n)));
    days.filter_map(|d| Local.from_local_datetime(&d.and_time(time)).earliest()).map(|t| t.timestamp_millis()).find(|t| *t > after).unwrap_or(far)
}

/// "23.30".
pub fn clock(minute_of_day: u32) -> String {
    format!("{:02}.{:02}", minute_of_day / 60 % 24, minute_of_day % 60)
}

/// The time of day at `at` (Unix, ms), a started minute counting whole.
pub fn time_of(at: i64) -> String {
    Local.timestamp_millis_opt(at + MINUTE / 2).single().map_or(String::new(), |t| t.format("%H.%M").to_string())
}

/// "1 j 02 m", "58 mnt": a started minute counts whole.
pub fn left_words(ms: i64) -> String {
    let m = (ms.max(0) + MINUTE - 1) / MINUTE;
    if m >= 60 { format!("{} j {:02} m", m / 60, m % 60) } else { format!("{m} mnt") }
}

impl Schedule {
    /// Goes on with a plan from before the app was last closed, if it still counts.
    pub fn take_up(&mut self, plan: Option<Plan>, now: i64, boot: i64) {
        self.plan = plan.and_then(|mut p| {
            let past = p.due.is_some_and(|d| d <= now);
            if p.daily {
                if past {
                    p.due = Some(next_at(p.at, now));
                }
                return Some(p);
            }
            // For once, and the PC was off since: that was it.
            ((p.boot - boot).abs() < SAME_BOOT_MS && !past).then_some(p)
        });
        self.stage = Stage::Far;
    }

    pub fn start(&mut self, now: i64, boot: i64) {
        let c = self.choice;
        let due = match c.how {
            How::In => Some(now + i64::from(c.minutes) * MINUTE),
            How::At => Some(next_at(c.at, now)),
            How::Claude => None,
        };
        self.plan = Some(Plan { end: c.end, how: c.how, at: c.at, daily: c.how == How::At && c.daily, due, seen: false, boot });
        self.stage = Stage::Far;
        self.quiet = None;
        self.beat = now;
    }

    pub fn cancel(&mut self) {
        self.plan = None;
        self.stage = Stage::Far;
        self.quiet = None;
    }

    /// A quarter of an hour more, this once.
    pub fn later(&mut self, now: i64) {
        let held = matches!(self.stage, Stage::Held(_));
        let Some(p) = &mut self.plan else { return };
        let Some(due) = p.due else { return };
        p.due = Some(if held { now } else { due.max(now) } + LATER_MIN * MINUTE);
        if p.how == How::Claude {
            p.how = How::In;
        }
        self.stage = Stage::Far;
        self.quiet = None;
    }

    /// Not today; a plan for once is over with that.
    pub fn skip(&mut self, now: i64) {
        match &mut self.plan {
            Some(p) if p.daily => p.due = Some(next_at(p.at, p.due.unwrap_or(now).max(now))),
            p => *p = None,
        }
        self.stage = Stage::Far;
        self.quiet = None;
    }

    fn last_minute(&mut self, now: i64) {
        if let Some(p) = &mut self.plan {
            p.due = Some(now + LAST_MS);
        }
        self.stage = Stage::Last;
        self.quiet = None;
        self.run += 1;
    }

    /// Whether nothing has stood in the way for long enough.
    fn is_quiet(&mut self, now: i64) -> bool {
        now - *self.quiet.get_or_insert(now) >= QUIET_MS
    }

    /// Looks again. What comes back is to be done now; the plan for it is over by
    /// then, so that it can't happen twice.
    pub fn step(&mut self, now: i64, seen: Option<&Seen>) -> Option<End> {
        let gap = now - std::mem::replace(&mut self.beat, now);
        let plan = self.plan.as_mut()?;
        let Some(due) = plan.due else {
            let seen = seen?;
            if !seen.claude.is_empty() {
                plan.seen = true;
                self.quiet = None;
            } else if plan.seen && self.is_quiet(now) {
                self.last_minute(now);
            }
            return None;
        };
        let left = due - now;
        let missed = left < -LATE_MS;
        match self.stage {
            Stage::Far | Stage::Last if missed => self.skip(now),
            Stage::Far if left <= LAST_MS => match seen?.why() {
                Some(w) => self.stage = Stage::Held(w),
                None => self.last_minute(now),
            },
            Stage::Far => {}
            Stage::Held(_) => match seen?.why() {
                Some(w) => {
                    self.stage = Stage::Held(w);
                    self.quiet = None;
                }
                None if self.is_quiet(now) => self.last_minute(now),
                None => {}
            },
            Stage::Last if gap > GAP_MS => self.last_minute(now),
            Stage::Last => match seen.and_then(Seen::why) {
                // Back at work: waited for as before.
                Some(Why::Claude) if plan.how == How::Claude => {
                    plan.due = None;
                    self.stage = Stage::Far;
                }
                Some(w) => self.stage = Stage::Held(w),
                None if left <= 0 => {
                    let end = plan.end;
                    self.skip(now);
                    return Some(end);
                }
                None => {}
            },
        }
        None
    }

    /// When to look next; `none` when there is nothing to wait for. `page`: the
    /// page is open, and tells whether Claude is at work.
    pub fn pace(&self, now: i64, page: bool) -> Option<Pace> {
        let Some(p) = &self.plan else {
            return (page && self.choice.how == How::Claude).then_some(Pace { wait: 5000, look: true });
        };
        let quick = self.quiet.is_some();
        Some(match (self.stage, p.due) {
            (Stage::Last, _) => Pace { wait: 1000, look: true },
            (Stage::Held(_), _) => Pace { wait: if quick { 2000 } else { 5000 }, look: true },
            (_, None) => Pace { wait: if quick { 2000 } else { 10_000 }, look: true },
            (_, Some(due)) => {
                let far = due - LAST_MS - now;
                Pace { wait: far.clamp(200, LOOK_MS), look: far <= LOOK_MS }
            }
        })
    }

    /// For the closed island, and how long that stays true (ms).
    pub fn short(&self, now: i64) -> Option<(String, u32)> {
        let p = self.plan.as_ref()?;
        Some(match (self.stage, p.due) {
            (Stage::Held(_), _) => ("ditunda".into(), LOOK_MS as u32),
            (_, None) => ("nunggu Claude".into(), LOOK_MS as u32),
            (_, Some(due)) => {
                let left = (due - now).max(0);
                (left_words(left), ((left + MINUTE - 1) % MINUTE + 2) as u32)
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-30, 22:00 here.
    fn ten() -> i64 {
        Local.with_ymd_and_hms(2026, 12, 30, 22, 0, 0).unwrap().timestamp_millis()
    }

    fn at(day: u32, h: u32, m: u32) -> i64 {
        Local.with_ymd_and_hms(2026, 12, day, h, m, 0).unwrap().timestamp_millis()
    }

    fn with(choice: Choice) -> Schedule {
        let mut s = Schedule { choice, ..Schedule::default() };
        s.start(ten(), 0);
        s
    }

    fn work(claude: &[&str], game: bool) -> Seen {
        Seen { claude: claude.iter().map(|c| c.to_string()).collect(), game }
    }

    /// Lets time pass as the watch does, until something is to be done or `until`.
    fn pass(s: &mut Schedule, now: &mut i64, until: i64, seen: &Seen) -> Option<End> {
        while *now < until {
            let Some(p) = s.pace(*now, false) else { break };
            *now += p.wait;
            if let Some(e) = s.step(*now, p.look.then_some(seen)) {
                return Some(e);
            }
        }
        None
    }

    #[test]
    fn after_an_hour_there_is_a_last_minute_and_then_it_goes_off_once() {
        let (mut s, mut now) = (with(Choice::default()), ten());
        assert_eq!(pass(&mut s, &mut now, ten() + 58 * MINUTE, &Seen::default()), None);
        assert_eq!((s.stage, s.short(now).unwrap().0.as_str()), (Stage::Far, "2 mnt"));
        assert_eq!(pass(&mut s, &mut now, ten() + 59 * MINUTE + 5000, &Seen::default()), None);
        assert_eq!((s.stage, s.run), (Stage::Last, 1));
        let end = pass(&mut s, &mut now, ten() + 2 * 60 * MINUTE, &Seen::default());
        assert_eq!(end, Some(End::Off));
        assert!((now - ten() - 60 * MINUTE).abs() < 3000, "{} s off", (now - ten()) / 1000 - 3600);
        assert!(s.plan.is_none() && s.pace(now, false).is_none() && s.step(now + 1000, None).is_none());
    }

    #[test]
    fn there_is_always_a_whole_last_minute() {
        // At 23.30, asked for ten seconds before.
        let mut s = Schedule { choice: Choice { how: How::At, ..Choice::default() }, ..Schedule::default() };
        let mut now = at(30, 23, 30) - 10_000;
        s.start(now, 0);
        let from = now;
        assert_eq!(pass(&mut s, &mut now, from + 5 * MINUTE, &Seen::default()), Some(End::Off));
        assert!(now - from >= LAST_MS, "{} ms", now - from);
        // Without knowing what goes on, nothing begins.
        let mut s = with(Choice { minutes: 1, ..Choice::default() });
        assert_eq!((s.step(ten() + 2 * MINUTE, None), s.stage), (None, Stage::Far));
    }

    #[test]
    fn it_waits_for_a_game_or_claude_and_then_for_the_last_minute() {
        for (busy, why) in [(work(&[], true), Why::Game), (work(&["a"], false), Why::Claude), (work(&["a"], true), Why::Claude)] {
            let (mut s, mut now) = (with(Choice { minutes: 30, ..Choice::default() }), ten());
            assert_eq!(pass(&mut s, &mut now, ten() + 90 * MINUTE, &busy), None);
            assert_eq!((s.stage, s.short(now).unwrap().0.as_str()), (Stage::Held(why), "ditunda"));
            let free = now;
            assert_eq!(pass(&mut s, &mut now, free + 10 * MINUTE, &Seen::default()), Some(End::Off));
            assert!(now - free >= LAST_MS + QUIET_MS);
        }
        // Somebody goes back to work in the last minute.
        let (mut s, mut now) = (with(Choice { minutes: 5, ..Choice::default() }), ten());
        pass(&mut s, &mut now, ten() + 4 * MINUTE + 20_000, &Seen::default());
        assert_eq!(s.stage, Stage::Last);
        assert_eq!(pass(&mut s, &mut now, ten() + 20 * MINUTE, &work(&["a"], false)), None);
        assert_eq!(s.stage, Stage::Held(Why::Claude));
    }

    #[test]
    fn once_claude_is_done_means_that_it_has_worked_first() {
        let (mut s, mut now) = (with(Choice { how: How::Claude, end: End::Sleep, ..Choice::default() }), ten());
        // Nobody works yet, for hours.
        assert_eq!(pass(&mut s, &mut now, ten() + 300 * MINUTE, &Seen::default()), None);
        assert_eq!((s.stage, s.short(now).unwrap().0.as_str()), (Stage::Far, "nunggu Claude"));
        assert_eq!(pass(&mut s, &mut now, ten() + 320 * MINUTE, &work(&["a"], false)), None);
        // Two steps of its work: a moment of quiet is not the end.
        let t = now + 4000;
        assert_eq!((s.step(t, Some(&Seen::default())), s.step(t + 2000, Some(&work(&["a"], false)))), (None, None));
        now = t + 2000;
        assert_eq!(s.stage, Stage::Far);
        let done = now;
        assert_eq!(pass(&mut s, &mut now, done + 10 * MINUTE, &Seen::default()), Some(End::Sleep));
        assert!(now - done >= LAST_MS + QUIET_MS && s.plan.is_none());
        // It begins again in the last minute: waited for anew.
        let (mut s, mut now) = (with(Choice { how: How::Claude, ..Choice::default() }), ten());
        pass(&mut s, &mut now, ten() + MINUTE, &work(&["a"], false));
        while s.stage != Stage::Last {
            let next = now + 1;
            pass(&mut s, &mut now, next, &Seen::default());
        }
        let until = now + 5 * MINUTE;
        pass(&mut s, &mut now, until, &work(&["b"], false));
        assert_eq!((s.stage, s.plan.as_ref().unwrap().due), (Stage::Far, None));
    }

    #[test]
    fn every_day_comes_again_and_one_day_can_be_left_out() {
        let daily = Choice { how: How::At, daily: true, ..Choice::default() };
        let (mut s, mut now) = (with(daily), ten());
        assert_eq!(s.plan.as_ref().unwrap().due, Some(at(30, 23, 30)));
        assert_eq!(pass(&mut s, &mut now, at(31, 0, 0), &Seen::default()), Some(End::Off));
        assert_eq!(s.plan.as_ref().unwrap().due, Some(at(31, 23, 30)));
        // Later once, then not at all today: the day after is as planned.
        let mut s = with(daily);
        s.later(ten());
        assert_eq!(s.plan.as_ref().unwrap().due, Some(at(30, 23, 45)));
        s.skip(ten());
        assert_eq!(s.plan.as_ref().unwrap().due, Some(at(31, 23, 30)));
        s.cancel();
        assert!(s.plan.is_none() && s.short(ten()).is_none());
    }

    #[test]
    fn a_time_that_was_slept_through_is_not_made_up_for() {
        // Off in an hour, but the PC slept until the morning.
        let mut s = with(Choice::default());
        assert_eq!((s.step(at(31, 7, 0), Some(&Seen::default())), s.plan.is_none()), (None, true));
        let mut s = with(Choice { how: How::At, daily: true, ..Choice::default() });
        assert_eq!(s.step(at(31, 7, 0), Some(&Seen::default())), None);
        assert_eq!(s.plan.as_ref().unwrap().due, Some(at(31, 23, 30)));
        // In the last minute: it begins again, or is over.
        for (slept, over) in [(3 * MINUTE, false), (60 * MINUTE, true)] {
            let (mut s, mut now) = (with(Choice { minutes: 5, ..Choice::default() }), ten());
            pass(&mut s, &mut now, ten() + 4 * MINUTE + 20_000, &Seen::default());
            assert_eq!(s.step(now + slept, Some(&Seen::default())), None);
            assert_eq!(s.plan.is_none(), over);
            assert!(over || (s.stage == Stage::Last && s.run == 2 && s.plan.as_ref().unwrap().due == Some(now + slept + LAST_MS)));
        }
    }

    #[test]
    fn a_quarter_more_is_from_now_when_it_was_held() {
        let mut s = with(Choice { minutes: 30, ..Choice::default() });
        s.later(ten());
        assert_eq!(s.plan.as_ref().unwrap().due, Some(ten() + 45 * MINUTE));
        s.stage = Stage::Held(Why::Game);
        s.later(ten() + 100 * MINUTE);
        assert_eq!((s.plan.as_ref().unwrap().due, s.stage), (Some(ten() + 115 * MINUTE), Stage::Far));
        // After Claude it is a plan like any other from then on.
        let mut s = with(Choice { how: How::Claude, ..Choice::default() });
        s.later(ten());
        assert_eq!(s.plan.as_ref().unwrap().due, None);
        s.last_minute(ten());
        s.later(ten());
        assert_eq!(s.plan.as_ref().map(|p| (p.how, p.due)), Some((How::In, Some(ten() + 16 * MINUTE))));
    }

    #[test]
    fn a_plan_for_once_ends_when_the_pc_is_started_anew() {
        let (boot, now) = (ten() - 100 * MINUTE, ten() + 5 * MINUTE);
        let mut s = Schedule::default();
        s.start(ten(), boot);
        let plan = s.plan.clone();
        let after = |p: Option<Plan>, now, boot| {
            let mut s = Schedule::default();
            s.take_up(p, now, boot);
            s.plan
        };
        // The app alone was started anew (an update); then the PC.
        assert_eq!(after(plan.clone(), now, boot + 900), plan);
        assert_eq!(after(plan.clone(), now, now - MINUTE), None);
        assert_eq!(after(plan, now + 70 * MINUTE, boot), None);
        s.choice = Choice { how: How::At, daily: true, ..Choice::default() };
        s.start(ten(), boot);
        assert_eq!(after(s.plan.clone(), at(31, 8, 0), at(31, 7, 0)).unwrap().due, Some(at(31, 23, 30)));
        // One day was left out: that stays so.
        s.skip(ten());
        assert_eq!(after(s.plan.clone(), ten() + MINUTE, boot).unwrap().due, Some(at(31, 23, 30)));
    }

    #[test]
    fn times_are_told_as_they_are_read() {
        assert_eq!([left_words(60 * MINUTE), left_words(59 * MINUTE + 1), left_words(58 * MINUTE), left_words(1), left_words(-5)], ["1 j 00 m", "1 j 00 m", "58 mnt", "1 mnt", "0 mnt"]);
        assert_eq!((clock(23 * 60 + 5), time_of(ten() + 45_000)), ("23.05".into(), "22.01".into()));
        let mut c = Choice::default();
        c.move_at(60);
        assert_eq!(clock(c.at), "00.30");
        c.move_at(-45);
        assert_eq!(clock(c.at), "23.45");
        // What the pill shows is drawn again when it changes, and no sooner.
        let s = with(Choice::default());
        let (words, stays) = s.short(ten() + 30_000).unwrap();
        assert_eq!((words.as_str(), s.short(ten() + 30_000 + i64::from(stays)).unwrap().0.as_str()), ("1 j 00 m", "59 mnt"));
        assert_eq!(s.short(ten() + 30_000 + i64::from(stays) - 3).unwrap().0, "1 j 00 m");
    }

    #[test]
    fn what_is_kept_can_be_read_again_also_in_part() {
        let s = with(Choice { how: How::At, daily: true, ..Choice::default() });
        let text = serde_json::to_string(&s.plan).unwrap();
        assert_eq!(serde_json::from_str::<Option<Plan>>(&text).unwrap(), s.plan);
        assert_eq!(serde_json::from_str::<Choice>(r#"{"end":"sleep"}"#).unwrap(), Choice { end: End::Sleep, ..Choice::default() });
    }
}
