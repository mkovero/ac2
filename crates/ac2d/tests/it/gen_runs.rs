//! Sweeps and dynamics programmes as run generators beside the others, against the real
//! daemon on a rig with output 0 looped to input 0 (the loopback), output 1 to input 2 and
//! output 2 to input 3: a run plays on the outputs it lists while another measurement's
//! generator keeps playing on its own, and stopping either leaves the other.
#![allow(clippy::unwrap_used)]

use crate::common;
use crate::stimulus::{Meter, pink};

use std::time::{Duration, Instant};

use ac2_audio::fake::{FakeDrive, FakePath};
use ac2_audio::{FakeBackend, FakeConfig, FakeDriver};
use ac2_proto::event::Change;
use ac2_proto::model::{
    DynamicsConfig, DynamicsFailure, DynamicsOnset, DynamicsRun, DynamicsStatus, EssSpec, GenKey,
    GenKind, GenState, GenWhich, GeneratorSettings, LevelStepsRun, LevelStepsStatus, MeasConfig,
    MeasKind, StimSpec, SweepConfig, SweepFailure, SweepRun, SweepStatus,
};
use ac2_proto::units::{Dbfs, Hz, LeaseToken, MeasId, Rev, Seconds};
use ac2_proto::{
    Command, DataMessage, ErrorCode, ErrorDetail, GenMaxLevelArgs, ProtoError, ReplyBody,
};
use ac2d::{Daemon, DaemonConfig, Handle, Listen};
use common::*;

fn backend() -> FakeBackend {
    FakeBackend::new(FakeConfig {
        sample_rate: FS,
        block_frames: BLOCK,
        inputs: 4,
        outputs: 3,
        drive: FakeDrive::Manual,
        seed: 17,
        paths: vec![
            FakePath::loopback(0, 0, LOOP_DELAY),
            FakePath::loopback(1, 2, LOOP_DELAY),
            FakePath::loopback(2, 3, LOOP_DELAY),
        ],
        ..FakeConfig::default()
    })
    .unwrap()
}

#[derive(Clone, Copy)]
pub(super) struct Held {
    pub(super) token: LeaseToken,
    pub(super) id: Rev,
}

pub(super) struct Rig {
    pub(super) h: Handle,
    pub(super) d: FakeDriver,
    pub(super) a: Client,
    pub(super) b: Client,
    pub(super) evt: Sub,
    ka: Sub,
    /// Input 0: the run's loopback.
    m0: Meter,
    /// Input 3: output 2's cable, where the other measurement's pink plays.
    m3: Meter,
}

pub(super) fn start(name: &str) -> Rig {
    start_with(name, steady_config)
}

/// [`start`] of a daemon configured by `config`.
pub(super) fn start_with(name: &str, config: fn(FakeBackend, Listen) -> DaemonConfig) -> Rig {
    init_log();
    let backend = backend();
    let h = Daemon::start(config(backend.clone(), inproc(name))).unwrap();
    let (mut a, evt) = connect(&h, &[b"evt"]);
    let (b, _sub) = connect(&h, &[b"evt"]);
    let ka = Sub::connect(h.context(), h.data_endpoint(), &[b"ka"]);
    let mut config = stream(true);
    config.input_channels = vec![0, 1, 2, 3];
    config.output_channels = 3;
    a.ok(Command::StreamOpen { config });
    let mut meter = |input: u16| {
        let m = a.measurement(Command::MeasCreate {
            config: spl(&format!("in {input}"), input),
        });
        a.ok(Command::MeasStart { meas: m.id });
        Meter {
            sub: Sub::connect(
                h.context(),
                h.data_endpoint(),
                &[format!("d/{}/levels", m.id.0).as_bytes()],
            ),
            seen_end: 0,
        }
    };
    let (m0, m3) = (meter(0), meter(3));
    let d = driver(&backend);
    Rig {
        h,
        d,
        a,
        b,
        evt,
        ka,
        m0,
        m3,
    }
}

/// A run's end or a step of it: the event of its kind seen.
#[derive(Debug)]
pub(super) enum Run {
    Sweep(SweepRun),
    Dynamics(DynamicsRun),
    LevelSteps(LevelStepsRun),
}

impl Run {
    /// The run a state change is of, if it is one's.
    pub(super) fn of(change: Change) -> Option<Self> {
        match change {
            Change::Sweep(r) => Some(Run::Sweep(r)),
            Change::Dynamics(r) => Some(Run::Dynamics(r)),
            Change::LevelSteps(r) => Some(Run::LevelSteps(r)),
            _ => None,
        }
    }

    pub(super) fn active(&self) -> bool {
        match self {
            Run::Sweep(r) => r.active(),
            Run::Dynamics(r) => r.active(),
            Run::LevelSteps(r) => r.active(),
        }
    }
}

impl Rig {
    /// Device time in 0.25 s steps until a run has ended; the RMS on input 3 over each step.
    pub(super) fn until_ended(&mut self) -> (Run, Vec<f32>) {
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut rms = Vec::new();
        loop {
            assert!(Instant::now() < deadline, "the run never ended");
            let (_, r3) = self.m3.level(&mut self.d, 0.25);
            rms.push(r3);
            // Stepped faster than real time: the daemon takes the audio in before the next
            // step, or the run reports a dropout the test caused.
            handed_on(&self.ka, end_sample(&self.d));
            while let Some(DataMessage::Event(e)) = self.evt.next(Duration::from_millis(5)) {
                if let Some(r) = Run::of(e.change).filter(|r| !r.active()) {
                    return (r, rms);
                }
            }
        }
    }

    /// (peak on input 0, RMS on input 3) once a fade has passed.
    pub(super) fn now(&mut self) -> (f32, f32) {
        let _ = self.m0.level(&mut self.d, 0.1);
        let (p0, _) = self.m0.level(&mut self.d, 0.2);
        let _ = self.m3.level(&mut self.d, 0.05);
        let (_, r3) = self.m3.level(&mut self.d, 0.2);
        (p0, r3)
    }

    pub(super) fn shutdown(mut self) {
        let h = self.h;
        let stop = std::thread::spawn(move || h.shutdown());
        while !stop.is_finished() {
            self.d.run_blocks(4);
            std::thread::sleep(Duration::from_millis(1));
        }
        stop.join().unwrap();
    }
}

pub(super) fn acquire(c: &mut Client) -> Held {
    let l = c.lease(Command::GenAcquire {
        instance: ac2_proto::units::ClientInstance(1),
    });
    Held {
        token: l.lease_token,
        id: l.lease,
    }
}

fn noise(level: f64, output: u16) -> GeneratorSettings {
    GeneratorSettings {
        outputs: vec![output],
        ..pink(level)
    }
}

pub(super) fn key(meas: MeasId) -> GenKey {
    GenKey::Meas { meas }
}

/// Measurement A: a transfer playing pink at `level` on output 2, armed and fired.
pub(super) fn pink_on_2(c: &mut Client, l: Held, level: f64) -> MeasId {
    let mut config = transfer("A");
    config.stimulus = Some(StimSpec::of(&noise(level, 2)));
    let meas = c.measurement(Command::MeasCreate { config }).id;
    c.arm_meas(l.token, meas);
    fire(c, l, key(meas)).unwrap();
    meas
}

fn fire(c: &mut Client, l: Held, key: GenKey) -> Result<ReplyBody, ProtoError> {
    c.call(Command::GenFire {
        lease_token: l.token,
        r#gen: key,
        detach: None,
    })
}

pub(super) fn stop(c: &mut Client, key: GenKey) {
    c.ok(Command::GenStop {
        which: GenWhich::Gens { gens: vec![key] },
    });
}

/// A sweep at `level` on `outputs`, measured on input 2 against the loopback.
pub(super) fn sweep_config(level: f64, outputs: Vec<u16>) -> SweepConfig {
    SweepConfig {
        reference_input: 0,
        measurement_inputs: vec![2],
        crosstalk_inputs: Vec::new(),
        outputs,
        levels: vec![Dbfs(level)],
        sweep: EssSpec::with_fades(Hz(100.0), Hz(5000.0), Seconds(1.0)),
        repeats: 1,
        gate: None,
        tail: None,
        lf_harmonics: ac2_proto::model::LfHarmonics::Standard,
        resolution: ac2_proto::model::Resolution::FortyEighth,
    }
}

pub(super) fn sweep_meas(c: &mut Client, config: SweepConfig) -> MeasId {
    c.measurement(Command::MeasCreate {
        config: MeasConfig {
            scope: ac2_proto::model::MeasScope::Session,
            name: "B".into(),
            kind: MeasKind::Sweep { config },
            stimulus: None,
        },
    })
    .id
}

fn dynamics_meas(c: &mut Client) -> MeasId {
    c.measurement(Command::MeasCreate {
        config: MeasConfig {
            scope: ac2_proto::model::MeasScope::Session,
            name: "VCA".into(),
            kind: MeasKind::Dynamics {
                config: DynamicsConfig {
                    reference_input: 0,
                    measurement_inputs: vec![2],
                    outputs: vec![0, 1],
                    carrier: Hz(1000.0),
                    onset: DynamicsOnset::Zero,
                    pilot: Dbfs(-33.0),
                    bursts: vec![Dbfs(-24.0)],
                    durations: vec![Seconds(0.01), Seconds(0.1)],
                    rest_max: Seconds(2.0),
                },
            },
            stimulus: None,
        },
    })
    .id
}

pub(super) fn sweep_run(c: &mut Client, l: Held, meas: MeasId) -> Result<SweepRun, ProtoError> {
    c.call(Command::SweepRun(ac2_proto::SweepRunArgs {
        lease_token: l.token,
        meas,
        name: None,
    }))
    .map(|r| match r {
        ReplyBody::Sweep(s) => s,
        other => panic!("not a sweep: {other:?}"),
    })
}

pub(super) fn dynamics_run(
    c: &mut Client,
    l: Held,
    meas: MeasId,
) -> Result<DynamicsRun, ProtoError> {
    c.call(Command::DynamicsRun(ac2_proto::DynamicsRunArgs {
        lease_token: l.token,
        meas,
        name: None,
        rests_from: None,
    }))
    .map(|r| r.dynamics())
}

/// The sweep config of measurement `meas` changed by `f`.
fn edit_sweep(c: &mut Client, meas: MeasId, f: impl FnOnce(&mut SweepConfig)) {
    let mut config = c.meas(meas).config;
    let MeasKind::Sweep { config: s } = &mut config.kind else {
        panic!("not a sweep measurement");
    };
    f(s);
    c.update(meas, config).unwrap();
}

pub(super) fn state_of(c: &mut Client, key: GenKey) -> Option<GenState> {
    c.state()
        .generator
        .generators
        .into_iter()
        .find(|s| s.key == key)
}

pub(super) fn outputs(s: &GenState) -> Vec<u16> {
    s.outputs.iter().map(|r| r.output).collect()
}

#[track_caller]
fn near(rms: f32, level: f64) {
    assert!(
        (f64::from(rms) - level).abs() < 1.5,
        "{rms} dBFS, not {level}"
    );
}

#[track_caller]
pub(super) fn owned(e: &ProtoError, output: u16, owner: GenKey) {
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    assert_eq!(
        e.detail,
        Some(ErrorDetail::OutputOwned { output, owner }),
        "{e:?}"
    );
}

#[track_caller]
fn done(end: &Run) {
    match end {
        Run::Sweep(r) => assert!(
            matches!(r.status, SweepStatus::Done { .. }),
            "{:?}",
            r.status
        ),
        Run::Dynamics(r) => assert!(
            matches!(r.status, DynamicsStatus::Done { .. }),
            "{:?}",
            r.status
        ),
        Run::LevelSteps(r) => assert!(
            matches!(r.status, LevelStepsStatus::Done { .. }),
            "{:?}",
            r.status
        ),
    }
}

/// The RMS on input 3 through a whole run, its first steps (A's fade-in under the
/// meter's time weighting) left out.
#[track_caller]
fn steady(rms: &[f32], level: f64) {
    assert!(rms.len() > 2, "{rms:?}");
    for r in &rms[2..] {
        assert!((f64::from(*r) - level).abs() < 1.5, "{rms:?}");
    }
}

#[test]
fn a_sweep_plays_while_another_generator_keeps_playing() {
    let mut r = start("runs-beside");
    let la = acquire(&mut r.a);
    let lb = acquire(&mut r.b);
    let _a = pink_on_2(&mut r.a, la, -20.0);
    let b = sweep_meas(&mut r.b, sweep_config(-30.0, vec![0, 1]));
    r.b.arm_meas(lb.token, b);
    let started = sweep_run(&mut r.b, lb, b).unwrap();
    assert_eq!(started.outputs, vec![0, 1]);
    let g = r.a.state().generator;
    assert_eq!(g.generators.iter().filter(|s| s.firing).count(), 2, "{g:?}");
    let (end, rms) = r.until_ended();
    let Run::Sweep(end) = end else {
        panic!("not the sweep")
    };
    let SweepStatus::Done { traces } = &end.status else {
        panic!("the sweep failed: {:?}", end.status);
    };
    assert_eq!(traces.len(), 1);
    steady(&rms, -20.0);
    let (_, r3) = r.now();
    near(r3, -20.0);
    r.shutdown();
}

#[test]
fn slow_a_dynamics_run_plays_while_another_generator_keeps_playing() {
    let mut r = start("runs-dyn-beside");
    let la = acquire(&mut r.a);
    let lb = acquire(&mut r.b);
    let _a = pink_on_2(&mut r.a, la, -20.0);
    let b = dynamics_meas(&mut r.b);
    r.b.arm_meas(lb.token, b);
    dynamics_run(&mut r.b, lb, b).unwrap();
    let (end, rms) = r.until_ended();
    let Run::Dynamics(end) = end else {
        panic!("not the dynamics run")
    };
    assert!(
        matches!(end.status, DynamicsStatus::Done { .. }),
        "{:?}",
        end.status
    );
    steady(&rms, -20.0);
    r.shutdown();
}

#[test]
fn stopping_a_run_leaves_the_other_playing() {
    let mut r = start("runs-stop-run");
    let la = acquire(&mut r.a);
    let lb = acquire(&mut r.b);
    let _a = pink_on_2(&mut r.a, la, -20.0);
    let b = sweep_meas(&mut r.b, sweep_config(-30.0, vec![0, 1]));
    r.b.arm_meas(lb.token, b);
    sweep_run(&mut r.b, lb, b).unwrap();
    run(&mut r.d, 0.3);
    // Anyone may stop it: the other client stops the run alone.
    stop(&mut r.a, key(b));
    let (end, _) = r.until_ended();
    let Run::Sweep(end) = end else {
        panic!("not the sweep")
    };
    assert!(
        matches!(
            end.status,
            SweepStatus::Failed {
                reason: SweepFailure::Stopped,
                ..
            }
        ),
        "{:?}",
        end.status
    );
    assert!(state_of(&mut r.a, key(b)).is_none(), "the run is disarmed");
    let (p0, r3) = r.now();
    assert_eq!(p0, f32::NEG_INFINITY, "the run's outputs are silent");
    near(r3, -20.0);
    r.shutdown();
}

#[test]
fn stopping_the_other_leaves_the_run_playing() {
    let mut r = start("runs-stop-other");
    let la = acquire(&mut r.a);
    let lb = acquire(&mut r.b);
    let a = pink_on_2(&mut r.a, la, -20.0);
    let b = sweep_meas(&mut r.b, sweep_config(-30.0, vec![0, 1]));
    r.b.arm_meas(lb.token, b);
    let started = sweep_run(&mut r.b, lb, b).unwrap();
    run(&mut r.d, 0.2);
    stop(&mut r.b, key(a));
    // Its output faded, another generator arms and fires there while the run plays.
    run(&mut r.d, 0.1);
    r.a.arm(la.token, noise(-26.0, 2));
    fire(&mut r.a, la, GenKey::Adhoc { lease: la.id }).unwrap();
    let (end, rms) = r.until_ended();
    let Run::Sweep(end) = end else {
        panic!("not the sweep")
    };
    assert_eq!(end.id, started.id);
    assert!(
        matches!(end.status, SweepStatus::Done { .. }),
        "the recorder heard the whole run: {:?}",
        end.status
    );
    near(*rms.last().unwrap(), -26.0);
    r.shutdown();
}

#[test]
fn a_run_arm_on_an_owned_output_is_refused() {
    let mut r = start("runs-owned");
    let la = acquire(&mut r.a);
    let lb = acquire(&mut r.b);
    let a = pink_on_2(&mut r.a, la, -20.0);
    let b = sweep_meas(&mut r.b, sweep_config(-30.0, vec![0, 2]));
    let e = r.b.call(arm_meas_cmd(lb.token, b)).unwrap_err();
    owned(&e, 2, key(a));
    let dyn_meas = dynamics_meas(&mut r.b);
    let mut config = r.b.meas(dyn_meas).config;
    if let MeasKind::Dynamics { config } = &mut config.kind {
        config.outputs = vec![0, 2];
    }
    r.b.update(dyn_meas, config).unwrap();
    let e = r.b.call(arm_meas_cmd(lb.token, dyn_meas)).unwrap_err();
    owned(&e, 2, key(a));
    assert!(state_of(&mut r.a, key(b)).is_none());
    assert!(state_of(&mut r.a, key(dyn_meas)).is_none());
    r.shutdown();
}

/// A sweep measurement keeps no stimulus of its own, and the ad-hoc generator its client
/// plays (the bar's live stimulus) is another generator: the run plays its stored sweep.
#[test]
fn a_run_plays_its_stored_settings_after_a_stimulus_edit() {
    let mut r = start("runs-stored");
    let lb = acquire(&mut r.b);
    let b = sweep_meas(&mut r.b, sweep_config(-30.0, vec![0, 1]));
    r.b.arm_meas(lb.token, b);
    let mut config = r.b.meas(b).config;
    config.stimulus = Some(StimSpec::of(&noise(-12.0, 2)));
    let e = r.b.update(b, config).unwrap_err();
    assert_eq!(e.code, ErrorCode::Invalid, "{e:?}");
    r.b.arm(lb.token, noise(-26.0, 2));
    fire(&mut r.b, lb, GenKey::Adhoc { lease: lb.id }).unwrap();
    edit_sweep(&mut r.b, b, |s| s.levels = vec![Dbfs(-28.0)]);
    let started = sweep_run(&mut r.b, lb, b).unwrap();
    assert_eq!(started.outputs, vec![0, 1]);
    assert_eq!(started.levels, vec![Dbfs(-28.0)]);
    let s = state_of(&mut r.b, key(b)).unwrap();
    assert_eq!(outputs(&s), vec![0, 1]);
    assert_eq!(s.kind, GenKind::Run { level: Dbfs(-28.0) });
    let (_, rms) = r.until_ended();
    near(*rms.last().unwrap(), -26.0);
    r.shutdown();
}

#[test]
fn a_run_reclaims_when_its_settings_changed() {
    let mut r = start("runs-reclaim");
    let la = acquire(&mut r.a);
    let lb = acquire(&mut r.b);
    // Accepted: armed on 0 and 1, run on 0 and 2; output 1 is free after its fade.
    let b = sweep_meas(&mut r.b, sweep_config(-30.0, vec![0, 1]));
    r.b.arm_meas(lb.token, b);
    edit_sweep(&mut r.b, b, |s| {
        s.outputs = vec![0, 2];
        s.measurement_inputs = vec![3];
    });
    let s = state_of(&mut r.b, key(b)).unwrap();
    assert_eq!(outputs(&s), vec![0, 1], "claims move only when it fires");
    let started = sweep_run(&mut r.b, lb, b).unwrap();
    assert_eq!(started.outputs, vec![0, 2]);
    assert_eq!(outputs(&state_of(&mut r.b, key(b)).unwrap()), vec![0, 2]);
    run(&mut r.d, 0.1);
    r.a.arm(la.token, noise(-26.0, 1));
    let (end, _) = r.until_ended();
    done(&end);
    stop(&mut r.a, GenKey::Adhoc { lease: la.id });

    // Refused: the new output is another's; the run is refused, the old claim and the arm
    // kept.
    run(&mut r.d, 0.1);
    edit_sweep(&mut r.b, b, |s| {
        s.outputs = vec![0, 1];
        s.measurement_inputs = vec![2];
    });
    r.b.arm_meas(lb.token, b);
    let a = pink_on_2(&mut r.a, la, -20.0);
    edit_sweep(&mut r.b, b, |s| s.outputs = vec![0, 1, 2]);
    let e = sweep_run(&mut r.b, lb, b).unwrap_err();
    owned(&e, 2, key(a));
    let s = state_of(&mut r.b, key(b)).unwrap();
    assert!(s.armed && !s.firing, "{s:?}");
    assert_eq!(outputs(&s), vec![0, 1]);
    r.shutdown();
}

#[test]
fn a_loopback_referenced_run_without_the_loopback_output_is_refused_at_arm_and_fire() {
    let mut r = start("runs-loopback");
    let lb = acquire(&mut r.b);
    let b = sweep_meas(&mut r.b, sweep_config(-30.0, vec![1]));
    let e = r.b.call(arm_meas_cmd(lb.token, b)).unwrap_err();
    assert_eq!(
        e.detail,
        Some(ErrorDetail::ReferenceNotPlayed { output: 0 }),
        "{e:?}"
    );
    edit_sweep(&mut r.b, b, |s| s.outputs = vec![0, 1]);
    r.b.arm_meas(lb.token, b);
    edit_sweep(&mut r.b, b, |s| s.outputs = vec![1]);
    let e = sweep_run(&mut r.b, lb, b).unwrap_err();
    assert_eq!(
        e.detail,
        Some(ErrorDetail::ReferenceNotPlayed { output: 0 }),
        "{e:?}"
    );
    let s = state_of(&mut r.b, key(b)).unwrap();
    assert!(s.armed && !s.firing);
    assert_eq!(outputs(&s), vec![0, 1]);
    r.shutdown();
}

#[test]
fn gen_fire_on_a_run_generator_is_refused() {
    let mut r = start("runs-fire");
    let lb = acquire(&mut r.b);
    let b = sweep_meas(&mut r.b, sweep_config(-30.0, vec![0, 1]));
    r.b.arm_meas(lb.token, b);
    let e = fire(&mut r.b, lb, key(b)).unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    let s = state_of(&mut r.b, key(b)).unwrap();
    assert!(s.armed && !s.firing);
    r.shutdown();
}

#[test]
fn a_run_is_refused_unless_armed() {
    let mut r = start("runs-unarmed");
    let lb = acquire(&mut r.b);
    let b = sweep_meas(&mut r.b, sweep_config(-30.0, vec![0, 1]));
    let e = sweep_run(&mut r.b, lb, b).unwrap_err();
    assert_eq!(e.detail, Some(ErrorDetail::NotArmed), "{e:?}");
    let v = dynamics_meas(&mut r.b);
    let e = dynamics_run(&mut r.b, lb, v).unwrap_err();
    assert_eq!(e.detail, Some(ErrorDetail::NotArmed), "{e:?}");
    // Armed as a sweep, a dynamics measurement's run is still not armed.
    r.b.arm_meas(lb.token, b);
    let e = dynamics_run(&mut r.b, lb, v).unwrap_err();
    assert_eq!(e.detail, Some(ErrorDetail::NotArmed), "{e:?}");
    r.shutdown();
}

#[test]
fn a_second_run_is_refused_while_one_plays() {
    let mut r = start("runs-one");
    let lb = acquire(&mut r.b);
    let b = sweep_meas(&mut r.b, sweep_config(-30.0, vec![0, 1]));
    let v = dynamics_meas(&mut r.b);
    let mut config = r.b.meas(v).config;
    if let MeasKind::Dynamics { config } = &mut config.kind {
        // Its own reference, so it needs no loopback output.
        config.reference_input = 3;
        config.outputs = vec![2];
    }
    r.b.update(v, config).unwrap();
    r.b.arm_meas(lb.token, b);
    // Armed beside the run on its own output, it may not play while the run does.
    r.b.arm_meas(lb.token, v);
    sweep_run(&mut r.b, lb, b).unwrap();
    let e = dynamics_run(&mut r.b, lb, v).unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    assert!(e.msg.contains("B"), "names the run playing: {e:?}");
    let (end, _) = r.until_ended();
    done(&end);
    let s = state_of(&mut r.b, key(v)).unwrap();
    assert!(s.armed && !s.firing, "the other run stays armed: {s:?}");
    r.shutdown();
}

/// The fire's gate passes 30 ms after it is taken: the lease that fired the run is gone,
/// so the run is aborted and its generator is armed again with its claims; another
/// client's generator plays on.
#[test]
fn a_gate_trip_during_a_run_aborts_it() {
    let mut r = start("runs-trip");
    let la = acquire(&mut r.a);
    let lb = acquire(&mut r.b);
    let _a = pink_on_2(&mut r.a, la, -20.0);
    let b = sweep_meas(&mut r.b, sweep_config(-30.0, vec![0, 1]));
    r.b.arm_meas(lb.token, b);
    r.h.trip_next_fire();
    sweep_run(&mut r.b, lb, b).unwrap();
    r.d.run_blocks(1);
    std::thread::sleep(Duration::from_millis(80));
    r.d.run_blocks(1);
    let (end, _) = r.until_ended();
    let Run::Sweep(end) = end else {
        panic!("not the sweep")
    };
    assert!(
        matches!(
            end.status,
            SweepStatus::Failed {
                reason: SweepFailure::LeaseExpired,
                ..
            }
        ),
        "{:?}",
        end.status
    );
    let s = state_of(&mut r.a, key(b)).unwrap();
    assert!(s.armed && !s.firing, "{s:?}");
    assert_eq!(outputs(&s), vec![0, 1]);
    let (p0, r3) = r.now();
    assert_eq!(p0, f32::NEG_INFINITY);
    near(r3, -20.0);
    r.shutdown();
}

#[test]
fn a_gate_trip_during_a_dynamics_run_aborts_it() {
    let mut r = start("runs-dyn-trip");
    let la = acquire(&mut r.a);
    let lb = acquire(&mut r.b);
    let _a = pink_on_2(&mut r.a, la, -20.0);
    let b = dynamics_meas(&mut r.b);
    r.b.arm_meas(lb.token, b);
    r.h.trip_next_fire();
    dynamics_run(&mut r.b, lb, b).unwrap();
    r.d.run_blocks(1);
    std::thread::sleep(Duration::from_millis(80));
    r.d.run_blocks(1);
    let (end, _) = r.until_ended();
    let Run::Dynamics(end) = end else {
        panic!("not the dynamics run")
    };
    assert!(
        matches!(
            end.status,
            DynamicsStatus::Failed {
                reason: DynamicsFailure::LeaseExpired,
                ..
            }
        ),
        "{:?}",
        end.status
    );
    let s = state_of(&mut r.a, key(b)).unwrap();
    assert!(s.armed && !s.firing, "{s:?}");
    let (_, r3) = r.now();
    near(r3, -20.0);
    r.shutdown();
}

#[test]
fn a_finished_run_is_disarmed_and_its_outputs_free() {
    let mut r = start("runs-finished");
    let la = acquire(&mut r.a);
    let lb = acquire(&mut r.b);
    let b = sweep_meas(&mut r.b, sweep_config(-30.0, vec![0, 1]));
    r.b.arm_meas(lb.token, b);
    sweep_run(&mut r.b, lb, b).unwrap();
    let (end, _) = r.until_ended();
    done(&end);
    assert!(state_of(&mut r.a, key(b)).is_none(), "disarmed");
    run(&mut r.d, 0.1);
    r.a.arm(la.token, noise(-26.0, 1));
    let e = fire(&mut r.b, lb, key(b)).unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    r.shutdown();
}

#[test]
fn a_lowered_max_level_aborts_only_the_run_above_it() {
    let mut r = start("runs-max-level");
    let la = acquire(&mut r.a);
    let lb = acquire(&mut r.b);
    let a = pink_on_2(&mut r.a, la, -30.0);
    let b = sweep_meas(&mut r.b, sweep_config(-24.0, vec![0, 1]));
    r.b.arm_meas(lb.token, b);
    let started = sweep_run(&mut r.b, lb, b).unwrap();
    let max_level = |c: &mut Client, dbfs: f64| {
        c.ok(Command::GenMaxLevel(GenMaxLevelArgs {
            max_level: Dbfs(dbfs),
            confirm: None,
        }));
    };
    // Above both: nothing stops.
    max_level(&mut r.a, -22.0);
    assert!(state_of(&mut r.a, key(b)).unwrap().firing);
    // Below the run, above A: the run alone ends.
    max_level(&mut r.a, -26.0);
    let (end, _) = r.until_ended();
    let Run::Sweep(end) = end else {
        panic!("not the sweep")
    };
    assert_eq!(end.id, started.id);
    assert!(
        matches!(
            end.status,
            SweepStatus::Failed {
                reason: SweepFailure::Stopped,
                ..
            }
        ),
        "{:?}",
        end.status
    );
    assert!(state_of(&mut r.a, key(b)).is_none());
    assert!(state_of(&mut r.a, key(a)).unwrap().firing);
    let (p0, r3) = r.now();
    assert_eq!(p0, f32::NEG_INFINITY);
    near(r3, -30.0);
    r.shutdown();
}
