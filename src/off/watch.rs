//! Looks at the clock for the plan, and only while there is one: every 20 seconds,
//! and every second in the last minute. Only near its end, or while it waits for
//! Claude, does it also look at what goes on.

use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::time::Duration;

use super::News;
use super::plan::{Pace, Seen};
use crate::agent::{history, run};
use crate::events::{AppEvent, EventSender};
use crate::game::found;
use crate::net;

/// Ends its thread when it goes.
pub struct Watch(Sender<(Pace, Vec<String>)>);

/// Who is at work. `games`: `[game] games`.
fn look(games: &[String]) -> Seen {
    let mut claude = history::at_work();
    // Runs of our own have no note; another tab's name says enough.
    if run::working() {
        claude.push("tab Agent".into());
    }
    Seen { claude, game: found::game(found::pid_in_front(), games).is_some() }
}

impl Watch {
    pub fn start(tx: EventSender) -> Watch {
        let (to, from) = channel::<(Pace, Vec<String>)>();
        net::spawn("off-watch", move || {
            let Ok((mut pace, mut games)) = from.recv() else { return };
            loop {
                match from.recv_timeout(Duration::from_millis(pace.wait.max(0) as u64)) {
                    Ok(next) => (pace, games) = next,
                    Err(RecvTimeoutError::Disconnected) => return,
                    Err(RecvTimeoutError::Timeout) => {
                        tx.send(AppEvent::Off(News::Beat(pace.look.then(|| look(&games)))));
                        // Told again after each look; if not, no faster than this.
                        pace.wait = pace.wait.max(1000);
                    }
                }
            }
        });
        Watch(to)
    }

    /// The next look is then.
    pub fn set(&self, pace: Pace, games: Vec<String>) {
        let _ = self.0.send((pace, games));
    }
}
