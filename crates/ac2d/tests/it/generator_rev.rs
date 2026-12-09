//! The generator's own commands on the fake rig: `gen.arm` / `gen.fire` / `gen.settings`
//! each do one thing and refuse what the daemon's state does not allow (a level step after a
//! daemon-side disarm never re-arms), the generator `rev` moves exactly when what the
//! generator is changes, a lease is named by the rev of its acquisition, and a sweep or
//! dynamics run on a measurement edited since the client read it plays nothing.
#![allow(clippy::unwrap_used)]

use crate::common;
use ac2_proto::{GenCeilingArgs, GenSettingsArgs};

use std::time::{Duration, Instant};

use ac2_proto::model::{
    DynamicsConfig, DynamicsOnset, Generator, GeneratorSettings, MeasConfig, MeasKind, MeasScope,
    Signal,
};
use ac2_proto::units::{Dbfs, Hz, MeasId, Rev, Seconds};
use ac2_proto::{Command, ErrorCode, ErrorDetail, ProtoError};
use ac2d::Daemon;
use common::*;

const T: Duration = Duration::from_secs(5);

fn sine(level: f64) -> GeneratorSettings {
    GeneratorSettings {
        signal: Signal::Sine {
            freq: Hz(1000.0),
            on_bin: false,
        },
        level: Dbfs(level),
        band: None,
        outputs: vec![0],
    }
}

/// A daemon on the manual fake rig with leases expiring after `expiry`, a stream open (firing
/// needs one) with the loopback, and a client on it.
fn start(name: &str, expiry: Duration) -> (ac2d::Handle, ac2_audio::FakeBackend, Client) {
    init_log();
    let backend = manual_rig();
    let mut cfg = config(backend.clone(), inproc(name));
    cfg.lease_expiry = expiry;
    let h = Daemon::start(cfg).unwrap();
    let mut c = Client::connect(h.context(), h.ctrl_endpoint());
    c.ok(Command::StreamOpen {
        config: stream(true),
    });
    (h, backend, c)
}

#[track_caller]
fn not_armed(e: &ProtoError) {
    assert_eq!(
        (e.code, &e.detail),
        (ErrorCode::Refused, &Some(ErrorDetail::NotArmed)),
        "{e:?}"
    );
}

#[track_caller]
fn stale(e: &ProtoError, meas: MeasId, edit_rev: Rev) {
    assert_eq!(
        (e.code, &e.detail),
        (
            ErrorCode::Conflict,
            &Some(ErrorDetail::StaleMeas { meas, edit_rev })
        ),
        "{e:?}"
    );
}

/// The reply's generator is the one the state publishes, `rev` included, and its rev is
/// above `before`.
#[track_caller]
fn raised(c: &mut Client, reply: &Generator, before: Rev) -> Rev {
    let published = c.state().generator;
    assert_eq!(
        reply.rev, published.rev,
        "the reply is the published generator"
    );
    assert!(reply.rev > before, "{:?} not above {before:?}", reply.rev);
    reply.rev
}

/// The ceiling lowered below the playing level disarms the generator: a level step the
/// client sends right after, still thinking it plays, is refused as not armed and never
/// re-arms or fires it.
#[test]
fn a_level_step_after_a_daemon_side_disarm_is_refused_and_stays_silent() {
    let (h, backend, mut c) = start("gen-step-after-disarm", Duration::from_secs(60));
    let tok = c.acquire();
    let g = c.arm_fire(tok, sine(-20.0));
    assert!(g.armed() && g.firing());

    let g = c.generator(Command::GenCeiling(GenCeilingArgs {
        ceiling: Dbfs(-30.0),
        confirm_raise: false,
    }));
    assert!(!g.armed() && !g.firing(), "{g:?}");
    let e = c
        .call(Command::GenSettings(GenSettingsArgs {
            lease_token: tok,
            settings: sine(-35.0),
        }))
        .unwrap_err();
    not_armed(&e);
    let g = c.state().generator;
    assert!(
        !g.armed() && !g.firing(),
        "still disarmed and silent: {g:?}"
    );
    // Disarmed, the generator is no longer published: the refused settings land nowhere.
    assert!(g.generators.is_empty(), "{g:?}");
    // A fire is refused the same way: only an explicit arm brings it back.
    not_armed(&c.call(Command::GenFire { lease_token: tok }).unwrap_err());
    assert!(!c.state().generator.firing());
    shutdown_driving(h, backend.take_driver());
}

/// `gen.fire` needs the generator armed; `gen.settings` changes the settings only, the
/// generator staying as armed and as firing as it was.
#[test]
fn fire_needs_arm_and_settings_keep_armed_and_firing() {
    let (h, backend, mut c) = start("gen-fire-settings", Duration::from_secs(60));
    let tok = c.acquire();
    not_armed(&c.call(Command::GenFire { lease_token: tok }).unwrap_err());
    let e = c
        .call(Command::GenSettings(GenSettingsArgs {
            lease_token: tok,
            settings: sine(-30.0),
        }))
        .unwrap_err();
    not_armed(&e);
    let g = c.state().generator;
    assert!(!g.armed() && !g.firing() && g.settings().is_none(), "{g:?}");

    let g = c.arm(tok, sine(-30.0));
    assert!(g.armed() && !g.firing(), "arming is silent: {g:?}");
    let g = c.generator(Command::GenSettings(GenSettingsArgs {
        lease_token: tok,
        settings: sine(-25.0),
    }));
    assert!(g.armed() && !g.firing(), "armed, still silent: {g:?}");
    assert_eq!(g.settings(), Some(sine(-25.0)));

    let g = c.generator(Command::GenFire { lease_token: tok });
    assert!(g.armed() && g.firing(), "{g:?}");
    assert_eq!(
        g.settings(),
        Some(sine(-25.0)),
        "fire plays the armed settings"
    );
    let g = c.generator(Command::GenSettings(GenSettingsArgs {
        lease_token: tok,
        settings: sine(-22.0),
    }));
    assert!(g.armed() && g.firing(), "still firing: {g:?}");
    assert_eq!(g.settings(), Some(sine(-22.0)));
    assert_eq!(c.state().generator, g);
    shutdown_driving(h, backend.take_driver());
}

/// Every command that changes the generator raises its `rev`, and its reply carries the rev
/// the state publishes; a refresh changes nothing, so it moves nothing. The lease is named by
/// the rev of its acquisition, and a new acquisition is a new, higher name.
#[test]
fn generator_rev_moves_with_every_change_and_names_the_lease() {
    let (h, backend, mut c) = start("gen-rev", Duration::from_secs(60));
    let start_rev = c.state().generator.rev;

    let l = c.lease(Command::GenAcquire { force: false });
    let g = c.state().generator;
    assert!(g.rev > start_rev, "{g:?}");
    assert_eq!(
        g.lease_id(),
        Some(g.rev),
        "the lease is named by its acquisition"
    );
    assert_eq!(Some(l.lease), g.lease_id(), "the Lease reply names it too");
    let tok = l.lease_token;
    let first = l.lease;
    let mut rev = g.rev;

    let g = c.arm(tok, sine(-30.0));
    rev = raised(&mut c, &g, rev);
    let g = c.generator(Command::GenFire { lease_token: tok });
    rev = raised(&mut c, &g, rev);
    let g = c.generator(Command::GenSettings(GenSettingsArgs {
        lease_token: tok,
        settings: sine(-25.0),
    }));
    rev = raised(&mut c, &g, rev);
    assert_eq!(
        g.lease_id(),
        Some(first),
        "the lease keeps its name while held"
    );

    let r = c.lease(Command::GenRefresh { lease_token: tok });
    assert_eq!(r.lease, first);
    assert_eq!(c.state().generator.rev, rev, "a refresh changes nothing");

    let g = c.generator(Command::GenStop {
        which: ac2_proto::model::GenWhich::All,
    });
    rev = raised(&mut c, &g, rev);
    let g = c.generator(Command::GenRelease { lease_token: tok });
    rev = raised(&mut c, &g, rev);
    assert_eq!(
        (g.owner(), g.lease_id()),
        (None, None),
        "no lease without an owner"
    );

    let l = c.lease(Command::GenAcquire { force: false });
    let g = c.state().generator;
    assert!(g.rev > rev);
    assert_eq!((g.lease_id(), Some(l.lease)), (Some(g.rev), Some(g.rev)));
    assert!(l.lease > first, "a new lease, a new and higher name");
    rev = g.rev;

    // A disarm by the daemon itself moves it too.
    let g = c.arm_fire(l.lease_token, sine(-20.0));
    rev = raised(&mut c, &g, rev);
    let g = c.generator(Command::GenCeiling(GenCeilingArgs {
        ceiling: Dbfs(-30.0),
        confirm_raise: false,
    }));
    assert!(!g.armed() && !g.firing());
    raised(&mut c, &g, rev);
    shutdown_driving(h, backend.take_driver());
}

/// A lease the daemon lets expire changes the generator (owner, lease, armed, firing gone):
/// its rev moves.
#[test]
fn a_lease_expiry_raises_the_generator_rev() {
    let (h, backend, mut c) = start("gen-rev-expiry", Duration::from_millis(300));
    let tok = c.acquire();
    let g = c.arm(tok, sine(-30.0));
    let rev = g.rev;
    let deadline = Instant::now() + T;
    let g = loop {
        let g = c.state().generator;
        if g.owner().is_none() {
            break g;
        }
        assert!(Instant::now() < deadline, "the lease never expired");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(!g.armed() && g.lease_id().is_none(), "{g:?}");
    assert!(g.rev > rev, "{:?} not above {rev:?}", g.rev);
    shutdown_driving(h, backend.take_driver());
}

/// Nothing plays and no run starts: the generator as it was, armed and silent.
#[track_caller]
fn nothing_played(c: &mut Client) {
    let st = c.state();
    assert!(
        st.generator.armed() && !st.generator.firing(),
        "{:?}",
        st.generator
    );
    assert!(st.sweep.is_none() && st.dynamics.is_none());
}

fn renamed(c: &mut Client, meas: MeasId, name: &str) {
    let mut config = c.meas(meas).config;
    config.name = name.into();
    c.update_ok(meas, config);
}

/// A sweep run names the measurement edit it was asked on: after another edit it is refused
/// as stale before anything plays, and runs on the current one.
#[test]
fn a_sweep_run_on_a_stale_measurement_is_refused() {
    let (h, backend, mut c) = start("gen-sweep-stale", Duration::from_secs(60));
    let token = c.acquire();
    let meas = crate::sweep::create(&mut c, "sweep", crate::sweep::request(-20.0));
    let run = |c: &mut Client, base: Rev| {
        c.call(Command::SweepRun(ac2_proto::SweepRunArgs {
            lease_token: token,
            meas,
            base,
            name: None,
        }))
    };
    // Unarmed, the refusal is typed: a client takes it as its arm lost.
    let base = c.edit_rev(meas);
    not_armed(&run(&mut c, base).unwrap_err());
    crate::sweep::arm(&mut c, token);
    let seen = c.edit_rev(meas);
    renamed(&mut c, meas, "sweep, renamed");
    let now = c.edit_rev(meas);
    assert_ne!(seen, now);
    stale(&run(&mut c, seen).unwrap_err(), meas, now);
    nothing_played(&mut c);

    let r = run(&mut c, now).unwrap().sweep();
    assert_eq!(r.meas, meas);
    assert!(c.state().sweep.is_some());
    shutdown_driving(h, backend.take_driver());
}

/// The same for a dynamics run.
#[test]
fn a_dynamics_run_on_a_stale_measurement_is_refused() {
    let (h, backend, mut c) = start("gen-dynamics-stale", Duration::from_secs(60));
    let token = c.acquire();
    let meas = c
        .measurement(Command::MeasCreate {
            config: MeasConfig {
                scope: MeasScope::Session,
                name: "VCA".into(),
                kind: MeasKind::Dynamics {
                    config: DynamicsConfig {
                        reference_input: 0,
                        measurement_inputs: vec![1],
                        outputs: vec![0],
                        carrier: Hz(1000.0),
                        onset: DynamicsOnset::Zero,
                        pilot: Dbfs(-33.0),
                        bursts: vec![Dbfs(-20.0)],
                        durations: vec![Seconds(0.01), Seconds(0.1)],
                        rest_max: Seconds(4.0),
                    },
                },
                stimulus: None,
            },
        })
        .id;
    let run = |c: &mut Client, base: Rev| {
        c.call(Command::DynamicsRun(ac2_proto::DynamicsRunArgs {
            lease_token: token,
            meas,
            base,
            name: None,
            rests_from: None,
        }))
    };
    let base = c.edit_rev(meas);
    not_armed(&run(&mut c, base).unwrap_err());
    c.arm(token, sine(-20.0));
    let seen = c.edit_rev(meas);
    renamed(&mut c, meas, "VCA, renamed");
    let now = c.edit_rev(meas);
    assert_ne!(seen, now);
    stale(&run(&mut c, seen).unwrap_err(), meas, now);
    nothing_played(&mut c);

    let r = run(&mut c, now).unwrap().dynamics();
    assert!(r.active(), "{:?}", r.status);
    assert!(c.state().dynamics.is_some());
    shutdown_driving(h, backend.take_driver());
}
