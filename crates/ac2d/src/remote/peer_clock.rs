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
//! window ([`CrossBounds::widened`]); the joined feed's stay as above.

use std::time::Duration;

use ac2_core::stamp_spread::rate_bound_ppm;
use ac2_proto::model::{
    CantTellReason, ClockBasis, Clocks, NotLockedReason, PeerClock, PeerRelation, SampleClock,
    SystemClock,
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
/// The standing feed's slow window, s. A level change Δ tilts a fit by at most 1.5 Δ / span,
/// so over ten minutes even the widest swing measured (±144 µs) moves the rate by under
/// 0.4 ppm, and the bound widens by a tenth of what it does over a minute: a rate the minutes
/// cannot tell from a swing, ten minutes on one sign can.
pub(crate) const SLOW_S: f64 = 600.0;
/// Stream needed before the windows can say anything, and clean time to leave not locked.
const SETTLE: Duration = Duration::from_secs(60);

/// The bounds, ppm, the cross-rig rate over the short and the long window is judged by.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct CrossBounds {
    pub(crate) short_ppm: f64,
    pub(crate) long_ppm: f64,
    /// Over [`SLOW_S`], the standing feed's slow window.
    pub(crate) slow_ppm: f64,
    /// The spread that widened them; `None`: unwidened.
    pub(crate) spread: Option<WindowSpread>,
}

impl CrossBounds {
    /// [`SHORT_BOUND_PPM`] and [`BOUND_PPM`] as they stand: the joined feed's. Its relation's
    /// spread widens the clock servo's re-acquire bounds (`track_spread`), not this judge's.
    pub(crate) const FIXED: Self = Self {
        short_ppm: SHORT_BOUND_PPM,
        long_ppm: BOUND_PPM,
        slow_ppm: BOUND_PPM,
        spread: None,
    };

    /// Widened by what a level change the marks' spread covers can put on each window's fit.
    pub(crate) fn widened(spread: WindowSpread) -> Self {
        Self {
            short_ppm: rate_bound_ppm(SHORT_BOUND_PPM, spread.short_s, SHORT_S),
            long_ppm: rate_bound_ppm(BOUND_PPM, spread.long_s, LONG_S),
            slow_ppm: rate_bound_ppm(BOUND_PPM, spread.slow_s, SLOW_S),
            spread: Some(spread),
        }
    }

    /// For the log: the bounds and what widened them.
    pub(crate) fn text(self) -> String {
        let bounds = format!(
            "bounds ±{:.2} ppm over {SHORT_S:.0} s, ±{:.2} ppm over {LONG_S:.0} s, ±{:.2} ppm \
             over {SLOW_S:.0} s",
            self.short_ppm, self.long_ppm, self.slow_ppm
        );
        match self.spread {
            Some(s) => format!("{bounds} ({})", s.text()),
            None => bounds,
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
    /// The cross-rig rate over the standing feed's slow window once it spans [`SLOW_S`]:
    /// (ppm, span s); `None` elsewhere.
    pub(crate) slow: Option<(f64, f64)>,
    /// What each window is judged by.
    pub(crate) bounds: CrossBounds,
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

fn system_reason(rig: RigId, c: &Clocks) -> Option<CantTellReason> {
    match c.system {
        SystemClock::Synced { .. } => None,
        SystemClock::Unsynced { .. } => Some(CantTellReason::SystemClockUnsynced { rig }),
        SystemClock::NotStated => Some(CantTellReason::SystemClockNotStated { rig }),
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
    for (rig, c) in [(e.ours.0, e.ours.1), (e.theirs.0, theirs)] {
        if let Some(r) = system_reason(rig, c) {
            return cant(r);
        }
    }
    let mut lines = Vec::new();
    for (rig, c) in [(e.ours.0, e.ours.1), (e.theirs.0, theirs)] {
        match own_line(rig, c) {
            Ok(l) => lines.push((rig, l)),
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
    for &(rig, l) in &lines {
        if let Some(ppm) = l
            && ppm.abs() > BOUND_PPM
        {
            return PeerRelation::NotLocked {
                reason: NotLockedReason::OwnClock { rig, ppm },
            };
        }
    }
    let b = e.bounds;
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
    // Judged by its bound as widened, measured or not: the start value moves a ten-minute
    // fit's bound by a fraction of a ppm, and a swing cannot move the fit further than that.
    if let Some((ppm, _)) = e.slow
        && ppm.abs() > b.slow_ppm
    {
        return PeerRelation::NotLocked {
            reason: NotLockedReason::CrossRate {
                ppm,
                over: Seconds(SLOW_S),
            },
        };
    }
    if streaming < SETTLE || e.long.is_none() || lines.iter().any(|(_, l)| l.is_none()) {
        return PeerRelation::Measuring;
    }
    // The widened bounds let a rate within a swing's tilt pass; what tells such a rate is
    // the slow window, ten minutes of marks. Until it spans them (after the marks start or
    // a hole or a new run starts its windows again) a window beyond the unwidened rule is
    // not agreement: agreement takes the other rig's inputs by count, and a few minutes of
    // measuring cost less than a wrong one. The cost: a swing inside those first minutes
    // takes agreement away once, since the evidence that would excuse it does not exist yet.
    // Once the slow window is full its bound guards alone, the start value's (about 2.9 ppm)
    // until the spread is measured.
    let beyond_unwidened =
        |w: Option<(f64, f64)>, base: f64| w.is_some_and(|(p, _)| p.abs() > base);
    if b.spread.is_some()
        && e.slow.is_none()
        && (beyond_unwidened(e.short, SHORT_BOUND_PPM) || beyond_unwidened(e.long, BOUND_PPM))
    {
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
        let (ppm, span) = match e.long.or(e.short) {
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
mod tests {
    use super::*;
    use ac2_proto::model::DeviceClock;

    fn clocks(system: SystemClock, ppm: Option<f64>) -> Clocks {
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
        }
    }

    const SYNCED: SystemClock = SystemClock::Synced { maxerror_us: 100 };

    fn ev<'a>(a: &'a Clocks, b: &'a Clocks, long: Option<f64>, secs: u64) -> Evidence<'a> {
        Evidence {
            ours: (RigId(1), a),
            theirs: (RigId(2), Some(b)),
            capture_stamps: true,
            long: long.map(|p| (p, 60.0)),
            short: long.map(|p| (p, 40.0)),
            slow: None,
            bounds: CrossBounds::FIXED,
            streaming_for: Some(Duration::from_secs(secs)),
            disagree: None,
            agree_again: false,
            late: None,
            absent: CantTellReason::NoAudio,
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
    /// window spans its ten minutes a window beyond the unwidened rule is neither agreement
    /// nor apart, and beyond the widened bound it is apart at once.
    #[test]
    fn widened_bounds_judge_the_windows_and_agreement_waits_for_the_slow_window() {
        let (a, b) = (clocks(SYNCED, Some(0.0)), clocks(SYNCED, Some(0.0)));
        let bounds = CrossBounds::widened(WindowSpread {
            long_s: 60e-6,
            short_s: 50e-6,
            slow_s: 60e-6,
            measured: true,
        });
        assert!(bounds.long_ppm > BOUND_PPM && bounds.short_ppm > SHORT_BOUND_PPM);
        let judged = |long: f64, short: f64, slow: Option<f64>, bounds: CrossBounds| {
            let mut e = ev(&a, &b, None, 61);
            e.long = Some((long, 60.0));
            e.short = Some((short, 40.0));
            e.slow = slow.map(|p| (p, SLOW_S));
            e.bounds = bounds;
            judge(&e)
        };
        let over = |r: PeerRelation| match r {
            PeerRelation::NotLocked {
                reason: NotLockedReason::CrossRate { over, .. },
            } => over.0,
            other => panic!("{other:?}"),
        };
        let (l, s) = (bounds.long_ppm, bounds.short_ppm);
        let full = Some(0.5);
        assert_eq!(
            judged(l - 0.01, s - 0.01, full, bounds),
            PeerRelation::Agree
        );
        assert_eq!(over(judged(l + 0.01, s - 0.01, full, bounds)), LONG_S);
        assert_eq!(over(judged(l - 0.01, s + 0.01, full, bounds)), SHORT_S);
        let slow = bounds.slow_ppm;
        assert_eq!(over(judged(1.0, 1.0, Some(slow + 0.01), bounds)), SLOW_S);
        // Not yet ten minutes: within the rule agreement, beyond it measuring, beyond the
        // widened bound apart.
        assert_eq!(judged(1.9, 2.9, None, bounds), PeerRelation::Agree);
        assert_eq!(judged(2.5, 1.0, None, bounds), PeerRelation::Measuring);
        assert_eq!(judged(1.0, 3.5, None, bounds), PeerRelation::Measuring);
        assert_eq!(over(judged(l + 0.01, 1.0, None, bounds)), LONG_S);
        // An unmeasured spread widens by the start value; with the window full its slow bound
        // guards alone.
        let unmeasured = CrossBounds::widened(WindowSpread::unmeasured());
        assert!(unmeasured.long_ppm > l && unmeasured.slow_ppm > slow);
        assert_eq!(judged(2.5, 1.0, None, unmeasured), PeerRelation::Measuring);
        assert_eq!(judged(2.5, 1.0, full, unmeasured), PeerRelation::Agree);
        assert_eq!(
            over(judged(
                1.0,
                1.0,
                Some(unmeasured.slow_ppm + 0.01),
                unmeasured
            )),
            SLOW_S
        );
        // The joined feed's fixed bounds have no slow window and no such wait.
        assert_eq!(
            judged(1.9, 2.9, None, CrossBounds::FIXED),
            PeerRelation::Agree
        );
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

    #[test]
    fn unsynced_or_unstated_system_clocks_cannot_tell() {
        let a = clocks(SystemClock::Unsynced { maxerror_us: 1 }, Some(0.0));
        let b = clocks(SystemClock::NotStated, Some(0.0));
        assert_eq!(
            judge(&ev(&a, &clocks(SYNCED, None), Some(0.0), 61)),
            PeerRelation::CantTell {
                reason: CantTellReason::SystemClockUnsynced { rig: RigId(1) }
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
