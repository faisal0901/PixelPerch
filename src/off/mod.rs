//! Turns the PC off (or lets it sleep) when the user has said so: after a while,
//! at a time, or once Claude is done. This fork's own; its words are Indonesian
//! only. `plan.rs` decides, `watch.rs` looks at the clock and at what goes on,
//! `page.rs` is the page in Quick Controls and the warning, `act.rs` does it.

pub mod act;
pub mod page;
pub mod plan;
pub mod watch;

#[derive(Debug)]
pub enum News {
    /// Time to look at the plan again, with what goes on when that was asked for.
    Beat(Option<plan::Seen>),
    /// Windows wouldn't, and why.
    Failed(String),
}
