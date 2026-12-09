//! The generator state as clients read it: the lease held, the one generator armed or
//! firing under it (its key, what it plays, its outputs at unity), `gen.stop` of the
//! generators named, and the samples the output path limited.
#![allow(clippy::unwrap_used)]

use crate::common;

use std::time::{Duration, Instant};

use ac2_proto::model::{
    GenKey, GenKind, GenWhich, Generator, GeneratorSettings, Route, Signal, StimSignal,
};
use ac2_proto::units::{Db, Dbfs, Hz, MeasId, Rev};
use ac2_proto::{Command, ReplyBody};
use ac2d::Daemon;
use common::*;

fn sine(level: f64) -> GeneratorSettings {
    GeneratorSettings {
        signal: Signal::Sine {
            freq: Hz(1000.0),
            on_bin: false,
        },
        level: Dbfs(level),
        band: None,
        outputs: vec![0, 1],
    }
}

/// A daemon whose leases outlast the test, a stream open with the loopback, a client on it.
fn start(name: &str, backend: ac2_audio::FakeBackend) -> (ac2d::Handle, Client) {
    init_log();
    let mut cfg = config(backend, inproc(name));
    cfg.lease_expiry = Duration::from_secs(60);
    let h = Daemon::start(cfg).unwrap();
    let mut c = Client::connect(h.context(), h.ctrl_endpoint());
    c.ok(Command::StreamOpen {
        config: stream(true),
    });
    (h, c)
}

fn stop(c: &mut Client, which: GenWhich) -> Generator {
    match c.ok(Command::GenStop { which }) {
        ReplyBody::Generator(g) => g,
        other => panic!("{other:?}"),
    }
}

/// The lease is listed from its acquisition; armed, the generator under it appears keyed
/// by that lease with what it plays and each output at unity; fired, it is armed and
/// firing; stopped, it is gone and the lease stays.
#[test]
fn one_generator_under_its_lease_armed_then_firing() {
    let backend = manual_rig();
    let (h, mut c) = start("gen-state-one", backend.clone());
    let tok = c.acquire();
    let g = c.state().generator;
    assert_eq!(g.leases.len(), 1, "{g:?}");
    assert!(g.generators.is_empty(), "nothing armed yet: {g:?}");
    let lease = g.leases[0].lease;
    let key = GenKey::Adhoc { lease };
    assert_eq!(g.lease_of(key).map(|l| l.lease), Some(lease));

    let g = c.arm(tok, sine(-20.0));
    let [s] = g.generators.as_slice() else {
        panic!("one generator: {g:?}")
    };
    assert_eq!(s.key, key);
    assert!(s.armed && !s.firing, "{s:?}");
    assert_eq!(s.outputs, [Route::unity(0), Route::unity(1)]);
    assert!(s.outputs.iter().all(|r| r.trim == Db(0.0)));
    let GenKind::Live { spec: Some(spec) } = &s.kind else {
        panic!("a live sine: {s:?}")
    };
    assert!(matches!(spec.signal, StimSignal::Sine { freq: Hz(f), .. } if f == 1000.0));
    assert_eq!(spec.signal.level(), Dbfs(-20.0));
    assert_eq!(spec.settings(), sine(-20.0));
    assert!(!g.firing() && g.armed_or_firing());

    let g = c.generator(Command::GenFire { lease_token: tok });
    let s = g.gen_of(key).unwrap();
    assert!(s.armed && s.firing, "{s:?}");
    assert!(g.firing());
    assert_eq!(g.last_action.as_ref().and_then(|a| a.r#gen), Some(key));

    let g = stop(&mut c, GenWhich::All);
    assert!(g.generators.is_empty(), "{g:?}");
    assert_eq!(g.leases.len(), 1, "the lease stays: {g:?}");
    assert_eq!(c.state().generator.generators, g.generators);
    shutdown_driving(h, backend.take_driver());
}

/// `gen.stop` names generators: a key that is not playing stops nothing, the playing one's
/// key stops it.
#[test]
fn gen_stop_stops_only_the_generators_named() {
    let backend = manual_rig();
    let (h, mut c) = start("gen-state-stop", backend.clone());
    let tok = c.acquire();
    let g = c.arm_fire(tok, sine(-20.0));
    let key = g.generators[0].key;
    let GenKey::Adhoc { lease } = key else {
        panic!("{key:?}")
    };
    let others = vec![
        GenKey::Adhoc {
            lease: Rev(lease.0 + 1000),
        },
        GenKey::Meas { meas: MeasId(77) },
    ];
    let g = stop(&mut c, GenWhich::Gens { gens: others });
    assert!(g.gen_of(key).is_some_and(|s| s.firing), "{g:?}");
    let g = stop(&mut c, GenWhich::Gens { gens: vec![key] });
    assert!(g.generators.is_empty(), "{g:?}");
    assert_eq!(
        g.last_action.as_ref().map(|a| (a.action, a.r#gen)),
        Some((ac2_proto::model::GenAction::Stop, Some(key)))
    );
    shutdown_driving(h, backend.take_driver());
}

/// A fire the output path has to limit is counted on the generator state, which no
/// unlimited fire does.
#[test]
fn samples_the_output_path_limits_are_counted() {
    let (h, mut c) = start("gen-state-limited", realtime_rig());
    let tok = c.acquire();
    c.arm_fire(tok, sine(-40.0));
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(c.state().generator.limited, 0, "a fire within the limit");
    c.ok(Command::GenStop {
        which: GenWhich::All,
    });

    h.clamp_next_fire();
    c.arm_fire(tok, sine(-20.0));
    let end = Instant::now() + Duration::from_secs(10);
    let limited = loop {
        let n = c.state().generator.limited;
        if n > 0 || Instant::now() > end {
            break n;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(limited > 0, "the clamped fire's samples are counted");
    h.shutdown();
}
