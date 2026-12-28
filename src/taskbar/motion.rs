//! How things move on the dock with `look = "dock"`: springs that can be sent
//! elsewhere on their way, the wave of icons growing under the pointer, and the
//! hop of one whose app is starting. All of it is stepped once per frame of the
//! screen (`Host::on_frame`), whatever its rate.

/// How much larger the icon right under the pointer gets.
pub const GROWTH: f32 = 0.5;
/// How far the wave reaches to each side, in icons.
pub const REACH: f32 = 2.6;
/// How high a starting app's icon hops (parts of its size).
pub const HOP: f32 = 0.68;
/// A high hop and a small one after it (s).
const HOPS: (f32, f32) = (0.62, 1.15);
const SMALL_HOP: f32 = 0.37;
/// The wave's spring: how long it takes (s) and how little it swings.
const WAVE: (f32, f32) = (0.22, 0.86);

/// Something on its way to `to`, with its speed kept when `to` changes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Spring {
    pub x: f32,
    v: f32,
    pub to: f32,
}

impl Spring {
    pub fn at(x: f32) -> Spring {
        Spring { x, v: 0.0, to: x }
    }

    /// At `x`, on its way to `to`.
    pub fn between(x: f32, to: f32) -> Spring {
        Spring { x, v: 0.0, to }
    }

    pub fn moving(&self) -> bool {
        self.x != self.to || self.v != 0.0
    }

    /// `dt` seconds on. `time` is one swing without damping, `damping` 1 is
    /// none at all: the two numbers Apple describes springs with. `near` is
    /// what is as good as there.
    pub fn step(&mut self, time: f32, damping: f32, dt: f32, near: f32) {
        let w = std::f32::consts::TAU / time.max(0.01);
        // In steps small enough for the stiffest one at any frame rate.
        let n = (dt * 480.0).ceil().max(1.0);
        let h = dt / n;
        for _ in 0..n as usize {
            self.v += (w * w * (self.to - self.x) - 2.0 * damping * w * self.v) * h;
            self.x += self.v * h;
        }
        if (self.to - self.x).abs() < near && self.v.abs() < near * 10.0 {
            *self = Spring::at(self.to);
        }
    }
}

/// `x` closer to `to`, fast at first; `time` (s) is most of the way.
pub fn ease(x: f32, to: f32, time: f32, dt: f32) -> f32 {
    let x = x + (to - x) * (1.0 - (-dt / time.max(0.001)).exp());
    if (to - x).abs() < 0.004 { to } else { x }
}

/// Where the pointer is among cells (start and length along the dock),
/// counted in cells: 2.5 is the middle of the third. Counted so, it stays the
/// same while the cells grow under it.
pub fn place_in(cells: &[(f32, f32)], at: f32) -> Option<f32> {
    let (first, last) = (cells.first()?, cells.last()?);
    if at < first.0 {
        return Some((at - first.0) / first.1.max(1.0));
    }
    match cells.iter().position(|(x, w)| at < x + w) {
        Some(i) => Some(i as f32 + ((at - cells[i].0) / cells[i].1.max(1.0)).clamp(0.0, 1.0)),
        None => Some(cells.len() as f32 + (at - last.0 - last.1) / last.1.max(1.0)),
    }
}

/// How large icon `i` wants to be with the pointer at `place`.
fn wanted(i: usize, place: Option<f32>) -> f32 {
    let Some(place) = place else { return 1.0 };
    let d = (i as f32 + 0.5 - place).abs() / REACH;
    if d >= 1.0 { 1.0 } else { 1.0 + GROWTH * (d * std::f32::consts::FRAC_PI_2).cos().powi(2) }
}

/// The most the wave ever adds to the dock's length, in icons.
pub fn most_added() -> f32 {
    // The sum over all icons is nearly the same wherever the pointer is.
    GROWTH * (REACH + 0.2)
}

/// The icons of one dock.
#[derive(Clone, Debug, Default)]
pub struct Wave {
    icons: Vec<Spring>,
    /// Since when each hops (s), and whether it goes on until it may land.
    hops: Vec<Option<(f32, bool)>>,
}

impl Wave {
    /// There are `n` icons now, the last one "more apps". An app that has come
    /// grows from nothing at the end of the others, where new ones go; those
    /// there from the start are simply there.
    pub fn fit(&mut self, n: usize) {
        let new = if self.icons.is_empty() { Spring::at(1.0) } else { Spring::between(0.0, 1.0) };
        while self.icons.len() < n {
            let at = self.icons.len().saturating_sub(1);
            self.icons.insert(at, new);
            self.hops.insert(at, None);
            if new.x == 1.0 {
                self.icons.resize(n, new);
                self.hops.resize(n, None);
            }
        }
        while self.icons.len() > n {
            let at = self.icons.len().saturating_sub(2);
            self.icons.remove(at);
            self.hops.remove(at);
        }
    }

    /// The next frame, with the pointer at `place` (see `place_in`). `pace`
    /// over 1 takes longer; without `animate` everything is there at once.
    pub fn step(&mut self, place: Option<f32>, pace: f32, animate: bool, dt: f32) {
        for (i, s) in self.icons.iter_mut().enumerate() {
            s.to = wanted(i, place);
            if animate {
                s.step(WAVE.0 * pace, WAVE.1, dt, 0.0005);
            } else {
                *s = Spring::at(s.to);
            }
        }
        for h in &mut self.hops {
            *h = h.map(|(t, on)| {
                let t = t + dt / pace;
                (if on && t >= HOPS.0 { t - HOPS.0 } else { t }, on)
            });
            *h = h.filter(|(t, _)| animate && *t < HOPS.1);
        }
    }

    pub fn hop(&mut self, i: usize) {
        if let Some(h) = self.hops.get_mut(i) {
            h.get_or_insert((0.0, false));
        }
    }

    /// Whether icon `i`, which hops, does so until told otherwise. Then it
    /// comes down as from any hop.
    pub fn keep_hopping(&mut self, i: usize, on: bool) {
        if let Some(Some(h)) = self.hops.get_mut(i) {
            h.1 = on;
        }
    }

    pub fn land_all(&mut self) {
        self.hops.iter_mut().flatten().for_each(|h| h.1 = false);
    }

    /// How large icon `i` is (1 is its usual size).
    pub fn size(&self, i: usize) -> f32 {
        self.icons.get(i).map_or(1.0, |s| s.x)
    }

    /// How high it is off the dock (parts of its usual size).
    pub fn rise(&self, i: usize) -> f32 {
        let arc = |t: f32, len: f32| (std::f32::consts::PI * t / len).sin().max(0.0);
        match self.hops.get(i).copied().flatten() {
            Some((t, _)) if t < HOPS.0 => HOP * arc(t, HOPS.0),
            Some((t, _)) => HOP * SMALL_HOP * arc(t - HOPS.0, HOPS.1 - HOPS.0),
            None => 0.0,
        }
    }

    /// Something still moves.
    pub fn moving(&self) -> bool {
        self.icons.iter().any(Spring::moving) || self.hops.iter().any(Option::is_some)
    }

    /// Every icon is where and as large as without a pointer.
    pub fn at_rest(&self) -> bool {
        !self.moving() && self.icons.iter().all(|s| s.x == 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(s: &mut Spring, time: f32, damping: f32, secs: f32, fps: f32) -> Vec<f32> {
        (0..(secs * fps) as usize)
            .map(|_| {
                s.step(time, damping, 1.0 / fps, 0.0005);
                s.x
            })
            .collect()
    }

    #[test]
    fn a_spring_goes_a_little_past_and_comes_to_rest() {
        let mut s = Spring { to: 1.0, ..Spring::at(0.35) };
        let path = run(&mut s, 0.42, 0.74, 1.5, 60.0);
        let most = path.iter().copied().fold(0.0, f32::max);
        assert!(most > 1.005 && most < 1.04, "{most}");
        assert!(!s.moving() && s.x == 1.0);
    }

    #[test]
    fn it_moves_the_same_at_any_frame_rate() {
        let at = |fps: f32| {
            let mut s = Spring { to: 1.0, ..Spring::at(0.0) };
            run(&mut s, 0.4, 0.8, 0.15, fps);
            s.x
        };
        assert!((at(60.0) - at(240.0)).abs() < 0.03, "{} {}", at(60.0), at(240.0));
    }

    #[test]
    fn sent_elsewhere_on_its_way_it_doesnt_stop_first() {
        let mut s = Spring { to: 100.0, ..Spring::at(0.0) };
        run(&mut s, 0.4, 0.8, 0.1, 60.0);
        let (x, v) = (s.x, s.v);
        s.to = 200.0;
        s.step(0.4, 0.8, 1.0 / 60.0, 0.1);
        assert!(v > 0.0 && s.v > v * 0.9 && s.x > x);
    }

    #[test]
    fn the_pointer_is_counted_in_cells_however_large_they_are() {
        let even = [(10.0, 50.0), (60.0, 50.0), (110.0, 50.0)];
        assert_eq!(place_in(&even, 85.0), Some(1.5));
        assert_eq!(place_in(&[(0.0, 60.0), (60.0, 80.0), (140.0, 60.0)], 100.0), Some(1.5));
        assert_eq!(place_in(&even, -15.0), Some(-0.5), "before the first");
        assert_eq!(place_in(&even, 185.0), Some(3.5), "past the last");
        assert_eq!(place_in(&[], 3.0), None);
    }

    #[test]
    fn the_wave_is_highest_under_the_pointer_and_goes_down_again() {
        let mut w = Wave::default();
        w.fit(9);
        assert!(w.at_rest());
        (0..60).for_each(|_| w.step(Some(4.5), 1.0, true, 1.0 / 60.0));
        assert!((w.size(4) - 1.0 - GROWTH).abs() < 0.001);
        assert!(w.size(4) > w.size(5) && w.size(5) > w.size(6) && w.size(8) == 1.0);
        assert!((w.size(3) - w.size(5)).abs() < 0.001, "the same to both sides");
        assert!(!w.moving() && !w.at_rest(), "it stays while the pointer does");
        (0..90).for_each(|_| w.step(None, 1.0, true, 1.0 / 60.0));
        assert!(w.at_rest());
    }

    #[test]
    fn the_dock_never_gets_longer_than_there_is_room_for() {
        for k in 0..100 {
            let place = 5.0 + k as f32 / 100.0;
            let added: f32 = (0..12).map(|i| wanted(i, Some(place)) - 1.0).sum();
            assert!(added <= most_added(), "{place}: {added}");
        }
    }

    #[test]
    fn a_starting_app_hops_twice_and_a_second_click_doesnt_start_over() {
        let mut w = Wave::default();
        w.fit(3);
        w.hop(1);
        let mut path = Vec::new();
        for k in 0..90 {
            if k == 10 {
                w.hop(1);
            }
            w.step(None, 1.0, true, 1.0 / 60.0);
            path.push(w.rise(1));
        }
        let most = path.iter().copied().fold(0.0, f32::max);
        assert!((most - HOP).abs() < 0.02);
        let tops = path.windows(3).filter(|p| p[1] > p[0] && p[1] >= p[2]).count();
        assert_eq!(tops, 2);
        assert!(w.at_rest() && w.rise(0) == 0.0);
    }

    #[test]
    fn it_hops_until_its_app_is_there_and_then_comes_down() {
        let mut w = Wave::default();
        w.fit(3);
        w.hop(1);
        w.keep_hopping(1, true);
        let highest = |w: &mut Wave, s: f32| (0..(s * 60.0) as usize).map(|_| { w.step(None, 1.0, true, 1.0 / 60.0); w.rise(1) }).fold(0.0, f32::max);
        for _ in 0..5 {
            assert!(highest(&mut w, HOPS.0) > HOP * 0.95, "as high every time");
        }
        w.keep_hopping(1, false);
        highest(&mut w, HOPS.0);
        assert!(highest(&mut w, HOPS.1) < HOP * 0.5 && w.at_rest());
        w.keep_hopping(1, true);
        assert!(w.at_rest(), "one that doesn't hop isn't made to");
    }

    #[test]
    fn an_app_that_has_come_grows_from_nothing_before_the_last_slot() {
        let mut w = Wave::default();
        w.fit(4);
        assert!(w.at_rest(), "those there from the start are simply there");
        w.fit(5);
        assert_eq!((0..5).map(|i| w.size(i)).collect::<Vec<_>>(), [1.0, 1.0, 1.0, 0.0, 1.0]);
        assert!(w.moving());
        (0..60).for_each(|_| w.step(None, 1.0, true, 1.0 / 60.0));
        assert!(w.at_rest());
        w.fit(3);
        assert!(w.at_rest() && w.size(2) == 1.0);
        w.fit(0);
        assert!(w.at_rest());
    }

    #[test]
    fn with_windows_animations_off_nothing_moves_on_its_own() {
        let mut w = Wave::default();
        w.fit(3);
        w.hop(0);
        w.step(Some(1.5), 1.0, false, 0.016);
        assert!(!w.moving() && w.size(1) == 1.0 + GROWTH && w.rise(0) == 0.0);
    }
}
