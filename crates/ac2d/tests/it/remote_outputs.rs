//! An output opened as a source and taken by a paired rig (`docs/design/remote-outputs.md`,
//! step 4), between two in-process daemons on fake devices: a transfer function across the
//! rigs with the output on either side, held while the clocks cannot be said to agree as one
//! taking a remote input is, and two outputs of one stream reaching the other rig as a
//! stereo pair without a left/right delay difference.
#![allow(clippy::unwrap_used)]

use std::time::{Duration, Instant};

use ac2_audio::fake::{FakeDrive, FakePath, Pace};
use ac2_audio::{FakeBackend, FakeConfig};
use ac2_proto::model::{
    CantTellReason, CrossTfState, DelayOutcome, FinderBand, GeneratorSettings, MeasConfig,
    MeasKind, OUT_BASE, PeerRelation, REMOTE_BASE, RemoteAudio, RemoteInput, RemoteSide, RigPeer,
    Signal, StreamConfig, SystemClock, TransferConfig,
};
use ac2_proto::units::{Dbfs, MeasId, RigId};
use ac2_proto::{Command, DelayFindArgs};
use ac2_zmq::{Context, KeyPair};
use ac2d::Handle;

use crate::common::*;
use crate::remote_inputs::{Net, client, remote, rig_with_clock, wait_remote};

const T: Duration = Duration::from_secs(20);
const SYNCED: SystemClock = SystemClock::Synced { maxerror_us: 100 };
const UNSYNCED: SystemClock = SystemClock::Unsynced {
    maxerror_us: 16_000_000,
};

/// The output rig's device inputs 1, 2 and its outs 1, 2 as sources.
fn with_sources() -> StreamConfig {
    let mut s = stream(false);
    s.input_channels = vec![0, 1, OUT_BASE, OUT_BASE + 1];
    s
}

struct Rig {
    name: &'static str,
    h: Handle,
    c: Client,
    id: RigId,
    keys: KeyPair,
}

fn start(
    dir: &std::path::Path,
    app: &KeyPair,
    name: &'static str,
    backend: FakeBackend,
    system: SystemClock,
) -> Rig {
    let keys = KeyPair::generate().unwrap();
    let h = rig_with_clock(dir, name, app, Some(&keys), None, Net::Any, backend, system);
    let (c, id) = client(&Context::new().unwrap(), &h, app);
    Rig {
        name,
        h,
        c,
        id,
        keys,
    }
}

/// `giver` admits `taker` as a rig and `taker` pairs with it.
fn take(taker: &mut Rig, giver: &mut Rig) {
    giver.c.ok(Command::AuthAdmitRig {
        key: taker.keys.public.to_z85(),
        rig_id: taker.id,
        name: taker.name.into(),
    });
    taker.c.ok(Command::RigPair {
        peer: RigPeer {
            rig: giver.id,
            name: giver.name.into(),
            ctrl: net_endpoints(&giver.h).0.as_str().to_owned(),
            key: giver.h.server_public_key().unwrap().to_z85(),
            shared_clock: false,
        },
    });
}

/// `taker`'s inputs 1, 2, then `giver`'s `channels` as remote slots in order.
fn taking(giver: &Rig, channels: &[u16]) -> StreamConfig {
    let slots = (0..).zip(channels);
    StreamConfig {
        input_channels: [0, 1]
            .into_iter()
            .chain(slots.clone().map(|(s, _)| REMOTE_BASE + s))
            .collect(),
        remote_inputs: slots
            .map(|(slot, &channel)| RemoteInput {
                slot,
                rig: giver.id,
                rig_name: giver.name.into(),
                channel,
            })
            .collect(),
        ..stream(false)
    }
}

fn tf(name: &str, reference: u16, measurement: u16) -> MeasConfig {
    MeasConfig {
        kind: MeasKind::Transfer {
            config: TransferConfig::with_inputs(reference, measurement),
        },
        ..transfer(name)
    }
}

/// Waits for `c`'s transfer function across the rigs `meas` to reach `want`; its entry.
fn cross_state(
    c: &mut Client,
    meas: MeasId,
    what: &str,
    mut want: impl FnMut(&CrossTfState) -> bool,
) -> ac2_proto::model::CrossRigTransfer {
    let t0 = Instant::now();
    loop {
        let x = remote(c).transfers.into_iter().find(|x| x.meas == meas);
        if let Some(x) = x.filter(|x| want(&x.state)) {
            return x;
        }
        assert!(t0.elapsed() < T, "{what}: {:#?}", remote(c));
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Held while `taker` cannot tell whether its clock and `giver`'s agree (`giver`'s system
/// time not synced), as a transfer function across the rigs on a remote input is; the
/// operator's shared-clock statement lets it average.
fn held_until_stated(taker: &mut Rig, giver: &Rig, meas: MeasId, side: RemoteSide) {
    wait_remote(&mut taker.c, "can't tell", |r| {
        r.rigs.first().is_some_and(|r| {
            matches!(
                r.clock.relation,
                PeerRelation::CantTell {
                    reason: CantTellReason::SystemClockUnsynced { .. }
                }
            )
        }) && r.inputs.first().map(|i| i.audio) == Some(RemoteAudio::Streaming)
    });
    let x = cross_state(&mut taker.c, meas, "held", |s| {
        matches!(s, CrossTfState::Stopped { .. })
    });
    assert_eq!((x.rig, x.side), (giver.id, side));
    // Streaming and stopped a while: the hold is the clocks', not a start not yet made.
    std::thread::sleep(Duration::from_secs(1));
    cross_state(&mut taker.c, meas, "still held", |s| {
        matches!(s, CrossTfState::Stopped { .. })
    });
    taker.c.ok(Command::RigSharedClock {
        rig_id: giver.id,
        shared: true,
    });
    cross_state(&mut taker.c, meas, "stated", |s| {
        *s == CrossTfState::Running
    });
}

/// The session on the rig taking the output: its reference is the other rig's out 1, its
/// measurement its own input.
#[test]
fn an_output_taken_across_is_held_while_the_clocks_cannot_agree() {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let app = KeyPair::generate().unwrap();
    let mut b = start(dir.path(), &app, "rig-b", realtime_rig(), UNSYNCED);
    let mut a = start(dir.path(), &app, "rig-a", realtime_rig(), SYNCED);
    b.c.ok(Command::StreamOpen {
        config: with_sources(),
    });
    take(&mut a, &mut b);
    a.c.ok(Command::StreamOpen {
        config: taking(&b, &[OUT_BASE]),
    });
    let m = a.c.measurement(Command::MeasCreate {
        config: tf("rig-b out 1 → in 1", REMOTE_BASE, 0),
    });
    a.c.ok(Command::MeasStart { meas: m.id });
    held_until_stated(&mut a, &b, m.id, RemoteSide::Reference);
    a.h.shutdown();
    b.h.shutdown();
}

/// The session on the output's rig: its reference is its own out 1, its measurement the
/// other rig's input.
#[test]
fn a_remote_input_against_an_own_output_is_held_while_the_clocks_cannot_agree() {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let app = KeyPair::generate().unwrap();
    let mut a = start(dir.path(), &app, "rig-a", realtime_rig(), UNSYNCED);
    let mut b = start(dir.path(), &app, "rig-b", realtime_rig(), SYNCED);
    a.c.ok(Command::StreamOpen {
        config: stream(false),
    });
    take(&mut b, &mut a);
    let mut s = taking(&a, &[0]);
    s.input_channels.push(OUT_BASE);
    b.c.ok(Command::StreamOpen { config: s });
    let m = b.c.measurement(Command::MeasCreate {
        config: tf("out 1 → rig-a in 1", OUT_BASE, REMOTE_BASE),
    });
    b.c.ok(Command::MeasStart { meas: m.id });
    held_until_stated(&mut b, &a, m.id, RemoteSide::Measurement);
    b.h.shutdown();
    a.h.shutdown();
}

/// Cable delays of the output rig's out 1 → in 1 and out 2 → in 2, frames: unequal, so
/// output sources read swapped (out 2 as out 1) give each side the other cable's delay, and
/// a left/right difference other than the cables' is the link's.
const CABLE: [u32; 2] = [48, 96];

/// Out 1 cabled to in 1 and out 2 to in 2, `CABLE` late and noiseless.
fn stereo_rig() -> FakeBackend {
    FakeBackend::new(FakeConfig {
        sample_rate: FS,
        block_frames: BLOCK,
        inputs: 2,
        outputs: 2,
        drive: FakeDrive::Thread(Pace::Realtime),
        seed: 5,
        paths: vec![
            FakePath::loopback(0, 0, CABLE[0]),
            FakePath::loopback(1, 1, CABLE[1]),
        ],
        ..FakeConfig::default()
    })
    .unwrap()
}

/// The delay `c` finds on `meas`, s, once its finder accepts one; `player` keeps its
/// generator's `lease` meanwhile.
fn found(
    c: &mut Client,
    meas: MeasId,
    player: &mut Client,
    lease: ac2_proto::units::LeaseToken,
) -> f64 {
    let t0 = Instant::now();
    loop {
        player.ok(Command::GenRefresh { lease_token: lease });
        if let Ok(ac2_proto::ReplyBody::DelayFinding(f)) =
            c.call(Command::DelayFind(DelayFindArgs {
                meas,
                band: FinderBand::Full,
                observation: None,
            }))
            && let DelayOutcome::Accepted { first, .. } = f.outcome
        {
            return first.delay.0;
        }
        assert!(t0.elapsed() < T, "no delay found on {meas}");
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Rig A takes rig B's outs 1 and 2 and their returns on B's ins 1 and 2: each transfer
/// function reads its own cable's delay to the sample, so the pair has no left/right delay
/// difference across the link beyond the cables'.
#[test]
fn slow_two_outputs_reach_the_paired_rig_without_a_left_right_difference() {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let app = KeyPair::generate().unwrap();
    let mut b = start(dir.path(), &app, "rig-b", stereo_rig(), SYNCED);
    let mut a = start(dir.path(), &app, "rig-a", realtime_rig(), SYNCED);
    b.c.ok(Command::StreamOpen {
        config: with_sources(),
    });
    take(&mut a, &mut b);
    a.c.ok(Command::StreamOpen {
        config: taking(&b, &[OUT_BASE, OUT_BASE + 1, 0, 1]),
    });
    wait_remote(&mut a.c, "rig-b's four channels streaming", |r| {
        r.inputs.len() == 4 && r.inputs.iter().all(|i| i.audio == RemoteAudio::Streaming)
    });
    let lease = b.c.acquire();
    b.c.arm_fire(
        lease,
        GeneratorSettings {
            signal: Signal::Pink,
            level: Dbfs(-20.0),
            band: None,
            outputs: vec![0, 1],
        },
    );
    let left = a.c.measurement(Command::MeasCreate {
        config: tf("L", REMOTE_BASE, REMOTE_BASE + 2),
    });
    let right = a.c.measurement(Command::MeasCreate {
        config: tf("R", REMOTE_BASE + 1, REMOTE_BASE + 3),
    });
    a.c.ok(Command::MeasStart { meas: left.id });
    a.c.ok(Command::MeasStart { meas: right.id });
    let l = found(&mut a.c, left.id, &mut b.c, lease);
    let r = found(&mut a.c, right.id, &mut b.c, lease);
    let [cl, cr] = CABLE.map(|c| f64::from(c) / f64::from(FS));
    let half = 0.5 / f64::from(FS);
    assert!((l - cl).abs() < half, "L {l} s, cable {cl} s");
    assert!((r - cr).abs() < half, "R {r} s, cable {cr} s");
    assert!(((l - r) - (cl - cr)).abs() < half, "L {l} s, R {r} s");
    a.h.shutdown();
    b.h.shutdown();
}

/// A real-time rig whose ports state `capture` and `playback` frames of latency.
fn stating_rig(capture: u32, playback: u32) -> FakeBackend {
    let one = |f| ac2_audio::FrameRange { min: f, max: f };
    FakeBackend::new(FakeConfig {
        sample_rate: FS,
        block_frames: BLOCK,
        inputs: 2,
        outputs: 2,
        drive: FakeDrive::Thread(Pace::Realtime),
        seed: 5,
        latency: ac2_audio::StaticLatency::PortRanges {
            capture: one(capture),
            playback: one(playback),
        },
        ..FakeConfig::default()
    })
    .unwrap()
}

/// Between two rigs placed by capture stamps taken at the converter, the delay holds the
/// stated latency of the rig that plays, both ways, and none of the one that listens.
#[test]
fn across_rigs_the_playing_rigs_stated_latency_comes_off() {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let app = KeyPair::generate().unwrap();
    let mut b = start(dir.path(), &app, "rig-b", stating_rig(100, 300), SYNCED);
    let mut a = start(dir.path(), &app, "rig-a", stating_rig(10, 30), SYNCED);
    b.c.ok(Command::StreamOpen {
        config: with_sources(),
    });
    take(&mut a, &mut b);
    let mut s = taking(&b, &[OUT_BASE, 0]);
    s.input_channels.push(OUT_BASE);
    a.c.ok(Command::StreamOpen { config: s });
    let (their_out, their_in) = (REMOTE_BASE, REMOTE_BASE + 1);
    let cases = [
        ("their out, own in", their_out, 0, Some(400)),
        ("own out, their in", OUT_BASE, their_in, Some(40)),
        ("their out and in", their_out, their_in, Some(400)),
        ("own in, their in", 0, their_in, None),
    ];
    let delay = ac2_proto::units::Seconds(0.02);
    let metered: Vec<_> = cases
        .iter()
        .map(|(name, r, m, _)| {
            let config = tf(name, *r, *m);
            let id = a.c.measurement(Command::MeasCreate { config }).id;
            a.c.delay(Command::DelaySet(ac2_proto::DelaySetArgs {
                meas: id,
                delay,
            }));
            id
        })
        .collect();
    wait_remote(&mut a.c, "placed on system time", |r| {
        r.inputs.len() == 2
            && r.inputs
                .iter()
                .all(|i| i.anchor == Some(ac2_proto::model::Anchor::SystemTime))
    });
    for (id, (name, .., latency)) in metered.into_iter().zip(cases) {
        let d = a.c.delay_now(id);
        assert_eq!(d.applied, delay, "{name}");
        let taken = d
            .without_stated_latency
            .map(|w| ((d.applied.0 - w.applied.0) * f64::from(FS)).round() as i64);
        assert_eq!(taken, latency, "{name}");
    }
    a.h.shutdown();
    b.h.shutdown();
}
