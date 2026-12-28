//! Remote inputs: the paired rigs, a stream's remote rigs and inputs, a source rig's state.

use crate::model::{
    Anchor, ArrivalReason, CalBasis, CalStatus, CantTellReason, Clocks, CrossRigTransfer,
    CrossRule, CrossTfState, DelaySlip, DeviceLatency, GapsSeen, MinuteCount, NotCorrectedWhy,
    NotLockedReason, PeerClock, PeerRelation, Relock, RelockOutcome, RemoteAudio, RemoteInput,
    RemoteInputStatus, RemoteLink, RemoteRig, RemoteSide, RemoteState, RigPeer, SourceCurve,
    SourceInput, SourceState, SourceStream, StampMap, StampSpread, StandingRig, StandingStream,
    StopWhy, StreamIncarnation, StrictReason, Tracking, TrackingMode, WindowBound,
};
use crate::units::{DaemonIncarnation, DbSpl, MeasId, RigId, Seconds, StreamEpoch, WallNs};

use super::builders::{cal_entry, mic_curve_ref};
use super::state::{clocks, inputs};

/// ketunkolo, as pupu knows it.
pub(super) fn ketunkolo() -> RigId {
    RigId(0x6b65_7475_6e6b_6f6c)
}

pub(super) fn remote_input() -> RemoteInput {
    RemoteInput {
        slot: 0,
        rig: ketunkolo(),
        rig_name: "ketunkolo".into(),
        channel: 0,
    }
}

pub(super) fn rig_peer() -> RigPeer {
    RigPeer {
        rig: ketunkolo(),
        name: "ketunkolo".into(),
        ctrl: "tcp://192.168.9.20:47820".into(),
        key: "rq:rM>}U?@Lns47E1%kR.o@n%FcmmsL/@{H8]yf7".into(),
        shared_clock: false,
    }
}

pub(super) fn stamp_map() -> StampMap {
    StampMap {
        epoch_stamp_ns: 812_345_678_901,
        system_ns: 1_790_000_000_123_456_789,
        ppm: 8.2,
    }
}

/// A source rig's clocks with its stamp map.
pub(super) fn source_clocks() -> Clocks {
    Clocks {
        stamp_map: Some(stamp_map()),
        ..clocks()
    }
}

/// What ketunkolo tells pupu.
pub fn source_state() -> SourceState {
    SourceState {
        rig: ketunkolo(),
        name: "ketunkolo".into(),
        clocks: source_clocks(),
        stream: Some(SourceStream {
            incarnation: StreamIncarnation {
                daemon: DaemonIncarnation(0x1234),
                epoch: StreamEpoch(3),
            },
            sample_rate_hz: 96_000,
            buffer_frames: 256,
            replaying: false,
            capture_stamps: true,
            device_latency: Some(DeviceLatency {
                input_frames: 256,
                output_frames: 512,
                stamps_at_converter: true,
            }),
            inputs: vec![SourceInput {
                channel: 1,
                spare: false,
                setup: inputs().inputs.first().cloned(),
                cal_status: CalStatus::Verified {
                    calibrated_at: WallNs(1_789_000_000_000_000_000),
                    basis: CalBasis::Acoustic {
                        calibrator_level: DbSpl(94.0),
                    },
                },
                calibration: Some(cal_entry()),
                curve: Some(SourceCurve {
                    reference: mic_curve_ref(),
                    freq: vec![20.0, 1000.0, 20_000.0],
                    gain_db: vec![-0.5, 0.0, 1.5],
                }),
            }],
        }),
    }
}

fn input_status(slot: u16, audio: RemoteAudio, anchor: Option<Anchor>) -> RemoteInputStatus {
    RemoteInputStatus {
        slot,
        audio,
        anchor,
        averages: anchor == Some(Anchor::SystemTime),
        late_frames: 0,
        late_frames_hour: 0,
        slips: 0,
        last_slip: None,
        arrival_margin: None,
        setup: None,
        cal_status: CalStatus::Uncalibrated,
        calibration: None,
        curve: None,
    }
}

/// pupu taking ketunkolo's mic, and every state an input, link and relation can be in.
pub fn remote_state() -> RemoteState {
    let rig = |link: RemoteLink, relation: PeerRelation| RemoteRig {
        rig: ketunkolo(),
        name: "ketunkolo".into(),
        link,
        clock: PeerClock {
            relation,
            ppm: Some(0.03),
            span: Some(Seconds(60.0)),
            last_change: Some(WallNs(1_790_000_000_000_000_000)),
            tracking: None,
        },
        bytes_per_s: 392_000.0,
        window: 262_144,
    };
    // Each tracked rig in turn with one of the spread's states, a servo that has judged a
    // stamp or not, and windows that count or not.
    let mut n = 0;
    let mut tracked = |relation: PeerRelation, mode: TrackingMode| {
        let mut r = rig(RemoteLink::Up, relation);
        r.clock.ppm = Some(7.28);
        let (spread, step_bound, lag) = match n % 3 {
            0 => (
                StampSpread::NotMeasured {
                    taken: Seconds(150e-6),
                },
                None,
                None,
            ),
            1 => (
                StampSpread::Measured {
                    spread: Seconds(42e-6),
                },
                Some(Seconds(105e-6)),
                Some(Seconds(12e-6)),
            ),
            _ => (
                StampSpread::AtCeiling {
                    held: Seconds(500e-6),
                    scatter: Seconds(1.8e-3),
                },
                Some(Seconds(1.25e-3)),
                Some(Seconds(0.0)),
            ),
        };
        n += 1;
        r.clock.tracking = Some(Tracking {
            mode,
            reacquired: 1,
            spread,
            step_bound,
            lag,
        });
        r
    };
    RemoteState {
        peers: vec![
            rig_peer(),
            RigPeer {
                rig: RigId(0x7374_7564),
                name: "studer".into(),
                shared_clock: true,
                ..rig_peer()
            },
        ],
        rigs: vec![
            rig(RemoteLink::Up, PeerRelation::Agree),
            rig(RemoteLink::Up, PeerRelation::SharedClock),
            rig(RemoteLink::NotPaired, PeerRelation::Measuring),
            rig(
                RemoteLink::NoServerKey,
                PeerRelation::NotLocked {
                    reason: NotLockedReason::CrossRate {
                        ppm: 5.6,
                        over: Seconds(40.0),
                    },
                },
            ),
            rig(
                RemoteLink::Connecting,
                PeerRelation::NotLocked {
                    reason: NotLockedReason::OwnClock {
                        rig: ketunkolo(),
                        ppm: 5.6,
                    },
                },
            ),
            rig(
                RemoteLink::Unreachable {
                    since: WallNs(1_790_000_000_000_000_000),
                },
                PeerRelation::CantTell {
                    reason: CantTellReason::SystemClockUnsynced {
                        rig: ketunkolo(),
                        why: NotCorrectedWhy::StatedError {
                            error: Seconds(1.6),
                        },
                    },
                },
            ),
            rig(
                RemoteLink::NotAdmitted,
                PeerRelation::CantTell {
                    reason: CantTellReason::SystemClockNotStated { rig: ketunkolo() },
                },
            ),
            rig(
                RemoteLink::KeyChanged,
                PeerRelation::CantTell {
                    reason: CantTellReason::NotAgainstSystemClock { rig: ketunkolo() },
                },
            ),
            rig(
                RemoteLink::OtherRig { found: RigId(9) },
                PeerRelation::CantTell {
                    reason: CantTellReason::NoCaptureStamps,
                },
            ),
            rig(
                RemoteLink::Up,
                PeerRelation::CantTell {
                    reason: CantTellReason::ClocksDisagree {
                        by: Seconds(0.0032),
                    },
                },
            ),
            rig(
                RemoteLink::NetworkOff,
                PeerRelation::CantTell {
                    reason: CantTellReason::NoAudio,
                },
            ),
            rig(
                RemoteLink::Up,
                PeerRelation::CantTell {
                    reason: CantTellReason::ClocksAgreeAgain,
                },
            ),
            // The CM4's USB mic at +7.3 ppm, resampled onto pupu's clock, and its servo in
            // every other mode.
            tracked(
                PeerRelation::Tracked,
                TrackingMode::Tracking {
                    rate_ppm: 7.31,
                    phase_sd: Seconds(29.5e-6),
                },
            ),
            tracked(PeerRelation::Measuring, TrackingMode::Acquiring),
            tracked(
                PeerRelation::Measuring,
                TrackingMode::Deciding { rate_ppm: 0.4 },
            ),
            tracked(
                PeerRelation::NotLocked {
                    reason: NotLockedReason::OwnClock {
                        rig: ketunkolo(),
                        ppm: 3.1,
                    },
                },
                TrackingMode::NotTracked { rate_ppm: 0.1 },
            ),
            tracked(
                PeerRelation::NotLocked {
                    reason: NotLockedReason::CrossRate {
                        ppm: 1250.0,
                        over: Seconds(40.0),
                    },
                },
                TrackingMode::Saturated { rate_ppm: 1250.0 },
            ),
            tracked(
                PeerRelation::Tracked,
                TrackingMode::Coasting {
                    rate_ppm: 7.31,
                    phase_sd: Seconds(30.1e-6),
                    since_stamp: Seconds(12.0),
                },
            ),
            tracked(
                PeerRelation::CantTell {
                    reason: CantTellReason::StampsStopped { rig: ketunkolo() },
                },
                TrackingMode::Coasting {
                    rate_ppm: 7.31,
                    phase_sd: Seconds(31.0e-6),
                    since_stamp: Seconds(61.0),
                },
            ),
            tracked(
                PeerRelation::CantTell {
                    reason: CantTellReason::NotAcquired { rig: ketunkolo() },
                },
                TrackingMode::Acquiring,
            ),
            tracked(
                PeerRelation::CantTell {
                    reason: CantTellReason::StampsStepped { rig: ketunkolo() },
                },
                TrackingMode::SetAside { rate_ppm: 7.31 },
            ),
            tracked(
                PeerRelation::CantTell {
                    reason: CantTellReason::ServoSaturated { rig: ketunkolo() },
                },
                TrackingMode::Saturated { rate_ppm: 7.31 },
            ),
            tracked(
                PeerRelation::CantTell {
                    reason: CantTellReason::NotPlaced { rig: ketunkolo() },
                },
                TrackingMode::Tracking {
                    rate_ppm: 7.31,
                    phase_sd: Seconds(30.1e-6),
                },
            ),
        ],
        inputs: vec![
            RemoteInputStatus {
                late_frames: 2,
                late_frames_hour: 1,
                slips: 3,
                last_slip: Some(-470),
                arrival_margin: Some(Seconds(0.0034)),
                setup: inputs().inputs.first().cloned(),
                cal_status: CalStatus::Verified {
                    calibrated_at: WallNs(1_789_000_000_000_000_000),
                    basis: CalBasis::Acoustic {
                        calibrator_level: DbSpl(94.0),
                    },
                },
                calibration: Some(cal_entry()),
                curve: Some(mic_curve_ref()),
                ..input_status(0, RemoteAudio::Streaming, Some(Anchor::SystemTime))
            },
            input_status(
                1,
                RemoteAudio::Starting,
                Some(Anchor::Arrival {
                    reason: ArrivalReason::SystemClock,
                }),
            ),
            input_status(
                2,
                RemoteAudio::Waiting,
                Some(Anchor::Arrival {
                    reason: ArrivalReason::NoCaptureStamps,
                }),
            ),
            input_status(
                3,
                RemoteAudio::OnThisRig,
                Some(Anchor::Arrival {
                    reason: ArrivalReason::NoStampMap,
                }),
            ),
            input_status(
                4,
                RemoteAudio::NoStream,
                Some(Anchor::Arrival {
                    reason: ArrivalReason::ClocksDisagree { by: Seconds(-0.01) },
                }),
            ),
            input_status(5, RemoteAudio::NotCaptured, None),
            input_status(6, RemoteAudio::Replaying, None),
            input_status(
                7,
                RemoteAudio::RateMismatch {
                    theirs_hz: 48_000,
                    ours_hz: 96_000,
                },
                None,
            ),
        ],
        link_offset: Some(Seconds(0.0101)),
        transfers: cross_rig_transfers(),
        standing: standing_rigs(),
    }
}

/// Paired rigs as their levels frames show them, in every verdict the marks give.
fn standing_rigs() -> Vec<StandingRig> {
    let s =
        |link: RemoteLink, stream: bool, relation: PeerRelation, ppm: Option<f64>| StandingRig {
            rig: ketunkolo(),
            name: "ketunkolo".into(),
            link,
            stream: stream.then(|| StandingStream {
                sample_rate_hz: 96_000,
                channels: vec![0, 1, 4],
            }),
            clock: PeerClock {
                relation,
                ppm,
                span: ppm.map(|_| Seconds(59.95)),
                last_change: Some(WallNs(1_790_000_000_000_000_000)),
                tracking: None,
            },
            marks_since: ppm.map(|_| WallNs(1_789_999_687_500_000_000)),
            counting: None,
            rule: None,
        };
    let window = |span: f64, bound_ppm: f64| WindowBound {
        span: Seconds(span),
        bound_ppm,
    };
    // The rule widened by a measured spread, the ten-minute window counting.
    let widened = CrossRule {
        short: window(40.0, 11.4),
        long: window(60.0, 7.6),
        slow: Some(window(600.0, 2.0)),
        spread: StampSpread::Measured {
            spread: Seconds(90e-6),
        },
        strict: None,
        slow_held: None,
    };
    // The unwidened rule while the ten-minute window fills, the spread not yet measured.
    let strict = |strict| CrossRule {
        short: window(40.0, 3.0),
        long: window(60.0, 2.0),
        slow: None,
        spread: StampSpread::NotMeasured {
            taken: Seconds(150e-6),
        },
        strict: Some(strict),
        slow_held: None,
    };
    let cant = |reason| PeerRelation::CantTell { reason };
    vec![
        StandingRig {
            rule: Some(widened),
            ..s(RemoteLink::Up, true, PeerRelation::Agree, Some(0.12))
        },
        s(RemoteLink::Up, true, PeerRelation::SharedClock, None),
        StandingRig {
            rule: Some(strict(StrictReason::SlowFilling)),
            ..s(RemoteLink::Up, true, PeerRelation::Measuring, None)
        },
        StandingRig {
            counting: Some(MinuteCount {
                beyond: 3,
                counted: 4,
                needed: 10,
                bound_ppm: 2.0,
                enter_ppm: 1.8,
            }),
            rule: Some(widened),
            ..s(RemoteLink::Up, true, PeerRelation::Measuring, Some(2.71))
        },
        StandingRig {
            counting: Some(MinuteCount {
                beyond: 1,
                counted: 1,
                needed: 10,
                bound_ppm: 7.6,
                enter_ppm: 6.8,
            }),
            rule: Some(widened),
            ..s(RemoteLink::Up, true, PeerRelation::Measuring, Some(8.04))
        },
        StandingRig {
            rule: Some(CrossRule {
                spread: StampSpread::AtCeiling {
                    held: Seconds(300e-6),
                    scatter: Seconds(420e-6),
                },
                slow_held: Some(WallNs(1_789_999_900_000_000_000)),
                ..widened
            }),
            ..s(
                RemoteLink::Up,
                true,
                PeerRelation::NotLocked {
                    reason: NotLockedReason::CrossRate {
                        ppm: 3.12,
                        over: Seconds(600.0),
                    },
                },
                Some(3.12),
            )
        },
        s(
            RemoteLink::Up,
            true,
            PeerRelation::NotLocked {
                reason: NotLockedReason::CrossRate {
                    ppm: 3.12,
                    over: Seconds(60.0),
                },
            },
            Some(3.12),
        ),
        s(
            RemoteLink::Up,
            true,
            cant(CantTellReason::MarksLate { by: Seconds(0.25) }),
            None,
        ),
        StandingRig {
            rule: Some(strict(StrictReason::AfterCantTell)),
            ..s(
                RemoteLink::Up,
                true,
                cant(CantTellReason::NotSteady {
                    low: 0.4,
                    high: 3.1,
                    line: None,
                }),
                Some(1.85),
            )
        },
        s(
            RemoteLink::Up,
            true,
            cant(CantTellReason::NotSteady {
                low: 0.4,
                high: 4.0,
                line: Some(ketunkolo()),
            }),
            Some(0.21),
        ),
        s(
            RemoteLink::Up,
            true,
            cant(CantTellReason::MarksKeepBreaking),
            None,
        ),
        s(
            RemoteLink::Up,
            true,
            PeerRelation::NotLocked {
                reason: NotLockedReason::OtherRate {
                    theirs_hz: 48_000,
                    ours_hz: 96_000,
                },
            },
            None,
        ),
        s(RemoteLink::Up, true, cant(CantTellReason::NoMarks), None),
        s(
            RemoteLink::Up,
            false,
            cant(CantTellReason::NoStream { rig: ketunkolo() }),
            None,
        ),
        s(
            RemoteLink::Unreachable {
                since: WallNs(1_790_000_000_000_000_000),
            },
            false,
            cant(CantTellReason::LinkDown),
            None,
        ),
    ]
}

/// Cross-rig transfer functions in every state, relock and cue.
fn cross_rig_transfers() -> Vec<CrossRigTransfer> {
    let t =
        |meas: u32, side, state, relock, slip, drift: Option<f64>, late: bool| CrossRigTransfer {
            meas: MeasId(meas),
            rig: ketunkolo(),
            side,
            state,
            anchor: Some(Anchor::SystemTime),
            relock,
            slip,
            gaps: late.then_some(GapsSeen {
                spans: 5,
                missing: Seconds(0.048),
            }),
            delay_drift: drift.map(Seconds),
            late,
        };
    let relock = |from, outcome| Relock {
        after: Seconds(190.0),
        from,
        outcome,
    };
    vec![
        t(
            3,
            RemoteSide::Measurement,
            CrossTfState::Running,
            Some(relock(
                StopWhy::NotLocked,
                RelockOutcome::Tracked {
                    delay: Seconds(0.01341),
                    was: Seconds(0.01238),
                },
            )),
            Some(DelaySlip {
                by: Seconds(-0.0049),
            }),
            Some(0.0003),
            true,
        ),
        t(
            4,
            RemoteSide::Reference,
            CrossTfState::Stopped {
                why: StopWhy::NotLocked,
                held: true,
            },
            None,
            None,
            None,
            false,
        ),
        t(
            5,
            RemoteSide::Measurement,
            CrossTfState::Stopped {
                why: StopWhy::CantTell,
                held: false,
            },
            Some(relock(StopWhy::CantTell, RelockOutcome::Ambiguous)),
            None,
            None,
            false,
        ),
        t(
            6,
            RemoteSide::Measurement,
            CrossTfState::Stopped {
                why: StopWhy::Measuring,
                held: false,
            },
            Some(relock(StopWhy::Measuring, RelockOutcome::FindAgain)),
            None,
            None,
            false,
        ),
        t(
            7,
            RemoteSide::Reference,
            CrossTfState::Running,
            Some(relock(StopWhy::NotLocked, RelockOutcome::Tracking)),
            None,
            None,
            false,
        ),
        CrossRigTransfer {
            anchor: Some(Anchor::Arrival {
                reason: ArrivalReason::SystemClock,
            }),
            ..t(
                8,
                RemoteSide::Measurement,
                CrossTfState::Stopped {
                    why: StopWhy::Placing,
                    held: true,
                },
                Some(relock(StopWhy::Placing, RelockOutcome::FindAgain)),
                None,
                None,
                false,
            )
        },
    ]
}
