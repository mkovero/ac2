//! A measurement's generator fired detached (`gen.fire` with `detach`): it plays on with no
//! client attached, until a stop or the time it was given, and obeys everything else a
//! firing generator does: owned outputs, the maximum level, a stream closing or lost, a
//! session load, the gate's trip latch. Against the real daemon on the fake rig.
#![allow(clippy::unwrap_used)]

use crate::common;
use crate::gen_voices::{
    Held, Rig, acquire, edit_stim, near, noise, owned, start, state_of, stop, with_stim,
};

use ac2_proto::model::{Detach, GenAction, GenKey, GenState, GenWhich, Generator};
use ac2_proto::units::{Dbfs, MeasId};
use ac2_proto::{Command, ErrorCode, GenCeilingArgs, ProtoError, ReplyBody};
use common::*;
use std::time::{Duration, Instant};

const T: Duration = Duration::from_secs(5);

/// Shuts `h` down while driving its manual device, whose fades need blocks to end.
fn shut(h: ac2d::Handle, backend: &ac2_audio::FakeBackend) {
    let mut d = driver(backend);
    let stop = std::thread::spawn(move || h.shutdown());
    while !stop.is_finished() {
        d.run_blocks(4);
        std::thread::sleep(Duration::from_millis(1));
    }
    stop.join().unwrap();
}

fn fire_detached(
    c: &mut Client,
    l: Held,
    meas: MeasId,
    detach: Detach,
) -> Result<ReplyBody, ProtoError> {
    c.call(Command::GenFire {
        lease_token: l.token,
        r#gen: GenKey::Meas { meas },
        detach: Some(detach),
    })
}

fn gen_of(c: &mut Client, meas: MeasId) -> Option<GenState> {
    c.state()
        .generator
        .generators
        .into_iter()
        .find(|s| s.key == GenKey::Meas { meas })
}

/// A measurement on output 0 at −20 dBFS, armed by A and fired detached.
fn detached_on_0(r: &mut Rig, detach: Detach) -> (Held, MeasId) {
    let la = acquire(&mut r.a);
    let meas = with_stim(&mut r.a, "main", &noise(-20.0, 0));
    r.a.arm_meas(la.token, meas);
    fire_detached(&mut r.a, la, meas, detach).unwrap();
    (la, meas)
}

/// The generator state once `pred` holds, within a few seconds of wall time.
fn generator_until(c: &mut Client, what: &str, pred: impl Fn(&Generator) -> bool) -> Generator {
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        let g = c.state().generator;
        if pred(&g) {
            return g;
        }
        assert!(Instant::now() < end, "timed out waiting for {what}: {g:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[track_caller]
fn silent(r: &mut Rig) {
    let (p0, _) = r.peaks();
    assert_eq!(p0, f32::NEG_INFINITY);
}

#[test]
fn a_detached_generator_plays_on_after_its_lease_ends_until_stopped() {
    let expiry = Duration::from_millis(600);
    let mut r = start("detach-lease", Some(expiry));
    let (la, meas) = detached_on_0(&mut r, Detach::UntilStopped);
    let s = gen_of(&mut r.a, meas).unwrap();
    assert!(s.firing, "{s:?}");
    assert_eq!(s.detached.map(|d| d.until), Some(None), "{s:?}");
    // The lease that fired it is released, and a while later nothing holds any lease.
    r.a.ok(Command::GenRelease {
        lease_token: la.token,
    });
    std::thread::sleep(expiry * 3);
    let g = r.b.state().generator;
    assert!(g.leases.is_empty(), "{g:?}");
    assert_eq!(
        state_of(&mut r.b, GenKey::Meas { meas }),
        Some((true, true))
    );
    let (r0, _) = r.levels();
    near(r0, -20.0);
    // Another client's stop of it fades it out and disarms it.
    let g = stop(&mut r.b, GenKey::Meas { meas });
    assert!(g.generators.is_empty(), "{g:?}");
    silent(&mut r);
    r.shutdown();
}

#[test]
fn a_detached_generator_for_a_time_is_stopped_by_the_daemon() {
    let mut r = start("detach-for", None);
    let (_la, meas) = detached_on_0(&mut r, Detach::For { ms: 400 });
    let s = gen_of(&mut r.a, meas).unwrap();
    assert!(
        s.detached.is_some_and(|d| d.until.is_some()),
        "its end is stated: {s:?}"
    );
    let g = generator_until(&mut r.b, "the daemon's stop", |g| g.generators.is_empty());
    let last = g.last_action.unwrap();
    assert_eq!(last.action, GenAction::Stop);
    assert_eq!(last.client, None, "the daemon stopped it, no client");
    silent(&mut r);
    r.shutdown();
}

#[test]
fn detach_is_refused_for_an_adhoc_generator_and_a_zero_time() {
    let mut r = start("detach-refused", None);
    let la = acquire(&mut r.a);
    crate::gen_voices::arm(&mut r.a, la, noise(-20.0, 0)).unwrap();
    let e =
        r.a.call(Command::GenFire {
            lease_token: la.token,
            r#gen: GenKey::Adhoc { lease: la.id },
            detach: Some(Detach::UntilStopped),
        })
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    r.a.ok(Command::GenStop {
        which: GenWhich::All,
    });
    // On the other output: the ad-hoc one may still fade out of output 0.
    let meas = with_stim(&mut r.a, "main", &noise(-20.0, 1));
    r.a.arm_meas(la.token, meas);
    let e = fire_detached(&mut r.a, la, meas, Detach::For { ms: 0 }).unwrap_err();
    assert_eq!(e.code, ErrorCode::Invalid, "{e:?}");
    assert_eq!(
        state_of(&mut r.a, GenKey::Meas { meas }),
        Some((true, false))
    );
    r.shutdown();
}

#[test]
fn a_detached_generator_keeps_its_outputs_and_obeys_the_max_level() {
    let mut r = start("detach-owned", None);
    let (_la, meas) = detached_on_0(&mut r, Detach::UntilStopped);
    let key = GenKey::Meas { meas };
    // Its output is owned: another generator on it is refused, naming it.
    let lb = acquire(&mut r.b);
    owned(
        &crate::gen_voices::arm(&mut r.b, lb, noise(-26.0, 0)).unwrap_err(),
        0,
        key,
    );
    // An edit above the maximum level is refused; one within it plays.
    let e = edit_stim(&mut r.b, meas, &noise(-6.0, 0)).unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    edit_stim(&mut r.b, meas, &noise(-26.0, 0)).unwrap();
    r.settle();
    let (r0, _) = r.levels();
    near(r0, -26.0);
    assert!(gen_of(&mut r.b, meas).unwrap().detached.is_some());
    // The maximum lowered below its level stops it.
    r.b.ok(Command::GenCeiling(GenCeilingArgs {
        ceiling: Dbfs(-30.0),
        confirm_raise: false,
    }));
    assert_eq!(state_of(&mut r.b, key), None);
    silent(&mut r);
    r.shutdown();
}

#[test]
fn stop_of_everything_and_a_stream_close_end_a_detached_generator() {
    let mut r = start("detach-stop-all", None);
    let (la, meas) = detached_on_0(&mut r, Detach::UntilStopped);
    r.b.ok(Command::GenStop {
        which: GenWhich::All,
    });
    assert_eq!(state_of(&mut r.b, GenKey::Meas { meas }), None);
    silent(&mut r);
    r.a.arm_meas(la.token, meas);
    fire_detached(&mut r.a, la, meas, Detach::UntilStopped).unwrap();
    r.b.ok(Command::StreamClose);
    let g = r.b.state().generator;
    assert!(g.generators.is_empty(), "{g:?}");
    r.shutdown();
}

#[test]
fn a_session_load_ends_a_detached_generator() {
    let mut r = start("detach-load", None);
    let (_la, _meas) = detached_on_0(&mut r, Detach::UntilStopped);
    call_driving(&mut r.a, &mut r.d, Command::FileNew { discard: true }).unwrap();
    let g = r.a.state().generator;
    assert!(g.generators.is_empty(), "{g:?}");
    r.d = driver(&r.backend);
    r.shutdown();
}

/// Its gate passing (the control loop stopped moving it) fades it out and latches: back
/// to armed with its outputs, silent through the loop's later gate moves, until a new fire.
#[test]
fn a_detached_generator_whose_gate_passed_stays_silent() {
    let mut r = start("detach-trip", None);
    let la = acquire(&mut r.a);
    let meas = with_stim(&mut r.a, "main", &noise(-20.0, 0));
    r.a.arm_meas(la.token, meas);
    r.h.trip_next_fire();
    fire_detached(&mut r.a, la, meas, Detach::UntilStopped).unwrap();
    r.d.run_blocks(1);
    std::thread::sleep(Duration::from_millis(80));
    r.d.run_blocks(1);
    silent(&mut r);
    let s = gen_of(&mut r.a, meas).unwrap();
    assert!(s.armed && !s.firing && s.detached.is_none(), "{s:?}");
    silent(&mut r);
    let lb = acquire(&mut r.b);
    owned(
        &crate::gen_voices::arm(&mut r.b, lb, noise(-26.0, 0)).unwrap_err(),
        0,
        GenKey::Meas { meas },
    );
    fire_detached(&mut r.b, lb, meas, Detach::UntilStopped).unwrap();
    let (r0, _) = r.levels();
    near(r0, -20.0);
    r.shutdown();
}

/// A stream lost and reopened (a device change) disarms a detached generator as any other.
#[test]
fn a_device_change_ends_a_detached_generator() {
    init_log();
    let mut rig_config = manual_rig().config().clone();
    rig_config.faults = vec![ac2_audio::fake::FakeFault::ConfigChange { at_block: 4 }];
    let backend = ac2_audio::FakeBackend::new(rig_config).unwrap();
    let h = ac2d::Daemon::start(steady_config(backend.clone(), inproc("detach-reopen"))).unwrap();
    let mut c = Client::connect(h.context(), h.ctrl_endpoint());
    c.ok(Command::StreamOpen {
        config: stream(true),
    });
    let mut d = driver(&backend);
    let tok = c.acquire();
    let mut config = transfer("main");
    config.stimulus = Some(ac2_proto::model::StimSpec::of(&noise(-20.0, 0)));
    let meas = c.measurement(Command::MeasCreate { config }).id;
    c.arm_meas(tok, meas);
    c.ok(Command::GenFire {
        lease_token: tok,
        r#gen: GenKey::Meas { meas },
        detach: Some(Detach::UntilStopped),
    });
    let epoch = c.state().stream.epoch;
    d.run_blocks(8);
    let deadline = Instant::now() + T;
    let s = loop {
        let s = c.state();
        if s.stream.epoch != epoch {
            break s;
        }
        assert!(Instant::now() < deadline, "the stream did not reopen");
        std::thread::sleep(Duration::from_millis(5));
    };
    assert!(s.generator.generators.is_empty(), "{:?}", s.generator);
    drop(d);
    shut(h, &backend);
}

/// A restarted daemon never resumes it: generators are never kept.
#[test]
fn a_restart_never_resumes_a_detached_generator() {
    let dir = tempfile::tempdir().unwrap();
    let (h, backend) = crate::autosave::start("detach-restart", dir.path(), true);
    let mut c = Client::connect(h.context(), h.ctrl_endpoint());
    c.ok(Command::StreamOpen {
        config: stream(true),
    });
    let tok = c.acquire();
    let mut config = transfer("main");
    config.stimulus = Some(ac2_proto::model::StimSpec::of(&noise(-20.0, 0)));
    let meas = c.measurement(Command::MeasCreate { config }).id;
    c.arm_meas(tok, meas);
    c.ok(Command::GenFire {
        lease_token: tok,
        r#gen: GenKey::Meas { meas },
        detach: Some(Detach::UntilStopped),
    });
    assert!(c.state().generator.firing());
    drop(c);
    shut(h, &backend);
    let (h, _backend) = crate::autosave::start("detach-restart", dir.path(), true);
    let mut c = Client::connect(h.context(), h.ctrl_endpoint());
    let s = c.state();
    assert!(s.generator.generators.is_empty(), "{:?}", s.generator);
    assert!(s.stream.open.is_none(), "{:?}", s.stream);
    h.shutdown();
}
