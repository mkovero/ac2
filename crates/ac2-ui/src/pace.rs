//! Frame pacing for repaints asked by data and animation.
//!
//! The surface does not wait for vblank ([`crate::gpu::PRESENT_MODE`]), so nothing but the
//! app keeps a stream of daemon frames or an easing animation from drawing as fast as the
//! renderer can. Frames asked this way start at least one interval apart, counted from the
//! last frame's start, so a frame's own drawing time is inside the interval rather than
//! added to it. Input is not paced: egui repaints at once for a key or pointer event.
//!
//! New data may start a frame sooner, half an interval after the last
//! ([`Pacer::request_data`]): the daemon's frames come on their own 60 Hz clock, which
//! beats against the pacer's, and held to the next full interval each would wait 8 ms on
//! average (up to a whole frame) before it is drawn. Frames then follow the data's clock
//! rather than their own; two data frames still never draw closer than half an interval.
//!
//! Not while a spectrograph scrolls ([`Pacer::set_steady`]): its time axis runs on the
//! display's clock and each frame draws it where it stands at the frame's start, so the
//! frames must start the same time apart. A data frame half an interval early, at a
//! moment the audio's arrival sets, would sample the axis off that beat, and the display
//! (refreshing on its own clock) would show it moving by up to a whole interval too much or
//! too little at a refresh. The data waits for the next steady frame instead, at most an
//! interval: the axis already stands where its audio goes.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use eframe::egui;

/// The least time between frame starts, and when the last frame started. Shared between
/// the UI thread (which marks frames) and the daemon link's thread (which asks for them).
#[derive(Debug)]
pub struct Pacer {
    interval: Duration,
    epoch: Instant,
    /// Nanoseconds from `epoch` to the last frame's start; `u64::MAX` before the first.
    last_start_ns: AtomicU64,
    /// Data frames keep to the interval too ([`Self::set_steady`]).
    steady: AtomicBool,
}

impl Pacer {
    pub fn new(interval: Duration) -> Arc<Self> {
        Arc::new(Self {
            interval,
            epoch: Instant::now(),
            last_start_ns: AtomicU64::new(u64::MAX),
            steady: AtomicBool::new(false),
        })
    }

    pub fn interval(&self) -> Duration {
        self.interval
    }

    /// A frame starts at `now`.
    pub fn frame_started(&self, now: Instant) {
        let ns = now.saturating_duration_since(self.epoch).as_nanos();
        self.last_start_ns
            .store(u64::try_from(ns).unwrap_or(u64::MAX - 1), Ordering::Relaxed);
    }

    /// How long from `now` until the next paced frame may start.
    pub fn wait(&self, now: Instant) -> Duration {
        self.wait_for(now, self.interval)
    }

    /// Whether frames must start evenly, new data too: a spectrograph scrolls. Set at the
    /// end of every frame, so it can stay set after the scroll stops or while the window
    /// draws nothing; that costs data no more than [`Self::data_wait`] says: once an
    /// interval has passed since the last frame's start the wait is none, as without it.
    pub fn set_steady(&self, steady: bool) {
        self.steady.store(steady, Ordering::Relaxed);
    }

    /// How long from `now` until a frame for new data may start: half an interval after
    /// the last frame's start, or while steady a whole one. Steady, new data is drawn at
    /// most half an interval later than it would be otherwise, and at most an interval
    /// after it arrived (it arrived after the last frame's start, or that frame took it).
    pub fn data_wait(&self, now: Instant) -> Duration {
        if self.steady.load(Ordering::Relaxed) {
            self.wait(now)
        } else {
            self.wait_for(now, self.interval / 2)
        }
    }

    fn wait_for(&self, now: Instant, gap: Duration) -> Duration {
        match self.last_start_ns.load(Ordering::Relaxed) {
            u64::MAX => Duration::ZERO,
            ns => (self.epoch + Duration::from_nanos(ns) + gap).saturating_duration_since(now),
        }
    }

    /// Asks egui for the next paced frame.
    pub fn request(&self, ctx: &egui::Context) {
        let early = ctx.input(|i| i.predicted_dt);
        ctx.request_repaint_after(repaint_delay(self.wait(Instant::now()), early));
    }

    /// Asks egui for a frame for new data: as soon as half an interval since the last
    /// frame's start allows.
    pub fn request_data(&self, ctx: &egui::Context) {
        let early = ctx.input(|i| i.predicted_dt);
        ctx.request_repaint_after(repaint_delay(self.data_wait(Instant::now()), early));
    }
}

/// Wakes the UI for what the link reports: a frame as soon as the pacer allows new data
/// one ([`Pacer::request_data`]). egui keeps the earliest pending request, so the data
/// frames arriving before it join that one frame instead of each drawing their own.
pub fn link_wake(ctx: egui::Context, pacer: Arc<Pacer>) -> crate::conn::Wake {
    Arc::new(move || pacer.request_data(&ctx))
}

/// The delay to hand `request_repaint_after` for a frame `wait` from now. egui takes its
/// predicted frame time (`predicted_dt`, 1/60 s under eframe) off every delay so the frame
/// is ready by then; uncorrected, a 1/60 s cap would become no cap at all and a 1/30 s one
/// would run at 60. The result is never zero: egui answers a zero delay with two passes.
pub fn repaint_delay(wait: Duration, predicted_dt: f32) -> Duration {
    let early = Duration::try_from_secs_f32(predicted_dt).unwrap_or(Duration::ZERO);
    (wait + early).max(Duration::from_nanos(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn the_first_frame_is_not_held() {
        let p = Pacer::new(16 * MS);
        assert_eq!(p.wait(Instant::now()), Duration::ZERO);
    }

    /// The interval counts from the frame's start: time spent drawing is not added.
    #[test]
    fn frames_start_one_interval_apart() {
        let p = Pacer::new(16 * MS);
        let t0 = Instant::now();
        p.frame_started(t0);
        assert_eq!(p.wait(t0), 16 * MS);
        assert_eq!(p.wait(t0 + 10 * MS), 6 * MS);
        assert_eq!(p.wait(t0 + 16 * MS), Duration::ZERO);
        // A frame that took longer than the interval: the next one at once.
        assert_eq!(p.wait(t0 + 40 * MS), Duration::ZERO);
    }

    /// New data starts a frame half an interval after the last, not a whole one.
    #[test]
    fn data_frames_wait_half_an_interval() {
        let p = Pacer::new(16 * MS);
        let t0 = Instant::now();
        assert_eq!(p.data_wait(t0), Duration::ZERO);
        p.frame_started(t0);
        assert_eq!(p.data_wait(t0 + 2 * MS), 6 * MS);
        assert_eq!(p.data_wait(t0 + 8 * MS), Duration::ZERO);
        assert_eq!(p.wait(t0 + 8 * MS), 8 * MS);
    }

    /// egui's own subtraction of the predicted frame time is undone, so the frame lands
    /// `wait` from now, and a frame due now is still a single pass.
    #[test]
    fn egui_early_wake_is_compensated() {
        let dt = 1.0 / 60.0;
        let d = repaint_delay(16 * MS, dt);
        let early = Duration::from_secs_f32(dt);
        assert_eq!(d.saturating_sub(early), 16 * MS);
        assert_eq!(repaint_delay(Duration::ZERO, dt), early);
        assert_eq!(repaint_delay(Duration::ZERO, 0.0), Duration::from_nanos(1));
        assert_eq!(repaint_delay(5 * MS, f32::NAN), 5 * MS);
    }

    /// A spectrum frame every 96 ms of audio (9216 samples at 96 kHz) arriving ±2.5 ms
    /// at random, a spectrograph scrolling at 60 frames a second on the display's clock, a
    /// display refreshing at 60 Hz that shows the newest frame finished 4 ms before each
    /// refresh. Returns the frames' start gaps that were short, and per refresh how far the
    /// axis shown moved off an even step, worst, and how many times by over 5 ms.
    ///
    /// What the app does, modelled: each frame marks its start first thing
    /// ([`Pacer::frame_started`] at the top of `App::ui`) and asks for the next paced frame
    /// at its end ([`Pacer::request`]); each arrival asks for a data frame
    /// ([`link_wake`]); egui keeps the earliest repaint asked and starts it then
    /// ([`repaint_delay`] undoes its early wake). The axis is sampled at the frame's start;
    /// the app samples it a little later in the frame (`view::now`), by the frame's own
    /// work before the panes, which shifts every sample alike and adds only that work's
    /// variation. The display model (newest finished frame shown at each refresh) is the
    /// surface's without vblank waits ([`crate::gpu::PRESENT_MODE`]), assumed.
    fn scroll_on_display(steady: bool) -> (usize, f64, usize) {
        use ac2_scene::scroll_clock::ScrollClock;
        let interval = Duration::from_secs_f64(1.0 / 60.0);
        let p = Pacer::new(interval);
        p.set_steady(steady);
        let t0 = Instant::now();
        let at = |s: f64| t0 + Duration::from_secs_f64(s);
        let hop = 9216.0 / 96_000.0;
        // Deterministic jitter in ±2.5 ms.
        let jitter = |i: u64| {
            (ac2_scene::spectrograph_3d::mix32(i as u32) as f64 / u32::MAX as f64 - 0.5) * 0.005
        };
        let arrival = |i: u64| 0.040 + i as f64 * hop + jitter(i);
        let (mut clock, mut i) = (ScrollClock::default(), 0u64);
        let mut starts = vec![0.0f64];
        let mut shown = Vec::new();
        p.frame_started(at(0.0));
        while starts.len() < 3600 {
            let last = *starts.last().expect("one");
            // egui keeps the earliest asked: the paced frame's, or a data frame's.
            let mut next = last + p.wait(at(last)).as_secs_f64();
            let mut j = i;
            while arrival(j) < next {
                let a = arrival(j).max(last);
                next = next.min(a + p.data_wait(at(a)).as_secs_f64());
                j += 1;
            }
            p.frame_started(at(next));
            while arrival(i) <= next {
                clock.observe(at(arrival(i)), 3600.0 + i as f64 * hop);
                i += 1;
            }
            starts.push(next);
            shown.push((next, clock.position_s(at(next)).unwrap_or(0.0)));
        }
        let short = starts.windows(2).filter(|w| w[1] - w[0] < 0.0165).count();
        // Per refresh, the newest frame started 4 ms or more before it.
        let refresh = 1.0 / 60.0;
        let mut seen = Vec::new();
        let mut v = 1.0 + 0.0031;
        while v < starts[starts.len() - 2] {
            let pos = shown
                .iter()
                .rev()
                .find(|(s, _)| s + 0.004 <= v)
                .map(|x| x.1);
            seen.extend(pos);
            v += refresh;
        }
        let off: Vec<f64> = seen
            .windows(2)
            .map(|w| (w[1] - w[0] - refresh).abs())
            .collect();
        let worst = off.iter().copied().fold(0.0, f64::max);
        (short, worst, off.iter().filter(|d| **d > 0.005).count())
    }

    /// Data frames started early sample a scrolling axis off the display's beat: at
    /// random refreshes it moves by up to a whole frame's step too much or too little.
    /// Held to the interval while it scrolls, it moves the same at every refresh.
    #[test]
    fn a_scrolling_spectrograph_moves_evenly_at_every_refresh() {
        let (short, worst, jerks) = scroll_on_display(false);
        assert!(short > 300 && jerks > 100, "{short} short, {jerks} jerks");
        let (short, worst_steady, jerks) = scroll_on_display(true);
        assert_eq!((short, jerks), (0, 0));
        assert!(
            worst_steady < 2e-4,
            "{worst_steady} s off, early: {worst} s"
        );
    }
}
