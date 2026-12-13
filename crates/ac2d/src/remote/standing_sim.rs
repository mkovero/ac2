//! Two simulated rigs whose standing marks a feed and a watch judge as the control thread
//! does: the standing tests' common ground.

#![allow(clippy::unwrap_used)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use ac2_core::clock_map::StampLine;
use ac2_proto::frame::{
    FrameStamp, LevelsMark, ProtectionFlags, SourceLevelsFrame, SourceLevelsMeta,
};
use ac2_proto::model::{
    Ballistic, CantTellReason, ClockBasis, Clocks, DeviceClock, DeviceId, NotLockedReason,
    PeerRelation, SampleClock, SystemClock,
};
use ac2_proto::units::{DaemonIncarnation, Rev, RigId, SampleIndex, Seconds, StreamEpoch, WallNs};

use super::peer_clock::{CrossBounds, Evidence, judge};
use super::stamp_noise::StampNoise;
use super::standing::{LocalMark, Sides, StandingFeed, StandingReport, evidence};
use super::standing_spread::WindowSpread;
use super::standing_verdict::{HOLD_MINUTES, Shown, StandingWatch};

pub(crate) const RATE: u32 = 48_000;
const SYS0: u64 = 1_790_000_000_000_000_000;
pub(crate) const FPS: u64 = 15;
const PERIOD: u32 = 64;
pub(crate) const HOUR: f64 = 3600.0;
pub(crate) const DAY: f64 = 24.0 * HOUR;
/// The minutes a not-locked verdict needs, s, and a minute's slack for where the first of
/// them begins.
pub(crate) const HELD_S: f64 = (HOLD_MINUTES as f64 + 2.0) * 60.0;

/// xorshift64: the sequences repeat from their seeds.
pub(crate) struct Rng(u64);

impl Rng {
    pub(crate) fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    pub(crate) fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }

    pub(crate) fn gaussian(&mut self) -> f64 {
        let r = (-2.0 * (1.0 - self.next()).ln()).sqrt();
        r * (std::f64::consts::TAU * self.next()).cos()
    }
}

/// Two rigs on one true time: the other rig's sample clock `ppm` fast against this one's
/// (from `step`'s s, by its ppm more; a `wander` about it), its marks' system times carrying
/// `noise` and once an hour, at a seeded moment, a latency level of `swing_s` (seeded sign)
/// held for `swing_len` s (with `ramp_s`, reached over that long and left over as long).
pub(crate) struct Pair {
    t0: Instant,
    pub(crate) ppm: f64,
    /// A rate difference that appears: from s, ppm.
    pub(crate) step: Option<(f64, f64)>,
    /// The rate wandering by a sine about `ppm`: amplitude ppm, period s.
    pub(crate) wander: Option<(f64, f64)>,
    noise: Box<dyn FnMut() -> f64 + Send>,
    swing_s: f64,
    swing_len: f64,
    pub(crate) ramp_s: f64,
    /// No swing begins before this, s.
    pub(crate) swings_after: f64,
    /// This rig's own stamps' noise, s, when it has any.
    our_noise: Option<Box<dyn FnMut() -> f64 + Send>>,
    /// The other rig's capture breaks, s: each moves its marks' count of breaks, no mark lost.
    pub(crate) breaks_at: Vec<f64>,
    /// The other rig losing `by` s of frames silently at `from` s, its watch telling the move
    /// of its stamps `over` s later: (from, over, by) each. Its sample index lags true time by
    /// `by` from `from`; the marks' system times, stamped on the line from before, start `by`
    /// early and slide to true time over `over`; at `from + over` the move is told, which
    /// moves its marks' count of breaks and, while `moves_told`, of moves.
    pub(crate) moves: Vec<(f64, f64, f64)>,
    pub(crate) moves_told: bool,
    /// The other rig states its system clock unsynced over this spell, s.
    pub(crate) unsynced: Option<(f64, f64)>,
    /// Each hour's swing (from s, level s), drawn as the hour begins.
    pub(crate) swings: Vec<(f64, f64)>,
    rng: Rng,
    /// Each rig's stream: its epoch and the sample its index counts from.
    epoch: StreamEpoch,
    their_base: f64,
    our_epoch: StreamEpoch,
    our_base: f64,
    /// Each rig's own sample clock against its system clock, as it states it, ppm; whether
    /// the other rig's follows `step` (the onset is on that rig's own clock).
    pub(crate) own_ppm: f64,
    pub(crate) our_own_ppm: f64,
    pub(crate) own_follows: bool,
    /// A slew of the other rig's system clock: from s, over s, by s; more of them; and this
    /// rig's.
    pub(crate) slew: Option<(f64, f64, f64)>,
    pub(crate) slews: Vec<(f64, f64, f64)>,
    pub(crate) our_slews: Vec<(f64, f64, f64)>,
    /// The link down over these spells, s: frames sent meanwhile are lost.
    pub(crate) link_down: Vec<(f64, f64)>,
    /// The other rig's stream runs at another nominal rate from this time on: s, Hz.
    pub(crate) other_rate_from: Option<(f64, u32)>,
    feed: StandingFeed,
    watch: StandingWatch,
}

/// One second as judged: the report's spread; the bounds, the judge's relation and the slow
/// figure as the watch read them (the slow window withheld after a spell the judge could not
/// tell from, absent while evidence is); and what is shown.
#[derive(Clone)]
pub(crate) struct Second {
    pub(crate) t: f64,
    pub(crate) spread: WindowSpread,
    pub(crate) bounds: CrossBounds,
    pub(crate) judged: PeerRelation,
    pub(crate) long: Option<f64>,
    pub(crate) slow: Option<f64>,
    pub(crate) shown: Shown,
}

impl Pair {
    /// Marks with the stamp noise of the tracked relation's model (a wander of tens of µs
    /// over a hundred seconds, a few µs white a second).
    pub(crate) fn new(seed: u64, ppm: f64) -> Self {
        let mut n = StampNoise::new(seed, RATE, RATE / FPS as u32);
        Self::with(seed, ppm, Box::new(move || n.next_s()))
    }

    /// Marks whose stamps scatter `white_s` (sd, of a second's mean) and nothing else.
    pub(crate) fn quiet(seed: u64, ppm: f64, white_s: f64) -> Self {
        let mut rng = Rng::new(seed ^ 0x5EED);
        let per_mark = white_s * (FPS as f64).sqrt();
        Self::with(seed, ppm, Box::new(move || per_mark * rng.gaussian()))
    }

    fn with(seed: u64, ppm: f64, noise: Box<dyn FnMut() -> f64 + Send>) -> Self {
        Self {
            t0: Instant::now(),
            ppm,
            step: None,
            wander: None,
            noise,
            swing_s: 0.0,
            swing_len: 0.0,
            ramp_s: 0.0,
            swings_after: 0.0,
            our_noise: None,
            breaks_at: Vec::new(),
            moves: Vec::new(),
            moves_told: true,
            unsynced: None,
            swings: Vec::new(),
            rng: Rng::new(seed),
            epoch: StreamEpoch(1),
            their_base: 0.0,
            our_epoch: StreamEpoch(1),
            our_base: 0.0,
            own_ppm: 0.0,
            our_own_ppm: 0.0,
            own_follows: false,
            slew: None,
            slews: Vec::new(),
            our_slews: Vec::new(),
            link_down: Vec::new(),
            other_rate_from: None,
            feed: StandingFeed::new(),
            watch: StandingWatch::new(),
        }
    }

    pub(crate) fn swinging(mut self, level_s: f64, len_s: f64) -> Self {
        self.swing_s = level_s;
        self.swing_len = len_s;
        self
    }

    /// This rig's stamps carry the tracked relation's noise model as well, drawn from `seed`.
    pub(crate) fn our_noisy(mut self, seed: u64) -> Self {
        let mut n = StampNoise::new(seed ^ 0xA5A5, RATE, RATE / FPS as u32);
        self.our_noise = Some(Box::new(move || n.next_s()));
        self
    }

    /// Own lines split about the cross rate: each rig states half of it, opposite signs.
    pub(crate) fn split(mut self) -> Self {
        self.own_ppm = self.ppm / 2.0;
        self.our_own_ppm = -self.ppm / 2.0;
        self
    }

    /// The swing of the hour holding `from` s starts at `from` instead.
    pub(crate) fn swing_from(&mut self, from: f64) {
        let _ = self.swing(from);
        self.swings[(from / HOUR).floor() as usize].0 = from;
    }

    /// The other rig's stream reopens at `t` s: a new epoch, its index counting from zero.
    pub(crate) fn reopen_theirs(&mut self, t: f64) {
        self.epoch = StreamEpoch(self.epoch.0 + 1);
        self.their_base = (t + self.drift(t)) * f64::from(RATE);
    }

    /// This rig's stream reopens at `t` s.
    pub(crate) fn reopen_ours(&mut self, t: f64) {
        self.our_epoch = StreamEpoch(self.our_epoch.0 + 1);
        self.our_base = t * f64::from(RATE);
    }

    fn at(&self, t: f64) -> Instant {
        self.t0 + Duration::from_secs_f64(t)
    }

    /// The other rig's samples ahead of true time × rate at `t`, as a fraction of the rate.
    fn drift(&self, t: f64) -> f64 {
        let base = self.ppm * t;
        let stepped = self.step.map_or(0.0, |(from, p)| p * (t - from).max(0.0));
        let wandered = self.wander.map_or(0.0, |(amp, period)| {
            let w = std::f64::consts::TAU / period;
            amp * (1.0 - (w * t).cos()) / w
        });
        (base + stepped + wandered) * 1e-6
    }

    fn swing(&mut self, t: f64) -> f64 {
        if self.swing_s == 0.0 {
            return 0.0;
        }
        let hour = (t / HOUR).floor() as usize;
        let len = self.swing_len + 2.0 * self.ramp_s;
        while self.swings.len() <= hour {
            let h = self.swings.len() as f64;
            let from = h * HOUR + (HOUR - len) * self.rng.next();
            let sign = if self.rng.next() < 0.5 { -1.0 } else { 1.0 };
            let level = if from < self.swings_after {
                0.0
            } else {
                sign * self.swing_s
            };
            self.swings.push((from, level));
        }
        let (from, level) = self.swings[hour];
        if !(from..from + len).contains(&t) {
            return 0.0;
        }
        if self.ramp_s == 0.0 {
            return level;
        }
        let edge = (t - from).min(from + len - t) / self.ramp_s;
        level * edge.min(1.0)
    }

    fn local(&mut self, t: f64) -> LocalMark {
        let rate = f64::from(RATE);
        let s = t * rate - self.our_base;
        let block = (s / f64::from(PERIOD)).floor() * f64::from(PERIOD);
        let noise = self.our_noise.as_mut().map_or(0.0, |n| n()) + slewed(&self.our_slews, t);
        let t_block = (block + self.our_base) / rate + noise;
        LocalMark {
            epoch: self.our_epoch,
            rate: RATE,
            reference: (block as u64, (t_block * 1e9).round() as u64),
            line: StampLine {
                epoch_stamp_ns: 0,
                system_ns: SYS0,
                ppm: 0.0,
            },
            latest: s as u64,
            slack: 2 * u64::from(PERIOD),
            period: PERIOD,
            breaks: 0,
            moves: 0,
            at: self.at(t),
        }
    }

    fn frame(&mut self, t: f64) -> (FrameStamp, SourceLevelsFrame) {
        let lost: f64 = self.moves.iter().filter(|m| m.0 <= t).map(|m| m.2).sum();
        let index = (t + self.drift(t) - lost) * f64::from(RATE) - self.their_base;
        let sample = index.round() as u64 + 1_000_000;
        // On the old line the marks read `lost` early, sliding back as the line follows.
        let slid = slewed(&self.moves, t) - lost;
        let slewed = slewed(self.slew.as_slice(), t) + slewed(&self.slews, t);
        let err = (self.noise)() + self.swing(t) + slewed + slid;
        let told = self.moves.iter().filter(|(f, o, _)| f + o <= t).count() as u64;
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
            breaks: self.breaks_at.iter().filter(|b| **b <= t).count() as u64 + told,
            moves: if self.moves_told { told } else { 0 },
        };
        let f = SourceLevelsFrame {
            meta: SourceLevelsMeta {
                channels: Vec::new(),
                ballistic: Ballistic::Type1,
                pairs: Vec::new(),
                sources: Vec::new(),
                reads: Vec::new(),
                faces: Vec::new(),
                sample_rate_hz: self
                    .other_rate_from
                    .filter(|(from, _)| t >= *from)
                    .map_or(RATE, |(_, hz)| hz),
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
    pub(crate) fn run(&mut self, from: f64, to: f64, mut check: impl FnMut(&Second)) {
        let first = (from * FPS as f64).round() as u64;
        let last = (to * FPS as f64).round() as u64;
        for n in first..last {
            let t = n as f64 / FPS as f64;
            let (stamp, f) = self.frame(t);
            let arrive = t + 0.005;
            let now = self.at(arrive);
            let local = self.local(arrive);
            if !self.down(arrive) {
                self.feed
                    .frame(&stamp, Arc::new(f), Some(local), Some(PERIOD), now);
            }
            if n % FPS == 0 {
                let rep = self.feed.report(now);
                check(&self.judge(&rep, arrive));
            }
        }
    }

    /// No frames over `from..to` s (marks lost, the link silent), judged every second.
    pub(crate) fn idle(&mut self, from: f64, to: f64, mut check: impl FnMut(&Second)) {
        let mut t = from.ceil();
        while t < to {
            let rep = self.feed.report(self.at(t));
            check(&self.judge(&rep, t));
            t += 1.0;
        }
    }

    fn down(&self, t: f64) -> bool {
        self.link_down.iter().any(|(a, b)| (*a..*b).contains(&t))
    }

    /// The report as `control::standing` judges it.
    fn judge(&mut self, r: &StandingReport, t: f64) -> Second {
        let onset = self.step.filter(|(from, _)| self.own_follows && t >= *from);
        let own = self.own_ppm + onset.map_or(0.0, |(_, p)| p);
        let mut theirs = clocks(own);
        if self.unsynced.is_some_and(|(a, b)| (a..b).contains(&t)) {
            theirs.system = SystemClock::Unsynced { maxerror_us: 100 };
        }
        let ours = clocks(self.our_own_ppm);
        let down = self.down(t);
        let fed = Some(r).filter(|r| r.absent.is_none() && !down);
        let e = || {
            let sides = Sides {
                ours: (RigId(1), &ours),
                theirs: (RigId(2), Some(&theirs)),
                capture_stamps: true,
                set_offset: None,
                up: !down,
                stated: false,
            };
            let absent = if down {
                Some(CantTellReason::LinkDown)
            } else {
                r.absent.map(|_| CantTellReason::NoMarks)
            };
            evidence(sides, Some(r), absent)
        };
        let shown = self.watch.update(
            e(),
            fed.and_then(|r| r.minutes),
            Duration::from_secs_f64(t),
            WallNs(SYS0 + (t * 1e9) as u64),
        );
        // The judge as the watch read it: through the same withholding of the slow window.
        let bounds = shown.feed.bounds();
        let judged = judge(&Evidence {
            feed: shown.feed,
            ..e()
        });
        Second {
            t,
            spread: r.spread,
            bounds,
            judged,
            long: r.long.map(|l| l.0),
            slow: shown.feed.slow().map(|l| l.0),
            shown,
        }
    }
}

/// What `slews` (from s, over s, by s) have moved a system clock by at `t`, s.
fn slewed(slews: &[(f64, f64, f64)], t: f64) -> f64 {
    slews
        .iter()
        .map(|(from, over, by)| by * ((t - from) / over).clamp(0.0, 1.0))
        .sum()
}

pub(crate) fn clocks(own_ppm: f64) -> Clocks {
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
        stamp_watch: None,
    }
}

pub(crate) fn cross_rate(r: &PeerRelation) -> bool {
    matches!(
        r,
        PeerRelation::NotLocked {
            reason: NotLockedReason::CrossRate { .. }
        }
    )
}

pub(crate) fn not_locked(r: &PeerRelation) -> bool {
    matches!(r, PeerRelation::NotLocked { .. })
}

/// `run` for each seed of `seeds`, in parallel (the runs are independent): what each
/// returned, in the seeds' order.
pub(crate) fn each_seed<T: Send>(
    seeds: std::ops::RangeInclusive<u64>,
    run: impl Fn(u64) -> T + Sync,
) -> Vec<T> {
    std::thread::scope(|s| {
        let runs: Vec<_> = seeds
            .map(|seed| {
                let run = &run;
                s.spawn(move || run(seed))
            })
            .collect();
        runs.into_iter().map(|h| h.join().unwrap()).collect()
    })
}
