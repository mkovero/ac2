//! An SPL meter on a tracked remote input reads every second of audio that arrives through
//! what leaves the servo unable to place it: stamps stopping and a source gap while they are
//! stopped, and a step of this rig's system time. The meter rule: a single-channel use of a
//! remote input never loses audio that arrived and that the daemon does not itself report
//! lost to overload, and what it reads is that audio.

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
        stimulus: None,
    }
}

/// A running meter on A's remote input, and the data socket its Leq frames and A's
/// keepalives come on.
pub(super) struct Meter {
    sub: Sub,
    id: MeasId,
    /// The input's late frames when the meter started.
    late: u64,
    /// A's own count of blocks lost to overload when the meter started ([`lost_blocks`]).
    lost: u64,
}

/// [`lost_blocks`] from the next keepalive on `sub`: sent after every frame read so far on
/// it, so it counts all that was lost before them.
fn lost_after(sub: &Sub) -> u64 {
    let n = sub
        .frame(Duration::from_secs(10), |f| lost_blocks(&f.data).is_some())
        .and_then(|f| lost_blocks(&f.data))
        .expect("a keepalive with the stream's health");
    sub.credit();
    n
}

/// The blocks a daemon reports lost to overload since its stream opened: those its capture
/// ring dropped and those a job's full queue did not take. `None` for a frame that is no
/// keepalive or a keepalive with no stream.
fn lost_blocks(f: &FrameData) -> Option<u64> {
    match f {
        FrameData::Ka(k) => k.health.audio.map(|a| a.dropped_blocks + a.lost_blocks),
        _ => None,
    }
}

impl Meter {
    /// Starts the recording the check reads what never arrived from, then the meter. The
    /// late frames are counted from before the recording: a frame late between its start
    /// and the meter's is a gap in it like any other.
    pub(super) fn start(p: &mut Pair) -> (Self, ac2_proto::model::RecordingRun) {
        let late = remote(&mut p.ca).inputs[0].late_frames;
        let rec = record(p);
        let sub = Sub::connect_with(
            p.a.context(),
            net_endpoints(&p.a).1.as_str(),
            &[b"d/", b"ka"],
            Some(&CurveClient {
                keys: p.app.clone(),
                server_key: p.a.server_public_key().unwrap(),
            }),
            None,
        );
        // Counted before the meter starts, so all it can miss is in the difference.
        let lost = lost_after(&sub);
        let m = p.ca.measurement(Command::MeasCreate { config: meter() });
        p.ca.ok(Command::MeasStart { meas: m.id });
        let meter = Self {
            sub,
            id: m.id,
            late,
            lost,
        };
        (meter, rec)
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

    /// The meter read on through the run: every second measured but those a recording of the
    /// same input (started just before the meter, stopped here just after the reading)
    /// marks as never arrived, and its Leq that of the first `early` seconds (the source's
    /// noise is stationary: audio read off by the drift, or zeros for lost audio, would not
    /// hold it). The meter rule itself: it reads all that arrived and that the daemon does
    /// not itself report lost to overload, however loaded the machine. A starved fan-out
    /// lets the capture ring drop blocks, and a starved meter job's full queue lets it miss
    /// a hand-off: the meter's time moves on unmeasured over those, while the recording's
    /// larger queue may still take them, and the daemon counts both in its health
    /// (`dropped_blocks`, `lost_blocks`). Its `lost_blocks` is the stream's, summed over
    /// every job (the recording and any measurement beside the meter), so the bound is
    /// looser than what this meter alone lost. On a host that kept time (`exact`,
    /// [`super::time::Kept`]), what never arrived is the source's own loss (its 2400-frame
    /// xrun where the run has one) and the blocks of the frames that came late, at most: the
    /// count path holds its map over the loss (the source's index jumps by the frames lost),
    /// so anything more the joiner lost.
    pub(super) fn check(
        &self,
        early: f32,
        at_least: f32,
        exact: bool,
        p: &mut Pair,
    ) -> ac2_proto::model::RecordingRun {
        let (leq, elapsed, measured) = self.read();
        let lost = lost_after(&self.sub) - self.lost;
        let run = p.ca.recording(Command::RecStop);
        let late = remote(&mut p.ca).inputs[0].late_frames - self.late;
        let gap_s = run.remote_gaps.frames as f32 / FS as f32;
        let lost_s = (lost * u64::from(BLOCK)) as f32 / FS as f32;
        eprintln!(
            "leq {leq:.2} dB (early {early:.2}): {measured} s measured of {elapsed} s, {gap_s} s \
             never arrived, {lost} blocks lost to overload"
        );
        assert!(elapsed > at_least, "{elapsed}");
        // A meter's second straddles a gap's edge: a block's worth of slack at most.
        assert!(
            elapsed - measured <= gap_s + lost_s + 0.1,
            "{measured} s of {elapsed} s, {gap_s} s never arrived, {lost} blocks lost to overload"
        );
        if exact {
            // Blocks this daemon reports lost to overload may be among those the recording
            // marks: the claim is exact only as far as the daemon itself lost nothing.
            let allowed = (2400 + late * u64::from(BLOCK)) as f32 / FS as f32 + lost_s;
            assert!(
                gap_s <= allowed,
                "{gap_s} s never arrived with {late} frames late, {lost} blocks lost to overload"
            );
        }
        assert!(
            (leq - early).abs() < 0.2,
            "{leq} dB against {early} dB early on"
        );
        run
    }
}

/// A recording of A's remote input, the meter's own, for what never arrived.
fn record(p: &mut Pair) -> ac2_proto::model::RecordingRun {
    p.ca.recording(Command::RecStart {
        request: RecordRequest {
            inputs: vec![REMOTE_BASE],
            name: Some("through".into()),
            max_duration: Seconds(600.0),
            max_bytes: None,
        },
    })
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
    // A transfer function across the rigs on the same input, untracked: where it finds the
    // arrival before the step, and after.
    let m = p.ca.measurement(Command::MeasCreate {
        config: ac2_proto::model::MeasConfig {
            kind: MeasKind::Transfer {
                config: ac2_proto::model::TransferConfig::with_inputs(0, REMOTE_BASE),
            },
            ..transfer("across")
        },
    });
    p.ca.ok(Command::MeasStart { meas: m.id });
    let before = super::found(&mut p.ca, m.id);
    let kept = super::time::Kept::start(&mut p);
    let (meter, rec) = Meter::start(&mut p);
    let (early, ..) = meter.read();

    // Stamps stopped, then the source's gap: the servo cannot re-acquire its phase. The
    // relation cannot vouch for the placement (some T + 30 s to T + 52 s); the meter reads
    // on.
    at(&p, T + 25.0);
    let not_acquired = |r: &RemoteRig| {
        r.clock.relation
            == PeerRelation::CantTell {
                reason: CantTellReason::NotAcquired { rig: r.rig },
            }
    };
    let (r, seen) = until(&mut p.ca, Duration::from_secs(40), not_acquired);
    assert!(r.is_some(), "{seen:?}");
    let (r, seen) = until(&mut p.ca, Duration::from_secs(40), tracked);
    assert!(
        r.is_some(),
        "not tracked after the stamps came back: {seen:?}"
    );

    // This rig's system time steps: set aside a minute (its own mode on the wire), then
    // acquired afresh and tracked again.
    at(&p, T + 75.0);
    let (r, seen) = until(&mut p.ca, Duration::from_secs(40), |r| {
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
    let (r, seen) = until(&mut p.ca, Duration::from_secs(180), tracked);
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
    // The step stands: the servo places the input 50 ms off where it did, with no slip of
    // its map. The transfer function stopped over the step; its release says the delay may
    // have moved (tracking is off), and a find shows it did, by the step.
    let (x, seen) = until_transfer(&mut p.ca, m.id, |x| {
        matches!(
            x.relock.map(|r| r.outcome),
            Some(ac2_proto::model::RelockOutcome::FindAgain)
        )
    });
    assert!(x.is_some(), "{seen:?}");
    let after = super::found(&mut p.ca, m.id);
    // This rig's clock 50 ms back: B's capture reads 50 ms later on it, so the servo places
    // B's audio 50 ms later and the remote side arrives that much later.
    assert!(
        (after - before - 0.05 * FS as f64).abs() <= 2.0,
        "{before} then {after}"
    );
    let exact = kept.exact(&mut p.ca);
    meter.check(early, 150.0, exact, &mut p);
    // The recording through the recorder's own frames: tracked, the count path's exact
    // samples while the servo cannot place them (stamps stopped through the gap, the
    // step's hold and the acquire after it), tracked again, each change once.
    let dir = p._dir.path().join("rig-a").join("recordings");
    let side = raw::read_sidecar(&dir, &rec.name).unwrap();
    eprintln!(
        "timing {:?}; gaps {:?}",
        side.remote_timing, side.remote_gaps
    );
    let placed: Vec<_> = side.remote_timing.iter().map(|t| t.placed).collect();
    eprintln!("placed {placed:?}");
    assert!(placed.len() >= 5, "{placed:?}");
    assert!(placed.windows(2).all(|w| w[0] != w[1]), "{placed:?}");
    for (i, x) in placed.iter().enumerate() {
        match x {
            // From the full re-acquire after the step, the rate at its first acquired
            // stamp: the model's sd of it is 1 ppm there.
            raw::RemotePlacement::Tracked { ppm } if i % 2 == 0 => {
                let within = if i >= 4 { 3.0 } else { 1.0 };
                assert!((ppm - 7.0).abs() < within, "{placed:?}")
            }
            raw::RemotePlacement::Exact if i % 2 == 1 => {}
            _ => panic!("{placed:?}"),
        }
    }
    p.a.shutdown();
    p.b.shutdown();
}
