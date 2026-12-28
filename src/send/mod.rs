//! Files, and words, between a phone and this PC on the same Wi-Fi, without an
//! app on the phone: it scans a QR code (`qr.rs`) and gets a page (`page.html`)
//! from a small server here (`server.rs`). Nothing goes over the internet.
//! This fork's own, Indonesian only like the Agent and Game tabs.

pub mod drop;
pub mod lan;
pub mod panel;
pub mod qr;
pub mod server;

use std::path::PathBuf;

/// Files a phone sends together.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Batch {
    pub id: u64,
    pub files: u32,
    pub done: u32,
    pub bytes: u64,
    pub got: u64,
    /// It ended in the middle.
    pub cut: bool,
    /// Where the last whole one is.
    pub last: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum News {
    /// A phone has opened the page.
    Came,
    /// One wants to send something: `files` 0 for words. Answered with `id`.
    Asked { id: u64, files: u32, bytes: u64 },
    /// That question is over without a yes.
    Unasked(u64),
    /// A phone may send from now on.
    Welcomed,
    Moves(Batch),
    Text(String),
    /// The phone has fetched something of ours.
    Taken,
    /// Nobody was there any more.
    Closed,
    /// The PC is on a network now.
    Network,
    /// Files are over the island, at a point of the screen.
    Over { x: i32, y: i32 },
    Left,
    Dropped { files: Vec<String>, x: i32, y: i32 },
    /// Picked in Windows' dialog.
    Files(Vec<String>),
}
