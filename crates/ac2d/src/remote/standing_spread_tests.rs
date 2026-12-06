#![allow(clippy::unwrap_used)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use ac2_core::clock_map::StampLine;
use ac2_proto::frame::{
    FrameStamp, LevelsMark, ProtectionFlags, SourceLevelsFrame, SourceLevelsMeta,
};
use ac2_proto::model::{
    Ballistic, ClockBasis, Clocks, DeviceClock, DeviceId, NotLockedReason, PeerRelation,
    SampleClock, SystemClock,
};
use ac2_proto::units::{DaemonIncarnation, Rev, SampleIndex, Seconds, StreamEpoch, WallNs};

use super::super::peer_clock::{CrossBounds, judge};
use super::super::stamp_noise::StampNoise;
use super::super::standing::{LocalMark, StandingFeed, StandingReport, evidence_of};
use super::super::standing_verdict::{Shown, StandingWatch};
use super::*;

const RATE: u32 = 48_000;
const SYS0: u64 = 1_790_000_000_000_000_000;
const FPS: u64 = 15;
const PERIOD: u32 = 64;
const HOUR: f64 = 3600.0;

/// xorshift64: the sequences repeat from their seeds.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }

    fn gaussian(&mut self) -> f64 {
        let r = (-2.0 * (1.0 - self.next()).ln()).sqrt();
        r * (std::f64::consts::TAU * self.next()).cos()
    }
}

/// Two rigs on one true time: the other rig's sample clock `ppm` fast against this one's (from
/// `step_at` s, `ppm + step_ppm`), its marks' system times carrying `noise` and once an hour,
/// at a seeded moment, a latency level of `swing_s` (seeded sign) held for `swing_len` s.
struct Pair {
    t0: Instant,
    ppm: f64,
    step: Option<(f64, f64)>,
    noise: Box<dyn FnMut() -> f64 + Send>,
    swing_s: f64,
    swing_len: f64,
    /// Each hour's swing (from s, level s), drawn as the hour begins.
    swings: Vec<(f64, f64)>,
    rng: Rng,
    epoch: StreamEpoch,
    /// The other rig's own sample clock against its system clock, as it states it, ppm.
    own_ppm: f64,
    /// A slew of the other rig's system clock: from s, over s, by s.
    slew: Option<(f64, f64, f64)>,
    feed: StandingFeed,
    watch: StandingWatch,
}

/// One second as judged: the report's spread, the bounds, the judge's relation and what is
/// shown.
struct Second {
    t: f64,
    spread: WindowSpread,
    bounds: CrossBounds,
    judged: PeerRelation,
    long: Option<f64>,
    slow: Option<f64>,
    shown: Shown,
}

impl Pair {
    /// Marks with the stamp noise of the tracked relation's model (a wander of tens of µs
    /// over a hundred seconds, a few µs white a second).
    fn new(seed: u64, ppm: f64) -> Self {
        let mut n = StampNoise::new(seed, RATE, RATE / FPS as u32);
        Self::with(seed, ppm, Box::new(move || n.next_s()))
    }

    /// Marks whose stamps scatter `white_s` (sd, of a second's mean) and nothing else.
    fn quiet(seed: u64, ppm: f64, white_s: f64) -> Self {
        let mut rng = Rng::new(seed ^ 0x5EED);
        let per_mark = white_s * (FPS as f64).sqrt();
        Self::with(seed, ppm, Box::new(move || per_mark * rng.gaussian()))
    }

    fn with(seed: u64, ppm: f64, noise: Box<dyn FnMut() -> f64 + Send>) -> Self {
        Self {
            t0: Instant::now(),
            ppm,
            step: None,
            noise,
            swing_s: 0.0,
            swing_len: 0.0,
            swings: Vec::new(),
            rng: Rng::new(seed),
            epoch: StreamEpoch(1),
            own_ppm: 0.0,
            slew: None,
            feed: StandingFeed::new(),
            watch: StandingWatch::new(),
        }
    }

    fn swinging(mut self, level_s: f64, len_s: f64) -> Self {
        self.swing_s = level_s;
        self.swing_len = len_s;
        self
    }

    fn at(&self, t: f64) -> Instant {
        self.t0 + Duration::from_secs_f64(t)
    }

    /// The other rig's samples ahead of true time × rate at `t`, as a fraction of the rate.
    fn drift(&self, t: f64) -> f64 {
        let base = self.ppm * t;
        let stepped = self.step.map_or(0.0, |(from, p)| p * (t - from).max(0.0));
        (base + stepped) * 1e-6
    }

    fn swing(&mut self, t: f64) -> f64 {
        if self.swing_s == 0.0 {
            return 0.0;
        }
        let hour = (t / HOUR).floor() as usize;
        while self.swings.len() <= hour {
            let h = self.swings.len() as f64;
            let from = h * HOUR + (HOUR - self.swing_len) * self.rng.next();
            let sign = if self.rng.next() < 0.5 { -1.0 } else { 1.0 };
            self.swings.push((from, sign * self.swing_s));
        }
        let (from, level) = self.swings[hour];
        if (from..from + self.swing_len).contains(&t) {
            level
        } else {
            0.0
        }
    }

    fn local(&self, t: f64) -> LocalMark {
        let block = (t * f64::from(RATE) / f64::from(PERIOD)).floor() * f64::from(PERIOD);
        let t_block = block / f64::from(RATE);
        LocalMark {
            epoch: StreamEpoch(1),
            rate: RATE,
            reference: (block as u64, (t_block * 1e9).round() as u64),
            line: StampLine {
                epoch_stamp_ns: 0,
                system_ns: SYS0,
                ppm: 0.0,
            },
            latest: (t * f64::from(RATE)) as u64,
            slack: 2 * u64::from(PERIOD),
            period: PERIOD,
            breaks: 0,
            at: self.at(t),
        }
    }

    fn frame(&mut self, t: f64) -> (FrameStamp, SourceLevelsFrame) {
        let sample = ((t + self.drift(t)) * f64::from(RATE)).round() as u64 + 1_000_000;
        let slewed = self.slew.map_or(0.0, |(from, over, by)| {
            by * ((t - from) / over).clamp(0.0, 1.0)
        });
        let err = (self.noise)() + self.swing(t) + slewed;
        let stamp = FrameStamp {
            seq: (t * FPS as f64).round() as u64,
            audio_sample: SampleIndex(sample),
            stream_epoch: self.epoch,
            daemon_incarnation: DaemonIncarnation(9),
            config_rev: Rev(1),
            config_applied_at: SampleIndex(0),
            capture_wall_ns: WallNs(0),
            grid_id: None,
            protection: ProtectionFlags::NONE,
        };
        let mark = LevelsMark {
            sample: SampleIndex(sample),
            system_ns: (SYS0 as f64 + (t + err) * 1e9).round() as u64,
            breaks: 0,
        };
        let f = SourceLevelsFrame {
            meta: SourceLevelsMeta {
                channels: Vec::new(),
                ballistic: Ballistic::Type1,
                pairs: Vec::new(),
                sources: Vec::new(),
                reads: Vec::new(),
                faces: Vec::new(),
                sample_rate_hz: RATE,
                mark: Some(mark),
            },
            peak: Vec::new(),
            rms: Vec::new(),
            clip: Vec::new(),
            ppm: Vec::new(),
            true_peak: Vec::new(),
            max: Vec::new(),
            overs: Vec::new(),
            pair_levels: Vec::new(),
            loudness: Vec::new(),
        };
        (stamp, f)
    }

    /// Frames over `from..to` s, judged every whole second as the control thread does;
    /// `check` sees each second.
    fn run(&mut self, from: f64, to: f64, mut check: impl FnMut(&Second)) {
        let first = (from * FPS as f64).round() as u64;
        let last = (to * FPS as f64).round() as u64;
        for n in first..last {
            let t = n as f64 / FPS as f64;
            let (stamp, f) = self.frame(t);
            let arrive = t + 0.005;
            let now = self.at(arrive);
            let local = self.local(arrive);
            self.feed
                .frame(&stamp, Arc::new(f), Some(local), Some(PERIOD), now);
            if n % FPS == 0 {
                let rep = self.feed.report(now);
                check(&self.judge(&rep, arrive));
            }
        }
    }

    /// The report as `control::standing` judges it.
    fn judge(&mut self, r: &StandingReport, t: f64) -> Second {
        let (ours, theirs) = (clocks(0.0), clocks(self.own_ppm));
        let fed = Some(r).filter(|r| r.absent.is_none());
        let bounds = CrossBounds::widened(r.spread);
        let e = || evidence_of(&ours, &theirs, r, bounds);
        let judged = judge(&e());
        let shown = self.watch.update(
            e(),
            fed.and_then(|r| r.minutes),
            Duration::from_secs_f64(t),
            WallNs(1),
        );
        Second {
            t,
            spread: r.spread,
            bounds,
            judged,
            long: r.long.map(|l| l.0),
            slow: r.slow.map(|l| l.0),
            shown,
        }
    }
}

fn clocks(own_ppm: f64) -> Clocks {
    Clocks {
        system: SystemClock::Synced { maxerror_us: 100 },
        rtc: ac2_proto::model::RtcState::NotRead,
        capture: Some(DeviceClock {
            device: DeviceId("fake".into()),
            rate: SampleClock::Measured {
                ppm: own_ppm,
                span: Seconds(60.0),
                against: ClockBasis::SystemClock,
            },
        }),
        stamp_map: None,
    }
}

fn cross_rate(r: &PeerRelation) -> bool {
    matches!(
        r,
        PeerRelation::NotLocked {
            reason: NotLockedReason::CrossRate { .. }
        }
    )
}

const DAY: f64 = 24.0 * HOUR;
/// Seeds every simulated run is repeated over: each draws its own noise and its own moments
/// and signs of the swings.
const SEEDS: std::ops::RangeInclusive<u64> = 1..=4;
/// The minutes a not-locked verdict needs, s, and a minute's slack for where the first of
/// them begins.
const HELD_S: f64 = (super::super::standing_verdict::HOLD_MINUTES as f64 + 2.0) * 60.0;

/// `run` for each of [`SEEDS`], in parallel: the runs are independent.
fn each_seed(run: impl Fn(u64) + Sync) {
    std::thread::scope(|s| {
        for seed in SEEDS {
            let run = &run;
            s.spawn(move || run(seed));
        }
    });
}

/// What a run showed: when the spread was first measured, and the spread and bounds at the
/// end.
struct Seen {
    measured_at: f64,
    last: (WindowSpread, CrossBounds),
}

/// A locked pair whose marks swing by `level_s` for 30 s once an hour, over a day: the judge
/// never calls the swings a cross rate over any of the three windows, no count ever starts, and once the spread is measured
/// and its first minute closed agreement stays shown every second.
fn locked_through_a_day(seed: u64, level_s: f64) -> Seen {
    let mut p = Pair::new(seed, 0.0).swinging(level_s, 30.0);
    let mut measured_at = None;
    let mut last = None;
    p.run(0.0, DAY, |s| {
        assert!(
            !cross_rate(&s.judged),
            "seed {seed}: {:?} at {} s, long {:?}, {:?}",
            s.judged,
            s.t,
            s.long,
            s.bounds
        );
        assert_eq!(s.shown.counting, None, "seed {seed}: a count at {} s", s.t);
        if s.spread.measured {
            let at = *measured_at.get_or_insert(s.t);
            if s.t > at + 60.0 {
                assert_eq!(
                    s.shown.relation,
                    PeerRelation::Agree,
                    "seed {seed} at {} s: long {:?}, {:?}",
                    s.t,
                    s.long,
                    s.bounds
                );
            }
        }
        last = Some((s.spread, s.bounds));
    });
    Seen {
        measured_at: measured_at.unwrap(),
        last: last.unwrap(),
    }
}

#[test]
fn slow_a_locked_pair_whose_marks_swing_100_us_hourly_keeps_agreement_for_a_day() {
    each_seed(|seed| {
        let seen = locked_through_a_day(seed, 100e-6);
        // The spread is measured within the blocks' first hours of marks.
        assert!(
            seen.measured_at < 2.0 * HOUR,
            "seed {seed}: {}",
            seen.measured_at
        );
        // A 100 µs level puts its full size on the second it comes and less on the next few
        // as the trailing line takes it in: the spread reads about half the level, and the
        // bounds widen to about 5.5 ppm over a minute and 8.3 ppm over 40 s.
        let (spread, bounds) = seen.last;
        assert!(
            (40e-6..80e-6).contains(&spread.long_s),
            "seed {seed}: {spread:?}"
        );
        assert!(
            (4.5..7.0).contains(&bounds.long_ppm) && (6.5..10.5).contains(&bounds.short_ppm),
            "seed {seed}: {bounds:?}"
        );
        assert!(
            (2.2..2.6).contains(&bounds.slow_ppm),
            "seed {seed}: {bounds:?}"
        );
    });
}

#[test]
fn slow_a_locked_pair_whose_marks_swing_144_us_hourly_keeps_agreement_for_a_day() {
    each_seed(|seed| {
        let seen = locked_through_a_day(seed, 144e-6);
        let (spread, bounds) = seen.last;
        assert!(
            (55e-6..110e-6).contains(&spread.long_s),
            "seed {seed}: {spread:?}"
        );
        assert!(
            (5.5..9.0).contains(&bounds.long_ppm) && (8.0..13.0).contains(&bounds.short_ppm),
            "seed {seed}: {bounds:?}"
        );
        // Over ten minutes the widening is a tenth: rates beyond about 2.5 ppm are told.
        assert!(
            (2.3..2.7).contains(&bounds.slow_ppm),
            "seed {seed}: {bounds:?}"
        );
    });
}

/// An unlocked pair `ppm` apart whose marks swing by `level_s` for 30 s once an hour, over
/// six hours: never shown agreeing; not locked once the spread is measured and the hold's
/// minutes have closed, and from then on shown not locked for at least `share` of the time.
fn unlocked(p: Pair, seed: u64, share: f64) -> CrossBounds {
    let mut p = p;
    let mut measured_at = None;
    let mut told = None;
    let (mut after, mut held) = (0u32, 0u32);
    let mut last = None;
    p.run(0.0, 6.0 * HOUR, |s| {
        assert_ne!(
            s.shown.relation,
            PeerRelation::Agree,
            "seed {seed} at {} s",
            s.t
        );
        if s.spread.measured {
            measured_at.get_or_insert(s.t);
        }
        let not_locked = matches!(s.shown.relation, PeerRelation::NotLocked { .. });
        if not_locked {
            told.get_or_insert(s.t);
        }
        if told.is_some() {
            after += 1;
            held += u32::from(not_locked);
        }
        last = Some(s.bounds);
    });
    let (measured_at, told) = (measured_at.unwrap(), told.unwrap());
    assert!(
        told <= measured_at + HELD_S,
        "seed {seed}: told at {told} s"
    );
    assert!(
        f64::from(held) >= share * f64::from(after),
        "seed {seed}: not locked {held} of {after} s"
    );
    last.unwrap()
}

/// Rates well beyond the minutes' widened bounds: on marks that swing 100 µs hourly the long
/// window's bound reads about 6 ppm over the hours the spread remembers, 144 µs swings about
/// 7.3 ppm (the swing itself tilts a minute's fit by up to 2.5 and 3.6 ppm). 9 and 12 ppm are
/// never shown agreeing and are held *not locked*; what lies within those bounds the slow
/// window tells (`the_slow_window_tells_3_and_5_ppm_on_swinging_marks`).
#[test]
fn an_unlocked_pair_on_swinging_marks_is_never_shown_agreeing_and_is_told_beyond_the_bound() {
    each_seed(|seed| {
        let bounds = unlocked(Pair::new(seed, 9.0).swinging(100e-6, 30.0), seed, 0.99);
        assert!(bounds.long_ppm > 5.0 && bounds.long_ppm < 7.5, "{bounds:?}");
        let bounds = unlocked(Pair::new(seed, -12.0).swinging(144e-6, 30.0), seed, 0.6);
        assert!(bounds.long_ppm > 6.0 && bounds.long_ppm < 9.0, "{bounds:?}");
    });
}

/// A quiet relation: marks scattering 4 µs a second about their course, the spread reading
/// about 19 µs (the 99th percentile of their residuals, the largest of the blocks). The bounds
/// widen to about 3.2 ppm over a minute and 4.8 ppm over 40 s, and to about 2.1 ppm over the
/// slow window's ten minutes, which tells 5 ppm once it fills and anything past about 2.2 ppm.
#[test]
fn a_quiet_relation_keeps_bounds_near_the_rule_and_tells_5_ppm() {
    each_seed(|seed| {
        let bounds = unlocked(Pair::quiet(seed, 5.0, 4e-6), seed, 0.99);
        let spread = bounds.spread.unwrap();
        assert!(spread.measured && spread.long_s <= 20e-6, "{spread:?}");
        assert!(
            bounds.long_ppm < 3.3 && bounds.short_ppm < 4.9,
            "{bounds:?}"
        );
        assert!(bounds.slow_ppm < 2.2, "{bounds:?}");
    });
}

/// A rate difference that appears mid-run on a swinging relation is told: its marks' onset
/// reads against the trailing line and can raise the blocks' figure, but each window is
/// judged by the least spread over its own span, which reaches back to before the onset.
#[test]
fn a_rate_difference_appearing_mid_run_does_not_widen_its_own_bound() {
    each_seed(|seed| {
        let at = 2.5 * HOUR;
        let mut p = Pair::new(seed, 0.0).swinging(100e-6, 30.0);
        p.step = Some((at, 12.0));
        let mut before = None;
        let mut told = None;
        let mut shown = None;
        p.run(0.0, at + 2.0 * HOUR, |s| {
            if s.t < at {
                assert!(!cross_rate(&s.judged), "seed {seed} at {} s", s.t);
                before = Some(s.bounds);
                return;
            }
            if told.is_none() && cross_rate(&s.judged) {
                told = Some((s.t, s.bounds));
            }
            if matches!(s.shown.relation, PeerRelation::NotLocked { .. }) {
                shown.get_or_insert(s.t);
            }
        });
        let before = before.unwrap();
        let (t, bounds) = told.unwrap();
        // Told by the short window within its own span, by bounds no wider than before.
        assert!(t < at + 40.0, "seed {seed}: told {} s after", t - at);
        assert!(
            bounds.short_ppm <= before.short_ppm + 1e-9
                && bounds.long_ppm <= before.long_ppm + 1e-9,
            "seed {seed}: {bounds:?} against {before:?}"
        );
        assert!(shown.unwrap() <= at + HELD_S, "seed {seed}: {shown:?}");
    });
}

/// A hole in the marks and a reopened stream start the trailing line again but keep the
/// spread: the minutes after them are judged by the spread the relation has shown, not the
/// start value, which would widen the minute's bound to over 11 ppm for the blocks' first
/// hour again. Agreement comes back once the windows refill.
#[test]
fn a_hole_and_a_reopen_keep_the_spread_and_agreement_returns() {
    each_seed(|seed| {
        let mut p = Pair::new(seed, 0.0).swinging(100e-6, 30.0);
        let t1 = 2.5 * HOUR;
        let mut kept = None;
        p.run(0.0, t1, |s| kept = Some(s.spread));
        let kept = kept.unwrap();
        assert!(kept.measured);
        let mut check = |s: &Second| {
            assert!(!cross_rate(&s.judged), "seed {seed} at {} s", s.t);
            assert!(s.spread.measured, "seed {seed} at {} s", s.t);
            assert!(
                s.spread.long_s <= kept.long_s * 1.5,
                "seed {seed} at {} s: {:?} against {kept:?}",
                s.t,
                s.spread
            );
        };
        // Ten seconds of marks missing.
        p.run(t1 + 10.0, t1 + 600.0, &mut check);
        // The other rig's stream reopens: its sample index means something new.
        p.epoch = StreamEpoch(2);
        let t2 = t1 + 600.0;
        let mut agree_from = None;
        p.run(t2, t2 + 900.0, |s| {
            check(s);
            match (s.shown.relation == PeerRelation::Agree, agree_from) {
                (true, None) => agree_from = Some(s.t),
                (false, Some(_)) => panic!("seed {seed}: agreement lost at {} s", s.t),
                _ => {}
            }
        });
        assert!(
            agree_from.unwrap() < t2 + 180.0,
            "seed {seed}: {agree_from:?}"
        );
    });
}

/// Marks 15 a second from `from` to `to` s, the other rig's sample index counting from
/// `origin` s: this rig's side `level` s late, plus 20 µs of white scatter a mark; `broke`: the
/// first of them breaks the windows.
fn marks(
    m: &mut MarkSpread,
    t0: Instant,
    (from, to, origin): (f64, f64, f64),
    level: f64,
    rng: &mut Rng,
    broke: bool,
) {
    marks_at(m, t0, (from, to, origin), |_| level, rng, broke);
}

/// [`marks`] with this rig's side `level(t)` s late.
fn marks_at(
    m: &mut MarkSpread,
    t0: Instant,
    (from, to, origin): (f64, f64, f64),
    level: impl Fn(f64) -> f64,
    rng: &mut Rng,
    broke: bool,
) {
    let first = (from * FPS as f64).round() as u64;
    for n in first..(to * FPS as f64).round() as u64 {
        let t = n as f64 / FPS as f64;
        let sample = ((t - origin) * f64::from(RATE)) as u64;
        let ns = ((t + level(t) + 20e-6 * rng.gaussian()) * 1e9) as u64;
        let now = t0 + Duration::from_secs_f64(t);
        m.mark(sample, ns, RATE, broke && n == first, now);
    }
}

/// The trailing line starts again at a break: a move of the marks across it is not read as
/// scatter, while the same move with no break is.
#[test]
fn a_break_starts_the_line_again_and_its_move_is_not_spread() {
    for seed in SEEDS {
        let t0 = Instant::now();
        let spread_after = |broke: bool| {
            let mut rng = Rng::new(seed);
            let mut m = MarkSpread::new();
            marks(&mut m, t0, (0.0, 2.0 * HOUR, 0.0), 0.0, &mut rng, false);
            let quiet = m.windows(60.0, 40.0, 600.0);
            // A 2 ms move after five seconds of marks missing.
            let at = 2.0 * HOUR + 5.0;
            marks(&mut m, t0, (at, 3.0 * HOUR, 0.0), 2e-3, &mut rng, broke);
            (quiet, m.windows(60.0, 40.0, 600.0))
        };
        let (quiet, broken) = spread_after(true);
        assert!(quiet.measured && broken.measured, "seed {seed}");
        assert!(
            broken.long_s < 2.0 * quiet.long_s,
            "seed {seed}: {broken:?}, {quiet:?}"
        );
        let (_, unbroken) = spread_after(false);
        assert!(
            unbroken.long_s > 10.0 * quiet.long_s,
            "seed {seed}: {unbroken:?}"
        );
    }
}

/// A new run keeps the blocks: the spread stays measured across it, and the first mark of the
/// new run is not read against the line of the old one, whose sample index meant something
/// else.
#[test]
fn a_new_run_keeps_the_blocks_and_starts_the_line_again() {
    for seed in SEEDS {
        let t0 = Instant::now();
        let mut rng = Rng::new(seed);
        let mut m = MarkSpread::new();
        marks(&mut m, t0, (0.0, 2.0 * HOUR, 0.0), 0.0, &mut rng, false);
        let before = m.windows(60.0, 40.0, 600.0);
        m.restart();
        // The new run's sample index starts again from zero a minute later.
        let t1 = 2.0 * HOUR + 60.0;
        marks(&mut m, t0, (t1, t1 + 600.0, t1), 0.0, &mut rng, false);
        let after = m.windows(60.0, 40.0, 600.0);
        assert!(after.measured, "seed {seed}");
        assert!(
            after.long_s < 2.0 * before.long_s,
            "seed {seed}: {after:?}, {before:?}"
        );
    }
}

/// The onset of a rate difference reads against the trailing line until the line takes up its
/// slope: 30 ppm raises the blocks' figure from a quiet relation's ~17 µs to ~70 µs (about
/// 2.3 µs a ppm), which would widen the short window's bound by about 6 ppm while it fills.
/// The windows read the least spread over their span, which stays the quiet relation's.
#[test]
fn the_windows_read_the_spread_from_before_a_rate_difference_began() {
    for seed in SEEDS {
        let t0 = Instant::now();
        let mut rng = Rng::new(seed);
        let mut m = MarkSpread::new();
        // Mid-block: the open block's figure counts from its first minute.
        let at = 2.0 * HOUR + 300.0;
        marks(&mut m, t0, (0.0, at, 0.0), 0.0, &mut rng, false);
        let quiet = m.windows(60.0, 40.0, 600.0);
        let rate = |t: f64| -30e-6 * (t - at).max(0.0);
        let mut grew: f64 = 0.0;
        for k in 0..60 {
            let from = at + f64::from(k);
            marks_at(&mut m, t0, (from, from + 1.0, 0.0), rate, &mut rng, false);
            grew = grew.max(m.now_s());
            let w = m.windows(60.0, 40.0, 600.0);
            assert!(
                w.long_s <= quiet.long_s,
                "seed {seed} at {k} s: {w:?}, {quiet:?}"
            );
            if k < 40 {
                assert!(w.short_s <= quiet.short_s, "seed {seed} at {k} s: {w:?}");
            }
        }
        assert!(grew > 3.0 * quiet.long_s, "seed {seed}: {grew}, {quiet:?}");
    }
}

/// The slow window tells what the minutes cannot on swinging marks. An unlocked pair 3 or
/// 5 ppm apart, its marks swinging 100 µs for 30 s hourly: the slow window fills ten minutes
/// after the first marks and its bound (the start value's, about 2.9 ppm, until the spread is
/// measured; about 2.4 ppm after) tells both, *not locked* from then on. Before it fills, the
/// windows beyond the unwidened rule are not agreement while the spread is unmeasured; a
/// 60 s fit's noise brings a 3 ppm pair under it now and then, so agreement shows for up to
/// about 80 s of those first ten minutes (5 ppm: never). Once the spread is measured the
/// minutes' bound is about 6 ppm: after a reopen a 3 or 5 ppm pair shows agreement from its
/// first minute until the slow window fills, up to nine minutes, and *not locked* from ten.
/// 2.7 ppm is told the same way once the spread is measured.
#[test]
fn the_slow_window_tells_3_and_5_ppm_on_swinging_marks() {
    each_seed(|seed| {
        for ppm in [3.0, -5.0] {
            let mut p = Pair::new(seed, ppm).swinging(100e-6, 30.0);
            let mut agree = 0u32;
            let mut bounds = None;
            p.run(0.0, 2.0 * HOUR, |s| {
                let not_locked = matches!(s.shown.relation, PeerRelation::NotLocked { .. });
                agree += u32::from(s.shown.relation == PeerRelation::Agree);
                if s.t > 600.0 + 2.0 {
                    assert!(
                        not_locked,
                        "seed {seed}, {ppm} ppm at {} s: {:?}",
                        s.t, s.slow
                    );
                }
                bounds = Some(s.bounds);
            });
            let bounds = bounds.unwrap();
            assert!(agree <= 120, "seed {seed}, {ppm} ppm: agreement {agree} s");
            assert!(
                (2.2..2.6).contains(&bounds.slow_ppm),
                "seed {seed}: {bounds:?}"
            );
            // The other rig's stream reopens: every window starts again.
            p.epoch = StreamEpoch(2);
            let t = 2.0 * HOUR + 30.0;
            let mut agree_until = None;
            p.run(t, t + 1800.0, |s| {
                if s.shown.relation == PeerRelation::Agree {
                    agree_until = Some(s.t - t);
                }
                if s.t - t > 600.0 + 2.0 {
                    assert!(
                        matches!(s.shown.relation, PeerRelation::NotLocked { .. }),
                        "seed {seed}, {ppm} ppm, {} s after the reopen",
                        s.t - t
                    );
                }
            });
            assert!(agree_until.is_none_or(|a| a < 600.0), "{agree_until:?}");
        }
    });
}

/// A slew of a quiet pair's system clock, 100 µs moved over one minute as chrony corrects an
/// offset: the minutes read it as under 2 ppm and the slow window as a fraction of that, so
/// the relation stays agreeing and nothing calls it a rate.
#[test]
fn a_slew_on_a_quiet_locked_pair_is_not_a_rate() {
    each_seed(|seed| {
        let mut p = Pair::quiet(seed, 0.0, 4e-6);
        let at = 1.5 * HOUR;
        p.slew = Some((at, 60.0, 100e-6));
        p.run(0.0, 2.5 * HOUR, |s| {
            assert!(
                !cross_rate(&s.judged),
                "seed {seed} at {} s: {:?}",
                s.t,
                s.slow
            );
            if s.spread.measured && s.t > HOUR + 60.0 {
                assert_eq!(
                    s.shown.relation,
                    PeerRelation::Agree,
                    "seed {seed} at {} s",
                    s.t
                );
            }
            if s.t > at + 600.0 {
                assert!(s.slow.unwrap().abs() < 0.5, "seed {seed}: {:?}", s.slow);
            }
        });
    });
}

/// The safety net under every cross-rig bound: an interface 5 ppm off its own host's system
/// clock is *not locked* by its own line, however wide the swings make the cross-rig bounds
/// (with none between the rigs' sample clocks themselves).
#[test]
fn an_interface_off_its_own_system_clock_is_not_locked_whatever_the_cross_bounds() {
    each_seed(|seed| {
        let mut p = Pair::new(seed, 0.0).swinging(144e-6, 30.0);
        p.own_ppm = 5.0;
        let mut own = None;
        p.run(0.0, 1800.0, |s| {
            let reason = match s.judged {
                PeerRelation::NotLocked { reason } => Some(reason),
                _ => None,
            };
            if s.t > 61.0 {
                assert!(
                    matches!(reason, Some(NotLockedReason::OwnClock { .. })),
                    "seed {seed} at {} s: {:?}",
                    s.t,
                    s.judged
                );
            }
            if let PeerRelation::NotLocked {
                reason: NotLockedReason::OwnClock { .. },
            } = s.shown.relation
            {
                own.get_or_insert(s.t);
            }
        });
        // The lines are judged by the ten-minute rule, unwidened.
        assert!(own.unwrap() < 900.0, "seed {seed}: {own:?}");
    });
}
