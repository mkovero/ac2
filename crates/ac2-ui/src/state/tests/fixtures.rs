//! Fixtures for the state tests: the stream dialog and its devices, sweeps, the mic
//! calibration views and SPL meters with their Leq data, stored traces, mics and delay
//! findings. `pub(super)`: every area of `state::tests` reaches them through `super::*`.

use super::*;
use ac2_proto::DelayInsertArgs;

pub(super) fn no_stream_state() -> State {
    let mut s = empty_state();
    s.stream.open = None;
    s
}

pub(super) fn backends(fake_names: bool) -> Vec<BackendInfo> {
    let dir = |ch, names: Option<Vec<&str>>| DirectionInfo {
        max_channels: ch,
        rates_hz: vec![RangeU32 {
            min: 48_000,
            max: 48_000,
        }],
        buffer_frames: Some(RangeU32 { min: 256, max: 256 }),
        default_rate_hz: Some(48_000),
        default_buffer_frames: Some(256),
        channel_names: names.map(|n| n.into_iter().map(String::from).collect()),
        system_default: true,
        spare_channels: 0,
    };
    let dev = |backend, id: &str, names: bool| DeviceInfo {
        backend,
        host: "test".into(),
        id: DeviceId(id.into()),
        name: id.into(),
        input: Some(dir(
            4,
            names.then(|| vec!["Loop return", "Room mic", "Line 3", "Line 4"]),
        )),
        output: Some(dir(2, None)),
        duplex_clock: ClockRelation::SingleCallback,
        index: IndexExactness::Exact,
        clock_sources: vec![],
        notes: vec![],
    };
    vec![
        BackendInfo {
            kind: BackendKind::Fake,
            description: "Simulated rig".into(),
            availability: Availability::Available,
            devices: vec![dev(BackendKind::Fake, "fake:loop", fake_names)],
        },
        BackendInfo {
            kind: BackendKind::Jack,
            description: "JACK".into(),
            availability: Availability::Unavailable {
                reason: "JACK server not running".into(),
            },
            devices: vec![],
        },
    ]
}

/// Settings on the Audio I/O page at the stimulus outputs (the bar's outputs menu sets
/// them too).
pub(super) fn open_outputs_row(t: &mut T) {
    t.st.open_settings(Page::AudioIo, &mut Vec::new());
    if let Overlay::Settings(s) = &mut t.st.overlay {
        s.focus_channels(FocusWant::StimulusOutputs);
    }
}

/// Settings on the Audio I/O page at the stimulus signal row.
pub(super) fn open_signal_row(t: &mut T) {
    t.st.open_settings(Page::AudioIo, &mut Vec::new());
    if let Overlay::Settings(s) = &mut t.st.overlay {
        s.focus_signal(ac2_scene::stimulus::SignalRow::Signal);
    }
}

/// The stream model of Settings (its Audio I/O page).
pub(super) fn dialog(t: &T) -> &StreamDialog {
    match t.st.overlay.settings() {
        Some(s) => &s.stream,
        None => panic!("no Settings: {:?}", t.st.overlay),
    }
}

pub(super) fn form(t: &T) -> &crate::forms::Form {
    match &t.st.overlay {
        Overlay::Form(f) => f,
        other => panic!("no dialog open: {other:?}"),
    }
}

pub(super) fn created(r: &[Request]) -> Option<&MeasConfig> {
    r.iter().find_map(|r| match r {
        Request::CreateMeas { config } => Some(config),
        _ => None,
    })
}

pub(super) fn opened(r: &[Request]) -> Option<(&StreamConfig, &[InputSetup])> {
    r.iter().find_map(|r| match r {
        Request::OpenStream { config, inputs, .. } => Some((config, inputs.as_slice())),
        _ => None,
    })
}

/// Focuses the stream dialog row `row` with ↓ from the top.
/// Moves to `row` by keys: Ctrl+PageUp / PageDown to the Audio I/O page, then ↓.
pub(super) fn focus(t: &mut T, row: Row) {
    let page = crate::settings::Page::AudioIo;
    for _ in 0..8 {
        if t.st.overlay.settings().is_some_and(|s| s.page == page) {
            break;
        }
        t.key("Ctrl+PageDown");
    }
    for _ in 0..64 {
        if dialog(t).focus == row && t.st.overlay.settings().is_some_and(|s| !s.on_max) {
            return;
        }
        t.key("Down");
    }
    panic!("row {row:?} not reached");
}

/// Shift+O on a daemon without a stream, the simulated rig listed.
pub(super) fn open_dialog(t: &mut T, list: Vec<BackendInfo>) -> Vec<Request> {
    t.conn(mirror(no_stream_state()));
    let mut r = t.type_key("Shift+O", "O");
    r.extend(t.conn(ConnEvent::Devices(Ok(list))));
    r
}

pub(super) fn sweep_run(status: SweepStatus) -> SweepRun {
    SweepRun {
        id: SweepId(4),
        meas: MeasId(5),
        owner: ClientId("c1".into()),
        name: "Run 1".into(),
        reference_input: 0,
        measurement_inputs: vec![1],
        crosstalk_inputs: Vec::new(),
        outputs: vec![0],
        levels: vec![Dbfs(-50.0)],
        sweep: EssSpec::with_fades(Hz(20.0), Hz(20_000.0), Seconds(3.0)),
        sweep_duration: Seconds(3.1),
        post_roll: Seconds(1.0),
        repeats: 1,
        gate: None,
        lf_harmonics: ac2_proto::model::LfHarmonics::Standard,
        resolution: ac2_proto::model::Resolution::FortyEighth,
        status,
        started_at: WallNs(0),
        clocks_lost: Vec::new(),
    }
}

pub(super) fn sweep_meta(id: u32) -> TraceMeta {
    TraceMeta {
        kind: TraceKind::Sweep,
        edit: TraceEdit {
            owner: TraceOwner::Meas { meas: MeasId(5) },
            ..stored(id, None, 2).edit
        },
        source: TraceSource::Sweep {
            meas: MeasId(5),
            meas_name: "Sweep 1".into(),
            number: 1,
            run: SweepId(4),
            epoch: StreamEpoch(2),
            sweep: EssSpec::with_fades(Hz(20.0), Hz(20_000.0), Seconds(3.0)),
            level: Dbfs(-50.0),
            repeats: 1,
            lf_harmonics: ac2_proto::model::LfHarmonics::Standard,
            reference_input: 0,
            measurement_input: 1,
            input_name: "Input 1".into(),
            input_kind: ac2_proto::model::SweepInputKind::Mic,
        },
        depth: None,
        lf_window: None,
        spectrum: None,
        ..stored(id, None, 2)
    }
}

pub(super) fn sweep_data(id: u32) -> (Arc<TraceData>, Arc<GridDef>) {
    let grid = GridDef::Log {
        ppo: 12,
        k_min: -60,
        k_max: 50,
    };
    let n = grid.centres().len();
    let curve = |l: f32| DistortionCurve {
        level_db: vec![l; n],
        floor_db: vec![-80.0; n],
    };
    let mut data = TraceData {
        sweep_readings: None,
        ir_peak: None,
        phase_turns: None,
        peaks: Vec::new(),
        dynamics: None,
        level_steps: None,
        meta: sweep_meta(id),
        mag_db: vec![-6.0; n],
        phase_deg: Some(vec![0.0; n]),
        coherence: None,
        group_delay_s: None,
        ir: None,
        sweep: Some(SweepData {
            unresolved: None,
            harmonics: vec![HarmonicCurve {
                order: 2,
                curve: curve(-40.0),
            }],
            thd: curve(-40.0),
            reference_harmonics: None,
            crosstalk: Vec::new(),
            ir: TraceIr {
                t0: Seconds(-0.1),
                dt: Seconds(0.001),
                linear: vec![0.0; 200],
                etc_db: vec![-90.0; 200],
            },
            info: SweepInfo {
                sample_rate_hz: Hz(48_000.0),
                rate: Seconds(0.45),
                duration: Seconds(3.1),
                repeats: 1,
                arrival: Seconds(0.003),
                reference_level: Db(0.0),
                window_pre: Seconds(0.008),
                window_post: Seconds(0.09),
                gate_pre: Seconds(0.03),
                gate: Seconds(0.9),
                floor_margin: Db(6.0),
                clipped: false,
            },
            room: None,
        }),
    };
    ac2_traces::readings::read(&mut data, &grid.centres());
    (Arc::new(data), Arc::new(grid))
}

/// The daemon state with MM1 34804 (0° / 90°) on input 2 choosing `curve`, a sensitivity
/// calibration of it, the stream on the simulated rig.
pub(super) fn mm1_state(curve: CurveChoice) -> State {
    let mut s = daemon_state();
    if let Some(o) = &mut s.stream.open {
        o.backend = BackendKind::Fake;
    }
    s.mics = vec![mm1()];
    s.inputs = vec![InputSetup {
        channel: 1,
        kind: InputKind::Mic {
            mic: Some("MM1 34804".into()),
            curve,
        },
        pair: None,
    }];
    s.calibrations = vec![CalEntry {
        key: CalKey {
            device: DeviceId("fake:loop".into()),
            channel: 1,
            mic: "MM1 34804".into(),
        },
        spl: SplCal {
            sensitivity: Db(130.0),
            method: ac2_proto::model::CalMethod::Acoustic {
                calibrator_level: DbSpl(94.0),
            },
            freq: Hz(1000.0),
            measured: Dbfs(-36.0),
            calibrated_at: WallNs(0),
        },
    }];
    s
}

pub(super) fn cal_view(t: &T) -> &crate::cal_view::CalView {
    match t.st.overlay.cal() {
        Some(v) => v,
        None => panic!("no calibrations page: {:?}", t.st.overlay),
    }
}

pub(super) fn spl_meter() -> MeasKind {
    MeasKind::Spl {
        config: SplConfig::on_input(1, Weighting::A, TimeWeighting::Fast),
    }
}

/// Daemon state `s` of a rig paired with rig `rig`, called `name` there: it may take that
/// rig's inputs (a `rig.pair` entry, as the app's pairing leaves one).
pub(super) fn paired_with(mut s: State, rig: RigId, name: &str) -> State {
    s.remote.peers.push(ac2_proto::model::RigPeer {
        rig,
        name: name.into(),
        ctrl: "tcp://192.168.9.27:7700".into(),
        key: "Yne@$w-vo<fVvi]a<NY6T1ed:M$fCG*[IaLV{hID".into(),
        shared_clock: false,
    });
    s
}

pub(super) fn with_spl() -> State {
    let mut s = daemon_state();
    s.measurements.push(meas(4, "FOH SPL", spl_meter()));
    s
}

/// A `leq` frame of meter 4 with `seq`, as the link delivers it.
pub(super) fn leq_data(
    seq: u64,
    at_s: u64,
    leq: f32,
    flags: ac2_proto::frame::LeqFlags,
) -> ConnEvent {
    leq_data_logged(seq, seq, at_s, leq, flags)
}

/// A `leq` frame of meter 4 with `seq`, of a log of `logged` rows.
pub(super) fn leq_data_logged(
    seq: u64,
    logged: u64,
    at_s: u64,
    leq: f32,
    flags: ac2_proto::frame::LeqFlags,
) -> ConnEvent {
    leq_data_of(MeasId(4), seq, logged, at_s, leq, flags)
}

/// A `leq` frame of meter `meas` with `seq`, of a log of `logged` rows.
pub(super) fn leq_data_of(
    meas: MeasId,
    seq: u64,
    logged: u64,
    at_s: u64,
    leq: f32,
    flags: ac2_proto::frame::LeqFlags,
) -> ConnEvent {
    use ac2_proto::frame::{FrameData, LeqFrame, LeqMeta, LeqRun};
    let n = 5;
    let data = FrameData::Leq(Box::new(LeqFrame {
        meas,
        meta: LeqMeta {
            scale: LevelScale::DbSpl,
            cal: CalStatus::Verified {
                calibrated_at: WallNs(1),
                basis: ac2_proto::model::CalBasis::Acoustic {
                    calibrator_level: ac2_proto::units::DbSpl(94.0),
                },
            },
            mic_curve: false,
            horizon: Seconds(60.0),
            logged,
            // A log of `logged` seconds up to `at_s`.
            run: Some(LeqRun {
                started_at: WallNs(at_s.saturating_sub(logged) * 1_000_000_000),
                until: WallNs(at_s * 1_000_000_000),
                measured: Seconds(logged as f64),
                gaps: Seconds(0.0),
                trimmed: false,
                laeq: f64::from(leq),
                lceq: f64::from(leq) + 3.0,
                lzeq: f64::from(leq) + 5.0,
            }),
            lcpeak: None,
            lafmax: None,
            position: None,
        },
        leq: vec![leq; n],
        elapsed: vec![60.0; n],
        measured: vec![60.0; n],
        allowed: vec![f32::NAN; n],
        recover: vec![f32::NAN; n],
        least: vec![leq; n],
        over_in: vec![f32::NAN; n],
        flags: vec![flags; n],
    }));
    one_frame(seq, at_s, data)
}

/// `data` alone as the link delivers it, captured at wall second `at_s`.
pub(super) fn one_frame(seq: u64, at_s: u64, data: ac2_proto::FrameData) -> ConnEvent {
    use ac2_client::{Latest, TopicFrame};
    use ac2_proto::frame::Frame;
    let mut stamp = ac2_proto::samples::stamp(None);
    stamp.seq = seq;
    stamp.capture_wall_ns = WallNs(at_s * 1_000_000_000);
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
    ConnEvent::Data(Arc::new(crate::conn::DataSnapshot {
        latest,
        grids: Default::default(),
        drained: Instant::now(),
    }))
}

pub(super) fn smoothing(f: SmoothingFraction, mode: SmoothingMode) -> Option<Smoothing> {
    Some(Smoothing { fraction: f, mode })
}

/// The TraceUpdate a reply carries, with its toast text.
pub(super) fn trace_update(r: &[Request]) -> (TraceId, TraceEdit, String) {
    match r {
        [
            Request::Call {
                cmd: Command::TraceUpdate { trace, edit },
                what,
            },
        ] => (*trace, edit.clone(), what.clone()),
        other => panic!("{other:?}"),
    }
}

/// A capture filed under Main L (1), as the daemon files captures: the transfer pane draws
/// it while it shows Main L.
pub(super) fn captured(id: u32, slot: Option<u8>, epoch: u32) -> TraceMeta {
    let mut t = stored(id, slot, epoch);
    t.edit.owner = TraceOwner::Meas { meas: MeasId(1) };
    t
}

/// A stored transfer trace under Imported: the transfer pane leaves it out ([`captured`] is
/// one it draws while it shows Main L).
pub(super) fn stored(id: u32, slot: Option<u8>, epoch: u32) -> TraceMeta {
    TraceMeta {
        id: TraceId(id),
        edit: TraceEdit {
            owner: ac2_proto::model::TraceOwner::Imported,
            name: format!("t{id}"),
            colour: Rgb { r: 1, g: 2, b: 3 },
            visible: true,
            locked: false,
            order: id,
            offset: Db(0.0),
            polarity: Polarity::Normal,
            delay_nudge: Seconds(0.0),
            slot,
            smoothing: None,
        },
        kind: TraceKind::Transfer,
        source: TraceSource::Captured {
            meas: MeasId(1),
            meas_name: "Main L".into(),
            epoch: StreamEpoch(epoch),
            at_sample: SampleIndex(0),
        },
        grid_id: ac2_proto::GridId(1),
        delay: Seconds(0.0),
        depth: Some(DepthPolicy::EqualConfidence),
        lf_window: Some(ac2_proto::model::LfWindow::Standard),
        spectrum: None,
        cal: CalState::Uncalibrated,
        mic: None,
        mic_curve: None,
        created_at: WallNs(0),
        eq_in: Vec::new(),
        position: None,
        captured_unsettled: false,
        stale: None,
        superseded: false,
        crosstalk_mic_rev: 0,
        clocks_lost: Vec::new(),
    }
}

pub(super) fn curve_ref(label: &str) -> MicCurveRef {
    MicCurveRef {
        label: label.into(),
        file_name: format!("{label}.txt"),
        content_hash: "0".into(),
        points: 2,
        f_lo: Hz(20.0),
        f_hi: Hz(20_000.0),
        imported_at: WallNs(0),
        stated_sensitivity: Some(15.0),
    }
}

/// MM1 34804 with its 0° and 90° curves.
pub(super) fn mm1() -> Mic {
    Mic {
        name: "MM1 34804".into(),
        curves: vec![curve_ref("0°"), curve_ref("90°")],
    }
}

pub(super) fn with_traces(traces: Vec<TraceMeta>) -> ConnEvent {
    let mut s = daemon_state();
    s.traces = traces;
    mirror(s)
}

/// `with_traces` with the sweep measurement that owns the `sweep_meta` runs listed too.
pub(super) fn with_sweeps(traces: Vec<TraceMeta>) -> ConnEvent {
    let mut s = daemon_state();
    s.measurements.push(sweep_measurement());
    s.traces = traces;
    mirror(s)
}

/// The sweep measurement the dialog makes in the sweep tests, as the mirror lists it: the
/// owner of every `sweep_meta` run.
pub(super) fn sweep_measurement() -> Measurement {
    meas(
        5,
        "Sweep 1",
        MeasKind::Sweep {
            config: SweepConfig {
                reference_input: 0,
                measurement_inputs: vec![1],
                crosstalk_inputs: Vec::new(),
                outputs: vec![0],
                levels: vec![Dbfs(-50.0)],
                sweep: EssSpec::with_fades(Hz(20.0), Hz(20_000.0), Seconds(3.0)),
                repeats: 1,
                gate: None,
                tail: Some(Seconds(1.0)),
                lf_harmonics: ac2_proto::model::LfHarmonics::Standard,
                resolution: ac2_proto::model::Resolution::FortyEighth,
            },
        },
    )
}

impl T {
    pub(super) fn tick(&mut self, now_s: f64) {
        let keys = self.keys.clone();
        self.st.apply(Msg::Tick { now_s, dt_s: 0.016 }, &keys);
    }
}

pub(super) fn arrival(ms: f64, level: f64) -> DelayArrival {
    DelayArrival {
        delay: Seconds(ms / 1000.0),
        delay_samples: ms * 48.0,
        level: Db(level),
        phase: Degrees(0.0),
        uncertainty_samples: 0.2,
        misfit: 0.0,
        refined: true,
    }
}

pub(super) fn finding(outcome: DelayOutcome) -> Box<DelayFinding> {
    Box::new(DelayFinding {
        meas: MeasId(1),
        outcome,
        confidence: DelayConfidence {
            psr_db: Some(Db(20.0)),
            psr_acq_db: None,
            band_snr_db: Some(Db(25.0)),
            excited_fraction: Some(1.0),
            uncertainty_samples: Some(0.2),
            pulse_width_samples: None,
            period: None,
        },
        band: DelayBand::Full,
        observation: Seconds(0.25),
        candidates: vec![],
        found_at: WallNs(0),
    })
}

pub(super) fn ambiguous() -> Box<DelayFinding> {
    finding(DelayOutcome::Ambiguous {
        reasons: vec![AmbiguityReason::BorderlineLevel],
        ranked: vec![
            arrival(12.5, -11.5),
            arrival(12.7, 0.0),
            arrival(13.4, -6.0),
        ],
        strongest: arrival(12.7, 0.0),
    })
}

pub(super) fn found(t: &mut T, pick: DelayPick, f: Box<DelayFinding>) -> Vec<Request> {
    t.conn(ConnEvent::DelayFound {
        meas: MeasId(1),
        pick,
        finding: f,
    })
}

pub(super) fn inserted(r: &[Request]) -> Option<DelayPick> {
    match r {
        [
            Request::Call {
                cmd:
                    Command::DelayInsert(DelayInsertArgs {
                        meas: MeasId(1),
                        pick,
                    }),
                ..
            },
        ] => Some(*pick),
        _ => None,
    }
}

pub(super) fn prompt_text(t: &mut T, c: CommandId, text: &str) -> Vec<Request> {
    t.st.apply(Msg::Command(c), &t.keys);
    if let Overlay::Prompt(p) = &mut t.st.overlay {
        p.text.clear();
    }
    t.text(text);
    t.key("Enter")
}
