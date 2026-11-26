//! A remote rig's clock servo in the joined feed (`docs/design/tracked-clocks.md` §2–§4):
//! the remote rig's capture stamps, put on this rig's sample timeline, steer a
//! [`Servo`] that says where each of this rig's samples falls in the remote rig's.
//!
//! The servo's time axis is this rig's: its *media time* is this rig's sample index over the
//! rate, and a stamp pairs a remote sample index with the index of this rig's captured at the
//! same system time (`Joiner::local_of`). It is fed one stamp a second, as its white noise is
//! configured: the mean of that second's captures, each moved to the second's newest remote
//! index at the nominal rate, so frames count as often as they occur whatever the two rigs'
//! periods. A second the frames cover less than nine tenths of is not fed: one block's
//! capture carries far more noise than a second's mean.

use ac2_core::clock_map::StampLine;
use ac2_core::clock_rate::RateWindow;
use ac2_proto::units::RigId;
use ac2_resampler::servo::{MediaTime, Mode, NotReady, Servo, ServoConfig, Status};
use ac2_resampler::{Pos, Step};

use super::peer_clock::{BOUND_PPM, SHORT_BOUND_PPM};

/// Below this the servo's rate is not told from a pair whose clocks agree (ten steady sd of
/// a servo on stamps as configured): such a pair stays bit-exact.
pub(crate) const ENGAGE_FLOOR_PPM: f64 = 0.5;
/// The engage rule's two tiers, each a run of stamps in a row whose rate stands beyond
/// `max(floor_ppm, sd · rate sd)`. The stamp-path wander's 100 s correlation carries the
/// rate's error from stamp to stamp, so an excursion of a pair whose clocks agree lasts tens
/// of seconds, not one: that risk lies near the floor, where only a long run tells a small
/// offset from wander. A rate many sd out is no such excursion, and a few stamps settle it.
/// Chosen on simulated starts with the cross-rig stamp noise (`docs/design/tracked-clocks.md`
/// §4.1): neither tier engaged any of 10 000 starts at 0 ppm, nor the fast one any of 5000 at
/// ±0.3 ppm.
pub(crate) struct EngageTier {
    pub(crate) floor_ppm: f64,
    pub(crate) sd: f64,
    pub(crate) stamps: u32,
}

/// The fast tier: a USB mic's 7 ppm engages some 5 s after acquisition.
pub(crate) const ENGAGE_FAST: EngageTier = EngageTier {
    floor_ppm: 2.0,
    sd: 6.0,
    stamps: 5,
};
/// The slow tier: offsets down to the floor, after a minute of stamps.
pub(crate) const ENGAGE_SLOW: EngageTier = EngageTier {
    floor_ppm: ENGAGE_FLOOR_PPM,
    sd: 4.0,
    stamps: 60,
};

impl EngageTier {
    fn clear(&self, rate_ppm: f64, sd_ppm: Option<f64>) -> bool {
        sd_ppm.is_some_and(|sd| (self.sd * sd).max(self.floor_ppm) < rate_ppm.abs())
            && rate_ppm.abs() < MAX_TRACK_PPM
    }
}

/// The resampler's range: beyond it is another nominal rate or a broken clock.
pub(crate) const MAX_TRACK_PPM: f64 = ac2_proto::model::TRACK_RANGE_PPM;
/// A second whose frames cover less than this share of it is not fed.
const FULL_SHARE: f64 = 0.9;

/// What reset the servo last.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResetKind {
    /// `Servo::reset`: tracking's start, or a re-acquire after a rate step.
    Full,
    /// `Servo::reset_phase`: a gap on the remote rig, a break on this one, or stamps back
    /// after a spell without them; the rate is kept.
    Phase,
}

/// A remote rig's tracking, in the joiner's once-a-second report.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct TrackReport {
    /// This rig's stream in this joiner, counted from 0; bumped on every restart.
    pub(crate) stream: u32,
    /// `None` until `Track` started the servo for this stream.
    pub(crate) servo: Option<ServoReport>,
    /// Since a `Track` for this stream was refused, s: no servo or resampler runs at this
    /// stream's rate and period, so none will start.
    pub(crate) refused_s: Option<f64>,
}

/// The servo of a tracked rig as the joiner reports it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ServoReport {
    /// At this rig's newest sample.
    pub(crate) status: Status,
    /// The joined feed takes this rig's inputs through the resamplers.
    pub(crate) engaged: bool,
    /// The servo's last reset and the seconds since it. A phase reset of a servo not
    /// acquired since its last reset leaves this as it was.
    pub(crate) last_reset: (ResetKind, f64),
    /// Since the last stamp fed, s; the joiner's own count, kept across resets
    /// (`Status::since_stamp_s` is `None` after any).
    pub(crate) since_stamp_s: Option<f64>,
    /// Since the last full reset (the start, a re-acquire), s: the relation measures for a
    /// minute from it, whatever phase resets came since.
    pub(crate) since_full_s: f64,
    /// Re-acquires since the start.
    pub(crate) reacquired: u32,
    /// How far back from this rig's newest sample the placement is not vouched for, s.
    pub(crate) unvouched_s: f64,
    /// Whose stamps stopped, when none are fed.
    pub(crate) stamps_from: Option<RigId>,
}

/// This rig's sample index (fractional) captured at system time `system_ns`, through its
/// stamp line and its newest stamped block `reference` (index, stamp). Only differences go
/// through `f64`: system time itself, near 2⁶⁰ ns, would be rounded to 256 ns there.
pub(crate) fn local_of_system(
    reference: (u64, u64),
    line: StampLine,
    rate: f64,
    system_ns: u64,
) -> f64 {
    let since_line = (i128::from(system_ns) - i128::from(line.system_ns)) as f64;
    let line_to_ref = (i128::from(line.epoch_stamp_ns) - i128::from(reference.1)) as f64;
    let stamp = since_line / (1.0 + line.ppm * 1e-6) + line_to_ref;
    reference.0 as f64 + stamp * rate / 1e9
}

/// This rig's sample `index` as media time, formed in u128: `index · 10⁹ / rate` would
/// overflow u64 after 53 h at 96 kHz.
fn media_of_index(index: u64, rate: u32) -> MediaTime {
    let ns = u128::from(index) * 1_000_000_000 / u128::from(rate.max(1));
    MediaTime::from_nanos(u64::try_from(ns).unwrap_or(u64::MAX))
}

/// One second's captures, the frames of the remote rig's stamp channel placed in it.
#[derive(Debug, Clone, Copy)]
struct Second {
    /// The second: `[j·rate, (j + 1)·rate)` of this rig's index.
    j: u64,
    /// The newest remote index among its frames.
    newest: u64,
    /// The first frame's placed index minus its remote index, and the sum over the frames
    /// of theirs minus that (so the sum keeps its precision).
    first: f64,
    sum: f64,
    n: u32,
    /// Remote frames covered.
    frames: u64,
}

impl Second {
    /// Adds a frame from remote index `start`, its capture placed at this rig's `local`, to
    /// `open`; the second it closed, if any. A frame placed in a second already closed
    /// (bunched behind a later one) is dropped.
    fn add(
        open: &mut Option<Self>,
        rate: u32,
        start: u64,
        frames: u32,
        local: f64,
    ) -> Option<Self> {
        let j = (local / f64::from(rate)).floor() as u64;
        let offset = local - start as f64;
        match open {
            Some(s) if s.j == j => {
                s.newest = s.newest.max(start);
                s.sum += offset - s.first;
                s.n += 1;
                s.frames += u64::from(frames);
                None
            }
            Some(s) if s.j > j => None,
            _ => open.replace(Self {
                j,
                newest: start,
                first: offset,
                sum: 0.0,
                n: 1,
                frames: u64::from(frames),
            }),
        }
    }

    /// The second's stamp: its newest remote index and the mean of its frames' placed
    /// captures, each moved to that index at the nominal rate.
    fn stamp(&self) -> (u64, f64) {
        let mean = self.first + self.sum / f64::from(self.n);
        (self.newest, self.newest as f64 + mean)
    }

    /// Its frames cover enough of it to be fed.
    fn full(&self, rate: u32) -> bool {
        self.frames as f64 >= FULL_SHARE * f64::from(rate)
    }
}

/// A remote rig's clock servo and what the joiner decides with it.
#[derive(Debug)]
pub(crate) struct RigTrack {
    /// `None` at a rate the servo cannot run at: never tracked.
    servo: Option<Servo>,
    rate: u32,
    stream: u32,
    started: bool,
    engaged: bool,
    second: Option<Second>,
    /// The last reset and this rig's index at it.
    last_reset: (ResetKind, u64),
    /// This rig's index at the last full reset: a rate window counts only once it starts
    /// after it.
    full_reset_at: u64,
    acquired_since_reset: bool,
    /// This rig's index of the last stamp fed.
    last_stamp_at: Option<u64>,
    reacquired: u32,
    /// The placement is vouched for up to this index of this rig.
    vouched: Option<u64>,
    stamps_from: Option<RigId>,
    /// Frames came without usable stamps since the last stamp fed.
    unstamped: bool,
    /// The rate the columns are marked with, ppb: the servo's acquired rate, held once
    /// engaged until a full reset, so a recording notes a placement change, not the rate's
    /// wander from second to second.
    rate_ppb: Option<i64>,
    /// This rig's index when a `Track` for this stream was refused.
    refused_at: Option<u64>,
    /// `rate_ppb` is held: set at engagement, cleared by a full reset.
    rate_held: bool,
    /// Acquired stamps in a row, up to now, clear by the slow and the fast tier.
    clear_run: u32,
    fast_run: u32,
    /// A position before the retained input was warned of in this stream.
    pub(crate) warned: bool,
}

impl RigTrack {
    pub(crate) fn new(rate: u32) -> Self {
        Self {
            servo: Servo::new(ServoConfig::cross_rig(), rate).ok(),
            rate,
            stream: 0,
            started: false,
            engaged: false,
            second: None,
            last_reset: (ResetKind::Full, 0),
            full_reset_at: 0,
            acquired_since_reset: false,
            last_stamp_at: None,
            reacquired: 0,
            vouched: None,
            stamps_from: None,
            unstamped: false,
            rate_ppb: None,
            rate_held: false,
            refused_at: None,
            clear_run: 0,
            fast_run: 0,
            warned: false,
        }
    }

    pub(crate) fn started(&self) -> bool {
        self.started
    }

    /// A new stream of the rig (an input (re)anchored): its tracking is dropped with the old
    /// one.
    pub(crate) fn bump(&mut self) {
        self.stream = self.stream.wrapping_add(1);
        self.started = false;
        self.engaged = false;
        self.second = None;
        self.reacquired = 0;
        self.vouched = None;
        self.last_stamp_at = None;
        self.stamps_from = None;
        self.unstamped = false;
        self.rate_ppb = None;
        self.rate_held = false;
        self.refused_at = None;
        self.clear_run = 0;
        self.fast_run = 0;
        self.warned = false;
        if let Some(s) = &mut self.servo {
            s.reset();
        }
    }

    /// Starts the servo for `stream` at this rig's index `at`; false for a stale stream, a
    /// duplicate, or a rate the servo cannot run at.
    pub(crate) fn start(&mut self, stream: u32, at: u64) -> bool {
        if stream != self.stream || self.started {
            return false;
        }
        if self.servo.is_none() {
            self.refuse(stream, at);
            return false;
        }
        self.started = true;
        self.full_reset(at);
        true
    }

    /// A `Track` for `stream` refused at this rig's index `at`: reported, so the relation
    /// does not wait for a servo that never starts.
    pub(crate) fn refuse(&mut self, stream: u32, at: u64) {
        if stream != self.stream || self.refused_at.is_some() {
            return;
        }
        tracing::warn!(
            "clock servo not started for stream {stream}: no servo or resampler at this rate and period"
        );
        self.refused_at = Some(at);
    }

    fn full_reset(&mut self, at: u64) {
        if let Some(s) = &mut self.servo {
            s.reset();
        }
        self.second = None;
        self.last_reset = (ResetKind::Full, at);
        self.full_reset_at = at;
        self.acquired_since_reset = false;
        self.rate_held = false;
        self.clear_run = 0;
        self.fast_run = 0;
    }

    /// Re-acquires the phase, keeping the rate: a gap on the remote rig, a break on this one,
    /// stamps back after a spell without them.
    pub(crate) fn reset_phase(&mut self, at: u64) {
        if !self.started {
            return;
        }
        if let Some(s) = &mut self.servo {
            s.reset_phase();
        }
        self.second = None;
        if self.acquired_since_reset {
            self.last_reset = (ResetKind::Phase, at);
            self.acquired_since_reset = false;
        }
    }

    /// One frame of the rig's stamp channel: its remote index and frames, and its capture
    /// placed on this rig's index, or whose stamps are missing (`None`: a system clock not
    /// synced). `windows`: the cross-rig rate windows (short, long). `latest`: one past this
    /// rig's newest sample.
    pub(crate) fn frame(
        &mut self,
        start: u64,
        frames: u32,
        placed: Result<f64, Option<RigId>>,
        windows: [&RateWindow; 2],
        latest: u64,
    ) {
        if !self.started {
            return;
        }
        let local = match placed {
            Ok(l) if l >= 0.0 => l,
            Ok(_) => return,
            Err(from) => {
                // The second is cut: a mean over part of it would weigh as a whole one.
                self.second = None;
                self.stamps_from = from;
                self.unstamped = true;
                return;
            }
        };
        self.stamps_from = None;
        if std::mem::take(&mut self.unstamped) && self.last_stamp_at.is_some() {
            // An unsynced clock may have stepped meanwhile: the phase is not trusted across.
            self.reset_phase(latest);
        }
        if let Some(s) = Second::add(&mut self.second, self.rate, start, frames, local) {
            self.close(s, windows, latest);
        }
    }

    /// A second closed: its stamp fed if it is full, then the re-acquire and the engage
    /// checks, in that order.
    fn close(&mut self, s: Second, windows: [&RateWindow; 2], latest: u64) {
        if !s.full(self.rate) {
            return;
        }
        let (newest, local) = s.stamp();
        let at =
            MediaTime::from_nanos((local * 1e9 / f64::from(self.rate)).round().max(0.0) as u64);
        let Some(servo) = &mut self.servo else {
            return;
        };
        servo.observe_stamp(newest, at);
        let index = local.round().max(0.0) as u64;
        self.last_stamp_at = Some(index);
        let status = servo.status(media_of_index(latest, self.rate));
        let Some(rate_ppm) = status.rate_ppm.filter(|_| status.mode != Mode::Acquiring) else {
            return;
        };
        self.acquired_since_reset = true;
        self.vouched = Some(self.vouched.map_or(index, |v| v.max(index)));
        if !self.rate_held {
            self.rate_ppb = Some((rate_ppm * 1e3).round() as i64);
            self.rate_held = self.engaged;
        }
        if self.reacquire(rate_ppm, windows, latest) {
            return;
        }
        let run = |r: u32, tier: &EngageTier| {
            if tier.clear(rate_ppm, status.rate_sd_ppm) {
                r.saturating_add(1)
            } else {
                0
            }
        };
        self.clear_run = run(self.clear_run, &ENGAGE_SLOW);
        self.fast_run = run(self.fast_run, &ENGAGE_FAST);
        if !self.engaged
            && (self.clear_run >= ENGAGE_SLOW.stamps || self.fast_run >= ENGAGE_FAST.stamps)
        {
            self.engaged = true;
            self.rate_held = true;
        }
    }

    /// A rate step is outside the servo's model: the relation's own windows tell it, each
    /// counting once it started after the servo's last full reset. True when it reset.
    fn reacquire(&mut self, rate_ppm: f64, windows: [&RateWindow; 2], latest: u64) -> bool {
        let [short, long] = windows;
        for (w, bound) in [(short, SHORT_BOUND_PPM), (long, BOUND_PPM)] {
            let (Some(r), Some((_, ns))) = (w.rate(), w.first()) else {
                continue;
            };
            let from = (u128::from(ns) * u128::from(self.rate) / 1_000_000_000) as u64;
            if from < self.full_reset_at || (rate_ppm - r.ppm).abs() <= bound {
                continue;
            }
            tracing::info!(
                "clock servo re-acquires: {rate_ppm:+.2} ppm against {:+.2} ppm over the last {:.0} s",
                r.ppm,
                r.span_s
            );
            self.full_reset(latest);
            self.reacquired += 1;
            self.vouched = Some(from);
            return true;
        }
        false
    }

    /// Where this rig's block `[first, first + len)` falls in the remote rig's samples, once
    /// engaged; `None` before.
    pub(crate) fn block(
        &mut self,
        first: u64,
        len: usize,
    ) -> Option<Result<(Pos, Step), NotReady>> {
        if !self.engaged {
            return None;
        }
        Some(self.servo.as_mut()?.block(first, len))
    }

    /// The `tracked` mark of an engaged rig's columns: the servo's acquired rate at engagement
    /// or at the first acquired stamp after a full reset, ppb.
    pub(crate) fn mark(&self) -> Option<i64> {
        self.engaged.then_some(self.rate_ppb).flatten()
    }

    pub(crate) fn report(&self, latest: u64) -> TrackReport {
        let rate = f64::from(self.rate);
        let secs = |from: u64| latest.saturating_sub(from) as f64 / rate;
        let servo = self
            .servo
            .as_ref()
            .filter(|_| self.started)
            .map(|s| ServoReport {
                status: s.status(media_of_index(latest, self.rate)),
                engaged: self.engaged,
                last_reset: (self.last_reset.0, secs(self.last_reset.1)),
                since_stamp_s: self.last_stamp_at.map(secs),
                since_full_s: secs(self.full_reset_at),
                reacquired: self.reacquired,
                unvouched_s: secs(self.vouched.unwrap_or(self.full_reset_at)),
                stamps_from: self.stamps_from,
            });
        TrackReport {
            stream: self.stream,
            servo,
            refused_s: self.refused_at.map(secs),
        }
    }
}

#[cfg(test)]
#[path = "track_tests.rs"]
mod tests;
