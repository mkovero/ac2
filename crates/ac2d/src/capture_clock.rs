//! The capture clock's rate (`docs/design/multi-rig.md` §4), measured in the fan-out.
//!
//! The device's rate is fitted from the backend's block stamps, which are on the backend's
//! own clock. Where the stream can read that clock beside the host's disciplined one, a
//! second window of paired reads over the same minute measures the disciplined clock
//! against it, and the device's rate is said against the disciplined clock; elsewhere it is
//! said against the computer's own clock, never as the system clock's.

use std::sync::Arc;

use ac2_audio::{StampClock, SystemRead};
use ac2_core::clock_map::{MapWindow, StampLine};
use ac2_core::clock_rate::{ClockRate, RateWindow};
use ac2_proto::model::{ClockBasis, SampleClock};
use ac2_proto::units::Seconds;
use ac2_resampler::servo::ServoConfig;

/// The device's stamps are fitted over the last minute of audio, a point kept per 50 ms.
pub(crate) const WINDOW_S: f64 = 60.0;
const STEP_S: f64 = 0.05;
/// A pair of clock reads kept per 250 ms of disciplined time: each read is good to a
/// microsecond or so, so a minute of them reads the stamp clock to well under 0.1 ppm.
const PAIR_STEP_S: f64 = 0.25;
/// The pair window's index is disciplined time in ns.
const NS_PER_S: f64 = 1e9;

/// The capture clock's two windows.
pub(crate) struct CaptureClock {
    audio: RateWindow,
    stamps: Option<(Arc<dyn StampClock>, RateWindow)>,
    /// The stamp clock against the system clock (`CLOCK_REALTIME`), the time two hosts
    /// share: another rig puts this rig's capture stamps on it.
    system: MapWindow,
    /// `system`'s line, refitted only when it keeps a pair: it is read at every hand-off.
    line: Option<StampLine>,
    /// The kept pairs as another rig's journal reads them beside the line, and their
    /// episodes in this rig's.
    pairs: PairTally,
    episode: MapEpisode,
    /// [`age_bound_s`] of the line, refitted with it.
    age_bound_s: f64,
}

/// A part of a cross-rig capture stamp beyond this moved it half way to the clock servo's
/// gate on its own: the gate is `stamp_gate` sd of the innovation, at least that many of the
/// stamps' own white noise (28 µs as configured), so such a part takes a stamp past the gate
/// with two sd more of noise, and three stamps of four past it are a step.
pub(crate) fn part_bound_s() -> f64 {
    let c = ServoConfig::cross_rig();
    c.stamp_gate * c.stamp_white_s / 2.0
}

/// This rig's kept (stamp clock, system time) pairs, as the joiner reads them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct PairTally {
    /// Pairs since the stream opened that moved the line at their stamp by more than
    /// [`part_bound_s`].
    pub(crate) beyond: u64,
    /// The newest pair: its residual against the line of the pairs before it, and how far it
    /// moved the line at its stamp (its leverage times that), s.
    pub(crate) newest: Option<(f64, f64)>,
    /// Reads refused since the stream opened (their system reads too far apart); `None`
    /// where the stamp clock refuses none, so no count tells anything.
    pub(crate) refused: Option<u64>,
    /// How long the line has gone on its slope at the latest read: the stamp clock then
    /// less the newest kept pair's, s; `None` with no pair kept.
    pub(crate) age_s: Option<f64>,
}

/// How fast the line can drift from the clocks once it goes on its slope, beyond the
/// slope's sd from the pairs' scatter ([`MapWindow::slope_sd`], 0.0075 ppm from 2 µs of read
/// noise over a minute): the line's slope is the minute's mean rate of the system clock
/// against the stamp clock, and a discipline daemon steers that rate as it corrects the
/// system clock's offset. A PTP- or NTP-disciplined clock holding its offset to a few
/// hundred ns with updates every second moves its rate by about 0.1 ppm: the fit's scatter
/// does not carry that, so it is this stated floor.
const STEER_PPM: f64 = 0.1;

/// The age at which a line going on its slope has drifted by [`part_bound_s`] at one sd of
/// its slope: `bound / √(slope_sd² + floor²)`, 140 s at the floor alone.
pub(crate) fn age_bound_s(slope_sd: Option<f64>) -> f64 {
    let sd = slope_sd.unwrap_or(0.0).hypot(STEER_PPM * 1e-6);
    part_bound_s() / sd
}

/// `n` reads refused, or not told.
pub(crate) fn refused_text(n: Option<u64>) -> String {
    n.map_or_else(
        || "refused reads not told".to_owned(),
        |n| format!("{n} reads refused"),
    )
}

/// A run of pairs that moved the line beyond the bound, in this rig's journal: a line when
/// it begins, one when it ends, one every [`EPISODE_STILL_NS`] while it lasts. Another rig
/// that took this rig's stamps can only see their sum; the times here say which run it was.
#[derive(Debug, Default)]
struct MapEpisode {
    /// First and last pair beyond, on the stamp clock, ns; pairs; worst residual and move,
    /// s; when last told, ns.
    open: Option<(u64, u64, u64, f64, f64, u64)>,
    /// The line going on its slope past [`age_bound_s`]: the newest kept pair's stamp, ns,
    /// and the refused count, when it began.
    stale: Option<(u64, Option<u64>)>,
}

/// Pairs back within the bound this long end an episode.
const EPISODE_QUIET_NS: u64 = 10_000_000_000;
const EPISODE_STILL_NS: u64 = 60_000_000_000;

/// The system map is given once its pairs span this much.
const MAP_MIN_SPAN_S: f64 = 2.0;

impl CaptureClock {
    /// For a stream at `rate` Hz whose stamp clock is `stamps` (`None`: it cannot be read
    /// beside a disciplined clock).
    pub(crate) fn new(rate: f64, stamps: Option<Arc<dyn StampClock>>) -> Self {
        let pairs = PairTally {
            refused: stamps
                .as_ref()
                .and_then(|c| c.refuses_late_reads().then_some(0)),
            ..PairTally::default()
        };
        Self {
            audio: RateWindow::new(rate, WINDOW_S, STEP_S),
            stamps: stamps.map(|c| (c, RateWindow::new(NS_PER_S, WINDOW_S, PAIR_STEP_S))),
            system: MapWindow::new(WINDOW_S, PAIR_STEP_S, MAP_MIN_SPAN_S),
            line: None,
            pairs,
            episode: MapEpisode::default(),
            age_bound_s: age_bound_s(None),
        }
    }

    /// A block's first frame `sample` was stamped `ns`; `breaks`: continuity broke before it.
    pub(crate) fn block(&mut self, sample: u64, ns: u64, breaks: bool) {
        self.audio.push(sample, ns, breaks);
    }

    /// Reads the stamp clock beside the disciplined one (the window keeps one pair per
    /// step, so this is called freely).
    pub(crate) fn pair(&mut self) {
        if let Some((clock, w)) = &mut self.stamps {
            if let Some(p) = clock.pair() {
                w.push(p.disciplined_ns, p.stamp_ns, false);
            }
            let at = match clock.system_pair() {
                SystemRead::Pair(p) => {
                    if self.system.push(p.stamp_ns, p.system_ns) {
                        self.line = self.system.line();
                        self.age_bound_s = age_bound_s(self.system.slope_sd());
                        let newest = self
                            .system
                            .residual_of_newest()
                            .zip(self.system.leverage_of_newest())
                            .map(|(r, h)| (r, r * h));
                        self.pairs.newest = newest;
                        let beyond = newest.filter(|n| n.1.abs() > part_bound_s());
                        self.pairs.beyond += u64::from(beyond.is_some());
                        self.episode.pair(p.stamp_ns, beyond);
                    }
                    p.stamp_ns
                }
                SystemRead::Refused { stamp_ns } => {
                    if let Some(n) = &mut self.pairs.refused {
                        *n += 1;
                    }
                    stamp_ns
                }
                SystemRead::Gone => return,
            };
            let newest = self.system.newest_stamp();
            self.pairs.age_s = newest.map(|k| at.saturating_sub(k) as f64 * 1e-9);
            let bound = self.age_bound_s;
            self.episode
                .age(newest, self.pairs.age_s, bound, self.pairs.refused);
        }
    }

    /// The kept pairs, for the joiner.
    pub(crate) fn pair_tally(&self) -> PairTally {
        self.pairs
    }

    /// The stamp clock on the system clock, once fitted.
    pub(crate) fn stamp_line(&self) -> Option<StampLine> {
        self.line
    }

    /// The reading now.
    pub(crate) fn reading(&self) -> SampleClock {
        reading(
            self.audio.rate(),
            self.stamps.as_ref().map(|(_, w)| w.rate()),
        )
    }
}

impl MapEpisode {
    /// A pair kept at stamp `at`, with its residual and move when the move was beyond the
    /// bound.
    fn pair(&mut self, at: u64, beyond: Option<(f64, f64)>) {
        let us = |s: f64| (s * 1e6 * 10.0).round() / 10.0 + 0.0;
        let bound = part_bound_s() * 1e6;
        match (&mut self.open, beyond) {
            (None, Some((r, m))) => {
                tracing::info!(
                    "stamp clock map: a pair read {:+.1} µs off the line of the pairs before it moved the map {:+.1} µs (beyond ±{bound:.0} µs): the system time of this rig's capture stamps moved with it",
                    us(r),
                    us(m)
                );
                self.open = Some((at, at, 1, r, m, at));
            }
            (Some(o), Some((r, m))) => {
                o.1 = at;
                o.2 += 1;
                o.3 = if r.abs() > o.3.abs() { r } else { o.3 };
                o.4 = if m.abs() > o.4.abs() { m } else { o.4 };
                if at.saturating_sub(o.5) >= EPISODE_STILL_NS {
                    o.5 = at;
                    tracing::info!(
                        "stamp clock map: still moving, {} pairs beyond ±{bound:.0} µs in {:.0} s, worst read {:+.1} µs, worst move {:+.1} µs",
                        o.2,
                        (at - o.0) as f64 * 1e-9,
                        us(o.3),
                        us(o.4)
                    );
                }
            }
            (Some(o), None) if at.saturating_sub(o.1) >= EPISODE_QUIET_NS => {
                tracing::info!(
                    "stamp clock map: back within ±{bound:.0} µs after {} pairs beyond in {:.0} s, worst read {:+.1} µs, worst move {:+.1} µs",
                    o.2,
                    (o.1 - o.0) as f64 * 1e-9,
                    us(o.3),
                    us(o.4)
                );
                self.open = None;
            }
            _ => {}
        }
    }
}

impl MapEpisode {
    /// A read at which the newest kept pair is at `newest` and `age_s` old, against `bound`.
    fn age(&mut self, newest: Option<u64>, age_s: Option<f64>, bound: f64, refused: Option<u64>) {
        let since = |r0: Option<u64>| refused.zip(r0).map(|(n, n0)| n - n0);
        match (self.stale, newest, age_s) {
            (None, Some(k), Some(a)) if a > bound => {
                tracing::info!(
                    "stamp clock map: no pair kept for {a:.1} s ({} so far): the map goes on its slope, which drifts ±{:.0} µs at one sd by {bound:.0} s",
                    refused_text(refused),
                    part_bound_s() * 1e6
                );
                self.stale = Some((k, refused));
            }
            (Some((k0, r0)), Some(k), _) if k != k0 => {
                tracing::info!(
                    "stamp clock map: a pair kept again after {:.1} s on its slope ({} meanwhile)",
                    k.saturating_sub(k0) as f64 * 1e-9,
                    refused_text(since(r0))
                );
                self.stale = None;
            }
            // The window started over (the stamp clock went back): no line to go on.
            (Some(_), None, _) => self.stale = None,
            _ => {}
        }
    }
}

/// The capture clock's entry from the device's rate against the stamp clock (`None`: under
/// a window yet) and the disciplined clock's against the stamp clock (`None`: the stream
/// has no readable stamp clock; `Some(None)`: under a window yet).
fn reading(audio: Option<ClockRate>, reference: Option<Option<ClockRate>>) -> SampleClock {
    let measured = |r: ClockRate, against| SampleClock::Measured {
        ppm: r.ppm,
        span: Seconds(r.span_s),
        against,
    };
    match (audio, reference) {
        (Some(a), None) => measured(a, ClockBasis::HostCrystal),
        (Some(a), Some(Some(d))) => measured(a.against(d), ClockBasis::SystemClock),
        (None, _) | (Some(_), Some(None)) => SampleClock::Measuring,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rate(ppm: f64, nominal: f64) -> ClockRate {
        ClockRate {
            hz: nominal * (1.0 + ppm * 1e-6),
            ppm,
            span_s: 59.9,
        }
    }

    fn ppm(c: SampleClock) -> (f64, ClockBasis) {
        match c {
            SampleClock::Measured { ppm, against, .. } => (ppm, against),
            other => panic!("{other:?}"),
        }
    }

    /// A stamp clock whose system reads are scripted: the n-th read is at `n·step` on the
    /// stamp clock and that plus `off(n)` on the system clock, refused where `refuse(n)`.
    #[derive(Debug)]
    struct Scripted {
        n: std::sync::atomic::AtomicU64,
        off: fn(u64) -> i64,
        refuse: fn(u64) -> bool,
        refuses: bool,
    }

    impl Scripted {
        fn new(off: fn(u64) -> i64, refuse: fn(u64) -> bool, refuses: bool) -> Arc<Self> {
            Arc::new(Self {
                n: 0.into(),
                off,
                refuse,
                refuses,
            })
        }
    }

    impl StampClock for Scripted {
        fn pair(&self) -> Option<ac2_audio::ClockPair> {
            None
        }
        fn now_ns(&self) -> Option<u64> {
            None
        }
        fn system_pair(&self) -> SystemRead {
            let n = self.n.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let stamp_ns = 1_000_000_000 + n * 250_000_000;
            if (self.refuse)(n) {
                return SystemRead::Refused { stamp_ns };
            }
            SystemRead::Pair(ac2_audio::SystemPair {
                stamp_ns,
                system_ns: (1_700_000_000_000_000_000 + stamp_ns)
                    .saturating_add_signed((self.off)(n)),
            })
        }
        fn refuses_late_reads(&self) -> bool {
            self.refuses
        }
    }

    /// A pair read 40 ms late after a minute of good ones moves the map by its leverage
    /// (about 1/60 of it, 0.67 ms), beyond the bound: counted, its residual and move given;
    /// the good ones before it move it by nothing.
    #[test]
    fn a_pair_off_the_others_line_is_counted_by_how_far_it_moved_the_map() {
        let clock = Scripted::new(|n| if n == 240 { 40_000_000 } else { 0 }, |_| false, true);
        let mut c = CaptureClock::new(48e3, Some(clock));
        for _ in 0..240 {
            c.pair();
        }
        let t = c.pair_tally();
        assert_eq!(t.beyond, 0, "{t:?}");
        assert!(
            t.newest
                .is_some_and(|(r, m)| r.abs() < 1e-9 && m.abs() < 1e-9),
            "{t:?}"
        );
        c.pair();
        let t = c.pair_tally();
        assert_eq!(t.beyond, 1, "{t:?}");
        let (r, m) = t.newest.expect("fitted");
        assert!((r - 0.04).abs() < 1e-8, "{t:?}");
        assert!(
            (m - 0.04 * 4.0 / 240.0).abs() < 1e-5 && m > part_bound_s(),
            "{t:?}"
        );
    }

    /// Reads refused for 160 s after a minute of good ones: each counted, the line's age
    /// growing by the read; past the bound (140 s on exact pairs, the steering floor alone)
    /// a stale episode begins, and the next kept pair ends it.
    #[test]
    fn refused_reads_are_counted_and_the_lines_age_opens_an_episode_past_its_bound() {
        // Reads 240..880 refused: 640 reads, 160 s.
        let clock = Scripted::new(|_| 0, |n| (240..880).contains(&n), true);
        let mut c = CaptureClock::new(48e3, Some(clock));
        for _ in 0..240 {
            c.pair();
        }
        let t = c.pair_tally();
        assert_eq!(t.refused, Some(0), "{t:?}");
        assert!(t.age_s.is_some_and(|a| a < 1e-9), "{t:?}");
        let bound = age_bound_s(c.system.slope_sd());
        assert!((bound - 140.0).abs() < 1.0, "{bound}");
        let mut opened = None;
        for k in 1..=640u64 {
            c.pair();
            let age = c.pair_tally().age_s.expect("a line");
            assert!((age - k as f64 * 0.25).abs() < 1e-9, "{k}: {age}");
            if opened.is_none() && c.episode.stale.is_some() {
                opened = Some(age);
            }
        }
        let t = c.pair_tally();
        assert_eq!(t.refused, Some(640), "{t:?}");
        let opened = opened.expect("a stale episode");
        assert!(
            opened > bound && opened <= bound + 0.25,
            "{opened} against {bound}"
        );
        c.pair();
        assert!(c.episode.stale.is_none());
        assert!(c.pair_tally().age_s.is_some_and(|a| a < 1e-9));
    }

    /// A stamp clock that refuses no read (the fake backend's exact reads): the count is not
    /// told, never 0; the age still is.
    #[test]
    fn a_stamp_clock_refusing_no_read_tells_no_count() {
        let mut c = CaptureClock::new(48e3, Some(Scripted::new(|_| 0, |_| false, false)));
        for _ in 0..20 {
            c.pair();
        }
        let t = c.pair_tally();
        assert_eq!(t.refused, None, "{t:?}");
        assert!(t.age_s.is_some(), "{t:?}");
        assert_eq!(refused_text(t.refused), "refused reads not told");
        // No stamp clock at all: nothing told.
        let c = CaptureClock::new(48e3, None);
        assert_eq!(c.pair_tally(), PairTally::default());
    }

    #[test]
    fn a_rate_is_said_against_the_clock_it_was_measured_against() {
        // No readable stamp clock: the figure is the device against the crystal.
        assert_eq!(
            ppm(reading(Some(rate(8.2, 48e3)), None)),
            (8.2, ClockBasis::HostCrystal)
        );
        // The disciplined clock reads 8.2 ppm fast against the stamp clock: the device's
        // +8.2 against the stamp clock is 0 against the disciplined clock.
        let (p, basis) = ppm(reading(Some(rate(8.2, 48e3)), Some(Some(rate(8.2, 1e9)))));
        assert!(p.abs() < 1e-4, "{p}");
        assert_eq!(basis, ClockBasis::SystemClock);
        // Either window short of a minute: no figure.
        assert_eq!(
            reading(Some(rate(8.2, 48e3)), Some(None)),
            SampleClock::Measuring
        );
        assert_eq!(reading(None, None), SampleClock::Measuring);
        assert_eq!(
            reading(None, Some(Some(rate(1.0, 1e9)))),
            SampleClock::Measuring
        );
    }
}
