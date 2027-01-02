//! The relation between two fake rigs, second by second in simulated time, through the
//! clock gate of a transfer function between them: what it sends its job and what its
//! entry in the `remote` entity says.

use std::time::{Duration, Instant};

use ac2_proto::model::{
    ArrivalReason, CantTellReason, ClockBasis, Clocks, DeviceClock, DeviceId, PeerRelation,
    SampleClock, SweepRun, SweepStatus, SystemClock,
};
use ac2_proto::units::{RigId, Seconds, WallNs};

use super::*;
use crate::remote::peer_clock::{Evidence, Feed, PeerClockWatch};

const SYNCED: SystemClock = SystemClock::Synced { maxerror_us: 100 };

/// The remote input placed by capture time, the gate's lag left out.
const ON_SYSTEM_TIME: GateBasis = GateBasis {
    anchor: Some(Anchor::SystemTime),
    own_line_s: None,
    lag_s: 0.0,
    unvouched_s: None,
};

fn clocks(system: SystemClock, ppm: f64) -> Clocks {
    Clocks {
        system,
        rtc: ac2_proto::model::RtcState::NotRead,
        capture: Some(DeviceClock {
            device: DeviceId("fake".into()),
            rate: SampleClock::Measured {
                ppm,
                span: Seconds(60.0),
                against: ClockBasis::SystemClock,
            },
        }),
        stamp_map: None,
        stamp_watch: None,
    }
}

/// Two rigs, the cross-rig rate as a function of time (s → ppm), and a transfer function
/// between them, stepped a second at a time.
struct Sim {
    ours: Clocks,
    theirs: Clocks,
    rate: Box<dyn Fn(u64) -> f64>,
    /// When the stream started or last re-anchored, s.
    stream_from: u64,
    watch: PeerClockWatch,
    tf: CrossTf,
    delay: DelayMode,
    basis: GateBasis,
    t0: Instant,
    t: u64,
    gates: Vec<(u64, ClockGate)>,
}

impl Sim {
    fn new(rate: impl Fn(u64) -> f64 + 'static) -> Self {
        Self {
            ours: clocks(SYNCED, 0.1),
            theirs: clocks(SYNCED, -0.1),
            rate: Box::new(rate),
            stream_from: 0,
            watch: PeerClockWatch::default(),
            tf: CrossTf::new(RigId(2), RemoteSide::Measurement, 0),
            delay: DelayMode::Tracking,
            basis: ON_SYSTEM_TIME,
            t0: Instant::now(),
            t: 0,
            gates: Vec::new(),
        }
    }

    /// The cross-rig rate over the `span` s before now, as the joined feed fits it.
    fn window(&self, span: u64) -> Option<(f64, f64)> {
        if self.t - self.stream_from < span {
            return None;
        }
        let sum: f64 = (self.t - span..self.t).map(|s| (self.rate)(s)).sum();
        Some((sum / span as f64, span as f64))
    }

    fn now(&self) -> Instant {
        self.t0 + Duration::from_secs(self.t)
    }

    fn step(&mut self) {
        self.t += 1;
        let e = Evidence {
            ours: (RigId(1), &self.ours),
            theirs: (RigId(2), Some(&self.theirs)),
            capture_stamps: true,
            long: self.window(60),
            short: self.window(40),
            feed: Feed::Joined,
            streaming_for: Some(Duration::from_secs(self.t - self.stream_from)),
            disagree: None,
            agree_again: false,
            late: None,
            absent: ac2_proto::model::CantTellReason::NoAudio,
            stated: false,
            other_rate: None,
            track: None,
            sent: false,
        };
        self.watch
            .update(&e, Duration::from_secs(self.t), WallNs(self.t));
        let rel = self.watch.clock.relation;
        let at = self.now();
        if let Some(g) = self.tf.judge(gate_of(&rel, &self.basis), self.delay, at) {
            self.gates.push((self.t, g));
        }
    }

    fn run_to(&mut self, t: u64) {
        while self.t < t {
            self.step();
        }
    }

    fn entry(&mut self) -> CrossRigTransfer {
        let at = self.now();
        self.tf.entry(MeasId(3), at)
    }

    fn relation(&self) -> PeerRelation {
        self.watch.clock.relation
    }

    fn first_gate(&self, pred: impl Fn(&ClockGate) -> bool) -> Option<u64> {
        self.gates.iter().find(|(_, g)| pred(g)).map(|(t, _)| *t)
    }

    fn event(&mut self, e: CrossEvent) {
        let at = self.now();
        self.tf.event(&e, 48_000.0, at);
    }
}

fn stopped(g: &ClockGate, w: StopWhy) -> bool {
    matches!(g, ClockGate::Stop { why, .. } if *why == w)
}

#[test]
fn locked_rigs_measure_a_minute_then_run() {
    let mut s = Sim::new(|_| 0.0);
    s.run_to(30);
    assert_eq!(s.relation(), PeerRelation::Measuring);
    assert_eq!(
        s.entry().state,
        CrossTfState::Stopped {
            why: StopWhy::Measuring,
            held: false
        }
    );
    s.run_to(61);
    assert_eq!(s.relation(), PeerRelation::Agree);
    assert_eq!(s.entry().state, CrossTfState::Running);
    assert_eq!(s.entry().relock, None, "a first agreement is no relock");
}

#[test]
fn five_ppm_never_runs() {
    let mut s = Sim::new(|_| 5.0);
    s.run_to(300);
    assert!(matches!(s.relation(), PeerRelation::NotLocked { .. }));
    assert!(s.first_gate(|g| *g == ClockGate::Run).is_none());
    let tripped = s
        .first_gate(|g| stopped(g, StopWhy::NotLocked))
        .expect("not locked");
    assert!(tripped <= 41, "not locked at {tripped} s");
}

#[test]
fn a_pull_is_not_locked_within_40_s_and_relocks_after_a_clean_minute() {
    // The word clock out for 3 minutes: the FF400 falls back to its crystal (+5 ppm).
    const PULL: u64 = 120;
    const BACK: u64 = PULL + 180;
    let mut s = Sim::new(|t| if (PULL..BACK).contains(&t) { 5.0 } else { 0.0 });
    s.run_to(PULL);
    assert_eq!(s.entry().state, CrossTfState::Running);
    s.run_to(BACK + 200);
    let stop = s
        .first_gate(|g| stopped(g, StopWhy::NotLocked))
        .expect("not locked");
    assert!(
        stop - PULL <= 40,
        "not locked {} s after the pull",
        stop - PULL
    );
    // The stop names the window that failed, so the job holds the result before it.
    let (_, g) = s
        .gates
        .iter()
        .find(|(t, _)| *t == stop)
        .expect("the stop's gate");
    assert_eq!(
        *g,
        ClockGate::Stop {
            why: StopWhy::NotLocked,
            window_s: 40.0
        }
    );
    let run = s
        .gates
        .iter()
        .rev()
        .find(|(_, g)| *g == ClockGate::Run)
        .map(|(t, _)| *t)
        .expect("a return to agreement");
    // Clean once the 60 s window holds less than 24 s of the pull, then a minute.
    assert!(
        run > BACK + 60 && run <= BACK + 100,
        "running again at {run} s"
    );
    let r = s.entry().relock.expect("a relock");
    assert_eq!(r.from, StopWhy::NotLocked);
    assert_eq!(r.outcome, RelockOutcome::Tracking);
    assert_eq!(r.after.0, (run - stop) as f64);

    // The job's tracking agrees: the delay it held and where it is now.
    s.event(CrossEvent::Relocked {
        was: 594.24,
        now: 643.68,
    });
    assert_eq!(
        s.entry().relock.map(|r| r.outcome),
        Some(RelockOutcome::Tracked {
            delay: Seconds(643.68 / 48_000.0),
            was: Seconds(594.24 / 48_000.0)
        })
    );
    // Said for a minute.
    s.run_to(s.t + 61);
    assert_eq!(s.entry().relock, None);
}

#[test]
fn tracking_off_relocks_to_find_it_again_until_a_find() {
    let mut s = Sim::new(|t| if (100..130).contains(&t) { 5.0 } else { 0.0 });
    s.delay = DelayMode::Fixed;
    s.run_to(400);
    assert_eq!(
        s.entry().relock.map(|r| r.outcome),
        Some(RelockOutcome::FindAgain)
    );
    // Not said for a minute only: it stays until the operator finds the delay.
    s.run_to(600);
    assert!(s.entry().relock.is_some());
    s.tf.resolved();
    assert_eq!(s.entry().relock, None);
}

#[test]
fn an_ambiguous_relock_waits_for_the_pick() {
    use ac2_core::delay::{Band, Confidence, FinderResult, Outcome};
    let mut s = Sim::new(|t| if (100..130).contains(&t) { 5.0 } else { 0.0 });
    s.run_to(400);
    s.event(CrossEvent::RelockAmbiguous(Box::new(FinderResult {
        outcome: Outcome::NoEstimate {
            reasons: Vec::new(),
        },
        candidates: Vec::new(),
        confidence: Confidence {
            psr_db: 0.0,
            psr_acq_db: 0.0,
            band_snr_db: 0.0,
            excited_fraction: 0.0,
            pulse_width: 0.0,
            nominal_width: 0.0,
            period: None,
            refinement_window: None,
        },
        band: Band::FullRange,
        meas_window: 0..1,
    })));
    assert_eq!(
        s.entry().relock.map(|r| r.outcome),
        Some(RelockOutcome::Ambiguous)
    );
    s.run_to(600);
    assert!(s.entry().relock.is_some(), "kept until picked");
}

#[test]
fn cant_tell_is_refused_and_a_short_passage_relocks() {
    let mut s = Sim::new(|_| 0.0);
    s.run_to(100);
    assert_eq!(s.entry().state, CrossTfState::Running);
    // A PTP fault long enough to clear the kernel's sync flag on the other host.
    s.theirs.system = SystemClock::Unsynced {
        maxerror_us: 16_000,
    };
    s.run_to(116);
    assert_eq!(
        s.relation(),
        PeerRelation::CantTell {
            reason: CantTellReason::SystemClockUnsynced {
                rig: RigId(2),
                why: ac2_proto::model::NotCorrectedWhy::Unsynchronised,
            }
        }
    );
    assert!(matches!(
        s.entry().state,
        CrossTfState::Stopped {
            why: StopWhy::CantTell,
            ..
        }
    ));
    s.theirs.system = SYNCED;
    s.run_to(117);
    assert_eq!(s.entry().state, CrossTfState::Running);
    let r = s.entry().relock.expect("a relock");
    assert_eq!((r.from, r.after.0), (StopWhy::CantTell, 16.0));
}

#[test]
fn a_source_without_capture_stamps_cannot_tell() {
    let mut s = Sim::new(|_| 0.0);
    s.run_to(100);
    let e = Evidence {
        ours: (RigId(1), &s.ours),
        theirs: (RigId(2), Some(&s.theirs)),
        capture_stamps: false,
        long: s.window(60),
        short: s.window(40),
        feed: Feed::Joined,
        streaming_for: Some(Duration::from_secs(100)),
        disagree: None,
        agree_again: false,
        late: None,
        track: None,
        sent: false,
        stated: false,
        absent: ac2_proto::model::CantTellReason::NoAudio,
        other_rate: None,
    };
    s.watch.update(&e, Duration::from_secs(101), WallNs(101));
    let rel = s.watch.clock.relation;
    assert_eq!(
        s.tf.judge(gate_of(&rel, &ON_SYSTEM_TIME), DelayMode::Tracking, s.now()),
        Some(ClockGate::Stop {
            why: StopWhy::CantTell,
            window_s: 0.0
        })
    );
}

#[test]
fn a_re_anchor_returns_to_measuring_and_relocks_after_it() {
    let mut s = Sim::new(|_| 0.0);
    s.run_to(100);
    // The source rig restarted its stream: a new incarnation, anchored again.
    s.stream_from = 100;
    s.run_to(101);
    assert!(matches!(
        s.entry().state,
        CrossTfState::Stopped {
            why: StopWhy::Measuring,
            ..
        }
    ));
    s.run_to(161);
    assert_eq!(s.entry().state, CrossTfState::Running);
    assert_eq!(s.entry().relock.map(|r| r.from), Some(StopWhy::Measuring));
}

#[test]
fn two_crystals_1_5_ppm_apart_agree_and_the_delay_track_cues_it() {
    let mut s = Sim::new(|_| 1.5);
    s.run_to(200);
    assert_eq!(s.relation(), PeerRelation::Agree);
    assert_eq!(s.entry().state, CrossTfState::Running);
    // What the job's delay track reports at 1.5 ppm (`jobs::transfer::cross_tests`).
    s.event(CrossEvent::Drift(Some(0.09e-3)));
    let e = s.entry();
    assert_eq!(e.delay_drift, Some(Seconds(0.09e-3)));
    assert_eq!(e.state, CrossTfState::Running, "a cue, never a refusal");
}

#[test]
fn a_slip_is_said_a_minute() {
    let mut s = Sim::new(|_| 0.0);
    s.run_to(100);
    s.event(CrossEvent::Slipped { by: -235 });
    assert_eq!(
        s.entry().slip.map(|x| (x.by.0 * 48_000.0).round()),
        Some(-235.0)
    );
    s.run_to(161);
    assert_eq!(s.entry().slip, None);
}

#[test]
fn only_one_local_and_one_remote_channel_make_a_cross_rig_transfer_function() {
    use ac2_proto::model::{REMOTE_BASE, TransferConfig};
    let inputs = vec![
        RemoteInput {
            slot: 0,
            rig: RigId(2),
            rig_name: "b".into(),
            channel: 0,
        },
        RemoteInput {
            slot: 1,
            rig: RigId(2),
            rig_name: "b".into(),
            channel: 1,
        },
    ];
    let tf = |r, m| MeasKind::Transfer {
        config: TransferConfig::with_inputs(r, m),
    };
    assert_eq!(
        cross_side(&tf(0, REMOTE_BASE), &inputs),
        Some((RigId(2), RemoteSide::Measurement, 0))
    );
    assert_eq!(
        cross_side(&tf(REMOTE_BASE + 1, 1), &inputs),
        Some((RigId(2), RemoteSide::Reference, 1))
    );
    // Both on one remote rig: one clock, like a local measurement.
    assert_eq!(cross_side(&tf(REMOTE_BASE, REMOTE_BASE + 1), &inputs), None);
    assert_eq!(cross_side(&tf(0, 1), &inputs), None);
}

#[test]
fn agreement_on_audio_placed_on_arrival_waits() {
    let arrival = GateBasis {
        anchor: Some(Anchor::Arrival {
            reason: ArrivalReason::SystemClock,
        }),
        ..ON_SYSTEM_TIME
    };
    let measuring = ClockGate::Stop {
        why: StopWhy::Measuring,
        window_s: 0.0,
    };
    assert_eq!(gate_of(&PeerRelation::Agree, &arrival), measuring);
    let unplaced = GateBasis {
        anchor: None,
        ..ON_SYSTEM_TIME
    };
    assert_eq!(gate_of(&PeerRelation::Agree, &unplaced), measuring);
    // A stated pair averages on arrival too, and before its audio is placed nothing about
    // its clocks is being measured.
    assert_eq!(
        gate_of(&PeerRelation::SharedClock, &arrival),
        ClockGate::RunStated
    );
    assert_eq!(
        gate_of(&PeerRelation::SharedClock, &unplaced),
        ClockGate::Stop {
            why: StopWhy::Placing,
            window_s: 0.0,
        }
    );
    assert_eq!(
        gate_of(&PeerRelation::Agree, &ON_SYSTEM_TIME),
        ClockGate::Run
    );
}

#[test]
fn a_stop_window_reaches_back_past_the_lag_and_the_own_line() {
    let basis = GateBasis {
        own_line_s: Some(90.0),
        lag_s: 2.08,
        ..ON_SYSTEM_TIME
    };
    let window = |rel| match gate_of(&rel, &basis) {
        ClockGate::Stop { window_s, .. } => window_s,
        ClockGate::Run | ClockGate::RunStated => panic!("running"),
    };
    let cross = PeerRelation::NotLocked {
        reason: NotLockedReason::CrossRate {
            ppm: 5.0,
            over: Seconds(40.0),
        },
    };
    assert!((window(cross) - 42.08).abs() < 1e-9);
    let own = PeerRelation::NotLocked {
        reason: NotLockedReason::OwnClock {
            rig: RigId(2),
            ppm: 5.6,
        },
    };
    assert!((window(own) - 92.08).abs() < 1e-9);
    assert!((window(PeerRelation::Measuring) - 2.08).abs() < 1e-9);
}

#[test]
fn a_pick_awaited_through_a_stop_is_still_asked_after_it() {
    let mut s = Sim::new(|t| if (100..130).contains(&t) { 5.0 } else { 0.0 });
    s.run_to(110);
    // An ambiguous finding came back before the clocks parted: tracking is paused.
    s.delay = DelayMode::AwaitingPick;
    s.run_to(400);
    assert_eq!(
        s.entry().relock.map(|r| r.outcome),
        Some(RelockOutcome::Ambiguous)
    );
}

#[test]
fn only_a_find_that_finds_the_delay_answers_find_it_again() {
    use ac2_proto::model::DelayArrival;
    use ac2_proto::units::{Db, Degrees};
    let c = DelayArrival {
        delay: Seconds(0.01),
        delay_samples: 480.0,
        level: Db(0.0),
        phase: Degrees(0.0),
        uncertainty_samples: 0.1,
        misfit: 0.0,
        refined: true,
    };
    let mut s = Sim::new(|t| if (100..130).contains(&t) { 5.0 } else { 0.0 });
    s.delay = DelayMode::Fixed;
    s.run_to(400);
    let outcome = |r: &mut Sim| r.entry().relock.map(|r| r.outcome);
    assert_eq!(outcome(&mut s), Some(RelockOutcome::FindAgain));
    s.tf.found(&DelayOutcome::NoEstimate {
        reasons: Vec::new(),
    });
    assert_eq!(outcome(&mut s), Some(RelockOutcome::FindAgain));
    s.tf.found(&DelayOutcome::Ambiguous {
        reasons: Vec::new(),
        ranked: vec![c, c],
        strongest: c,
    });
    assert_eq!(outcome(&mut s), Some(RelockOutcome::Ambiguous));
    s.tf.found(&DelayOutcome::Accepted {
        first: c,
        strongest: c,
    });
    assert_eq!(outcome(&mut s), None);
}

#[test]
fn a_tracked_rig_runs_and_its_stops_reach_back_past_the_unvouched_span() {
    let arrival = GateBasis {
        anchor: Some(Anchor::Arrival {
            reason: ArrivalReason::SystemClock,
        }),
        ..ON_SYSTEM_TIME
    };
    assert_eq!(gate_of(&PeerRelation::Tracked, &arrival), ClockGate::Run);
    let basis = GateBasis {
        lag_s: 2.08,
        unvouched_s: Some(31.5),
        ..ON_SYSTEM_TIME
    };
    assert_eq!(gate_of(&PeerRelation::Tracked, &basis), ClockGate::Run);
    for rel in [
        PeerRelation::Measuring,
        PeerRelation::CantTell {
            reason: CantTellReason::StampsStopped { rig: RigId(2) },
        },
        PeerRelation::NotLocked {
            reason: NotLockedReason::CrossRate {
                ppm: 1250.0,
                over: Seconds(40.0),
            },
        },
    ] {
        match gate_of(&rel, &basis) {
            ClockGate::Stop { window_s, .. } => assert!((window_s - 33.58).abs() < 1e-9),
            ClockGate::Run | ClockGate::RunStated => panic!("{rel:?} runs"),
        }
    }
}

#[test]
fn the_unvouched_reach_is_frozen_for_one_stop() {
    let mut frozen = BTreeMap::new();
    let rig = RigId(2);
    let t0 = Instant::now();
    let at = |s: f64| t0 + Duration::from_secs_f64(s);
    // Running: the figure as reported, nothing frozen.
    assert_eq!(
        frozen_reach(&mut frozen, rig, Some(0.6), true, at(0.0)),
        Some(0.6)
    );
    assert!(frozen.is_empty());
    // Into a stop: the cutoff instant is frozen while the stop lasts, so a figure growing
    // with the clock asks for the same reach and the gate stays equal.
    assert_eq!(
        frozen_reach(&mut frozen, rig, Some(30.0), false, at(1.0)),
        Some(30.0)
    );
    assert_eq!(
        frozen_reach(&mut frozen, rig, Some(31.0), false, at(2.0)),
        Some(30.0)
    );
    assert_eq!(
        frozen_reach(&mut frozen, rig, Some(32.0), false, at(3.0)),
        Some(30.0)
    );
    // Running again clears it; the next stop freezes afresh.
    assert_eq!(
        frozen_reach(&mut frozen, rig, Some(0.5), true, at(4.0)),
        Some(0.5)
    );
    assert_eq!(
        frozen_reach(&mut frozen, rig, Some(64.0), false, at(5.0)),
        Some(64.0)
    );
    // Not engaged: the reason's own span.
    assert_eq!(frozen_reach(&mut frozen, rig, None, false, at(6.0)), None);
    assert!(frozen.is_empty());
}

#[test]
fn a_deeper_reach_during_one_stop_refreezes_the_cutoff() {
    let mut frozen = BTreeMap::new();
    let rig = RigId(2);
    let t0 = Instant::now();
    let at = |s: f64| t0 + Duration::from_secs_f64(s);
    // A shallow stop at 8 s: 1.5 s back.
    assert_eq!(
        frozen_reach(&mut frozen, rig, Some(1.5), false, at(8.0)),
        Some(1.5)
    );
    // The figure grows with the clock: the same cutoff, no new gate.
    assert_eq!(
        frozen_reach(&mut frozen, rig, Some(5.5), false, at(12.0)),
        Some(1.5)
    );
    // At 21 s a re-acquire says 40 s are unvouched: back to -19 s, far before the frozen
    // 6.5 s; the stop must reach that far, so a new gate is sent.
    assert_eq!(
        frozen_reach(&mut frozen, rig, Some(40.0), false, at(21.0)),
        Some(40.0)
    );
    // And holds there while the figure grows with the clock again.
    assert_eq!(
        frozen_reach(&mut frozen, rig, Some(43.0), false, at(24.0)),
        Some(40.0)
    );
    // Less than a second deeper than the frozen instant: no new gate.
    assert_eq!(
        frozen_reach(&mut frozen, rig, Some(43.9), false, at(24.0)),
        Some(40.0)
    );
}

/// Under a stated clock nothing is measured that a restart of the source would stop: its
/// audio placed anew stops the transfer function by itself, and the relock asks for the
/// delay again. The first placing, and one seen while stopped, ask nothing.
#[test]
fn stated_audio_placed_anew_asks_for_the_delay() {
    let stated = PeerRelation::SharedClock;
    let now = Instant::now();
    let mut tf = CrossTf::new(RigId(2), RemoteSide::Measurement, 0);
    let run = gate_of(&stated, &ON_SYSTEM_TIME);
    assert!(!tf.placed_anew(Some(1), &stated), "not running yet");
    tf.judge(run, DelayMode::Fixed, now);
    assert!(!tf.placed_anew(Some(1), &stated));
    assert!(!tf.placed_anew(None, &stated), "no audio placed");
    assert!(!tf.placed_anew(Some(2), &PeerRelation::Tracked));
    assert!(tf.placed_anew(Some(3), &stated));
    let stop = ClockGate::Stop {
        why: StopWhy::Placing,
        window_s: 0.0,
    };
    assert_eq!(tf.judge(stop, DelayMode::Fixed, now), Some(stop));
    assert_eq!(tf.judge(run, DelayMode::Fixed, now), Some(run));
    let relock = tf.entry(MeasId(3), now).relock.expect("a relock");
    assert_eq!(relock.from, StopWhy::Placing);
    assert_eq!(relock.outcome, RelockOutcome::FindAgain);
}

/// A run analysing audio recorded whole is marked by what its evidence says of that audio,
/// not by the link or the audio going away after it, nor by audio placed anew since.
#[test]
fn only_the_clocks_mark_a_recording_that_is_complete() {
    let cant = |reason| PeerRelation::CantTell { reason };
    for rel in [
        cant(CantTellReason::NoAudio),
        cant(CantTellReason::LinkDown),
        PeerRelation::NotLocked {
            reason: NotLockedReason::OtherRate {
                theirs_hz: 96_000,
                ours_hz: 48_000,
            },
        },
        PeerRelation::Measuring,
        PeerRelation::SharedClock,
    ] {
        assert!(!tells_of_recorded(&rel), "{rel:?}");
    }
    for rel in [
        cant(CantTellReason::ClocksDisagree { by: Seconds(0.4) }),
        PeerRelation::NotLocked {
            reason: NotLockedReason::CrossRate {
                ppm: 5.0,
                over: Seconds(60.0),
            },
        },
    ] {
        assert!(tells_of_recorded(&rel), "{rel:?}");
    }
}

/// A sweep loses its clocks to a link that goes down while it plays, not once it is recorded
/// and only analysed; clocks found apart fail it either way.
#[test]
fn a_sweep_being_analysed_outlives_its_link() {
    let open = [RemoteInput {
        slot: 0,
        rig: RigId(2),
        rig_name: "far".into(),
        channel: 1,
    }];
    let run = |status| SweepRun {
        status,
        measurement_inputs: vec![open[0].stream_channel()],
        clocks_lost: Vec::new(),
        ..ac2_proto::samples::state().sweep.expect("a sample sweep")
    };
    let playing = || {
        run(SweepStatus::Playing {
            level: 1,
            repeat: 1,
        })
    };
    let lost = |run: &SweepRun, reason| {
        UnderWay::sweep(run).lost(&open, &[], &|_| Some(PeerRelation::CantTell { reason }))
    };
    let down = CantTellReason::LinkDown;
    let apart = CantTellReason::ClocksDisagree { by: Seconds(0.4) };
    assert_eq!(lost(&playing(), down), [RigId(2)]);
    assert_eq!(lost(&run(SweepStatus::Analysing), down), []);
    assert_eq!(lost(&run(SweepStatus::Analysing), apart), [RigId(2)]);
    // A second rig is found lost beside the one already said, once.
    let other = RemoteInput {
        slot: 1,
        rig: RigId(3),
        ..open[0].clone()
    };
    let mut both = playing();
    both.measurement_inputs.push(other.stream_channel());
    both.crosstalk_inputs = vec![other.stream_channel()];
    both.clocks_lost = vec![RigId(2)];
    let open = [open[0].clone(), other];
    let rel = |_| Some(PeerRelation::CantTell { reason: down });
    assert_eq!(UnderWay::sweep(&both).lost(&open, &[], &rel), [RigId(3)]);
}
