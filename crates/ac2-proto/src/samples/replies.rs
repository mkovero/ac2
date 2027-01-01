//! Every reply.

use super::builders::*;
use super::events::events;
use super::spl::*;
use super::state::*;
use super::traces::*;
use crate::ctrl::{
    ErrorCode, ErrorDetail, ImportProblem, MicCurveFileReason, ProtoError, Reply, ReplyBody,
    Warning, Welcome,
};
use crate::event::{SnapshotTransfer, StateSnapshot};
use crate::model::*;
use crate::units::*;

/// One example of every [`Warning`] variant.
pub fn warnings() -> Vec<Warning> {
    vec![
        Warning::RigMonitorBlind {
            meas: vec![MeasId(3), MeasId(7)],
        },
        Warning::RigMonitorMoved {
            meas: vec![MeasId(3)],
        },
        Warning::RecordingEnded {
            recording: RecordingRef::Name {
                name: "2026-11-25_soundcheck".into(),
            },
        },
        Warning::LineLevelUnusual {
            full_scale: Dbu(-12.5),
        },
        Warning::ArtnetNotConforming {
            from_port: 40_000,
            reason: ArtnetBindFailure::PortTaken,
        },
        Warning::ArtnetCannotOpen {
            os_error: "Cannot assign requested address (os error 99)".into(),
        },
        Warning::ArtnetUniverseZero,
        Warning::OutputSourceAdded { output: 1 },
        Warning::OutputSourceNotCaptured {
            output: 2,
            why: crate::SourceNotCaptured::NotAnOutput,
        },
        Warning::OutputSourceNotCaptured {
            output: 1,
            why: crate::SourceNotCaptured::SeparateClocks,
        },
        Warning::ResumeNotStored {
            error: "No space left on device (os error 28)".into(),
        },
        Warning::MaxLevelNotStored {
            max_level: Dbfs(-30.0),
            not_stored: MaxLevelNotStored {
                reason: "Read-only file system (os error 30)".into(),
                restart_takes: Some(Dbfs(-20.0)),
            },
        },
        Warning::DmxSendFailed {
            output: DmxOutput::Sacn,
            error: "cannot send sACN universe 1 to 192.168.1.60:5568: No route to host".into(),
        },
    ]
}

/// Sample reply `i` around `result`; the first carries every [`Warning`].
pub fn reply(i: usize, result: Result<ReplyBody, ProtoError>) -> Reply {
    let r = Reply::new(RequestId(i as u64), result);
    if i == 0 {
        r.with_warnings(warnings())
    } else {
        r
    }
}

/// One example of every [`ReplyBody`] variant, plus an error.
pub fn replies() -> Vec<Result<ReplyBody, ProtoError>> {
    vec![
        Ok(ReplyBody::Ack { rev: Rev(42) }),
        Ok(ReplyBody::Welcome(Welcome {
            server: "ac2d 0.0.0".into(),
            client_id: ClientId("alice".into()),
            daemon_incarnation: DaemonIncarnation(0x5eed_5eed_5eed_5eed),
            stream_epoch: StreamEpoch(2),
            rev: Rev(42),
            rig_id: RigId(0x0123_4567_89ab_cdef),
            name: "ac2 on pupu".into(),
            role: crate::model::ClientRole::Operator,
        })),
        Ok(ReplyBody::Backends(vec![
            BackendInfo {
                kind: BackendKind::Jack,
                description: "JACK audio server".into(),
                availability: Availability::Available,
                devices: vec![DeviceInfo {
                    backend: BackendKind::Jack,
                    host: "jack".into(),
                    id: DeviceId("jack".into()),
                    name: "JACK server".into(),
                    input: Some(DirectionInfo {
                        max_channels: 2,
                        rates_hz: vec![RangeU32 {
                            min: 48_000,
                            max: 48_000,
                        }],
                        buffer_frames: Some(RangeU32 { min: 256, max: 256 }),
                        default_rate_hz: Some(48_000),
                        default_buffer_frames: Some(256),
                        channel_names: Some(vec!["capture_1".into(), "capture_2".into()]),
                        system_default: true,
                        spare_channels: 62,
                    }),
                    output: None,
                    duplex_clock: ClockRelation::SingleCallback,
                    index: IndexExactness::Exact,
                    clock_sources: vec![],
                    notes: vec![],
                }],
            },
            BackendInfo {
                kind: BackendKind::CoreAudio,
                description: "Core Audio".into(),
                availability: Availability::Unavailable {
                    reason: "no devices".into(),
                },
                devices: vec![],
            },
            BackendInfo {
                kind: BackendKind::Asio,
                description: "ASIO drivers".into(),
                availability: Availability::Available,
                devices: vec![DeviceInfo {
                    backend: BackendKind::Asio,
                    host: "asio".into(),
                    id: DeviceId("Fireface USB".into()),
                    name: "Fireface USB".into(),
                    input: Some(DirectionInfo {
                        max_channels: 2,
                        rates_hz: vec![
                            RangeU32 {
                                min: 44_100,
                                max: 44_100,
                            },
                            RangeU32 {
                                min: 48_000,
                                max: 48_000,
                            },
                        ],
                        buffer_frames: Some(RangeU32 { min: 32, max: 2048 }),
                        default_rate_hz: Some(48_000),
                        default_buffer_frames: Some(256),
                        channel_names: Some(vec!["Mic/Line 1".into(), "Mic/Line 2".into()]),
                        system_default: true,
                        spare_channels: 0,
                    }),
                    output: Some(DirectionInfo {
                        max_channels: 2,
                        rates_hz: vec![RangeU32 {
                            min: 48_000,
                            max: 48_000,
                        }],
                        buffer_frames: Some(RangeU32 { min: 32, max: 2048 }),
                        default_rate_hz: Some(48_000),
                        default_buffer_frames: Some(256),
                        channel_names: Some(vec!["Analog 1".into(), "Analog 2".into()]),
                        system_default: true,
                        spare_channels: 0,
                    }),
                    duplex_clock: ClockRelation::SingleCallback,
                    index: IndexExactness::Exact,
                    clock_sources: vec![
                        ClockSource {
                            name: "Internal".into(),
                            current: false,
                        },
                        ClockSource {
                            name: "Word Clock".into(),
                            current: true,
                        },
                    ],
                    notes: vec!["buffer 32–2048 frames in powers of two".into()],
                }],
            },
        ])),
        Ok(ReplyBody::Preview(Preview {
            backend: BackendKind::Jack,
            device: DeviceId("jack".into()),
            channels: 2,
            sample_rate_hz: 48_000,
            expires_in_ms: 5000,
        })),
        Ok(ReplyBody::LoopbackDetection(LoopbackDetection {
            backend: BackendKind::Jack,
            input_device: DeviceId("jack".into()),
            output_device: DeviceId("jack".into()),
            output: 0,
            level: Dbfs(-30.0),
            ranked: vec![
                LoopbackCandidate {
                    input: 0,
                    delay: Seconds(32.0 / 48_000.0),
                    delay_samples: Samples(32),
                    correlation: 0.999,
                    gain: Some(Db(-0.5)),
                },
                LoopbackCandidate {
                    input: 1,
                    delay: Seconds(0.0),
                    delay_samples: Samples(0),
                    correlation: 0.0,
                    gain: None,
                },
            ],
            loopback: Some(0),
            clock: ClockRelation::SingleCallback,
        })),
        Ok(ReplyBody::Stream(stream())),
        Ok(ReplyBody::Lease(Lease {
            lease_token: token(),
            expires_in_ms: 1500,
            lease: crate::units::Rev(40),
        })),
        Ok(ReplyBody::Generator(generator())),
        Ok(ReplyBody::Measurement(measurement())),
        Ok(ReplyBody::DelayFinding(finding())),
        Ok(ReplyBody::DelayFinding(accepted_finding())),
        Ok(ReplyBody::DelayFinding(refused_finding())),
        Ok(ReplyBody::Delay(delay())),
        Ok(ReplyBody::Trace(trace_meta())),
        Ok(ReplyBody::Traces(vec![
            trace_meta(),
            imported_trace_meta(),
            generated_trace_meta(),
        ])),
        Ok(ReplyBody::TraceData(Box::new(TraceData {
            meta: trace_meta(),
            mag_db: vec![0.0, -3.0, f32::NAN],
            phase_deg: Some(vec![0.0, 45.0, f32::NAN]),
            coherence: None,
            group_delay_s: Some(vec![0.0125, f32::NAN, f32::NAN]),
            phase_turns: Some(vec![0, -1, -1]),
            peaks: vec![TracePeaks {
                blank_below: Some(0.5),
                peaks: CurvePeaks {
                    max: vec![PeakAt {
                        freq: Hz(1000.5),
                        column: 1,
                    }],
                    min: Vec::new(),
                    comb: Some(Hz(250.0)),
                },
            }],
            sweep_readings: None,
            ir_peak: Some(IrPeak {
                amplitude: Some(0.75),
                etc: Some(Db(-2.5)),
            }),
            sweep: None,
            dynamics: None,
            level_steps: None,
            ir: Some(TransferIr {
                sample_rate_hz: Hz(48_000.0),
                ir: TraceIr {
                    t0: Seconds(-2.0 / 48_000.0),
                    dt: Seconds(1.0 / 48_000.0),
                    linear: vec![0.0, -0.125, 0.75, 0.25],
                    etc_db: vec![-200.0, -12.0, -2.5, -9.0],
                },
            }),
        }))),
        Ok(ReplyBody::TraceData(Box::new(TraceData {
            meta: sweep_meta(),
            mag_db: vec![-6.0, -6.5, f32::NAN],
            phase_deg: Some(vec![10.0, -20.0, f32::NAN]),
            coherence: None,
            group_delay_s: None,
            phase_turns: None,
            peaks: Vec::new(),
            sweep_readings: Some(Box::new(sweep_readings())),
            ir_peak: Some(IrPeak {
                amplitude: Some(0.5),
                etc: Some(Db(-6.0)),
            }),
            sweep: Some(sweep_data()),
            dynamics: None,
            level_steps: None,
            ir: None,
        }))),
        Ok(ReplyBody::TraceData(Box::new(TraceData {
            meta: super::dynamics::dynamics_meta(),
            mag_db: Vec::new(),
            phase_deg: None,
            coherence: None,
            group_delay_s: None,
            phase_turns: None,
            peaks: Vec::new(),
            sweep_readings: None,
            ir_peak: None,
            sweep: None,
            dynamics: Some(Box::new(super::dynamics::dynamics_data())),
            level_steps: None,
            ir: None,
        }))),
        Ok(ReplyBody::TraceData(Box::new(TraceData {
            meta: super::level_steps::level_steps_meta(),
            mag_db: Vec::new(),
            phase_deg: None,
            coherence: None,
            group_delay_s: None,
            phase_turns: None,
            peaks: Vec::new(),
            sweep_readings: None,
            ir_peak: None,
            sweep: None,
            dynamics: None,
            level_steps: Some(Box::new(super::level_steps::level_steps_data())),
            ir: None,
        }))),
        Ok(ReplyBody::Dynamics(super::dynamics::dynamics_playing())),
        Ok(ReplyBody::LevelSteps(
            super::level_steps::level_steps_playing(),
        )),
        Ok(ReplyBody::Sweep(SweepRun {
            status: SweepStatus::Playing {
                level: 2,
                repeat: 1,
            },
            ..sweep_run()
        })),
        Ok(ReplyBody::Sweep(SweepRun {
            status: SweepStatus::Failed {
                reason: SweepFailure::Stopped,
                msg: "the stimulus was stopped".into(),
                traces: vec![TraceId(9), TraceId(10)],
                missing: vec![Dbfs(-40.0)],
            },
            ..sweep_run()
        })),
        Ok(ReplyBody::DynamicsTable(Box::new(
            super::dynamics::dynamics_table(),
        ))),
        Ok(ReplyBody::DynamicsTable(Box::new(
            super::dynamics::dynamics_table_in_every_word(),
        ))),
        Ok(ReplyBody::AlignOverlap {
            band: Some(AlignBand {
                lo_hz: Hz(65.0),
                hi_hz: Hz(130.0),
            }),
        }),
        Ok(ReplyBody::AlignOverlap { band: None }),
        Ok(ReplyBody::DynamicsEnvelope(Box::new(
            super::dynamics::dynamics_data()
                .envelope(4, 0)
                .expect("the sample run measures input 4"),
        ))),
        Ok(ReplyBody::Calibration(cal_entry())),
        Ok(ReplyBody::Calibration(electrical_cal_entry())),
        Ok(ReplyBody::LineCalibration(line_cal_entry())),
        Ok(ReplyBody::Calibrations {
            calibrations: vec![cal_entry()],
            line_calibrations: vec![line_cal_entry()],
            mics: vec![mic()],
        }),
        Ok(ReplyBody::Inputs(inputs())),
        Ok(ReplyBody::Mic(mic())),
        Ok(ReplyBody::SplLogPage(spl_log_page())),
        Ok(ReplyBody::SplHistory(Box::new(spl_history()))),
        Ok(ReplyBody::SplBandLog(Box::new(spl_band_log()))),
        Ok(ReplyBody::SplBandHistory(Box::new(spl_band_history()))),
        Ok(ReplyBody::Snapshot(Box::new(StateSnapshot {
            state: state(),
            rev: Rev(42),
            daemon_incarnation: DaemonIncarnation(0x5eed_5eed_5eed_5eed),
            stream_epoch: StreamEpoch(2),
        }))),
        Ok(ReplyBody::SnapshotTransfer(SnapshotTransfer {
            rev: Rev(42),
            transfer: Transfer {
                transfer: TransferId(9),
                file_name: SnapshotTransfer::file_name(Rev(42)),
                bytes: 5_242_880,
                sha256: "2c26b46b68ffc68ff99b453c1d30413413422d706483bfa0f98a5e886266e7ae".into(),
                chunk_bytes: 1 << 20,
            },
        })),
        Ok(ReplyBody::Events(events())),
        Ok(ReplyBody::Grid(grids().remove(1))),
        Ok(ReplyBody::SessionFile(session_file())),
        Ok(ReplyBody::Sessions(vec![session_file()])),
        Ok(ReplyBody::Transfer(Transfer {
            transfer: TransferId(4),
            file_name: "friday show.ac2session".into(),
            bytes: 1_234_567,
            sha256: "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08".into(),
            chunk_bytes: 1 << 20,
        })),
        Ok(ReplyBody::Chunk(Blob(vec![0x1f, 0x8b]))),
        Ok(ReplyBody::Salvage(Salvage {
            version: Some(19),
            imported: vec![trace_meta()],
            spl_logs: vec![MeasId(7)],
            refused: vec![SalvageRefusal {
                file: "traces/9-0a1b2c3d4e5f6071.csv".into(),
                reason: "ac2 trace CSV version 3; this build reads version 4".into(),
            }],
        })),
        Ok(ReplyBody::Recording(recording_run())),
        Ok(ReplyBody::Recordings(vec![recording_file()])),
        Ok(ReplyBody::Plan(plan())),
        Ok(ReplyBody::Plans(vec![plan()])),
        Ok(ReplyBody::Walk(walk())),
        Ok(ReplyBody::Sim(super::sim::sim_running())),
        Ok(ReplyBody::Outputs(outputs())),
        Ok(ReplyBody::Server(server_info())),
        Ok(ReplyBody::SourceState(Box::new(
            super::remote::source_state(),
        ))),
        Ok(ReplyBody::Server(server_info_off())),
        Ok(ReplyBody::Server(server_info_fixed())),
        Ok(ReplyBody::Server(ServerInfo {
            local: Some(LocalServer::Embedded),
            toggle: NetToggle::Unavailable {
                reason: NetUnavailable::InProcess,
            },
            ..server_info_off()
        })),
        Err(ProtoError {
            code: ErrorCode::Conflict,
            msg: "state moved".into(),
            detail: Some(ErrorDetail::Conflict { rev: Rev(50) }),
        }),
        Err(ProtoError {
            code: ErrorCode::Conflict,
            msg: "measurement 1 changed since".into(),
            detail: Some(ErrorDetail::StaleMeas {
                meas: MeasId(1),
                edit_rev: Rev(51),
            }),
        }),
        Err(ProtoError {
            code: ErrorCode::Conflict,
            msg: "EQ 1 changed since".into(),
            detail: Some(ErrorDetail::EqConflict {
                set: EqSetId(1),
                rev: 4,
            }),
        }),
        Err(ProtoError {
            code: ErrorCode::Refused,
            msg: "output 2 is played by Main L: stop it first".into(),
            detail: Some(ErrorDetail::OutputOwned {
                output: 1,
                owner: crate::model::GenKey::Meas { meas: MeasId(3) },
            }),
        }),
        Err(ProtoError {
            code: ErrorCode::Invalid,
            msg: "out 6 is a source: it cannot be the loopback input".into(),
            detail: Some(ErrorDetail::OutputSource {
                output: 5,
                refusal: crate::ctrl::OutputSourceRefusal::Loopback,
            }),
        }),
        Err(ProtoError {
            code: ErrorCode::Invalid,
            msg: "the floor's material \"lino\" is not in the simulator's table".into(),
            detail: Some(ErrorDetail::Sim {
                reason: crate::model::SimRefusal::UnknownMaterial {
                    surface: crate::model::Surface::Floor,
                    name: "lino".into(),
                },
            }),
        }),
        Err(ProtoError {
            code: ErrorCode::Invalid,
            msg: "a 0.25 m map has 9000 cells; at most 4096".into(),
            detail: Some(ErrorDetail::Sim {
                reason: crate::model::SimRefusal::MapTooFine {
                    cells: 9000,
                    max: 4096,
                },
            }),
        }),
        Err(ProtoError {
            code: ErrorCode::ResyncRequired,
            msg: "gap expired".into(),
            detail: Some(ErrorDetail::Resync { oldest: Rev(100) }),
        }),
        Err(ProtoError {
            code: ErrorCode::Invalid,
            msg: "line 12: not a number".into(),
            detail: Some(ErrorDetail::Import {
                line: Some(12),
                problem: ImportProblem::BadNumber,
            }),
        }),
        Err(ProtoError {
            code: ErrorCode::Conflict,
            msg: "unsaved changes".into(),
            detail: Some(ErrorDetail::UnsavedChanges {
                origin: Some(SessionOrigin::Path {
                    path: "/srv/shows/friday".into(),
                }),
            }),
        }),
        Err(ProtoError {
            code: ErrorCode::Conflict,
            msg: "session exists".into(),
            detail: Some(ErrorDetail::SessionExists {
                name: "friday show".into(),
                saved_at: WallNs(1_790_000_000_000_000_000),
            }),
        }),
        Err(ProtoError {
            code: ErrorCode::TooLarge,
            msg: "the reply is 21.3 MiB, over the 4 MiB limit of one message".into(),
            detail: None,
        }),
        Err(ProtoError::restoring()),
        Err(ProtoError {
            code: ErrorCode::Unsupported,
            msg: "session format 2".into(),
            detail: Some(ErrorDetail::SessionVersion {
                found: 2,
                supported: 1,
            }),
        }),
        Err(ProtoError {
            code: ErrorCode::Invalid,
            msg: "line 7: frequency is not above the previous line's".into(),
            detail: Some(ErrorDetail::MicCurveFile {
                line: Some(7),
                reason: MicCurveFileReason::NotAscending,
            }),
        }),
        Err(ProtoError {
            code: ErrorCode::Refused,
            msg: "calibration store is unreadable".into(),
            detail: Some(ErrorDetail::CalStore {
                path: "/home/op/.config/ac2/calibrations.json".into(),
                reason: "expected value at line 1 column 1".into(),
            }),
        }),
        Err(ProtoError {
            code: ErrorCode::NotFound,
            msg: "no trace 9".into(),
            detail: None,
        }),
        Err(ProtoError {
            code: ErrorCode::Refused,
            msg: "the reference is the loopback's input: play on output 3 too".into(),
            detail: Some(ErrorDetail::ReferenceNotPlayed { output: 2 }),
        }),
    ]
}
