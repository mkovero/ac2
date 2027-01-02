//! Sweep and dynamics runs measuring a remote input, between two in-process daemons on
//! real-time fake devices: refused until the input is placed by the clock relation, then
//! read from the joined feed (this rig's own columns with it, held back as long), and failed
//! with the input named when its audio is lost during the run.
#![allow(clippy::unwrap_used)]

use std::time::{Duration, Instant};

use ac2_core::mic_curve::MicCurve;
use ac2_proto::Command;
use ac2_proto::model::{
    AverageMethod, DelayReference, DynamicsConfig, DynamicsFailure, DynamicsOnset, DynamicsRun,
    DynamicsStatus, EssSpec, LevelStepsConfig, LevelStepsStatus, LfHarmonics, LoopbackRoute,
    MeasConfig, MeasKind, MeasScope, PeerRelation, REMOTE_BASE, RemoteInput, Resolution, RigPeer,
    StreamConfig, SweepConfig, SweepFailure, SweepRun, SweepStatus, SystemClock, TraceMeta,
    TraceSource,
};
use ac2_proto::units::{Dbfs, Hz, LeaseToken, MeasId, RigId, Seconds};
use ac2_zmq::{Context, KeyPair};

use crate::common::*;
use crate::remote_inputs::{Net, client, remote, rig_with_clock_source, spectrum};
use crate::sweep_inputs::{csv_mag, import_curve};

const T: Duration = Duration::from_secs(30);
const SYNCED: SystemClock = SystemClock::Synced { maxerror_us: 100 };
const NAME: &str = "rig-b In 2";

struct Pair {
    _dir: tempfile::TempDir,
    a: ac2d::Handle,
    b: ac2d::Handle,
    ca: Client,
    cb: Client,
    b_id: RigId,
}

/// Rig A takes rig B's input 2 as remote slot 0 beside its own inputs 1 and 2, its output 1
/// looped back into input 1.
fn pair() -> Pair {
    pair_on(ac2d::SystemClockSource::Stated(SYNCED))
}

/// [`pair`], rig B's system clock read from `b_system`.
fn pair_on(b_system: ac2d::SystemClockSource) -> Pair {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let app = KeyPair::generate().unwrap();
    let a_keys = KeyPair::generate().unwrap();
    let rig = |name, keys, system| {
        rig_with_clock_source(
            dir.path(),
            name,
            &app,
            keys,
            None,
            Net::Any,
            realtime_rig(),
            system,
        )
    };
    let b = rig("rig-b", None, b_system);
    let a = rig(
        "rig-a",
        Some(&a_keys),
        ac2d::SystemClockSource::Stated(SYNCED),
    );
    let ctx = Context::new().unwrap();
    let (mut cb, b_id) = client(&ctx, &b, &app);
    let (mut ca, a_id) = client(&ctx, &a, &app);
    cb.ok(Command::StreamOpen {
        config: stream(false),
    });
    cb.ok(Command::AuthAdmitRig {
        key: a_keys.public.to_z85(),
        rig_id: a_id,
        name: "rig-a".into(),
    });
    ca.ok(Command::RigPair {
        peer: RigPeer {
            rig: b_id,
            name: "rig-b".into(),
            ctrl: net_endpoints(&b).0.as_str().to_owned(),
            key: b.server_public_key().unwrap().to_z85(),
            shared_clock: false,
        },
    });
    ca.ok(Command::StreamOpen {
        config: StreamConfig {
            input_channels: vec![0, 1, REMOTE_BASE],
            loopback: Some(LoopbackRoute {
                output: 0,
                input: 0,
            }),
            remote_inputs: vec![RemoteInput {
                slot: 0,
                rig: b_id,
                rig_name: "rig-b".into(),
                channel: 1,
            }],
            ..stream(false)
        },
    });
    Pair {
        _dir: dir,
        a,
        b,
        ca,
        cb,
        b_id,
    }
}

/// The pair stated on one clock, and the remote input placed: a run may measure it.
fn placed(p: &mut Pair) {
    p.ca.ok(Command::RigSharedClock {
        rig_id: p.b_id,
        shared: true,
    });
    let t0 = Instant::now();
    loop {
        let r = remote(&mut p.ca);
        let shared = r
            .rigs
            .first()
            .is_some_and(|r| r.clock.relation == PeerRelation::SharedClock);
        if shared && r.inputs.first().is_some_and(|i| i.anchor.is_some()) {
            return;
        }
        assert!(t0.elapsed() < T, "placed: {r:#?}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn sweep_meas(c: &mut Client, inputs: Vec<u16>) -> MeasId {
    sweep_meas_of(c, inputs, 1.0)
}

/// [`sweep_meas`], each sweep `seconds` long.
fn sweep_meas_of(c: &mut Client, inputs: Vec<u16>, seconds: f64) -> MeasId {
    sweep_meas_at(c, inputs, seconds, vec![Dbfs(-20.0)])
}

/// [`sweep_meas_of`] at `levels`.
fn sweep_meas_at(c: &mut Client, inputs: Vec<u16>, seconds: f64, levels: Vec<Dbfs>) -> MeasId {
    c.measurement(Command::MeasCreate {
        config: MeasConfig {
            scope: MeasScope::Session,
            name: "across".into(),
            kind: MeasKind::Sweep {
                config: SweepConfig {
                    reference_input: 0,
                    measurement_inputs: inputs,
                    crosstalk_inputs: Vec::new(),
                    outputs: vec![0],
                    levels,
                    sweep: EssSpec::with_fades(Hz(100.0), Hz(5000.0), Seconds(seconds)),
                    repeats: 2,
                    gate: None,
                    tail: None,
                    lf_harmonics: LfHarmonics::Standard,
                    resolution: Resolution::FortyEighth,
                },
            },
            stimulus: None,
        },
    })
    .id
}

/// Rig B's clock `clock` synced, and the remote input placed so that it averages.
fn held(p: &mut Pair, clock: &ac2d::SettableClock) {
    clock.set(SYNCED);
    let t0 = Instant::now();
    while !remote(&mut p.ca).inputs.first().is_some_and(|i| i.averages) {
        assert!(
            t0.elapsed() < Duration::from_secs(180),
            "{:#?}",
            remote(&mut p.ca)
        );
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn dynamics_meas(c: &mut Client, inputs: Vec<u16>) -> MeasId {
    dynamics_meas_at(c, inputs, vec![Dbfs(-20.0)])
}

/// [`dynamics_meas`] with `bursts`.
fn dynamics_meas_at(c: &mut Client, inputs: Vec<u16>, bursts: Vec<Dbfs>) -> MeasId {
    c.measurement(Command::MeasCreate {
        config: MeasConfig {
            scope: MeasScope::Session,
            name: "VCA across".into(),
            kind: MeasKind::Dynamics {
                config: DynamicsConfig {
                    reference_input: 0,
                    measurement_inputs: inputs,
                    outputs: vec![0],
                    carrier: Hz(1000.0),
                    onset: DynamicsOnset::Zero,
                    pilot: Dbfs(-33.0),
                    bursts,
                    durations: vec![Seconds(0.01), Seconds(0.1)],
                    rest_max: Seconds(4.0),
                },
            },
            stimulus: None,
        },
    })
    .id
}

fn sweep_run(c: &mut Client, token: LeaseToken, meas: MeasId) -> Result<SweepRun, String> {
    c.arm_meas(token, meas);
    c.call(Command::SweepRun(ac2_proto::SweepRunArgs {
        lease_token: token,
        meas,
        name: None,
    }))
    .map(|r| r.sweep())
    .map_err(|e| e.msg)
}

fn dynamics_run(c: &mut Client, token: LeaseToken, meas: MeasId) -> Result<DynamicsRun, String> {
    c.arm_meas(token, meas);
    c.call(Command::DynamicsRun(ac2_proto::DynamicsRunArgs {
        lease_token: token,
        meas,
        name: None,
        rests_from: None,
    }))
    .map(|r| r.dynamics())
    .map_err(|e| e.msg)
}

/// Refreshes the lease until `ended` reads the run's end from the state, once `during` ran.
fn until_ended<R>(
    c: &mut Client,
    token: LeaseToken,
    mut during: impl FnMut(),
    mut ended: impl FnMut(&ac2_proto::model::State) -> Option<R>,
) -> R {
    let t0 = Instant::now();
    loop {
        let _ = c.call(Command::GenRefresh { lease_token: token });
        during();
        if let Some(r) = ended(&c.state()) {
            return r;
        }
        assert!(
            t0.elapsed() < Duration::from_secs(90),
            "the run never ended"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn sweep_end(s: &ac2_proto::model::State) -> Option<SweepStatus> {
    s.sweep
        .as_ref()
        .map(|r| r.status.clone())
        .filter(|st| matches!(st, SweepStatus::Done { .. } | SweepStatus::Failed { .. }))
}

fn dynamics_end(s: &ac2_proto::model::State) -> Option<DynamicsStatus> {
    s.dynamics
        .as_ref()
        .filter(|r| !r.active())
        .map(|r| r.status.clone())
}

/// Refused until the remote input is placed by the clock; then a sweep reads it from the
/// joined feed, where this rig's own input, held back as long, still shows the acoustic
/// path's delay: the recording holds the whole train, aligned. The remote input's trace is
/// its own. A run on this rig's inputs alone is untouched by the remote input.
#[test]
fn slow_a_sweep_measures_a_remote_input_placed_by_the_clock() {
    let mut p = pair();
    let token = p.ca.acquire();
    let meas = sweep_meas(&mut p.ca, vec![1, REMOTE_BASE]);
    let e = sweep_run(&mut p.ca, token, meas).unwrap_err();
    assert_eq!(
        e,
        format!("remote input {NAME} is not placed by the clock yet")
    );
    placed(&mut p);
    // The lease lapsed while the clock was placed.
    let token = p.ca.acquire();

    // A loaded host can hold the other rig's audio back past its slot; the run then rightly
    // fails as lost audio, and playing it again is what its message says.
    let mut tries = 0;
    let st = loop {
        let run = sweep_run(&mut p.ca, token, meas).unwrap();
        assert_eq!(run.measurement_inputs, vec![1, REMOTE_BASE]);
        let st = until_ended(&mut p.ca, token, || {}, sweep_end);
        tries += 1;
        let lost = matches!(
            st,
            SweepStatus::Failed {
                reason: SweepFailure::Dropout,
                ..
            }
        );
        if !lost || tries == 5 {
            break st;
        }
    };
    let SweepStatus::Done { traces } = st else {
        panic!("{st:?}");
    };
    assert_eq!(traces.len(), 2);
    let local = p.ca.trace_data(Command::TraceGet {
        trace: traces[0],
        peaks: Vec::new(),
    });
    let want = f64::from(ACOUSTIC_DELAY) / f64::from(FS);
    assert!(
        (local.meta.delay.0 - want).abs() < 1.5 / f64::from(FS),
        "{} s",
        local.meta.delay.0
    );
    let theirs = p.ca.trace_data(Command::TraceGet {
        trace: traces[1],
        peaks: Vec::new(),
    });
    assert!(theirs.sweep.is_some(), "{:?}", theirs.meta);
    // Named as every client names the input, never by its stream channel.
    assert!(
        theirs.meta.edit.name.ends_with(" · rig-b in 2"),
        "{}",
        theirs.meta.edit.name
    );

    let local_only = sweep_meas(&mut p.ca, vec![1]);
    sweep_run(&mut p.ca, token, local_only).unwrap();
    let st = until_ended(&mut p.ca, token, || {}, sweep_end);
    assert!(matches!(st, SweepStatus::Done { .. }), "{st:?}");
    p.a.shutdown();
    p.b.shutdown();
}

/// A sweep through a remote mic puts the curve its own rig applies on the trace, normalised
/// where that rig's calibration is (1 kHz without one), and names the mic, as a capture of
/// a live measurement on it does. This rig's library needs neither mic nor curve.
#[test]
fn slow_a_remote_mics_curve_is_its_rigs_on_a_sweep_and_on_a_capture() {
    const MIC: &str = "M30";
    let curve = MicCurve::from_points(&[(20.0, 0.0), (1000.0, 1.0), (4000.0, 6.0), (24e3, 6.0)])
        .unwrap()
        .normalised(1000.0);
    let mut p = pair();
    import_curve(&mut p.cb, MIC, 1, "* m\n20 0\n1000 1\n4000 6\n24000 6\n");
    placed(&mut p);
    let t0 = Instant::now();
    while remote(&mut p.ca).inputs[0].curve.is_none() {
        assert!(t0.elapsed() < T, "the curve never came");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(p.ca.state().mics.is_empty());

    let token = p.ca.acquire();
    // This rig's own mic hears the sweep; the fake rigs share no air, and a run no input
    // hears stores nothing.
    let meas = sweep_meas_of(&mut p.ca, vec![1, REMOTE_BASE], 0.3);
    // A loaded host can hold the other rig's audio back past its slot: play it again.
    let mut tries = 0;
    let trace = loop {
        sweep_run(&mut p.ca, token, meas).unwrap();
        tries += 1;
        match until_ended(&mut p.ca, token, || {}, sweep_end) {
            SweepStatus::Done { traces } => break traces[1],
            st => assert!(tries < 5, "{st:?}"),
        }
    };
    let t = p.ca.trace_data(Command::TraceGet {
        trace,
        peaks: Vec::new(),
    });
    assert_eq!(t.meta.mic.as_ref().map(|m| m.name.as_str()), Some(MIC));
    let mc = t.meta.mic_curve.as_ref().expect("the mic's curve applied");
    assert_eq!((mc.mic.as_str(), mc.f_norm), (MIC, Hz(1000.0)));
    let (f, raw) = csv_mag(&mut p.ca, trace);
    let mut checked = 0;
    for ((f, raw), shown) in f.iter().zip(&raw).zip(&t.mag_db) {
        let shown = f64::from(*shown);
        if raw.is_finite() && shown.is_finite() {
            let want = curve.db(*f);
            assert!((raw - shown - want).abs() < 1e-3, "{f} Hz: {raw} → {shown}");
            checked += usize::from(want.abs() > 1.0);
        }
    }
    assert!(checked > 20, "{checked}");

    // A live measurement's columns hold the curve already, and its capture says so: a
    // second one is refused.
    let live = p.ca.measurement(Command::MeasCreate {
        config: spectrum(REMOTE_BASE),
    });
    p.ca.ok(Command::MeasStart { meas: live.id });
    let t0 = Instant::now();
    let cap = loop {
        match p.ca.call(Command::TraceCapture {
            meas: live.id,
            name: "live".into(),
            slot: None,
        }) {
            Ok(r) => break r.trace(),
            Err(e) => assert!(t0.elapsed() < T, "{e:?}"),
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let mic = cap.mic.expect("the capture names its mic");
    assert_eq!(mic.name, MIC);
    assert!(mic.curve.is_some());
    p.a.shutdown();
    p.b.shutdown();
}

/// The SPL log and the recording of a remote input name the mic its own rig declares, the
/// log's also once that rig is no longer heard.
#[test]
fn slow_a_remote_mic_is_named_by_the_spl_log_and_the_recording() {
    use ac2_proto::model::{RecordRequest, SessionRef};
    const MIC: &str = "M30";
    let mut p = pair();
    import_curve(&mut p.cb, MIC, 1, "* m\n20 0\n1000 1\n24000 6\n");
    placed(&mut p);
    let t0 = Instant::now();
    while remote(&mut p.ca).inputs[0].curve.is_none() {
        assert!(t0.elapsed() < T, "the curve never came");
        std::thread::sleep(Duration::from_millis(50));
    }
    let meter = p.ca.measurement(Command::MeasCreate {
        config: spl("remote meter", REMOTE_BASE),
    });
    p.ca.ok(Command::MeasStart { meas: meter.id });
    let rec = p.ca.recording(Command::RecStart {
        request: RecordRequest {
            inputs: vec![0, REMOTE_BASE],
            name: Some("mics".into()),
            max_duration: Seconds(60.0),
            max_bytes: None,
        },
    });
    std::thread::sleep(Duration::from_millis(2500));
    p.ca.recording(Command::RecStop);
    let dir = p._dir.path();
    let s = ac2_traces::raw::read_sidecar(&dir.join("rig-a").join("recordings"), &rec.name);
    let mics: Vec<_> = s
        .unwrap()
        .audio
        .channels
        .into_iter()
        .map(|c| c.mic)
        .collect();
    assert_eq!(mics, [None, Some(MIC.to_owned())]);

    let mut logged = |name: &str| {
        p.ca.ok(Command::FileSave {
            session: SessionRef::Name { name: name.into() },
            overwrite: false,
        });
        let saved = std::fs::read_dir(dir.join("rig-a").join("sessions")).unwrap();
        let path = saved
            .map(|e| e.unwrap().path())
            .find(|p| p.file_stem().is_some_and(|s| s == name))
            .expect("the saved session");
        let l = ac2_traces::session::load(&path).unwrap().spl_logs.remove(0);
        assert!(!l.rows.is_empty(), "{name}: no second logged");
        l.info.mic
    };
    assert_eq!(logged("heard").as_deref(), Some(MIC));
    p.b.shutdown();
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(logged("lost").as_deref(), Some(MIC));
    p.a.shutdown();
}

/// The remote rig's stream closes during the sweep: its samples never arrive, and the run
/// fails naming the input, with no trace.
#[test]
fn slow_a_sweep_fails_when_the_remote_input_loses_audio() {
    let mut p = pair();
    placed(&mut p);
    let token = p.ca.acquire();
    let meas = sweep_meas(&mut p.ca, vec![REMOTE_BASE]);
    sweep_run(&mut p.ca, token, meas).unwrap();
    let mut closed = false;
    let cb = &mut p.cb;
    let st = until_ended(
        &mut p.ca,
        token,
        || {
            if !closed {
                cb.ok(Command::StreamClose);
                closed = true;
            }
        },
        sweep_end,
    );
    assert_eq!(
        st,
        SweepStatus::Failed {
            reason: SweepFailure::Dropout,
            msg: format!(
                "remote input {NAME}: audio was lost during the sweep; play the sweep again"
            ),
            traces: Vec::new(),
            missing: vec![Dbfs(-20.0)],
        }
    );
    p.a.shutdown();
    p.b.shutdown();
}

/// The clocks agree when the sweep starts, and the other rig's system clock loses its
/// reference while it plays, its audio still arriving whole: the run is stored, and marked
/// with the rig; so is every trace of it that rig's input recorded, the level stored before
/// the clocks were lost too, and none of this rig's own. One whose clocks held is not. What
/// is made of a marked trace, and a session loaded again, keep the mark.
#[test]
fn slow_a_sweep_whose_clocks_did_not_hold_is_marked() {
    let clock = ac2d::SettableClock::new(SYNCED);
    let mut p = pair_on(ac2d::SystemClockSource::Settable(clock.clone()));
    // Longer than the other rig's reading of its clock and its report of it take.
    let levels = vec![Dbfs(-26.0), Dbfs(-20.0)];
    let meas = sweep_meas_at(&mut p.ca, vec![1, REMOTE_BASE], 8.0, levels);
    let mut kept = Vec::new();
    for loses in [false, true] {
        // Audio held back past its slot on a loaded host fails a run as lost, which says
        // nothing of the clocks: played again.
        let mut tries = 0;
        let run = loop {
            held(&mut p, &clock);
            let token = p.ca.acquire();
            let before = p.ca.state().traces.len();
            let run = sweep_run(&mut p.ca, token, meas).unwrap();
            assert_eq!(run.clocks_lost, []);
            let run = until_ended(
                &mut p.ca,
                token,
                || {},
                |s| {
                    // Lost once the first level is stored.
                    if loses && s.traces.len() > before {
                        clock.set(SystemClock::Unsynced {
                            maxerror_us: 16_000_000,
                        });
                    }
                    s.sweep.clone().filter(|r| !r.active())
                },
            );
            tries += 1;
            if matches!(run.status, SweepStatus::Done { .. }) || tries == 5 {
                break run;
            }
        };
        let SweepStatus::Done { traces } = &run.status else {
            panic!("{run:?}");
        };
        let lost: Vec<_> = loses.then_some(p.b_id).into_iter().collect();
        assert_eq!(run.clocks_lost, lost);
        let st = p.ca.state();
        assert_eq!(traces.len(), 4);
        for id in traces {
            let t = st.traces.iter().find(|t| t.id == *id).unwrap();
            let TraceSource::Sweep {
                measurement_input, ..
            } = t.source
            else {
                panic!("{:?}", t.source);
            };
            let marked = loses && measurement_input == REMOTE_BASE;
            let want: &[&str] = if marked { &["rig-b"] } else { &[] };
            assert_eq!(t.clocks_lost, want, "{}", t.edit.name);
        }
        kept.extend_from_slice(traces);
    }
    // Of the lost run: a level of rig B's input averaged with one whose clocks held.
    p.ca.ok(Command::TraceAverage {
        traces: vec![kept[1], kept[5]],
        method: AverageMethod::Complex,
        reference: DelayReference::Fixed {
            delay: Seconds(0.0),
        },
        name: "made of it".into(),
    });
    let marks = |p: &mut Pair| -> Vec<_> {
        let st = p.ca.state();
        let of = |t: &TraceMeta| (t.edit.name.clone(), t.clocks_lost.clone());
        st.traces.iter().map(of).collect()
    };
    let before = marks(&mut p);
    assert_eq!(
        before.last().unwrap(),
        &("made of it".into(), vec!["rig-b".into()])
    );
    let session = ac2_proto::model::SessionRef::Name {
        name: "lost".into(),
    };
    p.ca.ok(Command::FileSave {
        session: session.clone(),
        overwrite: false,
    });
    p.ca.ok(Command::FileLoad {
        session,
        discard: true,
    });
    assert_eq!(marks(&mut p), before);
    p.a.shutdown();
    p.b.shutdown();
}

/// A dynamics run is refused until the remote input is placed, then analyses it from the
/// joined feed; the remote rig's stream closing during a run fails it naming the input.
#[test]
fn slow_a_dynamics_run_analyses_a_remote_input_and_fails_on_its_loss() {
    let mut p = pair();
    let token = p.ca.acquire();
    let meas = dynamics_meas(&mut p.ca, vec![1, REMOTE_BASE]);
    let e = dynamics_run(&mut p.ca, token, meas).unwrap_err();
    assert_eq!(
        e,
        format!("remote input {NAME} is not placed by the clock yet")
    );
    placed(&mut p);
    // The lease lapsed while the clock was placed.
    let token = p.ca.acquire();

    // The remote input hears nothing of this rig's programme (the fake rigs share no air):
    // it reads no signal beside the local input's result, and does not fail the run.
    // A loaded host can hold the other rig's audio back past its slot; that run rightly
    // fails as lost audio and is run again.
    let mut tries = 0;
    let st = loop {
        let run = dynamics_run(&mut p.ca, token, meas).unwrap();
        assert_eq!(run.measurement_inputs, vec![1, REMOTE_BASE]);
        let st = until_ended(&mut p.ca, token, || {}, dynamics_end);
        tries += 1;
        let lost = matches!(
            st,
            DynamicsStatus::Failed {
                reason: DynamicsFailure::Dropout,
                ..
            }
        );
        if !lost || tries == 5 {
            break st;
        }
    };
    let DynamicsStatus::Done { trace } = st else {
        panic!("{st:?}");
    };
    let data =
        p.ca.trace_data(Command::TraceGet {
            trace,
            peaks: Vec::new(),
        })
        .dynamics;
    let inputs = data.expect("dynamics data").inputs;
    assert_eq!((inputs[0].input, inputs[1].input), (1, REMOTE_BASE));
    assert!(inputs[0].g0.is_some());
    assert_eq!((inputs[1].g0, inputs[1].delay), (None, None));
    for r in &inputs[1].rows {
        assert_eq!((r.gr_end, r.drift), (None, None), "{r:?}");
    }

    dynamics_run(&mut p.ca, token, meas).unwrap();
    let mut closed = false;
    let cb = &mut p.cb;
    let st = until_ended(
        &mut p.ca,
        token,
        || {
            if !closed {
                cb.ok(Command::StreamClose);
                closed = true;
            }
        },
        dynamics_end,
    );
    assert_eq!(
        st,
        DynamicsStatus::Failed {
            reason: DynamicsFailure::Dropout,
            msg: format!("remote input {NAME}: audio was lost while recording; run it again"),
        }
    );
    p.a.shutdown();
    p.b.shutdown();
}

/// The trace of a dynamics and of a level-steps run on the other rig's input names that rig
/// when its clock loses its sync while the run plays, and not when it holds.
#[test]
fn slow_a_dynamics_and_a_level_steps_run_keep_that_their_clocks_did_not_hold() {
    let clock = ac2d::SettableClock::new(SYNCED);
    let mut p = pair_on(ac2d::SystemClockSource::Settable(clock.clone()));
    // Both last longer than the other rig's reading of its clock and its report of it take.
    let levels: Vec<Dbfs> = (0..8).map(|k| Dbfs(-30.0 + 2.0 * f64::from(k))).collect();
    let dynamics = dynamics_meas_at(&mut p.ca, vec![1, REMOTE_BASE], levels.clone());
    let config = LevelStepsConfig {
        reference_input: 0,
        measurement_inputs: vec![1, REMOTE_BASE],
        outputs: vec![0],
        frequencies: vec![Hz(1000.0)],
        levels,
        dwell: Seconds(2.0),
    };
    let steps = p.ca.measurement(Command::MeasCreate {
        config: MeasConfig {
            scope: MeasScope::Session,
            name: "Steps across".into(),
            kind: MeasKind::LevelSteps { config },
            stimulus: None,
        },
    });
    let steps = steps.id;
    for (meas, loses) in [
        (dynamics, false),
        (steps, false),
        (dynamics, true),
        (steps, true),
    ] {
        // Audio held back past its slot on a loaded host fails a run as lost: played again.
        let mut tries = 0;
        let (trace, lost) = loop {
            held(&mut p, &clock);
            let token = p.ca.acquire();
            if meas == dynamics {
                dynamics_run(&mut p.ca, token, meas).unwrap();
            } else {
                p.ca.arm_meas(token, meas);
                p.ca.ok(Command::LevelStepsRun(ac2_proto::LevelStepsRunArgs {
                    lease_token: token,
                    meas,
                    name: None,
                }));
            }
            if loses {
                clock.set(SystemClock::Unsynced {
                    maxerror_us: 16_000_000,
                });
            }
            let ended = until_ended(
                &mut p.ca,
                token,
                || {},
                |s| {
                    if meas == dynamics {
                        let r = s.dynamics.as_ref().filter(|r| !r.active())?;
                        let trace = match &r.status {
                            DynamicsStatus::Done { trace } => Some(*trace),
                            _ => None,
                        };
                        Some((trace, r.clocks_lost.clone()))
                    } else {
                        let r = s.level_steps.as_ref().filter(|r| !r.active())?;
                        let trace = match &r.status {
                            LevelStepsStatus::Done { trace } => Some(*trace),
                            _ => None,
                        };
                        Some((trace, r.clocks_lost.clone()))
                    }
                },
            );
            tries += 1;
            if let (Some(trace), lost) = ended {
                break (trace, lost);
            }
            assert!(tries < 5, "never stored: {ended:?}");
        };
        let st = p.ca.state();
        let t = st.traces.iter().find(|t| t.id == trace).unwrap();
        let want: Vec<String> = loses.then(|| "rig-b".into()).into_iter().collect();
        assert_eq!(t.clocks_lost, want, "{}", t.edit.name);
        let run: Vec<RigId> = loses.then_some(p.b_id).into_iter().collect();
        assert_eq!(lost, run, "{}", t.edit.name);
    }
    p.a.shutdown();
    p.b.shutdown();
}
