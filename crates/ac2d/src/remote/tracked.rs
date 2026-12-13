//! The relation shown for a rig whose clock the joiner tracks (`docs/design/tracked-clocks.md`
//! §4.3): the held relation, read through the rig's clock servo.

use ac2_core::stamp_spread::START_SPREAD_S;
use ac2_proto::model::{
    CantTellReason, NotLockedReason, PeerRelation, StampSpread, Tracking, TrackingMode,
};
use ac2_proto::units::{RigId, Seconds};
use ac2_resampler::servo::Mode;

use crate::quantise::{micros, spread_micros};

use super::track::{ENGAGE_FLOOR_PPM, MAX_TRACK_PPM, ResetKind, ServoReport, TrackReport};

/// An engaged servo without a stamp this long is not trusted to place the rig: its coast
/// moved the phase 0.5–5 µs a minute simulated, 10 µs on real stamps.
pub(crate) const COAST_S: f64 = 60.0;
/// A phase re-acquire takes two full seconds of stamps (2–3 s): within this the rig stays
/// tracked, its gap columns restarting the averages.
pub(crate) const PHASE_GRACE_S: f64 = 10.0;
/// A servo started this long ago and not yet acquired shows the held relation again.
pub(crate) const DECIDE_S: f64 = 60.0;
/// A servo still deciding this long after its start shows the held relation again: past the
/// slow tier's 1 ppm engagements (simulated, 2000 starts: 90 % within 303 s, the last at
/// 615 s), so only a rate that stays within a few sd of the floor runs into it.
pub(crate) const DECIDE_MAX_S: f64 = 900.0;

/// A relation's spread before any stamp was figured: the start value.
const START_SPREAD: StampSpread = StampSpread::NotMeasured {
    taken: Seconds(START_SPREAD_S),
};

fn acquired(s: &ServoReport) -> Option<f64> {
    s.status
        .rate_ppm
        .filter(|_| s.status.mode != Mode::Acquiring)
}

/// Acquired, not engaged, and its rate not yet 3 sd inside the engage floor: it may still
/// engage. A rate of 1 ppm stays here until its run engages; one that agrees leaves once the
/// sd has fallen (simulated at 0 ppm: median 352 s, 90 % within 456 s).
fn deciding(s: &ServoReport) -> bool {
    acquired(s).is_some_and(|ppm| {
        !s.engaged
            && s.status
                .rate_sd_ppm
                .is_none_or(|sd| ppm.abs() + 3.0 * sd >= ENGAGE_FLOOR_PPM)
            && ppm.abs() < MAX_TRACK_PPM
    })
}

/// The relation shown for remote rig `rig`, from the `held` relation, whether `Track` was
/// `sent` for its current stream, and its servo; the first row of §4.3's table that matches.
pub(crate) fn tracked_relation(
    held: PeerRelation,
    sent: bool,
    track: Option<&TrackReport>,
    rig: RigId,
) -> PeerRelation {
    let cant = |reason| PeerRelation::CantTell { reason };
    if matches!(
        held,
        PeerRelation::CantTell { .. }
            | PeerRelation::SharedClock
            | PeerRelation::NotLocked {
                reason: NotLockedReason::OtherRate { .. }
            }
    ) || !sent
    {
        return held;
    }
    let servo = track.and_then(|t| t.servo);
    // An agreeing pair joins bit-exact until the servo engages: nothing to measure first.
    if held == PeerRelation::Agree && !servo.is_some_and(|s| s.engaged) {
        return held;
    }
    let Some(s) = servo else {
        // A sent `Track` counts as a servo acquiring from the publish that sends it; one
        // refused never acquires, which shows once a servo would have had its minute.
        if track
            .and_then(|t| t.refused_s)
            .is_some_and(|t| t >= DECIDE_S)
        {
            return cant(CantTellReason::NotAcquired { rig });
        }
        return PeerRelation::Measuring;
    };
    let acquiring = acquired(&s).is_none();
    // Set aside, the stamps leave the servo coasting: what stepped decides, not the coast.
    if s.engaged && s.stepped {
        return cant(CantTellReason::StampsStepped { rig });
    }
    if s.engaged && s.since_stamp_s.is_some_and(|t| t > COAST_S) {
        return cant(CantTellReason::StampsStopped {
            rig: s.stamps_from.unwrap_or(rig),
        });
    }
    if s.engaged
        && acquiring
        && s.last_reset.0 == ResetKind::Phase
        && s.last_reset.1 < PHASE_GRACE_S
    {
        return PeerRelation::Tracked;
    }
    if acquiring && s.since_full_s < DECIDE_S || deciding(&s) && s.since_full_s < DECIDE_MAX_S {
        return PeerRelation::Measuring;
    }
    if !s.engaged {
        return held;
    }
    if acquiring {
        return cant(CantTellReason::NotAcquired { rig });
    }
    if acquired(&s).is_some_and(|ppm| ppm.abs() >= MAX_TRACK_PPM) {
        return held;
    }
    // A clamped step leaves the placement short of the stamps and moving toward them at the
    // limit: a delay across the rigs would slew with it.
    if s.status.mode == Mode::Saturated {
        return cant(CantTellReason::ServoSaturated { rig });
    }
    // Inputs taken by count while the servo places them: no relation holds over them. A
    // placement outside the audio held is measured for the grace before it is named (a
    // resampler's reset leaves only its kernel's history unplaced, a few ms of one block).
    match s.unplaced_s {
        Some(t) if t > PHASE_GRACE_S => cant(CantTellReason::NotPlaced { rig }),
        Some(_) => PeerRelation::Measuring,
        None => PeerRelation::Tracked,
    }
}

/// What the servo does, on the wire: `None` before `Track` was sent for the stream.
pub(crate) fn tracking_of(sent: bool, track: Option<&TrackReport>) -> Option<Tracking> {
    if !sent {
        return None;
    }
    // No report yet: the relation's spread as it starts, nothing measured.
    let spread = spread_micros(track.map_or(START_SPREAD, |t| t.spread));
    let Some(s) = track.and_then(|t| t.servo) else {
        return Some(Tracking {
            mode: TrackingMode::Acquiring,
            reacquired: 0,
            spread,
            step_bound: None,
            lag: None,
        });
    };
    // The phase over minutes: the configured wander's figure, or the stamps' measured
    // scatter where that is larger.
    let phase_sd = Seconds(
        s.status
            .phase_sd_s
            .into_iter()
            .chain(s.status.stamp_scatter_s)
            .fold(0.0, f64::max),
    );
    let mode = match acquired(&s) {
        None => TrackingMode::Acquiring,
        // Clamped steps need an engaged servo: one never engaged leaves the samples as they
        // came, whatever its rate.
        Some(rate_ppm)
            if s.engaged
                && (s.status.mode == Mode::Saturated || rate_ppm.abs() >= MAX_TRACK_PPM) =>
        {
            TrackingMode::Saturated { rate_ppm }
        }
        Some(rate_ppm) if !s.engaged && deciding(&s) => TrackingMode::Deciding { rate_ppm },
        Some(rate_ppm) if !s.engaged => TrackingMode::NotTracked { rate_ppm },
        Some(rate_ppm) if s.stepped => TrackingMode::SetAside { rate_ppm },
        Some(rate_ppm) if s.status.mode == Mode::Coasting => TrackingMode::Coasting {
            rate_ppm,
            phase_sd,
            // The servo's own count, which tripped the coast: from the time of the last
            // stamp fed, a second's mean, half a second before its newest capture.
            since_stamp: Seconds(s.status.since_stamp_s.or(s.since_stamp_s).unwrap_or(0.0)),
        },
        Some(rate_ppm) => TrackingMode::Tracking { rate_ppm, phase_sd },
    };
    Some(Tracking {
        mode,
        reacquired: s.reacquired,
        spread,
        step_bound: s.step_bound_s.map(|b| micros(Seconds(b))),
        lag: s.lag_s.map(|l| micros(Seconds(l))),
    })
}

#[cfg(test)]
#[path = "tracked_tests.rs"]
mod tests;
