//! The max level at run time (`gen.max_level`) on the fake rig: lowering applies at once and
//! stops what plays above it (silence observed on the loopback), raising needs the level
//! twice and every client's generator silent, a viewer cannot change it, every client sees
//! the change and who made it. What is stored: [`super::max_level_stored`].
#![allow(clippy::unwrap_used)]

use crate::common;
use ac2_proto::GenMaxLevelArgs;

use std::time::Duration;

use ac2_audio::FakeDriver;
use ac2_proto::frame::FrameData;
use ac2_proto::model::{GenAction, Generator, GeneratorSettings, Signal};
use ac2_proto::units::{Dbfs, Hz, MeasId, RequestId};
use ac2_proto::{Change, Command, ErrorCode, Request};
use ac2_zmq::{AuthorizedKeys, Context, CurveClient, KeyPair};
use ac2d::{Daemon, NetworkSecurity};
use common::*;

const T: Duration = Duration::from_secs(5);

pub(super) fn hello(c: &mut Client) -> String {
    c.welcome(Command::Hello {
        client: "test".into(),
    })
    .client_id
    .0
}

pub(super) fn white(level: f64) -> GeneratorSettings {
    GeneratorSettings {
        signal: Signal::White,
        level: Dbfs(level),
        band: None,
        outputs: vec![0],
    }
}

fn set(c: &mut Client, dbfs: f64, confirm: Option<f64>) -> Result<Generator, ErrorCode> {
    c.call(Command::GenMaxLevel(GenMaxLevelArgs {
        max_level: Dbfs(dbfs),
        confirm: confirm.map(Dbfs),
    }))
    .map(|r| r.generator())
    .map_err(|e| e.code)
}

/// The level set to `dbfs`, given twice as a raise needs.
pub(super) fn max_level_cmd(dbfs: f64) -> Command {
    Command::GenMaxLevel(GenMaxLevelArgs {
        max_level: Dbfs(dbfs),
        confirm: Some(Dbfs(dbfs)),
    })
}

/// Lowers it: the level once.
pub(super) fn lower(c: &mut Client, dbfs: f64) -> Result<Generator, ErrorCode> {
    set(c, dbfs, None)
}

/// Raises it: the level twice.
pub(super) fn raise(c: &mut Client, dbfs: f64) -> Result<Generator, ErrorCode> {
    set(c, dbfs, Some(dbfs))
}

/// Who set it last, as the state names them.
pub(super) fn set_by(c: &mut Client) -> Option<String> {
    c.state().generator.max_level_by.map(|b| b.name)
}

/// Loopback input meter: a levels subscription that remembers how far it has read.
struct Meter {
    sub: Sub,
    seen_end: u64,
}

impl Meter {
    fn next(&mut self) -> f32 {
        let f = self
            .sub
            .frame(T, |f| matches!(f.data, FrameData::Levels(_)))
            .expect("levels frame");
        let FrameData::Levels(l) = &f.data else {
            unreachable!()
        };
        self.seen_end = f.stamp.audio_sample.0 + 1;
        l.peak[0]
    }

    /// Runs `seconds` of audio; the loopback input's sample peak (dBFS) over exactly that
    /// span.
    fn peak(&mut self, d: &mut FakeDriver, seconds: f64) -> f32 {
        let before = end_sample(d);
        while self.seen_end < before {
            self.next();
        }
        run(d, seconds);
        let end = end_sample(d);
        let mut peak = f32::NEG_INFINITY;
        while self.seen_end < end {
            peak = peak.max(self.next());
        }
        peak
    }
}

#[test]
fn lowering_applies_at_once_raising_needs_the_level_twice_and_silence() {
    init_log();
    let backend = manual_rig();
    let h = Daemon::start(config(backend.clone(), inproc("max-level"))).unwrap();
    let (mut a, events) = connect(&h, &[b"evt"]);
    let mut m = Meter {
        sub: Sub::connect(h.context(), h.data_endpoint(), &[b"d/1/levels"]),
        seen_end: 0,
    };
    let mut b = Client::connect(h.context(), h.ctrl_endpoint());
    hello(&mut a);
    let id_b = hello(&mut b);
    let g = a.state().generator;
    assert_eq!((g.max_level, g.max_level_by), (Dbfs(-10.0), None));

    a.ok(Command::StreamOpen {
        config: stream(false),
    });
    a.ok(Command::MeasCreate {
        config: spl("loopback", 0),
    });
    a.ok(Command::MeasStart { meas: MeasId(1) });
    let tok = a.acquire();
    a.arm_fire(tok, white(-20.0));
    let mut d = driver(&backend);
    let peak = m.peak(&mut d, 0.3);
    assert!(peak > -20.0, "playing: {peak}");

    // Above full scale, or no number: never.
    for bad in [0.1, 3.0, f64::NAN, f64::INFINITY] {
        assert_eq!(raise(&mut b, bad), Err(ErrorCode::Invalid), "{bad}");
    }

    // B (no lease) lowers it to −15: the stimulus at −20 carries on.
    let g = lower(&mut b, -15.0).unwrap();
    assert_eq!(g.max_level, Dbfs(-15.0));
    assert!(g.firing(), "below the new maximum: untouched");
    let peak = m.peak(&mut d, 0.2);
    assert!(peak > -20.0, "still playing: {peak}");

    // Lowered below the stimulus: stopped and disarmed at once, the output silent.
    let g = lower(&mut b, -30.0).unwrap();
    assert_eq!(g.max_level, Dbfs(-30.0));
    assert!(!g.armed() && !g.firing());
    let audit = g.last_action.unwrap();
    assert_eq!(
        (audit.action, audit.client.map(|c| c.0)),
        (GenAction::MaxLevelLowered, Some(id_b.clone()))
    );
    // The stop came first, in its own event naming the same client.
    events
        .event(T, |e| {
            matches!(&e.change, Change::Generator(g)
                if g.last_action.as_ref().is_some_and(|x| x.action == GenAction::Stop))
        })
        .expect("stop event");
    // A's mirror sees the new maximum (every client does).
    let ev = events
        .event(
            T,
            |e| matches!(&e.change, Change::Generator(g) if g.max_level == Dbfs(-30.0)),
        )
        .expect("max level event");
    let Change::Generator(g) = ev.change else {
        unreachable!()
    };
    let by = g.max_level_by.unwrap();
    assert_eq!(by.client.map(|c| c.0), Some(id_b.clone()));
    assert!(by.name.starts_with("test on "), "{}", by.name);
    let _fade = m.peak(&mut d, 0.05);
    let peak = m.peak(&mut d, 0.2);
    assert_eq!(peak, f32::NEG_INFINITY, "silent after the lowering");
    // Requests above it are refused from now on.
    let e = a.try_arm_fire(tok, white(-20.0)).unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused);

    // Raising: refused while another client's generator is armed, then without the level
    // again, or with another level.
    a.arm(tok, white(-35.0));
    assert_eq!(raise(&mut b, -20.0), Err(ErrorCode::Refused));
    a.ok(Command::GenStop {
        which: ac2_proto::model::GenWhich::All,
    });
    assert_eq!(set(&mut b, -20.0, None), Err(ErrorCode::Refused));
    assert_eq!(set(&mut b, -20.0, Some(-2.0)), Err(ErrorCode::Refused));
    assert_eq!(set(&mut b, -20.0, Some(-20.1)), Err(ErrorCode::Refused));
    assert_eq!(
        b.state().generator.max_level,
        Dbfs(-30.0),
        "nothing changed"
    );
    let g = raise(&mut b, -20.0).unwrap();
    assert_eq!(g.max_level, Dbfs(-20.0));
    let audit = g.last_action.unwrap();
    assert_eq!(
        (audit.action, audit.client.map(|c| c.0)),
        (GenAction::MaxLevelRaised, Some(id_b))
    );
    a.arm_fire(tok, white(-25.0));
    let _fade = m.peak(&mut d, 0.1);
    let peak = m.peak(&mut d, 0.2);
    assert!(peak > -25.0, "plays again under the raised maximum: {peak}");
    a.ok(Command::GenStop {
        which: ac2_proto::model::GenWhich::All,
    });
    drop(h);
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

/// The output's own sample limit follows the level on the open stream: down with a lowering
/// and up with a raise, with no reopen.
#[test]
fn the_open_streams_limit_follows_the_level() {
    init_log();
    let backend = manual_rig();
    let h = Daemon::start(hardware_config(backend.clone(), inproc("max-level-open"))).unwrap();
    let (mut a, _) = connect(&h, &[b"evt"]);
    let mut m = Meter {
        sub: Sub::connect(h.context(), h.data_endpoint(), &[b"d/1/levels"]),
        seen_end: 0,
    };
    hello(&mut a);
    a.ok(Command::StreamOpen {
        config: stream(false),
    });
    let epoch = a.state().stream.epoch;
    a.ok(Command::MeasCreate {
        config: spl("loopback", 0),
    });
    a.ok(Command::MeasStart { meas: MeasId(1) });
    let tok = a.acquire();
    let mut d = driver(&backend);
    // Opened at −50 dBFS: a sine at −25 is refused, and plays whole once the level is there
    // (its peak is −25 dBFS, above the peak limit of the level the stream opened with).
    assert!(a.try_arm_fire(tok, sine(-25.0)).is_err());
    raise(&mut a, -20.0).unwrap();
    assert_eq!(a.state().stream.epoch, epoch, "the stream stays open");
    a.arm_fire(tok, sine(-25.0));
    let _fade_in = m.peak(&mut d, 0.1);
    let peak = m.peak(&mut d, 0.3);
    assert!((peak - -25.0).abs() < 0.3, "not limited: {peak}");
    assert_eq!(a.state().generator.limited, 0);
    lower(&mut a, -50.0).unwrap();
    let _fade = m.peak(&mut d, 0.05);
    assert_eq!(m.peak(&mut d, 0.2), f32::NEG_INFINITY);
    assert!(a.try_arm_fire(tok, sine(-25.0)).is_err());
    h.shutdown();
}

/// A stimulus stopped but still fading sounds: no raise until it is silent.
#[test]
fn a_raise_waits_for_a_fade() {
    init_log();
    let backend = manual_rig();
    let h = Daemon::start(config(backend.clone(), inproc("max-level-fade"))).unwrap();
    let (mut a, _) = connect(&h, &[b"evt"]);
    hello(&mut a);
    a.ok(Command::StreamOpen {
        config: stream(false),
    });
    let tok = a.acquire();
    a.arm_fire(tok, white(-20.0));
    let mut d = driver(&backend);
    run(&mut d, 0.1);
    a.ok(Command::GenStop {
        which: ac2_proto::model::GenWhich::All,
    });
    assert!(!a.state().generator.armed_or_firing());
    // No audio has run since the stop: the fade has not.
    assert_eq!(raise(&mut a, -6.0), Err(ErrorCode::Refused));
    run(&mut d, 0.3);
    let deadline = std::time::Instant::now() + T;
    while raise(&mut a, -6.0).is_err() {
        assert!(std::time::Instant::now() < deadline, "never silent");
        run(&mut d, 0.05);
    }
    h.shutdown();
}

/// A loopback detection sounds too: no raise while its burst plays, and a lowering below
/// its level cuts it.
#[test]
fn a_detection_holds_a_raise_and_is_cut_by_a_lowering() {
    init_log();
    let h = Daemon::start(config(realtime_rig(), inproc("max-level-detect"))).unwrap();
    let (mut a, _) = connect(&h, &[b"evt"]);
    let mut b = Client::connect(h.context(), h.ctrl_endpoint());
    hello(&mut a);
    hello(&mut b);
    let tok = a.acquire();
    let detect = |c: &mut Client| {
        let id = c.next_id();
        c.send(&Request::new(
            id,
            Command::StreamDetectLoopback {
                lease_token: tok,
                backend: ac2_proto::model::BackendKind::Fake,
                input_device: ac2_proto::model::DeviceId(ac2_audio::fake::FAKE_DEVICE_ID.into()),
                output_device: ac2_proto::model::DeviceId(ac2_audio::fake::FAKE_DEVICE_ID.into()),
                output: 0,
                level: Dbfs(-30.0),
            },
        ));
        id
    };
    let id = detect(&mut a);
    let deadline = std::time::Instant::now() + T;
    while !b.state().generator.detecting {
        assert!(std::time::Instant::now() < deadline, "never began");
    }
    assert_eq!(raise(&mut b, -6.0), Err(ErrorCode::Refused));
    // Within the new level it plays on; below it, it is cut.
    lower(&mut b, -30.0).unwrap();
    assert!(b.state().generator.detecting);
    lower(&mut b, -31.0).unwrap();
    assert!(!b.state().generator.detecting);
    let r = a.recv(T).expect("the detection's reply");
    assert_eq!(r.id, id);
    assert!(r.result.unwrap_err().msg.contains("cut"));
    h.shutdown();
}

/// A sweep played out is still a run until its analysis is in: no raise meanwhile, with its
/// generator disarmed and the output long silent.
#[test]
fn slow_a_run_being_analysed_holds_a_raise() {
    use crate::sweep::{arm, create, request, run_until, setup, start};
    use ac2_proto::model::{EssSpec, SweepStatus};

    let (h, _b, mut c, sub, ka, mut d, token) = setup();
    let mut config = request(-30.0);
    // Long enough that its analysis outlasts the fade and the commands below.
    config.sweep = EssSpec::with_fades(Hz(20.0), Hz(20_000.0), ac2_proto::units::Seconds(20.0));
    let meas = create(&mut c, "Rack L", config);
    for _ in 0..5 {
        arm(&mut c, token, meas);
        let r = start(&mut c, token, meas);
        run_until(&mut d, &mut c, &sub, &ka, token, |x| {
            x.id == r.id && x.status == SweepStatus::Analysing
        });
        run(&mut d, 0.1);
        let raised = raise(&mut c, -6.0);
        let after = c.state();
        assert!(!after.generator.armed_or_firing());
        if after.sweep.is_some_and(|x| x.active()) {
            assert_eq!(raised, Err(ErrorCode::Refused), "raised during the run");
            h.shutdown();
            return;
        }
        // The analysis was in before the raise came: nothing was tried.
        lower(&mut c, -10.0).unwrap();
    }
    panic!("no analysis outlasted the raise");
}

/// Over the network: an operator's key changes the level and is named as the authorized
/// list names it, a viewer is refused, and an unknown key reaches nothing.
#[test]
fn a_viewer_and_an_unknown_key_cannot_change_it() {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let [laptop, phone, stranger] = std::array::from_fn(|_| KeyPair::generate().unwrap());
    let mut keys = AuthorizedKeys::new();
    for (name, key, role) in [
        ("laptop", &laptop, ac2_zmq::Role::Operator),
        ("phone", &phone, ac2_zmq::Role::Viewer),
    ] {
        keys.insert(name, key.public, role).unwrap();
    }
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
    let over = |keys: KeyPair| {
        Client::connect_with(&ctx, ep.as_str(), Some(&CurveClient { keys, server_key }))
    };

    let intruder = over(stranger);
    intruder.offer(&Request::new(RequestId(1), max_level_cmd(-3.0)));
    assert!(intruder.recv(Duration::from_millis(1500)).is_none());

    let mut viewer = over(phone);
    hello(&mut viewer);
    assert_eq!(raise(&mut viewer, -3.0), Err(ErrorCode::Refused));
    assert_eq!(lower(&mut viewer, -40.0), Err(ErrorCode::Refused));
    let mut local = Client::connect(h.context(), h.ctrl_endpoint());
    hello(&mut local);
    let g = local.state().generator;
    assert_eq!((g.max_level, g.max_level_by), (Dbfs(-10.0), None));

    let mut c = over(laptop);
    hello(&mut c);
    raise(&mut c, -3.0).unwrap();
    assert_eq!(local.state().generator.max_level, Dbfs(-3.0));
    assert_eq!(set_by(&mut local).as_deref(), Some("laptop"));
    h.shutdown();
}
