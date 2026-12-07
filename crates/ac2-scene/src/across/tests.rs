use super::*;
use ac2_proto::model::{
    CalStatus, Clocks, CrossRigTransfer, CrossRule, MinuteCount, NotCorrectedWhy, RemoteAudio,
    RemoteInputStatus, RemoteSide, RtcState, StampSpread, StandingStream, SystemClock, Tracking,
    WindowBound,
};
use ac2_proto::units::MeasId;

const PI: RigId = RigId(2);
const KETUNKOLO: RigId = RigId(3);
/// The reporting daemon's wall time.
const NOW: WallNs = WallNs(1_790_000_000_000_000_000);

fn ago(s: u64) -> WallNs {
    WallNs(NOW.0 - s * 1_000_000_000)
}

fn clock(relation: PeerRelation) -> PeerClock {
    PeerClock {
        relation,
        ppm: None,
        span: None,
        last_change: None,
        tracking: None,
    }
}

fn tracking(mode: TrackingMode) -> Option<Tracking> {
    Some(Tracking {
        mode,
        reacquired: 0,
        spread: StampSpread::NotMeasured {
            taken: Seconds(176e-6),
        },
        step_bound: Some(Seconds(439e-6)),
        lag: Some(Seconds(272e-6)),
    })
}

fn not_locked(ppm: f64, over: f64) -> PeerRelation {
    PeerRelation::NotLocked {
        reason: NotLockedReason::CrossRate {
            ppm,
            over: Seconds(over),
        },
    }
}

fn rule() -> CrossRule {
    CrossRule {
        short: WindowBound {
            span: Seconds(40.0),
            bound_ppm: 19.7,
        },
        long: WindowBound {
            span: Seconds(60.0),
            bound_ppm: 13.2,
        },
        slow: Some(WindowBound {
            span: Seconds(600.0),
            bound_ppm: 2.0,
        }),
        spread: StampSpread::Measured {
            spread: Seconds(179e-6),
        },
        strict: None,
        slow_held: None,
    }
}

fn standing(rig: RigId, name: &str, relation: PeerRelation) -> StandingRig {
    StandingRig {
        rig,
        name: name.into(),
        link: RemoteLink::Up,
        stream: Some(StandingStream {
            sample_rate_hz: 96_000,
            channels: (0..8).collect(),
        }),
        clock: clock(relation),
        marks_since: Some(ago(4020)),
        counting: None,
        rule: Some(rule()),
    }
}

/// The live rig's state: ac2pi's free-running mic followed by the servo (its levels read
/// not locked over the ten-minute window), ketunkolo seen by its levels, its minutes counted.
fn live() -> (RemoteState, Vec<RemoteInput>) {
    let mut pi = clock(PeerRelation::Tracked);
    pi.tracking = tracking(TrackingMode::Tracking {
        rate_ppm: 7.5,
        phase_sd: Seconds(38e-6),
    });
    pi.last_change = Some(ago(600));
    let mut pi_levels = standing(PI, "ac2pi", not_locked(7.6, 600.0));
    pi_levels.stream = Some(StandingStream {
        sample_rate_hz: 96_000,
        channels: vec![0],
    });
    pi_levels.rule = Some(CrossRule {
        slow_held: Some(ago(3450)),
        ..rule()
    });
    let mut k = standing(KETUNKOLO, "ketunkolo", PeerRelation::Measuring);
    k.clock.ppm = Some(3.85);
    k.clock.span = Some(Seconds(60.0));
    k.counting = Some(MinuteCount {
        beyond: 3,
        counted: 3,
        needed: 10,
        bound_ppm: 12.8,
        enter_ppm: 11.5,
    });
    let r = RemoteState {
        rigs: vec![RemoteRig {
            rig: PI,
            name: "ac2pi".into(),
            link: RemoteLink::Up,
            clock: pi,
            bytes_per_s: 412_500.0,
            window: 262_144,
        }],
        inputs: vec![RemoteInputStatus {
            slot: 0,
            audio: RemoteAudio::Streaming,
            anchor: Some(Anchor::SystemTime),
            late_frames: 2,
            late_frames_hour: 2,
            slips: 0,
            last_slip: None,
            arrival_margin: Some(Seconds(0.0022)),
            setup: None,
            cal_status: CalStatus::Uncalibrated,
            calibration: None,
            curve: None,
        }],
        link_offset: Some(Seconds(0.016)),
        standing: vec![pi_levels, k],
        ..RemoteState::default()
    };
    let inputs = vec![RemoteInput {
        slot: 0,
        rig: PI,
        rig_name: "ac2pi".into(),
        channel: 0,
    }];
    (r, inputs)
}

fn across(r: &RemoteState, i: &[RemoteInput], rig: RigId) -> Across {
    measure_across(r, rig, i, Some(NOW)).expect("a rig the state holds")
}

fn wait(left: Option<f64>, why: &str) -> Across {
    Across::Wait {
        left: left.map(Seconds),
        why: why.into(),
    }
}

fn no(why: &str) -> Across {
    Across::No { why: why.into() }
}

/// Every answer in its words: a wait with a time says it as a bound on the verdict.
#[test]
fn each_answer_reads_as_one_line() {
    assert_eq!(across_text(&Across::Yes), "measure across: yes");
    assert_eq!(
        across_text(&wait(Some(420.0), "minutes counted toward a verdict")),
        "measure across: wait · at most 7 min"
    );
    assert_eq!(
        across_text(&wait(Some(400.0), "the ten-minute window filling")),
        "measure across: wait · at most 6 min 40 s"
    );
    assert_eq!(
        across_text(&wait(None, "less than a minute of audio")),
        "measure across: wait · less than a minute of audio"
    );
    assert_eq!(
        across_text(&no("not followed")),
        "measure across: no · not followed"
    );
}

/// The live rig as the page shows it closed: one line per rig, the followed free-running
/// clock one thing, never *not locked* beside it.
#[test]
fn the_live_rig_reads_at_a_glance() {
    let (r, i) = live();
    assert_eq!(
        rig_line(&r, PI, &i, Some(NOW)).as_deref(),
        Some("ac2pi: TRACKED +7.5 ppm, its clock followed · measure across: yes")
    );
    assert_eq!(
        rig_line(&r, KETUNKOLO, &i, Some(NOW)).as_deref(),
        Some(
            "ketunkolo: measuring clocks… · levels only · measure across: wait · at most \
             7 min"
        )
    );
    let details = rig_details(&r, PI, &i, &|_| Some("17:08".into()), Some(NOW));
    assert_eq!(
        details,
        [
            "its audio resampled onto this rig's clock from capture stamps; phase over \
             minutes about 38 µs rms (137° at 10 kHz)",
            "clock servo: 0 re-acquired",
            "clock servo: its stamps scatter not measured yet, taken as ±176 µs · a stamp \
             beyond ±439 µs counts toward a step · placed audio up to 272 µs off the stamps' \
             line",
            "last change 17:08",
            "link up, 3.3 Mbit/s · window 256 KiB",
            "arrival margin 2.2 ms",
            "levels: it runs +7.6 ppm against this rig over 600 s",
            "marks for 1 h 07 min",
            "rule ±19.7 ppm over 40 s, ±13.2 ppm over 60 s, ±2.0 ppm over 10 min · 10 min \
             window read beyond ±2.0 ppm: not locked held for 57 min 30 s, until it reads \
             within for a whole window · marks scatter ±179 µs",
        ]
    );
    for l in details
        .iter()
        .chain(&[rig_line(&r, PI, &i, Some(NOW)).unwrap_or_default()])
    {
        assert!(!l.contains("NOT LOCKED"), "{l}");
    }
    // A phase re-acquire after a gap: still tracked, the samples placed anew.
    let mut again = r.clone();
    again.rigs[0].clock.tracking = tracking(TrackingMode::Acquiring);
    assert_eq!(
        rig_details(&again, PI, &i, &|_| None, Some(NOW))[0],
        "placing its samples again from its stamps"
    );
    assert_eq!(
        rig_details(&r, KETUNKOLO, &i, &|_| None, Some(NOW)),
        [
            "it runs +3.85 ppm against this rig over 60 s",
            "beyond 12.8 ppm across or 2.0 own for 3 min running · a verdict at 10, agree \
             after 2 min below 11.5 across, 1.8 own",
            "marks for 1 h 07 min",
            "rule ±19.7 ppm over 40 s, ±13.2 ppm over 60 s, ±2.0 ppm over 10 min · marks \
             scatter ±179 µs",
            "96 kHz, 8 inputs",
            "link up",
            "from the rigs' level frames",
        ]
    );
}

/// The details hold each fact once, and none the rig's line already says.
#[test]
fn the_details_say_each_fact_once() {
    let (r, i) = live();
    for rig in [PI, KETUNKOLO] {
        let line = rig_line(&r, rig, &i, Some(NOW)).expect("a line");
        let facts: Vec<String> = rig_details(&r, rig, &i, &|_| Some("17:08".into()), Some(NOW))
            .iter()
            .flat_map(|l| l.split(" · ").map(str::to_owned).collect::<Vec<_>>())
            .collect();
        for (k, f) in facts.iter().enumerate() {
            assert!(!facts[..k].contains(f), "{f} said twice");
            assert!(!line.contains(f.as_str()), "{f} is the line's already");
        }
    }
}

/// The audio's relation decides, as the daemon's gate does: agreement only with every input
/// placed by capture time, TRACKED always; a measurement still measured waits, saying for
/// what; rates that differ are refused with the reason.
#[test]
fn the_audio_relation_answers() {
    let (mut r, i) = live();
    let mut with = |rel: PeerRelation, mode: Option<TrackingMode>| {
        r.rigs[0].clock.relation = rel;
        r.rigs[0].clock.tracking = mode.and_then(tracking);
        across(&r, &i, PI)
    };
    assert_eq!(with(PeerRelation::Agree, None), Across::Yes);
    assert_eq!(
        with(PeerRelation::Measuring, None),
        wait(None, "less than a minute of audio")
    );
    assert_eq!(
        with(PeerRelation::Measuring, Some(TrackingMode::Acquiring)),
        wait(None, "the clock servo acquiring its clock")
    );
    assert_eq!(
        with(
            PeerRelation::Measuring,
            Some(TrackingMode::Deciding { rate_ppm: 0.8 })
        ),
        wait(None, "the clock servo deciding whether to follow it")
    );
    assert_eq!(
        with(
            not_locked(1250.0, 60.0),
            Some(TrackingMode::NotTracked { rate_ppm: 1250.0 })
        ),
        no("not followed")
    );
    assert_eq!(
        with(
            PeerRelation::NotLocked {
                reason: NotLockedReason::OtherRate {
                    theirs_hz: 48_000,
                    ours_hz: 96_000
                }
            },
            None
        ),
        no("it runs 48 kHz, this rig 96 kHz")
    );
    assert_eq!(
        with(
            PeerRelation::CantTell {
                reason: CantTellReason::SystemClockUnsynced {
                    rig: PI,
                    why: NotCorrectedWhy::Unsynchronised
                }
            },
            None
        ),
        no("can't tell: its system time unsynchronised")
    );
    assert_eq!(
        with(
            PeerRelation::CantTell {
                reason: CantTellReason::LinkDown
            },
            None
        ),
        no("can't tell: no link to ac2pi")
    );
    assert_eq!(
        with(
            PeerRelation::CantTell {
                reason: CantTellReason::StampsStepped { rig: PI }
            },
            None
        ),
        wait(None, "can't tell: its capture stamps jumped; set aside")
    );
    assert_eq!(
        with(
            PeerRelation::CantTell {
                reason: CantTellReason::ClocksAgreeAgain
            },
            None
        ),
        wait(
            None,
            "can't tell: the system clocks agree again: inputs wait to re-anchor"
        )
    );
    // Agreement on an input still placed on arrival: the joiner moves it to capture time.
    r.inputs[0].anchor = Some(Anchor::Arrival {
        reason: ac2_proto::model::ArrivalReason::NoStampMap,
    });
    r.rigs[0].clock.relation = PeerRelation::Agree;
    assert_eq!(
        across(&r, &i, PI),
        wait(
            None,
            "its inputs placed on arrival, not yet by capture time"
        )
    );
}

/// A rig seen by its levels alone: the time left where the report tells it (minutes still
/// to count, the ten-minute window still filling), none invented where it does not.
#[test]
fn the_levels_answer_with_the_time_left_they_tell() {
    let (mut r, i) = live();
    let k = 1;
    assert_eq!(
        across(&r, &i, KETUNKOLO),
        wait(Some(420.0), "minutes counted toward a verdict")
    );
    r.standing[k].counting = None;
    r.standing[k].marks_since = Some(ago(200));
    r.standing[k].rule = Some(CrossRule {
        strict: Some(StrictReason::SlowFilling),
        slow: None,
        ..rule()
    });
    assert_eq!(
        across(&r, &i, KETUNKOLO),
        wait(Some(400.0), "the ten-minute window filling")
    );
    // The daemon's time not known: no age, so no time left.
    assert_eq!(
        measure_across(&r, KETUNKOLO, &i, None),
        Some(wait(None, "less than a minute of marks"))
    );
    r.standing[k].rule = None;
    assert_eq!(
        across(&r, &i, KETUNKOLO),
        wait(None, "less than a minute of marks")
    );
    r.standing[k].clock.relation = PeerRelation::Agree;
    assert_eq!(across(&r, &i, KETUNKOLO), Across::Yes);
    r.standing[k].clock.relation = not_locked(3.9, 60.0);
    assert_eq!(
        across(&r, &i, KETUNKOLO),
        no("not followed: no audio taken from it")
    );
    // Held by the ten-minute window with its figure back within: the hold ends by itself,
    // when is not on the wire.
    r.standing[k].clock.relation = not_locked(1.2, 600.0);
    r.standing[k].rule = Some(CrossRule {
        slow_held: Some(ago(300)),
        ..rule()
    });
    assert_eq!(
        across(&r, &i, KETUNKOLO),
        wait(
            None,
            "held until the ten-minute window reads within for a whole window"
        )
    );
    r.standing[k].clock.relation = PeerRelation::CantTell {
        reason: CantTellReason::MarksKeepBreaking,
    };
    assert_eq!(
        across(&r, &i, KETUNKOLO),
        no("can't tell: its timing keeps breaking off")
    );
    assert_eq!(measure_across(&r, RigId(9), &i, Some(NOW)), None);
}

/// The answer is never *yes* where the cross-rig banner says a transfer function on that rig
/// is stopped, nor where the daemon's gate would not run one: agreement on audio placed by
/// capture time, or TRACKED.
#[test]
fn yes_only_where_the_daemon_runs_it() {
    let relations = [
        PeerRelation::Agree,
        PeerRelation::Tracked,
        PeerRelation::Measuring,
        not_locked(5.6, 40.0),
        PeerRelation::NotLocked {
            reason: NotLockedReason::OwnClock { rig: PI, ppm: 5.6 },
        },
        PeerRelation::CantTell {
            reason: CantTellReason::NoAudio,
        },
        PeerRelation::CantTell {
            reason: CantTellReason::StampsStepped { rig: PI },
        },
    ];
    let anchors = [
        Some(Anchor::SystemTime),
        Some(Anchor::Arrival {
            reason: ac2_proto::model::ArrivalReason::NoCaptureStamps,
        }),
        None,
    ];
    let states = [
        None,
        Some(CrossTfState::Running),
        Some(CrossTfState::Stopped {
            why: StopWhy::Measuring,
            held: false,
        }),
        Some(CrossTfState::Stopped {
            why: StopWhy::NotLocked,
            held: true,
        }),
        Some(CrossTfState::Stopped {
            why: StopWhy::CantTell,
            held: false,
        }),
    ];
    let (base, i) = live();
    let mut yes = 0;
    for rel in relations {
        for anchor in anchors {
            for state in states {
                let mut r = base.clone();
                r.rigs[0].clock.relation = rel;
                r.inputs[0].anchor = anchor;
                r.transfers = state
                    .map(|state| CrossRigTransfer {
                        meas: MeasId(3),
                        rig: PI,
                        side: RemoteSide::Measurement,
                        state,
                        relock: None,
                        slip: None,
                        delay_drift: None,
                        late: false,
                    })
                    .into_iter()
                    .collect();
                if across(&r, &i, PI) != Across::Yes {
                    continue;
                }
                yes += 1;
                let gate = match rel {
                    PeerRelation::Agree => anchor == Some(Anchor::SystemTime),
                    PeerRelation::Tracked => true,
                    _ => false,
                };
                assert!(gate, "yes on {rel:?} placed {anchor:?}");
                for x in &r.transfers {
                    assert_eq!(crate::cross_rig::stop_verdict(x), None, "{rel:?} {x:?}");
                    assert_eq!(crate::cross_rig::banner("TF 3", x, &r, "pupu"), None);
                }
            }
        }
    }
    assert!(yes > 0);
}

fn clocks(system: SystemClock) -> Clocks {
    Clocks {
        system,
        capture: None,
        stamp_map: None,
        stamp_watch: None,
        rtc: RtcState::Valid,
    }
}

/// This rig in one line: fine, or the one reason; the details say the rest, the system
/// time's state not again.
#[test]
fn this_rig_reads_in_one_line() {
    let ok = clocks(SystemClock::Synced { maxerror_us: 3500 });
    assert_eq!(
        crate::clock::this_rig_line(&ok),
        "ok · system time corrected"
    );
    assert_eq!(
        crate::clock::this_rig_details(&ok),
        ["no audio open", "system time OS bound ±3.5 ms",]
    );
    assert_eq!(
        crate::clock::power_cut_line(&ok),
        "board clock agrees · Leq windows carry across a power cut"
    );
    let unsynced = clocks(SystemClock::Unsynced {
        maxerror_us: 16_000_000,
    });
    assert_eq!(
        crate::clock::this_rig_line(&unsynced),
        "system time not corrected (unsynchronised)"
    );
    assert_eq!(
        crate::clock::this_rig_line(&clocks(SystemClock::NotStated)),
        "system time not stated by this OS"
    );
    assert_eq!(
        crate::clock::this_rig_details(&clocks(SystemClock::NotStated)),
        ["no audio open"]
    );
}
