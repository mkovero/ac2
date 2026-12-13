//! Generators side by side: one per measurement and one ad-hoc per lease, each on the
//! outputs it claims, each under the gate of the lease that fired it, against the real
//! daemon on a rig with output 0 looped to input 0 and output 1 to input 2.
#![allow(clippy::unwrap_used)]

use crate::common;
use crate::stimulus::{Meter, pink};

use ac2_audio::fake::{FakeDrive, FakePath};
use ac2_audio::{FakeBackend, FakeConfig, FakeDriver};
use ac2_proto::model::{
    GenAction, GenKey, GenWhich, Generator, GeneratorSettings, MeasConfig, StimSpec,
};
use ac2_proto::units::{Dbfs, LeaseToken, MeasId, Rev};
use ac2_proto::{Command, ErrorCode, ErrorDetail, GenCeilingArgs, ProtoError, ReplyBody};
use ac2d::{Daemon, Handle};
use common::*;
use std::time::{Duration, Instant};

/// The meter on input 0 (output 0's cable) and on input 2 (output 1's).
const IN0: MeasId = MeasId(1);
const IN2: MeasId = MeasId(2);

fn backend() -> FakeBackend {
    FakeBackend::new(FakeConfig {
        sample_rate: FS,
        block_frames: BLOCK,
        inputs: 4,
        outputs: 2,
        drive: FakeDrive::Manual,
        seed: 7,
        paths: vec![
            FakePath::loopback(0, 0, LOOP_DELAY),
            FakePath::loopback(1, 2, LOOP_DELAY),
        ],
        ..FakeConfig::default()
    })
    .unwrap()
}

struct Rig {
    h: Handle,
    backend: FakeBackend,
    d: FakeDriver,
    a: Client,
    b: Client,
    m0: Meter,
    m2: Meter,
}

/// A held lease: its token and its id.
#[derive(Clone, Copy)]
struct Held {
    token: LeaseToken,
    id: Rev,
}

fn acquire(c: &mut Client) -> Held {
    let l = c.lease(Command::GenAcquire);
    Held {
        token: l.lease_token,
        id: l.lease,
    }
}

/// The daemon with a stream open on inputs 0–2 (output 0 the loopback), a level meter on
/// input 0 and one on input 2, and two clients.
fn start(name: &str, expiry: Option<Duration>) -> Rig {
    init_log();
    let backend = backend();
    let mut cfg = steady_config(backend.clone(), inproc(name));
    if let Some(e) = expiry {
        cfg.lease_expiry = e;
    }
    let h = Daemon::start(cfg).unwrap();
    let (mut a, _sub) = connect(&h, &[b"evt"]);
    let (b, _sub) = connect(&h, &[b"evt"]);
    let mut config = stream(true);
    config.input_channels = vec![0, 1, 2];
    a.ok(Command::StreamOpen { config });
    for (name, input) in [("in 0", 0), ("in 2", 2)] {
        let m = a.measurement(Command::MeasCreate {
            config: spl(name, input),
        });
        a.ok(Command::MeasStart { meas: m.id });
    }
    let meter = |meas: MeasId| Meter {
        sub: Sub::connect(
            h.context(),
            h.data_endpoint(),
            &[format!("d/{}/levels", meas.0).as_bytes()],
        ),
        seen_end: 0,
    };
    let (m0, m2) = (meter(IN0), meter(IN2));
    let d = driver(&backend);
    Rig {
        h,
        backend,
        d,
        a,
        b,
        m0,
        m2,
    }
}

impl Rig {
    /// RMS on input 0 and on input 2 after a fade-in's worth of audio.
    fn levels(&mut self) -> (f32, f32) {
        let _ = self.m0.level(&mut self.d, 0.35);
        let (_, r0) = self.m0.level(&mut self.d, 0.2);
        let _ = self.m2.level(&mut self.d, 0.05);
        let (_, r2) = self.m2.level(&mut self.d, 0.2);
        (r0, r2)
    }

    /// Audio run past a level change, whose ramp the meters would otherwise average in.
    fn settle(&mut self) {
        run(&mut self.d, 1.5);
    }

    /// Peaks on input 0 and input 2 once a fade-out has passed: silence reads −inf.
    fn peaks(&mut self) -> (f32, f32) {
        let _ = self.m0.level(&mut self.d, 0.05);
        let (p0, _) = self.m0.level(&mut self.d, 0.2);
        let _ = self.m2.level(&mut self.d, 0.05);
        let (p2, _) = self.m2.level(&mut self.d, 0.2);
        (p0, p2)
    }

    fn shutdown(mut self) {
        let h = self.h;
        let stop = std::thread::spawn(move || h.shutdown());
        while !stop.is_finished() {
            self.d.run_blocks(4);
            std::thread::sleep(Duration::from_millis(1));
        }
        stop.join().unwrap();
    }
}

fn noise(level: f64, output: u16) -> GeneratorSettings {
    GeneratorSettings {
        outputs: vec![output],
        ..pink(level)
    }
}

fn adhoc(l: Held) -> GenKey {
    GenKey::Adhoc { lease: l.id }
}

fn arm(c: &mut Client, l: Held, s: GeneratorSettings) -> Result<ReplyBody, ProtoError> {
    c.call(arm_cmd(l.token, s))
}

fn fire(c: &mut Client, l: Held, key: GenKey) -> Result<ReplyBody, ProtoError> {
    c.call(Command::GenFire {
        lease_token: l.token,
        r#gen: key,
    })
}

fn arm_fire(c: &mut Client, l: Held, s: GeneratorSettings) {
    arm(c, l, s).unwrap();
    fire(c, l, adhoc(l)).unwrap();
}

fn stop(c: &mut Client, key: GenKey) -> Generator {
    c.generator(Command::GenStop {
        which: GenWhich::Gens { gens: vec![key] },
    })
}

/// A transfer measurement keeping `s` as its stimulus.
fn with_stim(c: &mut Client, name: &str, s: &GeneratorSettings) -> MeasId {
    let mut config = transfer(name);
    config.stimulus = Some(StimSpec::of(s));
    c.measurement(Command::MeasCreate { config }).id
}

fn edit_stim(c: &mut Client, meas: MeasId, s: &GeneratorSettings) -> Result<(), ProtoError> {
    let config = MeasConfig {
        stimulus: Some(StimSpec::of(s)),
        ..c.meas(meas).config
    };
    c.update(meas, config).map(|_| ())
}

fn state_of(c: &mut Client, key: GenKey) -> Option<(bool, bool)> {
    let g = c.state().generator;
    g.generators
        .iter()
        .find(|s| s.key == key)
        .map(|s| (s.armed, s.firing))
}

#[track_caller]
fn near(rms: f32, level: f64) {
    assert!(
        (f64::from(rms) - level).abs() < 1.5,
        "{rms} dBFS, not {level}"
    );
}

#[track_caller]
fn owned(e: &ProtoError, output: u16, owner: GenKey) {
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    assert_eq!(
        e.detail,
        Some(ErrorDetail::OutputOwned { output, owner }),
        "{e:?}"
    );
}

#[test]
fn generators_on_disjoint_outputs_play_together() {
    let mut r = start("voices-together", None);
    let la = acquire(&mut r.a);
    let lb = acquire(&mut r.b);
    arm_fire(&mut r.a, la, noise(-20.0, 0));
    arm_fire(&mut r.b, lb, noise(-26.0, 1));
    let (r0, r2) = r.levels();
    near(r0, -20.0);
    near(r2, -26.0);
    let g = r.a.state().generator;
    assert_eq!(g.generators.iter().filter(|s| s.firing).count(), 2);
    // An output held by one generator is refused to another, naming the holder.
    let e = arm(&mut r.b, lb, noise(-26.0, 0)).unwrap_err();
    owned(&e, 0, adhoc(la));
    let meas = with_stim(&mut r.b, "on 1", &noise(-30.0, 1));
    let e = r.b.call(arm_meas_cmd(lb.token, meas)).unwrap_err();
    owned(&e, 1, adhoc(lb));
    r.shutdown();
}

#[test]
fn acquire_takes_nothing() {
    let mut r = start("voices-acquire", None);
    let la = acquire(&mut r.a);
    arm_fire(&mut r.a, la, noise(-20.0, 0));
    let lb = acquire(&mut r.b);
    assert_ne!(lb.id, la.id);
    assert_eq!(state_of(&mut r.a, adhoc(la)), Some((true, true)));
    let (r0, _) = r.levels();
    near(r0, -20.0);
    // A second acquire by the same client ends its first lease, and only its own.
    let lb2 = acquire(&mut r.b);
    assert_ne!(lb2.id, lb.id);
    let g = r.a.state().generator;
    assert_eq!(g.leases.len(), 2, "{:?}", g.leases);
    assert_eq!(state_of(&mut r.a, adhoc(la)), Some((true, true)));
    r.shutdown();
}

#[test]
fn another_client_stops_edits_and_refires() {
    let mut r = start("voices-other", None);
    let la = acquire(&mut r.a);
    let lb = acquire(&mut r.b);
    let meas = with_stim(&mut r.a, "main", &noise(-20.0, 0));
    r.a.arm_meas(la.token, meas);
    fire(&mut r.a, la, GenKey::Meas { meas }).unwrap();
    let (r0, _) = r.levels();
    near(r0, -20.0);
    // B edits what A fired: the level follows.
    edit_stim(&mut r.b, meas, &noise(-26.0, 0)).unwrap();
    r.settle();
    let (r0, _) = r.levels();
    near(r0, -26.0);
    // B stops it: silent, disarmed, its outputs free.
    let g = stop(&mut r.b, GenKey::Meas { meas });
    assert!(g.generators.is_empty(), "{g:?}");
    let (p0, _) = r.peaks();
    assert_eq!(p0, f32::NEG_INFINITY);
    // B arms and fires it again under its own lease.
    r.b.arm_meas(lb.token, meas);
    fire(&mut r.b, lb, GenKey::Meas { meas }).unwrap();
    let (r0, _) = r.levels();
    near(r0, -26.0);
    r.shutdown();
}

#[test]
fn an_edit_by_another_client_keeps_the_firers_gate() {
    let expiry = Duration::from_millis(600);
    let mut r = start("voices-gate", Some(expiry));
    let la = acquire(&mut r.a);
    let lb = acquire(&mut r.b);
    let meas = with_stim(&mut r.a, "main", &noise(-20.0, 0));
    r.a.arm_meas(la.token, meas);
    fire(&mut r.a, la, GenKey::Meas { meas }).unwrap();
    // B edits and keeps its own lease refreshed; A goes quiet.
    edit_stim(&mut r.b, meas, &noise(-26.0, 0)).unwrap();
    let until = Instant::now() + expiry * 3;
    while Instant::now() < until {
        r.b.ok(Command::GenRefresh {
            lease_token: lb.token,
        });
        std::thread::sleep(Duration::from_millis(100));
    }
    // A's lease ended: what A fired is back to armed, silent.
    assert_eq!(
        state_of(&mut r.b, GenKey::Meas { meas }),
        Some((true, false))
    );
    let (p0, _) = r.peaks();
    assert_eq!(p0, f32::NEG_INFINITY);
    r.shutdown();
}

#[test]
fn slow_a_lease_expiring_trips_only_its_own_generators() {
    let mut r = start("voices-expiry", None);
    let la = acquire(&mut r.a);
    let lb = acquire(&mut r.b);
    arm_fire(&mut r.a, la, noise(-20.0, 0));
    arm_fire(&mut r.b, lb, noise(-26.0, 1));
    let until = Instant::now() + Duration::from_secs(3);
    while Instant::now() < until {
        r.b.ok(Command::GenRefresh {
            lease_token: lb.token,
        });
        std::thread::sleep(Duration::from_millis(200));
    }
    let g = r.b.state().generator;
    assert!(g.leases.iter().all(|l| l.lease != la.id), "{g:?}");
    assert_eq!(state_of(&mut r.b, adhoc(la)), None, "A's ad-hoc ended");
    assert_eq!(state_of(&mut r.b, adhoc(lb)), Some((true, true)));
    let (p0, _) = r.peaks();
    assert_eq!(p0, f32::NEG_INFINITY);
    let (_, r2) = r.levels();
    near(r2, -26.0);
    r.shutdown();
}

#[test]
fn an_adhoc_generator_ends_with_its_lease() {
    let mut r = start("voices-adhoc-end", None);
    let la = acquire(&mut r.a);
    let lb = acquire(&mut r.b);
    arm(&mut r.a, la, noise(-20.0, 0)).unwrap();
    // B fires A's ad-hoc generator: B's gate, A's generator.
    fire(&mut r.b, lb, adhoc(la)).unwrap();
    let (r0, _) = r.levels();
    near(r0, -20.0);
    r.a.generator(Command::GenRelease {
        lease_token: la.token,
    });
    assert_eq!(state_of(&mut r.a, adhoc(la)), None);
    let (p0, _) = r.peaks();
    assert_eq!(p0, f32::NEG_INFINITY);
    // Its output is free again.
    arm_fire(&mut r.b, lb, noise(-26.0, 0));
    r.shutdown();
}

#[test]
fn a_release_fades_what_the_lease_fired_back_to_armed() {
    let mut r = start("voices-release", None);
    let la = acquire(&mut r.a);
    let meas = with_stim(&mut r.a, "main", &noise(-20.0, 0));
    r.a.arm_meas(la.token, meas);
    fire(&mut r.a, la, GenKey::Meas { meas }).unwrap();
    let _ = r.levels();
    let g = r.a.generator(Command::GenRelease {
        lease_token: la.token,
    });
    assert_eq!(
        g.last_action.as_ref().map(|x| x.action),
        Some(GenAction::Release)
    );
    assert_eq!(
        state_of(&mut r.a, GenKey::Meas { meas }),
        Some((true, false))
    );
    let (p0, _) = r.peaks();
    assert_eq!(p0, f32::NEG_INFINITY);
    // Still claimed: another arm on its output is refused, naming it.
    let lb = acquire(&mut r.b);
    owned(
        &arm(&mut r.b, lb, noise(-26.0, 0)).unwrap_err(),
        0,
        GenKey::Meas { meas },
    );
    r.shutdown();
}

#[test]
fn a_lowered_maximum_stops_only_the_generators_above_it() {
    let mut r = start("voices-ceiling", None);
    let la = acquire(&mut r.a);
    let lb = acquire(&mut r.b);
    arm_fire(&mut r.a, la, noise(-20.0, 0));
    arm_fire(&mut r.b, lb, noise(-30.0, 1));
    r.a.ok(Command::GenCeiling(GenCeilingArgs {
        ceiling: Dbfs(-25.0),
        confirm_raise: false,
    }));
    assert_eq!(state_of(&mut r.a, adhoc(la)), None);
    assert_eq!(state_of(&mut r.a, adhoc(lb)), Some((true, true)));
    let (p0, _) = r.peaks();
    assert_eq!(p0, f32::NEG_INFINITY);
    let (_, r2) = r.levels();
    near(r2, -30.0);
    // A raise is refused while anything is armed or firing.
    let e =
        r.a.call(Command::GenCeiling(GenCeilingArgs {
            ceiling: Dbfs(-15.0),
            confirm_raise: true,
        }))
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    r.shutdown();
}

#[test]
fn a_peak_over_the_limit_is_refused_at_the_arm() {
    let mut r = start("voices-peak", None);
    let la = acquire(&mut r.a);
    // At the max level, noise peaks well over the output limit.
    let loud = noise(-10.0, 0);
    let e = arm(&mut r.a, la, loud.clone()).unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    assert!(r.a.state().generator.generators.is_empty());
    // An edit to it while armed is checked the same way.
    arm(&mut r.a, la, noise(-30.0, 0)).unwrap();
    let e = r.a.call(settings_cmd(la.token, la.id, loud)).unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    r.shutdown();
}

#[test]
fn a_run_waits_for_every_other_generator() {
    let mut r = start("voices-run", None);
    let la = acquire(&mut r.a);
    let lb = acquire(&mut r.b);
    let sweep = crate::sweep::create(&mut r.a, "sweep", crate::sweep::request(-30.0));
    arm_fire(&mut r.b, lb, noise(-26.0, 1));
    let e = r.a.call(arm_meas_cmd(la.token, sweep)).unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    stop(&mut r.b, adhoc(lb));
    r.a.arm_meas(la.token, sweep);
    // Armed, the run stops nothing else, but nothing else arms beside it once it plays.
    r.shutdown();
}

#[test]
fn edits_while_firing_take_effect_on_the_claimed_outputs() {
    let mut r = start("voices-edits", None);
    let la = acquire(&mut r.a);
    let lb = acquire(&mut r.b);
    arm_fire(&mut r.a, la, noise(-20.0, 0));
    arm_fire(&mut r.b, lb, noise(-30.0, 1));
    // Level.
    r.a.generator(settings_cmd(la.token, la.id, noise(-24.0, 0)));
    r.settle();
    let (r0, r2) = r.levels();
    near(r0, -24.0);
    near(r2, -30.0);
    // Outputs onto one another generator holds: refused, nothing changed.
    let e =
        r.a.call(settings_cmd(la.token, la.id, noise(-24.0, 1)))
            .unwrap_err();
    owned(&e, 1, adhoc(lb));
    let (r0, r2) = r.levels();
    near(r0, -24.0);
    near(r2, -30.0);
    // Outputs onto one freed by a stop, once its fade has played.
    stop(&mut r.b, adhoc(lb));
    run(&mut r.d, 0.05);
    r.a.generator(settings_cmd(la.token, la.id, noise(-24.0, 1)));
    r.settle();
    let (r0, r2) = r.levels();
    // The old output keeps a residue about 28 dB down after a route move (whole-slot fades
    // of route edits come later); the move itself is what this checks.
    assert!(r0 < r2 - 25.0, "{r0} {r2}");
    near(r2, -24.0);
    r.shutdown();
}

#[test]
fn delete_while_firing_releases_claims() {
    let mut r = start("voices-delete", None);
    let la = acquire(&mut r.a);
    let lb = acquire(&mut r.b);
    let meas = with_stim(&mut r.a, "main", &noise(-20.0, 0));
    r.a.arm_meas(la.token, meas);
    fire(&mut r.a, la, GenKey::Meas { meas }).unwrap();
    let _ = r.levels();
    r.a.ok(Command::MeasDelete {
        meas,
        traces: ac2_proto::model::OwnedTraces::Delete,
    });
    assert_eq!(state_of(&mut r.a, GenKey::Meas { meas }), None);
    let (p0, _) = r.peaks();
    assert_eq!(p0, f32::NEG_INFINITY);
    arm_fire(&mut r.b, lb, noise(-26.0, 0));
    r.shutdown();
}

#[test]
fn a_stream_close_and_reopen_stops_everything_and_frees_every_output() {
    let mut r = start("voices-reopen", None);
    let la = acquire(&mut r.a);
    let lb = acquire(&mut r.b);
    arm_fire(&mut r.a, la, noise(-20.0, 0));
    arm_fire(&mut r.b, lb, noise(-26.0, 1));
    r.a.ok(Command::StreamClose);
    let g = r.a.state().generator;
    assert!(g.generators.is_empty(), "{g:?}");
    assert_eq!(g.leases.len(), 2, "leases stay");
    // No stream: an arm is refused.
    let e = arm(&mut r.a, la, noise(-20.0, 0)).unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    let mut config = stream(true);
    config.input_channels = vec![0, 1, 2];
    r.a.ok(Command::StreamOpen { config });
    arm_fire(&mut r.b, lb, noise(-26.0, 0));
    arm_fire(&mut r.a, la, noise(-20.0, 1));
    r.shutdown();
}

#[test]
fn every_slot_busy_then_one_stopped_arms_again_once_faded() {
    let mut r = start("voices-slots", None);
    let la = acquire(&mut r.a);
    let lb = acquire(&mut r.b);
    arm_fire(&mut r.a, la, noise(-20.0, 0));
    arm_fire(&mut r.b, lb, noise(-26.0, 1));
    // Both slots taken; a stop frees A's output and slot once its fade has played: an arm
    // of another generator there waits for it.
    stop(&mut r.a, adhoc(la));
    let meas = with_stim(&mut r.a, "main", &noise(-22.0, 0));
    call_driving(&mut r.a, &mut r.d, arm_meas_cmd(la.token, meas)).unwrap();
    fire(&mut r.a, la, GenKey::Meas { meas }).unwrap();
    let (r0, r2) = r.levels();
    near(r0, -22.0);
    near(r2, -26.0);
    r.shutdown();
}

/// A slot whose gate passes while it sounds latches silent: the trip ends the lease that
/// fired it and returns its measurement's generator to armed with its claims; a refresh
/// reopens nothing, and only a new fire plays.
#[test]
fn a_tripped_slot_stays_silent_until_a_new_fire() {
    let mut r = start("voices-trip", None);
    let la = acquire(&mut r.a);
    let lb = acquire(&mut r.b);
    let meas = with_stim(&mut r.a, "main", &noise(-20.0, 0));
    r.a.arm_meas(la.token, meas);
    r.h.trip_next_fire();
    fire(&mut r.a, la, GenKey::Meas { meas }).unwrap();
    // The callback takes the fire, then its gate passes.
    r.d.run_blocks(1);
    std::thread::sleep(Duration::from_millis(80));
    r.d.run_blocks(1);
    let (p0, _) = r.peaks();
    assert_eq!(p0, f32::NEG_INFINITY);
    // The trip ended the lease that fired it: its token is stale.
    let e =
        r.a.call(Command::GenRefresh {
            lease_token: la.token,
        })
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::LeaseRequired, "{e:?}");
    assert_eq!(
        state_of(&mut r.a, GenKey::Meas { meas }),
        Some((true, false))
    );
    // Another lease's refresh reopens nothing.
    r.b.ok(Command::GenRefresh {
        lease_token: lb.token,
    });
    let (p0, _) = r.peaks();
    assert_eq!(p0, f32::NEG_INFINITY);
    // Still claimed while armed.
    owned(
        &arm(&mut r.b, lb, noise(-26.0, 0)).unwrap_err(),
        0,
        GenKey::Meas { meas },
    );
    fire(&mut r.b, lb, GenKey::Meas { meas }).unwrap();
    let (r0, _) = r.levels();
    near(r0, -20.0);
    r.shutdown();
}

/// A session load while generators fire ends every generator and every lease: nothing is
/// armed after it, and every output is free.
#[test]
fn a_session_load_while_firing_ends_every_generator_and_lease() {
    let mut r = start("voices-load", None);
    let la = acquire(&mut r.a);
    let lb = acquire(&mut r.b);
    let meas = with_stim(&mut r.a, "main", &noise(-20.0, 0));
    r.a.arm_meas(la.token, meas);
    fire(&mut r.a, la, GenKey::Meas { meas }).unwrap();
    arm_fire(&mut r.b, lb, noise(-26.0, 1));
    let (r0, r2) = r.levels();
    near(r0, -20.0);
    near(r2, -26.0);
    call_driving(&mut r.a, &mut r.d, Command::FileNew { discard: true }).unwrap();
    let g = r.a.state().generator;
    assert!(g.generators.is_empty(), "{g:?}");
    assert!(g.leases.is_empty(), "{g:?}");
    // The stream reopened: its new device run from here. The meters went with the
    // session.
    r.d = driver(&r.backend);
    let la = acquire(&mut r.a);
    arm_fire(&mut r.a, la, noise(-26.0, 0));
    r.shutdown();
}
