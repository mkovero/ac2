//! Level-steps measurements (`MeasKind::LevelSteps`, `level_steps.run`) end to end on the
//! fake rig against the real daemon: a sine stepped through two levels at two frequencies,
//! read through a linear path of known gain, stored as one trace the measurement owns; a
//! level above the maximum refuses the whole list before anything plays; a run stopped
//! part-way keeps its finished steps, marked incomplete; a run whose measured input never
//! carries the sine ends not measured and stores nothing.
#![allow(clippy::unwrap_used)]

use crate::common;

use std::time::{Duration, Instant};

use ac2_audio::fake::{FakeDrive, FakePath};
use ac2_audio::{FakeBackend, FakeConfig, FakeDriver};
use ac2_proto::event::Change;
use ac2_proto::frame::FrameData;
use ac2_proto::model::{
    DepthPolicy, GenKey, GenWhich, LevelStepsConfig, LevelStepsFailure, LevelStepsRun,
    LevelStepsStatus, MeasConfig, MeasKind, StepLevel, TraceKind, TraceOwner, TraceSource,
};
use ac2_proto::units::{Dbfs, Hz, LeaseToken, MeasId, Seconds};
use ac2_proto::{Command, ErrorCode};
use ac2d::Daemon;
use common::*;

fn rig() -> FakeBackend {
    FakeBackend::new(FakeConfig {
        sample_rate: FS,
        block_frames: BLOCK,
        inputs: 4,
        outputs: 2,
        drive: FakeDrive::Manual,
        seed: 17,
        paths: vec![
            FakePath::loopback(0, 0, LOOP_DELAY),
            FakePath::acoustic(0, 1, LOOP_DELAY + ACOUSTIC_DELAY, vec![ACOUSTIC_GAIN], 1e-6),
            // Input 3 hears only noise: the run's output does not reach it.
            FakePath::acoustic(1, 2, LOOP_DELAY, vec![ACOUSTIC_GAIN], 1e-4),
            // Input 4 hears the run's output 20 dB down in noise at −60 dBFS: a low step's
            // sine is buried in it, a loud one's is not.
            FakePath::acoustic(0, 3, LOOP_DELAY, vec![0.1], 1e-3),
        ],
        ..FakeConfig::default()
    })
    .unwrap()
}

fn config() -> LevelStepsConfig {
    LevelStepsConfig {
        reference_input: 0,
        measurement_inputs: vec![1],
        outputs: vec![0],
        frequencies: vec![Hz(1000.0), Hz(3000.0)],
        levels: vec![Dbfs(-30.0), Dbfs(-20.0)],
        dwell: Seconds(0.5),
    }
}

fn create(c: &mut Client, config: LevelStepsConfig) -> MeasId {
    let m = c.measurement(Command::MeasCreate {
        config: MeasConfig {
            scope: ac2_proto::model::MeasScope::Session,
            name: "Line amp".into(),
            kind: MeasKind::LevelSteps { config },
            stimulus: None,
        },
    });
    assert!(
        !m.running,
        "a level-steps measurement waits for level_steps.run"
    );
    m.id
}

fn start(c: &mut Client, token: LeaseToken, meas: MeasId) -> Result<LevelStepsRun, ErrorCode> {
    c.call(Command::LevelStepsRun(ac2_proto::LevelStepsRunArgs {
        lease_token: token,
        meas,
        name: None,
    }))
    .map(|r| match r {
        ac2_proto::ReplyBody::LevelSteps(r) => r,
        other => panic!("not a level-steps run: {other:?}"),
    })
    .map_err(|e| e.code)
}

/// Runs device time in 0.1 s steps, refreshing the lease, until `done` holds of a run event.
fn run_until(
    d: &mut FakeDriver,
    c: &mut Client,
    sub: &Sub,
    ka: &Sub,
    token: LeaseToken,
    done: impl Fn(&LevelStepsRun) -> bool,
) -> LevelStepsRun {
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        assert!(
            Instant::now() < deadline,
            "the level-steps run never got there"
        );
        run(d, 0.1);
        // Stepped faster than real time: wait for the daemon to take the audio in, or a slow
        // host overflows the capture queue and the run reports a dropout the test caused.
        handed_on(ka, end_sample(d));
        let _ = c.call(Command::GenRefresh { lease_token: token });
        while let Some(ac2_proto::DataMessage::Event(e)) = sub.next(Duration::from_millis(5)) {
            if let Change::LevelSteps(r) = e.change
                && done(&r)
            {
                return r;
            }
        }
    }
}

struct Rig {
    _h: ac2d::Handle,
    c: Client,
    sub: Sub,
    ka: Sub,
    d: FakeDriver,
    token: LeaseToken,
}

fn open(name: &str) -> Rig {
    open_capturing(name, stream(true).input_channels)
}

/// A rig whose stream captures `inputs`.
fn open_capturing(name: &str, inputs: Vec<u16>) -> Rig {
    init_log();
    let backend = rig();
    let h = Daemon::start(common::config(backend.clone(), inproc(name))).unwrap();
    let (mut c, sub) = connect(&h, &[b"evt"]);
    let ka = Sub::connect(h.context(), h.data_endpoint(), &[b"ka"]);
    c.ok(Command::Hello {
        client: "level steps test".into(),
    });
    c.ok(Command::StreamOpen {
        config: ac2_proto::model::StreamConfig {
            input_channels: inputs,
            ..stream(true)
        },
    });
    let d = driver(&backend);
    let token = c.acquire();
    Rig {
        _h: h,
        c,
        sub,
        ka,
        d,
        token,
    }
}

#[test]
fn slow_a_run_stores_one_trace_of_every_step_with_the_paths_gain() {
    let mut r = open("level-steps");
    let meas = create(&mut r.c, config());
    // Unarmed, it is refused.
    assert_eq!(
        start(&mut r.c, r.token, meas).unwrap_err(),
        ErrorCode::Refused
    );
    r.c.arm_meas(r.token, meas);
    let run = start(&mut r.c, r.token, meas).unwrap();
    assert_eq!(run.status, LevelStepsStatus::Playing { step: 0, steps: 4 });
    assert_eq!(run.name, "Run 1");
    let end = run_until(&mut r.d, &mut r.c, &r.sub, &r.ka, r.token, |x| !x.active());
    let LevelStepsStatus::Done { trace } = end.status else {
        panic!("the run failed: {:?}", end.status);
    };
    let st = r.c.state();
    assert!(!st.generator.firing(), "one shot");

    let data = r.c.trace_data(Command::TraceGet {
        trace,
        peaks: Vec::new(),
    });
    assert_eq!(data.meta.kind, TraceKind::LevelSteps);
    assert_eq!(data.meta.edit.owner, TraceOwner::Meas { meas });
    assert!(matches!(
        &data.meta.source,
        TraceSource::LevelSteps { meas: m, number: 1, .. } if *m == meas
    ));
    let t = data.level_steps.expect("level-steps data");
    assert!(!t.incomplete());
    assert_eq!(t.info.planned, 4);
    let levels: Vec<f64> = t.info.steps.iter().map(|s| s.level.0).collect();
    assert_eq!(
        levels,
        [-30.0, -20.0, -30.0, -20.0],
        "levels within a frequency"
    );
    assert_eq!(t.inputs.len(), 1);
    let input = &t.inputs[0];
    assert_eq!(input.input, 1);
    assert!(!input.remote);
    assert_eq!(input.rows.len(), 4);
    // The loopback carries the sine as played: the reference reads each level; the acoustic
    // path's gain is 20·log10(gain) at every level and frequency (a linear path).
    let gain = 20.0 * f64::from(ACOUSTIC_GAIN).log10();
    for (s, row) in t.info.steps.iter().zip(&input.rows) {
        assert!((row.reference.0 - s.level.0).abs() < 0.1, "{s:?} {row:?}");
        assert!((row.gain.0 - gain).abs() < 0.1, "{s:?} {row:?}");
        assert!(!row.clipped, "{row:?}");
        // A pure sine with noise 1e-6: any THD read is far down.
        match row.thd {
            StepLevel::Db { value } | StepLevel::BelowFloor { bound: value } => {
                assert!(value.0 < -60.0, "{row:?}");
            }
            StepLevel::CantTell => {}
        }
    }
}

/// Every level is admitted at once: one above the maximum (−10 dBFS) refuses the whole list
/// when armed and when run, and nothing plays.
#[test]
fn a_list_with_one_level_above_the_maximum_is_refused_whole() {
    let mut r = open("level-steps-ceiling");
    let meas = create(
        &mut r.c,
        LevelStepsConfig {
            levels: vec![Dbfs(-30.0), Dbfs(-6.0), Dbfs(-20.0)],
            ..config()
        },
    );
    let e = r.c.call(arm_meas_cmd(r.token, meas)).unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{}", e.msg);
    assert!(e.msg.contains("-6.0 dBFS"), "{}", e.msg);
    assert_eq!(
        start(&mut r.c, r.token, meas).unwrap_err(),
        ErrorCode::Refused
    );
    assert!(r.c.state().level_steps.is_none());
    assert!(!r.c.state().generator.firing());
}

#[test]
fn slow_a_run_stopped_part_way_keeps_its_finished_steps() {
    let mut r = open("level-steps-stop");
    let meas = create(&mut r.c, config());
    r.c.arm_meas(r.token, meas);
    start(&mut r.c, r.token, meas).unwrap();
    // Two steps read, the third playing.
    run_until(&mut r.d, &mut r.c, &r.sub, &r.ka, r.token, |x| {
        x.status == LevelStepsStatus::Playing { step: 2, steps: 4 }
    });
    r.c.ok(Command::GenStop {
        which: GenWhich::All,
    });
    let st = r.c.state();
    let end = st.level_steps.expect("the run");
    let LevelStepsStatus::Failed {
        reason: LevelStepsFailure::Stopped,
        trace: Some(trace),
        ..
    } = end.status
    else {
        panic!("not a stopped run with a trace: {:?}", end.status);
    };
    let t =
        r.c.trace_data(Command::TraceGet {
            trace,
            peaks: Vec::new(),
        })
        .level_steps
        .expect("level-steps data");
    assert!(t.incomplete());
    assert_eq!(t.info.planned, 4);
    assert_eq!(t.info.steps.len(), 2);
    assert_eq!(t.inputs[0].rows.len(), 2);

    // The next run counts on, whatever the first is called now.
    let mut edit = t_meta(&mut r.c, trace).edit;
    assert_eq!(edit.name, "Run 1");
    edit.name = "Before the repair".into();
    r.c.ok(Command::TraceUpdate { trace, edit });
    r.c.arm_meas(r.token, meas);
    assert_eq!(start(&mut r.c, r.token, meas).unwrap().name, "Run 2");
}

fn t_meta(c: &mut Client, trace: ac2_proto::units::TraceId) -> ac2_proto::model::TraceMeta {
    let traces = c.state().traces;
    traces.into_iter().find(|t| t.id == trace).expect("stored")
}

/// The measured input hears only noise: once every step has played with no sine on it, the
/// run ends not measured and stores no trace.
#[test]
fn slow_a_run_whose_input_carries_no_sine_ends_not_measured() {
    let mut r = open_capturing("level-steps-no-stimulus", vec![0, 1, 2]);
    let meas = create(
        &mut r.c,
        LevelStepsConfig {
            measurement_inputs: vec![2],
            ..config()
        },
    );
    r.c.arm_meas(r.token, meas);
    start(&mut r.c, r.token, meas).unwrap();
    let end = run_until(&mut r.d, &mut r.c, &r.sub, &r.ka, r.token, |x| !x.active());
    let LevelStepsStatus::Failed {
        reason: LevelStepsFailure::NoStimulus,
        msg,
        trace: None,
    } = end.status
    else {
        panic!("not a run ended not measured: {:?}", end.status);
    };
    // The sine played is the one on the analysis bin nearest 1000 Hz.
    assert_eq!(
        msg,
        "in Input 3 carries no 996.09 Hz / 3000 Hz sine at any of 4 steps; the stimulus does \
         not reach the measured input; not measured"
    );
    let st = r.c.state();
    assert!(!st.generator.firing());
    assert!(st.traces.is_empty(), "{:?}", st.traces);
}

/// The measured input's noise buries the low step's sine but not the loud one's: the run
/// measures, the low step reading no sine and the loud one the path's gain.
#[test]
fn slow_a_low_step_under_the_noise_beside_a_loud_one_measures() {
    let mut r = open_capturing("level-steps-buried", vec![0, 1, 3]);
    let meas = create(
        &mut r.c,
        LevelStepsConfig {
            measurement_inputs: vec![3],
            frequencies: vec![Hz(1000.0)],
            levels: vec![Dbfs(-90.0), Dbfs(-20.0)],
            ..config()
        },
    );
    r.c.arm_meas(r.token, meas);
    start(&mut r.c, r.token, meas).unwrap();
    let end = run_until(&mut r.d, &mut r.c, &r.sub, &r.ka, r.token, |x| !x.active());
    let LevelStepsStatus::Done { trace } = end.status else {
        panic!("the run did not measure: {:?}", end.status);
    };
    let t =
        r.c.trace_data(Command::TraceGet {
            trace,
            peaks: Vec::new(),
        })
        .level_steps
        .expect("level-steps data");
    let rows = &t.inputs[0].rows;
    assert_eq!(rows.len(), 2);
    assert!(
        !ac2_scene::distortion::level_steps::sine_read(&rows[0]),
        "{:?}",
        rows[0]
    );
    assert!((rows[1].gain.0 + 20.0).abs() < 0.5, "{:?}", rows[1]);
}

/// At a new frequency the run's generator names the new sine, so a spectrum reading the
/// run's output locks its harmonics to it and not to the run's first.
#[test]
fn slow_a_new_frequency_is_the_sine_the_generator_names() {
    let mut r = open("level-steps-carrier");
    let meas = create(&mut r.c, config());
    r.c.arm_meas(r.token, meas);
    start(&mut r.c, r.token, meas).unwrap();
    let played = |c: &mut Client| {
        c.state()
            .generator
            .gen_of(GenKey::Meas { meas })
            .and_then(|g| g.played)
            .map(|p| p.freq.0)
            .unwrap()
    };
    // Named as played: a spectrum's bin lock may move it onto a bin, never an octave off.
    let near = |f: f64, hz: f64| (f / hz).log2().abs() < 0.01;
    let f = played(&mut r.c);
    assert!(near(f, 1000.0), "{f}");
    // The first step at 3 kHz.
    run_until(&mut r.d, &mut r.c, &r.sub, &r.ka, r.token, |x| {
        x.status == LevelStepsStatus::Playing { step: 2, steps: 4 }
    });
    let f = played(&mut r.c);
    assert!(near(f, 3000.0), "{f}");
}

/// A session load deletes every trace: a run it ends stores none, so the run names no
/// trace that is gone.
#[test]
fn slow_a_load_during_a_run_leaves_no_trace_named_that_is_gone() {
    let mut r = open("level-steps-load");
    let meas = create(&mut r.c, config());
    r.c.arm_meas(r.token, meas);
    start(&mut r.c, r.token, meas).unwrap();
    // One step read, the second playing.
    run_until(&mut r.d, &mut r.c, &r.sub, &r.ka, r.token, |x| {
        x.status == LevelStepsStatus::Playing { step: 1, steps: 4 }
    });
    r.c.ok(Command::FileNew { discard: true });
    let st = r.c.state();
    assert!(st.traces.is_empty(), "{:?}", st.traces);
    if let Some(run) = st.level_steps {
        assert!(
            matches!(run.status, LevelStepsStatus::Failed { trace: None, .. }),
            "{:?}",
            run.status
        );
    }
}

/// A level step is a new stimulus to a transfer the run feeds: its averages start over,
/// as at the live generator's level change.
#[test]
fn slow_a_level_step_restarts_a_fed_transfers_averages() {
    let mut r = open("level-steps-transfer");
    let mut tfm = transfer("tf");
    if let MeasKind::Transfer { config } = &mut tfm.kind {
        config.depth = DepthPolicy::FastLf {
            max_settle_s: Seconds(0.5),
        };
    }
    r.c.ok(Command::MeasCreate { config: tfm });
    r.c.ok(Command::MeasStart { meas: MeasId(1) });
    let frames = Sub::connect(r._h.context(), r._h.data_endpoint(), &[b"d/1/tf"]);
    let meas = create(
        &mut r.c,
        LevelStepsConfig {
            frequencies: vec![Hz(1000.0)],
            dwell: Seconds(2.0),
            ..config()
        },
    );
    r.c.arm_meas(r.token, meas);
    start(&mut r.c, r.token, meas).unwrap();
    let deadline = Instant::now() + Duration::from_secs(120);
    let (mut step, mut filled_before, mut after) = (0, 0.0_f32, Vec::new());
    'run: loop {
        assert!(Instant::now() < deadline, "the run never ended");
        run(&mut r.d, 0.1);
        handed_on(&r.ka, end_sample(&r.d));
        let _ = r.c.call(Command::GenRefresh {
            lease_token: r.token,
        });
        while let Some(ac2_proto::DataMessage::Event(e)) = r.sub.next(Duration::from_millis(5)) {
            if let Change::LevelSteps(x) = e.change {
                match x.status {
                    LevelStepsStatus::Playing { step: s, .. } => step = s,
                    _ => break 'run,
                }
            }
        }
        while let Some(ac2_proto::DataMessage::Frame(f)) = frames.next(Duration::from_millis(5)) {
            if let FrameData::Tf(t) = &f.data {
                if step == 0 {
                    filled_before = filled_before.max(t.meta.filled);
                } else {
                    after.push(t.meta.filled);
                }
            }
        }
    }
    assert!(filled_before > 0.9, "{filled_before}");
    assert!(
        after.iter().any(|&f| f < 0.5),
        "never started over: {after:?}"
    );
}
