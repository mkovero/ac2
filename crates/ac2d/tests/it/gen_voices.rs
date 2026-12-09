//! Generators side by side: each measurement's generator, and each lease's ad-hoc one, owns
//! the outputs it plays on; generators on disjoint outputs arm, fire and stop on their own,
//! each under the gate of the lease that fired it. Against the real daemon on a fake rig
//! whose two outputs each loop back to an input of their own.
#![allow(clippy::unwrap_used)]

use std::time::Duration;

use ac2_audio::fake::{FakeDrive, FakePath};
use ac2_audio::{FakeBackend, FakeConfig, FakeDriver};
use ac2_proto::frame::FrameData;
use ac2_proto::model::{
    BandLimit, FilterOrder, GenAction, GenKey, GenWhich, Generator, MeasConfig, MeasKind,
    MeasScope, NoiseColour, Route, SpecResolution, SpectrumConfig, StimSignal, StimSpec, Window,
};
use ac2_proto::units::{Dbfs, Hz, LeaseToken, MeasId};
use ac2_proto::{Command, ErrorCode, ErrorDetail, ProtoError};
use ac2d::{Daemon, Handle};

use crate::common::*;
use crate::stimulus::Meter;

const T: Duration = Duration::from_secs(10);

/// Output 0 loops into input 0, output 1 into input 2.
fn two_loop_rig() -> FakeBackend {
    FakeBackend::new(FakeConfig {
        sample_rate: FS,
        block_frames: BLOCK,
        inputs: 4,
        outputs: 2,
        drive: FakeDrive::Manual,
        seed: 3,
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
    c: Client,
    /// Meters of input 0 (output 0) and input 2 (output 1).
    m: [Meter; 2],
    d: FakeDriver,
}

/// A daemon on [`two_loop_rig`] with a lease expiring after `expiry`, its stream open on
/// inputs 0–2, and an SPL meter on each looped input (measurements 1 and 2).
fn start(name: &str, expiry: Duration) -> Rig {
    init_log();
    let backend = two_loop_rig();
    let mut cfg = config(backend.clone(), inproc(name));
    cfg.lease_expiry = expiry;
    let h = Daemon::start(cfg).unwrap();
    let (mut c, _sub) = connect(&h, &[b"evt"]);
    c.ok(Command::StreamOpen {
        config: ac2_proto::model::StreamConfig {
            input_channels: vec![0, 1, 2],
            ..stream(true)
        },
    });
    for (i, input) in [0, 2].into_iter().enumerate() {
        let id = c
            .measurement(Command::MeasCreate {
                config: spl(&format!("meter {input}"), input),
            })
            .id;
        assert_eq!(id, MeasId(i as u32 + 1));
        c.ok(Command::MeasStart { meas: id });
    }
    let meter = |n: &[u8]| Meter {
        sub: Sub::connect(h.context(), h.data_endpoint(), &[n]),
        seen_end: 0,
    };
    let m = [meter(b"d/1/levels"), meter(b"d/2/levels")];
    let d = driver(&backend);
    Rig { h, c, m, d }
}

impl Rig {
    /// RMS (dBFS) of output `o`'s loop over 0.3 s, after 0.35 s for a fade to end.
    fn rms(&mut self, o: usize) -> f32 {
        let _ = self.m[o].level(&mut self.d, 0.35);
        self.m[o].level(&mut self.d, 0.3).1
    }

    /// Whether output `o`'s loop is silent after a fade's time.
    fn silent(&mut self, o: usize) -> bool {
        let _ = self.m[o].level(&mut self.d, 0.1);
        self.m[o].level(&mut self.d, 0.2).0 == f32::NEG_INFINITY
    }

    fn generator(&mut self) -> Generator {
        self.c.state().generator
    }
}

fn noise(level: f64, outputs: &[u16]) -> StimSpec {
    StimSpec {
        signal: StimSignal::Noise {
            colour: NoiseColour::Pink,
            band: Some(BandLimit {
                highpass: Some(Hz(50.0)),
                lowpass: None,
                order: FilterOrder::Second,
            }),
            level: Dbfs(level),
        },
        routes: outputs.iter().copied().map(Route::unity).collect(),
    }
}

fn sine(hz: f64, level: f64, outputs: &[u16]) -> StimSpec {
    StimSpec {
        signal: StimSignal::Sine {
            freq: Hz(hz),
            on_bin: true,
            level: Dbfs(level),
        },
        routes: outputs.iter().copied().map(Route::unity).collect(),
    }
}

/// A transfer measurement keeping `s` as its stimulus.
fn with_stim(c: &mut Client, name: &str, s: StimSpec) -> MeasId {
    let mut config = transfer(name);
    config.stimulus = Some(s);
    c.measurement(Command::MeasCreate { config }).id
}

fn fire(c: &mut Client, token: LeaseToken, meas: MeasId) -> Result<(), ProtoError> {
    c.call(Command::GenFire {
        lease_token: token,
        r#gen: GenKey::Meas { meas },
    })
    .map(|_| ())
}

fn stop(c: &mut Client, meas: MeasId) {
    c.generator(Command::GenStop {
        which: GenWhich::Gens {
            gens: vec![GenKey::Meas { meas }],
        },
    });
}

#[track_caller]
fn near(rms: f32, level: f32, what: &str) {
    assert!((rms - level).abs() < 1.5, "{what}: {rms} dBFS, not {level}");
}

#[track_caller]
fn owned(e: ProtoError, output: u16, owner: GenKey) {
    assert_eq!(
        (e.code, e.detail),
        (
            ErrorCode::Refused,
            Some(ErrorDetail::OutputOwned { output, owner })
        )
    );
}

/// Two measurements' generators on disjoint outputs fire together, each heard on its own
/// output; stopping one leaves the other playing. A third naming an output one of them
/// owns is refused with its owner named, armed or firing alike.
#[test]
fn generators_on_disjoint_outputs_play_together() {
    let mut r = start("voices-together", Duration::from_secs(60));
    let tok = r.c.acquire();
    let a = with_stim(&mut r.c, "A", noise(-20.0, &[0]));
    let b = with_stim(&mut r.c, "B", noise(-30.0, &[1]));
    let both = with_stim(&mut r.c, "Both", noise(-25.0, &[0, 1]));
    r.c.arm_meas(tok, a);
    let g = r.c.arm_meas(tok, b);
    assert_eq!(g.generators.len(), 2, "{g:?}");
    assert!(g.generators.iter().all(|s| s.armed && !s.firing));

    let e = r.c.call(arm_meas_cmd(tok, both)).unwrap_err();
    assert!(e.msg.contains("A's generator"), "{e:?}");
    owned(e, 0, GenKey::Meas { meas: a });

    fire(&mut r.c, tok, a).unwrap();
    fire(&mut r.c, tok, b).unwrap();
    let g = r.generator();
    assert!(g.generators.iter().all(|s| s.firing), "{g:?}");
    near(r.rms(0), -20.0, "A on output 1");
    near(r.rms(1), -30.0, "B on output 2");
    let e = r.c.call(arm_meas_cmd(tok, both)).unwrap_err();
    owned(e, 0, GenKey::Meas { meas: a });
    // An ad-hoc generator is held to the same claims.
    let e =
        r.c.call(arm_cmd(tok, noise(-20.0, &[1]).settings()))
            .unwrap_err();
    owned(e, 1, GenKey::Meas { meas: b });

    stop(&mut r.c, a);
    assert!(r.silent(0), "A stopped");
    near(r.rms(1), -30.0, "B plays on");
    let g = r.generator();
    assert_eq!(g.generators.len(), 1);
    assert_eq!(g.generators[0].key, GenKey::Meas { meas: b });
    assert_eq!(
        g.last_action.map(|x| (x.action, x.r#gen)),
        Some((GenAction::Stop, Some(GenKey::Meas { meas: a })))
    );

    // A's output is free once A stopped: the ad-hoc generator takes it beside B.
    r.c.arm(tok, noise(-24.0, &[0]).settings());
    r.c.fire_ok(tok);
    near(r.rms(0), -24.0, "ad hoc on output 1");
    near(r.rms(1), -30.0, "B still plays");
    shutdown_driving(r.h, Some(r.d));
}

/// A lease is liveness only: each generator plays under the gate of the lease that fired
/// it. One client's lease expiring fades only the generators it fired, a measurement's back
/// to armed with its outputs still reserved (its client vanished, the arm stays), and the
/// other client's generator plays on.
#[test]
fn slow_a_lease_expiring_trips_only_its_own_generators() {
    let mut r = start("voices-lease", Duration::from_millis(1500));
    let mut y = Client::connect(r.h.context(), r.h.ctrl_endpoint());
    let tok_x = r.c.acquire();
    let tok_y = y.acquire();
    let a = with_stim(&mut r.c, "A", noise(-20.0, &[0]));
    let b = with_stim(&mut r.c, "B", noise(-30.0, &[1]));
    r.c.arm_meas(tok_x, a);
    fire(&mut r.c, tok_x, a).unwrap();
    y.arm_meas(tok_y, b);
    fire(&mut y, tok_y, b).unwrap();
    near(r.rms(0), -20.0, "A");
    near(r.rms(1), -30.0, "B");

    // X stops refreshing; Y keeps its lease alive meanwhile.
    let mut expired = false;
    for _ in 0..40 {
        y.ok(Command::GenRefresh { lease_token: tok_y });
        run(&mut r.d, 0.1);
        std::thread::sleep(Duration::from_millis(100));
        if r.c.state().generator.leases.len() == 1 {
            expired = true;
            break;
        }
    }
    assert!(expired, "X's lease expired");
    y.ok(Command::GenRefresh { lease_token: tok_y });
    assert!(r.silent(0), "A faded out with X's lease");
    near(r.rms(1), -30.0, "B plays on under Y's lease");
    y.ok(Command::GenRefresh { lease_token: tok_y });
    let g = r.generator();
    let ga = g.gen_of(GenKey::Meas { meas: a }).expect("A stays armed");
    assert!(ga.armed && !ga.firing, "{ga:?}");
    let gb = g.gen_of(GenKey::Meas { meas: b }).unwrap();
    assert!(gb.firing, "{gb:?}");
    // A's outputs stay reserved: B cannot take them while A is armed.
    let e = y
        .call(arm_cmd(tok_y, noise(-20.0, &[0]).settings()))
        .unwrap_err();
    owned(e, 0, GenKey::Meas { meas: a });
    // Any client may fire it again under a lease of its own.
    fire(&mut y, tok_y, a).unwrap();
    near(r.rms(0), -20.0, "A fired again under Y's lease");
    y.ok(Command::GenRefresh { lease_token: tok_y });
    shutdown_driving(r.h, Some(r.d));
}

/// A lowered maximum stops the generators above it, armed or firing, and leaves the others
/// playing; a level over the maximum is refused for the generator that names it.
#[test]
fn a_lowered_maximum_stops_only_the_generators_above_it() {
    let mut r = start("voices-ceiling", Duration::from_secs(60));
    let tok = r.c.acquire();
    let a = with_stim(&mut r.c, "A", noise(-16.0, &[0]));
    let b = with_stim(&mut r.c, "B", noise(-30.0, &[1]));
    r.c.arm_meas(tok, a);
    r.c.arm_meas(tok, b);
    fire(&mut r.c, tok, a).unwrap();
    fire(&mut r.c, tok, b).unwrap();
    near(r.rms(1), -30.0, "B");
    r.c.generator(Command::GenCeiling(ac2_proto::GenCeilingArgs {
        ceiling: Dbfs(-20.0),
        confirm_raise: false,
    }));
    let g = r.generator();
    assert!(g.gen_of(GenKey::Meas { meas: a }).is_none(), "{g:?}");
    assert!(g.gen_of(GenKey::Meas { meas: b }).unwrap().firing);
    assert!(r.silent(0), "A stopped");
    near(r.rms(1), -30.0, "B plays on");
    // A's level is above the maximum now: its arm is refused, B's play is untouched.
    let e = r.c.call(arm_meas_cmd(tok, a)).unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    assert!(e.msg.contains("maximum"), "{e:?}");
    assert!(
        r.generator()
            .gen_of(GenKey::Meas { meas: b })
            .unwrap()
            .firing
    );
    shutdown_driving(r.h, Some(r.d));
}

/// A sweep run needs every other generator silent until runs share the rig: refused while
/// one plays, taken once it stopped; meanwhile no other generator arms or fires.
#[test]
fn a_run_waits_for_every_other_generator() {
    let mut r = start("voices-run", Duration::from_secs(60));
    let tok = r.c.acquire();
    let a = with_stim(&mut r.c, "A", noise(-20.0, &[1]));
    let mut req = crate::sweep::request(-20.0);
    req.measurement_inputs = vec![2];
    let s = crate::sweep::create(&mut r.c, "sweep", req);
    r.c.arm_meas(tok, a);
    fire(&mut r.c, tok, a).unwrap();
    crate::sweep::arm(&mut r.c, tok, s);
    let e =
        r.c.call(Command::SweepRun(ac2_proto::SweepRunArgs {
            lease_token: tok,
            meas: s,
            name: None,
        }))
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    assert!(e.msg.contains("A's generator is playing"), "{e:?}");

    stop(&mut r.c, a);
    crate::sweep::start(&mut r.c, tok, s);
    let e = r.c.call(arm_meas_cmd(tok, a)).unwrap_err();
    assert!(e.msg.contains("a sweep is playing"), "{e:?}");
    shutdown_driving(r.h, Some(r.d));
}

/// The spectra read a sine as the tone only while exactly one sine fires: two sines at
/// once leave them none (each still played on its bin), and stopping one gives the tone to
/// the other.
#[test]
fn the_tone_is_the_one_sine_firing() {
    let mut r = start("voices-tone", Duration::from_secs(60));
    let mut spec = Sub::connect(r.h.context(), r.h.data_endpoint(), &[b"d/3/spec"]);
    let sp =
        r.c.measurement(Command::MeasCreate {
            config: MeasConfig {
                scope: MeasScope::Session,
                name: "spectrum".into(),
                kind: MeasKind::Spectrum {
                    config: SpectrumConfig {
                        resolution: SpecResolution::Fixed { fft_len: 4096 },
                        window: Window::Hann,
                        ..SpectrumConfig::on_input(0)
                    },
                },
                stimulus: None,
            },
        })
        .id;
    assert_eq!(sp, MeasId(3));
    r.c.ok(Command::MeasStart { meas: sp });
    let tok = r.c.acquire();
    let a = with_stim(&mut r.c, "A", sine(1000.0, -20.0, &[0]));
    let b = with_stim(&mut r.c, "B", sine(3000.0, -20.0, &[1]));
    r.c.arm_meas(tok, a);
    r.c.arm_meas(tok, b);
    fire(&mut r.c, tok, a).unwrap();
    let g = r.generator();
    assert_eq!(g.bin_lock.len(), 1, "{g:?}");
    assert!(harmonics(&mut r, &mut spec, sp), "one sine: the tone");

    fire(&mut r.c, tok, b).unwrap();
    let g = r.generator();
    assert!(g.bin_lock.is_empty(), "two sines: no tone, {g:?}");
    assert!(g.generators.iter().all(|s| s.played.is_some()), "{g:?}");
    assert!(!harmonics(&mut r, &mut spec, sp), "two sines: no tone");

    stop(&mut r.c, a);
    let g = r.generator();
    assert_eq!(g.bin_lock.len(), 1, "{g:?}");
    assert!(harmonics(&mut r, &mut spec, sp), "B alone: the tone");
    shutdown_driving(r.h, Some(r.d));
}

/// A second of audio, then whether the newest frame of spectrum `meas` reads a tone.
fn harmonics(r: &mut Rig, sub: &mut Sub, meas: MeasId) -> bool {
    run(&mut r.d, 1.0);
    let end = end_sample(&r.d);
    let f = sub
        .frame(T, |f| {
            matches!(&f.data, FrameData::Spec(s) if s.meas == meas)
                && f.stamp.audio_sample.0 + u64::from(FS) / 4 >= end
        })
        .expect("spec frame");
    let FrameData::Spec(s) = f.data else {
        unreachable!()
    };
    s.meta.harmonics.is_some()
}

/// An edit by another client moves that client's lease, never the generator's gate: the
/// editor's lease ending leaves the generator playing under the lease that fired it.
#[test]
fn an_edit_by_another_client_keeps_the_firers_gate() {
    let mut r = start("voices-edit", Duration::from_secs(60));
    let mut y = Client::connect(r.h.context(), r.h.ctrl_endpoint());
    let tok_x = r.c.acquire();
    let tok_y = y.acquire();
    let lease_x = r.c.lease_of(tok_x);
    r.c.arm(tok_x, noise(-20.0, &[0]).settings());
    r.c.fire(tok_x).unwrap();
    near(r.rms(0), -20.0, "X's generator");
    y.generator(settings_cmd(tok_y, lease_x, noise(-26.0, &[0]).settings()));
    let _ = r.rms(0);
    near(r.rms(0), -26.0, "edited by Y");
    y.ok(Command::GenRelease { lease_token: tok_y });
    let g = r.generator();
    let gx = g
        .gen_of(GenKey::Adhoc { lease: lease_x })
        .expect("X's generator");
    assert!(gx.firing, "{gx:?}");
    near(r.rms(0), -26.0, "plays on under X's lease");
    shutdown_driving(r.h, Some(r.d));
}

/// A signal whose peak the output limit would cut is refused at its arm, not at its fire:
/// nothing is armed and its outputs stay free.
#[test]
fn a_peak_over_the_limit_is_refused_at_the_arm() {
    let mut r = start("voices-peak", Duration::from_secs(60));
    r.c.generator(Command::GenCeiling(ac2_proto::GenCeilingArgs {
        ceiling: Dbfs(-10.0),
        confirm_raise: true,
    }));
    let tok = r.c.acquire();
    // Band-limited pink noise peaks up to 6× its RMS: at −10 dBFS that is past full scale.
    let e =
        r.c.call(arm_cmd(tok, noise(-10.0, &[0]).settings()))
            .unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    assert!(r.generator().generators.is_empty());
    let a = with_stim(&mut r.c, "A", noise(-10.0, &[0]));
    let e = r.c.call(arm_meas_cmd(tok, a)).unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    assert!(r.generator().generators.is_empty());
    r.c.arm(tok, noise(-20.0, &[0]).settings());
    shutdown_driving(r.h, Some(r.d));
}
