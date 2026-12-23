//! A shared sample clock stated by the operator (`rig.shared_clock`), between two in-process
//! daemons on fake devices: the pair reads *shared clock* at once, whatever its timing
//! evidence says, nothing is tracked, a transfer function across the rigs runs without a
//! minute of measuring, and taken back the relation is measured again.
#![allow(clippy::unwrap_used)]

use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::time::{Duration, Instant};

use ac2_proto::Command;
use ac2_proto::model::{
    CantTellReason, CrossRigTransfer, CrossTfState, MeasConfig, MeasKind, PeerRelation,
    REMOTE_BASE, RelockOutcome, RemoteInput, RemoteLink, RemoteRig, RigPeer, StopWhy, StreamConfig,
    SystemClock, TransferConfig,
};
use ac2_proto::units::RigId;
use ac2_zmq::{Context, KeyPair};

use crate::common::*;
use crate::remote_inputs::{Net, client, remote, rig_with_clock};

const T: Duration = Duration::from_secs(20);
const SYNCED: SystemClock = SystemClock::Synced { maxerror_us: 100 };

struct Pair {
    _dir: tempfile::TempDir,
    a: ac2d::Handle,
    b: ac2d::Handle,
    ca: Client,
    cb: Client,
    b_id: RigId,
    /// When A took B's input.
    a0: Instant,
}

/// Rig A takes rig B's input 1 as remote slot 0, B's system clock stated as `b_system`.
fn pair(b_system: SystemClock) -> Pair {
    pair_on(b_system, realtime_rig())
}

/// [`pair`], B's interface `b_device`.
fn pair_on(b_system: SystemClock, b_device: ac2_audio::FakeBackend) -> Pair {
    pair_via(b_system, b_device, str::to_owned)
}

/// [`pair_on`], A reaching B's ctrl endpoint at what `route` makes of it.
fn pair_via(
    b_system: SystemClock,
    b_device: ac2_audio::FakeBackend,
    route: impl FnOnce(&str) -> String,
) -> Pair {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let app = KeyPair::generate().unwrap();
    let a_keys = KeyPair::generate().unwrap();
    let b = rig_with_clock(
        dir.path(),
        "rig-b",
        &app,
        None,
        None,
        Net::Any,
        b_device,
        b_system,
    );
    let a = rig_with_clock(
        dir.path(),
        "rig-a",
        &app,
        Some(&a_keys),
        None,
        Net::Any,
        realtime_rig(),
        SYNCED,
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
            ctrl: route(&net_endpoints(&b).0),
            key: b.server_public_key().unwrap().to_z85(),
            shared_clock: false,
        },
    });
    ca.ok(Command::StreamOpen {
        config: StreamConfig {
            input_channels: vec![0, REMOTE_BASE],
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
        a0: Instant::now(),
    }
}

/// Polls A's view of B until `pred` holds, within [`T`].
fn until(c: &mut Client, what: &str, mut pred: impl FnMut(&RemoteRig) -> bool) -> RemoteRig {
    let t0 = Instant::now();
    loop {
        let r = remote(c).rigs.into_iter().next();
        if let Some(r) = r.filter(|r| pred(r)) {
            return r;
        }
        assert!(t0.elapsed() < T, "{what}: {:#?}", remote(c));
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Waits for the transfer function across the rigs to average.
fn runs(c: &mut Client, meas: ac2_proto::units::MeasId) {
    let t0 = Instant::now();
    loop {
        let x = remote(c).transfers.into_iter().find(|x| x.meas == meas);
        if x.as_ref().is_some_and(|x| x.state == CrossTfState::Running) {
            return;
        }
        assert!(t0.elapsed() < T, "transfer across: {x:#?}");
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn state(p: &mut Pair, shared: bool) {
    p.ca.ok(Command::RigSharedClock {
        rig_id: p.b_id,
        shared,
    });
}

/// Within the first minute the measured relation can only be *measuring*, and a transfer
/// function across the rigs waits; stated, the pair reads *shared clock* at once, the
/// transfer function runs, and no servo is started. Taken back, the relation is measured
/// again from the start.
#[test]
fn slow_a_stated_shared_clock_is_neither_measured_nor_gated() {
    let mut p = pair(SYNCED);
    until(&mut p.ca, "audio from B", |r| {
        r.clock.relation == PeerRelation::Measuring
    });
    let m = p.ca.measurement(Command::MeasCreate {
        config: MeasConfig {
            kind: MeasKind::Transfer {
                config: TransferConfig::with_inputs(0, REMOTE_BASE),
            },
            ..transfer("across")
        },
    });
    p.ca.ok(Command::MeasStart { meas: m.id });
    state(&mut p, true);
    let r = until(&mut p.ca, "stated", |r| {
        r.clock.relation == PeerRelation::SharedClock
    });
    assert_eq!(r.clock.tracking, None);
    runs(&mut p.ca, m.id);
    // Running before a measured relation could have agreed: nothing waited on timing.
    assert!(
        p.a0.elapsed() < Duration::from_secs(55),
        "{:?}",
        p.a0.elapsed()
    );
    let st = remote(&mut p.ca);
    assert!(st.peers[0].shared_clock);
    let r = &st.rigs[0];
    assert_eq!(r.clock.relation, PeerRelation::SharedClock);
    assert_eq!(r.clock.tracking, None, "no servo for a stated pair");

    state(&mut p, false);
    let r = until(&mut p.ca, "measured again", |r| {
        r.clock.relation != PeerRelation::SharedClock
    });
    assert!(
        matches!(
            r.clock.relation,
            PeerRelation::Measuring | PeerRelation::CantTell { .. }
        ),
        "{r:#?}"
    );
    assert_eq!(r.clock.tracking, None);
    p.a.shutdown();
    p.b.shutdown();
}

/// A source whose system time is not synced cannot be judged: *can't tell*. Stated, the
/// pair reads *shared clock* and a transfer function across it averages; taken back,
/// *can't tell* again.
#[test]
fn a_stated_shared_clock_outweighs_an_unsynced_system_clock() {
    let unsynced = SystemClock::Unsynced {
        maxerror_us: 16_000_000,
    };
    let mut p = pair(unsynced);
    let unsynced_reason = |r: &RemoteRig| {
        matches!(
            r.clock.relation,
            PeerRelation::CantTell {
                reason: CantTellReason::SystemClockUnsynced { .. }
            }
        )
    };
    until(&mut p.ca, "unsynced", unsynced_reason);
    let m = p.ca.measurement(Command::MeasCreate {
        config: MeasConfig {
            kind: MeasKind::Transfer {
                config: TransferConfig::with_inputs(0, REMOTE_BASE),
            },
            ..transfer("across")
        },
    });
    p.ca.ok(Command::MeasStart { meas: m.id });
    state(&mut p, true);
    let r = until(&mut p.ca, "stated", |r| {
        r.clock.relation == PeerRelation::SharedClock
    });
    assert_eq!(r.clock.tracking, None);
    // Placed on arrival, the source's system time being no reference: it averages all the
    // same.
    runs(&mut p.ca, m.id);
    state(&mut p, false);
    until(&mut p.ca, "unsynced again", unsynced_reason);
    p.a.shutdown();
    p.b.shutdown();
}

/// The transfer function across the rigs once `want` holds of it.
fn across_when(
    c: &mut Client,
    meas: ac2_proto::units::MeasId,
    what: &str,
    want: impl Fn(&CrossRigTransfer) -> bool,
) -> CrossRigTransfer {
    let t0 = Instant::now();
    loop {
        let x = remote(c).transfers.into_iter().find(|x| x.meas == meas);
        if let Some(x) = x.clone().filter(|x| want(x)) {
            return x;
        }
        assert!(t0.elapsed() < T, "{what}: {x:#?}");
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn start_across(p: &mut Pair) -> ac2_proto::units::MeasId {
    let m = p.ca.measurement(Command::MeasCreate {
        config: MeasConfig {
            kind: MeasKind::Transfer {
                config: TransferConfig::with_inputs(0, REMOTE_BASE),
            },
            ..transfer("across")
        },
    });
    p.ca.ok(Command::MeasStart { meas: m.id });
    m.id
}

/// The other rig vanishes: once the link is given up, nothing it said before stands. The
/// relation cannot be told for want of a link, even stated, no input averages and the
/// transfer function stops.
#[test]
fn slow_a_vanished_rig_is_not_said_to_agree_or_average() {
    let mut p = pair(SYNCED);
    state(&mut p, true);
    let m = start_across(&mut p);
    runs(&mut p.ca, m);
    assert!(remote(&mut p.ca).inputs[0].averages);
    p.b.shutdown();
    let r = until(&mut p.ca, "the link given up", |r| r.link != RemoteLink::Up);
    assert_eq!(
        r.clock.relation,
        PeerRelation::CantTell {
            reason: CantTellReason::LinkDown
        }
    );
    assert!(!remote(&mut p.ca).inputs[0].averages);
    across_when(&mut p.ca, m, "stopped", |x| {
        matches!(
            x.state,
            CrossTfState::Stopped {
                why: StopWhy::CantTell,
                ..
            }
        )
    });
    p.a.shutdown();
}

/// A relay in front of a rig's ctrl and data ports whose ctrl side can be told to pass
/// nothing on, its connections left open, or to drop them.
#[derive(Clone, Default)]
struct Relay {
    quiet: Arc<AtomicBool>,
    drops: Arc<AtomicU32>,
}

impl Relay {
    /// Relays to the rig at `ctrl`; the ctrl endpoint to reach it by.
    fn to(&self, ctrl: &str) -> String {
        let port: u16 = ctrl.rsplit(':').next().unwrap().parse().unwrap();
        // The data port is the one after the ctrl port.
        let (c, d) = (0..100)
            .find_map(|_| {
                let c = TcpListener::bind("127.0.0.1:0").unwrap();
                let next = c.local_addr().unwrap().port().checked_add(1)?;
                Some((c, TcpListener::bind(("127.0.0.1", next)).ok()?))
            })
            .unwrap();
        let at = c.local_addr().unwrap().port();
        self.clone().listen(c, port, true);
        self.clone().listen(d, port + 1, false);
        format!("tcp://127.0.0.1:{at}")
    }

    fn listen(self, l: TcpListener, port: u16, ctrl: bool) {
        std::thread::spawn(move || {
            for near in l.incoming().map_while(Result::ok) {
                let Ok(far) = TcpStream::connect(("127.0.0.1", port)) else {
                    continue;
                };
                let (n, f) = (near.try_clone().unwrap(), far.try_clone().unwrap());
                let (a, b) = (self.clone(), self.clone());
                std::thread::spawn(move || a.pass(near, far, ctrl));
                std::thread::spawn(move || b.pass(f, n, ctrl));
            }
        });
    }

    fn pass(&self, mut from: TcpStream, mut to: TcpStream, ctrl: bool) {
        let born = self.drops.load(Relaxed);
        from.set_read_timeout(Some(Duration::from_millis(20)))
            .unwrap();
        let mut buf = vec![0; 65536];
        loop {
            if ctrl && self.drops.load(Relaxed) != born {
                break;
            }
            if ctrl && self.quiet.load(Relaxed) {
                std::thread::sleep(Duration::from_millis(20));
                continue;
            }
            match from.read(&mut buf) {
                Ok(0) => break,
                Ok(n) if to.write_all(&buf[..n]).is_ok() => {}
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                _ => break,
            }
        }
        let _ = from.shutdown(Shutdown::Both);
        let _ = to.shutdown(Shutdown::Both);
    }
}

/// A stated pair whose control connection goes quiet past the time the link is given up, then
/// starts over: the audio has a connection of its own and arrives whole, so the transfer
/// function averages on and asks for no delay.
#[test]
fn slow_a_quiet_control_connection_stops_no_averaging() {
    let relay = Relay::default();
    let mut p = pair_via(SYNCED, realtime_rig(), |ctrl| relay.to(ctrl));
    state(&mut p, true);
    let m = start_across(&mut p);
    runs(&mut p.ca, m);
    let averages_on = |c: &mut Client, during: &str| {
        let r = remote(c);
        let x = r.transfers.iter().find(|x| x.meas == m).unwrap();
        assert_eq!(x.state, CrossTfState::Running, "{during}: {r:#?}");
        assert_eq!(x.relock, None, "{during}");
        assert_eq!(r.rigs[0].clock.relation, PeerRelation::SharedClock);
        assert!(r.inputs[0].averages, "{during}");
        r.rigs[0].link.clone()
    };
    relay.quiet.store(true, Relaxed);
    let t0 = Instant::now();
    let mut down = None;
    // Well past the link given up.
    while down.is_none_or(|t: Instant| t.elapsed() < Duration::from_secs(3)) {
        if averages_on(&mut p.ca, "quiet") != RemoteLink::Up {
            down.get_or_insert_with(Instant::now);
        }
        assert!(t0.elapsed() < T, "the link was never given up");
        std::thread::sleep(Duration::from_millis(100));
    }
    // The held connection dropped, a new one answers.
    relay.drops.fetch_add(1, Relaxed);
    relay.quiet.store(false, Relaxed);
    let t0 = Instant::now();
    while averages_on(&mut p.ca, "starting over") != RemoteLink::Up {
        assert!(t0.elapsed() < T, "the link never came back");
        std::thread::sleep(Duration::from_millis(100));
    }
    p.a.shutdown();
    p.b.shutdown();
}

/// A pair nobody states a shared clock of, its control connection quiet while its audio
/// arrives: what the other rig last said of its clock counts for a minute, then nothing is
/// told of the pair until it answers again.
#[test]
fn slow_an_unstated_pairs_quiet_rig_is_not_trusted_for_long() {
    let relay = Relay::default();
    let mut p = pair_via(SYNCED, realtime_rig(), |ctrl| relay.to(ctrl));
    let unheard = |r: &RemoteRig| {
        r.clock.relation
            == PeerRelation::CantTell {
                reason: CantTellReason::LinkDown,
            }
    };
    until(&mut p.ca, "audio", |r| {
        r.bytes_per_s > 0.0 && matches!(r.clock.relation, PeerRelation::Measuring)
    });
    relay.quiet.store(true, Relaxed);
    let t0 = Instant::now();
    loop {
        let r = remote(&mut p.ca).rigs.remove(0);
        assert!(r.bytes_per_s > 0.0, "its audio stopped: {r:#?}");
        if unheard(&r) {
            break;
        }
        assert!(t0.elapsed() < Duration::from_secs(75), "{r:#?}");
        std::thread::sleep(Duration::from_millis(500));
    }
    assert!(t0.elapsed() > Duration::from_secs(50), "{:?}", t0.elapsed());
    relay.drops.fetch_add(1, Relaxed);
    relay.quiet.store(false, Relaxed);
    until(&mut p.ca, "heard again", |r| {
        r.link == RemoteLink::Up && !unheard(r)
    });
    p.a.shutdown();
    p.b.shutdown();
}

/// The source of a stated pair opens its stream again, so its audio is placed anew: the
/// transfer function runs on and says its delay may have moved.
#[test]
fn slow_a_stated_pairs_restarted_source_asks_for_the_delay() {
    let mut p = pair(SYNCED);
    state(&mut p, true);
    let m = start_across(&mut p);
    runs(&mut p.ca, m);
    let x = across_when(&mut p.ca, m, "running", |_| true);
    assert_eq!(x.relock, None, "nothing moved yet");
    p.cb.ok(Command::StreamClose);
    p.cb.ok(Command::StreamOpen {
        config: stream(false),
    });
    let x = across_when(&mut p.ca, m, "the delay asked for", |x| {
        x.state == CrossTfState::Running && x.relock.is_some()
    });
    assert_eq!(
        x.relock.map(|r| r.outcome),
        Some(RelockOutcome::FindAgain),
        "{x:#?}"
    );
    p.a.shutdown();
    p.b.shutdown();
}

/// A false statement: B's interface runs 5.57 ppm fast. The statement stands and nothing is
/// stopped or tracked for it, and the difference is there to be read.
#[test]
fn slow_a_false_statement_stands_with_the_measured_difference() {
    let mut p = pair_on(SYNCED, crate::tracked::device(5.57, Vec::new()));
    state(&mut p, true);
    let m = start_across(&mut p);
    runs(&mut p.ca, m);
    let t0 = Instant::now();
    let c = loop {
        let st = remote(&mut p.ca);
        let c = st.rigs[0].clock.clone();
        assert_eq!(c.relation, PeerRelation::SharedClock);
        assert_eq!(c.tracking, None);
        assert_eq!(st.transfers[0].state, CrossTfState::Running);
        // The minute's window: the first figures rest on less.
        if c.span.is_some_and(|s| s.0 >= 59.0) {
            break c;
        }
        assert!(t0.elapsed() < Duration::from_secs(120), "{c:#?}");
        std::thread::sleep(Duration::from_millis(500));
    };
    assert!((c.ppm.unwrap() - 5.57).abs() < 1.5, "{c:#?}");
    p.a.shutdown();
    p.b.shutdown();
}
