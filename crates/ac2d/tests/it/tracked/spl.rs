//! An SPL meter on a tracked remote input reads every second of audio that arrives through
//! what leaves the servo unable to place it: stamps stopping and a source gap while they are
//! stopped, and a step of this rig's system time. The meter rule: a single-channel use of a
//! remote input never loses audio that arrived, and what it reads is that audio.

use super::*;

use ac2_proto::frame::FrameData;
use ac2_proto::model::{LeqConfig, LeqWindow, MeasScope, SplConfig, Weighting};
use ac2_proto::units::{Db, MeasId};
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

/// A running meter on A's remote input, and the data socket its Leq frames come on.
pub(super) struct Meter {
    sub: Sub,
    id: MeasId,
}

impl Meter {
    pub(super) fn start(p: &mut Pair) -> Self {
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
        Self { sub, id: m.id }
    }

    /// The newest Leq frame's (Leq dB, elapsed s, measured s), over a few seconds of frames.
    pub(super) fn read(&self) -> (f32, f32, f32) {
        let mut last = None;
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_secs(3) {
            let Some(f) = self.sub.frame(Duration::from_secs(1), |_| true) else {
                continue;
            };
            self.sub.credit();
            if let FrameData::Leq(l) = &f.data
                && l.meas == self.id
            {
                last = Some((l.leq[0], l.elapsed[0], l.measured[0]));
            }
        }
        last.expect("leq frames")
    }

    /// The meter read on through the run: every second but `lost` measured, and its Leq that
    /// of the first `early` seconds (the source's noise is stationary: audio read off by the
    /// drift, or zeros for lost audio, would not hold it).
    pub(super) fn check(&self, early: f32, at_least: f32, lost: f32) {
        let (leq, elapsed, measured) = self.read();
        eprintln!("leq {leq:.2} dB (early {early:.2}): {measured} s measured of {elapsed} s");
        assert!(elapsed > at_least, "{elapsed}");
        assert!(elapsed - measured <= lost, "{measured} s of {elapsed} s");
        assert!(
            (leq - early).abs() < 0.2,
            "{leq} dB against {early} dB early on"
        );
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
    ];
    // A's own system time steps 50 ms back at T + 80 s of B's stream: A's stream starts
    // [`LEAD`] after B's.
    let a_faults = vec![FakeFault::SystemTimeStep {
        at_block: block(T + 80.0 - LEAD.as_secs_f64()),
        ns: -50_000_000,
    }];
    let mut p = pair(device(0.0, a_faults), device(7.0, faults));
    let (r, seen) = until(&mut p.ca, Duration::from_secs(60), tracked);
    assert!(r.is_some(), "never tracked: {seen:?}");
    let meter = Meter::start(&mut p);
    let rec = p.ca.recording(Command::RecStart {
        request: RecordRequest {
            inputs: vec![REMOTE_BASE],
            name: Some("through".into()),
            max_duration: Seconds(600.0),
            max_bytes: None,
        },
    });
    let (early, ..) = meter.read();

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
    let (r, seen) = until(&mut p.ca, Duration::from_secs(40), tracked);
    assert!(
        r.is_some(),
        "not tracked after the stamps came back: {seen:?}"
    );

    // This rig's system time steps: set aside a minute (its own mode on the wire), then
    // acquired afresh and tracked again.
    at(&p, T + 75.0);
    let (r, seen) = until(&mut p.ca, Duration::from_secs(20), |r| {
        matches!(
            r.clock.relation,
            PeerRelation::CantTell {
                reason: CantTellReason::StampsStepped { .. }
            }
        )
    });
    let r = r.unwrap_or_else(|| panic!("the step never shown: {seen:?}"));
    assert!(
        matches!(
            r.clock.tracking.map(|t| t.mode),
            Some(TrackingMode::SetAside { .. })
        ),
        "{r:?}"
    );
    // The 60 s hold, then a full acquire (at most 45 s simulated).
    let (r, seen) = until(&mut p.ca, Duration::from_secs(120), tracked);
    assert!(r.is_some(), "not tracked after the step: {seen:?}");
    assert!(
        !seen.iter().any(|s| matches!(
            s,
            PeerRelation::CantTell {
                reason: CantTellReason::StampsStopped { .. }
            }
        )),
        "{seen:?}"
    );
    eprintln!(
        "tracked again {:.1} s after the step",
        p.b0.elapsed().as_secs_f64() - (T + 80.0)
    );
    // The source's 2400 lost samples, and the second the count path takes to find their
    // new capture time, as before any tracking.
    meter.check(early, 150.0, 1.5);
    // The recording through the recorder's own frames: tracked, the count path's exact
    // samples while the servo cannot place them (stamps stopped through the gap, the
    // step's hold and the acquire after it), tracked again, each change once.
    p.ca.recording(Command::RecStop);
    let dir = p._dir.path().join("rig-a").join("recordings");
    let placed: Vec<_> = raw::read_sidecar(&dir, &rec.name)
        .unwrap()
        .remote_timing
        .iter()
        .map(|t| t.placed)
        .collect();
    eprintln!("placed {placed:?}");
    assert!(placed.len() >= 5, "{placed:?}");
    assert!(placed.windows(2).all(|w| w[0] != w[1]), "{placed:?}");
    for (i, x) in placed.iter().enumerate() {
        match x {
            raw::RemotePlacement::Tracked { ppm } if i % 2 == 0 => {
                assert!((ppm - 7.0).abs() < 1.0, "{placed:?}")
            }
            raw::RemotePlacement::Exact if i % 2 == 1 => {}
            _ => panic!("{placed:?}"),
        }
    }
    assert!(
        matches!(placed.last(), Some(raw::RemotePlacement::Tracked { .. })),
        "{placed:?}"
    );
    p.a.shutdown();
    p.b.shutdown();
}
