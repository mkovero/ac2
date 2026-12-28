//! Small values the messages are built from: grids, configs, measurements, generator,
//! calibration and mic curves.

use crate::grid::GridDef;
use crate::model::*;
use crate::units::*;

use super::traces::*;

/// A log grid of 480 columns (10 octaves at 48 points per octave).
pub fn log_grid() -> GridDef {
    GridDef::Log {
        ppo: 48,
        k_min: -240,
        k_max: 239,
    }
}

/// One grid of each type.
pub fn grids() -> Vec<GridDef> {
    vec![
        log_grid(),
        GridDef::IecBands {
            fraction: BandFraction::Third,
            centres: vec![Hz(19.952_623_149_688_797), Hz(1000.0), Hz(20_000.0)],
        },
        GridDef::Linear {
            fs: Hz(48_000.0),
            n: 65_536,
        },
        GridDef::LogBins {
            fs: Hz(48_000.0),
            n: 65_536,
            ppo: 96,
        },
    ]
}

pub(super) fn token() -> LeaseToken {
    LeaseToken(0x0123_4567_89ab_cdef_fedc_ba98_7654_3210)
}

pub(super) fn stream_config() -> StreamConfig {
    StreamConfig {
        backend: Some(BackendKind::CoreAudio),
        input_device: DeviceSelector::Id {
            id: DeviceId("hw:UMC1820".into()),
        },
        output_device: DeviceSelector::Default,
        input_channels: vec![0, 1, 2],
        spare_inputs: 0,
        output_channels: 2,
        sample_rate_hz: Some(48_000),
        buffer_frames: None,
        loopback: Some(LoopbackRoute {
            output: 1,
            input: 0,
        }),
        remote_inputs: Vec::new(),
        link_offset: None,
        stimulus_outputs: vec![0],
    }
}

/// A stream taking one input of another rig.
pub(super) fn remote_stream_config() -> StreamConfig {
    let r = super::remote::remote_input();
    let mut c = stream_config();
    c.input_channels.push(r.stream_channel());
    c.remote_inputs = vec![r];
    c.link_offset = Some(crate::units::Seconds(0.02));
    c
}

pub(super) fn settings() -> GeneratorSettings {
    GeneratorSettings {
        signal: Signal::PeriodicPink {
            period: Samples(131_072),
        },
        level: Dbfs(-20.0),
        band: Some(BandLimit {
            highpass: Some(Hz(30.0)),
            lowpass: None,
            order: FilterOrder::Fourth,
        }),
        outputs: vec![0, 1],
    }
}

/// [`settings`] as a spec, its second output trimmed.
pub(super) fn spec() -> StimSpec {
    let mut s = StimSpec::of(&settings());
    s.routes[1].trim = Db(-22.0);
    s
}

pub(super) fn sweep() -> EssSpec {
    EssSpec {
        start: Hz(20.0),
        end: Hz(20_000.0),
        duration: Seconds(5.0),
        fade_in: Seconds(0.01),
        fade_out: Seconds(0.01),
    }
}

pub(super) fn meas_config() -> MeasConfig {
    MeasConfig {
        scope: crate::model::MeasScope::Session,
        name: "Main L".into(),
        kind: MeasKind::Transfer {
            config: TransferConfig {
                reference_input: 0,
                measurement_input: 1,
                averaging: TfAveraging::Fifo { blocks: 8 },
                resolution: TransferResolution::Grid {
                    grid: Resolution::NinetySixth,
                },
                smoothing: Some(Smoothing {
                    fraction: SmoothingFraction::Sixth,
                    mode: SmoothingMode::Magnitude,
                }),
                depth: DepthPolicy::FastLf {
                    max_settle_s: Seconds(1.0),
                },
                lf_window: crate::model::LfWindow::Long,
                peak: crate::model::PeakMode::Hold,
            },
        },
        stimulus: Some(StimSpec {
            signal: StimSignal::Noise {
                colour: NoiseColour::PeriodicPink {
                    period: Samples(65_536),
                },
                band: Some(BandLimit {
                    highpass: Some(Hz(40.0)),
                    lowpass: Some(Hz(16_000.0)),
                    order: FilterOrder::Fourth,
                }),
                level: Dbfs(-24.0),
            },
            routes: vec![
                Route::unity(0),
                Route {
                    output: 1,
                    trim: Db(-6.0),
                },
            ],
        }),
    }
}

/// [`meas_config`] at the analysis's own bins.
pub(super) fn bins_meas_config() -> MeasConfig {
    let mut config = meas_config();
    if let MeasKind::Transfer { config } = &mut config.kind {
        config.resolution = TransferResolution::Bins;
    }
    config
}

pub(super) fn cal_key() -> CalKey {
    CalKey {
        device: DeviceId("hw:UMC1820".into()),
        channel: 1,
        mic: "M30 #1234".into(),
    }
}

pub(super) fn line_cal_key() -> LineCalKey {
    LineCalKey {
        device: DeviceId("hw:UMC1820".into()),
        channel: 4,
    }
}

pub(super) fn line_cal_entry() -> LineCalEntry {
    LineCalEntry {
        key: line_cal_key(),
        line: LineCal {
            v_fs: Volts(3.4615),
            volts: Volts(1.2277),
            measured: Dbfs(-9.0),
            calibrated_at: WallNs(1_789_100_000_000_000_000),
        },
    }
}

pub(super) fn edit() -> TraceEdit {
    TraceEdit {
        name: "Main L before EQ".into(),
        colour: Rgb {
            r: 230,
            g: 120,
            b: 20,
        },
        visible: true,
        locked: false,
        order: 2,
        offset: Db(-3.0),
        polarity: Polarity::Inverted,
        delay_nudge: Seconds(0.000_25),
        slot: Some(3),
        smoothing: Some(Smoothing {
            fraction: SmoothingFraction::Twelfth,
            mode: SmoothingMode::MagnitudePhase,
        }),
        owner: TraceOwner::Meas { meas: MeasId(1) },
    }
}

/// A sweep measurement's settings.
pub(super) fn sweep_config() -> SweepConfig {
    SweepConfig {
        reference_input: 1,
        measurement_inputs: vec![0, 2],
        crosstalk_inputs: Vec::new(),
        outputs: vec![0, 1],
        levels: vec![Dbfs(-50.0), Dbfs(-40.0)],
        sweep: sweep(),
        repeats: 2,
        gate: Some(Seconds(0.005)),
        tail: Some(Seconds(3.0)),
        lf_harmonics: LfHarmonics::Fine,
        resolution: Resolution::TwentyFourth,
    }
}

/// A transfer pane beside an SPL meter over a Programme pane, the transfer one in its phase
/// view with its level axis zoomed and its cursor values dragged to the bottom-left at twice
/// the text size, drawing measurement 1's group with another rig's stored trace 7 and live
/// curve 4; the meter is that rig's measurement 2, the Programme pane meters the pair of
/// inputs 3 and 4 of this rig in its goniometer view. Every pane's spectrum view is the
/// 3D spectrograph, seen from the left and above.
pub fn pane_layout() -> PaneLayout {
    use crate::model::layout::*;
    let pane = |kind, transfer_view| LayoutPane {
        kind,
        transfer_view,
        spectrum_view: SpectrumView::Spectrograph3d,
        spectrum_camera: SpectrumCamera {
            yaw_deg: -30,
            pitch_deg: 20,
            zoom_step: 2,
        },
        spl_view: SplView::MeterLeq,
        sweep_view: SweepView::Response,
        programme_view: ProgrammeView::Meters,
        sweep_reference: false,
        sweep_peaks: true,
        dynamics: DynamicsPane {
            view: DynamicsView::Envelopes,
            a: DynamicsSide::Curve {
                rig: RigRef::ThisRig,
                trace: TraceId(14),
                input: 1,
            },
            b: DynamicsSide::Off,
            step: Some(DynamicsStepPick {
                level: Dbfs(-8.0),
                burst: Seconds(1.0),
            }),
            metric: DynamicsMetric::ReleaseTau,
            thd: true,
            all_levels: false,
        },
        chrome: PlotChrome::Full,
        min_max: true,
        display: PaneDisplay {
            phase_view: PhaseView::GroupDelay,
            coherence_placement: CoherencePlacement::OverlayOnMagnitude,
            distortion_unit: DistortionUnit::Percent,
            ir_axes: IrAxes {
                time_ms: Some(AxisSpan { lo: -2.0, hi: 40.0 }),
                amplitude: None,
                level_db: AxisSpan { lo: -80.0, hi: 6.0 },
            },
            leq: LeqLayout {
                style: LeqStyle::Tiles,
                history: true,
            },
            legend_hidden: true,
            freq_hz: Some(AxisSpan {
                lo: 50.0,
                hi: 8_000.0,
            }),
        },
        content: PaneContent::Nothing,
        levels: LayoutLevels::default(),
        plates: LayoutPlates::default(),
    };
    let ketunkolo = || RigRef::Rig {
        id: RigId(0x0fed_cba9_8765_4321),
        name: "ketunkolo".into(),
    };
    PaneLayout::Split {
        axis: SplitAxis::Row,
        ratio: 0.625,
        a: Box::new(PaneLayout::Pane {
            pane: Box::new(LayoutPane {
                levels: LayoutLevels {
                    transfer: Some(LevelRange {
                        lo: -24.0,
                        hi: 12.0,
                    }),
                    ..LayoutLevels::default()
                },
                plates: LayoutPlates {
                    readout: LayoutPlate {
                        at: Some([0.0, 1.0]),
                        scale: 2.0,
                    },
                    ..LayoutPlates::default()
                },
                content: PaneContent::Curves {
                    entries: vec![
                        PaneEntry {
                            rig: RigRef::ThisRig,
                            what: EntryRef::Group { meas: MeasId(1) },
                        },
                        PaneEntry {
                            rig: ketunkolo(),
                            what: EntryRef::Trace {
                                trace: crate::units::TraceId(7),
                            },
                        },
                        PaneEntry {
                            rig: ketunkolo(),
                            what: EntryRef::Live { meas: MeasId(4) },
                        },
                    ],
                },
                ..pane(PaneKind::Transfer, TransferView::Phase)
            }),
        }),
        b: Box::new(PaneLayout::Split {
            axis: SplitAxis::Column,
            ratio: 0.5,
            a: Box::new(PaneLayout::Pane {
                pane: Box::new(LayoutPane {
                    chrome: PlotChrome::NoGrid,
                    content: PaneContent::Meter {
                        rig: ketunkolo(),
                        meas: MeasId(2),
                    },
                    ..pane(PaneKind::Spl, TransferView::Magnitude)
                }),
            }),
            b: Box::new(PaneLayout::Pane {
                pane: Box::new(LayoutPane {
                    content: PaneContent::Pair {
                        rig: RigRef::ThisRig,
                        left: 2,
                        right: 3,
                    },
                    programme_view: ProgrammeView::Goniometer,
                    ..pane(PaneKind::Programme, TransferView::Magnitude)
                }),
            }),
        }),
    }
}

/// The working session of [`state`](fn@super::state).
pub fn working() -> WorkingSession {
    WorkingSession {
        origin: Some(SessionOrigin::Name {
            name: "friday show".into(),
        }),
        dirty: true,
        saved_at: Some(WallNs(1_789_990_000_000_000_000)),
        recover: Some(Recoverable {
            replaced_at: WallNs(1_789_995_000_000_000_000),
            origin: Some(SessionOrigin::Client {
                path: "/run/media/foh/STICK/thursday.ac2session".into(),
            }),
            measurements: 3,
            traces: 12,
        }),
    }
}

/// A sweep measurement: settings only, never running.
pub fn sweep_measurement() -> Measurement {
    Measurement {
        id: MeasId(7),
        config: MeasConfig {
            scope: crate::model::MeasScope::Session,
            name: "Genelec 1 m".into(),
            kind: MeasKind::Sweep {
                config: sweep_config(),
            },
            stimulus: None,
        },
        config_rev: Rev(66),
        edit_rev: Rev(66),
        rev: Rev(66),
        running: false,
        grid_id: None,
        colour: Some(ColourFamily::Neutral),
        layout: None,
        offset: Db(0.0),
        polarity: Polarity::Normal,
        coherence_mask: None,
        phase_reference: None,
        visible: true,
        eq: Vec::new(),
    }
}

/// A math trace: the coherence-weighted average of two live transfer measurements and a
/// stored trace.
pub fn math_measurement() -> Measurement {
    Measurement {
        id: MeasId(6),
        config: MeasConfig {
            scope: crate::model::MeasScope::Session,
            name: "FOH average".into(),
            kind: MeasKind::Math {
                config: MathConfig {
                    owner: TraceOwner::Meas { meas: MeasId(1) },
                    domain: MathDomain::Transfer,
                    expr: MathExpr::Average {
                        of: vec![
                            Operand::Meas { meas: MeasId(1) },
                            Operand::Meas { meas: MeasId(2) },
                            Operand::Trace { trace: TraceId(7) },
                        ],
                        method: AverageMethod::CoherenceWeighted,
                    },
                    reference: MathReference::Operand {
                        operand: Operand::Meas { meas: MeasId(2) },
                    },
                    smoothing: Some(Smoothing {
                        fraction: SmoothingFraction::Third,
                        mode: SmoothingMode::MagnitudePhase,
                    }),
                },
            },
            stimulus: None,
        },
        config_rev: Rev(62),
        edit_rev: Rev(62),
        rev: Rev(62),
        running: true,
        grid_id: Some(log_grid().id()),
        colour: None,
        layout: None,
        offset: Db(0.0),
        polarity: Polarity::Normal,
        coherence_mask: None,
        phase_reference: None,
        visible: true,
        eq: Vec::new(),
    }
}

/// An alignment: the live main against a stored sub capture, 60–120 Hz.
pub(super) fn align_measurement() -> Measurement {
    let mut m = math_measurement();
    m.id = MeasId(9);
    m.config.name = "Sub ↔ Main".into();
    m.config.kind = MeasKind::Math {
        config: MathConfig::of(
            TraceOwner::Meas { meas: MeasId(1) },
            MathDomain::Transfer,
            MathExpr::Align {
                a: Operand::Trace { trace: TraceId(7) },
                b: Operand::Meas { meas: MeasId(1) },
                band: AlignBand {
                    lo_hz: Hz(60.0),
                    hi_hz: Hz(120.0),
                },
                max_delay: ALIGN_MAX_DELAY_DEFAULT,
            },
        ),
    };
    m
}

/// A capture of the math trace `Main L ÷ Sub` (a live measurement over a stored trace).
pub(super) fn spectrum_trace_meta() -> TraceMeta {
    TraceMeta {
        id: TraceId(11),
        kind: TraceKind::Spectrum {
            scale: LevelScale::DbSpl,
            level: SpecLevel::Density,
        },
        delay: Seconds(0.0),
        depth: None,
        lf_window: None,
        spectrum: Some(Box::new(SpectrumCapture {
            window: Window::BlackmanHarris4,
            averaging: SpecAveraging::Fifo { frames: 32 },
            fft: SpecResolution::Fixed { fft_len: 65_536 },
            noise: Some(crate::frame::SpecNoise {
                band: FreqRange {
                    lo_hz: Hz(20.0),
                    hi_hz: Hz(20_000.0),
                },
                reading: crate::frame::NoiseReading::Read { level: 31.25 },
            }),
            tones: vec![crate::model::CapturedTone {
                order: 1,
                freq: Hz(997.0),
                level: Some(-20.25),
                lobe: FreqRange {
                    lo_hz: Hz(994.5),
                    hi_hz: Hz(999.75),
                },
                louder: Some(FreqRange {
                    lo_hz: Hz(1000.25),
                    hi_hz: Hz(1001.0),
                }),
            }],
        })),
        ..trace_meta()
    }
}

pub(super) fn math_trace_meta() -> TraceMeta {
    TraceMeta {
        id: TraceId(10),
        source: TraceSource::Math {
            meas: MeasId(6),
            meas_name: "Main L ÷ Sub".into(),
            epoch: StreamEpoch(2),
            at_sample: SampleIndex(4_800_000),
            expr: MathExpr::Binary {
                a: Operand::Meas { meas: MeasId(1) },
                op: MathOp::Divide,
                b: Operand::Trace { trace: TraceId(8) },
            },
            operands: vec![
                NamedOperand {
                    operand: Operand::Meas { meas: MeasId(1) },
                    name: "Main L".into(),
                },
                NamedOperand {
                    operand: Operand::Trace { trace: TraceId(8) },
                    name: "Sub".into(),
                },
            ],
            phase: PhaseBasis::OwnAlignments,
            level_difference: false,
        },
        delay: Seconds(0.0),
        depth: None,
        lf_window: None,
        spectrum: None,
        cal: CalState::Uncalibrated,
        mic: None,
        ..trace_meta()
    }
}

pub(super) fn measurement() -> Measurement {
    Measurement {
        id: MeasId(1),
        config: meas_config(),
        config_rev: Rev(40),
        edit_rev: Rev(43),
        rev: Rev(43),
        running: true,
        grid_id: Some(log_grid().id()),
        colour: Some(ColourFamily::Hue { index: 5 }),
        layout: Some(pane_layout()),
        offset: Db(0.0),
        polarity: Polarity::Inverted,
        coherence_mask: Some(0.5),
        phase_reference: Some(CurveRef::Live { meas: MeasId(2) }),
        visible: false,
        eq: Vec::new(),
    }
}

/// The delay of [`measurement`].
pub(super) fn delay() -> Delay {
    Delay {
        meas: MeasId(1),
        rev: Rev(42),
        applied: Seconds(0.0125),
        applied_samples: 600.25,
        nudged: Seconds(0.25 / 48_000.0),
        nudged_samples: 0.25,
        tracking: true,
        awaiting_pick: false,
        without_stated_latency: Some(WithoutStatedLatency {
            applied: Seconds(0.0045),
            arrival: Seconds(0.0045 - 0.25 / 48_000.0),
        }),
    }
}

pub(super) fn spectrum_measurement() -> Measurement {
    Measurement {
        id: MeasId(4),
        config: MeasConfig {
            scope: crate::model::MeasScope::Session,
            name: "Spectrum".into(),
            kind: MeasKind::Spectrum {
                config: SpectrumConfig {
                    input: 1,
                    resolution: SpecResolution::MULTI,
                    window: Window::Hann,
                    averaging: SpecAveraging::Fifo { frames: 4 },
                    smoothing: None,
                    level: SpecLevel::Density,
                    display: crate::model::SpectrumDisplay {
                        style: crate::model::SpectrumStyle::Line,
                        ..Default::default()
                    },
                },
            },
            stimulus: None,
        },
        config_rev: Rev(41),
        edit_rev: Rev(41),
        rev: Rev(41),
        running: true,
        grid_id: None,
        colour: None,
        layout: None,
        offset: Db(-6.5),
        polarity: Polarity::Normal,
        coherence_mask: None,
        phase_reference: None,
        visible: true,
        eq: Vec::new(),
    }
}

pub(super) fn generator() -> Generator {
    let tone = vec![
        Route::unity(0),
        Route {
            output: 1,
            trim: Db(-22.0),
        },
    ];
    Generator {
        rev: crate::units::Rev(42),
        leases: vec![
            LeaseInfo {
                lease: Rev(40),
                client: ClientId("alice".into()),
                local: false,
            },
            LeaseInfo {
                lease: Rev(41),
                client: ClientId("bob".into()),
                local: true,
            },
        ],
        generators: vec![
            GenState {
                key: GenKey::Adhoc { lease: Rev(40) },
                kind: GenKind::Live {
                    spec: Some(StimSpec {
                        signal: StimSignal::Sine {
                            freq: Hz(1000.0),
                            on_bin: true,
                            level: Dbfs(-20.0),
                        },
                        routes: tone.clone(),
                    }),
                },
                outputs: tone,
                played: Some(Played {
                    freq: Hz(1000.48828125),
                    bins_of: Some(65_536),
                }),
                armed: true,
                firing: true,
                detached: None,
            },
            GenState {
                key: GenKey::Meas { meas: MeasId(7) },
                kind: GenKind::Run { level: Dbfs(-12.0) },
                outputs: vec![Route::unity(2)],
                played: None,
                armed: true,
                firing: false,
                detached: None,
            },
        ],
        detecting: false,
        limited: 3,
        max_level: Dbfs(-6.0),
        max_level_not_stored: None,
        max_level_by: Some(MaxLevelBy {
            name: "app on mixpc".into(),
            client: Some(ClientId("alice".into())),
        }),
        last_action: Some(GenAudit {
            action: GenAction::Fire,
            client: Some(ClientId("alice".into())),
            r#gen: Some(GenKey::Adhoc { lease: Rev(40) }),
            at: WallNs(1_790_000_000_000_000_000),
        }),
        bin_lock: vec![
            SpectrumBinLock {
                meas: MeasId(3),
                lock: BinLock::Applies,
            },
            SpectrumBinLock {
                meas: MeasId(4),
                lock: BinLock::CantTell {
                    why: LockUnknown::DriftSpanShort,
                },
            },
            SpectrumBinLock {
                meas: MeasId(5),
                lock: BinLock::DoesNotApply {
                    why: LockOff::RemoteInput,
                },
            },
        ],
    }
}

pub(super) fn cal_entry() -> CalEntry {
    CalEntry {
        key: cal_key(),
        spl: SplCal {
            sensitivity: Db(120.5),
            method: CalMethod::Acoustic {
                calibrator_level: DbSpl(94.0),
            },
            freq: Hz(1000.0),
            measured: Dbfs(-26.5),
            calibrated_at: WallNs(1_789_000_000_000_000_000),
        },
    }
}

pub(super) fn electrical_cal_entry() -> CalEntry {
    CalEntry {
        key: CalKey {
            channel: 2,
            ..cal_key()
        },
        spl: SplCal {
            sensitivity: Db(135.31),
            method: CalMethod::Electrical {
                connection: ElectricalConnection::InLine,
                volts: Volts(0.015),
                full_scale: Volts(1.5),
                mic_sensitivity: MvPerPa(15.0),
                mic_sensitivity_from: SensitivitySource::DataSheet {
                    label: "0°".into(),
                    file_name: "449350_34804_0Grad.txt".into(),
                },
                loading: Some(MicLoading {
                    mic_impedance: Ohms(330.0),
                    input_impedance: Ohms(2000.0),
                }),
                uncertainty: Db(1.0),
            },
            freq: Hz(1000.0),
            measured: Dbfs(-40.0),
            calibrated_at: WallNs(1_789_000_000_000_000_000),
        },
    }
}

pub(super) fn electrical_basis() -> CalBasis {
    CalBasis::Electrical {
        connection: ElectricalConnection::Injected,
        mic_sensitivity: MvPerPa(15.0),
        data_sheet: false,
        loading: Some(MicLoading {
            mic_impedance: Ohms(330.0),
            input_impedance: Ohms(2000.0),
        }),
        uncertainty: Db(1.0),
    }
}

pub(super) fn curve_id() -> MicCurveId {
    MicCurveId {
        mic: "M30 #1234".into(),
        label: "0°".into(),
    }
}

pub(super) fn mic() -> Mic {
    Mic {
        name: "M30 #1234".into(),
        curves: vec![
            mic_curve_ref(),
            MicCurveRef {
                label: "90°".into(),
                file_name: "M30-1234-90.frd".into(),
                content_hash: "0123456789abcdef".into(),
                stated_sensitivity: Some(15.0),
                ..mic_curve_ref()
            },
        ],
    }
}

pub(super) fn mic_curve_ref() -> MicCurveRef {
    MicCurveRef {
        label: "0°".into(),
        file_name: "M30-1234.frd".into(),
        content_hash: "af63bd4c8601b7df".into(),
        points: 2,
        f_lo: Hz(20.0),
        f_hi: Hz(20_000.0),
        imported_at: WallNs(1_788_000_000_000_000_000),
        stated_sensitivity: None,
    }
}

pub(super) fn outputs() -> Vec<OutputSetup> {
    vec![
        OutputSetup {
            channel: 0,
            label: Some("Main L".into()),
        },
        OutputSetup {
            channel: 3,
            label: Some("Sub".into()),
        },
    ]
}

/// A rig settings file of another format version, set aside at start.
pub fn other_version_file() -> DamagedFile {
    DamagedFile {
        kind: StateFile::RigSettings,
        cause: SetAsideCause::OtherVersion {
            found: 16,
            reads: 18,
        },
        path: "/home/op/.config/ac2/rig.json".into(),
        set_aside_as: Some("/home/op/.config/ac2/rig.json.v16".into()),
        reason: "no max level read: this start began at −50.0 dBFS".into(),
        start_max_level: Some(Dbfs(-50.0)),
        at: WallNs(1_790_000_000_000_000_000),
    }
}
