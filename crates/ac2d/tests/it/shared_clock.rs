//! A shared sample clock stated by the operator (`rig.shared_clock`), between two in-process
//! daemons on fake devices: the pair reads *shared clock* at once, whatever its timing
//! evidence says, nothing is tracked, a transfer function across the rigs runs without a
//! minute of measuring, and taken back the relation is measured again.
#![allow(clippy::unwrap_used)]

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
            ctrl: net_endpoints(&b).0.as_str().to_owned(),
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
