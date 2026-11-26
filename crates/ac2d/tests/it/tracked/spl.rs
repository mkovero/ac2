//! An SPL meter on a tracked remote input reads every second of audio that arrives through
//! what leaves the servo unable to place it: stamps stopping and a source gap while they are
//! stopped, a rate re-acquire, and a step of the source's system time.

use super::*;

use ac2_proto::frame::FrameData;
use ac2_proto::model::{LeqConfig, LeqWindow, MeasScope, SplConfig, Weighting};
use ac2_proto::units::Db;
use ac2_zmq::CurveClient;

/// One Leq window over the whole run, so its measured seconds count every second the
/// meter read.
fn meter() -> ac2_proto::model::MeasConfig {
    ac2_proto::model::MeasConfig {
        scope: MeasScope::Session,
        name: "remote SPL".into(),
        kind: MeasKind::Spl {
            config: SplConfig {
                cue: None,
                bands: None,
                input: REMOTE_BASE,
                weighting: Weighting::Z,
                time_weighting: ac2_proto::model::TimeWeighting::Fast,
                peak_weighting: ac2_proto::model::PeakWeighting::Z,
                leq: LeqConfig {
                    windows: vec![LeqWindow {
                        cue: None,
                        duration: Seconds(3600.0),
                        weighting: Weighting::Z,
                        limit: None,
                        warn_margin: Db(3.0),
                    }],
                    horizon: Seconds(2.0),
                    peaks: Default::default(),
                },
                position: None,
            },
        },
    }
}

#[test]
fn slow_a_remote_spl_meter_reads_on_while_the_servo_cannot_place() {
    // From T on (B's stream time), once the servo has engaged.
    const T: f64 = 110.0;
    let block = |s: f64| (s * BLOCKS_S) as u64;
    let faults = vec![
        FakeFault::NoCaptureStamps {
            at_block: block(T + 10.0),
            blocks: block(40.0),
        },
        FakeFault::Xrun {
            at_block: block(T + 20.0),
            lost_frames: 2400,
        },
        FakeFault::ClockStep {
            at_block: block(T + 70.0),
            ppb: 5600,
        },
        FakeFault::SystemTimeStep {
            at_block: block(T + 150.0),
            ns: 2_000_000,
        },
    ];
    let mut p = pair(device(0.0, Vec::new()), device(7.0, faults));
    let (r, seen) = until(&mut p.ca, Duration::from_secs(60), tracked);
    assert!(r.is_some(), "never tracked: {seen:?}");
    let sub = Sub::connect_with(
        p.a.context(),
        net_endpoints(&p.a).1.as_str(),
        &[b"d/"],
        Some(&CurveClient {
            keys: p.app.clone(),
            server_key: p.a.server_public_key().unwrap(),
        }),
        None,
    );
    let m = p.ca.measurement(Command::MeasCreate { config: meter() });
    p.ca.ok(Command::MeasStart { meas: m.id });

    // Stamps stopped, then the source's gap: the servo cannot re-acquire its phase. The
    // relation cannot vouch for the placement; the meter reads on.
    at(&p, T + 40.0);
    let r = rig_b(&mut p.ca).unwrap();
    assert_eq!(
        r.clock.relation,
        PeerRelation::CantTell {
            reason: CantTellReason::NotAcquired { rig: r.rig }
        },
        "{r:?}"
    );
    // The source's system time steps 2 ms: set aside, then tracked again.
    at(&p, T + 145.0);
    let (r, seen) = until(&mut p.ca, Duration::from_secs(20), |r| {
        matches!(
            r.clock.relation,
            PeerRelation::CantTell {
                reason: CantTellReason::StampsStepped { .. }
            }
        )
    });
    assert!(r.is_some(), "the step never shown: {seen:?}");
    // The 60 s hold, then a full acquire (at most 45 s simulated).
    let (r, seen) = until(&mut p.ca, Duration::from_secs(120), tracked);
    assert!(r.is_some(), "not tracked after the step: {seen:?}");
    eprintln!(
        "tracked again {:.1} s after the step",
        p.b0.elapsed().as_secs_f64() - (T + 150.0)
    );

    let mut last = None;
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(5) {
        let Some(f) = sub.frame(Duration::from_secs(1), |_| true) else {
            continue;
        };
        sub.credit();
        if let FrameData::Leq(l) = &f.data
            && l.meas == m.id
        {
            last = Some((l.elapsed[0], l.measured[0]));
        }
    }
    let (elapsed, measured) = last.expect("leq frames");
    eprintln!("leq: {measured} s measured of {elapsed} s");
    assert!(elapsed > 200.0, "{elapsed}");
    // The source's 2400 lost samples, and the second the count path takes to find their
    // new capture time, as before any tracking.
    assert!(elapsed - measured <= 1.5, "{measured} s of {elapsed} s");
    p.a.shutdown();
    p.b.shutdown();
}
