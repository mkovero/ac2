//! A sweep with stated undriven inputs: each is recorded beside the one measurement input
//! and stored as a crosstalk curve on its trace, named for its input, never as a trace of
//! its own; a leak of the driven path reads at its gain re the driven path, a digital
//! silence below its floor.
#![allow(clippy::unwrap_used)]

use crate::common;
use crate::sweep::{arm, create, request, run_until, start};

use ac2_audio::fake::{FakeDrive, FakePath};
use ac2_audio::{FakeBackend, FakeConfig};
use ac2_proto::model::{MeasConfig, MeasKind, SweepConfig, SweepStatus};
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
    let margin = s.info.floor_margin;
    let (leak, silent) = (&s.crosstalk[0].curve, &s.crosstalk[1].curve);
    let mut n = 0;
    for (i, f) in centres.iter().enumerate() {
        if !(200.0..=4000.0).contains(f) {
            continue;
        }
        let l = f64::from(leak.level_db[i]);
        assert!((l + 60.0).abs() < 0.3, "{f:.0} Hz: {l:.2} dB");
        assert!(leak.valid(i, margin), "{f:.0} Hz under its floor");
        assert!(
            !silent.valid(i, margin),
            "{f:.0} Hz: silence over its floor"
        );
        n += 1;
    }
    assert!(n > 100, "{n} columns");
    assert!(!s.info.clipped);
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
