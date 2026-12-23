//! The relation between this rig's clocks and a remote rig's (`docs/design/remote-inputs.md`
//! §3.1), from what both rigs state and the cross-rig rate the joined feed measures.
//!
//! Stamps resolve about 2 ppm a minute (0.34–0.40 ppm sd per 60 s window measured), so ±2
//! ppm over a minute is 5σ of that noise; ±3 ppm over 40 s catches a fallback to a free
//! crystal within 40 s without tripping on a locked pair's short windows. A relation that
//! went *not locked* holds until a minute clean, so a rate wandering about the bound reads
//! as the problem it is rather than flickering.
//!
//! The standing feed's marks carry both hosts' wake latency, which on some hosts changes
//! level for tens of seconds about hourly; a level change inside a window tilts its fit. Its
//! bounds widen by what a level change within the marks' measured spread can put on each
//! window ([`Feed::bounds`]); the joined feed's stay as above. What the widening excuses its
//! slow window tells, by the rule as it stands (see [`SLOW_S`]).

use std::time::Duration;

use ac2_core::stamp_spread::rate_bound_ppm;
use ac2_proto::model::{
    CantTellReason, ClockBasis, Clocks, NotLockedReason, PeerClock, PeerRelation, SampleClock,
    StampSpread, TimeCorrection,
};
use ac2_proto::units::{RigId, Seconds, WallNs};

use super::standing_spread::WindowSpread;
use super::track::TrackReport;
use super::tracked::{tracked_relation, tracking_of};

/// Each rig's own clock line and the cross-rig rate over a minute.
pub(crate) const BOUND_PPM: f64 = 2.0;
/// The cross-rig rate over the short window.
pub(crate) const SHORT_BOUND_PPM: f64 = 3.0;
pub(crate) const LONG_S: f64 = 60.0;
pub(crate) const SHORT_S: f64 = 40.0;
/// The standing feed's slow window, s, judged by [`BOUND_PPM`] unwidened. A level change Δ
/// moves a least-squares fit by at most 1.5 Δ / span: over ten minutes 0.36 ppm for 144 µs,
/// the widest swing measured, far inside the margin a locked pair has to the rule. So the
/// ten-minute fit needs no excuse, and a rate the minutes cannot tell from a swing, it can.
/// Widened, it would let a pair past the rule by what the start value widens it agree until
/// the spread is measured, and one swing would let it agree for as long as the spread
/// remembers the swing.
pub(crate) const SLOW_S: f64 = 600.0;
/// Stream needed before the windows can say anything, and clean time to leave not locked.
const SETTLE: Duration = Duration::from_secs(60);

/// The bounds, ppm, the cross-rig rate over the short and the long window is judged by.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct CrossBounds {
    pub(crate) short_ppm: f64,
    pub(crate) long_ppm: f64,
}

/// [`SHORT_BOUND_PPM`] and [`BOUND_PPM`] as they stand.
const RULE: CrossBounds = CrossBounds {
    short_ppm: SHORT_BOUND_PPM,
    long_ppm: BOUND_PPM,
};

/// The feed the evidence comes from, with what its windows are judged by.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Feed {
    /// The joined feed: by the rule as it stands. Its relation's spread widens the clock
    /// servo's re-acquire bounds (`track_spread`), not this judge's.
    Joined,
    /// The standing feed: its marks' spread, and its slow window's figure (ppm, span s) once
    /// the window spans [`SLOW_S`] wholly after anything the judge could not tell from and
    /// marks feed it now; `full`: the window itself spans that, whether or not marks feed it
    /// this second.
    Standing {
        spread: WindowSpread,
        slow: Option<(f64, f64)>,
        full: bool,
    },
}

impl Feed {
    /// The short and long windows' bounds: the standing feed's widened by what a level change
    /// the marks' spread covers can put on each window's fit.
    pub(crate) fn bounds(self) -> CrossBounds {
        match self {
            Self::Joined => RULE,
            Self::Standing { spread, .. } => CrossBounds {
                short_ppm: rate_bound_ppm(SHORT_BOUND_PPM, spread.short_s, SHORT_S),
                long_ppm: rate_bound_ppm(BOUND_PPM, spread.long_s, LONG_S),
            },
        }
    }

    /// Whether the slow window counts: it spans its whole length wholly after anything the
    /// judge could not tell from, though marks may not feed it this second.
    pub(crate) fn slow_counts(self) -> bool {
        matches!(self, Self::Standing { full: true, .. })
    }

    /// The slow window's figure, when it counts.
    pub(crate) fn slow(self) -> Option<(f64, f64)> {
        match self {
            Self::Joined => None,
            Self::Standing { slow, .. } => slow,
        }
    }

    /// The standing feed before its slow window counts: what the widening excuses nothing
    /// can tell yet, so the windows and the minutes are judged by the rule as it stands.
    pub(crate) fn strict(self) -> bool {
        matches!(self, Self::Standing { slow: None, .. })
    }

    /// The bound a minute closing now is judged by, ppm: the long window's, widened only
    /// once the slow window can tell what the widening lets through.
    pub(crate) fn minute_ppm(self) -> f64 {
        if self.strict() {
            BOUND_PPM
        } else {
            self.bounds().long_ppm
        }
    }

    /// The slow window's figure withheld until its whole span lies after `stopped`, the
    /// last report the judge could not tell from (`now`, `stopped`: time since the daemon's
    /// start): a system clock that may have moved then moves the marks across the span,
    /// which the fit would read as a rate.
    pub(crate) fn after(self, stopped: Option<Duration>, now: Duration) -> Self {
        match self {
            Self::Standing { spread, .. }
                if stopped.is_some_and(|t| now.saturating_sub(t).as_secs_f64() < SLOW_S) =>
            {
                Self::Standing {
                    spread,
                    slow: None,
                    full: false,
                }
            }
            other => other,
        }
    }

    /// For the log: the bounds and what widened them.
    pub(crate) fn text(self) -> String {
        let b = self.bounds();
        let bounds = format!(
            "bounds ±{:.2} ppm over {SHORT_S:.0} s, ±{:.2} ppm over {LONG_S:.0} s",
            b.short_ppm, b.long_ppm
        );
        match self {
            Self::Joined => bounds,
            Self::Standing { spread, slow, .. } => {
                let slow = match slow {
                    Some(_) => format!("±{BOUND_PPM:.2} ppm over {SLOW_S:.0} s"),
                    None => format!(
                        "the slow window not yet spanning {SLOW_S:.0} s, so the rule as it \
                         stands for agreement and the minutes"
                    ),
                };
                format!("{bounds} ({}), {slow}", spread.text())
            }
        }
    }
}

/// What the relation is judged from.
pub(crate) struct Evidence<'a> {
    pub(crate) ours: (RigId, &'a Clocks),
    pub(crate) theirs: (RigId, Option<&'a Clocks>),
    /// The source stamps capture times.
    pub(crate) capture_stamps: bool,
    /// The cross-rig rate over the long and the short window: (ppm, span s).
    pub(crate) long: Option<(f64, f64)>,
    pub(crate) short: Option<(f64, f64)>,
    /// Which feed, and what its windows are judged by.
    pub(crate) feed: Feed,
    /// Audio has streamed this long since it started or re-anchored.
    pub(crate) streaming_for: Option<Duration>,
    /// The system-time anchor fell outside the link offset: the clocks disagree by this, s.
    pub(crate) disagree: Option<f64>,
    /// The clocks agree again, the inputs still placed on arrival from when they did not.
    pub(crate) agree_again: bool,
    /// Marks arrive later than the link offset allows by this, s: transit, or the other
    /// rig's system clock behind; the age alone cannot tell which.
    pub(crate) late: Option<f64>,
    /// Why there is no feed when there is none: no audio for the joined feed; for the
    /// standing feed what stopped its marks.
    pub(crate) absent: CantTellReason,
    /// The two streams' nominal rates differ: (theirs, ours).
    pub(crate) other_rate: Option<(u32, u32)>,
    /// The joined feed's clock servo for the rig; `None` outside the joined feed.
    pub(crate) track: Option<&'a TrackReport>,
    /// `Track` was sent for the rig's current stream.
    pub(crate) sent: bool,
    /// The operator states the rig's interface runs on this rig's sample clock
    /// ([`RigPeer::shared_clock`](ac2_proto::model::RigPeer::shared_clock)).
    pub(crate) stated: bool,
}

/// The relation as it stands, with what it needs to hold *not locked*.
#[derive(Debug, Clone)]
pub(crate) struct PeerClockWatch {
    /// The relation published: `held` through the clock servo (`tracked_relation`).
    pub(crate) clock: PeerClock,
    /// The relation the evidence shows, held not locked until a minute clean.
    pub(crate) held: PeerRelation,
    /// Since when the evidence has been clean while held not locked.
    clean_since: Option<Duration>,
}

impl Default for PeerClockWatch {
    fn default() -> Self {
        Self::absent(CantTellReason::NoAudio)
    }
}

impl PeerClockWatch {
    /// A watch with no evidence yet, for `reason`.
    pub(crate) fn absent(reason: CantTellReason) -> Self {
        Self {
            clock: PeerClock {
                relation: PeerRelation::CantTell { reason },
                ppm: None,
                span: None,
                last_change: None,
                tracking: None,
            },
            held: PeerRelation::CantTell { reason },
            clean_since: None,
        }
    }
}

/// Why `rig`'s system time cannot carry a rate between rigs, by the one judgement of the
/// kernel's report (`SystemClock::correction`). Each change of that judgement resets the
/// phase in the joiner and is a spell the standing judge cannot tell from: the plain rule
/// holds for a slow window after it.
fn system_reason(rig: RigId, c: &Clocks) -> Option<CantTellReason> {
    if let Some(why) = c.system.not_corrected_why() {
        return Some(CantTellReason::SystemClockUnsynced { rig, why });
    }
    match c.system.correction() {
        TimeCorrection::NotStated => Some(CantTellReason::SystemClockNotStated { rig }),
        TimeCorrection::Corrected | TimeCorrection::NotCorrected => None,
    }
}

/// A rig's sample clock against its system clock, ppm; `Err` when it is measured against
/// the computer's own crystal instead; `Ok(None)` while measuring.
pub(crate) fn own_line(rig: RigId, c: &Clocks) -> Result<Option<f64>, CantTellReason> {
    match c.capture.as_ref().map(|d| d.rate) {
        Some(SampleClock::Measured {
            ppm,
            against: ClockBasis::SystemClock,
            ..
        }) => Ok(Some(ppm)),
        Some(SampleClock::Measured {
            against: ClockBasis::HostCrystal,
            ..
        }) => Err(CantTellReason::NotAgainstSystemClock { rig }),
        _ => Ok(None),
    }
}

/// The bound a rig's own line is judged by, ppm: [`BOUND_PPM`], widened by what that rig's
/// own capture stamps can put on a minute's fit while they stay on their line as its stamp
/// watch reads them. The stamps are taken at an interrupt whose latency swings with the
/// host's load; a level change the watch does not tell as a move (within its spread's step
/// margin) tilts the fit by up to 1.5 times its size over the span, some 2 ppm for 80 µs
/// over a minute, with the sample clock where it was. A rig with no watched stream, or one
/// whose watch has not measured its spread yet, is judged by the rule as it stands: the
/// value the watch takes meanwhile is a guess wide enough to pass a free-running crystal
/// (11.4 ppm), and a source on its own clock is to be told at once, not a minute later by
/// the cross rate.
///
/// No tight check on a rig whose stamps scatter widely: at the spread's ceiling (300 µs) the
/// bound is 20.75 ppm. What two rigs' sample clocks differ by is told by the cross-rate
/// windows, which this does not widen.
pub(crate) fn own_bound_ppm(c: &Clocks) -> f64 {
    let spread = c.stamp_watch.and_then(|w| match w.spread {
        StampSpread::NotMeasured { .. } => None,
        StampSpread::Measured { spread } => Some(spread.0),
        StampSpread::AtCeiling { held, .. } => Some(held.0),
    });
    spread.map_or(BOUND_PPM, |s| rate_bound_ppm(BOUND_PPM, s, LONG_S))
}

/// The relation the evidence alone shows, before any hold.
pub(crate) fn judge(e: &Evidence<'_>) -> PeerRelation {
    let cant = |reason| PeerRelation::CantTell { reason };
    let Some(theirs) = e.theirs.1 else {
        return cant(e.absent);
    };
    if let Some((theirs, ours)) = e.other_rate {
        return PeerRelation::NotLocked {
            reason: NotLockedReason::OtherRate {
                theirs_hz: theirs,
                ours_hz: ours,
            },
        };
    }
    let Some(streaming) = e.streaming_for else {
        return cant(e.absent);
    };
    // One word clock runs both interfaces: every figure below measures how two clocks
    // differ, and two of one clock differ only by the noise of the stamps and system clocks
    // read through, so none of them can tell anything true of the pair. What stays is what
    // is no measurement: another nominal rate (above) and nothing to join (above).
    if e.stated {
        return PeerRelation::SharedClock;
    }
    for (rig, c) in [(e.ours.0, e.ours.1), (e.theirs.0, theirs)] {
        if let Some(r) = system_reason(rig, c) {
            return cant(r);
        }
    }
    let mut lines = Vec::new();
    for (rig, c) in [(e.ours.0, e.ours.1), (e.theirs.0, theirs)] {
        match own_line(rig, c) {
            Ok(l) => lines.push((rig, l, own_bound_ppm(c))),
            Err(r) => return cant(r),
        }
    }
    if !e.capture_stamps {
        return cant(CantTellReason::NoCaptureStamps);
    }
    if let Some(by) = e.disagree {
        return cant(CantTellReason::ClocksDisagree { by: Seconds(by) });
    }
    if e.agree_again {
        return cant(CantTellReason::ClocksAgreeAgain);
    }
    if let Some(by) = e.late {
        return cant(CantTellReason::MarksLate { by: Seconds(by) });
    }
    for &(rig, l, bound) in &lines {
        if let Some(ppm) = l
            && ppm.abs() > bound
        {
            return PeerRelation::NotLocked {
                reason: NotLockedReason::OwnClock { rig, ppm },
            };
        }
    }
    let b = e.feed.bounds();
    if let Some((ppm, _)) = e.short
        && ppm.abs() > b.short_ppm
    {
        return PeerRelation::NotLocked {
            reason: NotLockedReason::CrossRate {
                ppm,
                over: Seconds(SHORT_S),
            },
        };
    }
    if let Some((ppm, _)) = e.long
        && ppm.abs() > b.long_ppm
    {
        return PeerRelation::NotLocked {
            reason: NotLockedReason::CrossRate {
                ppm,
                over: Seconds(LONG_S),
            },
        };
    }
    if let Some((ppm, _)) = e.feed.slow()
        && ppm.abs() > BOUND_PPM
    {
        return PeerRelation::NotLocked {
            reason: NotLockedReason::CrossRate {
                ppm,
                over: Seconds(SLOW_S),
            },
        };
    }
    if streaming < SETTLE || e.long.is_none() || lines.iter().any(|(_, l, _)| l.is_none()) {
        return PeerRelation::Measuring;
    }
    // The widened bounds let a rate within a swing's tilt pass; what tells such a rate is
    // the slow window, ten minutes of marks. Until it counts (after the marks start, a new
    // run or a hole starts its windows again, or the judge could not tell) a window beyond
    // the rule as it stands is not agreement: agreement takes the other rig's inputs by
    // count, and a few minutes of measuring cost less than a wrong one. The cost: a swing
    // inside those first minutes takes agreement away once, since the evidence that would
    // excuse it does not exist yet.
    let beyond = |w: Option<(f64, f64)>, base: f64| w.is_some_and(|(p, _)| p.abs() > base);
    if e.feed.strict() && (beyond(e.short, SHORT_BOUND_PPM) || beyond(e.long, BOUND_PPM)) {
        return PeerRelation::Measuring;
    }
    PeerRelation::Agree
}

pub(crate) fn same_kind(a: &PeerRelation, b: &PeerRelation) -> bool {
    std::mem::discriminant(a) == std::mem::discriminant(b)
        && match (a, b) {
            (PeerRelation::CantTell { reason: x }, PeerRelation::CantTell { reason: y }) => {
                std::mem::discriminant(x) == std::mem::discriminant(y)
            }
            _ => true,
        }
}

impl PeerClockWatch {
    /// Judges the evidence at `now` (time since the daemon's start, for the hold) and wall
    /// time `wall`; whether the relation changed.
    #[cfg(test)]
    pub(crate) fn update(&mut self, e: &Evidence<'_>, now: Duration, wall: WallNs) -> bool {
        self.hold(e, now);
        self.publish(e, wall)
    }

    /// Judges the evidence at `now` (time since the daemon's start) into [`Self::held`].
    pub(crate) fn hold(&mut self, e: &Evidence<'_>, now: Duration) -> PeerRelation {
        let judged = judge(e);
        // Another nominal rate is a fact of the two streams, not of a wandering rate: it
        // holds exactly as long as it is so.
        let held = matches!(
            self.held,
            PeerRelation::NotLocked { reason } if !matches!(reason, NotLockedReason::OtherRate { .. })
        );
        self.held = match (&judged, held) {
            // Held not locked until a minute of clean evidence; measuring is clean too, as it
            // only says the windows are short.
            (PeerRelation::Agree | PeerRelation::Measuring, true) => {
                let since = *self.clean_since.get_or_insert(now);
                if now.saturating_sub(since) >= SETTLE {
                    self.clean_since = None;
                    judged
                } else {
                    self.held
                }
            }
            _ => {
                self.clean_since = None;
                judged
            }
        };
        self.held
    }

    /// Publishes [`Self::held`] through the clock servo at wall time `wall`; whether the
    /// published clock changed. `last_change` follows the published relation: the one the
    /// operator sees.
    pub(crate) fn publish(&mut self, e: &Evidence<'_>, wall: WallNs) -> bool {
        let relation = tracked_relation(self.held, e.sent, e.track, e.theirs.0);
        // The operator's statement needs no corrected system clocks, the figure does: it is
        // read through both, and one that runs free puts its own rate there.
        let counts = !e.stated
            || [(e.ours.0, Some(e.ours.1)), e.theirs]
                .iter()
                .all(|(rig, c)| c.is_some_and(|c| system_reason(*rig, c).is_none()));
        let (ppm, span) = match e.long.or(e.short).filter(|_| counts) {
            Some((p, s)) => (Some(p), Some(Seconds(s))),
            None => (None, None),
        };
        let changed = !same_kind(&relation, &self.clock.relation);
        let before = self.clock.clone();
        self.clock = PeerClock {
            relation,
            ppm,
            span,
            last_change: if changed {
                Some(wall)
            } else {
                self.clock.last_change
            },
            tracking: tracking_of(e.sent, e.track),
        };
        before != self.clock
    }
}

#[cfg(test)]
#[path = "peer_clock_stated_tests.rs"]
mod stated_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use ac2_proto::model::{DeviceClock, SystemClock};

    pub(super) fn clocks(system: SystemClock, ppm: Option<f64>) -> Clocks {
        Clocks {
            system,
            rtc: ac2_proto::model::RtcState::NotRead,
            capture: Some(DeviceClock {
                device: ac2_proto::model::DeviceId("fake".into()),
                rate: ppm.map_or(SampleClock::Measuring, |ppm| SampleClock::Measured {
                    ppm,
                    span: Seconds(60.0),
                    against: ClockBasis::SystemClock,
                }),
            }),
            stamp_map: None,
            stamp_watch: None,
        }
    }

    pub(super) const SYNCED: SystemClock = SystemClock::Synced { maxerror_us: 100 };

    pub(super) fn ev<'a>(
        a: &'a Clocks,
        b: &'a Clocks,
        long: Option<f64>,
        secs: u64,
    ) -> Evidence<'a> {
        Evidence {
            ours: (RigId(1), a),
            theirs: (RigId(2), Some(b)),
            capture_stamps: true,
            long: long.map(|p| (p, 60.0)),
            short: long.map(|p| (p, 40.0)),
            feed: Feed::Joined,
            streaming_for: Some(Duration::from_secs(secs)),
            disagree: None,
            agree_again: false,
            late: None,
            absent: CantTellReason::NoAudio,
            stated: false,
            other_rate: None,
            track: None,
            sent: false,
        }
    }

    #[test]
    fn locked_rigs_agree_after_a_minute_and_measure_before() {
        let (a, b) = (clocks(SYNCED, Some(0.1)), clocks(SYNCED, Some(-0.2)));
        assert_eq!(judge(&ev(&a, &b, None, 10)), PeerRelation::Measuring);
        assert_eq!(judge(&ev(&a, &b, Some(0.3), 61)), PeerRelation::Agree);
    }

    /// Inputs still on arrival from when the clocks disagreed: whatever the rates say, the
    /// relation vouches for nothing until they re-anchor.
    #[test]
    fn clocks_that_agree_again_over_inputs_on_arrival_cant_tell() {
        let (a, b) = (clocks(SYNCED, Some(0.1)), clocks(SYNCED, Some(-0.2)));
        let mut e = ev(&a, &b, Some(0.3), 61);
        e.agree_again = true;
        assert_eq!(
            judge(&e),
            PeerRelation::CantTell {
                reason: CantTellReason::ClocksAgreeAgain
            }
        );
    }

    #[test]
    fn a_cross_rate_beyond_the_bounds_is_not_locked() {
        let (a, b) = (clocks(SYNCED, Some(0.1)), clocks(SYNCED, Some(0.0)));
        let r = judge(&ev(&a, &b, Some(5.0), 61));
        assert!(matches!(
            r,
            PeerRelation::NotLocked {
                reason: NotLockedReason::CrossRate { .. }
            }
        ));
        // A short window beyond 3 ppm trips before the minute is up.
        assert!(matches!(
            judge(&ev(&a, &b, Some(3.5), 41)),
            PeerRelation::NotLocked { .. }
        ));
    }

    /// The standing windows are judged by bounds widened by the marks' spread; until the slow
    /// window counts a window beyond the rule as it stands is neither agreement nor apart,
    /// and beyond the widened bound it is apart at once; the slow window by the rule.
    #[test]
    fn widened_bounds_judge_the_windows_and_agreement_waits_for_the_slow_window() {
        let (a, b) = (clocks(SYNCED, Some(0.0)), clocks(SYNCED, Some(0.0)));
        let spread = WindowSpread {
            long_s: 60e-6,
            short_s: 50e-6,
            measured: true,
            marks: ac2_proto::model::StampSpread::Measured {
                spread: Seconds(60e-6),
            },
        };
        let feed = |slow: Option<f64>| Feed::Standing {
            spread,
            slow: slow.map(|p| (p, SLOW_S)),
            full: slow.is_some(),
        };
        let bounds = feed(None).bounds();
        assert!(bounds.long_ppm > BOUND_PPM && bounds.short_ppm > SHORT_BOUND_PPM);
        let judged = |long: f64, short: f64, feed: Feed| {
            let mut e = ev(&a, &b, None, 61);
            e.long = Some((long, 60.0));
            e.short = Some((short, 40.0));
            e.feed = feed;
            judge(&e)
        };
        let over = |r: PeerRelation| match r {
            PeerRelation::NotLocked {
                reason: NotLockedReason::CrossRate { over, .. },
            } => over.0,
            other => panic!("{other:?}"),
        };
        let (l, s) = (bounds.long_ppm, bounds.short_ppm);
        let full = feed(Some(0.5));
        assert_eq!(judged(l - 0.01, s - 0.01, full), PeerRelation::Agree);
        assert_eq!(over(judged(l + 0.01, s - 0.01, full)), LONG_S);
        assert_eq!(over(judged(l - 0.01, s + 0.01, full)), SHORT_S);
        assert_eq!(over(judged(1.0, 1.0, feed(Some(2.01)))), SLOW_S);
        assert_eq!(judged(1.0, 1.0, feed(Some(-1.99))), PeerRelation::Agree);
        assert_eq!(full.minute_ppm(), l);
        // The slow window not counting yet: within the rule agreement, beyond it measuring,
        // beyond the widened bound apart; minutes by the rule.
        assert_eq!(judged(1.9, 2.9, feed(None)), PeerRelation::Agree);
        assert_eq!(judged(2.5, 1.0, feed(None)), PeerRelation::Measuring);
        assert_eq!(judged(1.0, 3.5, feed(None)), PeerRelation::Measuring);
        assert_eq!(over(judged(l + 0.01, 1.0, feed(None))), LONG_S);
        assert_eq!(feed(None).minute_ppm(), BOUND_PPM);
        // A spell the judge could not tell from withholds the slow figure for its span.
        let at = Duration::from_secs(1000);
        let since = |s: u64| full.after(Some(at), at + Duration::from_secs(s));
        assert!(since(599).strict() && !since(600).strict());
        // The joined feed: the rule, no slow window and no wait.
        assert_eq!(judged(1.9, 2.9, Feed::Joined), PeerRelation::Agree);
        assert_eq!(Feed::Joined.minute_ppm(), BOUND_PPM);
    }

    #[test]
    fn an_interface_off_its_own_host_is_not_locked() {
        let (a, b) = (clocks(SYNCED, Some(0.1)), clocks(SYNCED, Some(5.6)));
        assert_eq!(
            judge(&ev(&a, &b, Some(0.0), 61)),
            PeerRelation::NotLocked {
                reason: NotLockedReason::OwnClock {
                    rig: RigId(2),
                    ppm: 5.6
                }
            }
        );
    }

    /// A loaded host's stamps swing: 120 µs within a minute reads 2 ppm on its own line
    /// with its sample clock where it was. The rig's own watch states the scatter (60 µs
    /// here: the rule widens to 5.75 ppm), so the swing is no verdict on its clock; a line
    /// beyond the widened rule still is, and a rig with no watched stream or no measured
    /// spread is judged bare.
    #[test]
    fn an_own_line_within_what_its_stamps_scatter_is_no_verdict() {
        let watched = |ppm: f64| {
            let mut c = clocks(SYNCED, Some(ppm));
            c.stamp_watch = Some(ac2_proto::model::StampWatch {
                spread: StampSpread::Measured {
                    spread: Seconds(60e-6),
                },
                break_bound: Seconds(150e-6),
                state: ac2_proto::model::StampWatchState::Watching,
                moves: 0,
                last_move: None,
            });
            c
        };
        assert!((own_bound_ppm(&watched(0.0)) - 5.75).abs() < 1e-9);
        assert_eq!(own_bound_ppm(&clocks(SYNCED, Some(0.0))), BOUND_PPM);
        let mut young = watched(0.0);
        young.stamp_watch.as_mut().expect("watched").spread = StampSpread::NotMeasured {
            taken: Seconds(150e-6),
        };
        assert_eq!(own_bound_ppm(&young), BOUND_PPM);
        let a = clocks(SYNCED, Some(0.1));
        assert_eq!(
            judge(&ev(&a, &watched(2.46), Some(0.0), 61)),
            PeerRelation::Agree
        );
        assert_eq!(
            judge(&ev(&a, &watched(-8.7), Some(0.0), 61)),
            PeerRelation::NotLocked {
                reason: NotLockedReason::OwnClock {
                    rig: RigId(2),
                    ppm: -8.7
                }
            }
        );
    }

    #[test]
    fn unsynced_or_unstated_system_clocks_cannot_tell() {
        let a = clocks(SystemClock::Unsynced { maxerror_us: 1 }, Some(0.0));
        let b = clocks(SystemClock::NotStated, Some(0.0));
        assert_eq!(
            judge(&ev(&a, &clocks(SYNCED, None), Some(0.0), 61)),
            PeerRelation::CantTell {
                reason: CantTellReason::SystemClockUnsynced {
                    rig: RigId(1),
                    why: ac2_proto::model::NotCorrectedWhy::Unsynchronised,
                }
            }
        );
        assert_eq!(
            judge(&ev(&clocks(SYNCED, None), &b, Some(0.0), 61)),
            PeerRelation::CantTell {
                reason: CantTellReason::SystemClockNotStated { rig: RigId(2) }
            }
        );
    }

    #[test]
    fn not_locked_holds_until_a_minute_clean() {
        let (a, b) = (clocks(SYNCED, Some(0.0)), clocks(SYNCED, Some(0.0)));
        let mut w = PeerClockWatch::default();
        let t = |s: u64| Duration::from_secs(s);
        w.update(&ev(&a, &b, Some(5.0), 100), t(100), WallNs(1));
        assert!(matches!(w.clock.relation, PeerRelation::NotLocked { .. }));
        w.update(&ev(&a, &b, Some(0.0), 130), t(130), WallNs(2));
        assert!(matches!(w.clock.relation, PeerRelation::NotLocked { .. }));
        w.update(&ev(&a, &b, Some(0.0), 180), t(180), WallNs(3));
        assert!(matches!(w.clock.relation, PeerRelation::NotLocked { .. }));
        w.update(&ev(&a, &b, Some(0.0), 191), t(191), WallNs(4));
        assert_eq!(w.clock.relation, PeerRelation::Agree);
        assert_eq!(w.clock.last_change, Some(WallNs(4)));
    }
}
