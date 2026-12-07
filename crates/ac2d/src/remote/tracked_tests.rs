use ac2_resampler::servo::Status;

use super::*;

const B: RigId = RigId(2);
const A: RigId = RigId(1);

fn status(mode: Mode, rate_ppm: Option<f64>, sd: f64) -> Status {
    Status {
        mode,
        rate_ppm,
        rate_sd_ppm: rate_ppm.map(|_| sd),
        phase_sd_s: Some(14e-6),
        stamp_scatter_s: Some(29e-6),
        audio_sd_s: None,
        audio: false,
        audio_refused: 0,
        since_stamp_s: Some(0.5),
    }
}

/// An engaged servo tracking +7.3 ppm a minute and a half after its start.
fn engaged() -> ServoReport {
    ServoReport {
        status: status(Mode::Tracking, Some(7.3), 0.4),
        step_bound_s: Some(105e-6),
        lag_s: Some(3e-6),
        engaged: true,
        last_reset: (ResetKind::Full, 90.0),
        since_stamp_s: Some(0.5),
        since_full_s: 90.0,
        reacquired: 0,
        unvouched_s: 0.6,
        stamps_from: None,
        stepped: false,
        unplaced_s: None,
    }
}

fn report(servo: Option<ServoReport>) -> TrackReport {
    TrackReport {
        stream: 1,
        spread: super::START_SPREAD,
        servo,
        refused_s: None,
    }
}

const NOT_LOCKED: PeerRelation = PeerRelation::NotLocked {
    reason: NotLockedReason::OwnClock { rig: B, ppm: 7.3 },
};

fn shown(held: PeerRelation, sent: bool, servo: Option<ServoReport>) -> PeerRelation {
    tracked_relation(held, sent, Some(&report(servo)), B)
}

#[test]
fn the_relation_shown_is_the_first_row_that_matches() {
    let cant = PeerRelation::CantTell {
        reason: CantTellReason::NoCaptureStamps,
    };
    let other = PeerRelation::NotLocked {
        reason: NotLockedReason::OtherRate {
            theirs_hz: 96_000,
            ours_hz: 48_000,
        },
    };
    // Can't tell, or another nominal rate: held, whatever the servo.
    assert_eq!(shown(cant, true, Some(engaged())), cant);
    assert_eq!(shown(other, true, Some(engaged())), other);
    // Track not sent: held.
    assert_eq!(shown(NOT_LOCKED, false, Some(engaged())), NOT_LOCKED);
    assert_eq!(
        tracked_relation(PeerRelation::Agree, false, None, B),
        PeerRelation::Agree
    );

    // Engaged without a stamp for over a minute: whose stamps stopped.
    let mut s = engaged();
    s.since_stamp_s = Some(61.0);
    s.status.mode = Mode::Coasting;
    assert_eq!(
        shown(NOT_LOCKED, true, Some(s)),
        PeerRelation::CantTell {
            reason: CantTellReason::StampsStopped { rig: B }
        }
    );
    s.stamps_from = Some(A);
    assert_eq!(
        shown(NOT_LOCKED, true, Some(s)),
        PeerRelation::CantTell {
            reason: CantTellReason::StampsStopped { rig: A }
        }
    );
    // Coasting under a minute: still tracked.
    s.since_stamp_s = Some(59.0);
    assert_eq!(shown(NOT_LOCKED, true, Some(s)), PeerRelation::Tracked);

    // Engaged, re-acquiring the phase after a gap: tracked through it.
    let mut s = engaged();
    s.status = status(Mode::Acquiring, None, 0.0);
    s.last_reset = (ResetKind::Phase, 2.0);
    assert_eq!(shown(NOT_LOCKED, true, Some(s)), PeerRelation::Tracked);
    // ... but not for ever.
    s.last_reset = (ResetKind::Phase, 11.0);
    assert_eq!(
        shown(NOT_LOCKED, true, Some(s)),
        PeerRelation::CantTell {
            reason: CantTellReason::NotAcquired { rig: B }
        }
    );

    // Sent and not yet reported, acquiring, or deciding within a minute: measuring, in the
    // very publish that sends `Track`.
    assert_eq!(shown(NOT_LOCKED, true, None), PeerRelation::Measuring);
    assert_eq!(
        tracked_relation(NOT_LOCKED, true, None, B),
        PeerRelation::Measuring
    );
    let mut s = engaged();
    s.engaged = false;
    s.status = status(Mode::Acquiring, None, 0.0);
    s.last_reset = (ResetKind::Full, 20.0);
    s.since_full_s = 20.0;
    assert_eq!(shown(NOT_LOCKED, true, Some(s)), PeerRelation::Measuring);
    s.status = status(Mode::Tracking, Some(0.4), 0.9);
    assert_eq!(shown(NOT_LOCKED, true, Some(s)), PeerRelation::Measuring);
    // A phase reset of a deciding servo: its time still counts from the full reset.
    s.last_reset = (ResetKind::Phase, 1.0);
    s.since_full_s = 61.0;
    assert_eq!(shown(NOT_LOCKED, true, Some(s)), PeerRelation::Measuring);
    s.since_full_s = DECIDE_MAX_S;
    assert_eq!(shown(NOT_LOCKED, true, Some(s)), NOT_LOCKED);
    // A rate re-acquire of an engaged one reads measuring.
    let mut s = engaged();
    s.status = status(Mode::Acquiring, None, 0.0);
    s.last_reset = (ResetKind::Full, 5.0);
    s.since_full_s = 5.0;
    s.reacquired = 1;
    assert_eq!(shown(NOT_LOCKED, true, Some(s)), PeerRelation::Measuring);

    // A rate that may still engage (1 ppm, 3 sd reaching below the floor or a run not yet
    // long enough): measuring past the minute, up to the cap; one 3 sd inside the floor
    // is decided, and shows the held relation.
    let mut s = engaged();
    s.engaged = false;
    s.status = status(Mode::Tracking, Some(-1.0), 0.3);
    s.since_full_s = 200.0;
    assert_eq!(shown(NOT_LOCKED, true, Some(s)), PeerRelation::Measuring);
    s.status = status(Mode::Tracking, Some(0.2), 0.11);
    assert_eq!(shown(NOT_LOCKED, true, Some(s)), PeerRelation::Measuring);
    s.status = status(Mode::Tracking, Some(0.2), 0.09);
    assert_eq!(shown(NOT_LOCKED, true, Some(s)), NOT_LOCKED);
    s.status = status(Mode::Tracking, Some(-1.0), 0.3);
    s.since_full_s = DECIDE_MAX_S;
    assert_eq!(shown(NOT_LOCKED, true, Some(s)), NOT_LOCKED);

    // A `Track` the joiner refused: measuring for the minute a servo would have had, then
    // not acquired, never measuring for ever.
    let refused = |t: f64| TrackReport {
        stream: 1,
        spread: super::START_SPREAD,
        servo: None,
        refused_s: Some(t),
    };
    assert_eq!(
        tracked_relation(NOT_LOCKED, true, Some(&refused(5.0)), B),
        PeerRelation::Measuring
    );
    assert_eq!(
        tracked_relation(NOT_LOCKED, true, Some(&refused(DECIDE_S)), B),
        PeerRelation::CantTell {
            reason: CantTellReason::NotAcquired { rig: B }
        }
    );

    // Held agreement, not engaged: the agreement shows from the start, so an agreeing pair
    // is not stopped for a minute after a stream bump.
    assert_eq!(shown(PeerRelation::Agree, true, None), PeerRelation::Agree);
    let mut s = engaged();
    s.engaged = false;
    s.status = status(Mode::Acquiring, None, 0.0);
    s.since_full_s = 2.0;
    assert_eq!(
        shown(PeerRelation::Agree, true, Some(s)),
        PeerRelation::Agree
    );
    s.status = status(Mode::Tracking, Some(0.4), 0.9);
    assert_eq!(
        shown(PeerRelation::Agree, true, Some(s)),
        PeerRelation::Agree
    );
    s.status = status(Mode::Tracking, Some(7.1), 0.1);
    assert_eq!(
        shown(PeerRelation::Agree, true, Some(s)),
        PeerRelation::Agree
    );

    // Not engaged past the minute (sure the clocks agree): held.
    let mut s = engaged();
    s.engaged = false;
    s.status = status(Mode::Tracking, Some(0.1), 0.1);
    assert_eq!(shown(NOT_LOCKED, true, Some(s)), NOT_LOCKED);

    // Engaged, acquiring a minute after a full reset: not acquired.
    let mut s = engaged();
    s.status = status(Mode::Acquiring, None, 0.0);
    assert_eq!(
        shown(NOT_LOCKED, true, Some(s)),
        PeerRelation::CantTell {
            reason: CantTellReason::NotAcquired { rig: B }
        }
    );

    // Engaged past the resampler's range: held.
    let mut s = engaged();
    s.status = status(Mode::Saturated, Some(1250.0), 0.1);
    assert_eq!(shown(NOT_LOCKED, true, Some(s)), NOT_LOCKED);

    // Engaged and clamped within the range (a phase gap steered at the limit): its delay
    // slews, so can't tell.
    let mut s = engaged();
    s.status = status(Mode::Saturated, Some(7.3), 0.4);
    assert_eq!(
        shown(NOT_LOCKED, true, Some(s)),
        PeerRelation::CantTell {
            reason: CantTellReason::ServoSaturated { rig: B }
        }
    );

    // Stamps that jumped: can't tell until the hold ends, ahead of the coast that the
    // set-aside stamps leave.
    let mut s = engaged();
    s.stepped = true;
    s.status.mode = Mode::Coasting;
    s.since_stamp_s = Some(61.0);
    assert_eq!(
        shown(NOT_LOCKED, true, Some(s)),
        PeerRelation::CantTell {
            reason: CantTellReason::StampsStepped { rig: B }
        }
    );
    // Not engaged: held, as for any rig whose samples are untouched.
    s.engaged = false;
    s.status = status(Mode::Tracking, Some(0.1), 0.1);
    assert_eq!(shown(NOT_LOCKED, true, Some(s)), NOT_LOCKED);

    // Inputs taken by count while the servo places them: measuring through the grace (no
    // Tracked over counted audio), then can't tell.
    let mut s = engaged();
    s.unplaced_s = Some(PHASE_GRACE_S - 1.0);
    assert_eq!(shown(NOT_LOCKED, true, Some(s)), PeerRelation::Measuring);
    s.unplaced_s = Some(PHASE_GRACE_S + 1.0);
    assert_eq!(
        shown(NOT_LOCKED, true, Some(s)),
        PeerRelation::CantTell {
            reason: CantTellReason::NotPlaced { rig: B }
        }
    );

    // Engaged: tracked, even where held reads agree (an interface relocked).
    assert_eq!(
        shown(NOT_LOCKED, true, Some(engaged())),
        PeerRelation::Tracked
    );
    assert_eq!(
        shown(PeerRelation::Agree, true, Some(engaged())),
        PeerRelation::Tracked
    );
}

#[test]
fn the_wire_says_what_the_servo_does() {
    assert_eq!(tracking_of(false, Some(&report(Some(engaged())))), None);
    let mode = |s: Option<ServoReport>| tracking_of(true, Some(&report(s))).map(|t| t.mode);
    assert_eq!(mode(None), Some(TrackingMode::Acquiring));
    assert_eq!(
        mode(Some(engaged())),
        Some(TrackingMode::Tracking {
            rate_ppm: 7.3,
            // The larger of the model's figure and the measured scatter.
            phase_sd: Seconds(29e-6),
        })
    );
    // The coast shows the servo's count, which tripped it (from the mean stamp's time), not
    // the joiner's from the newest capture.
    let mut s = engaged();
    s.status.mode = Mode::Coasting;
    s.status.since_stamp_s = Some(12.5);
    s.since_stamp_s = Some(12.0);
    assert_eq!(
        mode(Some(s)),
        Some(TrackingMode::Coasting {
            rate_ppm: 7.3,
            phase_sd: Seconds(29e-6),
            since_stamp: Seconds(12.5),
        })
    );
    // Stamps set aside: its own mode, not a coast for want of stamps.
    let mut s = engaged();
    s.status.mode = Mode::Coasting;
    s.since_stamp_s = Some(14.0);
    s.stepped = true;
    assert_eq!(
        mode(Some(s)),
        Some(TrackingMode::SetAside { rate_ppm: 7.3 })
    );
    let mut s = engaged();
    s.engaged = false;
    s.status = status(Mode::Tracking, Some(0.4), 0.9);
    assert_eq!(
        mode(Some(s)),
        Some(TrackingMode::Deciding { rate_ppm: 0.4 })
    );
    s.status = status(Mode::Tracking, Some(0.1), 0.1);
    assert_eq!(
        mode(Some(s)),
        Some(TrackingMode::NotTracked { rate_ppm: 0.1 })
    );
    // Never engaged beyond the resampler's range: its samples are untouched, not clamped.
    s.status = status(Mode::Tracking, Some(1250.0), 0.1);
    assert_eq!(
        mode(Some(s)),
        Some(TrackingMode::NotTracked { rate_ppm: 1250.0 })
    );
    s.status = status(Mode::Saturated, Some(1250.0), 0.1);
    assert_eq!(
        mode(Some(s)),
        Some(TrackingMode::NotTracked { rate_ppm: 1250.0 })
    );
    // Engaged, then beyond it: the steps are clamped.
    let mut s = engaged();
    s.status = status(Mode::Saturated, Some(1250.0), 0.1);
    assert_eq!(
        mode(Some(s)),
        Some(TrackingMode::Saturated { rate_ppm: 1250.0 })
    );
    s.status = status(Mode::Tracking, Some(-1250.0), 0.1);
    assert_eq!(
        mode(Some(s)),
        Some(TrackingMode::Saturated { rate_ppm: -1250.0 })
    );
    let mut s = engaged();
    s.reacquired = 2;
    assert_eq!(
        tracking_of(true, Some(&report(Some(s)))).map(|t| t.reacquired),
        Some(2)
    );
}

/// The relation's spread, step bound and lag go out to a microsecond, so a steady servo's
/// fractions of one do not republish the state.
#[test]
fn the_servos_times_go_out_to_a_microsecond() {
    let s = ServoReport {
        step_bound_s: Some(105.4e-6),
        lag_s: Some(2.6e-6),
        ..engaged()
    };
    let r = TrackReport {
        spread: StampSpread::Measured {
            spread: Seconds(41.49e-6),
        },
        ..report(Some(s))
    };
    let t = tracking_of(true, Some(&r)).expect("sent");
    assert_eq!(
        t.spread,
        StampSpread::Measured {
            spread: Seconds(41e-6)
        }
    );
    assert_eq!(t.step_bound, Some(Seconds(105e-6)));
    assert_eq!(t.lag, Some(Seconds(3e-6)));
}
