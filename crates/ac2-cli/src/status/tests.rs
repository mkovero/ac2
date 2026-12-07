use super::*;
use ac2_proto::model::{
    Anchor, AudioStopped, Autosave, BackendKind, CalEntry, CalKey, CalMethod, ClockBasis, Clocks,
    CrossRigTransfer, CrossRule, CurveChoice, DamagedFile, DeviceClock, DeviceId, DeviceSelector,
    Drift, ElectricalConnection, InputSetup, LoopbackRoute, Mic, MicCurveRef, MinuteCount,
    NotLockedReason, OpenStream, Pair, PairSide, PeerClock, Recovery, RemoteAudio, RemoteRig,
    RemoteSide, SampleClock, SensitivitySource, SetAsideCause, SplCal, StandingRig, StandingStream,
    StateFile, StopCause, StreamConfig, StrictReason, SystemClock, WindowBound,
};
use ac2_proto::units::{
    ClientId, DaemonIncarnation, Db, DbSpl, Dbfs, Hz, MvPerPa, Rev, RigId, Seconds, StreamEpoch,
    Volts,
};

const S: u64 = 1_000_000_000;
const NOW: WallNs = WallNs(1_790_000_000 * S);
const DAY: u64 = 86_400 * S;
const PI: RigId = RigId(0x000a_b1c6);
const KETUNKOLO: RigId = RigId(0x6b65_7475);
const REMOTE_SLOT_0: u16 = ac2_proto::model::REMOTE_BASE;

fn welcome(name: &str) -> Welcome {
    Welcome {
        server: "ac2d 0.1.0 (build 0.1.0+202486c60e44)".into(),
        client_id: ClientId("local-006b8b4567".into()),
        daemon_incarnation: DaemonIncarnation(0xaf47_6c4a_fd9f_f09b),
        stream_epoch: StreamEpoch(12),
        rev: Rev(3274),
        rig_id: RigId(0x26b1_c286_d80b_073e),
        name: name.into(),
        role: ac2_proto::model::ClientRole::Operator,
    }
}

fn utc(_: WallNs) -> i32 {
    0
}

fn page(name: &str, st: &State, verbose: bool) -> String {
    text(&Input {
        welcome: &welcome(name),
        stream: &st.stream,
        state: st,
        build: Build::Same,
        now: NOW,
        offset_s: &utc,
        verbose,
        health: None,
    })
}

fn open_stream(input_channels: Vec<u16>, outputs: u16) -> OpenStream {
    OpenStream {
        config: StreamConfig {
            backend: Some(BackendKind::Jack),
            input_device: DeviceSelector::Default,
            output_device: DeviceSelector::Default,
            input_channels,
            spare_inputs: 0,
            output_channels: outputs,
            sample_rate_hz: Some(96_000),
            buffer_frames: Some(256),
            loopback: Some(LoopbackRoute {
                output: 0,
                input: 0,
            }),
            remote_inputs: Vec::new(),
            link_offset: None,
        },
        backend: BackendKind::Jack,
        input_device: DeviceId("jack".into()),
        output_device: DeviceId("jack".into()),
        sample_rate_hz: 96_000,
        buffer_frames: 256,
        clock: ClockRelation::SingleCallback,
        opened_at: WallNs(NOW.0 - 3_600 * S),
        replay: None,
        clock_source: None,
        driver_change: None,
        driver_reset: None,
        stated_latency: None,
        spare_ports: Vec::new(),
    }
}

fn mic_input(channel: u16, mic: Option<&str>, pair: Option<PairSide>) -> InputSetup {
    InputSetup {
        channel,
        kind: InputKind::Mic {
            mic: mic.map(Into::into),
            curve: match mic {
                Some(_) => CurveChoice::Curve {
                    label: "90°".into(),
                },
                None => CurveChoice::NotChosen,
            },
        },
        pair,
    }
}

fn line_input(channel: u16, pair: Option<PairSide>) -> InputSetup {
    InputSetup {
        channel,
        kind: InputKind::Line,
        pair,
    }
}

fn mm1() -> Mic {
    Mic {
        name: "MM1 34804".into(),
        curves: vec![MicCurveRef {
            label: "90°".into(),
            file_name: "449350_34804_90Grad.txt".into(),
            content_hash: "0123456789abcdef".into(),
            points: 100,
            f_lo: Hz(50.0),
            f_hi: Hz(20_000.0),
            imported_at: WallNs(NOW.0 - 60 * DAY),
            stated_sensitivity: Some(15.0),
        }],
    }
}

fn acoustic_cal(channel: u16, days_ago: u64) -> CalEntry {
    CalEntry {
        key: CalKey {
            device: DeviceId("jack".into()),
            channel,
            mic: "MM1 34804".into(),
        },
        spl: SplCal {
            sensitivity: Db(120.5),
            method: CalMethod::Acoustic {
                calibrator_level: DbSpl(114.0),
            },
            freq: Hz(1000.0),
            measured: Dbfs(-6.5),
            calibrated_at: WallNs(NOW.0 - days_ago * DAY),
        },
    }
}

fn electrical_cal(channel: u16, days_ago: u64) -> CalEntry {
    CalEntry {
        spl: SplCal {
            sensitivity: Db(135.31),
            method: CalMethod::Electrical {
                connection: ElectricalConnection::InLine,
                volts: Volts(0.015),
                full_scale: Volts(1.5),
                mic_sensitivity: MvPerPa(15.0),
                mic_sensitivity_from: SensitivitySource::DataSheet {
                    label: "90°".into(),
                    file_name: "449350_34804_90Grad.txt".into(),
                },
                loading: Some(ac2_proto::model::MicLoading {
                    mic_impedance: ac2_proto::units::Ohms(330.0),
                    input_impedance: ac2_proto::units::Ohms(2000.0),
                }),
                uncertainty: Db(1.0),
            },
            freq: Hz(1000.0),
            measured: Dbfs(-40.0),
            calibrated_at: WallNs(NOW.0 - days_ago * DAY),
        },
        ..acoustic_cal(channel, days_ago)
    }
}

fn clock(relation: PeerRelation, ppm: Option<f64>) -> PeerClock {
    PeerClock {
        relation,
        ppm,
        span: ppm.map(|_| Seconds(60.0)),
        last_change: None,
        tracking: None,
    }
}

/// A rig with nothing remote: the sample state's odds and ends cleared.
fn lone(input_channels: Vec<u16>) -> State {
    let mut st = ac2_proto::samples::state();
    // A rig that opens nothing by itself at start.
    st.rig.monitor_at_start = false;
    st.rig.resume_stream_at_start = false;
    st.rig.resume_stream = None;
    st.rig.resume_progress = ac2_proto::model::ResumeProgress::Idle;
    st.stream = Stream {
        epoch: StreamEpoch(12),
        open: Some(open_stream(input_channels, 6)),
        stopped: None,
    };
    st.timing.drift = Some(Drift {
        ppm: 1.3,
        span: Seconds(2.0),
        warning: false,
        at: NOW,
    });
    st.clocks = Clocks {
        system: SystemClock::Synced { maxerror_us: 2500 },
        capture: Some(DeviceClock {
            device: DeviceId("jack".into()),
            rate: SampleClock::Measured {
                ppm: 1.0,
                span: Seconds(60.0),
                against: ClockBasis::SystemClock,
            },
        }),
        stamp_map: None,
        stamp_watch: None,
        rtc: ac2_proto::model::RtcState::NotRead,
    };
    st.remote = RemoteState {
        peers: Vec::new(),
        rigs: Vec::new(),
        inputs: Vec::new(),
        link_offset: None,
        transfers: Vec::new(),
        standing: Vec::new(),
    };
    st.inputs = Vec::new();
    st.pairs = Vec::new();
    st.mics = vec![mm1()];
    st.calibrations = Vec::new();
    st.line_calibrations = Vec::new();
    st.measurements.truncate(1);
    st.autosave = Autosave {
        state: AutosaveState::Saved,
        saved_at: Some(WallNs(NOW.0 - 120 * S)),
        log_failures: Vec::new(),
        rig_logs_held: false,
    };
    st.rig.damaged_files = Vec::new();
    st
}

/// pupu as a rig reported it: eight inputs and one of ac2pi-0ab1c6's, a transfer function
/// stopped by that rig's clock, and ketunkolo's levels still being measured.
fn pupu() -> State {
    let mut st = lone((0..8).chain([REMOTE_SLOT_0]).collect());
    let pi = "ac2 on ac2pi-0ab1c6";
    let remote = RemoteInput {
        slot: 0,
        rig: PI,
        rig_name: pi.into(),
        channel: 0,
    };
    if let Some(o) = &mut st.stream.open {
        o.config.remote_inputs = vec![remote];
    }
    let mut input = ac2_proto::samples::remote_state().inputs[0].clone();
    input.slot = 0;
    input.audio = RemoteAudio::Streaming;
    input.anchor = Some(Anchor::SystemTime);
    input.late_frames_hour = 1;
    input.slips = 0;
    let meas = st.measurements[0].id;
    st.measurements[0].config.name = "Reference -> usb-behku".into();
    if let Some(d) = st.delays.iter_mut().find(|d| d.meas == meas) {
        d.applied = Seconds(-0.145_062);
    }
    st.remote = RemoteState {
        peers: Vec::new(),
        rigs: vec![RemoteRig {
            rig: PI,
            name: pi.into(),
            link: RemoteLink::Up,
            clock: clock(
                PeerRelation::NotLocked {
                    reason: NotLockedReason::OwnClock { rig: PI, ppm: 7.8 },
                },
                Some(7.8),
            ),
            bytes_per_s: 400_000.0,
            window: 262_144,
        }],
        inputs: vec![input],
        link_offset: Some(Seconds(0.015)),
        transfers: vec![CrossRigTransfer {
            meas,
            rig: PI,
            side: RemoteSide::Measurement,
            state: CrossTfState::Stopped {
                why: StopWhy::NotLocked,
                held: true,
            },
            relock: None,
            slip: None,
            delay_drift: None,
            late: false,
        }],
        standing: vec![
            StandingRig {
                rig: PI,
                name: pi.into(),
                link: RemoteLink::Up,
                stream: Some(StandingStream {
                    sample_rate_hz: 96_000,
                    channels: vec![0],
                }),
                clock: clock(
                    PeerRelation::NotLocked {
                        reason: NotLockedReason::CrossRate {
                            ppm: 7.7,
                            over: Seconds(60.0),
                        },
                    },
                    Some(7.7),
                ),
                marks_since: Some(WallNs(NOW.0 - 917 * S)),
                counting: None,
                rule: None,
            },
            StandingRig {
                rig: KETUNKOLO,
                name: "ac2 on ketunkolo".into(),
                link: RemoteLink::Up,
                stream: Some(StandingStream {
                    sample_rate_hz: 96_000,
                    channels: (0..8).collect(),
                }),
                clock: clock(PeerRelation::Measuring, Some(-0.69)),
                marks_since: Some(WallNs(NOW.0 - 958 * S)),
                counting: Some(MinuteCount {
                    beyond: 2,
                    counted: 2,
                    needed: 10,
                    bound_ppm: 2.0,
                    enter_ppm: 1.8,
                }),
                rule: Some(CrossRule {
                    short: WindowBound {
                        span: Seconds(40.0),
                        bound_ppm: 3.0,
                    },
                    long: WindowBound {
                        span: Seconds(60.0),
                        bound_ppm: 2.0,
                    },
                    slow: None,
                    spread: ac2_proto::model::StampSpread::NotMeasured {
                        taken: Seconds(150e-6),
                    },
                    strict: Some(StrictReason::SlowFilling),
                    slow_held: None,
                }),
            },
        ],
    };
    st.inputs = vec![
        mic_input(0, Some("MM1 34804"), Some(PairSide::Left)),
        mic_input(1, Some("MM1 34804"), Some(PairSide::Right)),
        line_input(2, None),
        line_input(4, Some(PairSide::Left)),
        line_input(5, Some(PairSide::Right)),
        mic_input(REMOTE_SLOT_0, None, None),
    ];
    st.pairs = vec![
        Pair {
            left: 0,
            right: 1,
            name: None,
        },
        Pair {
            left: 4,
            right: 5,
            name: None,
        },
    ];
    st.calibrations = vec![electrical_cal(0, 43), acoustic_cal(1, 27)];
    st.autosave.state = AutosaveState::Pending;
    st
}

/// Rig names of 20 characters (after *ac2 on*) leave no line past the page and no word of
/// a RIGS row cut: a row too wide beside the columns takes its cells one under the other.
#[test]
fn twenty_character_rig_names_wrap_without_cutting_a_word() {
    let mut st = pupu_tracked();
    st.remote.rigs[0].name = "ac2 on front-of-house-delay".into();
    for s in &mut st.remote.standing {
        if s.name == "ac2 on ketunkolo" {
            s.name = "ac2 on stage-left-fill-01".into();
        }
    }
    let t = page("pupu", &st, false);
    assert!(widest(&t) <= PAGE, "{t}");
    let rigs = t
        .split("\n\n")
        .find(|s| s.starts_with("RIGS"))
        .expect("a RIGS section");
    let flat = rigs
        .lines()
        .map(|l| l.trim_start_matches('!').trim())
        .collect::<Vec<_>>()
        .join(" ");
    for said in [
        "ac2 on front-of-house-delay",
        "TRACKED +7.3 ppm, its clock followed",
        "measure across: yes",
        "ac2 on stage-left-fill-01",
        "measuring clocks… at most 8 min",
        "measure across: no",
        "no audio from it",
    ] {
        assert!(flat.contains(said), "{said}: {rigs}");
    }
    // Both rows fit their line beside the columns; the levels-only rig's answer breaks
    // at its separator.
    assert!(
        rigs.lines()
            .any(|l| l.starts_with("  ac2 on stage-left-fill-01")
                && l.ends_with("measure across: no")),
        "{rigs}"
    );
}

fn widest(t: &str) -> usize {
    t.lines().map(|l| l.chars().count()).max().unwrap_or(0)
}

#[test]
fn pupu_reads_at_a_glance() {
    let t = page("pupu", &pupu(), false);
    golden("pupu", &t);
    assert!(widest(&t) <= PAGE, "{}", widest(&t));
}

#[test]
fn pupu_verbose_adds_identifiers_and_the_long_words() {
    let t = page("pupu", &pupu(), true);
    golden("pupu_verbose", &t);
}

/// A watched capture stream: `-v` adds its stamps' line under the clock's, the short page
/// leaves it out.
#[test]
fn the_capture_stamps_line_is_verbose_only() {
    let mut st = pupu();
    st.clocks.stamp_watch = ac2_proto::samples::clocks().stamp_watch;
    assert!(st.clocks.stamp_watch.is_some());
    let clock_row = |t: &str| -> Vec<String> {
        t.lines()
            .skip_while(|l| !l.starts_with("  clock"))
            .take_while(|l| !l.is_empty())
            .map(str::to_owned)
            .collect()
    };
    let t = page("pupu", &st, true);
    assert_eq!(
        clock_row(&t),
        PUPU_STAMPS_CLOCK.lines().collect::<Vec<_>>(),
        "{t}"
    );
    assert!(!page("pupu", &st, false).contains("capture stamps"));
}

const PUPU_STAMPS_CLOCK: &str = "  clock   one clock · drift +1.3 ppm over 2.0 s
          one callback for input and output
          ok · system time corrected
          sample clock +1 ppm against the system clock over the last 60 s
          system time OS bound ±2.5 ms
          capture stamps: scatter ±38 µs · moves told beyond ±250 µs · 1 move since the stream \
opened, the last at sample 3456000: −1.33 ms and stayed (the capture path's delay fell)";

#[test]
fn each_rig_is_named_once_and_no_remote_input_by_number() {
    let t = page("pupu", &pupu(), false);
    let rigs = t
        .split("\n\n")
        .find(|s| s.starts_with("RIGS"))
        .expect("a RIGS section");
    assert_eq!(rigs.matches("ac2 on ac2pi-0ab1c6").count(), 1, "{rigs}");
    assert_eq!(rigs.matches("ac2 on ketunkolo").count(), 1, "{rigs}");
    assert!(!t.contains("32769"), "{t}");
}

#[test]
fn trouble_lines_and_only_they_start_with_a_bang() {
    let t = page("pupu", &pupu(), false);
    let bangs: Vec<&str> = t.lines().filter(|l| l.starts_with('!')).collect();
    assert!(
        bangs[0].starts_with("! ac2 on ac2pi-0ab1c6 ") && bangs[0].contains("CLOCKS NOT LOCKED"),
        "{bangs:?}"
    );
    assert!(
        bangs
            .iter()
            .any(|l| l.starts_with("! Reference -> usb-behku"))
    );
    // A late frame in the hour is trouble for the input it came on; uncalibrated is not.
    assert!(bangs.iter().any(|l| l.contains("in 1 streaming")));
    assert!(
        !bangs.iter().any(|l| l.contains("uncalibrated")),
        "{bangs:?}"
    );
    for l in t.lines().filter(|l| !l.starts_with('!')) {
        assert!(
            l.is_empty() || l.starts_with("  ") || l.starts_with(char::is_alphanumeric),
            "{l}"
        );
    }
}

#[test]
fn levels_disagreeing_with_the_session_are_flagged() {
    let mut st = pupu();
    st.remote.standing[0].clock = clock(PeerRelation::Agree, Some(0.12));
    let t = page("pupu", &st, true);
    assert_eq!(t.matches("levels: clocks agree").count(), 1, "{t}");
    // The plain page flags it too: two verdicts on one pair of clocks that disagree.
    let t = page("pupu", &st, false);
    let line = t
        .lines()
        .find(|l| l.contains("levels: clocks agree"))
        .unwrap_or_else(|| panic!("{t}"));
    assert!(line.starts_with('!'), "{line}");
    // Where they agree, the plain page says nothing of the levels.
    let t = page("pupu", &pupu(), false);
    assert!(!t.contains("levels:"), "{t}");
}

#[test]
fn a_lone_rig_with_one_mic_has_no_rigs_or_measurements() {
    let mut st = lone(vec![0, 1]);
    st.inputs = vec![mic_input(0, Some("MM1 34804"), None)];
    st.calibrations = vec![acoustic_cal(0, 3)];
    let t = page("ac2 on studio", &st, false);
    golden("lone", &t);
    assert!(widest(&t) <= PAGE, "{}", widest(&t));
    let v = page("ac2 on studio", &st, true);
    golden("lone_verbose", &v);
}

#[test]
fn a_daemon_with_no_session_open_says_closed() {
    let mut st = lone(vec![]);
    st.stream.open = None;
    st.stream.stopped = None;
    let t = page("ac2 on studio", &st, false);
    assert_eq!(
        t,
        "ac2 on studio   ac2d 0.1.0+202486c6\n\
         \x20 time          ok · system time corrected\n\
         \n\
         AUDIO   closed\n\
         \n\
         AUTOSAVE   autosaved 2 min ago"
    );
}

/// A meter without network: what its time rests on, and so what a power cut does to its
/// Leq windows, is on the page, the RTC's state said as read.
#[test]
fn an_uncorrected_meter_says_what_its_time_rests_on() {
    use ac2_proto::model::{RtcState, SystemClock};
    let mut st = lone(vec![]);
    st.stream.open = None;
    st.stream.stopped = None;
    st.clocks.system = SystemClock::Unsynced {
        maxerror_us: 16_000_000,
    };
    let over = "Leq windows start over after a power cut";
    let cases = [
        (
            RtcState::Valid,
            "time from the RTC · Leq windows carry across a power cut unless corrected first"
                .to_owned(),
        ),
        (RtcState::Invalid, format!("RTC time invalid · {over}")),
        (RtcState::Absent, format!("no RTC · {over}")),
        (
            RtcState::Disagrees { by_s: 7 },
            format!("RTC and system time disagree by 7 s · {over}"),
        ),
    ];
    for (rtc, line) in cases {
        st.clocks.rtc = rtc;
        let t = page("ac2 on meter", &st, false);
        // With no stream this row is the only one to say the system time's state: once.
        assert_eq!(
            t,
            format!(
                "ac2 on meter   ac2d 0.1.0+202486c6\n  time         system time not corrected \
                 (unsynchronised)\n               {line}\n\nAUDIO   closed\n\n\
                 AUTOSAVE   autosaved 2 min ago"
            )
        );
        assert_eq!(t.matches("not corrected").count(), 1, "{t}");
    }
}

/// The system time's state is said exactly once, stream open or not, whatever it is; what
/// a power cut does follows it without saying it again.
#[test]
fn the_system_time_is_said_once_with_or_without_a_stream() {
    use ac2_proto::model::{RtcState, SystemClock};
    let cases = [
        (
            SystemClock::Unsynced {
                maxerror_us: 16_000_000,
            },
            "system time not corrected (unsynchronised)",
            Some("no RTC · Leq windows start over after a power cut"),
        ),
        (
            SystemClock::NotStated,
            "system time not stated by this OS",
            None,
        ),
        (
            SystemClock::Synced { maxerror_us: 3027 },
            "ok · system time corrected",
            None,
        ),
    ];
    for open in [true, false] {
        for (system, state, cut) in cases {
            let mut st = lone(vec![0]);
            if !open {
                st.stream.open = None;
            }
            st.clocks.system = system;
            st.clocks.rtc = RtcState::Absent;
            let t = page("ac2 on meter", &st, false);
            assert_eq!(t.matches(state).count(), 1, "{t}");
            assert_eq!(t.matches("system time").count(), 1, "{t}");
            if let Some(cut) = cut {
                assert_eq!(t.matches(cut).count(), 1, "{t}");
            }
            assert!(!t.contains("power cut") || cut.is_some(), "{t}");
        }
    }
}

#[test]
fn stopped_audio_failed_autosave_and_damaged_files_are_trouble() {
    let mut st = lone(vec![0]);
    st.stream.stopped = Some(AudioStopped {
        since: WallNs(NOW.0 - 12 * S),
        cause: StopCause::HostEnded,
        recovery: Recovery::Waiting {
            attempt: 2,
            error: "the simulated device is gone".into(),
            next_at: WallNs(NOW.0 + 3 * S),
        },
    });
    st.autosave.state = AutosaveState::Failed {
        reason: "disk full".into(),
    };
    st.rig.damaged_files.push(DamagedFile {
        kind: StateFile::Calibrations,
        cause: SetAsideCause::Damaged,
        path: "/c/calibrations.json".into(),
        set_aside_as: Some("/c/calibrations.json.damaged-5".into()),
        reason: "expected value; started without it".into(),
        start_max_level: None,
        at: WallNs(0),
    });
    let t = page("pupu", &st, false);
    assert!(
        t.contains("\n! audio   STOPPED · audio host ended the stream at "),
        "{t}"
    );
    assert!(t.contains(" · reopening (attempt 2, next in 3 s)\n"), "{t}");
    assert!(
        t.contains(
            "AUTOSAVE\n!           FAILED: disk full\n! damaged   calibrations calibrations.json \
             damaged: expected value; started without it; set aside as calibrations.json.damaged-5"
        ),
        "{t}"
    );
    let v = page("pupu", &st, true);
    assert!(
        v.contains("attempt 2 failed: the simulated device is gone · next in 3 s"),
        "{v}"
    );
}

/// A file of another format version is a trouble row of its own, in the scene's words:
/// whole, both versions, and the max level the start began at without its rig settings.
#[test]
fn a_file_of_another_format_is_trouble_in_its_own_words() {
    let mut st = lone(vec![0]);
    st.rig.damaged_files.push(DamagedFile {
        kind: StateFile::RigSettings,
        cause: SetAsideCause::OtherVersion {
            found: 16,
            reads: 18,
        },
        path: "/c/rig.json".into(),
        set_aside_as: Some("/c/rig.json.v16".into()),
        reason: "no max level read: this start began at −50.0 dBFS".into(),
        start_max_level: Some(ac2_proto::units::Dbfs(-50.0)),
        at: WallNs(0),
    });
    let t = page("pupu", &st, false);
    assert!(
        t.contains(
            "! other format   rig settings rig.json set aside: written by format 16, this \
             build reads 18; no max level read: this start began at −50.0 dBFS\n\
             !                kept as rig.json.v16"
        ),
        "{t}"
    );
}

/// Autosave off for the run (its folder held) is trouble, with the daemon's reason.
#[test]
fn autosave_off_for_this_run_is_trouble() {
    let mut st = lone(vec![0]);
    st.autosave.state = AutosaveState::OffThisRun {
        reason: "autosave folder of another format; move it away, restart ac2d".into(),
    };
    let t = page("pupu", &st, false);
    assert!(
        t.contains(
            "AUTOSAVE\n!          OFF FOR THIS RUN: autosave folder of another format; move it \
             away, restart ac2d"
        ),
        "{t}"
    );
}

/// A rig meter whose log folder was held at start reads as without a log this run.
#[test]
fn a_rig_meter_without_a_log_this_run_is_trouble() {
    let mut st = lone(vec![0]);
    let mut m = ac2_proto::samples::spl_measurement();
    m.config.scope = ac2_proto::model::MeasScope::Rig;
    m.config.name = "Stage".into();
    st.measurements = vec![m];
    st.autosave.rig_logs_held = true;
    let t = page("pupu", &st, false);
    assert!(
        t.contains("! log      NOT SAVED: Stage: no log this run"),
        "{t}"
    );
}

/// A max level in force for this run only is trouble under AUDIO.
#[test]
fn a_level_not_stored_is_trouble() {
    let mut st = lone(vec![0]);
    st.generator.ceiling = ac2_proto::units::Dbfs(-30.0);
    st.generator.ceiling_not_stored = Some(ac2_proto::model::CeilingNotStored {
        reason: "x".into(),
        restart_takes: None,
    });
    let t = page("pupu", &st, false);
    assert!(
        t.contains("! max level   −30.0 dBFS · for this run only: not stored"),
        "{t}"
    );
}

#[test]
fn a_stale_local_daemon_says_how_to_restart_it() {
    let st = lone(vec![0]);
    let t = text(&Input {
        welcome: &welcome("pupu"),
        stream: &st.stream,
        state: &st,
        build: Build::Stale {
            daemon: "0.1.0+aaaa".into(),
            ours: "0.1.0+bbbb".into(),
        },
        now: NOW,
        offset_s: &utc,
        verbose: false,
        health: None,
    });
    assert!(
        t.starts_with(
            "pupu      ac2d 0.1.0+202486c6\n\
             ! STALE   daemon build 0.1.0+aaaa, this ac2 is 0.1.0+bbbb\n\
             !         restart it: `ac2 daemon stop && ac2 daemon start`\n"
        ),
        "{t}"
    );
}

#[test]
fn audio_says_what_a_restart_opens() {
    let mut st = lone(vec![0, 1]);
    assert!(!page("pi", &st, false).contains("at start"));
    st.rig.resume_stream_at_start = true;
    st.rig.resume_stream = st.stream.open.as_ref().map(OpenStream::as_opened);
    let t = page("pi", &st, false);
    assert!(
        t.contains("at start") && t.contains("reopens this stream (resume)"),
        "{t}"
    );
    st.stream.open = None;
    let t = page("pi", &st, false);
    assert!(t.contains("· 2 in · 6 out · loopback (resume)"), "{t}");
    st.rig.resume_progress = ac2_proto::model::ResumeProgress::Waiting {
        window_s: 120,
        error: "no such device".into(),
    };
    let t = page("pi", &st, false);
    assert!(t.contains("resuming: waiting for "), "{t}");
    st.rig.resume_progress = ac2_proto::model::ResumeProgress::Idle;
    st.rig.resume_not_stored = Some("Read-only file system (os error 30)".into());
    let t = page("pi", &st, false);
    assert!(
        t.contains("a restart still reopens") && t.contains("could not be stored"),
        "{t}"
    );
    st.rig.resume_not_stored = None;
    st.rig.resume_stream = None;
    st.rig.monitor_at_start = true;
    let t = page("pi", &st, false);
    assert!(
        t.contains("nothing to resume; capture only for the rig meters (monitor)"),
        "{t}"
    );
}

#[test]
fn consecutive_channels_collapse_to_ranges() {
    assert_eq!(channel_ranges(&[0, 1, 2, 3, 4, 5, 6, 7]), "1–8");
    assert_eq!(channel_ranges(&[0, 1, 4, 6, 7, 8]), "1, 2, 5, 7–9");
    assert_eq!(channel_ranges(&[3]), "4");
    assert_eq!(channel_ranges(&[]), "");
}

#[test]
fn the_header_cuts_the_build_to_its_commit() {
    assert_eq!(
        server_short("ac2d 0.1.0 (build 0.1.0+202486c60e44)"),
        "ac2d 0.1.0+202486c6"
    );
    assert_eq!(server_short("ac2d 0.1.0 (build abc)"), "ac2d abc");
    assert_eq!(server_short("some daemon"), "some daemon");
}

/// pupu with ac2pi-0ab1c6's mic resampled onto its clock: the transfer function averages.
fn pupu_tracked() -> State {
    let mut st = pupu();
    let tracked = ac2_proto::samples::remote_state()
        .rigs
        .into_iter()
        .find(|x| {
            x.clock.relation == PeerRelation::Tracked
                && matches!(
                    x.clock.tracking.map(|t| t.mode),
                    Some(TrackingMode::Tracking { .. })
                )
        })
        .expect("a tracked rig");
    st.remote.rigs[0].clock = tracked.clock;
    st.remote.transfers[0].state = CrossTfState::Running;
    st
}

#[test]
fn a_tracked_rig_reads_tracked_with_its_rate_and_no_trouble() {
    let st = pupu_tracked();
    let t = page("pupu", &st, false);
    golden("pupu_tracked", &t);
    assert!(widest(&t) <= PAGE, "{}", widest(&t));
    golden("pupu_tracked_verbose", &page("pupu", &st, true));
    let rigs = t
        .split("\n\n")
        .find(|s| s.starts_with("RIGS"))
        .expect("a RIGS section");
    assert!(
        rigs.lines()
            .any(|l| l.starts_with("  ac2 on ac2pi-0ab1c6") && l.contains("TRACKED +7.3 ppm")),
        "{rigs}"
    );
    assert!(!t.contains("NOT LOCKED"), "{t}");
}

#[test]
fn a_tracked_rig_whose_stamps_stop_is_trouble() {
    let mut st = pupu_tracked();
    st.remote.rigs[0].clock.tracking = Some(ac2_proto::model::Tracking {
        mode: TrackingMode::Coasting {
            rate_ppm: 7.31,
            phase_sd: Seconds(30.1e-6),
            since_stamp: Seconds(12.0),
        },
        reacquired: 0,
        spread: ac2_proto::model::StampSpread::Measured {
            spread: ac2_proto::units::Seconds(30e-6),
        },
        step_bound: None,
        lag: None,
    });
    let t = page("pupu", &st, false);
    assert!(
        t.lines().any(|l| l.starts_with("! ac2 on ac2pi-0ab1c6")
            && l.contains("TRACKED +7.3 ppm, its clock followed · no capture stamps for 12 s")),
        "{t}"
    );
}

#[test]
fn the_load_is_named_under_the_audio_and_overload_is_trouble() {
    use ac2_proto::frame::{AudioHealth, Busiest, DaemonHealth, LoadOwner, ThreadLoad};
    let st = lone(vec![0]);
    let health_with =
        |share: f64, xruns: u64, lost_blocks: u64, dropped_blocks: u64, late_handoffs: u64| {
            DaemonHealth {
                host: "pupu".into(),
                cpu: Some(0.2),
                audio: Some(AudioHealth {
                    load: Some(0.12),
                    peak: Some(0.3),
                    xruns,
                    fanout: Some(ThreadLoad {
                        load: share,
                        peak: Some(0.95),
                    }),
                    jobs: None,
                    queue: None,
                    busiest: Some(Busiest {
                        owner: LoadOwner::Fanout,
                        share,
                    }),
                    lost_blocks,
                    dropped_blocks,
                    late_handoffs,
                }),
            }
        };
    let health = |share: f64, lost_blocks: u64, dropped_blocks: u64| {
        health_with(share, 2, lost_blocks, dropped_blocks, 0)
    };
    let page = |d: &DaemonHealth| {
        text(&Input {
            welcome: &welcome("pupu"),
            stream: &st.stream,
            state: &st,
            build: Build::Same,
            now: NOW,
            offset_s: &utc,
            verbose: false,
            health: Some(d),
        })
    };
    let rows = |t: &str| -> Vec<String> {
        t.lines()
            .skip_while(|l| !l.trim_start().starts_with("load") && !l.contains(" load "))
            .take(3)
            .map(str::to_owned)
            .collect()
    };
    let quiet = page(&health_with(0.4, 0, 0, 0, 0));
    let r = rows(&quiet);
    assert!(
        r[0].contains("load") && r[0].ends_with("DSP 40 % fan-out"),
        "{quiet}"
    );
    assert!(!r[0].starts_with('!'), "{quiet}");
    assert!(
        r[1].trim() == "% mean/peak: callback 12/30 · fan-out 40/95",
        "{quiet}"
    );
    assert!(
        r[2].contains("lost ")
            && r[2].ends_with("0 xruns · 0 blocks lost · 0 late hand-offs since audio opened"),
        "{quiet}"
    );
    assert!(!r[2].starts_with('!'), "{quiet}");
    // Late hand-offs alone lose no audio: listed, not trouble.
    let late = page(&health_with(0.4, 0, 0, 0, 37));
    let r = rows(&late);
    assert!(
        !r[2].starts_with('!')
            && r[2].ends_with("0 xruns · 0 blocks lost · 37 late hand-offs since audio opened"),
        "{late}"
    );
    // An xrun lost audio at the device: trouble.
    let xrun = page(&health_with(0.4, 2, 0, 0, 37));
    let r = rows(&xrun);
    assert!(
        r[2].starts_with('!')
            && r[2].ends_with("2 xruns · 0 blocks lost · 37 late hand-offs since audio opened"),
        "{xrun}"
    );
    let loaded = page(&health(0.82, 12, 0));
    let r = rows(&loaded);
    assert!(
        r[0].starts_with('!') && r[0].ends_with("DSP 82 % fan-out"),
        "{loaded}"
    );
    assert!(
        r[2].starts_with('!') && r[2].contains("12 blocks lost"),
        "{loaded}"
    );
    // Blocks dropped at capture count as lost, and the row says how many they were.
    let dropped = page(&health(0.4, 12, 5));
    let r = rows(&dropped);
    assert!(
        r[2].starts_with('!')
            && r[2].ends_with(
                "2 xruns · 17 blocks lost (5 at capture) · 0 late hand-offs since audio opened"
            ),
        "{dropped}"
    );
}

/// The page against its golden copy in `golden/`; `AC2_BLESS=1` writes the copy instead, to
/// be read before it is committed.
fn golden(name: &str, got: &str) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src/status/golden")
        .join(format!("{name}.txt"));
    if std::env::var_os("AC2_BLESS").is_some() {
        std::fs::write(&path, got).expect("the golden copy written");
        return;
    }
    let want = std::fs::read_to_string(&path).expect("a golden copy");
    assert_eq!(got, want, "{name}");
}
