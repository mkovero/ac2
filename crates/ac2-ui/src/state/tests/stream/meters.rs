//! Reducer tests of the stream meters, the sweep progress strip, recording and new measurements.

use super::*;
use ac2_proto::samples::OneGen;

#[test]
fn input_meters_follow_the_dialog() {
    use ac2_client::{Latest, TopicFrame};
    use ac2_proto::frame::{ClipFlags, PreviewLevelsFrame, PreviewLevelsMeta, StreamLevelsFrame};
    use ac2_proto::topic::Topic;
    use ac2_proto::{Frame, FrameData};
    let mut t = T::new();
    let frame = |data: FrameData| TopicFrame {
        topic: data.topic(),
        frame: Arc::new(Frame {
            stamp: ac2_proto::samples::stamp(None),
            data,
        }),
        received: Instant::now(),
        since_new: std::time::Duration::ZERO,
        age: Some(0.0),
        stale: false,
        broken: false,
    };
    let mut latest = Latest::default();
    for f in [
        frame(FrameData::StreamLevels(StreamLevelsFrame {
            meta: ac2_proto::frame::StreamLevelsMeta {
                channels: vec![0, 1],
                ballistic: Default::default(),
                pairs: vec![],
                sources: vec![],
                remote: Vec::new(),
            },
            peak: vec![-10.0, -30.0],
            rms: vec![-20.0, -40.0],
            clip: vec![ClipFlags::NONE, ClipFlags::HELD],
            ppm: vec![f32::NEG_INFINITY; 2],
            true_peak: vec![f32::NEG_INFINITY; 2],
            max: vec![f32::NEG_INFINITY; 2],
            overs: vec![0; 2],
            pair_levels: vec![],
            loudness: vec![],
        })),
        frame(FrameData::PreviewLevels(PreviewLevelsFrame {
            meta: PreviewLevelsMeta {
                backend: BackendKind::Fake,
                device: DeviceId("fake:loop".into()),
                channels: vec![0, 1, 2, 3],
                inputs: vec![],
                pairs: vec![],
                ballistic: Default::default(),
                sources: vec![],
            },
            peak: vec![-6.0, f32::NEG_INFINITY, -50.0, -50.0],
            rms: vec![-12.0, f32::NEG_INFINITY, -60.0, -60.0],
            clip: vec![ClipFlags::NONE; 4],
            ppm: vec![f32::NEG_INFINITY; 4],
            true_peak: vec![f32::NEG_INFINITY; 4],
            max: vec![f32::NEG_INFINITY; 4],
            overs: vec![0; 4],
            pair_levels: vec![],
            loudness: vec![],
        })),
    ] {
        latest.frames.insert(f.topic.to_string().into(), f);
    }
    assert!(latest.get(&Topic::PreviewLevels).is_some());
    t.st.rig.data = Some(Arc::new(crate::conn::DataSnapshot {
        latest,
        grids: Default::default(),
        drained: Instant::now(),
    }));
    // A measurement dialog shows the stream's meters.
    t.st.apply(Msg::Command(CommandId::NewTransfer), &t.keys);
    let m = t.st.input_meters();
    assert_eq!(m.len(), 2);
    assert_eq!(m[&0].text, "\u{2212}20.0");
    assert_eq!(m[&1].state, ac2_scene::meter::MeterState::Clip);
    t.key("Escape");
    // The stream dialog on a device the stream does not capture: its preview.
    open_dialog(&mut t, backends(true));
    let m = t.st.input_meters();
    assert_eq!(m.len(), 4);
    assert_eq!(m[&0].text, "\u{2212}12.0");
    assert_eq!(m[&1].state, ac2_scene::meter::MeterState::Silent);
}

/// The sidebar's always-on meters: every captured input by name and role, its reading,
/// and what the running sweep (else the selected measurement) uses it as.
#[test]
fn sidebar_meters_name_every_stream_input_by_role() {
    use ac2_client::{Latest, TopicFrame};
    use ac2_proto::frame::{ClipFlags, StreamLevelsFrame};
    use ac2_proto::{Frame, FrameData};
    use ac2_scene::meter::{InputUse, MeterState};
    let mut t = T::new();
    let mut s = daemon_state();
    if let Some(o) = &mut s.stream.open {
        o.backend = BackendKind::Fake;
        o.config.input_channels = vec![0, 1, 2];
        o.config.loopback = Some(LoopbackRoute {
            output: 0,
            input: 0,
        });
    }
    s.inputs = vec![InputSetup {
        channel: 1,
        kind: InputKind::Mic {
            mic: Some("MM1 34804".into()),
            curve: CurveChoice::Curve {
                label: "90°".into(),
            },
        },
        pair: None,
    }];
    s.mics = vec![mm1()];
    t.conn(mirror(s.clone()));
    let labels = |t: &T| -> Vec<(String, Option<InputUse>)> {
        t.st.stream_inputs()
            .into_iter()
            .map(|r| (r.label, r.used))
            .collect()
    };
    // Before the device list: the mic's name, else `Input N`, with the role.
    assert_eq!(
        labels(&t),
        vec![
            ("Input 1 · reference".into(), Some(InputUse::Reference)),
            (
                "MM1 34804 · 90° · mic (in 2)".into(),
                Some(InputUse::Measurement)
            ),
            // Undeclared: what the daemon takes it for (an unnamed mic), said so.
            ("Input 3 · mic".into(), None),
        ]
    );
    // The device's channel names once listed.
    t.conn(ConnEvent::Devices(Ok(backends(true))));
    assert_eq!(
        labels(&t),
        vec![
            (
                "Loop return · reference (in 1)".into(),
                Some(InputUse::Reference)
            ),
            (
                "MM1 34804 · 90° · mic (in 2)".into(),
                Some(InputUse::Measurement)
            ),
            ("Line 3 · mic (in 3)".into(), None),
        ]
    );
    // Readings from the stream's meters; an input without one reads as no data.
    let mut latest = Latest::default();
    let data = FrameData::StreamLevels(StreamLevelsFrame {
        meta: ac2_proto::frame::StreamLevelsMeta {
            channels: vec![0, 1],
            ballistic: Default::default(),
            pairs: vec![],
            sources: vec![],
            remote: Vec::new(),
        },
        peak: vec![-10.0, -1.0],
        rms: vec![-20.0, -12.0],
        clip: vec![ClipFlags::NONE, ClipFlags::HELD],
        ppm: vec![f32::NEG_INFINITY; 2],
        true_peak: vec![f32::NEG_INFINITY; 2],
        max: vec![f32::NEG_INFINITY; 2],
        overs: vec![0; 2],
        pair_levels: vec![],
        loudness: vec![],
    });
    let f = TopicFrame {
        topic: data.topic(),
        frame: Arc::new(Frame {
            stamp: ac2_proto::samples::stamp(None),
            data,
        }),
        received: Instant::now(),
        since_new: std::time::Duration::ZERO,
        age: Some(0.0),
        stale: false,
        broken: false,
    };
    latest.frames.insert(f.topic.to_string().into(), f);
    t.st.rig.data = Some(Arc::new(crate::conn::DataSnapshot {
        latest,
        grids: Default::default(),
        drained: Instant::now(),
    }));
    let rows = t.st.stream_inputs();
    assert_eq!(rows[0].reading.with_unit(), "\u{2212}20.0 dBFS");
    assert_eq!(rows[0].reading.state, MeterState::Signal);
    assert_eq!(rows[1].reading.state, MeterState::Clip);
    assert_eq!(rows[2].reading.state, MeterState::NoData);

    // A running sweep's inputs are the marked ones while it runs.
    let mut run = sweep_run(SweepStatus::Playing {
        level: 1,
        repeat: 1,
    });
    run.reference_input = 2;
    s.sweep = Some(run);
    t.conn(mirror(s.clone()));
    let used: Vec<_> = labels(&t).into_iter().map(|(_, u)| u).collect();
    assert_eq!(
        used,
        vec![None, Some(InputUse::Measurement), Some(InputUse::Reference)]
    );
}

/// The meters stay subscribed while a stream is open, whatever dialog opens and closes,
/// and the subscription ends with the stream.
#[test]
fn stream_meters_stay_subscribed_while_a_stream_is_open() {
    let mut t = T::disconnected();
    connected_to(&mut t, "local daemon");
    let r = t.conn(mirror(daemon_state()));
    assert!(
        r.iter().any(|x| matches!(x, Request::Meters(true))),
        "{r:?}"
    );
    let r = t.st.apply(Msg::Command(CommandId::NewTransfer), &t.keys);
    assert!(!r.iter().any(|x| matches!(x, Request::Meters(_))), "{r:?}");
    let r = t.key("Escape");
    assert!(!r.iter().any(|x| matches!(x, Request::Meters(_))), "{r:?}");
    let r = t.conn(mirror(no_stream_state()));
    assert!(
        r.iter().any(|x| matches!(x, Request::Meters(false))),
        "{r:?}"
    );
}

/// A set of sweeps on the progress strip: which one of how many, the bar, the time left
/// counted from when each step was seen, analysing, and gone once it ends.
#[test]
fn sweep_progress_strip_counts_steps_and_time_left() {
    let mut t = T::new();
    let tick = |t: &mut T, now_s: f64| {
        t.st.apply(Msg::Tick { now_s, dt_s: 0.02 }, &t.keys);
    };
    tick(&mut t, 10.0);
    assert_eq!(t.st.operation(), None);
    let mut s = daemon_state();
    s.generator.set_owner(Some(ClientId("c1".into())));
    s.generator.set_armed(true);
    s.generator.set_firing(true);
    let mut run = sweep_run(SweepStatus::Playing {
        level: 1,
        repeat: 1,
    });
    run.repeats = 2;
    // Each step: 3.1 s of sweep and 1 s of silence.
    s.sweep = Some(run.clone());
    t.conn(mirror(s.clone()));
    let p = t.st.operation().expect("progress");
    assert_eq!(p.title, "sweep \"Run 1\"");
    assert_eq!(p.step, "sweep 1 of 2");
    assert_eq!(p.fraction, 0.0);
    assert_eq!(p.remaining.as_deref(), Some("about 9 s left"));
    tick(&mut t, 12.05);
    let p = t.st.operation().expect("progress");
    assert!((p.fraction - 0.25).abs() < 1e-3, "{}", p.fraction);
    assert_eq!(p.remaining.as_deref(), Some("about 7 s left"));

    tick(&mut t, 14.0);
    run.status = SweepStatus::Playing {
        level: 1,
        repeat: 2,
    };
    s.sweep = Some(run.clone());
    t.conn(mirror(s.clone()));
    let p = t.st.operation().expect("progress");
    assert_eq!(p.step, "sweep 2 of 2");
    assert!((p.fraction - 0.5).abs() < 1e-3, "{}", p.fraction);
    assert_eq!(p.remaining.as_deref(), Some("about 5 s left"));

    // Stop (the strip's button sends the same command as Esc).
    let r = t.st.apply(Msg::Command(CommandId::StimulusStop), &t.keys);
    assert!(r.iter().any(|x| matches!(x, Request::StimStop)), "{r:?}");

    run.status = SweepStatus::Analysing;
    s.sweep = Some(run.clone());
    t.conn(mirror(s.clone()));
    let p = t.st.operation().expect("progress");
    assert_eq!(p.step, "analysing…");
    assert_eq!(p.remaining, None);

    run.status = SweepStatus::Failed {
        reason: SweepFailure::Stopped,
        msg: "stopped".into(),
        traces: Vec::new(),
        missing: Vec::new(),
    };
    s.sweep = Some(run);
    t.conn(mirror(s));
    assert_eq!(t.st.operation(), None);
    assert_eq!(t.st.rig.sweep.step_seen, None);
}

#[test]
fn record_toggles_and_the_indicator_names_the_inputs() {
    let mut t = T::new();
    assert_eq!(t.st.recording_label(), None);
    let r = t.st.apply(Msg::Command(CommandId::Record), &t.keys);
    let [
        Request::Call {
            cmd: Command::RecStart { request },
            ..
        },
    ] = r.as_slice()
    else {
        panic!("{r:?}");
    };
    assert_eq!(request.inputs, vec![0, 1], "every input of the stream");
    assert_eq!(request.max_duration, Seconds(RECORD_MAX_S));

    let mut s = daemon_state();
    s.recording = Some(RecordingRun {
        name: "rec-x".into(),
        path: "/r/rec-x.wav".into(),
        inputs: vec![0, 1],
        sample_rate_hz: 48_000,
        stream_epoch: s.stream.epoch,
        start_sample: SampleIndex(0),
        started_at: WallNs(0),
        started_by: ClientId("c1".into()),
        frames: 48_000 * 5,
        bytes: 116 + 48_000 * 5 * 8,
        discontinuities: 0,
        remote_gaps: Default::default(),
        max_duration: Seconds(RECORD_MAX_S),
        max_bytes: None,
        status: RecordingStatus::Recording,
    });
    t.conn(mirror(s.clone()));
    let l = t.st.recording_label().expect("indicator");
    assert_eq!(l.text, "REC 0:05 · 1.9 MB");
    assert!(
        l.detail == "/r/rec-x.wav\nInput 1, Input 2 · stops after 1 h 00 min",
        "{}",
        l.detail
    );
    let r = t.st.apply(Msg::Command(CommandId::Record), &t.keys);
    assert!(
        matches!(
            r.as_slice(),
            [Request::Call {
                cmd: Command::RecStop,
                ..
            }]
        ),
        "{r:?}"
    );

    // No stream, nothing recording: the toggle says how to open one.
    t.conn(mirror(no_stream_state()));
    assert!(
        t.st.apply(Msg::Command(CommandId::Record), &t.keys)
            .is_empty()
    );
    assert!(t.last_toast().contains("no audio I/O to record"));

    // Replay asks for the recording and plays it in real time.
    t.st.apply(Msg::Command(CommandId::ReplayRecording), &t.keys);
    t.text("rec-x");
    let r = t.key("Enter");
    assert!(
        matches!(r.as_slice(), [Request::Call { cmd: Command::StreamReplay {
            recording: RecordingRef::Name { name },
            pace: ReplayPace::Realtime,
        }, .. }] if name == "rec-x"),
        "{r:?}"
    );
}

#[test]
fn close_stream_and_delete_measurement() {
    let mut t = T::new();
    let r = t.st.apply(Msg::Command(CommandId::CloseStream), &t.keys);
    assert!(
        matches!(
            r.as_slice(),
            [Request::Call {
                cmd: Command::StreamClose,
                ..
            }]
        ),
        "{r:?}"
    );
    t.st.apply(Msg::Command(CommandId::DeleteSelected), &t.keys);
    let r = t.key("Delete");
    assert!(
        matches!(r.as_slice(), [Request::Call { cmd: Command::MeasDelete { meas: MeasId(1), traces: ac2_proto::model::OwnedTraces::Keep }, what }]
            if what == "Main L deleted"),
        "{r:?}"
    );
    t.conn(mirror(no_stream_state()));
    assert!(
        t.st.apply(Msg::Command(CommandId::CloseStream), &t.keys)
            .is_empty()
    );
    assert!(t.last_toast().contains("no audio I/O"));
    assert!(
        t.st.apply(Msg::Command(CommandId::DeleteSelected), &t.keys)
            .is_empty()
    );
    assert_eq!(t.st.overlay, Overlay::None);
    assert!(t.last_toast().contains("select a measurement"));
}

#[test]
fn new_measurements_start_and_become_selected() {
    let mut t = T::new();
    assert_eq!(t.st.rig.selected, Some(MeasId(1)));
    t.st.apply(Msg::Command(CommandId::NewTransfer), &t.keys);
    assert_eq!(form(&t).kind, FormKind::Transfer);
    // The stream has no loopback: the reference is the operator's to choose.
    assert!(created(&t.key("Enter")).is_none());
    t.key("Right");
    let r = t.key("Enter");
    let c = created(&r).expect("meas.create");
    // One transfer exists, so this is the second; inputs from the stream (1 → 2).
    assert_eq!(c.name, "Reference → Input 2");
    assert!(matches!(
        &c.kind,
        MeasKind::Transfer { config } if config.reference_input == 0
            && config.measurement_input == 1
            && config.depth == DepthPolicy::EqualConfidence
    ));
    assert_eq!(t.st.overlay, Overlay::None);
    // Created: selected at once, kept while the mirror has not caught up, then confirmed.
    let m = meas(7, "Reference → Input 2", transfer());
    t.conn(creation(Box::new(m.clone())));
    assert_eq!(t.st.rig.selected, Some(MeasId(7)));
    t.conn(mirror(daemon_state()));
    assert_eq!(t.st.rig.selected, Some(MeasId(7)));
    let mut s = daemon_state();
    let before = t.st.layout.panes();
    // Another client's measurement shows in the list only: the panes stay as they are.
    s.measurements.push(meas(8, "Their TF", transfer()));
    t.conn(mirror(s.clone()));
    assert_eq!(t.st.layout.panes(), before);
    s.measurements.push(m);
    t.conn(mirror(s.clone()));
    assert_eq!(t.st.rig.selected, Some(MeasId(7)));
    // The new transfer measurement opens on a screen of its own, the transfer stack: three
    // panes showing it, the magnitude on top with the focus, nothing of the panes before.
    let l = &t.st.layout;
    let stack: Vec<_> = l
        .panes()
        .into_iter()
        .filter(|id| l.view(*id).is_some_and(|v| v.meas == Some(MeasId(7))))
        .map(|id| {
            let v = l.view(id).expect("view");
            (v.kind, v.modes.transfer, t.st.pane_meas(id).map(|m| m.id))
        })
        .collect();
    assert_eq!(
        stack,
        [
            (PaneKind::Transfer, TransferView::Magnitude, Some(MeasId(7))),
            (PaneKind::Transfer, TransferView::Phase, Some(MeasId(7))),
            (PaneKind::Transfer, TransferView::Coherence, Some(MeasId(7))),
        ]
    );
    assert_eq!(l.panes().len(), 3);
    assert_eq!(t.st.pane_meas(l.focus).map(|m| m.id), Some(MeasId(7)));
    assert_eq!(l.focused().modes.transfer, TransferView::Magnitude);
    // Laid out once: a later mirror leaves the panes as the operator arranges them.
    t.conn(mirror(s.clone()));
    assert_eq!(t.st.layout.panes().len(), 3);
    // The selection is the operator's again: Tab moves on and a later mirror keeps it.
    t.key("Tab");
    assert!(t.st.live_row_selected() || t.st.rig.selected != Some(MeasId(7)));
    let sel = (t.st.rig.selected, t.st.live_row_selected());
    t.conn(mirror(s));
    assert_eq!((t.st.rig.selected, t.st.live_row_selected()), sel);

    // Spectrum, RTA and SPL meter dialogs make their kinds on the first non-reference input.
    for (cmd, want) in [
        (CommandId::NewSpectrum, "spectrum"),
        (CommandId::NewRta, "rta"),
        (CommandId::NewSpl, "spl"),
    ] {
        t.st.apply(Msg::Command(cmd), &t.keys);
        let r = t.key("Enter");
        let c = created(&r).unwrap_or_else(|| panic!("{want}: {r:?}"));
        let kind = match &c.kind {
            MeasKind::Spectrum { config } => ("spectrum", config.input),
            MeasKind::Rta { config } => ("rta", config.input),
            MeasKind::Spl { config } => ("spl", config.input),
            MeasKind::Transfer { .. }
            | MeasKind::Math { .. }
            | MeasKind::Sweep { .. }
            | MeasKind::Dynamics { .. }
            | MeasKind::LevelSteps { .. } => ("tf", 99),
        };
        assert_eq!(kind, (want, 1));
    }
    // Inputs are picked by name among the captured ones: ←/→ walks them, stopping at the
    // ends.
    t.st.apply(Msg::Command(CommandId::NewSpl), &t.keys);
    assert_eq!(form(&t).channel(crate::forms::FieldId::Input), Some(1));
    assert_eq!(form(&t).fields[0].display(), "2 · Input 2");
    t.key("Right");
    assert_eq!(form(&t).channel(crate::forms::FieldId::Input), Some(1));
    t.key("Left");
    assert_eq!(form(&t).channel(crate::forms::FieldId::Input), Some(0));
    t.key("Left");
    assert_eq!(form(&t).channel(crate::forms::FieldId::Input), Some(0));
    t.key("Escape");
    assert_eq!(t.st.overlay, Overlay::None);

    // No stream: nothing to measure on; the Sessions dialog, where one is started.
    t.conn(mirror(no_stream_state()));
    let r = t.st.apply(Msg::Command(CommandId::NewRta), &t.keys);
    assert!(matches!(r.as_slice(), [Request::SessionList]), "{r:?}");
    assert!(t.st.sessions_dialog().is_some(), "{:?}", t.st.overlay);
}

/// A pair is one row of the Inputs list with both inputs' names (or the pair's) and two
/// readings; a line input reads dBFS until a line calibration makes it dBu; a mic has no
/// level text of its own (its calibration is on the Calibration page).
#[test]
fn sidebar_meters_show_a_pair_as_one_row_and_line_inputs_in_dbfs_or_dbu() {
    let mut t = T::new();
    let mut s = daemon_state();
    if let Some(o) = &mut s.stream.open {
        o.backend = BackendKind::Fake;
        o.config.input_channels = vec![0, 1, 2, 3];
        o.config.loopback = Some(LoopbackRoute {
            output: 0,
            input: 0,
        });
    }
    s.inputs = vec![
        InputSetup {
            channel: 0,
            kind: InputKind::Line,
            pair: None,
        },
        InputSetup {
            channel: 1,
            kind: InputKind::Mic {
                mic: Some("MM1 34804".into()),
                curve: CurveChoice::Curve {
                    label: "90°".into(),
                },
            },
            pair: None,
        },
        InputSetup {
            channel: 2,
            kind: InputKind::Line,
            pair: Some(PairSide::Left),
        },
        InputSetup {
            channel: 3,
            kind: InputKind::Line,
            pair: Some(PairSide::Right),
        },
    ];
    s.pairs = vec![Pair {
        left: 2,
        right: 3,
        name: None,
    }];
    s.mics = vec![mm1()];
    t.conn(mirror(s.clone()));
    t.conn(ConnEvent::Devices(Ok(backends(true))));
    let rows = t.st.stream_inputs();
    let labels: Vec<&str> = rows.iter().map(|r| r.label.as_str()).collect();
    assert_eq!(
        labels,
        vec![
            "Loop return · reference (in 1)",
            "MM1 34804 · 90° · mic (in 2)",
            "Line 3 + Line 4 · line · pair (in 3, 4)",
        ]
    );
    assert_eq!(rows[0].cal, None);
    assert_eq!(rows[1].cal, None);
    assert_eq!(rows[2].cal, None);
    assert_eq!(rows[2].right.as_ref().map(|(c, _)| *c), Some(3));
    assert!(rows[0].right.is_none() && rows[1].right.is_none());
    // The pair's name stands for both inputs' names.
    s.pairs[0].name = Some("Main".into());
    t.conn(mirror(s.clone()));
    assert_eq!(
        t.st.stream_inputs()[2].label,
        "Main · line · pair (in 3, 4)"
    );
    // A line calibration of the reference: its level text is dBu, with the full scale.
    s.line_calibrations = vec![LineCalEntry {
        key: LineCalKey {
            device: DeviceId("fake:loop".into()),
            channel: 0,
        },
        line: LineCal {
            v_fs: Volts(3.4641),
            volts: Volts(1.2280),
            measured: Dbfs(-9.0),
            calibrated_at: WallNs(0),
        },
    }];
    t.conn(mirror(s));
    let cal = t.st.stream_inputs()[0].cal.clone().unwrap_or_default();
    assert!(cal.starts_with("dBu · full scale +13.0 dBu · "), "{cal}");
}

/// One levels frame with a live remote column (its rig on VU in dBu) and an absent one: the
/// live row reads its rig's units and names it, the absent one is blank with its reason;
/// each flying peak goes with its level and begins again when its rig reads another
/// detector.
#[test]
fn remote_rows_read_their_rigs_meters_or_say_why_not() {
    use crate::state::Metered;
    use ac2_client::{Latest, TopicFrame};
    use ac2_proto::frame::{
        ClipFlags, LevelAbsence, RemoteLevelState, RemoteLevels, StreamLevelsFrame,
        StreamLevelsMeta,
    };
    use ac2_proto::model::{Detector, MeterFace, REMOTE_BASE, RemoteInput};
    use ac2_proto::units::{Dbu, RigId};
    use ac2_proto::{Frame, FrameData};
    use ac2_scene::programme::row_block;
    let (live, gone) = (REMOTE_BASE, REMOTE_BASE + 1);
    let mut t = T::new();
    let mut s = daemon_state();
    if let Some(o) = &mut s.stream.open {
        o.config.input_channels = vec![0, live, gone];
        // Slot 1's rig no longer named by the stream: the row says "the other rig".
        o.config.remote_inputs = vec![RemoteInput {
            slot: 0,
            rig: RigId(7),
            rig_name: "ketunkolo".into(),
            channel: 3,
        }];
    }
    t.conn(mirror(s.clone()));
    let frame = |seq: u64, reads: Detector, second: RemoteLevelState| {
        let data = FrameData::StreamLevels(StreamLevelsFrame {
            meta: StreamLevelsMeta {
                channels: vec![live, gone],
                ballistic: Default::default(),
                pairs: vec![],
                sources: vec![],
                remote: vec![
                    RemoteLevels {
                        channel: live,
                        state: RemoteLevelState::Live {
                            reads,
                            face: MeterFace::Dbu {
                                full_scale: Dbu(18.0),
                            },
                        },
                    },
                    RemoteLevels {
                        channel: gone,
                        state: second,
                    },
                ],
            },
            peak: vec![-20.0, f32::NAN],
            rms: vec![-26.0, f32::NAN],
            clip: vec![ClipFlags::NONE; 2],
            ppm: vec![-22.0, f32::NAN],
            true_peak: vec![-19.5, f32::NAN],
            max: vec![-14.0, f32::NAN],
            overs: vec![2, 0],
            pair_levels: vec![],
            loudness: vec![],
        });
        let mut stamp = ac2_proto::samples::stamp(None);
        stamp.seq = seq;
        let f = TopicFrame {
            topic: data.topic(),
            frame: Arc::new(Frame { stamp, data }),
            received: Instant::now(),
            since_new: std::time::Duration::ZERO,
            age: Some(0.0),
            stale: false,
            broken: false,
        };
        let mut latest = Latest::default();
        latest.frames.insert(f.topic.to_string().into(), f);
        Arc::new(crate::conn::DataSnapshot {
            latest,
            grids: Default::default(),
            drained: Instant::now(),
        })
    };
    let feed = |t: &mut T, d: Arc<crate::conn::DataSnapshot>| {
        let fold = t.st.folding();
        t.st.rig.fold_programme(&d, &fold);
        t.st.rig.data = Some(d);
    };
    let absent = RemoteLevelState::Absent {
        reason: LevelAbsence::LinkDown,
    };
    feed(&mut t, frame(1, Detector::Vu, absent));
    let p =
        t.st.programme_of(Metered::inputs_of(&[live, gone]).expect("two inputs"));
    let text = |i: usize| -> Vec<String> {
        let b = row_block(std::slice::from_ref(&p.inputs[i]), p.ballistic, None);
        b.lines
            .iter()
            .map(|l| l.text.clone())
            .chain(b.note)
            .collect::<Vec<_>>()
    };
    assert_eq!(p.inputs[0].ppm_text(p.ballistic), "\u{2212}4.0 dBu");
    assert_eq!(
        text(0),
        [
            "  max         +4.0 dBu       2 overs",
            "  true peak  \u{2212}19.5 dBTP             ",
            "  ketunkolo: VU · ketunkolo's max / overs",
        ]
    );
    assert_eq!(
        text(1),
        [
            "  max            —                  ",
            "  no level from the other rig: link down",
        ]
    );
    let flying = |t: &T, c: u16| t.st.rig.programme.flying.get(&c).and_then(|f| f.value());
    assert_eq!(flying(&t, live), Some(-22.0));
    assert_eq!(flying(&t, gone), None);

    let with_ppm = |mut d: Arc<crate::conn::DataSnapshot>, k: usize, v: f32| {
        if let Some(tf) = Arc::get_mut(&mut d).and_then(|d| d.latest.frames.values_mut().next())
            && let FrameData::StreamLevels(l) = &mut Arc::make_mut(&mut tf.frame).data
        {
            l.ppm[k] = v;
        }
        d
    };
    // Its rig turns to Type I: the marker begins from that reading, not VU's.
    feed(
        &mut t,
        with_ppm(frame(2, Detector::Type1, absent), 0, -30.0),
    );
    assert_eq!(flying(&t, live), Some(-30.0));
    // The level goes: so does its marker.
    let back = RemoteLevelState::Live {
        reads: Detector::Vu,
        face: MeterFace::Dbfs,
    };
    feed(&mut t, with_ppm(frame(3, Detector::Type1, back), 1, -10.0));
    assert_eq!(flying(&t, gone), Some(-10.0));
    let lost = RemoteLevelState::Absent {
        reason: LevelAbsence::NoFrame,
    };
    feed(&mut t, frame(4, Detector::Type1, lost));
    assert_eq!(flying(&t, gone), None);
    // The stream reopened with slot 0 another rig's input, read alike: its marker is that
    // input's, not the last one's.
    feed(&mut t, with_ppm(frame(5, Detector::Type1, lost), 0, -5.0));
    assert_eq!(flying(&t, live), Some(-5.0));
    if let Some(o) = &mut s.stream.open {
        o.config.remote_inputs[0].rig = RigId(8);
    }
    t.conn(mirror(s));
    feed(&mut t, with_ppm(frame(6, Detector::Type1, lost), 0, -40.0));
    assert_eq!(flying(&t, live), Some(-40.0));
}
