//! A remote rig's clock servo in the joined feed (`docs/design/tracked-clocks.md` §2–§4):
//! the remote rig's capture stamps, put on this rig's sample timeline, steer a
//! [`Servo`] that says where each of this rig's samples falls in the remote rig's.
//!
//! The servo's time axis is this rig's: its *media time* is this rig's sample index over the
//! rate, and a stamp pairs a remote sample index with the index of this rig's captured at the
//! same system time (`Joiner::local_of`). It is fed one stamp a second, as its white noise is
//! configured: the mean of that second's captures paired with the mean of their remote
//! indices, which lies on the map whatever its rate, so frames count as often as they occur
//! whatever the two rigs' periods. A second the frames cover less than nine tenths of is not
//! fed: one block's capture carries far more noise than a second's mean.

use ac2_core::clock_map::StampLine;
use ac2_proto::units::RigId;
use ac2_resampler::servo::{MediaTime, Mode, NotReady, Servo, ServoConfig, Status};
use ac2_resampler::{Pos, Step};

use crate::stamp_trace::TripNote;

#[path = "track_journal.rs"]
mod journal;
use journal::{HoldTally, StepStamps};
#[path = "track_step.rs"]
mod step_watch;
use step_watch::StepWatch;
#[path = "track_spread.rs"]
pub(crate) mod spread;
use spread::RelationSpread;
#[path = "track_parts.rs"]
mod parts;
use parts::Parts;
#[path = "track_windows.rs"]
mod windows;
pub(crate) use windows::CrossWindows;
#[path = "track_break.rs"]
mod moves;
#[cfg(test)]
pub(crate) use moves::Mover;
use moves::{MOVE_BREAK_S, StampMoves};
pub(crate) use parts::{FrameParts, Split, TREND, TREND_MIN};
#[cfg(test)]
pub(crate) use parts::{HoldMeans, MapsOut};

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

/// Of the last [`STEP_OF`] stamps, once acquired, this many beyond the servo's gate are a
/// step of system time on either rig (or a rate step faster than the servo follows) rather
/// than stamp noise: the gate passes a stamp as configured once in 16 000, and a lone late
/// stamp (a scheduling stall, a bunched second) is one. Not strictly in a row: a stamp the
/// gated estimate has been pulled towards can fall inside once during a step's ramp.
pub(crate) const STEP_STAMPS: u32 = 3;
pub(crate) const STEP_OF: u32 = 4;
/// A stepped system clock reaches the stamps through each rig's stamp line, a least-squares
/// fit over the last [`crate::capture_clock::WINDOW_S`] anchored at its newest pair: a step
/// `D` moves that end by `D·(4u − 3u²)`, `u` the share of the window since the step, a ramp
/// over the whole window. The stamps are set aside this long from the step's detection, so
/// the servo re-acquires on lines that hold none of it.
pub(crate) const STEP_HOLD_S: f64 = crate::capture_clock::WINDOW_S;
/// How far before its first stamp beyond the gate a step began, at most: the ramp's end
/// first reaches its peak `4D/3` two thirds of the window after the step, so a step the
/// gate catches at all crossed it by then.
pub(crate) const STEP_REACH_S: f64 = crate::capture_clock::WINDOW_S * 2.0 / 3.0;
/// A stamp beyond the gate defers a re-acquire and an engagement while the run it starts
/// can still become a step ([`STEP_STAMPS`] of [`STEP_OF`] a second apart, with a stamp's
/// slack): past this the window rule decides, so stamps beyond the gate now and then
/// (fewer than a step's) never keep a servo from re-acquiring or engaging.
const DEFER_S: f64 = 2.0 * STEP_OF as f64;
/// An engaged servo, acquired, places the rig's audio outside what this rig holds of it
/// this long, while the count path held every block: the stamps map the two system clocks,
/// and one of them stepped by more than the audio held. The rig's inputs then re-anchor, as
/// a new stream of it does (`docs/design/tracked-clocks.md` §4.5): longer than the
/// relation's own `NotPlaced` grace, so the operator sees why before the inputs move.
pub(crate) const REANCHOR_S: f64 = 20.0;
/// Stamps placing the capture before this rig's stream began set the stamps aside after
/// this long (a stray one is no step), and re-anchor the inputs after [`STEP_HOLD_S`], once
/// the stamp line holds no ramp of the step: the anchor then reads the clocks as they stand.
const BEFORE_S: f64 = 1.0;
/// Frames of a stream come every period: negative placements further apart than this are
/// not one run, and [`BEFORE_S`] starts over.
const BEFORE_GAP_S: f64 = 0.25;
/// Each re-anchor of an incarnation doubles how long its cause must stand before the next,
/// up to this: a clock that keeps stepping costs a meter at most one re-anchor an hour.
const REANCHOR_MAX_S: f64 = 3600.0;
/// The servo placing every block, unheld, this long refills the re-anchors: a step much
/// later is a new event, met at the first wait again.
const REANCHOR_REFILL_S: f64 = 600.0;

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
    /// How far the relation's stamps scatter about the tracked phase.
    pub(crate) spread: ac2_proto::model::StampSpread,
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
    /// The bound a stamp counts towards a step beyond, against the last stamp's gate, s.
    pub(crate) step_bound_s: Option<f64>,
    /// The servo's lag behind the windows' rate, bounded, s ([`CrossWindows::lag_s`]).
    pub(crate) lag_s: Option<f64>,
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
    /// The stamps are set aside: a step of system time was detected and the hold has not
    /// ended, or they place the capture before this rig's stream began.
    pub(crate) stepped: bool,
    /// Since an input of the rig has been taken by count though the servo placed it (outside
    /// the input it holds), s.
    pub(crate) unplaced_s: Option<f64>,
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

/// This rig's (fractional) sample index `local` as media time.
fn media_of_local(local: f64, rate: u32) -> MediaTime {
    MediaTime::from_nanos((local * 1e9 / f64::from(rate)).round().max(0.0) as u64)
}

/// One second's captures, the frames of the remote rig's stamp channel placed in it.
#[derive(Debug, Clone, Copy)]
struct Second {
    /// The second: `[j·rate, (j + 1)·rate)` of this rig's index.
    j: u64,
    /// The newest remote index among its frames.
    newest: u64,
    /// The first frame's remote index, and the sum over the frames of theirs minus it: exact
    /// in integers, where a sum of raw indices near 2⁴⁰ would round in `f64`, and wide
    /// enough that no indices a peer sends, however far apart, can overflow it.
    first_index: u64,
    index_sum: i128,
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
    /// `open`; the second it closed, if any. A frame placed in the second just closed
    /// (bunched behind a later one) is dropped; one placed further back starts a second
    /// afresh, or a second a stepped clock's ramp put far ahead (its peak lies a third of
    /// the step past where the stamps settle) would hold every stamp after it.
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
                s.index_sum += i128::from(start) - i128::from(s.first_index);
                s.sum += offset - s.first;
                s.n += 1;
                s.frames += u64::from(frames);
                None
            }
            Some(s) if s.j == j + 1 => None,
            _ => open.replace(Self {
                j,
                newest: start,
                first_index: start,
                index_sum: 0,
                first: offset,
                sum: 0.0,
                n: 1,
                frames: u64::from(frames),
            }),
        }
    }

    /// The second's stamp: the mean of its frames' remote indices, paired with the mean of
    /// their placed captures. Over a map linear in the remote index, the mean of the placed
    /// captures is the map at the mean index whatever the frames' spacing, so the pair lies
    /// on the map; a pair at any other index would be the map of another moment, off by the
    /// map's rate times the distance. The servo takes a whole index: the mean is rounded and
    /// the placement moved with it at the nominal rate, which leaves the rate's departure
    /// from nominal times under half a sample (5·10⁻⁴ samples at 1000 ppm).
    fn stamp(&self) -> (u64, f64) {
        let n = i128::from(self.n);
        let offset = self.first + self.sum / f64::from(self.n);
        // Rounded half away from zero in integers: the sum's division exact, no `f64` near
        // the index's size.
        let ahead = (2 * self.index_sum + self.index_sum.signum() * n) / (2 * n);
        // The mean of the frames' indices lies among them, so inside `u64`.
        let index = u64::try_from(i128::from(self.first_index) + ahead).unwrap_or(self.newest);
        (index, index as f64 + offset)
    }

    /// This rig's index at the second's newest capture: how far its stamps reach.
    fn reach(&self) -> f64 {
        self.newest as f64 + self.first + self.sum / f64::from(self.n)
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
    /// The step rule's window and the line it judges a run against.
    watch: StepWatch,
    /// How far the relation's own stamps reach: the step rule's bound.
    spread: RelationSpread,
    /// The last step, for the fan-out's trace of this rig's block stamps.
    trip: Option<TripNote>,
    /// Stamps are set aside until this rig's index: a step of system time is still in a
    /// stamp line.
    step_hold: Option<u64>,
    /// Stamps were set aside after they jumped: true until the hold ends.
    stepped: bool,
    /// The last move of this rig's own stamps against the step hold in force.
    moves: StampMoves,
    /// The rig, as the journal names it.
    who: String,
    /// The last step's stamps, and those set aside through its hold, as the journal gives
    /// them.
    step_stamps: StepStamps,
    hold: Option<HoldTally>,
    /// The seconds fed, split by clock, for the journal.
    parts: Parts,
    /// The cross-rate windows hold a step of system time: the joiner starts them over.
    windows_stale: bool,
    /// The span of the window that told the last rate step, s.
    #[cfg(test)]
    told_span_s: Option<f64>,
    /// An input's pull fell outside the input it holds in the block being placed.
    fault_now: bool,
    /// This rig's index from which an input has been taken by count though the servo placed
    /// it.
    unplaced_from: Option<u64>,
    /// This rig's index from which every block the servo did not place was held by the
    /// count path's ring (no link stall in it).
    reanchor_from: Option<u64>,
    /// An input's ring did not hold the faulted block being placed.
    starved_now: bool,
    /// This rig's index from which the stamps have placed the remote capture before this
    /// rig's index 0, and whether that has stood [`BEFORE_S`] (the stamps set aside).
    before_from: Option<u64>,
    before_held: bool,
    /// This rig's index at the latest such placement.
    before_last: Option<u64>,
    /// This rig's index from which the stamps have been set aside so while the count path
    /// held every block.
    before_run_from: Option<u64>,
    /// Re-anchors of this incarnation since the servo last placed cleanly for
    /// [`REANCHOR_REFILL_S`]: each doubles the next one's wait.
    reanchors: u32,
    /// This rig's index from which the servo has placed every block, unheld.
    clean_from: Option<u64>,
    /// A position before the retained input was warned of in this stream.
    pub(crate) warned: bool,
}

impl RigTrack {
    /// `who`: the rig, as the journal names it.
    pub(crate) fn new(rate: u32, who: String) -> Self {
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
            watch: StepWatch::default(),
            spread: RelationSpread::new(),
            trip: None,
            step_hold: None,
            stepped: false,
            moves: StampMoves::default(),
            who,
            step_stamps: StepStamps::default(),
            hold: None,
            parts: Parts::default(),
            windows_stale: false,
            #[cfg(test)]
            told_span_s: None,
            fault_now: false,
            unplaced_from: None,
            reanchor_from: None,
            starved_now: false,
            before_from: None,
            before_held: false,
            before_last: None,
            before_run_from: None,
            reanchors: 0,
            clean_from: None,
            warned: false,
        }
    }

    /// The last step not yet taken by the fan-out.
    pub(crate) fn take_trip(&mut self) -> Option<TripNote> {
        self.trip.take()
    }

    pub(crate) fn started(&self) -> bool {
        self.started
    }

    /// A new stream of the rig (an input (re)anchored): its tracking is dropped with the old
    /// one.
    pub(crate) fn bump(&mut self) {
        self.reanchors = 0;
        self.drop_stream();
    }

    /// The rig's inputs re-anchor on their own ([`REANCHOR_S`]): a new stream like
    /// [`Self::bump`], but the same incarnation, whose next re-anchor waits twice as long.
    pub(crate) fn bump_reanchored(&mut self) {
        self.reanchors = self.reanchors.saturating_add(1);
        self.drop_stream();
    }

    /// The rig's inputs re-anchor because the clocks agree again: a new stream like
    /// [`Self::bump`], the count of re-anchors kept, so a clock stepping away and back
    /// still waits longer each time until the servo has placed cleanly for
    /// [`REANCHOR_REFILL_S`].
    pub(crate) fn bump_kept(&mut self) {
        self.drop_stream();
    }

    /// This rig's index from which the servo has placed every block, unheld.
    pub(crate) fn clean_from(&self) -> Option<u64> {
        self.clean_from
    }

    /// The last step's split, and its hold's by clock: the mean innovation and each part, s.
    #[cfg(test)]
    pub(crate) fn split(&self) -> Option<(Split, Option<HoldMeans>)> {
        let h = self.hold.as_ref()?;
        Some((h.step, h.split.as_ref().and_then(|s| s.means())))
    }

    /// Re-anchors of this incarnation not yet refilled.
    #[cfg(test)]
    pub(crate) fn reanchors(&self) -> u32 {
        self.reanchors
    }

    fn drop_stream(&mut self) {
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
        self.watch = StepWatch::default();
        // A new stream: the spread starts over. A full or phase reset within a stream (a
        // re-acquire, a step's hold, a gap or break) keeps it: the same capture paths stamp
        // on, and the settled servo's recovery is kept out of it by `spread`.
        self.spread.reset();
        self.parts.clear();
        self.step_hold = None;
        self.stepped = false;
        self.moves.reset();
        self.windows_stale = false;
        self.unplaced_from = None;
        self.reanchor_from = None;
        self.starved_now = false;
        self.clear_before();
        self.clean_from = None;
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
        self.watch = StepWatch::default();
        self.spread.servo_reset();
        self.parts.clear();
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
        self.watch = StepWatch::default();
        // The stamps waiting to be figured may already carry the jump that broke the phase.
        self.spread.stepped();
        self.parts.clear();
        if self.acquired_since_reset {
            self.last_reset = (ResetKind::Phase, at);
            self.acquired_since_reset = false;
        }
    }

    /// One frame of the rig's stamp channel: its remote index and frames, and its capture
    /// placed on this rig's index, or whose stamps are missing (`None`: a system clock not
    /// synced), with both rigs' clocks `f` that placed it. `windows`: the cross-rig rate
    /// windows. `latest`: one past this rig's newest sample.
    pub(crate) fn frame(
        &mut self,
        start: u64,
        frames: u32,
        placed: Result<f64, Option<RigId>>,
        f: Option<&FrameParts>,
        windows: &CrossWindows,
        latest: u64,
    ) {
        if !self.started {
            return;
        }
        if !matches!(placed, Ok(l) if l < 0.0) {
            self.clear_before();
        } else {
            // Captured before this rig's index 0 by the stamps: a system clock stepped by
            // more than this rig's stream is old, no stamp the servo could take, in a step's
            // hold or not. Once that stands, set aside like a step's, until the inputs
            // re-anchor.
            self.second = None;
            if self.before_last.is_some_and(|l| {
                latest.saturating_sub(l) as f64 > BEFORE_GAP_S * f64::from(self.rate)
            }) {
                self.before_from = None;
            }
            self.before_last = Some(latest);
            let from = *self.before_from.get_or_insert(latest);
            self.before_held |=
                latest.saturating_sub(from) as f64 >= BEFORE_S * f64::from(self.rate);
            return;
        }
        if let Some(until) = self.step_hold {
            if latest < until {
                // A step still in a stamp line: no second is fed until the lines are clean.
                // The journal follows the stamps against the coasting line, which it only
                // reads.
                self.second = None;
                if let (Some(h), Some(servo)) = (&mut self.hold, &self.servo) {
                    match placed {
                        Ok(l) => h.frame(servo, start, frames, l, f),
                        Err(_) => h.second = None,
                    }
                }
                return;
            }
            self.end_hold(latest, STEP_HOLD_S, "");
        }
        let local = match placed {
            Ok(l) => l,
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
        let rate = self.rate;
        if let Some((s, m)) = self
            .parts
            .add(&mut self.second, rate, start, frames, local, f)
        {
            self.close(s, m, windows, latest);
        }
    }

    /// A step's hold ends after `held` s: the lines are clean, or the source told the cause
    /// (`why`, closing the line). What tripped the gate may as well have been a rate step
    /// (its phase grows through the gate within seconds, as a step's ramp does), so both the
    /// rate and the phase are acquired afresh, a re-acquire like the windows' own; the
    /// windows, which held the ramp too, start over.
    fn end_hold(&mut self, latest: u64, held: f64, why: &str) {
        tracing::info!(
            "{}: capture stamps taken again after {held:.0} s set aside: the clock servo re-acquires rate and phase{}; {}{why}",
            self.who,
            if self.engaged {
                ", its inputs taken by count until it has"
            } else {
                ""
            },
            self.hold.as_ref().map_or_else(String::new, HoldTally::text)
        );
        self.step_hold = None;
        self.moves.hold_ended();
        self.windows_stale = true;
        self.stepped = false;
        self.full_reset(latest);
        self.reacquired += 1;
        // No stamp was fed for the hold by choice, not for want of stamps: the servo acquires
        // from here, not a coast since the last stamp before the step.
        self.last_stamp_at = None;
    }

    /// A second closed: its stamp fed if it is full, then the re-acquire and the engage
    /// checks, in that order.
    fn close(&mut self, s: Second, m: Option<parts::Means>, windows: &CrossWindows, latest: u64) {
        if !s.full(self.rate) {
            return;
        }
        let (stamped, local) = s.stamp();
        let at = media_of_local(local, self.rate);
        let Some(servo) = &mut self.servo else {
            return;
        };
        let index = s.reach().round().max(0.0) as u64;
        let spread = self.spread.spread();
        let (beyond, step, taken) =
            (self.watch).feed(servo, stamped, at, index, self.acquired_since_reset, spread);
        let status = servo.status(media_of_index(latest, self.rate));
        let taken = taken.filter(|_| step.is_none());
        (self.spread).second(index, self.rate, taken, &status, &self.who);
        self.parts.fed(m, beyond);
        self.last_stamp_at = Some(index);
        if let Some(found) = step {
            self.spread.stepped();
            if let Some(who) = self.moves.just_broke(found.counted_from, self.rate) {
                tracing::info!(
                    "{}: capture stamps jumped within {MOVE_BREAK_S:.0} s of {} breaking (its stamps moved against its frame count): no step declared, the clock servo re-acquires its phase",
                    self.who,
                    who.stream(&self.who)
                );
                self.reset_phase(latest);
                return;
            }
            let split = self.parts.split(&found.stamps);
            let before = self.parts.before_run() as u64 * u64::from(self.rate);
            let (who, fit_end) = (self.who.clone(), index.saturating_sub(before));
            // The first second whose stamp counted towards the step, from its start.
            let rate = u64::from(self.rate);
            let first = found.counted_from / rate * rate;
            let fit_end = fit_end.min(first);
            self.trip = Some(TripNote {
                who,
                first,
                fit_end,
            });
            self.step(latest, found.stamps, split, found.outliers_from);
            return;
        }
        let Some(rate_ppm) = status.rate_ppm.filter(|_| status.mode != Mode::Acquiring) else {
            return;
        };
        self.acquired_since_reset = true;
        self.stepped = false;
        self.vouched = Some(self.vouched.map_or(index, |v| v.max(index)));
        if !self.rate_held {
            self.rate_ppb = Some((rate_ppm * 1e3).round() as i64);
            self.rate_held = self.engaged;
        }
        if (self.watch.outliers_from())
            .is_some_and(|f| index.saturating_sub(f) as f64 <= DEFER_S * f64::from(self.rate))
        {
            // A stamp of the last few beyond the gate may be a step's ramp starting, which
            // the windows already hold from its first stamp: neither a re-acquire on them nor
            // an engagement until the stamps say which. A rate step's window evidence is
            // still there once they are back inside the gate.
            return;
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

    /// Stamps that stay beyond the gate: system time stepped on one of the rigs. Its ramp
    /// through the stamp lines would be followed as phase and taken for rate (a re-acquire
    /// on it, or an engagement), so the stamps are set aside until the lines are clean, the
    /// servo coasting meanwhile; the placement is unvouched back to where the step can have
    /// begun.
    fn step(&mut self, latest: u64, stamps: StepStamps, split: Split, first: u64) {
        let rate = f64::from(self.rate);
        tracing::warn!(
            "{}: capture stamps jumped against the clock servo's line (a step of system time on either rig, or of rate): set aside for {STEP_HOLD_S:.0} s, its inputs taken by count; {}; {}",
            self.who,
            stamps.text(),
            split.text()
        );
        self.step_stamps = stamps;
        self.hold = Some(HoldTally::new(latest, self.rate, &split));
        let from = first.saturating_sub((STEP_REACH_S * rate) as u64);
        self.vouched = Some(self.vouched.map_or(from, |v| v.min(from)));
        self.step_hold = Some(latest + (STEP_HOLD_S * rate) as u64);
        self.moves.stepped(latest);
        self.stepped = true;
        self.second = None;
        self.watch = StepWatch::default();
        self.clear_run = 0;
        self.fast_run = 0;
    }

    /// Stamps are set aside after they jumped (or place the capture before this rig's
    /// stream): the servo coasts, and places nothing that is used.
    pub(crate) fn held(&self) -> bool {
        self.step_hold.is_some() || self.before_held
    }

    fn clear_before(&mut self) {
        self.before_from = None;
        self.before_last = None;
        self.before_held = false;
        self.before_run_from = None;
    }

    /// Whether the rig's inputs should re-anchor now: the servo has placed outside the audio
    /// held for [`REANCHOR_S`], or the stamps have been set aside as before the stream for
    /// [`STEP_HOLD_S`], with the count path holding every block (never on a link stall),
    /// each wait doubled by every re-anchor since the servo last placed cleanly. The first
    /// never while the stamps are held for a step's ramp; the second outlasts that hold.
    pub(crate) fn wants_reanchor(&self, latest: u64) -> bool {
        let backoff = f64::from(1u32 << self.reanchors.min(16));
        let long = |from: Option<u64>, base: f64| {
            from.is_some_and(|f| {
                latest.saturating_sub(f) as f64
                    >= (base * backoff).min(REANCHOR_MAX_S) * f64::from(self.rate)
            })
        };
        self.started
            && ((self.step_hold.is_none()
                && self.engaged
                && self.acquired_since_reset
                && long(self.reanchor_from, REANCHOR_S))
                || long(self.before_run_from, STEP_HOLD_S))
    }

    /// Whether the cross-rate windows hold a step of system time; once.
    pub(crate) fn take_windows_stale(&mut self) -> bool {
        std::mem::take(&mut self.windows_stale)
    }

    /// The servo placed an input of the block being placed outside the input it holds;
    /// `ring_held`: the count path's ring held the whole block.
    pub(crate) fn faulted(&mut self, ring_held: bool) {
        self.fault_now = true;
        self.starved_now |= !ring_held;
    }

    /// The block from this rig's index `at` is placed: whether an input faulted in it.
    pub(crate) fn placed(&mut self, at: u64) {
        let starved = std::mem::take(&mut self.starved_now);
        // A stall on the link is no reason to move the map: a run starts over.
        if self.before_held && !starved {
            self.before_run_from.get_or_insert(at);
        } else {
            self.before_run_from = None;
        }
        if std::mem::take(&mut self.fault_now) {
            self.unplaced_from.get_or_insert(at);
            self.clean_from = None;
            if starved {
                self.reanchor_from = None;
            } else {
                self.reanchor_from.get_or_insert(at);
            }
        } else {
            self.unplaced_from = None;
            self.reanchor_from = None;
            if self.engaged && !self.held() {
                let from = *self.clean_from.get_or_insert(at);
                if at.saturating_sub(from) as f64 >= REANCHOR_REFILL_S * f64::from(self.rate) {
                    self.reanchors = 0;
                }
            } else {
                self.clean_from = None;
            }
        }
    }

    /// A block taken by count while the stamps are set aside; `ring_held`: the count path's
    /// ring held the whole of it.
    pub(crate) fn counted_held(&mut self, ring_held: bool) {
        self.starved_now |= !ring_held;
    }

    /// A rate step is outside the servo's model: the relation's own windows tell it, each
    /// counting once it started after the servo's last full reset. True when it reset.
    fn reacquire(&mut self, rate_ppm: f64, windows: &CrossWindows, latest: u64) -> bool {
        let (rate, reset) = (u128::from(self.rate), self.full_reset_at);
        let from = |ns: u64| (u128::from(ns) * rate / 1_000_000_000) as u64;
        let Some(t) = windows.told(rate_ppm, &self.spread, |ns| from(ns) >= reset) else {
            return false;
        };
        tracing::info!(
            "{}: clock servo re-acquires: {rate_ppm:+.2} ppm against {:+.2} ppm over the last {:.0} s, beyond ±{:.1} ppm ({}){}",
            self.who,
            t.ppm,
            t.span_s,
            t.bound,
            t.spread.text(None),
            if self.engaged {
                ", its inputs taken by count until it has"
            } else {
                ""
            }
        );
        self.full_reset(latest);
        self.reacquired += 1;
        self.vouched = Some(from(t.first_ns));
        #[cfg(test)]
        {
            self.told_span_s = Some(t.span_s);
        }
        true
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

    /// `windows`: the relation's cross-rate windows, which bound the servo's lag.
    pub(crate) fn report(&self, latest: u64, windows: &CrossWindows) -> TrackReport {
        let rate = f64::from(self.rate);
        let secs = |from: u64| latest.saturating_sub(from) as f64 / rate;
        let (rate_n, reset) = (u128::from(self.rate), self.full_reset_at);
        let counts = |ns: u64| (u128::from(ns) * rate_n / 1_000_000_000) as u64 >= reset;
        let servo = self.servo.as_ref().filter(|_| self.started).map(|s| {
            let status = s.status(media_of_index(latest, self.rate));
            let acquired = status.rate_ppm.filter(|_| status.mode != Mode::Acquiring);
            // While a step holds, the windows span the jump the stamps were set aside for.
            let windows_sound = self.step_hold.is_none();
            ServoReport {
                status,
                step_bound_s: self.spread.step_bound_s().filter(|_| acquired.is_some()),
                lag_s: acquired.filter(|_| windows_sound).and_then(|ppm| {
                    let off = self.spread.off_s();
                    let lag = windows.lag_s(ppm, counts);
                    lag.into_iter().chain(off).reduce(f64::max)
                }),
                engaged: self.engaged,
                last_reset: (self.last_reset.0, secs(self.last_reset.1)),
                since_stamp_s: self.last_stamp_at.map(secs),
                since_full_s: secs(self.full_reset_at),
                reacquired: self.reacquired,
                unvouched_s: secs(self.vouched.unwrap_or(self.full_reset_at)),
                stamps_from: self.stamps_from,
                stepped: self.stepped || self.before_held,
                unplaced_s: self.unplaced_from.map(secs),
            }
        });
        TrackReport {
            stream: self.stream,
            spread: self.spread.spread().wire(),
            servo,
            refused_s: self.refused_at.map(secs),
        }
    }
}

#[cfg(test)]
#[path = "track_tests.rs"]
pub(super) mod tests;
