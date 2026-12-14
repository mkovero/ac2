//! The bound of the system max level changed at run time (`gen.ceiling_bound`) on the fake
//! rig: the value must be given twice and stay at or below full scale, a raise leaves the
//! level where it is, a lowering below the level takes it down and stops what plays above
//! it, an authorized network client may change it and an unknown key reaches nothing, a
//! raise reopens an open stream (refused while a stimulus is armed) so its output limit
//! takes the new bound, and a restart is back at `--max-level`.
#![allow(clippy::unwrap_used)]

use crate::common;

use std::time::Duration;

use ac2_proto::model::{GenAction, Generator, GeneratorSettings, Signal};
use ac2_proto::units::{Dbfs, Hz, MeasId, RequestId, StreamEpoch};
use ac2_proto::{Command, ErrorCode, GenCeilingArgs, GenCeilingBoundArgs, Request};
use ac2_zmq::{AuthorizedKeys, Context, CurveClient, KeyPair};
use ac2d::{Daemon, NetworkSecurity};
use common::*;

use super::ceiling::Meter;

fn bound_cmd(dbfs: f64, confirm: f64) -> Command {
    Command::GenCeilingBound(GenCeilingBoundArgs {
        ceiling_bound: Dbfs(dbfs),
        confirm: Dbfs(confirm),
    })
}

fn bound(c: &mut Client, dbfs: f64, confirm: f64) -> Result<Generator, ErrorCode> {
    c.call(bound_cmd(dbfs, confirm))
        .map(|r| r.generator())
        .map_err(|e| e.code)
}

fn ceiling(c: &mut Client, dbfs: f64) -> Result<Generator, ErrorCode> {
    c.call(Command::GenCeiling(GenCeilingArgs {
        ceiling: Dbfs(dbfs),
        confirm_raise: true,
    }))
    .map(|r| r.generator())
    .map_err(|e| e.code)
}

fn levels(g: &Generator) -> (Dbfs, Dbfs, Dbfs) {
    (g.ceiling, g.ceiling_bound, g.ceiling_bound_at_start)
}

fn hello(c: &mut Client) {
    c.welcome(Command::Hello {
        client: "test".into(),
    });
}

#[test]
fn a_raise_needs_the_value_twice_and_leaves_the_level_where_it_is() {
    init_log();
    let h = Daemon::start(config(manual_rig(), inproc("bound-raise"))).unwrap();
    let (mut c, _) = connect(&h, &[b"evt"]);
    hello(&mut c);
    let g = c.state().generator;
    assert_eq!(levels(&g), (Dbfs(-10.0), Dbfs(-10.0), Dbfs(-10.0)));

    // Refused, and nothing changed: the two values differ, above full scale, not finite.
    let before = c.state_rev();
    assert_eq!(bound(&mut c, -3.0, -30.0), Err(ErrorCode::Refused));
    assert_eq!(bound(&mut c, 3.0, 3.0), Err(ErrorCode::Invalid));
    assert_eq!(bound(&mut c, f64::NAN, f64::NAN), Err(ErrorCode::Invalid));
    assert_eq!(
        bound(&mut c, f64::INFINITY, f64::INFINITY),
        Err(ErrorCode::Invalid)
    );
    assert_eq!(c.state_rev(), before);
    assert_eq!(
        levels(&c.state().generator),
        (Dbfs(-10.0), Dbfs(-10.0), Dbfs(-10.0))
    );

    // Raised: the level stays until the operator raises it, up to the new bound only.
    let g = bound(&mut c, -3.0, -3.0).unwrap();
    assert_eq!(levels(&g), (Dbfs(-10.0), Dbfs(-3.0), Dbfs(-10.0)));
    assert_eq!(levels(&c.state().generator), levels(&g));
    assert_eq!(ceiling(&mut c, -2.0), Err(ErrorCode::Invalid));
    let g = ceiling(&mut c, -3.0).unwrap();
    assert_eq!(levels(&g), (Dbfs(-3.0), Dbfs(-3.0), Dbfs(-10.0)));
    // Full scale is the one upper stop.
    let g = bound(&mut c, 0.0, 0.0).unwrap();
    assert_eq!(levels(&g), (Dbfs(-3.0), Dbfs(0.0), Dbfs(-10.0)));
    h.shutdown();
}

#[test]
fn a_bound_lowered_below_the_level_takes_it_down_and_stops_what_plays_above() {
    init_log();
    let backend = manual_rig();
    let h = Daemon::start(config(backend.clone(), inproc("bound-lower"))).unwrap();
    let (mut a, _) = connect(&h, &[b"evt"]);
    let mut m = Meter {
        sub: Sub::connect(h.context(), h.data_endpoint(), &[b"d/1/levels"]),
        seen_end: 0,
    };
    hello(&mut a);
    a.ok(Command::StreamOpen {
        config: stream(false),
    });
    a.ok(Command::MeasCreate {
        config: spl("loopback", 0),
    });
    a.ok(Command::MeasStart { meas: MeasId(1) });
    let tok = a.acquire();
    a.arm_fire(
        tok,
        GeneratorSettings {
            signal: Signal::White,
            level: Dbfs(-20.0),
            band: None,
            outputs: vec![0],
        },
    );
    let mut d = driver(&backend);
    let peak = m.peak(&mut d, 0.3);
    assert!(peak > -20.0, "playing: {peak}");

    // Above the level: nothing else moves, the stimulus plays on.
    let g = bound(&mut a, -15.0, -15.0).unwrap();
    assert_eq!(levels(&g), (Dbfs(-15.0), Dbfs(-15.0), Dbfs(-10.0)));
    assert!(g.firing(), "below the new bound: untouched");

    // Below the stimulus: the level follows down and the stimulus stops at once.
    let g = bound(&mut a, -30.0, -30.0).unwrap();
    assert_eq!(levels(&g), (Dbfs(-30.0), Dbfs(-30.0), Dbfs(-10.0)));
    assert!(!g.armed() && !g.firing());
    assert_eq!(
        g.last_action.map(|x| x.action),
        Some(GenAction::CeilingLowered)
    );
    let _fade = m.peak(&mut d, 0.05);
    let peak = m.peak(&mut d, 0.2);
    assert_eq!(peak, f32::NEG_INFINITY, "silent after the lowering");
    // Nothing above the new bound plays or is let in again.
    let e = a
        .try_arm_fire(
            tok,
            GeneratorSettings {
                signal: Signal::White,
                level: Dbfs(-20.0),
                band: None,
                outputs: vec![0],
            },
        )
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused);
    assert_eq!(ceiling(&mut a, -20.0), Err(ErrorCode::Invalid));
    h.shutdown();
}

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

fn epoch(c: &mut Client) -> StreamEpoch {
    let s = c.state().stream;
    assert!(s.open.is_some() && s.stopped.is_none(), "{s:?}");
    s.epoch
}

#[test]
fn a_raise_reopens_the_open_stream_whose_limit_then_admits_the_new_bound() {
    init_log();
    let backend = manual_rig();
    let mut cfg = config(backend.clone(), inproc("bound-reopen"));
    // A −40 dBFS bound limits the stream's samples to −27.4 dBFS peak (6 × its RMS).
    cfg.max_level_dbfs = -40.0;
    let h = Daemon::start(cfg).unwrap();
    let (mut a, _) = connect(&h, &[b"evt"]);
    let mut m = Meter {
        sub: Sub::connect(h.context(), h.data_endpoint(), &[b"d/1/levels"]),
        seen_end: 0,
    };
    hello(&mut a);
    a.ok(Command::StreamOpen {
        config: stream(false),
    });
    let opened = epoch(&mut a);

    // Lowered: in place, no reopen.
    bound(&mut a, -45.0, -45.0).unwrap();
    assert_eq!(epoch(&mut a), opened);

    // Raised while a generator is armed: refused, nothing moved.
    let tok = a.acquire();
    a.arm(tok, sine(-50.0));
    assert_eq!(bound(&mut a, -20.0, -20.0), Err(ErrorCode::Refused));
    assert_eq!(a.state().generator.ceiling_bound, Dbfs(-45.0));
    assert_eq!(epoch(&mut a), opened);
    a.ok(Command::GenStop {
        which: ac2_proto::model::GenWhich::All,
    });

    // Raised with nothing armed: the stream reopens once, in the new bound.
    let g = bound(&mut a, -20.0, -20.0).unwrap();
    assert_eq!(g.ceiling_bound, Dbfs(-20.0));
    assert_eq!(epoch(&mut a), StreamEpoch(opened.0 + 1));
    ceiling(&mut a, -20.0).unwrap();
    a.ok(Command::MeasCreate {
        config: spl("loopback", 0),
    });
    a.ok(Command::MeasStart { meas: MeasId(1) });
    // A sine at −25 dBFS peaks at −25 dBFS (full-scale sine = 0 dBFS): above the old
    // bound's limit, within the new one's.
    a.arm_fire(tok, sine(-25.0));
    let mut d = driver(&backend);
    let _fade_in = m.peak(&mut d, 0.1);
    let peak = m.peak(&mut d, 0.3);
    assert!((peak - -25.0).abs() < 0.3, "not limited: {peak}");
    assert_eq!(a.state().generator.limited, 0);
    a.ok(Command::GenStop {
        which: ac2_proto::model::GenWhich::All,
    });
    h.shutdown();
}

#[test]
fn an_authorized_network_client_changes_the_bound_and_an_unknown_key_reaches_nothing() {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let laptop = KeyPair::generate().unwrap();
    let stranger = KeyPair::generate().unwrap();
    let mut keys = AuthorizedKeys::new();
    keys.insert("laptop", laptop.public, ac2_zmq::Role::Operator)
        .unwrap();
    let authorized = dir.path().join("authorized_clients");
    keys.save(&authorized).unwrap();
    let security = NetworkSecurity {
        server_key_file: dir.path().join("server.key"),
        authorized_clients_file: authorized,
    };
    let h = Daemon::start(net_config(manual_rig(), security)).unwrap();
    let server_key = h.server_public_key().unwrap();
    let ctx = Context::new().unwrap();
    let ep = net_endpoints(&h).0;

    let intruder = Client::connect_with(
        &ctx,
        ep.as_str(),
        Some(&CurveClient {
            keys: stranger,
            server_key,
        }),
    );
    intruder.offer(&Request::new(RequestId(1), bound_cmd(-3.0, -3.0)));
    assert!(intruder.recv(Duration::from_millis(1500)).is_none());
    let mut local = Client::connect(h.context(), h.ctrl_endpoint());
    hello(&mut local);
    assert_eq!(local.state().generator.ceiling_bound, Dbfs(-10.0));

    let mut c = Client::connect_with(
        &ctx,
        ep.as_str(),
        Some(&CurveClient {
            keys: laptop,
            server_key,
        }),
    );
    hello(&mut c);
    let g = bound(&mut c, -3.0, -3.0).unwrap();
    assert_eq!(levels(&g), (Dbfs(-10.0), Dbfs(-3.0), Dbfs(-10.0)));
    assert_eq!(local.state().generator.ceiling_bound, Dbfs(-3.0));
    h.shutdown();
}

#[test]
fn a_restart_is_back_at_max_level() {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("rig.json");
    let start = || {
        let mut cfg = hardware_config(manual_rig(), inproc("bound-restart"));
        cfg.max_level_dbfs = -20.0;
        cfg.rig_settings = Some(file.clone());
        Daemon::start(cfg).unwrap()
    };
    let h = start();
    let (mut c, _) = connect(&h, &[b"evt"]);
    hello(&mut c);
    ceiling(&mut c, -20.0).unwrap();
    bound(&mut c, -6.0, -6.0).unwrap();
    let g = ceiling(&mut c, -8.0).unwrap();
    assert_eq!(levels(&g), (Dbfs(-8.0), Dbfs(-6.0), Dbfs(-20.0)));
    h.shutdown();
    let kept = std::fs::read_to_string(&file).unwrap();
    assert!(!kept.contains("bound"), "{kept}");

    // The unit's bound again, and the level stored under the changed one is capped by it.
    let h = start();
    let (mut c, _) = connect(&h, &[b"evt"]);
    let g = c.state().generator;
    assert_eq!(levels(&g), (Dbfs(-20.0), Dbfs(-20.0), Dbfs(-20.0)));
    assert_eq!(ceiling(&mut c, -8.0), Err(ErrorCode::Invalid));
    h.shutdown();
}
