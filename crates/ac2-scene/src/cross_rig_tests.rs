use super::*;
use crate::rig_tree::ClockVerdict;
use ac2_proto::model::{
    CantTellReason, DelaySlip, GapsSeen, NotCorrectedWhy, PeerClock, Relock, RemoteAudio,
    RemoteInput, RemoteLink, RemoteRig, StopWhy,
};
use ac2_proto::units::{MeasId, RigId, Seconds};

const KETUNKOLO: RigId = RigId(2);

fn remote(relation: PeerRelation) -> RemoteState {
    RemoteState {
        rigs: vec![RemoteRig {
            rig: KETUNKOLO,
            name: "ketunkolo".into(),
            link: RemoteLink::Up,
            clock: PeerClock {
                relation,
                ppm: Some(5.6),
                span: Some(Seconds(40.0)),
                last_change: None,
                tracking: None,
            },
            bytes_per_s: 0.0,
            window: 0,
        }],
        link_offset: Some(Seconds(0.01)),
        ..RemoteState::default()
    }
}

fn tf(side: RemoteSide, state: CrossTfState) -> CrossRigTransfer {
    CrossRigTransfer {
        meas: MeasId(3),
        rig: KETUNKOLO,
        side,
        state,
        anchor: Some(ac2_proto::model::Anchor::SystemTime),
        relock: None,
        slip: None,
        gaps: None,
        delay_drift: None,
        late: false,
    }
}

const STOPPED_HELD: CrossTfState = CrossTfState::Stopped {
    why: StopWhy::NotLocked,
    held: true,
};

#[test]
fn the_pane_title_names_the_remote_side() {
    let r = remote(PeerRelation::Agree);
    let x = tf(RemoteSide::Measurement, CrossTfState::Running);
    assert_eq!(pane_title("TF 3", &x, &r), "TF 3 · meas from ketunkolo");
    let x = tf(RemoteSide::Reference, CrossTfState::Running);
    assert_eq!(pane_title("TF 3", &x, &r), "TF 3 · ref from ketunkolo");
}

#[test]
fn agreeing_clocks_say_so_on_the_pane_and_nowhere_loudly() {
    let r = remote(PeerRelation::Agree);
    let x = tf(RemoteSide::Measurement, CrossTfState::Running);
    assert_eq!(status_lines(&x, &r, "X"), vec!["clocks agree · ketunkolo"]);
    assert_eq!(banner("TF 3", &x, &r, "pupu"), None);
    assert_eq!(list_cue(&x), None);
    assert_eq!(faint_phase(&x), None);
}

#[test]
fn not_locked_stops_holds_and_says_what_to_do() {
    let r = remote(PeerRelation::NotLocked {
        reason: NotLockedReason::CrossRate {
            ppm: 5.6,
            over: Seconds(40.0),
        },
    });
    let x = tf(RemoteSide::Measurement, STOPPED_HELD);
    assert_eq!(
        status_lines(&x, &r, "X")[0],
        "Clocks not locked: averaging stopped · ketunkolo"
    );
    assert_eq!(faint_phase(&x), Some("clocks not locked"));
    assert_eq!(
        banner("TF 3", &x, &r, "pupu").as_deref(),
        Some("TF 3 stopped: clocks +5.6 ppm apart · lock both to one reference")
    );
    assert_eq!(list_cue(&x).as_deref(), Some("clocks"));

    // One rig's interface off its own host: that rig is named, not the pair.
    for (rig, name) in [(KETUNKOLO, "ketunkolo"), (RigId(1), "pupu")] {
        let r = remote(PeerRelation::NotLocked {
            reason: NotLockedReason::OwnClock { rig, ppm: 5.6 },
        });
        assert_eq!(
            banner("TF 3", &x, &r, "pupu"),
            Some(format!(
                "TF 3 stopped: {name}'s interface runs +5.6 ppm off · lock it to its host's \
                 reference"
            ))
        );
    }

    // Nothing held: nothing drawn, so no faint phase either; the words stay.
    let x = tf(
        RemoteSide::Measurement,
        CrossTfState::Stopped {
            why: StopWhy::NotLocked,
            held: false,
        },
    );
    assert_eq!(faint_phase(&x), None);
    assert_eq!(
        stop_verdict(&x),
        Some("Clocks not locked: averaging stopped")
    );
}

#[test]
fn cant_tell_is_refused_with_its_reason() {
    let r = remote(PeerRelation::CantTell {
        reason: CantTellReason::SystemClockUnsynced {
            rig: KETUNKOLO,
            why: NotCorrectedWhy::StatedError {
                error: Seconds(1.6),
            },
        },
    });
    let x = tf(
        RemoteSide::Reference,
        CrossTfState::Stopped {
            why: StopWhy::CantTell,
            held: true,
        },
    );
    assert_eq!(
        banner("TF 3", &x, &r, "pupu").as_deref(),
        Some("TF 3 stopped: can't tell the clocks: ketunkolo's system time stated ±1.6 s > 1.5 s")
    );
    assert_eq!(faint_phase(&x), Some("clocks: can't tell"));
    assert_eq!(list_cue(&x).as_deref(), Some("clocks"));
}

#[test]
fn measuring_waits_without_a_banner() {
    let r = remote(PeerRelation::Measuring);
    let x = tf(
        RemoteSide::Measurement,
        CrossTfState::Stopped {
            why: StopWhy::Measuring,
            held: false,
        },
    );
    assert_eq!(
        status_lines(&x, &r, "X")[0],
        "Measuring clocks…: averaging waits · ketunkolo"
    );
    assert_eq!(banner("TF 3", &x, &r, "pupu"), None);
    assert_eq!(list_cue(&x).as_deref(), Some("measuring clocks…"));
}

#[test]
fn a_relock_says_how_long_and_where_the_delay_went() {
    let r = remote(PeerRelation::Agree);
    let mut x = tf(RemoteSide::Measurement, CrossTfState::Running);
    x.relock = Some(Relock {
        after: Seconds(190.0),
        from: StopWhy::NotLocked,
        outcome: RelockOutcome::Tracked {
            delay: Seconds(0.01341),
            was: Seconds(0.01238),
        },
    });
    assert_eq!(
        status_lines(&x, &r, "X"),
        vec![
            "clocks agree · ketunkolo",
            "clocks not locked for 3 min 10 s · delay tracked: 13.41 ms (was 12.38 ms)"
        ]
    );
    assert_eq!(faint_phase(&x), None);

    // Tracking off: the delay is not touched, the phase faint until a find runs.
    x.relock = Some(Relock {
        after: Seconds(16.0),
        from: StopWhy::CantTell,
        outcome: RelockOutcome::FindAgain,
    });
    assert_eq!(
        relock_text(&x, "X").as_deref(),
        Some("clocks: can't tell for 16.0 s · delay may have moved: X")
    );
    assert_eq!(faint_phase(&x), Some("delay may have moved: find it again"));
    assert_eq!(list_cue(&x).as_deref(), Some("delay may have moved"));
    // A stated pair's audio placed anew: the move is said, no clock was in doubt.
    x.relock = Some(Relock {
        after: Seconds(0.0),
        from: StopWhy::Placing,
        outcome: RelockOutcome::FindAgain,
    });
    assert_eq!(
        relock_text(&x, "X").as_deref(),
        Some("remote audio placed anew · delay may have moved: X")
    );

    // Ambiguous: the operator's pick, the phase faint until answered.
    x.relock = Some(Relock {
        after: Seconds(16.0),
        from: StopWhy::NotLocked,
        outcome: RelockOutcome::Ambiguous,
    });
    assert_eq!(faint_phase(&x), Some("delay ambiguous: pick one"));
    // The key named is the one given: the app's binding, the CLI's command.
    assert_eq!(
        relock_text(&x, "X").as_deref(),
        Some("clocks not locked for 16.0 s · delay ambiguous: X picks")
    );
    assert_eq!(
        relock_text(&x, "`ac2 delay find`").as_deref(),
        Some("clocks not locked for 16.0 s · delay ambiguous: `ac2 delay find` picks")
    );
}

/// The daemon keeps a held result across a change of why (a re-anchor while stopped moves
/// Not locked to Measuring): the curve is still the one from before, so its phase stays
/// faint and the words say it is from before.
#[test]
fn a_held_result_stays_faint_while_the_clocks_are_measured_again() {
    let r = remote(PeerRelation::Measuring);
    let x = tf(
        RemoteSide::Measurement,
        CrossTfState::Stopped {
            why: StopWhy::Measuring,
            held: true,
        },
    );
    assert_eq!(
        faint_phase(&x),
        Some("measuring clocks: result from before")
    );
    assert_eq!(
        stop_verdict(&x),
        Some("Measuring clocks…: averaging waits · result from before")
    );
    let b = pane_banners("TF 3", &x, &r, "pupu", "X");
    assert_eq!(
        b[0].detail.as_deref(),
        Some("under a minute of audio from ketunkolo yet")
    );
    let x = tf(
        RemoteSide::Measurement,
        CrossTfState::Stopped {
            why: StopWhy::Measuring,
            held: false,
        },
    );
    assert_eq!(faint_phase(&x), None);
}

/// For a moment after a trip the transfer function still averages (the gate acts on audio
/// past the link offset) while the relation already says not locked: the title must not
/// claim agreement the rig's heading denies.
#[test]
fn running_without_agreement_does_not_say_the_clocks_agree() {
    let r = remote(PeerRelation::NotLocked {
        reason: NotLockedReason::CrossRate {
            ppm: 5.6,
            over: Seconds(40.0),
        },
    });
    let x = tf(RemoteSide::Measurement, CrossTfState::Running);
    assert_eq!(caption(&x, &r), None);
    assert_eq!(
        status_lines(&x, &r, "X")[0],
        "CLOCKS NOT LOCKED +5.6 ppm · ketunkolo"
    );
    let r = remote(PeerRelation::Measuring);
    assert_eq!(caption(&x, &r), None);
}

/// A transfer function on a rig the remote state holds no relation for says that much: not
/// a cause it does not know.
#[test]
fn running_on_a_rig_with_no_clock_reading_says_so() {
    let mut r = remote(PeerRelation::Agree);
    r.rigs.clear();
    let x = tf(RemoteSide::Measurement, CrossTfState::Running);
    let line = &status_lines(&x, &r, "X")[0];
    assert!(
        line.starts_with("CLOCKS: CAN'T TELL (no clock reading) · "),
        "{line}"
    );
}

#[test]
fn slip_drift_and_late_are_cues_not_refusals() {
    let r = remote(PeerRelation::Agree);
    let mut x = tf(RemoteSide::Measurement, CrossTfState::Running);
    x.slip = Some(DelaySlip {
        by: Seconds(-0.0049),
    });
    x.delay_drift = Some(Seconds(0.09e-3));
    x.late = true;
    assert_eq!(
        status_lines(&x, &r, "X"),
        vec![
            "clocks agree · ketunkolo",
            "ketunkolo's audio slipped 4.90 ms · delay moved with it",
            "delay drifting 0.09 ms/min: path or clocks",
            "link offset too small: raise Wait for remote inputs (now 10 ms)",
        ]
    );
    assert_eq!(banner("TF 3", &x, &r, "pupu"), None);
    assert_eq!(list_cue(&x).as_deref(), Some("audio slipped 4.90 ms"));
    x.slip = None;
    assert_eq!(list_cue(&x).as_deref(), Some("delay drifting 0.09 ms/min"));
    x.delay_drift = None;
    assert_eq!(list_cue(&x).as_deref(), Some("link offset too small"));
}

#[test]
fn gaps_in_the_remote_audio_show_on_the_measurement() {
    let r = remote(PeerRelation::Agree);
    let mut x = tf(RemoteSide::Measurement, CrossTfState::Running);
    x.gaps = Some(GapsSeen {
        spans: 5,
        missing: Seconds(0.048),
    });
    let line =
        "ketunkolo's audio had 5 gaps in the last minute (48.0 ms missing) · averages restarted";
    assert_eq!(
        status_lines(&x, &r, "X"),
        vec!["clocks agree · ketunkolo", line]
    );
    assert!(
        pane_banners("TF 3", &x, &r, "pupu", "X")
            .iter()
            .any(|b| b.text == line)
    );
    assert_eq!(list_cue(&x).as_deref(), Some("audio had 5 gaps"));
    x.gaps = Some(GapsSeen {
        spans: 1,
        missing: Seconds(0.0004),
    });
    assert_eq!(
        status_lines(&x, &r, "X")[1],
        "ketunkolo's audio had 1 gap in the last minute (400 µs missing) · averages restarted"
    );
    assert_eq!(list_cue(&x).as_deref(), Some("audio had 1 gap"));
}

/// Placed by system time the delay holds the offset between the clocks; placed on arrival
/// the network's transit, and no clock was read. The link offset is in neither.
#[test]
fn the_delay_says_its_basis() {
    let at = |anchor| DelayBetween {
        ours: "pupu".into(),
        theirs: "ketunkolo".into(),
        anchor,
    };
    let by_time = at(Some(Anchor::SystemTime));
    let on_arrival = at(Some(Anchor::Arrival {
        reason: ac2_proto::model::ArrivalReason::SystemClock,
    }));
    assert_eq!(
        by_time.basis(0.01238),
        "12.38 ms · includes the clock offset between pupu and ketunkolo (not measured)"
    );
    assert_eq!(
        on_arrival.basis(0.01238),
        "12.38 ms · off by the network transit from ketunkolo (not measured)"
    );
    assert_eq!(
        on_arrival.basis_long(0.01238),
        "12.38 ms · off by the network transit from ketunkolo (not measured), not the link \
         offset"
    );
    assert_eq!(
        by_time.basis_short(-0.145_062),
        "−145.062 ms · incl. the rigs' clock offset (not measured), not the link offset"
    );
    assert_eq!(
        on_arrival.basis_short(-0.145_062),
        "−145.062 ms · off by the network transit (not measured), not the link offset"
    );
    assert_eq!(
        at(None).basis_short(-0.145_062),
        "−145.062 ms · incl. the rigs' clock offset (not measured)"
    );
}

/// The run's line names the run and the rig.
#[test]
fn a_run_says_its_clocks_did_not_hold() {
    assert_eq!(
        clocks_lost_text("Run 3", &["ketunkolo".into()]),
        "Run 3: the clocks with ketunkolo did not hold through it · its phase and delay may be off"
    );
    let tag = |r: &[&str]| clocks_lost_tag(&r.iter().map(|r| (*r).to_owned()).collect::<Vec<_>>());
    assert_eq!(
        tag(&["ketunkolo"]).as_deref(),
        Some("clocks with ketunkolo did not hold")
    );
    assert_eq!(
        tag(&["ketunkolo", "pupu"]).as_deref(),
        Some("clocks with ketunkolo, pupu did not hold")
    );
    assert_eq!(tag(&[]), None);
}

fn input(slot: u16, audio: RemoteAudio) -> (RemoteInput, ac2_proto::model::RemoteInputStatus) {
    (
        RemoteInput {
            slot,
            rig: KETUNKOLO,
            rig_name: "ketunkolo".into(),
            channel: slot,
        },
        ac2_proto::model::RemoteInputStatus {
            slot,
            audio,
            anchor: None,
            averages: false,
            late_frames: 0,
            late_frames_hour: 0,
            slips: 0,
            last_slip: None,
            arrival_margin: None,
            setup: None,
            cal_status: ac2_proto::model::CalStatus::Uncalibrated,
            calibration: None,
            curve: None,
        },
    )
}

/// A rig's heading in the list says the pairing as the list words it, a warning in
/// capitals and first. A heading with a clock tag leaves the verdict to the tag and keeps
/// the warnings.
#[test]
fn a_rigs_heading_says_the_relation_and_warns_in_words() {
    let says = |r: &RemoteState, inputs: &[RemoteInput]| {
        crate::rig_tree::pairing_text(r, inputs, KETUNKOLO, ClockVerdict::InWords)
            .text()
            .to_owned()
    };
    let tagged = |r: &RemoteState, inputs: &[RemoteInput]| {
        crate::rig_tree::pairing_text(r, inputs, KETUNKOLO, ClockVerdict::OnTag)
            .text()
            .to_owned()
    };
    let (i, st) = input(0, RemoteAudio::Streaming);
    let mut r = remote(PeerRelation::Agree);
    r.inputs = vec![st];
    let inputs = vec![i];
    assert_eq!(says(&r, &inputs), "paired · streaming · clocks agree");
    assert_eq!(tagged(&r, &inputs), "paired · streaming");
    assert_eq!(clock_words(&r, &r.rigs[0]), ("clocks agree".into(), false));
    r.rigs[0].clock.relation = PeerRelation::Measuring;
    assert_eq!(says(&r, &inputs), "paired · streaming · measuring clocks…");
    assert_eq!(tagged(&r, &inputs), "paired · streaming");
    r.rigs[0].clock.relation = PeerRelation::NotLocked {
        reason: NotLockedReason::CrossRate {
            ppm: 5.6,
            over: Seconds(40.0),
        },
    };
    assert_eq!(
        says(&r, &inputs),
        "CLOCKS NOT LOCKED +5.6 ppm · paired · streaming"
    );
    assert_eq!(tagged(&r, &inputs), says(&r, &inputs));
    assert!(clock_words(&r, &r.rigs[0]).1);
    r.rigs[0].clock.relation = PeerRelation::CantTell {
        reason: CantTellReason::SystemClockUnsynced {
            rig: KETUNKOLO,
            why: NotCorrectedWhy::Unsynchronised,
        },
    };
    assert_eq!(
        says(&r, &inputs),
        "CLOCKS: CAN'T TELL (ketunkolo's system time unsynchronised) · paired · streaming"
    );
    // Agreeing clocks under a transfer function whose audio keeps arriving late.
    r.rigs[0].clock.relation = PeerRelation::Agree;
    let mut x = tf(RemoteSide::Measurement, CrossTfState::Running);
    x.late = true;
    r.transfers = vec![x];
    assert_eq!(
        says(&r, &inputs),
        "LINK OFFSET TOO SMALL · paired · streaming"
    );
    // No audio outranks all, and says why: the link down, or no input carrying audio.
    r.rigs[0].link = RemoteLink::Unreachable {
        since: ac2_proto::units::WallNs(0),
    };
    r.rigs[0].bytes_per_s = 390_000.0;
    assert_eq!(says(&r, &inputs), "no replies, audio arrives");
    r.rigs[0].bytes_per_s = 0.0;
    assert_eq!(says(&r, &inputs), "unreachable");
    r.rigs[0].link = RemoteLink::Up;
    r.inputs[0].audio = RemoteAudio::NoStream;
    assert_eq!(says(&r, &inputs), "no audio from ketunkolo (no stream)");
    // No audio because the rates differ: both rates.
    r.inputs[0].audio = RemoteAudio::RateMismatch {
        theirs_hz: 48_000,
        ours_hz: 96_000,
    };
    assert_eq!(says(&r, &inputs), "ketunkolo runs 48 kHz, this rig 96 kHz");
}

#[test]
fn the_pane_banner_says_the_stop_why_and_the_cues() {
    let r = remote(PeerRelation::NotLocked {
        reason: NotLockedReason::CrossRate {
            ppm: 5.6,
            over: Seconds(40.0),
        },
    });
    let x = tf(RemoteSide::Measurement, STOPPED_HELD);
    let b = pane_banners("TF 3", &x, &r, "pupu", "X");
    assert_eq!(b.len(), 1);
    assert_eq!(b[0].text, "Clocks not locked: averaging stopped");
    assert_eq!(
        b[0].detail.as_deref(),
        Some(
            "TF 3 stopped: clocks +5.6 ppm apart · lock both to one reference · result from \
             before, phase faint"
        )
    );
    assert!(b[0].warn);
    let x = tf(
        RemoteSide::Measurement,
        CrossTfState::Stopped {
            why: StopWhy::NotLocked,
            held: false,
        },
    );
    assert_eq!(
        pane_banners("TF 3", &x, &r, "pupu", "X")[0]
            .detail
            .as_deref(),
        Some(
            "TF 3 stopped: clocks +5.6 ppm apart · lock both to one reference · no result from \
             before"
        )
    );
    let x = tf(RemoteSide::Measurement, STOPPED_HELD);
    assert_eq!(caption(&x, &r), None, "the banner says it");

    // Measuring: a note, no verdict of a fault.
    let r = remote(PeerRelation::Measuring);
    let x = tf(
        RemoteSide::Measurement,
        CrossTfState::Stopped {
            why: StopWhy::Measuring,
            held: false,
        },
    );
    let b = pane_banners("TF 3", &x, &r, "pupu", "X");
    assert_eq!(b[0].text, "Measuring clocks…: averaging waits");
    assert_eq!(
        b[0].detail.as_deref(),
        Some("under a minute of audio from ketunkolo yet · no result from before")
    );
    assert!(!b[0].warn);

    // Running: the clock line goes in the title; the cues are banners.
    let r = remote(PeerRelation::Agree);
    let mut x = tf(RemoteSide::Measurement, CrossTfState::Running);
    assert_eq!(caption(&x, &r).as_deref(), Some("clocks agree · ketunkolo"));
    assert!(pane_banners("TF 3", &x, &r, "pupu", "X").is_empty());
    x.relock = Some(Relock {
        after: Seconds(16.0),
        from: StopWhy::NotLocked,
        outcome: RelockOutcome::FindAgain,
    });
    x.delay_drift = Some(Seconds(0.3e-3));
    x.late = true;
    let b = pane_banners("TF 3", &x, &r, "pupu", "X");
    let texts: Vec<(&str, bool)> = b.iter().map(|b| (b.text.as_str(), b.warn)).collect();
    assert_eq!(
        texts,
        vec![
            (
                "clocks not locked for 16.0 s · delay may have moved: X",
                true
            ),
            ("delay drifting 0.30 ms/min: path or clocks", false),
            (
                "link offset too small: raise Wait for remote inputs (now 10 ms)",
                true
            ),
        ]
    );
    assert_eq!(
        b[0].detail.as_deref(),
        Some("X finds the delay · phase faint until then")
    );
    assert_eq!(
        b[1].detail.as_deref(),
        Some("delay moved over 0.05 ms a minute for two minutes")
    );
    assert_eq!(
        b[2].detail.as_deref(),
        Some("audio from ketunkolo arrives late · Settings › Connection")
    );
}

#[test]
fn the_link_offset_reads_a_time_or_default() {
    assert_eq!(parse_link_offset("20ms"), Ok(Some(0.02)));
    assert_eq!(parse_link_offset("30"), Ok(Some(0.03)));
    assert_eq!(parse_link_offset(" Default "), Ok(None));
    assert_eq!(parse_link_offset(""), Ok(None));
    assert!(parse_link_offset("600ms").is_err());
    assert!(parse_link_offset("0").is_err());
    assert!(parse_link_offset("fast").is_err());
    let r = remote(PeerRelation::Agree);
    assert_eq!(
        link_offset_line(None, &r),
        "Wait for remote inputs (link offset): default (10 ms)"
    );
    assert_eq!(
        link_offset_line(Some(Seconds(0.03)), &r),
        "Wait for remote inputs (link offset): 30 ms"
    );
    // Set below the least that works: the daemon runs the least, and the line says both.
    let r = RemoteState {
        link_offset: Some(Seconds(0.017)),
        ..r
    };
    assert_eq!(
        link_offset_line(Some(Seconds(0.001)), &r),
        "Wait for remote inputs (link offset): 1 ms set · 17 ms in force, the least that works"
    );
    assert_eq!(
        link_offset_line(Some(Seconds(0.017)), &r),
        "Wait for remote inputs (link offset): 17 ms"
    );
    assert_eq!(
        link_offset_toast(Some(0.03)),
        "link offset 30 ms: the remote inputs anchor again, their averages restart"
    );
}

fn tracked(relation: PeerRelation, mode: ac2_proto::model::TrackingMode) -> RemoteState {
    let mut r = remote(relation);
    r.rigs[0].clock.tracking = Some(ac2_proto::model::Tracking {
        mode,
        reacquired: 0,
        spread: ac2_proto::model::StampSpread::Measured {
            spread: ac2_proto::units::Seconds(30e-6),
        },
        step_bound: None,
        lag: None,
    });
    r
}

fn tracking() -> ac2_proto::model::TrackingMode {
    ac2_proto::model::TrackingMode::Tracking {
        rate_ppm: 7.31,
        phase_sd: Seconds(30e-6),
    }
}

/// A rig resampled onto this one's clock averages and says so in the servo's rate, as calmly
/// as an agreement: none of the not-locked words, no stop, no slip.
#[test]
fn a_tracked_rig_averages_and_says_tracked_with_the_servo_rate() {
    let r = tracked(PeerRelation::Tracked, tracking());
    let x = tf(RemoteSide::Measurement, CrossTfState::Running);
    assert_eq!(
        caption(&x, &r).as_deref(),
        Some("TRACKED +7.3 ppm · ketunkolo")
    );
    assert_eq!(status_lines(&x, &r, "X"), ["TRACKED +7.3 ppm · ketunkolo"]);
    assert_eq!(
        clock_words(&r, &r.rigs[0]),
        ("TRACKED +7.3 ppm".into(), false)
    );
    assert_eq!(list_cue(&x), None);
    assert_eq!(pane_banners("TF 3", &x, &r, "pupu", "X"), []);
    assert_eq!(faint_phase(&x), None);
    // Coasting keeps the relation, and the heading with it.
    let r = tracked(
        PeerRelation::Tracked,
        ac2_proto::model::TrackingMode::Coasting {
            rate_ppm: 7.31,
            phase_sd: Seconds(30e-6),
            since_stamp: Seconds(12.0),
        },
    );
    assert_eq!(
        clock_words(&r, &r.rigs[0]),
        ("TRACKED +7.3 ppm".into(), false)
    );
    // Paired, with no clock tag on the heading, the words say it.
    let (i, st) = input(0, RemoteAudio::Streaming);
    let mut r = tracked(PeerRelation::Tracked, tracking());
    r.inputs = vec![st];
    assert_eq!(
        crate::rig_tree::pairing_text(&r, &[i], KETUNKOLO, ClockVerdict::InWords).text(),
        "paired · streaming · TRACKED +7.3 ppm"
    );
}

/// Stamps that stop under tracking stop the transfer function, naming whose stamps.
#[test]
fn stamps_stopped_under_tracking_stop_it_and_say_whose() {
    let r = tracked(
        PeerRelation::CantTell {
            reason: CantTellReason::StampsStopped { rig: KETUNKOLO },
        },
        ac2_proto::model::TrackingMode::Coasting {
            rate_ppm: 7.31,
            phase_sd: Seconds(31e-6),
            since_stamp: Seconds(61.0),
        },
    );
    let x = tf(
        RemoteSide::Measurement,
        CrossTfState::Stopped {
            why: StopWhy::CantTell,
            held: true,
        },
    );
    assert_eq!(caption(&x, &r), None);
    assert_eq!(
        banner("TF 3", &x, &r, "pupu").as_deref(),
        Some("TF 3 stopped: can't tell the clocks: ketunkolo's capture stamps stopped")
    );
    assert_eq!(
        clock_words(&r, &r.rigs[0]),
        (
            "CLOCKS: CAN'T TELL (ketunkolo's capture stamps stopped)".into(),
            true
        )
    );
}

/// While the servo acquires, the wait is the servo's, not the stream's first minute.
#[test]
fn a_wait_for_the_servo_says_so() {
    let r = tracked(
        PeerRelation::Measuring,
        ac2_proto::model::TrackingMode::Acquiring,
    );
    let x = tf(
        RemoteSide::Measurement,
        CrossTfState::Stopped {
            why: StopWhy::Measuring,
            held: false,
        },
    );
    let b = pane_banners("TF 3", &x, &r, "pupu", "X");
    assert_eq!(b[0].text, "Measuring clocks…: averaging waits");
    assert_eq!(
        b[0].detail.as_deref(),
        Some("the clock servo acquiring ketunkolo's clock · no result from before")
    );
    assert!(!b[0].warn);
}

/// Every line a cross-rig transfer function shows fits a hover of 80 characters with a rig
/// name of 20 in it, the finder named as on the command line: the clock line in each state
/// (running or stopped under any relation, or with none known), a relock of any outcome
/// after the longest stop the duration shows in minutes, the largest slip (a re-anchor a year across) and the cues.
#[test]
fn every_transfer_line_fits_a_hover_with_a_long_rig_name() {
    let find = "`ac2 delay find`";
    let mut over = Vec::new();
    let relations = [
        PeerRelation::Agree,
        PeerRelation::Tracked,
        PeerRelation::Measuring,
        PeerRelation::CantTell {
            reason: CantTellReason::ClocksAgreeAgain,
        },
        PeerRelation::NotLocked {
            reason: NotLockedReason::CrossRate {
                ppm: -1234.5,
                over: Seconds(3600.0),
            },
        },
        PeerRelation::NotLocked {
            reason: NotLockedReason::OtherRate {
                theirs_hz: 192_000,
                ours_hz: 44_100,
            },
        },
    ];
    let states = [
        CrossTfState::Running,
        CrossTfState::Stopped {
            why: StopWhy::Measuring,
            held: true,
        },
        CrossTfState::Stopped {
            why: StopWhy::NotLocked,
            held: true,
        },
        CrossTfState::Stopped {
            why: StopWhy::CantTell,
            held: false,
        },
    ];
    let outcomes = [
        RelockOutcome::Tracking,
        RelockOutcome::Tracked {
            delay: Seconds(0.12345),
            was: Seconds(0.12338),
        },
        RelockOutcome::Ambiguous,
        RelockOutcome::FindAgain,
    ];
    for relation in relations {
        let mut r = tracked(relation, tracking());
        r.rigs[0].name = "twenty-char-rig-name".into();
        r.link_offset = Some(Seconds(0.25));
        // Running under any relation: one that does not average stops it a moment later.
        for state in states {
            for (from, outcome) in [StopWhy::NotLocked, StopWhy::CantTell, StopWhy::Measuring]
                .into_iter()
                .flat_map(|f| outcomes.map(|o| (f, o)))
            {
                let mut x = tf(RemoteSide::Measurement, state);
                x.relock = Some(Relock {
                    after: Seconds(3599.0),
                    from,
                    outcome,
                });
                x.slip = Some(DelaySlip {
                    by: Seconds(-31_535_999.935),
                });
                x.delay_drift = Some(Seconds(-12.34e-3));
                x.late = true;
                let mut lines = status_lines(&x, &r, find);
                lines.extend(list_cue(&x));
                over.extend(lines.into_iter().filter(|l| l.chars().count() > 80));
            }
        }
    }
    // No relation known for the rig at all.
    let mut r = tracked(PeerRelation::Agree, tracking());
    r.rigs.clear();
    let x = tf(RemoteSide::Measurement, CrossTfState::Running);
    over.extend(
        status_lines(&x, &r, find)
            .into_iter()
            .filter(|l| l.chars().count() > 80),
    );
    assert!(over.is_empty(), "{over:#?}");
}
