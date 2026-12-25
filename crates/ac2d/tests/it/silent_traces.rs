//! Captures of a digitally silent input are true results with no level in any column: a
//! session holding one saves, opens and comes back from the autosave with the same columns,
//! while a file imported by hand with as little in it is still refused.
#![allow(clippy::unwrap_used)]

use crate::common;

use std::time::Duration;

use ac2_audio::fake::{FakeDrive, FakePath};
use ac2_audio::{FakeBackend, FakeConfig};
use ac2_proto::Command;
use ac2_proto::model::*;
use ac2_proto::units::*;
use ac2d::{AutosaveConfig, Daemon, Handle};
use common::*;

use crate::autosave::autosave_event;
use crate::sessions::{named, save, traces};

const T: Duration = Duration::from_secs(10);

/// The reference hears the generator; input 2 is not connected and reads digital zero.
fn silent_rig() -> FakeBackend {
    FakeBackend::new(FakeConfig {
        sample_rate: FS,
        block_frames: BLOCK,
        inputs: 4,
        outputs: 2,
        drive: FakeDrive::Manual,
        seed: 7,
        paths: vec![FakePath::loopback(0, 0, LOOP_DELAY)],
        ..FakeConfig::default()
    })
    .unwrap()
}

fn start(dir: &std::path::Path) -> (Handle, FakeBackend) {
    init_log();
    let backend = silent_rig();
    let mut cfg = steady_config(backend.clone(), inproc(&unique("silent-traces")));
    cfg.session_dir = Some(dir.join("sessions"));
    cfg.autosave = Some(AutosaveConfig {
        dir: dir.join("autosave"),
        restore: true,
    });
    (Daemon::start(cfg).unwrap(), backend)
}

fn session_meas(name: &str, kind: MeasKind) -> MeasConfig {
    MeasConfig {
        scope: MeasScope::Session,
        name: name.into(),
        kind,
        stimulus: None,
    }
}

/// Every trace with its columns, as text: a gap (NaN) equals itself there.
fn contents(c: &mut Client) -> Vec<String> {
    traces(c)
        .into_iter()
        .map(|t| {
            let d = c.trace_data(Command::TraceGet {
                trace: t.id,
                peaks: Vec::new(),
            });
            format!("{t:?} {d:?}")
        })
        .collect()
}

#[test]
fn captures_of_a_silent_input_save_open_and_come_back() {
    let dir = tempfile::tempdir().unwrap();
    let (h, backend) = start(dir.path());
    let (mut c, sub) = connect(&h, &[b"evt"]);
    c.ok(Command::StreamOpen {
        config: stream(true),
    });
    let spectrum = SpectrumConfig {
        resolution: SpecResolution::Fixed { fft_len: 4096 },
        ..SpectrumConfig::on_input(1)
    };
    let kinds = [
        ("tf", transfer("tf")),
        (
            "spec",
            session_meas("spec", MeasKind::Spectrum { config: spectrum }),
        ),
        (
            "rta",
            session_meas(
                "rta",
                MeasKind::Rta {
                    config: RtaConfig::on_input(1, BandFraction::Third),
                },
            ),
        ),
    ];
    let ids: Vec<MeasId> = kinds
        .iter()
        .map(|(_, config)| {
            let m = c.measurement(Command::MeasCreate {
                config: config.clone(),
            });
            c.ok(Command::MeasStart { meas: m.id });
            m.id
        })
        .collect();
    let tok = c.acquire();
    c.arm_fire(
        tok,
        GeneratorSettings {
            signal: Signal::Pink,
            level: Dbfs(-20.0),
            band: None,
            outputs: vec![0],
        },
    );
    let results: Vec<Sub> = ids
        .iter()
        .map(|id| {
            let topic = format!("d/{}/", id.0);
            Sub::connect(h.context(), h.data_endpoint(), &[topic.as_bytes()])
        })
        .collect();
    let mut d = driver(&backend);
    for _ in 0..4 {
        run(&mut d, 0.5);
        c.ok(Command::GenRefresh { lease_token: tok });
    }
    for r in &results {
        r.frame(T, |_| true).expect("a result");
    }
    let mut kept = Vec::new();
    for ((name, _), meas) in kinds.iter().zip(&ids) {
        for take in 1..=2 {
            kept.push(c.trace(Command::TraceCapture {
                meas: *meas,
                name: format!("{name} {take}"),
                slot: None,
            }));
        }
    }
    // Averages of silence are silence too.
    for pair in [&kept[2..4], &kept[4..6]] {
        c.trace(Command::TraceAverage {
            traces: pair.iter().map(|t| t.id).collect(),
            method: AverageMethod::Power,
            reference: DelayReference::Fixed {
                delay: Seconds(0.0),
            },
            name: "average".into(),
        });
    }
    for t in traces(&mut c) {
        let data = c.trace_data(Command::TraceGet {
            trace: t.id,
            peaks: Vec::new(),
        });
        assert!(
            data.mag_db.iter().all(|v| v.is_nan()),
            "{}: silence has no level",
            t.edit.name
        );
    }
    let stored = contents(&mut c);
    assert_eq!(stored.len(), 8);

    save(&mut c, "silent", false).unwrap();
    c.ok(Command::FileNew { discard: true });
    assert!(traces(&mut c).is_empty());
    c.ok(Command::FileLoad {
        session: named("silent"),
        discard: true,
    });
    assert_eq!(contents(&mut c), stored, "opened again");

    // A given file with as little in it draws nothing: still refused.
    let csv = c.export_text(Command::TraceExport {
        trace: kept[2].id,
        format: ExportFormat::Ac2Csv,
    });
    let e = c
        .import(Import {
            file_name: "silent.csv".into(),
            content: Blob(csv.into_bytes()),
            format: ImportFormat::Auto,
            role: ImportRole::Trace,
            ir: None,
            owner: TraceOwner::Imported,
        })
        .unwrap_err();
    assert!(e.msg.contains("fewer than two rows"), "{}", e.msg);

    autosave_event(&sub, |a| a.state == AutosaveState::Saved);
    drop(c);
    shutdown_driving(h, Some(d));

    let (h, _backend) = start(dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    assert_eq!(contents(&mut c), stored, "restored from the autosave");
    h.shutdown();
}
