//! `gen.arm` of an ad-hoc spec or of a measurement's generator, `gen.fire` by key, and a
//! measurement's stimulus edited while its generator plays, against the real daemon.
#![allow(clippy::unwrap_used)]

use super::max_level::max_level_cmd;
use crate::common;
use crate::stimulus::{Meter, pink};

use ac2_audio::{FakeBackend, FakeDriver};
use ac2_proto::model::{
    ArmWhat, BandLimit, FilterOrder, GenAction, GenKey, GenKind, MeasConfig, MeasKind, NoiseColour,
    Route, StimSignal, StimSpec,
};
use ac2_proto::units::{Db, Dbfs, Hz, LeaseToken, MeasId};
use ac2_proto::{Command, ErrorCode, ErrorDetail, GenArmArgs, ProtoError};
use ac2d::{Daemon, Handle};
use common::*;

/// A daemon on the manual rig, its stream open with output 1 looped back to input 1, an
/// SPL meter (measurement 1) on that input, and the lease held.
fn start(name: &str) -> (Handle, FakeBackend, Client, Meter, LeaseToken) {
    init_log();
    let backend = manual_rig();
    let h = Daemon::start(steady_config(backend.clone(), inproc(name))).unwrap();
    let (mut c, _sub) = connect(&h, &[b"evt"]);
    c.ok(Command::StreamOpen {
        config: stream(true),
    });
    c.ok(Command::MeasCreate {
        config: spl("loopback meter", 0),
    });
    c.ok(Command::MeasStart { meas: MeasId(1) });
    let m = Meter {
        sub: Sub::connect(h.context(), h.data_endpoint(), &[b"d/1/levels"]),
        seen_end: 0,
    };
    let token = c.acquire();
    (h, backend, c, m, token)
}

/// Pink high-passed at 50 Hz (steady over a short meter span) as a measurement stores it.
fn stim(level: f64, outputs: Vec<u16>) -> StimSpec {
    coloured(NoiseColour::Pink, level, outputs)
}

fn coloured(colour: NoiseColour, level: f64, outputs: Vec<u16>) -> StimSpec {
    StimSpec {
        signal: StimSignal::Noise {
            colour,
            band: Some(BandLimit {
                highpass: Some(Hz(50.0)),
                lowpass: None,
                order: FilterOrder::Second,
            }),
            level: Dbfs(level),
        },
        routes: outputs.into_iter().map(Route::unity).collect(),
    }
}

/// A transfer measurement keeping `s` as its stimulus.
fn with_stim(c: &mut Client, name: &str, s: StimSpec) -> MeasId {
    let mut config = transfer(name);
    config.stimulus = Some(s);
    c.measurement(Command::MeasCreate { config }).id
}

fn edit(c: &mut Client, meas: MeasId, s: Option<StimSpec>) -> Result<(), ProtoError> {
    let config = MeasConfig {
        stimulus: s,
        ..c.meas(meas).config
    };
    c.update(meas, config).map(|_| ())
}

fn fire(c: &mut Client, token: LeaseToken, key: GenKey) -> Result<(), ProtoError> {
    c.call(Command::GenFire {
        lease_token: token,
        r#gen: key,
        detach: None,
    })
    .map(|_| ())
}

#[track_caller]
fn near(rms: f32, level: f32, what: &str) {
    assert!((rms - level).abs() < 1.5, "{what}: {rms} dBFS, not {level}");
}

#[track_caller]
fn silent(m: &mut Meter, d: &mut FakeDriver, what: &str) {
    let _ = m.level(d, 0.1);
    let (peak, _) = m.level(d, 0.2);
    assert!(peak == f32::NEG_INFINITY, "{what}: peak {peak}");
}

#[track_caller]
fn refused(r: Result<(), ProtoError>, code: ErrorCode, says: &str) -> ProtoError {
    let e = r.expect_err("refused");
    assert_eq!(e.code, code, "{e:?}");
    assert!(e.msg.contains(says), "{e:?}");
    e
}

/// An ad-hoc spec and a measurement's stimulus are each armed by what they are and fired
/// by their key; a key not armed is refused as not armed.
#[test]
fn arm_by_spec_or_measurement_and_fire_by_key() {
    let (h, backend, mut c, mut m, token) = start("arm-what");
    let mut d = driver(&backend);
    let lease = c.lease_now();

    let g = c.arm(token, pink(-20.0));
    let s = g.generators.first().expect("armed");
    assert_eq!(s.key, GenKey::Adhoc { lease });
    assert!(matches!(&s.kind, GenKind::Live { spec: Some(_) }), "{s:?}");
    assert!(s.armed && !s.firing);
    fire(&mut c, token, s.key).unwrap();
    let _fade_in = m.level(&mut d, 0.35);
    near(m.level(&mut d, 0.3).1, -20.0, "the ad-hoc pink");

    // Stopped, the ad-hoc generator gives its output back once faded out.
    c.ok(Command::GenStop {
        which: ac2_proto::model::GenWhich::Gens {
            gens: vec![GenKey::Adhoc { lease }],
        },
    });
    // Free once the fade has played.
    run(&mut d, 0.05);
    let meas = with_stim(&mut c, "main", stim(-26.0, vec![0]));
    let g = c.arm_meas(token, meas);
    let s = g.generators.first().expect("armed");
    assert_eq!(s.key, GenKey::Meas { meas });
    // The measurement states what it plays; the generator only that it plays it.
    assert!(matches!(&s.kind, GenKind::Live { spec: None }), "{s:?}");
    assert_eq!(s.outputs, vec![Route::unity(0)]);
    assert!(s.armed && !s.firing, "{s:?}");
    silent(&mut m, &mut d, "armed, silent");
    let e = refused(
        fire(&mut c, token, GenKey::Adhoc { lease }),
        ErrorCode::Refused,
        "",
    );
    assert_eq!(e.detail, Some(ErrorDetail::NotArmed));
    fire(&mut c, token, GenKey::Meas { meas }).unwrap();
    let _fade_in = m.level(&mut d, 0.35);
    near(m.level(&mut d, 0.3).1, -26.0, "the measurement's pink");
    shutdown_driving(h, Some(d));
}

/// The measurement's stimulus edited while its generator fires: a level ramps in place, a
/// signal change restarts, an output change moves it, a level over the maximum is refused
/// whole and leaves both as they were, and removing the stimulus stops it.
#[test]
fn a_firing_measurement_plays_its_stimulus_as_edited() {
    let (h, backend, mut c, mut m, token) = start("arm-meas-edit");
    let mut d = driver(&backend);
    let meas = with_stim(&mut c, "main", stim(-26.0, vec![0]));
    c.arm_meas(token, meas);
    fire(&mut c, token, GenKey::Meas { meas }).unwrap();
    let _fade_in = m.level(&mut d, 0.35);
    near(m.level(&mut d, 0.3).1, -26.0, "as stored");

    edit(&mut c, meas, Some(stim(-20.0, vec![0]))).unwrap();
    let st = c.state();
    let g = st.generator.generators.first().expect("firing");
    assert!(g.firing, "a level edit keeps it firing: {g:?}");
    assert_eq!(
        st.generator.last_action.as_ref().map(|a| a.action),
        Some(GenAction::Set)
    );
    let _ramp = m.level(&mut d, 0.2);
    near(m.level(&mut d, 0.3).1, -20.0, "the edited level plays");

    let white = coloured(NoiseColour::White, -20.0, vec![0]);
    edit(&mut c, meas, Some(white)).unwrap();
    assert!(c.state().generator.firing(), "a signal edit restarts it");
    let _restart = m.level(&mut d, 0.4);
    near(m.level(&mut d, 0.3).1, -20.0, "white at the same level");

    let e = refused(
        edit(&mut c, meas, Some(stim(-3.0, vec![0]))),
        ErrorCode::Refused,
        "max level",
    );
    assert!(e.detail.is_none(), "{e:?}");
    assert_eq!(
        c.meas(meas).config.stimulus.map(|s| s.signal.level()),
        Some(Dbfs(-20.0)),
        "the measurement kept what plays"
    );

    edit(&mut c, meas, Some(stim(-20.0, vec![1]))).unwrap();
    let s = c.state().generator;
    assert_eq!(
        s.generators.first().map(|g| g.outputs.clone()),
        Some(vec![Route::unity(1)])
    );
    silent(&mut m, &mut d, "moved off the looped-back output");

    edit(&mut c, meas, None).unwrap();
    let s = c.state().generator;
    assert!(!s.armed_or_firing(), "nothing left to play: {s:?}");
    shutdown_driving(h, Some(d));
}

/// A second measurement armed on other outputs stops nothing: the first plays on; a deleted
/// measurement's generator stops with it.
#[test]
fn a_second_measurement_armed_leaves_the_first_playing() {
    let (h, backend, mut c, mut m, token) = start("arm-meas-second");
    let mut d = driver(&backend);
    let a = with_stim(&mut c, "A", stim(-26.0, vec![0]));
    let b = with_stim(&mut c, "B", stim(-20.0, vec![1]));
    c.arm_meas(token, a);
    fire(&mut c, token, GenKey::Meas { meas: a }).unwrap();
    let _fade_in = m.level(&mut d, 0.35);
    near(m.level(&mut d, 0.3).1, -26.0, "A plays");

    let g = c.arm_meas(token, b);
    assert_eq!(g.generators.len(), 2, "{g:?}");
    let s = g
        .generators
        .iter()
        .find(|s| s.key == GenKey::Meas { meas: b });
    assert!(s.is_some_and(|s| s.armed && !s.firing), "{g:?}");
    near(m.level(&mut d, 0.3).1, -26.0, "A plays on");

    for meas in [b, a] {
        c.ok(Command::MeasDelete {
            meas,
            traces: ac2_proto::model::OwnedTraces::Keep,
        });
    }
    assert!(!c.state().generator.armed_or_firing());
    shutdown_driving(h, Some(d));
}

/// What an arm, a fire or a settings change refuses before anything changes.
#[test]
fn arms_and_fires_refused() {
    let (h, backend, mut c, _m, token) = start("arm-refused");
    let mut d = driver(&backend);
    let lease = c.lease_now();
    let adhoc = |spec: StimSpec| {
        Command::GenArm(GenArmArgs {
            lease_token: token,
            what: ArmWhat::Adhoc { spec },
        })
    };
    let spec = |trim: f64| {
        let mut s = StimSpec::of(&pink(-20.0));
        s.routes[0].trim = Db(trim);
        s
    };
    let call = |c: &mut Client, cmd| c.call(cmd).map(|_| ());

    // No routes, a trim above 0 dB or not finite.
    let mut none = spec(0.0);
    none.routes.clear();
    refused(call(&mut c, adhoc(none)), ErrorCode::Invalid, "output");
    refused(call(&mut c, adhoc(spec(3.0))), ErrorCode::Invalid, "trim");
    refused(
        call(&mut c, adhoc(spec(f64::NAN))),
        ErrorCode::Invalid,
        "trim",
    );
    assert!(!c.state().generator.armed_or_firing());
    // A trim of the armed spec too.
    c.call(adhoc(spec(-6.0))).unwrap();
    let set = Command::GenSettings(ac2_proto::GenSettingsArgs {
        lease_token: token,
        r#gen: lease,
        spec: spec(1.0),
    });
    refused(call(&mut c, set), ErrorCode::Invalid, "trim");

    // A measurement with nothing to play.
    let bare = c
        .measurement(Command::MeasCreate {
            config: transfer("bare"),
        })
        .id;
    refused(
        call(&mut c, arm_meas_cmd(token, bare)),
        ErrorCode::Refused,
        "stimulus",
    );

    // A run's generator fires by its run only.
    let sweep = crate::sweep::create(&mut c, "sweep", crate::sweep::request(-20.0));
    c.ok(Command::GenStop {
        which: ac2_proto::model::GenWhich::All,
    });
    // Its outputs are free once the fade has played.
    run(&mut d, 0.05);
    c.arm_meas(token, sweep);
    refused(
        fire(&mut c, token, GenKey::Meas { meas: sweep }),
        ErrorCode::Refused,
        "sweep.run",
    );
    c.ok(Command::GenStop {
        which: ac2_proto::model::GenWhich::All,
    });

    // No stream to arm on.
    c.ok(Command::StreamClose);
    refused(call(&mut c, adhoc(spec(0.0))), ErrorCode::Refused, "stream");
    refused(
        call(&mut c, arm_meas_cmd(token, sweep)),
        ErrorCode::Refused,
        "stream",
    );
    shutdown_driving(h, Some(d));
}

/// A measurement updated to a kind its generator was not armed as stops that generator: a
/// live one whose measurement became a sweep, a run whose measurement became a transfer.
#[test]
fn a_measurement_of_another_kind_stops_its_generator() {
    let (h, backend, mut c, mut m, token) = start("arm-meas-kind");
    let mut d = driver(&backend);
    let meas = with_stim(&mut c, "main", stim(-26.0, vec![0]));
    c.arm_meas(token, meas);
    fire(&mut c, token, GenKey::Meas { meas }).unwrap();
    let _fade_in = m.level(&mut d, 0.35);
    near(m.level(&mut d, 0.3).1, -26.0, "as stored");
    let config = MeasConfig {
        kind: MeasKind::Sweep {
            config: crate::sweep::request(-20.0),
        },
        stimulus: None,
        ..c.meas(meas).config
    };
    c.update(meas, config).unwrap();
    let s = c.state().generator;
    assert!(!s.armed_or_firing(), "a sweep is no live signal: {s:?}");
    assert_eq!(
        s.last_action.as_ref().map(|a| a.action),
        Some(GenAction::Stop)
    );
    silent(&mut m, &mut d, "faded out");

    c.arm_meas(token, meas);
    assert!(c.state().generator.armed_or_firing(), "armed as a run");
    let config = MeasConfig {
        kind: transfer("main").kind,
        ..c.meas(meas).config
    };
    c.update(meas, config).unwrap();
    let s = c.state().generator;
    assert!(!s.armed_or_firing(), "a transfer has no run: {s:?}");
    shutdown_driving(h, Some(d));
}

/// A refused update (here on a stale edit rev) leaves what plays as it was: the generator
/// follows only an update the measurement took.
#[test]
fn a_refused_update_never_changes_what_plays() {
    let (h, backend, mut c, mut m, token) = start("arm-meas-refused-update");
    let mut d = driver(&backend);
    let meas = with_stim(&mut c, "main", stim(-26.0, vec![0]));
    c.arm_meas(token, meas);
    fire(&mut c, token, GenKey::Meas { meas }).unwrap();
    let _fade_in = m.level(&mut d, 0.35);
    let stale = c.meas(meas).edit_rev;
    edit(&mut c, meas, Some(stim(-26.0, vec![0, 1]))).unwrap();
    let config = MeasConfig {
        stimulus: Some(stim(-14.0, vec![0])),
        ..c.meas(meas).config
    };
    let r = c.call(Command::MeasUpdate {
        meas,
        base: stale,
        config,
    });
    assert!(r.is_err(), "{r:?}");
    let s = c.state().generator;
    assert_eq!(
        s.last_action.as_ref().map(|a| a.action),
        Some(GenAction::Set)
    );
    let _settle = m.level(&mut d, 0.2);
    near(m.level(&mut d, 0.3).1, -26.0, "still as stored");
    shutdown_driving(h, Some(d));
}

/// A measurement's stored trims play: its output at the trim below the level. A trim above
/// 0 dB or not finite is refused at create and at update, the stored one kept playing.
#[test]
fn a_stored_trim_plays_and_a_bad_one_is_refused() {
    let (h, backend, mut c, mut m, token) = start("arm-meas-trim");
    let mut d = driver(&backend);
    let trimmed = |trim: f64| {
        let mut s = stim(-20.0, vec![0]);
        s.routes[0].trim = Db(trim);
        s
    };
    for bad in [1.0, f64::NAN, f64::NEG_INFINITY] {
        let mut config = transfer("bad");
        config.stimulus = Some(trimmed(bad));
        let r = c.call(Command::MeasCreate { config }).map(|_| ());
        refused(r, ErrorCode::Invalid, "trim");
    }
    let meas = with_stim(&mut c, "main", trimmed(-6.0));
    let g = c.arm_meas(token, meas);
    let s = g.generators.first().expect("armed");
    assert_eq!(
        s.outputs,
        vec![Route {
            output: 0,
            trim: Db(-6.0)
        }]
    );
    fire(&mut c, token, GenKey::Meas { meas }).unwrap();
    let _fade_in = m.level(&mut d, 0.35);
    near(m.level(&mut d, 0.3).1, -26.0, "the level less the trim");
    for bad in [0.5, f64::NAN] {
        refused(
            edit(&mut c, meas, Some(trimmed(bad))),
            ErrorCode::Invalid,
            "trim",
        );
    }
    assert_eq!(c.meas(meas).config.stimulus, Some(trimmed(-6.0)));
    let _settle = m.level(&mut d, 0.2);
    near(m.level(&mut d, 0.3).1, -26.0, "still as stored");
    shutdown_driving(h, Some(d));
}

/// Arming a run admits its peak (level × √2) as its fire does: a sweep at the global
/// maximum of 0 dBFS peaks exactly at full scale, the output limit there, and arms.
#[test]
fn a_run_at_the_maximum_arms_with_its_peak_at_the_limit() {
    init_log();
    let backend = manual_rig();
    let cfg = steady_config(backend.clone(), inproc("arm-run-peak"));
    let h = Daemon::start(cfg).unwrap();
    let (mut c, _sub) = connect(&h, &[b"evt"]);
    c.ok(max_level_cmd(0.0));
    c.ok(Command::StreamOpen {
        config: stream(true),
    });
    let d = driver(&backend);
    let token = c.acquire();
    let top = crate::sweep::create(&mut c, "top", crate::sweep::request(0.0));
    let g = c.arm_meas(token, top);
    assert!(g.armed_or_firing(), "{g:?}");
    shutdown_driving(h, Some(d));
}
