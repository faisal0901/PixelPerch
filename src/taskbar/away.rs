//! What a click on an icon of the dock's own look sets going: a window into its
//! icon or out of it (`genie.rs`), and an icon that hops until its app is there.

use std::time::Instant;

use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

use super::bar::BarHit;
use super::genie::{Genie, Stage};
use super::hide::Place;
use super::{Host, soft, winwatch};
use crate::layout::RectI;
use crate::log;

/// Looks whether the stage is still needed.
pub(super) const TIMER_STAGE: usize = 19;
const STAGE_MS: u32 = 5000;
/// An app without a window by then has gone to the tray, or nowhere.
const STARTS_MS: u128 = 8000;

/// An app that was started and has no window yet.
pub(super) struct Starting {
    bar: usize,
    key: String,
    since: Instant,
}

/// A window on its way, and its dock.
pub(super) struct Going {
    genie: Genie,
    bar: usize,
}

impl Host {
    /// Window `h` comes forward, out of its icon on dock `i` if it was in it.
    pub(super) fn bring(&mut self, i: usize, h: isize) {
        if !(winwatch::is_minimised(h) && self.send(i, h, false)) {
            winwatch::activate(h);
        }
    }

    /// Window `h` goes into its icon on dock `i`.
    pub(super) fn put_away(&mut self, i: usize, h: isize) {
        if !self.send(i, h, true) {
            winwatch::minimize(h);
        }
    }

    /// A click while `h` is on its way sends it back. Whether it was.
    pub(super) fn turn_back(&mut self, h: isize) -> bool {
        self.going.as_mut().filter(|g| g.genie.window == h).is_some_and(|g| g.genie.turn())
    }

    fn icon_of(&self, i: usize, h: isize) -> Option<RectI> {
        let g = self.bar_groups(i).iter().position(|g| g.windows.contains(&h))?;
        self.bars.get(i)?.icon_on_screen(g)
    }

    fn sends_windows(&self) -> bool {
        soft() && self.cfg.genie && crate::ui::hover::animations_on()
    }

    /// Whether `h` is on its way now; if not, Windows does it.
    pub(super) fn send(&mut self, i: usize, h: isize, into: bool) -> bool {
        // The one before is where it was going.
        self.going = None;
        if !self.sends_windows() || self.bars[i].hiding.place() != Place::Out {
            return false;
        }
        let Some(icon) = self.icon_of(i, h) else { return false };
        self.warm(i);
        let (Some(stage), b) = (&mut self.stage, &self.bars[i]) else { return false };
        let was = self.homes.get(&h).copied();
        let Some(genie) = Genie::start(stage, h, into, icon, self.side, b.hwnd, &b.monitor, was) else { return false };
        if into {
            self.homes.insert(h, genie.place);
        }
        self.going = Some(Going { genie, bar: i });
        self.wake();
        true
    }

    /// The pointer came to dock `i`: a click may follow.
    pub(super) fn warm(&mut self, i: usize) {
        if self.stage.is_some() || !self.sends_windows() {
            return;
        }
        match Stage::open(&self.dev, self.bars[i].monitor.rect) {
            Ok(s) => {
                self.stage = Some(s);
                unsafe {
                    SetTimer(Some(self.bars[i].hwnd), TIMER_STAGE, STAGE_MS, None);
                }
            }
            Err(e) => log::debug(&format!("genie: no stage: {e}")),
        }
    }

    pub(super) fn on_stage_timer(&mut self, i: usize) {
        if self.hover.is_none() && self.going.is_none() {
            self.stage = None;
            unsafe {
                let _ = KillTimer(Some(self.bars[i].hwnd), TIMER_STAGE);
            }
        }
    }

    /// The next frame of what is on its way.
    pub(super) fn step_away(&mut self, dt: f32, pace: f32) {
        if let Some((bar, window)) = self.going.as_ref().map(|g| (g.bar, g.genie.window)) {
            let icon = self.icon_of(bar, window);
            let on = self.going.as_mut().is_some_and(|g| g.genie.step(&self.dev, self.stage.as_mut(), icon, dt, pace));
            if !on {
                self.going = None;
            }
        }
        if self.starting.iter().any(|s| s.since.elapsed().as_millis() > STARTS_MS) {
            self.see_started();
        }
    }

    /// The app on button `g` of dock `i` starts: its icon hops, and until it has
    /// a window when it had none.
    pub(super) fn starts(&mut self, i: usize, g: usize) {
        self.hop(i, g);
        let Some(group) = self.bar_groups(i).get(g).cloned() else { return };
        if soft() && group.windows.is_empty() && !self.starting.iter().any(|s| s.bar == i && s.key == group.key) {
            self.bars[i].keep_hopping(g, true);
            self.starting.push(Starting { bar: i, key: group.key, since: Instant::now() });
        }
    }

    /// Icons whose app has come (or won't) stop hopping.
    pub(super) fn see_started(&mut self) {
        for s in std::mem::take(&mut self.starting) {
            if s.bar >= self.bars.len() {
                continue;
            }
            let groups = self.bar_groups(s.bar);
            let g = groups.iter().position(|g| g.key == s.key);
            let late = s.since.elapsed().as_millis() > STARTS_MS;
            match g {
                Some(g) if late || !groups[g].windows.is_empty() => self.bars[s.bar].keep_hopping(g, false),
                Some(_) => self.starting.push(s),
                // Its button is gone, or another one by now: none hops on.
                None => self.bars[s.bar].wave.land_all(),
            }
        }
    }

    /// The docks are made anew: nothing goes on that belongs to the old ones.
    pub(super) fn drop_away(&mut self) {
        self.going = None;
        self.stage = None;
        self.starting.clear();
    }

    /// The icon held down on dock `i` is darker.
    pub(super) fn press_icon(&mut self, i: usize, at: Option<BarHit>) {
        let task = match at {
            Some(BarHit::Task(g)) if soft() => Some(g),
            _ => None,
        };
        if self.bars[i].pressed != task {
            self.bars[i].pressed = task;
            self.bars[i].draw_lens(&self.dev, &self.text, &self.theme);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{HOST, enter, shutdown, sync};
    use super::*;
    use crate::config::{BarLook, BarShape, Config, TaskbarCfg};
    use crate::events::EventSender;
    use crate::render::device::RenderDevice;
    use windows::Win32::Foundation::HWND;

    /// A stand-in's window goes into its button on a dock over the real one, is
    /// sent back half way, and comes out again; an app that never comes makes
    /// its icon hop for a while.
    /// cargo test live_away -- --ignored --nocapture
    #[test]
    #[ignore = "shows a dock and a window for some seconds"]
    fn live_away() {
        use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, GetWindowThreadProcessId, MSG, PM_REMOVE, PeekMessageW};
        let until = |what: &str, ms: u64, done: &dyn Fn() -> bool| {
            let from = Instant::now();
            while !done() && from.elapsed().as_millis() < u128::from(ms) {
                let mut m = MSG::default();
                while unsafe { PeekMessageW(&mut m, None, 0, 0, PM_REMOVE) }.as_bool() {
                    unsafe { DispatchMessageW(&m) };
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            println!("{what}: {} after {:?}", done(), from.elapsed());
            done()
        };
        fn host<R>(f: impl FnOnce(&mut Host) -> R) -> R {
            enter(|h| f(h.as_mut().unwrap())).unwrap()
        }
        let mut child = std::process::Command::new(std::env::current_exe().unwrap()).args(["stand_in_window", "--ignored"]).stdout(std::process::Stdio::null()).spawn().unwrap();
        let _queue = crate::ui_thread().unwrap();
        let dev = RenderDevice::new().unwrap();
        let (tx, _rx) = EventSender::new(HWND::default());
        let mut cfg = Config::default();
        cfg.taskbar = TaskbarCfg { preview: true, look: BarLook::Dock, shape: BarShape::Island, height: 64.0, gap: 14.0, autohide: false, pinned: Some(vec!["C:\\none\\gone.exe".into()]), ..cfg.taskbar };
        until("the stand-in is there", 1500, &|| false);
        sync(&cfg, &dev, &tx);
        until("the dock is there", 800, &|| false);
        let window = host(|h| h.bar_groups(0)).into_iter().flat_map(|g| g.windows).find(|h| {
            let mut p = 0;
            unsafe { GetWindowThreadProcessId(HWND(*h as *mut _), Some(&mut p)) };
            p == child.id()
        });
        let Some(w) = window else {
            let _ = child.kill();
            panic!("no stand-in on the dock");
        };
        let still = || HOST.with_borrow(|h| h.as_ref().unwrap().going.is_none());
        // What fails here must not leave a dock or a window behind.
        let mut wrong = Vec::new();
        let mut check = |ok: bool, what: &'static str| if !ok { wrong.push(what) };
        host(|h| h.warm(0));
        until("the stage is up", 200, &|| false);
        host(|h| h.put_away(0, w));
        check(!still(), "it is on its way");
        check(until("into its icon", 1500, &still) && winwatch::is_minimised(w), "it went in");
        host(|h| h.bring(0, w));
        check(until("out of it", 2000, &still) && !winwatch::is_minimised(w), "it came out");
        host(|h| h.put_away(0, w));
        until("half way", 280, &|| false);
        check(host(|h| h.turn_back(w)), "it turned");
        check(until("back again", 2000, &still) && !winwatch::is_minimised(w), "it came back");
        let g = host(|h| h.bar_groups(0)).iter().position(|g| g.windows.is_empty());
        if let Some(g) = g {
            host(|h| h.starts(0, g));
            until("it hops on", 2500, &|| false);
            check(host(|h| h.bars[0].wave.moving() && h.starting.len() == 1), "it still hops");
            host(|h| h.starting[0].since -= std::time::Duration::from_secs(9));
            let rest = || HOST.with_borrow(|h| !h.as_ref().unwrap().bars[0].wave.moving());
            check(until("it gave up", 2500, &rest), "it comes down");
        } else {
            check(false, "a pin without a window");
        }
        check(until("frames end", 1500, &|| HOST.with_borrow(|h| h.as_ref().unwrap().beat.is_none())), "no frames once all is still");
        shutdown();
        let _ = child.kill();
        assert!(wrong.is_empty(), "{wrong:?}");
    }

    /// The mouse on an app's button, as Windows tells of it: press, let go, and
    /// the window goes and comes, whether as a genie or not.
    /// cargo test live_clicks -- --ignored --nocapture
    #[test]
    #[ignore = "shows a dock and a window for some seconds"]
    fn live_clicks() {
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, GetWindowThreadProcessId, MSG, PM_REMOVE, PeekMessageW, PostMessageW, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE};
        let until = |ms: u64, done: &dyn Fn() -> bool| {
            let from = Instant::now();
            let mut longest = 0;
            while !done() && from.elapsed().as_millis() < u128::from(ms) {
                let t = Instant::now();
                let mut m = MSG::default();
                while unsafe { PeekMessageW(&mut m, None, 0, 0, PM_REMOVE) }.as_bool() {
                    unsafe { DispatchMessageW(&m) };
                }
                longest = longest.max(t.elapsed().as_millis());
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            (done(), from.elapsed().as_millis(), longest)
        };
        fn host<R>(f: impl FnOnce(&mut Host) -> R) -> R {
            enter(|h| f(h.as_mut().unwrap())).unwrap()
        }
        let mut child = std::process::Command::new(std::env::current_exe().unwrap()).args(["stand_in_window", "--ignored"]).stdout(std::process::Stdio::null()).spawn().unwrap();
        let _queue = crate::ui_thread().unwrap();
        let dev = RenderDevice::new().unwrap();
        let (tx, _rx) = EventSender::new(HWND::default());
        let mut wrong = Vec::new();
        until(1500, &|| false);
        for genie in [false, true] {
            let mut cfg = Config::default();
            cfg.taskbar = TaskbarCfg { preview: true, look: BarLook::Dock, shape: BarShape::Island, height: 64.0, gap: 14.0, autohide: false, genie, pinned: Some(Vec::new()), ..cfg.taskbar };
            sync(&cfg, &dev, &tx);
            until(700, &|| false);
            let found = host(|h| h.bar_groups(0)).into_iter().enumerate().find_map(|(g, group)| {
                let w = *group.windows.first()?;
                let mut p = 0;
                unsafe { GetWindowThreadProcessId(HWND(w as *mut _), Some(&mut p)) };
                (p == child.id()).then_some((g, w))
            });
            let Some((g, w)) = found else {
                wrong.push(format!("genie {genie}: no stand-in on the dock"));
                continue;
            };
            for minimised in [true, false, true, false] {
                let (bar, x, y) = host(|h| {
                    let (r, b) = (h.bars[0].icon_on_screen(g).unwrap(), h.bars[0].rect);
                    (h.bars[0].hwnd, (r.left + r.right) / 2 - b.left, (r.top + r.bottom) / 2 - b.top)
                });
                for msg in [WM_MOUSEMOVE, WM_LBUTTONDOWN, WM_LBUTTONUP] {
                    let _ = unsafe { PostMessageW(Some(bar), msg, WPARAM(usize::from(msg == WM_LBUTTONDOWN)), LPARAM(((y as isize) << 16) | (x as isize & 0xFFFF))) };
                    until(60, &|| false);
                }
                let (ok, ms, longest) = until(2500, &|| winwatch::is_minimised(w) == minimised && HOST.with_borrow(|h| h.as_ref().unwrap().going.is_none()));
                println!("genie {genie}, minimised {minimised}: {ok} after {ms} ms, the longest pause {longest} ms");
                if !ok {
                    wrong.push(format!("genie {genie}, minimised {minimised}"));
                }
                until(350, &|| false);
            }
        }
        shutdown();
        let _ = child.kill();
        assert!(wrong.is_empty(), "{wrong:?}");
    }
}
