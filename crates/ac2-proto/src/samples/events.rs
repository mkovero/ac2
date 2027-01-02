//! Every event.

use super::builders::*;
use super::spl::*;
use super::state::*;
use super::traces::*;
use crate::event::{Change, Event, Patch};
use crate::model::*;
use crate::units::*;

/// One example of every [`Change`] variant (and both [`Patch`] arms).
pub fn events() -> Vec<Event> {
    let ev = |rev, change| Event {
        rev: Rev(rev),
        change,
    };
    vec![
        ev(42, Change::Stream(stream())),
        ev(43, Change::Measurement(Patch::Set(measurement()))),
        ev(44, Change::Measurement(Patch::Deleted(MeasId(3)))),
        ev(45, Change::Trace(Patch::Set(trace_meta()))),
        ev(46, Change::Trace(Patch::Deleted(TraceId(8)))),
        ev(47, Change::Generator(generator())),
        ev(48, Change::Calibration(Patch::Set(cal_entry()))),
        ev(49, Change::Calibration(Patch::Deleted(cal_key()))),
        ev(73, Change::LineCalibration(Patch::Set(line_cal_entry()))),
        ev(74, Change::LineCalibration(Patch::Deleted(line_cal_key()))),
        ev(50, Change::Inputs(inputs())),
        ev(51, Change::Mic(Patch::Set(mic()))),
        ev(52, Change::SplLog(Patch::Set(spl_log()))),
        ev(53, Change::SplLog(Patch::Deleted(MeasId(4)))),
        ev(54, Change::Timing(timing())),
        ev(55, Change::Sweep(sweep_run())),
        ev(56, Change::Trace(Patch::Set(sweep_meta()))),
        ev(
            57,
            Change::Autosave(Autosave {
                state: AutosaveState::Failed {
                    reason: "No space left on device (os error 28)".into(),
                },
                saved_at: Some(WallNs(1_790_000_000_000_000_000)),
                log_failures: vec![LogWriteFailure {
                    meas: MeasId(4),
                    log: MeterLog::Bands,
                    reason: "disk full".into(),
                    since: WallNs(1_790_000_030_000_000_000),
                }],
                rig_logs_held: false,
            }),
        ),
        ev(58, Change::Mic(Patch::Deleted("ECM".into()))),
        ev(59, Change::Measurement(Patch::Set(spl_measurement()))),
        ev(60, Change::Recording(recording_run())),
        ev(61, Change::Stream(replay_stream())),
        ev(62, Change::Measurement(Patch::Set(math_measurement()))),
        ev(63, Change::Trace(Patch::Set(math_trace_meta()))),
        ev(64, Change::Outputs(outputs())),
        ev(
            65,
            Change::Generator(Generator {
                rev: crate::units::Rev(0),
                leases: Vec::new(),
                generators: Vec::new(),
                limited: 0,
                max_level: Dbfs(-40.0),
                bin_lock: Vec::new(),
                last_action: Some(GenAudit {
                    action: GenAction::MaxLevelRaised,
                    client: Some(ClientId("laptop".into())),
                    r#gen: None,
                    at: WallNs(1_790_000_000_000_000_000),
                }),
                ..generator()
            }),
        ),
        ev(66, Change::Measurement(Patch::Set(sweep_measurement()))),
        ev(
            67,
            Change::Working(WorkingSession {
                origin: None,
                dirty: false,
                saved_at: None,
                recover: None,
            }),
        ),
        ev(68, Change::Rig(rig())),
        ev(69, Change::Measurement(Patch::Set(align_measurement()))),
        ev(
            70,
            Change::Measurement(Patch::Set(super::eq::eq_measurement())),
        ),
        ev(71, Change::Trace(Patch::Set(super::eq::eq_trace_meta()))),
        ev(72, Change::Trace(Patch::Set(super::eq::eq_capture_meta()))),
        ev(
            73,
            Change::Measurement(Patch::Set(super::eq::eq_prediction())),
        ),
        ev(80, Change::Plan(Patch::Set(plan()))),
        ev(81, Change::Plan(Patch::Deleted("Club".into()))),
        ev(82, Change::Walk(Patch::Set(walk()))),
        ev(83, Change::Walk(Patch::Deleted(WalkId(2)))),
        ev(84, Change::WalkPlan(Patch::Set(plan()))),
        ev(85, Change::WalkPlan(Patch::Deleted("Club".into()))),
        ev(86, Change::Sim(super::sim::sim_running())),
        ev(
            87,
            Change::Sim(crate::model::SimState {
                status: crate::model::SimStatus::Cancelled {
                    why: crate::model::SimCancel::PlanChanged,
                },
                ..super::sim::sim_running()
            }),
        ),
        ev(88, Change::SimMap(Some(super::sim::sim_map_state()))),
        ev(89, Change::SimFit(Some(super::sim::sim_fit_kept()))),
        ev(90, Change::SimFit(None)),
        ev(91, Change::Clocks(clocks())),
        ev(
            92,
            Change::Clocks(Clocks {
                system: SystemClock::Unsynced {
                    maxerror_us: 16_000_000,
                },
                rtc: RtcState::Disagrees { by_s: -3_600 },
                capture: Some(DeviceClock {
                    device: DeviceId("system".into()),
                    rate: SampleClock::Measuring,
                }),
                stamp_map: None,
                stamp_watch: Some(StampWatch {
                    spread: StampSpread::NotMeasured {
                        taken: Seconds(150e-6),
                    },
                    break_bound: Seconds(375e-6),
                    state: StampWatchState::Settling,
                    moves: 0,
                    last_move: None,
                }),
            }),
        ),
        ev(
            93,
            Change::Clocks(Clocks {
                system: SystemClock::NotStated,
                rtc: RtcState::NotRead,
                capture: Some(DeviceClock {
                    device: DeviceId("soundcheck.wav".into()),
                    rate: SampleClock::Synthetic,
                }),
                stamp_map: None,
                stamp_watch: None,
            }),
        ),
        ev(94, Change::Clocks(Clocks::default())),
        ev(
            115,
            Change::Clocks(Clocks {
                stamp_watch: Some(StampWatch {
                    spread: StampSpread::AtCeiling {
                        held: Seconds(500e-6),
                        scatter: Seconds(2.1e-3),
                    },
                    break_bound: Seconds(1.25e-3),
                    state: StampWatchState::TooOften { unflagged: 3 },
                    moves: 7,
                    last_move: Some(StampMove {
                        told_at: SampleIndex(172_800_000),
                        kind: StampMoveKind::RanAway { ppm: -38.5 },
                    }),
                }),
                ..clocks()
            }),
        ),
        ev(95, Change::Clocks(super::remote::source_clocks())),
        ev(96, Change::Remote(super::remote::remote_state())),
        ev(97, Change::Remote(Default::default())),
        ev(98, Change::Server(server_summary())),
        ev(
            99,
            Change::Server(ServerSummary {
                status: NetStatusKind::Off,
                ctrl: None,
                port: None,
                fingerprint: None,
            }),
        ),
        ev(100, Change::Dynamics(super::dynamics::dynamics_playing())),
        ev(101, Change::Dynamics(super::dynamics::dynamics_failed())),
        ev(
            102,
            Change::Trace(Patch::Set(super::dynamics::dynamics_meta())),
        ),
        ev(
            103,
            Change::Measurement(Patch::Set(super::dynamics::dynamics_measurement())),
        ),
        ev(104, Change::Delay(Patch::Set(delay()))),
        ev(105, Change::Delay(Patch::Deleted(MeasId(3)))),
        ev(106, Change::DelayFinding(Patch::Set(finding()))),
        ev(107, Change::DelayFinding(Patch::Deleted(MeasId(3)))),
        ev(
            108,
            Change::Generator(Generator {
                generators: Vec::new(),
                detecting: true,
                bin_lock: Vec::new(),
                last_action: Some(GenAudit {
                    action: GenAction::LoopbackBurst,
                    client: Some(ClientId("laptop".into())),
                    r#gen: None,
                    at: WallNs(1_790_000_000_000_000_000),
                }),
                ..generator()
            }),
        ),
        ev(
            109,
            Change::Rig(Rig {
                artnet_socket: ArtnetSocket::NotConforming {
                    from_port: 40_000,
                    reason: ArtnetBindFailure::PortTaken,
                    os_error: "Address already in use (os error 98)".into(),
                },
                ..rig()
            }),
        ),
        ev(
            110,
            Change::Rig(Rig {
                artnet_socket: ArtnetSocket::CannotOpen {
                    os_error: "Cannot assign requested address (os error 99)".into(),
                },
                ..rig()
            }),
        ),
        ev(
            111,
            Change::Rig(Rig {
                resume_not_stored: Some("Read-only file system (os error 30)".into()),
                monitor_not_stored: Some("No space left on device (os error 28)".into()),
                resume_progress: ResumeProgress::Waiting {
                    window_s: 120,
                    error: "no such device".into(),
                },
                ..rig()
            }),
        ),
        ev(
            112,
            Change::Rig(Rig {
                resume_progress: ResumeProgress::Idle,
                ..rig()
            }),
        ),
        ev(
            113,
            Change::Autosave(Autosave {
                state: AutosaveState::OffThisRun {
                    reason: "autosave folder of another format; move it away, restart ac2d".into(),
                },
                saved_at: None,
                log_failures: Vec::new(),
                rig_logs_held: true,
            }),
        ),
        ev(
            114,
            Change::Generator(Generator {
                max_level: Dbfs(-30.0),
                max_level_not_stored: Some(MaxLevelNotStored {
                    reason: "the rig settings cannot be stored: read-only".into(),
                    restart_takes: None,
                }),
                ..generator()
            }),
        ),
        ev(
            119,
            Change::LevelSteps(super::level_steps::level_steps_playing()),
        ),
        ev(
            120,
            Change::LevelSteps(super::level_steps::level_steps_failed()),
        ),
        ev(
            121,
            Change::Trace(Patch::Set(super::level_steps::level_steps_meta())),
        ),
        ev(
            122,
            Change::Measurement(Patch::Set(super::level_steps::level_steps_measurement())),
        ),
        ev(
            123,
            Change::Autosave(Autosave {
                state: AutosaveState::Restoring,
                saved_at: None,
                log_failures: Vec::new(),
                rig_logs_held: false,
            }),
        ),
    ]
}
