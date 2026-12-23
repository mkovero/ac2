use super::*;
use ac2_proto::model::{
    CalStatus, Clocks, CrossRigTransfer, CrossRule, CrossTfState, MinuteCount, NotCorrectedWhy,
    RemoteAudio, RemoteInputStatus, RemoteSide, RtcState, StampSpread, StandingStream, StopWhy,
    StrictReason, SystemClock, Tracking, WindowBound,
};
use ac2_proto::units::{MeasId, Seconds};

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
            averages: true,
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
    measure_across(r, rig, i).expect("a rig the state holds")
}

fn wait(why: &str) -> Across {
    Across::Wait { why: why.into() }
}

fn no(why: &str) -> Across {
    Across::No { why: why.into() }
}

fn cant(why: &str) -> Across {
    Across::CantTell { why: why.into() }
}

/// Each of the four answers in its words.
#[test]
fn each_answer_reads_as_one_line() {
    assert_eq!(across_text(&Across::Yes), "measure across: yes");
    assert_eq!(
        across_text(&wait("its clock being measured")),
        "measure across: wait · its clock being measured"
    );
    assert_eq!(
        across_text(&no("not followed")),
        "measure across: no · not followed"
    );
    assert_eq!(
        across_text(&cant("no replies from ac2pi")),
        "measure across: can't tell · no replies from ac2pi"
    );
}

/// The live rig as the page shows it closed: one line per rig, the followed free-running
/// clock one thing, never *not locked* beside it.
#[test]
fn the_live_rig_reads_at_a_glance() {
    let (r, i) = live();
    assert_eq!(
        rig_line(&r, PI, &i, Some(NOW)).as_deref(),
        Some("TRACKED +7.5 ppm, its clock followed · measure across: yes")
    );
    assert_eq!(
        rig_line(&r, KETUNKOLO, &i, Some(NOW)).as_deref(),
        Some(
            "measuring clocks… at most 7 min · measure across: no · \
             no audio from it"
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
    // Its replies missing, its audio still arriving: not since when it is gone.
    let link = |r: &RemoteState| {
        rig_details(r, PI, &i, &|_| Some("17:08".into()), Some(NOW))
            .into_iter()
            .find(|l| l.starts_with("link "))
            .expect("a link line")
    };
    let mut r = r;
    let pi = r.rigs.iter().position(|x| x.rig == PI).expect("pi");
    r.rigs[pi].link = RemoteLink::Unreachable { since: WallNs(1) };
    assert_eq!(link(&r), "link no replies, audio arrives · window 256 KiB");
    r.rigs[pi].bytes_per_s = 0.0;
    assert_eq!(link(&r), "link unreachable since 17:08 · window 256 KiB");
}

/// A stated shared clock is said by the row above the line: the line answers only whether
/// a measurement across runs, whether the audio's relation or the pairing holds the statement.
#[test]
fn a_stated_shared_clock_is_not_said_again_on_the_line() {
    let (mut r, i) = live();
    r.rigs[0].clock.relation = PeerRelation::SharedClock;
    r.rigs[0].clock.tracking = None;
    let line = rig_line(&r, PI, &i, Some(NOW)).expect("held");
    assert!(line.starts_with("measure across: "), "{line}");
    for p in &mut r.peers {
        p.shared_clock = true;
    }
    for rig in [PI, KETUNKOLO] {
        let line = rig_line(&r, rig, &i, Some(NOW)).expect("held");
        assert!(!line.contains(SHARED_CLOCK), "{line}");
    }
}

/// The details of a stated pair say what its clocks measure in one plain line, a false
/// statement's difference too; the line and its verdict stay the statement's.
#[test]
fn a_stated_pairs_details_say_the_measured_difference() {
    let (mut r, i) = live();
    r.standing.clear();
    let c = &mut r.rigs[0].clock;
    c.relation = PeerRelation::SharedClock;
    c.tracking = None;
    (c.ppm, c.span) = (Some(5.57), Some(Seconds(60.0)));
    let first = |r: &RemoteState| rig_details(r, PI, &i, &|_| None, Some(NOW))[0].clone();
    assert_eq!(
        first(&r),
        "one word clock as the operator states it; measured: it runs +5.57 ppm against this \
         rig over 60 s"
    );
    let line = rig_line(&r, PI, &i, Some(NOW)).expect("held");
    assert_eq!(line, "measure across: yes");
    r.rigs[0].clock.ppm = None;
    assert_eq!(
        first(&r),
        "one word clock as the operator states it; nothing measured"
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

/// The audio's relation decides, as the daemon's gate does: agreement on an input placed by
/// capture time, TRACKED always; audio still measured waits, saying for what in the servo's
/// own words; rates that differ are refused with the reason; every can't-tell is said so.
#[test]
fn the_audio_relation_answers() {
    let (mut r, i) = live();
    let mut with = |rel: PeerRelation, mode: Option<TrackingMode>| {
        r.rigs[0].clock.relation = rel;
        r.rigs[0].clock.tracking = mode.and_then(tracking);
        r.inputs[0].averages = matches!(rel, PeerRelation::Agree | PeerRelation::Tracked);
        across(&r, &i, PI)
    };
    assert_eq!(with(PeerRelation::Agree, None), Across::Yes);
    assert_eq!(with(PeerRelation::Tracked, None), Across::Yes);
    assert_eq!(
        with(PeerRelation::Measuring, None),
        wait("its clock being measured")
    );
    let servo = [
        (TrackingMode::Acquiring, "clock servo: acquiring its clock"),
        (
            TrackingMode::Deciding { rate_ppm: 0.8 },
            "clock servo: not tracked yet",
        ),
        (
            TrackingMode::NotTracked { rate_ppm: 0.4 },
            "clock servo: not tracked",
        ),
        (
            TrackingMode::NotTracked { rate_ppm: 1250.0 },
            "clock servo: not tracked: beyond the resampler's ±1000 ppm",
        ),
        (
            TrackingMode::Saturated { rate_ppm: 1250.0 },
            "clock servo: tracked but clamped at the resampler's ±1000 ppm",
        ),
        (
            TrackingMode::Tracking {
                rate_ppm: 7.5,
                phase_sd: Seconds(38e-6),
            },
            "clock servo: tracked",
        ),
        (
            TrackingMode::Coasting {
                rate_ppm: 7.5,
                phase_sd: Seconds(38e-6),
                since_stamp: Seconds(12.0),
            },
            "clock servo: no capture stamps for 12 s",
        ),
        (
            TrackingMode::SetAside { rate_ppm: 7.5 },
            "clock servo: stamps set aside",
        ),
    ];
    for (mode, why) in servo {
        assert_eq!(with(PeerRelation::Measuring, Some(mode)), wait(why));
    }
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
    let cant_tell = [
        (
            CantTellReason::SystemClockUnsynced {
                rig: PI,
                why: NotCorrectedWhy::Unsynchronised,
            },
            "its system time unsynchronised",
        ),
        (CantTellReason::LinkDown, "no replies from ac2pi"),
        (
            CantTellReason::StampsStepped { rig: PI },
            "its capture stamps jumped; set aside",
        ),
        (
            CantTellReason::ClocksAgreeAgain,
            "the system clocks agree again: inputs wait to re-anchor",
        ),
    ];
    for (reason, why) in cant_tell {
        assert_eq!(with(PeerRelation::CantTell { reason }, None), cant(why));
    }
    // Agreement on inputs still placed on arrival: by why. The joiner moves an input to
    // capture time by itself once a map is fitted or the clocks have agreed for its wait;
    // no capture times, or a system time not corrected, it never gets past by itself.
    r.rigs[0].clock.relation = PeerRelation::Agree;
    r.inputs[0].averages = false;
    let arrival = |reason| Some(Anchor::Arrival { reason });
    for (anchor, want) in [
        (None, wait("its inputs not yet placed")),
        (arrival(ArrivalReason::NoStampMap), wait("no clock map yet")),
        (
            arrival(ArrivalReason::ClocksDisagree { by: Seconds(0.01) }),
            wait("the system clocks agree again: inputs wait to re-anchor"),
        ),
        (
            arrival(ArrivalReason::NoCaptureStamps),
            no("its audio carries no capture times"),
        ),
        (
            arrival(ArrivalReason::SystemClock),
            no("a system time not corrected"),
        ),
    ] {
        r.inputs[0].anchor = anchor;
        assert_eq!(across(&r, &i, PI), want, "{anchor:?}");
    }
    // A rig the stream holds no input of: nothing to measure across.
    assert_eq!(across(&r, &[], PI), no(NO_AUDIO));
}

/// A rig seen by its levels alone is never measured across, whatever they say; their
/// verdict stays in the line's words, with the time left where the report bounds it and
/// none where it does not.
#[test]
fn a_levels_only_rig_says_its_verdict_and_no() {
    let (mut r, i) = live();
    let k = 1;
    let words = |r: &RemoteState, now| clocks_words(r, KETUNKOLO, now).expect("held");
    for rel in [
        PeerRelation::Agree,
        PeerRelation::Measuring,
        not_locked(3.9, 60.0),
        PeerRelation::CantTell {
            reason: CantTellReason::MarksKeepBreaking,
        },
    ] {
        r.standing[k].clock.relation = rel;
        assert_eq!(across(&r, &i, KETUNKOLO), no(NO_AUDIO), "{rel:?}");
    }
    r.standing[k].clock.relation = PeerRelation::Measuring;
    assert_eq!(words(&r, Some(NOW)), "measuring clocks… at most 7 min");
    // A count at its needed minutes: the verdict is due, no figure to give.
    r.standing[k].counting.as_mut().expect("counting").counted = 10;
    assert_eq!(words(&r, Some(NOW)), "measuring clocks…");
    // The ten-minute window filling under the unwidened rule: what is left of it.
    r.standing[k].counting = None;
    r.standing[k].marks_since = Some(ago(200));
    r.standing[k].rule = Some(CrossRule {
        strict: Some(StrictReason::SlowFilling),
        slow: None,
        ..rule()
    });
    assert_eq!(words(&r, Some(NOW)), "measuring clocks… at most 6 min 40 s");
    r.standing[k].rule = Some(CrossRule {
        strict: Some(StrictReason::AfterCantTell),
        slow: None,
        ..rule()
    });
    assert_eq!(words(&r, Some(NOW)), "measuring clocks… at most 6 min 40 s");
    // The daemon's time not known, or behind the marks' start: no age, no figure.
    assert_eq!(words(&r, None), "measuring clocks…");
    r.standing[k].marks_since = Some(WallNs(NOW.0 + 5_000_000_000));
    assert_eq!(words(&r, Some(NOW)), "measuring clocks…");
    // The ten-minute window holding the relation: it waits for a whole window read within,
    // which the marks' age does not bound.
    r.standing[k].rule = Some(CrossRule {
        strict: Some(StrictReason::SlowFilling),
        slow: None,
        slow_held: Some(ago(200)),
        ..rule()
    });
    r.standing[k].marks_since = Some(ago(200));
    assert_eq!(words(&r, Some(NOW)), "measuring clocks…");
    r.standing[k].counting = Some(MinuteCount {
        beyond: 3,
        counted: 3,
        needed: 10,
        bound_ppm: 12.8,
        enter_ppm: 11.5,
    });
    assert_eq!(words(&r, Some(NOW)), "measuring clocks…");
    r.standing[k].counting = None;
    r.standing[k].rule = Some(CrossRule {
        strict: Some(StrictReason::SlowFilling),
        slow: None,
        ..rule()
    });
    // Past a whole window with the rule still strict: the report says no more.
    r.standing[k].marks_since = Some(ago(700));
    assert_eq!(words(&r, Some(NOW)), "measuring clocks…");
    // No rule in force: nothing bounds the wait.
    r.standing[k].rule = None;
    r.standing[k].marks_since = Some(ago(30));
    assert_eq!(words(&r, Some(NOW)), "measuring clocks…");
    // A verdict reached: its words, no time.
    r.standing[k].clock.relation = PeerRelation::Agree;
    assert_eq!(words(&r, Some(NOW)), "clocks agree");
    // A can't-tell says what it lacks among the details.
    r.standing[k].clock.relation = PeerRelation::CantTell {
        reason: CantTellReason::MarksKeepBreaking,
    };
    assert_eq!(words(&r, Some(NOW)), "CLOCKS: CAN'T TELL");
    assert_eq!(
        rig_details(&r, KETUNKOLO, &i, &|_| None, Some(NOW))[0],
        "can't tell: its timing keeps breaking off"
    );
    assert_eq!(measure_across(&r, RigId(9), &i), None);
}

/// *Yes* exactly where the daemon says a transfer function averages on at least one of the
/// rig's inputs, whatever the relation and the placing of two inputs; a measurement's own
/// state (stopped, its audio late) never changes the rig's answer.
#[test]
fn yes_exactly_where_the_gate_runs_on_one_input() {
    let relations = [
        PeerRelation::Agree,
        PeerRelation::SharedClock,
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
    let transfers = [
        None,
        Some((CrossTfState::Running, true)),
        Some((
            CrossTfState::Stopped {
                why: StopWhy::Measuring,
                held: false,
            },
            false,
        )),
        Some((
            CrossTfState::Stopped {
                why: StopWhy::NotLocked,
                held: true,
            },
            false,
        )),
        Some((
            CrossTfState::Stopped {
                why: StopWhy::CantTell,
                held: false,
            },
            false,
        )),
    ];
    let (mut base, mut i) = live();
    let mut second = base.inputs[0].clone();
    second.slot = 1;
    base.inputs.push(second);
    i.push(RemoteInput {
        slot: 1,
        rig: PI,
        rig_name: "ac2pi".into(),
        channel: 1,
    });
    let (mut yes, mut not) = (0, 0);
    for rel in relations {
        for a in anchors {
            for (b, runs) in anchors.into_iter().flat_map(|b| [(b, false), (b, true)]) {
                let mut r = base.clone();
                r.rigs[0].clock.relation = rel;
                r.inputs[0].anchor = a;
                r.inputs[1].anchor = b;
                r.inputs[0].averages = false;
                r.inputs[1].averages = runs;
                let bare = across(&r, &i, PI);
                assert_eq!(bare == Across::Yes, runs, "{rel:?} placed {a:?}, {b:?}");
                if runs {
                    yes += 1
                } else {
                    not += 1
                }
                for t in transfers {
                    r.transfers = t
                        .map(|(state, late)| CrossRigTransfer {
                            meas: MeasId(3),
                            rig: PI,
                            side: RemoteSide::Measurement,
                            state,
                            anchor: Some(ac2_proto::model::Anchor::SystemTime),
                            relock: None,
                            slip: None,
                            gaps: None,
                            delay_drift: None,
                            late,
                        })
                        .into_iter()
                        .collect();
                    assert_eq!(across(&r, &i, PI), bare, "{rel:?} with {t:?}");
                }
            }
        }
    }
    assert!(yes > 0 && not > 0);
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
    // A figure says its window, as every rate figure does.
    let measured = Clocks {
        capture: Some(ac2_proto::model::DeviceClock {
            device: ac2_proto::model::DeviceId("system".into()),
            rate: ac2_proto::model::SampleClock::Measured {
                ppm: 1.2,
                span: Seconds(59.9),
                against: ac2_proto::model::ClockBasis::SystemClock,
            },
        }),
        ..ok
    };
    assert_eq!(
        crate::clock::this_rig_details(&measured)[0],
        "sample clock +1 ppm against the system clock over the last 60 s"
    );
    // The line's hover: one short line.
    let tip = crate::clock::TRUST_TIP;
    assert!(tip.chars().count() <= 80 && !tip.contains('\n'), "{tip}");
}

/// A tracked rig answers *yes* whatever its servo does, so a servo not simply tracking is
/// said in the line's words beside it.
#[test]
fn a_tracked_rig_says_its_servo_beside_yes() {
    let (mut r, i) = live();
    let line = |r: &RemoteState| rig_line(r, PI, &i, Some(NOW)).expect("held");
    assert_eq!(
        line(&r),
        "TRACKED +7.5 ppm, its clock followed · measure across: yes"
    );
    for (mode, said) in [
        (
            TrackingMode::Coasting {
                rate_ppm: 7.5,
                phase_sd: Seconds(38e-6),
                since_stamp: Seconds(12.0),
            },
            "no capture stamps for 12 s",
        ),
        (TrackingMode::SetAside { rate_ppm: 7.5 }, "stamps set aside"),
        (
            TrackingMode::Saturated { rate_ppm: 1250.0 },
            "tracked but clamped at the resampler's ±1000 ppm",
        ),
        (TrackingMode::Acquiring, "acquiring its clock"),
    ] {
        r.rigs[0].clock.tracking = tracking(mode);
        assert_eq!(across(&r, &i, PI), Across::Yes, "{mode:?}");
        let l = line(&r);
        assert!(
            l.contains(&format!(
                "its clock followed · {said} · measure across: yes"
            )),
            "{l}"
        );
    }
}

/// The levels flag a disagreement only where both sides hold a verdict and the two cannot
/// both hold, the same in either order; a followed free-running rig is no disagreement.
#[test]
fn levels_disagree_only_where_two_verdicts_cannot_both_hold() {
    let (mut r, _) = live();
    let k = 0;
    let rels = [
        PeerRelation::Agree,
        PeerRelation::Tracked,
        PeerRelation::Measuring,
        not_locked(7.6, 600.0),
        PeerRelation::CantTell {
            reason: CantTellReason::MarksKeepBreaking,
        },
    ];
    let disagree = |a: &PeerRelation, b: &PeerRelation| {
        matches!(
            (a, b),
            (
                PeerRelation::Agree,
                PeerRelation::Tracked | PeerRelation::NotLocked { .. }
            ) | (
                PeerRelation::Tracked | PeerRelation::NotLocked { .. },
                PeerRelation::Agree
            )
        )
    };
    for audio in rels {
        for levels in rels {
            r.rigs[0].clock.relation = audio;
            r.standing[k].clock.relation = levels;
            let said = levels_disagree(&r, PI);
            assert_eq!(
                said.is_some(),
                disagree(&audio, &levels),
                "{audio:?} {levels:?}"
            );
            // The same pair the other way round reads the same.
            r.rigs[0].clock.relation = levels;
            r.standing[k].clock.relation = audio;
            assert_eq!(
                levels_disagree(&r, PI).is_some(),
                said.is_some(),
                "{levels:?} {audio:?}"
            );
        }
    }
    r.rigs[0].clock.relation = PeerRelation::NotLocked {
        reason: NotLockedReason::OwnClock { rig: PI, ppm: 7.6 },
    };
    r.standing[k].clock.relation = PeerRelation::Agree;
    assert_eq!(
        levels_disagree(&r, PI).as_deref(),
        Some("levels: clocks agree")
    );
    // Another nominal rate is never followed: beside tracked it cannot hold, either way.
    let other_rate = PeerRelation::NotLocked {
        reason: NotLockedReason::OtherRate {
            theirs_hz: 44_100,
            ours_hz: 48_000,
        },
    };
    for (audio, levels) in [
        (PeerRelation::Tracked, other_rate),
        (other_rate, PeerRelation::Tracked),
    ] {
        r.rigs[0].clock.relation = audio;
        r.standing[k].clock.relation = levels;
        assert!(levels_disagree(&r, PI).is_some(), "{audio:?} {levels:?}");
    }
}
