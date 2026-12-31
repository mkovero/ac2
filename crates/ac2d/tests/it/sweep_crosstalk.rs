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
/// off leaves −60 − c_X; put on again after the capture it reads as at the capture. So does the
/// undriven input's: off it leaves −60 + c_M. On again, either is 0 dB where the calibration of
/// that mic on that input was read, not where the mic's newest was, as at the run. A session keeps
/// both, and so does a daemon that loads it.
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
    let dir = tempfile::tempdir().unwrap();
    // X was calibrated at 250 Hz on its input, and later at 1 kHz on another one.
    let mut here = crate::cal_logs::cal(2, "X", 120.0);
    here.spl.freq = ac2_proto::units::Hz(250.0);
    let mut later = crate::cal_logs::cal(1, "X", 120.0);
    later.spl.calibrated_at.0 += 1_000_000_000;
    // So was M, on the driven input at 1 kHz and later at 4 kHz on another one.
    let driven = crate::cal_logs::cal(1, "M", 120.0);
    let mut elsewhere = crate::cal_logs::cal(3, "M", 120.0);
    elsewhere.spl.freq = ac2_proto::units::Hz(4000.0);
    elsewhere.spl.calibrated_at.0 += 1_000_000_000;
    crate::cal_logs::store(dir.path(), &[here, later, driven, elsewhere], &[]);
    let mut cfg = config(backend.clone(), inproc("sweep-crosstalk-mic"));
    cfg.cal_store = Some(dir.path().join("calibrations.json"));
    let h = Daemon::start(cfg).unwrap();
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
    let k = |p: &[(f64, f64)], f| MicCurve::from_points(p).unwrap().normalised(f);
    let k_m = k(
        &[(20.0, 0.0), (1000.0, 0.0), (4000.0, 6.0), (24000.0, 6.0)],
        1000.0,
    );
    let k_x = k(
        &[(20.0, -4.0), (300.0, -4.0), (1000.0, 0.0), (24000.0, 0.0)],
        250.0,
    );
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
    // `m`: the driven input's curve is on the trace; `on2`, `on3`: X's is on that input.
    let check_with = |t: &ac2_proto::model::TraceData, m: f64, on2: f64, on3: f64| {
        let x = &t.sweep.as_ref().unwrap().crosstalk;
        let mut n = 0;
        for (i, f) in centres.iter().enumerate() {
            if !(200.0..=4000.0).contains(f) {
                continue;
            }
            let want = -60.0 + m * k_m.db(*f);
            for (curve, want) in [
                (&x[0].curve, want - on2 * k_x.db(*f)),
                (&x[1].curve, want - on3 * (k_x.db(*f) - k_x.db(1000.0))),
            ] {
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
    let check = |t: &ac2_proto::model::TraceData, m: f64| check_with(t, m, 1.0, 0.0);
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
    c.ok(Command::TraceMicCurve {
        trace,
        input: None,
        curve: None,
    });
    check(
        &c.trace_data(Command::TraceGet {
            trace,
            peaks: Vec::new(),
        }),
        0.0,
    );
    c.ok(Command::TraceMicCurve {
        trace,
        input: None,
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
    // The same for the undriven input's own curve, and each input's leaves the other's be.
    let on = |input: u16, curve: Option<&str>| Command::TraceMicCurve {
        trace,
        input: Some(input),
        curve: curve.map(|n| MicCurveId {
            mic: n.into(),
            label: n.into(),
        }),
    };
    let rev = c.trace(on(2, None)).crosstalk_mic_rev;
    let get = Command::TraceGet {
        trace,
        peaks: Vec::new(),
    };
    let off = c.trace_data(get.clone());
    check_with(&off, 1.0, 0.0, 0.0);
    assert_eq!(off.sweep.as_ref().unwrap().crosstalk[0].mic_curve, None);
    assert_eq!(off.meta.mic_curve, captured.meta.mic_curve);
    let e = c.call(on(2, None)).unwrap_err();
    assert_eq!(e.code, ErrorCode::NotFound, "{e:?}");
    // On the input X was not calibrated on, its newest calibration is the one there is.
    c.ok(on(3, Some("X")));
    check_with(&c.trace_data(get.clone()), 1.0, 0.0, 1.0);
    c.ok(on(3, None));
    let t = c.trace(on(2, Some("X")));
    assert_eq!(t.crosstalk_mic_rev, rev + 3);
    let late = c.trace_data(get.clone());
    assert_eq!(bits(&late), bits(&captured));
    let named =
        |t: &ac2_proto::model::TraceData| t.sweep.as_ref().unwrap().crosstalk[0].mic_curve.clone();
    assert_eq!(named(&late), named(&captured));
    // The driven input named is the trace's own; an input of no part in it is none.
    c.ok(on(1, None));
    check(&c.trace_data(get.clone()), 0.0);
    c.ok(on(1, Some("M")));
    let e = c.call(on(0, Some("X"))).unwrap_err();
    assert_eq!(e.code, ErrorCode::Invalid, "{e:?}");
    assert!(e.msg.contains("input 1 is no crosstalk input"), "{}", e.msg);
    let mut edit = c.trace_data(get.clone()).meta.edit;
    edit.locked = true;
    c.ok(Command::TraceUpdate {
        trace,
        edit: edit.clone(),
    });
    let e = c.call(on(2, None)).unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    edit.locked = false;
    c.ok(Command::TraceUpdate { trace, edit });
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
    // Saved over that file, the change is what it holds.
    c.ok(on(2, None));
    let session = SessionRef::Name {
        name: "crosstalk-mics".into(),
    };
    c.ok(Command::FileSave {
        session: session.clone(),
        overwrite: true,
    });
    c.ok(on(2, Some("X")));
    c.ok(Command::FileLoad {
        session,
        discard: true,
    });
    check_with(&c.trace_data(get), 1.0, 0.0, 0.0);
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
