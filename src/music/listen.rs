//! How loud the music is right now, low notes to high ones, for the bars on the
//! closed island. Windows gives every program what goes to the speakers
//! ("loopback"); it is looked at in memory, 30 times a second and only while
//! the bars can be seen, and never kept.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX, eConsole, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
use windows::core::Result;

use crate::events::{AppEvent, EventSender};
use crate::log;

/// How high each bar stands, 0 to 1: bass first.
pub type Levels = [f32; 4];

const EVERY: Duration = Duration::from_millis(33);
/// Another try after the speakers went away or couldn't be heard.
const AGAIN: Duration = Duration::from_secs(2);
/// Samples looked at together: 43 ms at 48 kHz, enough to tell low notes apart.
const SIZE: usize = 2048;
/// Where each bar's notes begin and end (Hz).
const BANDS: [(f32, f32); 4] = [(40.0, 160.0), (160.0, 600.0), (600.0, 2400.0), (2400.0, 10_000.0)];
/// Quieter than this is silence, not very quiet music.
const SILENCE: f32 = 0.0004;
/// How fast the loudest heard so far is forgotten, a look at a time: a quiet
/// song fills the bars too after some seconds.
const FORGET: f32 = 0.995;

/// Listens while it is there.
pub struct Listener(Arc<AtomicBool>);

impl Listener {
    pub fn start(tx: EventSender) -> Listener {
        let stop = Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        crate::net::spawn("music-bars", move || {
            while !s.load(Ordering::Relaxed) {
                if let Err(e) = listen(&s, &tx) {
                    log::debug(&format!("music bars: {e}"));
                    // Not at once: the next speakers may need a moment.
                    let from = std::time::Instant::now();
                    while from.elapsed() < AGAIN && !s.load(Ordering::Relaxed) {
                        std::thread::sleep(EVERY);
                    }
                }
            }
        });
        Listener(stop)
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

fn listen(stop: &AtomicBool, tx: &EventSender) -> Result<()> {
    const BUFFER_100NS: i64 = 2_000_000;
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let client: IAudioClient = all.GetDefaultAudioEndpoint(eRender, eConsole)?.Activate(CLSCTX_ALL, None)?;
        let format = client.GetMixFormat()?;
        let WAVEFORMATEX { nChannels, nSamplesPerSec, wBitsPerSample, .. } = std::ptr::read_unaligned(format);
        let began = client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, BUFFER_100NS, 0, format, None);
        CoTaskMemFree(Some(format as *const _));
        began?;
        let capture: IAudioCaptureClient = client.GetService()?;
        client.Start()?;
        let mut ear = Ear::new(nSamplesPerSec as f32);
        while !stop.load(Ordering::Relaxed) {
            std::thread::sleep(EVERY);
            let mut heard = false;
            while capture.GetNextPacketSize()? > 0 {
                let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0u32, 0u32);
                capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                let n = frames as usize * nChannels as usize;
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                    ear.silence(frames as usize);
                } else if wBitsPerSample == 32 {
                    // What Windows mixes in is always these floats.
                    ear.hear(std::slice::from_raw_parts(data as *const f32, n), nChannels as usize);
                }
                capture.ReleaseBuffer(frames)?;
                heard = true;
            }
            if !heard {
                // Nothing plays at all: Windows then sends nothing.
                ear.silence((nSamplesPerSec as f32 * EVERY.as_secs_f32()) as usize);
            }
            tx.send(AppEvent::MusicLevels(ear.levels()));
        }
        client.Stop()
    }
}

/// The last sounds, and what the bars made of them.
struct Ear {
    rate: f32,
    /// The last `SIZE` samples, both sides together.
    last: Vec<f32>,
    loudest: Levels,
    now: Levels,
}

impl Ear {
    fn new(rate: f32) -> Ear {
        Ear { rate, last: vec![0.0; SIZE], loudest: [0.0; 4], now: [0.0; 4] }
    }

    fn hear(&mut self, samples: &[f32], channels: usize) {
        let channels = channels.max(1);
        self.last.extend(samples.chunks_exact(channels).map(|f| f.iter().sum::<f32>() / channels as f32));
        self.trim();
    }

    fn silence(&mut self, frames: usize) {
        self.last.extend(std::iter::repeat_n(0.0, frames.min(SIZE)));
        self.trim();
    }

    fn trim(&mut self) {
        let extra = self.last.len() - SIZE;
        self.last.drain(..extra);
    }

    /// Where the bars go next: up at once, down gently, each measured
    /// against the loudest its own notes have been lately.
    fn levels(&mut self) -> Levels {
        let heard = bands(&self.last, self.rate);
        for (i, v) in heard.into_iter().enumerate() {
            self.loudest[i] = (self.loudest[i] * FORGET).max(v);
            // Bars of equal steps for the ear, not for the numbers.
            let want = if v < SILENCE { 0.0 } else { (v / self.loudest[i]).powf(0.7) };
            let by = if want > self.now[i] { 0.65 } else { 0.22 };
            self.now[i] += (want - self.now[i]) * by;
            if self.now[i] < 0.005 {
                self.now[i] = 0.0;
            }
        }
        self.now
    }
}

/// How strong the notes of each bar are in `samples`.
fn bands(samples: &[f32], rate: f32) -> Levels {
    let n = samples.len();
    // Faded at both ends: a cut through a note sounds like many others.
    let window = |i: usize| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / n as f32).cos();
    let mut re: Vec<f32> = samples.iter().enumerate().map(|(i, s)| if s.is_finite() { s * window(i) } else { 0.0 }).collect();
    let mut im = vec![0.0; n];
    fourier(&mut re, &mut im);
    let hz = rate / n as f32;
    BANDS.map(|(from, to)| {
        let (a, b) = ((from / hz).round().max(1.0) as usize, ((to / hz).round() as usize).min(n / 2));
        let power: f32 = (a..b.max(a + 1)).map(|k| re[k] * re[k] + im[k] * im[k]).sum();
        power.sqrt() * 4.0 / n as f32
    })
}

/// The Fourier transform in place; the length is a power of two.
fn fourier(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let step = -std::f32::consts::TAU / len as f32;
        for start in (0..n).step_by(len) {
            for k in 0..len / 2 {
                let (s, c) = (step * k as f32).sin_cos();
                let (a, b) = (start + k, start + k + len / 2);
                let (x, y) = (re[b] * c - im[b] * s, re[b] * s + im[b] * c);
                (re[b], im[b]) = (re[a] - x, im[a] - y);
                (re[a], im[a]) = (re[a] + x, im[a] + y);
            }
        }
        len <<= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f32 = 48_000.0;

    fn note(hz: f32, loud: f32, n: usize) -> Vec<f32> {
        (0..n).map(|i| loud * (std::f32::consts::TAU * hz * i as f32 / RATE).sin()).collect()
    }

    #[test]
    fn each_bar_has_its_own_notes() {
        for (bar, hz) in [(0, 80.0), (1, 330.0), (2, 1200.0), (3, 6000.0)] {
            let b = bands(&note(hz, 0.5, SIZE), RATE);
            let most = (0..4).max_by(|a, c| b[*a].total_cmp(&b[*c])).unwrap();
            assert_eq!(most, bar, "{hz} Hz: {b:?}");
            assert!((0..4).filter(|i| *i != bar).all(|i| b[i] < b[bar] * 0.1), "{hz} Hz: {b:?}");
        }
    }

    #[test]
    fn a_quiet_song_fills_the_bars_and_silence_empties_them() {
        for loud in [0.8, 0.01] {
            let mut ear = Ear::new(RATE);
            let mut last = [0.0; 4];
            for _ in 0..10 {
                ear.hear(&note(80.0, loud, 1600), 1);
                last = ear.levels();
            }
            assert!(last[0] > 0.9 && last[0] <= 1.0, "{loud}: {last:?}");
            for _ in 0..60 {
                ear.silence(1600);
                last = ear.levels();
            }
            assert_eq!(last, [0.0; 4], "{loud}");
        }
    }

    #[test]
    fn a_beat_is_seen_at_once_and_dies_away() {
        let mut ear = Ear::new(RATE);
        (0..5).for_each(|_| {
            ear.hear(&note(80.0, 0.5, 1600), 1);
            ear.levels();
        });
        let loud = ear.now[0];
        ear.silence(SIZE);
        let after = ear.levels()[0];
        assert!(after < loud && after > loud * 0.6, "not cut off: {after} of {loud}");
    }

    #[test]
    fn both_sides_count_and_odd_sounds_do_no_harm() {
        let mut ear = Ear::new(RATE);
        // Left only, as two channels.
        let left: Vec<f32> = note(330.0, 0.5, SIZE).into_iter().flat_map(|s| [s, 0.0]).collect();
        ear.hear(&left, 2);
        assert_eq!(ear.last.len(), SIZE);
        assert!(ear.levels()[1] > 0.5);
        ear.hear(&[f32::NAN, f32::INFINITY, 0.1], 1);
        assert!(ear.levels().iter().all(|l| l.is_finite() && (0.0..=1.0).contains(l)));
        ear.hear(&[], 0);
        ear.silence(1_000_000);
        assert_eq!(ear.last.len(), SIZE);
    }

    /// What the bars would do with what plays now:
    /// cargo test live_listening -- --ignored --nocapture
    #[test]
    #[ignore = "listens to this PC's speakers for some seconds"]
    fn live_listening() {
        let (tx, rx) = EventSender::new(Default::default());
        let l = Listener::start(tx);
        std::thread::sleep(Duration::from_secs(4));
        drop(l);
        let all: Vec<Levels> = rx.try_iter().filter_map(|e| if let AppEvent::MusicLevels(l) = e { Some(l) } else { None }).collect();
        let most = (0..4).map(|i| all.iter().map(|l| l[i]).fold(0.0, f32::max)).collect::<Vec<_>>();
        println!("{} looks in 4 s, at most {most:.2?}", all.len());
        all.iter().step_by(12).for_each(|l| println!("{l:.2?}"));
    }
}
