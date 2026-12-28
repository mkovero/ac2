//! A transfer measurement's delay with the device latency the backend states taken off
//! (`docs/design/remote-outputs.md`, decision 3): given beside the applied delay when the
//! reference is an output's own samples, and in no other case.
#![allow(clippy::unwrap_used)]

use std::time::Duration;

use ac2_audio::fake::{FakeDrive, FakePath};
use ac2_audio::{FakeBackend, FakeConfig, FrameRange, StaticLatency};
use ac2_proto::model::*;
use ac2_proto::units::{Dbfs, MeasId, Seconds};
use ac2_proto::{Command, DelayFindArgs, DelayInsertArgs, DelayNudgeArgs};
use ac2d::{Daemon, Handle};

use crate::common::*;

/// What the delay holds, frames: the device's latency and the path behind it.
const CABLE: u32 = 600;
const STATED_IN: u32 = 96;
const STATED_OUT: u32 = 192;

const M: MeasId = MeasId(1);

/// Out 1 returns on in 1 and in 2, `CABLE` frames late, on a device stating `latency`.
fn rig(latency: StaticLatency) -> FakeBackend {
    FakeBackend::new(FakeConfig {
        sample_rate: FS,
        block_frames: BLOCK,
        inputs: 2,
        outputs: 2,
        drive: FakeDrive::Manual,
        seed: 3,
        paths: vec![
            FakePath::loopback(0, 0, CABLE),
            FakePath::loopback(0, 1, CABLE),
        ],
        latency,
        ..FakeConfig::default()
    })
    .unwrap()
}

fn tf(reference: u16, measurement: u16) -> MeasConfig {
    MeasConfig {
        kind: MeasKind::Transfer {
            config: TransferConfig::with_inputs(reference, measurement),
        },
        ..transfer("stated")
    }
}

/// The delay found and inserted on a transfer function of `reference` and in 1, the
/// generator on out 1.
fn inserted(latency: StaticLatency, reference: u16) -> (Handle, Client, Delay) {
    init_log();
    let backend = rig(latency);
    let mut cfg = config(backend.clone(), inproc(&unique("stated-latency")));
    cfg.lease_expiry = Duration::from_secs(60);
    let h = Daemon::start(cfg).unwrap();
    let (mut c, _sub) = connect(&h, &[]);
    let mut s = stream(false);
    s.input_channels = vec![0, 1, OUT_BASE];
    c.ok(Command::StreamOpen { config: s });
    c.ok(Command::MeasCreate {
        config: tf(reference, 0),
    });
    c.ok(Command::MeasStart { meas: M });
    assert_eq!(c.delay_now(M).without_stated_latency, None, "none applied");
    let lease = c.acquire();
    c.arm_fire(
        lease,
        GeneratorSettings {
            signal: Signal::Pink,
            level: Dbfs(-20.0),
            band: None,
            outputs: vec![0],
        },
    );
    let mut d = driver(&backend);
    run(&mut d, 3.0);
    let f = c.delay_finding(Command::DelayFind(DelayFindArgs {
        meas: M,
        band: FinderBand::Full,
        observation: None,
    }));
    assert!(matches!(f.outcome, DelayOutcome::Accepted { .. }), "{f:?}");
    let d = c.delay(Command::DelayInsert(DelayInsertArgs {
        meas: M,
        pick: DelayPick::FirstArrival,
    }));
    (h, c, d)
}

fn assert_frames(got: Seconds, want: u32) {
    let frames = got.0 * f64::from(FS);
    assert!((frames - f64::from(want)).abs() < 0.5, "{frames} ≠ {want}");
}

fn frames() -> StaticLatency {
    StaticLatency::Frames {
        input: STATED_IN,
        output: STATED_OUT,
        driver_buffering: None,
    }
}

fn ports(capture: (u32, u32), playback: (u32, u32)) -> StaticLatency {
    let range = |(min, max)| FrameRange { min, max };
    StaticLatency::PortRanges {
        capture: range(capture),
        playback: range(playback),
    }
}

#[test]
fn against_an_output_the_stated_latency_comes_off_beside_the_raw_delay() {
    let (h, mut c, d) = inserted(frames(), OUT_BASE);
    assert_frames(d.applied, CABLE);
    let w = d.without_stated_latency.unwrap();
    assert_frames(w.applied, CABLE - STATED_IN - STATED_OUT);
    assert_eq!(w.applied, w.arrival);
    assert_eq!(c.delay_now(M), d, "the answer is the state");

    // A step moves the applied delay, not the arrival.
    let by = Seconds(48.0 / f64::from(FS));
    let n = c.delay(Command::DelayNudge(DelayNudgeArgs { meas: M, by }));
    let w = n.without_stated_latency.unwrap();
    assert_frames(n.applied, CABLE + 48);
    assert_frames(w.applied, CABLE + 48 - STATED_IN - STATED_OUT);
    assert_frames(w.arrival, CABLE - STATED_IN - STATED_OUT);

    // Without the stream nothing states a latency; the delay stands.
    c.ok(Command::StreamClose);
    let closed = c.delay_now(M);
    assert_eq!(closed.without_stated_latency, None);
    assert_eq!((closed.applied, closed.rev), (n.applied, n.rev));
    h.shutdown();
}

#[test]
fn port_latencies_come_off_where_they_are_one_figure() {
    let one = ports((STATED_IN, STATED_IN), (STATED_OUT, STATED_OUT));
    let (h, _c, d) = inserted(one, OUT_BASE);
    let w = d.without_stated_latency.unwrap();
    assert_frames(w.applied, CABLE - STATED_IN - STATED_OUT);
    h.shutdown();
    for unclear in [
        ports((0, STATED_IN), (STATED_OUT, STATED_OUT)),
        ports((0, 0), (0, 0)),
    ] {
        let (h, _c, d) = inserted(unclear, OUT_BASE);
        assert_frames(d.applied, CABLE);
        assert_eq!(d.without_stated_latency, None);
        h.shutdown();
    }
}

#[test]
fn a_backend_stating_none_leaves_the_raw_delay_alone() {
    let (h, _c, d) = inserted(StaticLatency::Unknown, OUT_BASE);
    assert_frames(d.applied, CABLE);
    assert_eq!(d.without_stated_latency, None);
    h.shutdown();
}

/// Both inputs hold the input latency, and the reference the output's too: none is left.
/// In 1 and in 2 hear the output alike, so a delay is typed in place of the found 0.
#[test]
fn against_an_input_the_raw_delay_stands_alone() {
    let (h, mut c, _) = inserted(frames(), 1);
    let set = Command::DelaySet(ac2_proto::DelaySetArgs {
        meas: M,
        delay: Seconds(0.01),
    });
    assert_eq!(c.delay(set).without_stated_latency, None);

    // The figure follows the reference, in the state too, without a new delay.
    let update = |c: &mut Client, reference| {
        c.update_ok(M, tf(reference, 0));
        c.delay_now(M)
    };
    let d = update(&mut c, OUT_BASE);
    assert_frames(d.applied, 480);
    let w = d.without_stated_latency.unwrap();
    assert_frames(w.applied, 480 - STATED_IN - STATED_OUT);
    assert_eq!(update(&mut c, 1).without_stated_latency, None);
    h.shutdown();
}
