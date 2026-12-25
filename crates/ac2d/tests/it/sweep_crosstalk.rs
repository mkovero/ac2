//! A sweep with stated undriven inputs: each is recorded beside the one measurement input
//! and stored as a crosstalk curve on its trace, named for its input, never as a trace of
//! its own; a leak of the driven path reads at its gain re the driven path, a digital
//! silence below its floor.
#![allow(clippy::unwrap_used)]

use crate::common;
use crate::sweep::{arm, create, request, run_until, start};
use crate::sweep_inputs::import_curve;

use ac2_audio::fake::{FakeDrive, FakePath};
use ac2_audio::{FakeBackend, FakeConfig};
use ac2_proto::model::{MeasConfig, MeasKind, MicCurveId, SessionRef, SweepConfig, SweepStatus};
use ac2_proto::{Command, ErrorCode};
use ac2d::Daemon;
use common::*;

/// The leak re the driven path: −60 dB.
const LEAK: f32 = 1e-3;

/// Loopback on input 1, the driven path on input 2, input 3 carrying the driven path at
/// −60 dB (same delay) over a little noise, input 4 nothing at all.
fn leaking_rig() -> FakeBackend {
    let at = LOOP_DELAY + ACOUSTIC_DELAY;
    FakeBackend::new(FakeConfig {
        sample_rate: FS,
        block_frames: BLOCK,
        inputs: 4,
        outputs: 2,
        drive: FakeDrive::Manual,
        seed: 5,
        paths: vec![
            FakePath::loopback(0, 0, LOOP_DELAY),
            FakePath::acoustic(0, 1, at, vec![ACOUSTIC_GAIN], 1e-5),
            FakePath::acoustic(0, 2, at, vec![ACOUSTIC_GAIN * LEAK], 1e-7),
        ],
        ..FakeConfig::default()
    })
    .unwrap()
}

fn crosstalk(inputs: Vec<u16>) -> SweepConfig {
    SweepConfig {
        crosstalk_inputs: inputs,
        ..request(crate::sweep::LEVEL)
    }
}

#[test]
fn slow_crosstalk_inputs_are_curves_on_the_measurement_inputs_trace() {
    init_log();
    let backend = leaking_rig();
    let h = Daemon::start(config(backend.clone(), inproc("sweep-crosstalk"))).unwrap();
    let (mut c, sub) = connect(&h, &[b"evt"]);
    let ka = Sub::connect(h.context(), h.data_endpoint(), &[b"ka"]);
    c.ok(Command::Hello {
        client: "crosstalk test".into(),
    });
    c.ok(Command::StreamOpen {
        config: ac2_proto::model::StreamConfig {
            input_channels: vec![0, 1, 2, 3],
            ..stream(true)
        },
    });
    let mut d = driver(&backend);
    let token = c.acquire();

    let meas = create(&mut c, "L to R", crosstalk(vec![2, 3]));
    arm(&mut c, token, meas);
    let r = start(&mut c, token, meas);
    assert_eq!(r.crosstalk_inputs, [2, 3]);
    let done = run_until(&mut d, &mut c, &sub, &ka, token, |x| {
        x.id == r.id && !x.active()
    });
    let SweepStatus::Done { traces } = done.status else {
        panic!("sweep failed: {:?}", done.status);
    };
    // One trace: the measurement input's. No crosstalk input makes one.
    assert_eq!(traces.len(), 1);
    let t = c.trace_data(Command::TraceGet {
        trace: traces[0],
        peaks: Vec::new(),
    });
    let centres = c
        .grid(Command::GridGet {
            grid_id: t.meta.grid_id,
        })
        .centres();
    let s = t.sweep.unwrap();
    let names: Vec<_> = s
        .crosstalk
        .iter()
        .map(|x| (x.input, x.name.as_str()))
        .collect();
    assert_eq!(names, [(2, "Input 3"), (3, "Input 4")]);
    let said = t.sweep_readings.unwrap().crosstalk;
    let leak = &s.crosstalk[0].curve;
    let mut n = 0;
    for (i, f) in centres.iter().enumerate() {
        if !(200.0..=4000.0).contains(f) {
            continue;
        }
        let l = f64::from(leak.level_db[i]);
        assert!((l + 60.0).abs() < 0.3, "{f:.0} Hz: {l:.2} dB");
        assert!(
            said[0].curve.below[i].is_none(),
            "{f:.0} Hz under its floor"
        );
        assert!(
            said[1].curve.below[i].is_some(),
            "{f:.0} Hz: silence over its floor"
        );
        n += 1;
    }
    assert!(n > 100, "{n} columns");
    assert!(!s.info.clipped);
}

/// Crosstalk is a ratio of two inputs' levels, each read through its own mic curve: with the
/// true ratio −60 dB, a curve c_M in use on the driven input and c_X on the undriven one the
/// curve reads −60 + c_M − c_X, and −60 + c_M for an undriven input without one. Each curve is
/// named on the trace and its columns are stored as measured. Taking the driven input's curve
/// off leaves −60 − c_X; put on again after the capture it reads as at the capture. A session
/// keeps both, and so does a daemon that loads it.
#[test]
fn slow_crosstalk_is_corrected_by_both_inputs_mic_curves() {
    use ac2_core::mic_curve::MicCurve;
    init_log();
    let at = LOOP_DELAY + ACOUSTIC_DELAY;
    let leak = || vec![ACOUSTIC_GAIN * LEAK];
    let backend = FakeBackend::new(FakeConfig {
        sample_rate: FS,
        block_frames: BLOCK,
        inputs: 4,
        outputs: 2,
        drive: FakeDrive::Manual,
        seed: 5,
        paths: vec![
            FakePath::loopback(0, 0, LOOP_DELAY),
            FakePath::acoustic(0, 1, at, vec![ACOUSTIC_GAIN], 1e-5),
            FakePath::acoustic(0, 2, at, leak(), 1e-7),
            FakePath::acoustic(0, 3, at, leak(), 1e-7),
        ],
        ..FakeConfig::default()
    })
    .unwrap();
    let h = Daemon::start(config(backend.clone(), inproc("sweep-crosstalk-mic"))).unwrap();
    let (mut c, sub) = connect(&h, &[b"evt"]);
    let ka = Sub::connect(h.context(), h.data_endpoint(), &[b"ka"]);
    c.ok(Command::Hello {
        client: "crosstalk test".into(),
    });
    c.ok(Command::StreamOpen {
        config: ac2_proto::model::StreamConfig {
            input_channels: vec![0, 1, 2, 3],
            ..stream(true)
        },
    });
    import_curve(&mut c, "M", 1, "20 0\n1000 0\n4000 6\n24000 6\n");
    import_curve(&mut c, "X", 2, "20 -4\n300 -4\n1000 0\n24000 0\n");
    let k = |p: &[(f64, f64)]| MicCurve::from_points(p).unwrap().normalised(1000.0);
    let k_m = k(&[(20.0, 0.0), (1000.0, 0.0), (4000.0, 6.0), (24000.0, 6.0)]);
    let k_x = k(&[(20.0, -4.0), (300.0, -4.0), (1000.0, 0.0), (24000.0, 0.0)]);
    let mut d = driver(&backend);
    let token = c.acquire();
    let meas = create(&mut c, "L to R", crosstalk(vec![2, 3]));
    arm(&mut c, token, meas);
    let r = start(&mut c, token, meas);
    let done = run_until(&mut d, &mut c, &sub, &ka, token, |x| {
        x.id == r.id && !x.active()
    });
    let SweepStatus::Done { traces } = done.status else {
        panic!("sweep failed: {:?}", done.status);
    };
    let trace = traces[0];
    let captured = c.trace_data(Command::TraceGet {
        trace,
        peaks: Vec::new(),
    });
    let centres = c
        .grid(Command::GridGet {
            grid_id: captured.meta.grid_id,
        })
        .centres();
    // `m`: the driven input's curve is on the trace.
    let check = |t: &ac2_proto::model::TraceData, m: f64| {
        let x = &t.sweep.as_ref().unwrap().crosstalk;
        let mut n = 0;
        for (i, f) in centres.iter().enumerate() {
            if !(200.0..=4000.0).contains(f) {
                continue;
            }
            let want = -60.0 + m * k_m.db(*f);
            for (curve, want) in [(&x[0].curve, want - k_x.db(*f)), (&x[1].curve, want)] {
                let l = f64::from(curve.level_db[i]);
                assert!(
                    (l - want).abs() < 0.3,
                    "{f:.0} Hz: {l:.2} dB, want {want:.2}"
                );
            }
            n += 1;
        }
        assert!(n > 100, "{n} columns");
    };
    check(&captured, 1.0);
    let xt = &captured.sweep.as_ref().unwrap().crosstalk;
    let mic = |i: usize| xt[i].mic.as_ref().map(|m| (m.name.as_str(), &m.curve));
    assert_eq!(mic(0), Some(("X", &None)));
    let applied = xt[0].mic_curve.as_ref().unwrap();
    assert_eq!(
        (applied.mic.as_str(), applied.curve.label.as_str()),
        ("X", "X")
    );
    assert_eq!(xt[1].mic_curve, None);
    // As exported, the columns are as measured.
    let csv = c.export_text(Command::TraceExport {
        trace,
        format: ac2_proto::model::ExportFormat::Ac2Csv,
    });
    let raw = ac2_traces::text::import(
        csv.as_bytes(),
        ac2_proto::model::ImportFormat::Ac2Csv,
        ac2_proto::model::ImportRole::Trace,
    )
    .unwrap();
    for x in &raw.sweep.unwrap().crosstalk {
        for (f, l) in centres.iter().zip(&x.curve.level_db) {
            if (200.0..=4000.0).contains(f) {
                assert!((l + 60.0).abs() < 0.3, "{f:.0} Hz: {l:.2} dB");
            }
        }
    }
    c.ok(Command::TraceMicCurve { trace, curve: None });
    check(
        &c.trace_data(Command::TraceGet {
            trace,
            peaks: Vec::new(),
        }),
        0.0,
    );
    c.ok(Command::TraceMicCurve {
        trace,
        curve: Some(MicCurveId {
            mic: "M".into(),
            label: "M".into(),
        }),
    });
    let late = c.trace_data(Command::TraceGet {
        trace,
        peaks: Vec::new(),
    });
    let bits = |t: &ac2_proto::model::TraceData| -> Vec<u32> {
        let x = &t.sweep.as_ref().unwrap().crosstalk;
        x.iter()
            .flat_map(|x| x.curve.level_db.iter().chain(&x.curve.floor_db))
            .map(|v| v.to_bits())
            .collect()
    };
    assert_eq!(bits(&late), bits(&captured));
    let session = SessionRef::Name {
        name: "crosstalk-mics".into(),
    };
    c.ok(Command::FileSave {
        session: session.clone(),
        overwrite: false,
    });
    c.ok(Command::TraceDelete { trace });
    c.ok(Command::FileLoad {
        session,
        discard: true,
    });
    let loaded = c.trace_data(Command::TraceGet {
        trace,
        peaks: Vec::new(),
    });
    assert_eq!(bits(&loaded), bits(&captured));
    assert_eq!(
        loaded.sweep.unwrap().crosstalk[0].mic_curve,
        captured.sweep.unwrap().crosstalk[0].mic_curve
    );
}

/// The measurement is refused at creation, in words, before any run.
#[test]
fn a_crosstalk_input_needs_one_measurement_input_and_no_other_role() {
    init_log();
    let backend = leaking_rig();
    let h = Daemon::start(config(backend, inproc("sweep-crosstalk-refused"))).unwrap();
    let (mut c, _sub) = connect(&h, &[b"evt"]);
    c.ok(Command::Hello {
        client: "crosstalk test".into(),
    });
    for (config, msg) in [
        (
            SweepConfig {
                measurement_inputs: vec![1, 3],
                ..crosstalk(vec![2])
            },
            "a crosstalk input is read re the one measurement input: 2 are listed",
        ),
        (
            crosstalk(vec![1]),
            "input 2 is a measurement input: it cannot also be a crosstalk input",
        ),
        (crosstalk(vec![0]), "input 1 is the reference"),
    ] {
        let e = c
            .call(Command::MeasCreate {
                config: MeasConfig {
                    scope: ac2_proto::model::MeasScope::Session,
                    name: "refused".into(),
                    kind: MeasKind::Sweep { config },
                    stimulus: None,
                },
            })
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::Invalid, "{e:?}");
        assert!(e.msg.contains(msg), "{}", e.msg);
    }
}
