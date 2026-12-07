use super::*;
use ac2_proto::model::{CalStatus, NotCorrectedWhy, PeerClock, RemoteInputStatus};
use ac2_proto::units::Seconds;

fn state(relation: PeerRelation, audio: RemoteAudio) -> (RemoteState, Vec<RemoteInput>) {
    let rig = RigId(2);
    let r = RemoteState {
        peers: Vec::new(),
        rigs: vec![RemoteRig {
            rig,
            name: "ketunkolo".into(),
            link: RemoteLink::Up,
            clock: PeerClock {
                relation,
                ppm: None,
                span: None,
                last_change: None,
                tracking: None,
            },
            bytes_per_s: 390_000.0,
            window: 262_144,
        }],
        inputs: vec![RemoteInputStatus {
            slot: 0,
            audio,
            anchor: Some(Anchor::SystemTime),
            late_frames: 0,
            late_frames_hour: 0,
            slips: 0,
            last_slip: None,
            arrival_margin: None,
            setup: None,
            cal_status: CalStatus::Uncalibrated,
            calibration: None,
            curve: None,
        }],
        link_offset: Some(Seconds(0.01)),
        transfers: Vec::new(),
        standing: Vec::new(),
    };
    let inputs = vec![RemoteInput {
        slot: 0,
        rig,
        rig_name: "ketunkolo".into(),
        channel: 0,
    }];
    (r, inputs)
}

#[test]
fn locked_rigs_read_as_agreeing_with_the_link_and_the_input() {
    let (r, i) = state(PeerRelation::Agree, RemoteAudio::Streaming);
    assert_eq!(
        relation_text(&r, "ketunkolo", &r.rigs[0].clock),
        "clocks agree"
    );
    assert_eq!(link_text(&r.rigs[0]), "up, 3.1 Mbit/s");
    let s = input_state(&r, &i[0], &|_| None);
    assert_eq!(
        s.text,
        "streaming, by capture time · 0 late in the last hour · 0 slips"
    );
    assert_eq!(s.tone, InputTone::Plain);
}

#[test]
fn problems_are_said_in_words() {
    let (r, i) = state(
        PeerRelation::NotLocked {
            reason: NotLockedReason::CrossRate {
                ppm: 5.6,
                over: Seconds(40.0),
            },
        },
        RemoteAudio::RateMismatch {
            theirs_hz: 48_000,
            ours_hz: 96_000,
        },
    );
    assert_eq!(
        relation_text(&r, "ketunkolo", &r.rigs[0].clock),
        "CLOCKS NOT LOCKED: ketunkolo runs +5.6 ppm against this rig over 40 s"
    );
    let s = input_state(&r, &i[0], &|_| None);
    assert!(
        s.text.contains("ketunkolo runs 48 kHz, this rig 96 kHz"),
        "{s:?}"
    );
    assert_eq!(s.tone, InputTone::Fault);
    let (r, _) = state(
        PeerRelation::CantTell {
            reason: CantTellReason::SystemClockUnsynced {
                rig: RigId(2),
                why: NotCorrectedWhy::Unsynchronised,
            },
        },
        RemoteAudio::Streaming,
    );
    assert_eq!(
        relation_text(&r, "ketunkolo", &r.rigs[0].clock),
        "CLOCKS: CAN'T TELL (ketunkolo's system clock unsynchronised)"
    );
}

#[test]
fn an_input_whose_rig_is_down_says_so_with_since_when() {
    let at = |t: WallNs| Some(format!("t{}", t.0));
    let (mut r, i) = state(PeerRelation::Measuring, RemoteAudio::Streaming);
    r.rigs[0].link = RemoteLink::Unreachable { since: WallNs(7) };
    let s = input_state(&r, &i[0], &at);
    assert_eq!(s.text, "no audio from ketunkolo (unreachable since t7)");
    assert_eq!(s.tone, InputTone::Fault);
    r.rigs[0].link = RemoteLink::KeyChanged;
    assert_eq!(
        input_state(&r, &i[0], &at).text,
        "ketunkolo's key changed: pair the rigs again from the app"
    );
    r.rigs[0].link = RemoteLink::NotAdmitted;
    assert!(
        input_state(&r, &i[0], &at)
            .text
            .contains("ketunkolo has not admitted this rig")
    );
    r.rigs[0].link = RemoteLink::NetworkOff;
    let s = input_state(&r, &i[0], &at);
    assert_eq!(
        s.text,
        "no audio from ketunkolo: ketunkolo turned its network off and is not heard since (turn \
         it on there)"
    );
    // Turned off on purpose: said as a warning, not a fault.
    assert_eq!(s.tone, InputTone::Warn);
    assert_eq!(
        link_text(&r.rigs[0]),
        "ketunkolo turned its network off; not heard since"
    );
    let (r, i) = state(PeerRelation::Measuring, RemoteAudio::NotCaptured);
    let s = input_state(&r, &i[0], &at);
    assert!(
        s.text
            .starts_with("ketunkolo does not capture in 1 (open it there)"),
        "{s:?}"
    );
    assert!(s.tone.is_problem());
    // Unknown to the remote state (not answered yet): the stream's name for it.
    let (mut r, i) = state(PeerRelation::Measuring, RemoteAudio::Streaming);
    r.rigs.clear();
    r.inputs.clear();
    assert_eq!(input_state(&r, &i[0], &at).text, "waiting for ketunkolo");
}

#[test]
fn the_connection_block_has_the_relation_the_link_and_the_audio() {
    let at = |_: WallNs| Some("19:20".to_owned());
    let (mut r, i) = state(PeerRelation::Agree, RemoteAudio::Streaming);
    r.rigs[0].clock.ppm = Some(0.0);
    r.rigs[0].clock.span = Some(Seconds(60.0));
    r.rigs[0].clock.last_change = Some(WallNs(1));
    r.inputs[0].late_frames_hour = 2;
    r.inputs[0].slips = 1;
    r.inputs[0].arrival_margin = Some(Seconds(0.0042));
    assert_eq!(
        rig_block(&r, &r.rigs[0], &i, &at),
        vec![
            "ketunkolo: clocks agree: 0.0 ppm over the last 60 s, both system clocks \
             synced; a lock is not proven below 2 ppm",
            "last change 19:20",
            "link up, 3.1 Mbit/s · window 256 KiB",
            "10 ms link offset · 2 late in the last hour · 1 slip · arrival margin \
             4.2 ms",
        ]
    );
}

#[test]
fn the_short_relation_says_the_verdict_and_a_figure_once() {
    let c = |relation, ppm: Option<f64>| PeerClock {
        relation,
        ppm,
        span: ppm.map(|_| Seconds(60.0)),
        last_change: None,
        tracking: None,
    };
    let not_locked = |reason| PeerRelation::NotLocked { reason };
    assert_eq!(
        clock_short("k", &c(PeerRelation::Agree, Some(0.03)), 2),
        "clocks agree · +0.03 ppm over 60 s"
    );
    assert_eq!(
        clock_short("k", &c(PeerRelation::Measuring, Some(-0.69)), 2),
        "measuring clocks… · −0.69 ppm over 60 s"
    );
    assert_eq!(
        clock_short("k", &c(PeerRelation::Measuring, None), 1),
        "measuring clocks…"
    );
    // A not-locked verdict states its own figure; the clock's is another window's.
    assert_eq!(
        clock_short(
            "k",
            &c(
                not_locked(NotLockedReason::OwnClock {
                    rig: RigId(2),
                    ppm: 7.8
                }),
                Some(7.6)
            ),
            1
        ),
        "CLOCKS NOT LOCKED +7.8 ppm"
    );
    assert_eq!(
        relation_short(
            "k",
            &not_locked(NotLockedReason::CrossRate {
                ppm: -5.6,
                over: Seconds(40.0)
            })
        ),
        "CLOCKS NOT LOCKED −5.6 ppm"
    );
    assert_eq!(
        relation_short(
            "k",
            &not_locked(NotLockedReason::OtherRate {
                theirs_hz: 48_000,
                ours_hz: 96_000
            })
        ),
        format!("CLOCKS NOT LOCKED: {}", other_rate("k", 48_000, 96_000))
    );
    assert_eq!(
        relation_short(
            "k",
            &PeerRelation::CantTell {
                reason: CantTellReason::NoAudio
            }
        ),
        "CLOCKS: CAN'T TELL"
    );
}

#[test]
fn a_tracked_rig_reads_the_servo_rate_and_its_stops_name_whose_stamps() {
    let r = ac2_proto::samples::remote_state();
    let tracked = r
        .rigs
        .iter()
        .find(|x| x.clock.relation == PeerRelation::Tracked)
        .expect("a tracked rig");
    assert_eq!(tracked_words(&tracked.clock), "TRACKED +7.3 ppm");
    assert_eq!(
        clock_short("ketunkolo", &tracked.clock, 2),
        "TRACKED +7.3 ppm"
    );
    assert_eq!(relation_short("k", &PeerRelation::Tracked), "TRACKED");
    let why = |reason| cant_tell_why(&r, "ketunkolo", &reason);
    assert_eq!(
        why(CantTellReason::StampsStopped { rig: tracked.rig }),
        "ketunkolo's capture stamps stopped"
    );
    assert_eq!(
        why(CantTellReason::StampsStopped { rig: RigId(77) }),
        "this rig's capture stamps stopped"
    );
    assert_eq!(
        why(CantTellReason::NotAcquired { rig: tracked.rig }),
        "ketunkolo's clock not acquired in 60 s"
    );
}

/// Every servo mode the sample state holds, on the Connection page: the relation line, then
/// the servo line under it.
#[test]
fn the_connection_page_says_what_the_servo_does() {
    let r = ac2_proto::samples::remote_state();
    let tracked: Vec<&RemoteRig> = r
        .rigs
        .iter()
        .filter(|x| x.clock.tracking.is_some())
        .collect();
    let said: Vec<(String, Option<String>)> = tracked
        .iter()
        .map(|x| {
            (
                relation_with_evidence(&r, "ketunkolo", &x.clock),
                servo_line("ketunkolo", &x.clock),
            )
        })
        .collect();
    let servo = |s: &str| Some(format!("clock servo: {s}"));
    assert_eq!(
        said,
        vec![
            (
                "TRACKED +7.3 ppm: ketunkolo's audio resampled onto this rig's clock from capture stamps; \
                 phase over minutes about 30 µs rms (106° at 10 kHz)"
                    .to_owned(),
                servo("1 re-acquired"),
            ),
            (
                "measuring clocks… (the clock servo acquiring ketunkolo's clock)".to_owned(),
                servo("1 re-acquired"),
            ),
            (
                "measuring clocks… (the clock servo acquiring ketunkolo's clock)".to_owned(),
                servo("1 re-acquired"),
            ),
            (
                "CLOCKS NOT LOCKED: ketunkolo's interface runs +3.1 ppm off its system clock"
                    .to_owned(),
                servo("ketunkolo +0.1 ppm against this rig, not tracked · 1 re-acquired"),
            ),
            (
                "CLOCKS NOT LOCKED: ketunkolo runs +1250.0 ppm against this rig over 40 s".to_owned(),
                servo(
                    "ketunkolo +1250.0 ppm against this rig, tracked but clamped at the resampler's \
                     ±1000 ppm · 1 re-acquired"
                ),
            ),
            (
                "TRACKED +7.3 ppm: no capture stamps for 12 s, holding the rate".to_owned(),
                servo("1 re-acquired"),
            ),
            (
                "CLOCKS: CAN'T TELL (ketunkolo's capture stamps stopped)".to_owned(),
                servo("ketunkolo +7.3 ppm against this rig, no capture stamps for 61 s · 1 re-acquired"),
            ),
            (
                "CLOCKS: CAN'T TELL (ketunkolo's clock not acquired in 60 s)"
                    .to_owned(),
                servo("acquiring ketunkolo's clock · 1 re-acquired"),
            ),
            (
                "CLOCKS: CAN'T TELL (ketunkolo's capture stamps jumped; set aside)"
                    .to_owned(),
                servo("ketunkolo +7.3 ppm against this rig, stamps set aside · 1 re-acquired"),
            ),
            (
                "CLOCKS: CAN'T TELL (ketunkolo's clock servo at its limit)".to_owned(),
                servo(
                    "ketunkolo +7.3 ppm against this rig, tracked but clamped at the resampler's \
                     ±1000 ppm · 1 re-acquired"
                ),
            ),
            (
                "CLOCKS: CAN'T TELL (ketunkolo's audio placed outside what arrived)"
                    .to_owned(),
                servo("ketunkolo +7.3 ppm against this rig, tracked · 1 re-acquired"),
            ),
        ]
    );
    // The block says the servo under the relation.
    assert_eq!(
        rig_block(&r, tracked[0], &[], &|_| None)[..2],
        [
            "ketunkolo: TRACKED +7.3 ppm: ketunkolo's audio resampled onto this rig's clock from capture \
             stamps; phase over minutes about 30 µs rms (106° at 10 kHz)",
            "clock servo: 1 re-acquired",
        ]
    );
    // An agreeing pair has no servo to speak of.
    assert_eq!(servo_line("ketunkolo", &r.rigs[0].clock), None);
    // Deciding, past the minute a relation waits for it: the held relation shows.
    let mut c = tracked[2].clock.clone();
    c.relation = PeerRelation::NotLocked {
        reason: NotLockedReason::CrossRate {
            ppm: 0.4,
            over: Seconds(60.0),
        },
    };
    assert_eq!(
        servo_line("ketunkolo", &c).as_deref(),
        Some("clock servo: ketunkolo +0.4 ppm against this rig, not tracked yet · 1 re-acquired")
    );
    // Never engaged because beyond the resampler's range: said so, not called clamped.
    c.tracking = Some(ac2_proto::model::Tracking {
        mode: TrackingMode::NotTracked { rate_ppm: -1250.0 },
        reacquired: 0,
        spread: ac2_proto::model::StampSpread::Measured {
            spread: ac2_proto::units::Seconds(30e-6),
        },
        step_bound: None,
        lag: None,
    });
    assert_eq!(
        servo_line("ketunkolo", &c).as_deref(),
        Some(
            "clock servo: ketunkolo −1250.0 ppm against this rig, not tracked: beyond the \
             resampler's ±1000 ppm · 0 re-acquired"
        )
    );
    // A phase re-acquire after a gap: still tracked, the samples placed anew.
    let mut c = tracked[0].clock.clone();
    c.tracking = Some(ac2_proto::model::Tracking {
        mode: TrackingMode::Acquiring,
        reacquired: 0,
        spread: ac2_proto::model::StampSpread::Measured {
            spread: ac2_proto::units::Seconds(30e-6),
        },
        step_bound: None,
        lag: None,
    });
    assert_eq!(
        relation_with_evidence(&r, "ketunkolo", &c),
        "TRACKED: placing ketunkolo's samples again from its stamps"
    );
}

/// The servo's stamps in each of the spread's states: a spread not yet measured reads as
/// such, with no bound the servo does not hold yet; one held at the ceiling says so beside
/// the scatter seen. A lag of 0 is a bound under a microsecond, said as one. On the
/// Connection page under the servo line.
#[test]
fn the_servo_says_its_stamps_and_bounds() {
    let r = ac2_proto::samples::remote_state();
    let tracked: Vec<&RemoteRig> = r
        .rigs
        .iter()
        .filter(|x| x.clock.tracking.is_some())
        .collect();
    let said: Vec<Option<String>> = tracked[..3]
        .iter()
        .map(|x| servo_stamps_line("cm4", &x.clock))
        .collect();
    assert_eq!(
        said,
        [
            Some("clock servo: cm4's stamps scatter not measured yet, taken as ±150 µs".to_owned()),
            Some(
                "clock servo: cm4's stamps scatter ±42 µs · a stamp beyond ±105 µs counts toward \
                 a step · placed audio up to 12 µs off the stamps' line"
                    .to_owned()
            ),
            Some(
                "clock servo: cm4's stamps scatter ±1800 µs, past the ceiling: taken as ±500 µs \
                 · a stamp beyond ±1250 µs counts toward a step · placed audio up to 0 µs off \
                 the stamps' line"
                    .to_owned()
            ),
        ]
    );
    assert_eq!(
        rig_block(&r, tracked[0], &[], &|_| None)[2],
        "clock servo: ketunkolo's stamps scatter not measured yet, taken as ±150 µs"
    );
    assert_eq!(servo_stamps_line("cm4", &r.rigs[0].clock), None);
}

/// `ac2 status`'s short words: a coasting servo says why it holds.
#[test]
fn the_short_tracked_words_say_a_coast() {
    let r = ac2_proto::samples::remote_state();
    let coasting = r
        .rigs
        .iter()
        .find(|x| {
            x.clock.relation == PeerRelation::Tracked
                && matches!(
                    x.clock.tracking.map(|t| t.mode),
                    Some(TrackingMode::Coasting { .. })
                )
        })
        .expect("a coasting rig");
    assert_eq!(
        clock_short("ketunkolo", &coasting.clock, 1),
        "TRACKED +7.3 ppm · no capture stamps for 12 s"
    );
}

/// Every reason the relation cannot be told fits a hover's 80 characters in its wrapper,
/// with a rig name of 20 characters in it, and a disagreement of any size reads in a unit
/// that fits it.
#[test]
fn every_cant_tell_fits_a_hover_with_a_long_rig_name() {
    let (mut r, _) = state(PeerRelation::Agree, RemoteAudio::Streaming);
    let name = "twenty-char-rig-name";
    assert_eq!(name.len(), 20);
    r.rigs[0].name = name.into();
    let rig = RigId(2);
    let reasons = [
        CantTellReason::SystemClockUnsynced {
            rig,
            why: NotCorrectedWhy::Unsynchronised,
        },
        CantTellReason::SystemClockUnsynced {
            rig,
            why: NotCorrectedWhy::StatedError {
                error: Seconds(16.0),
            },
        },
        CantTellReason::SystemClockNotStated { rig },
        CantTellReason::NotAgainstSystemClock { rig },
        CantTellReason::NoCaptureStamps,
        CantTellReason::ClocksDisagree {
            by: Seconds(-0.0123),
        },
        CantTellReason::ClocksDisagree {
            by: Seconds(-31_535_999.935),
        },
        CantTellReason::ClocksAgreeAgain,
        CantTellReason::NoAudio,
        CantTellReason::NoMarks,
        CantTellReason::NoStream { rig },
        CantTellReason::LinkDown,
        CantTellReason::MarksLate { by: Seconds(0.25) },
        CantTellReason::NotSteady {
            low: -1234.5,
            high: 1234.5,
            line: Some(rig),
        },
        CantTellReason::MarksKeepBreaking,
        CantTellReason::NotAcquired { rig },
        CantTellReason::StampsStopped { rig },
        CantTellReason::StampsStepped { rig },
        CantTellReason::ServoSaturated { rig },
        CantTellReason::NotPlaced { rig },
    ];
    let mut over = Vec::new();
    for reason in reasons {
        let c = PeerClock {
            relation: PeerRelation::CantTell { reason },
            ppm: None,
            span: None,
            last_change: None,
            tracking: None,
        };
        let t = relation_text(&r, name, &c);
        if t.chars().count() > 80 {
            over.push(t);
        }
    }
    assert!(over.is_empty(), "{over:#?}");
    let c = PeerClock {
        relation: PeerRelation::CantTell {
            reason: CantTellReason::ClocksDisagree {
                by: Seconds(-31_535_999.935),
            },
        },
        ppm: None,
        span: None,
        last_change: None,
        tracking: None,
    };
    assert_eq!(
        relation_text(&r, name, &c),
        "CLOCKS: CAN'T TELL (the system clocks disagree by −365 d)"
    );
    // A slip as large, at a re-anchor across them.
    assert_eq!(format::slip(31_535_999.935), "365 d");
    assert_eq!(format::slip(0.00427), "4.27 ms");
}

/// Slips alone are counted loss (a source's own gap, a re-anchor), never a fault: a tracked
/// input with slips and no late frame reads plain; one on arrival for clocks that disagree
/// fits a line of 80 characters with its counts.
#[test]
fn slips_alone_never_read_as_trouble() {
    let (mut r, i) = state(PeerRelation::Agree, RemoteAudio::Streaming);
    r.inputs[0].slips = 2;
    r.inputs[0].last_slip = Some(2400);
    let s = input_state(&r, &i[0], &|_| None);
    assert_eq!(
        s.text,
        "streaming, by capture time · 0 late in the last hour · 2 slips"
    );
    assert_eq!(s.tone, InputTone::Plain);
    r.inputs[0].anchor = Some(Anchor::Arrival {
        reason: ArrivalReason::ClocksDisagree { by: Seconds(-1.0) },
    });
    r.inputs[0].late_frames_hour = 1234;
    r.inputs[0].slips = 12;
    let s = input_state(&r, &i[0], &|_| None);
    assert!(s.text.chars().count() <= 80, "{}", s.text);
}
