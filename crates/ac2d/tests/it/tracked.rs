//! Tracked clocks between two in-process daemons on fake devices
//! (`docs/design/tracked-clocks.md` §10): a source whose interface runs free is resampled
//! onto the taking rig's clock, and the relation reads TRACKED.
#![allow(clippy::unwrap_used)]

use crate::common;
use crate::remote_inputs::{Net, client, remote, rig_with};
use ac2_proto::{DelayFindArgs, DelaySetArgs};

use std::time::{Duration, Instant};

use ac2_audio::fake::{FakeConfig, FakeDrive, FakeFault, InputContent, Pace};
use ac2_proto::Command;
use ac2_proto::model::{
    Anchor, CantTellReason, DelayOutcome, FinderBand, MeasKind, PeerRelation, REMOTE_BASE,
    RecordRequest, RemoteAudio, RemoteInput, RemoteRig, RigPeer, TrackingMode, TransferConfig,
};
use ac2_proto::units::{RigId, Seconds};
use ac2_traces::raw;
use ac2_zmq::{Context, KeyPair};
use common::*;

mod spl;
mod time;

/// Blocks a second of the fake device (256 frames at 48 kHz).
const BLOCKS_S: f64 = FS as f64 / BLOCK as f64;
/// The source's session runs this long before the other rig takes its input: its own clock
/// line is measured by then.
const LEAD: Duration = Duration::from_secs(70);

/// A real-time fake rig `ppm` fast, both inputs the shared signal of true time.
pub(crate) fn device(ppm: f64, faults: Vec<FakeFault>) -> ac2_audio::FakeBackend {
    ac2_audio::FakeBackend::new(FakeConfig {
        drive: FakeDrive::Thread(Pace::Realtime),
        input_content: InputContent::TrueTimeNoise { delay_ns: 0 },
        audio_clock_ppm: ppm,
        faults,
        ..FakeConfig::default()
    })
    .unwrap()
}

struct Pair {
    _dir: tempfile::TempDir,
    app: KeyPair,
    a: ac2d::Handle,
    b: ac2d::Handle,
    ca: Client,
    /// When B's stream opened: its fault blocks count from here.
    b0: Instant,
    /// When A took B's input.
    a0: Instant,
}

/// Rig B (`b`) streams for [`LEAD`]; then rig A (`a`) takes B's input 1 as remote slot 0
/// beside its own input 0.
fn pair(a: ac2_audio::FakeBackend, b: ac2_audio::FakeBackend) -> Pair {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let app = KeyPair::generate().unwrap();
    let a_keys = KeyPair::generate().unwrap();
    let hb = rig_with(dir.path(), "rig-b", &app, None, None, Net::Any, b);
    let ha = rig_with(dir.path(), "rig-a", &app, Some(&a_keys), None, Net::Any, a);
    let ctx = Context::new().unwrap();
    let (mut cb, b_id) = client(&ctx, &hb, &app);
    let (mut ca, a_id) = client(&ctx, &ha, &app);
    cb.ok(Command::StreamOpen {
        config: stream(false),
    });
    let b0 = Instant::now();
    cb.ok(Command::AuthAdmitRig {
        key: a_keys.public.to_z85(),
        rig_id: a_id,
        name: "rig-a".into(),
    });
    ca.ok(Command::RigPair {
        peer: RigPeer {
            rig: b_id,
            name: "rig-b".into(),
            ctrl: net_endpoints(&hb).0.as_str().to_owned(),
            key: hb.server_public_key().unwrap().to_z85(),
            shared_clock: false,
        },
    });
    std::thread::sleep(LEAD.saturating_sub(b0.elapsed()));
    ca.ok(Command::StreamOpen {
        config: ac2_proto::model::StreamConfig {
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
    let a0 = Instant::now();
    Pair {
        _dir: dir,
        app,
        a: ha,
        b: hb,
        ca,
        b0,
        a0,
    }
}

fn rig_b(c: &mut Client) -> Option<RemoteRig> {
    remote(c).rigs.into_iter().next()
}

/// Polls A's view of B every 200 ms until `pred` holds or `within` passes; every relation
/// seen on the way, in order, each once per run.
fn until(
    c: &mut Client,
    within: Duration,
    mut pred: impl FnMut(&RemoteRig) -> bool,
) -> (Option<RemoteRig>, Vec<PeerRelation>) {
    let t0 = Instant::now();
    let mut seen: Vec<PeerRelation> = Vec::new();
    loop {
        if let Some(r) = rig_b(c) {
            if seen.last() != Some(&r.clock.relation) {
                seen.push(r.clock.relation);
            }
            if pred(&r) {
                return (Some(r), seen);
            }
        }
        if t0.elapsed() > within {
            return (None, seen);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Polls `meas`'s cross-rig state for a minute until `pred` holds; the states seen.
fn until_transfer(
    c: &mut Client,
    meas: ac2_proto::units::MeasId,
    mut pred: impl FnMut(&ac2_proto::model::CrossRigTransfer) -> bool,
) -> (
    Option<ac2_proto::model::CrossRigTransfer>,
    Vec<ac2_proto::model::CrossRigTransfer>,
) {
    let t0 = Instant::now();
    let mut seen = Vec::new();
    loop {
        if let Some(x) = remote(c).transfers.into_iter().find(|x| x.meas == meas) {
            if pred(&x) {
                return (Some(x), seen);
            }
            if seen.last() != Some(&x) {
                seen.push(x);
            }
        }
        if t0.elapsed() > Duration::from_secs(60) {
            return (None, seen);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn not_locked(r: &PeerRelation) -> bool {
    matches!(r, PeerRelation::NotLocked { .. })
}

fn tracked(r: &RemoteRig) -> bool {
    r.clock.relation == PeerRelation::Tracked
}

/// The first arrival of a delay find on `meas`, samples.
fn find(c: &mut Client, meas: ac2_proto::units::MeasId) -> Option<f64> {
    let f = c.delay_finding(Command::DelayFind(DelayFindArgs {
        meas,
        band: FinderBand::Auto,
        observation: None,
    }));
    match f.outcome {
        DelayOutcome::Accepted { first, .. } => Some(first.delay_samples),
        _ => None,
    }
}

/// `meas`'s arrival, samples, once a find has the audio for it (a transfer just started has
/// none yet), within 40 s: the finder needs its window of audio, longer on a loaded host.
fn found(c: &mut Client, meas: ac2_proto::units::MeasId) -> f64 {
    let t0 = Instant::now();
    loop {
        if let Some(d) = find(c, meas) {
            return d;
        }
        assert!(t0.elapsed() < Duration::from_secs(40), "nothing found");
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// A source +7 ppm fast against its synced system clock: A reads its own line not locked at
/// once, starts tracking it, and shows *measuring* until the servo engages, never *not
/// locked*; TRACKED (acquisition, then the engage rule's fast tier: five stamps over 6 sd;
/// simulated at ±7 ppm, median 29–30 s and at most 45 s, §4.1, here bounded by the wait
/// with room for a loaded machine). A transfer function across the rigs then runs, its delay
/// steady within half a sample over two minutes, with no slip and no re-acquire, and a
/// recording says the remote channel starts resampled. On a host that kept time
/// ([`time::Kept`]) it stays so, every gap in it a frame that came late, and nothing slips;
/// a host that stalls may hand blocks to the count path, lose audio with both rigs held up,
/// and move the count path's map (the joiner's own tests own those in simulated time).
#[test]
fn slow_a_free_running_source_is_tracked_and_its_delay_holds() {
    const RUN: Duration = Duration::from_secs(120);
    let mut p = pair(device(0.0, Vec::new()), device(7.0, Vec::new()));
    let (r, seen) = until(&mut p.ca, Duration::from_secs(70), tracked);
    let took = p.a0.elapsed();
    eprintln!("tracked after {took:?}; seen {seen:?}");
    let r = r.unwrap_or_else(|| panic!("never tracked: {seen:?}"));
    assert!(!seen.iter().any(not_locked), "{seen:?}");
    let Some(t) = r.clock.tracking else {
        panic!("no tracking: {r:?}")
    };
    match t.mode {
        TrackingMode::Tracking { rate_ppm, .. } => {
            assert!((rate_ppm - 7.0).abs() < 0.5, "{rate_ppm}")
        }
        m => panic!("{m:?}"),
    }

    let kept = time::Kept::start(&mut p);
    let late_before = kept.late(&mut p.ca);
    let rec = p.ca.recording(Command::RecStart {
        request: RecordRequest {
            inputs: vec![0, REMOTE_BASE],
            name: Some("tracked".into()),
            max_duration: Seconds(60.0),
            max_bytes: None,
        },
    });
    let m = p.ca.measurement(Command::MeasCreate {
        config: ac2_proto::model::MeasConfig {
            kind: MeasKind::Transfer {
                config: TransferConfig::with_inputs(0, REMOTE_BASE),
            },
            ..transfer("across")
        },
    });
    p.ca.ok(Command::MeasStart { meas: m.id });
    std::thread::sleep(Duration::from_secs(6));
    let run = p.ca.recording(Command::RecStop);
    let late = kept.late(&mut p.ca) - late_before;
    let dir = p._dir.path().join("rig-a").join("recordings");
    let s = raw::read_sidecar(&dir, &rec.name).unwrap();
    // Audio missing from the recording beyond what came late: lost, which on a host that
    // kept time nothing explains. A host stalling both rigs at once can leave a hole no
    // frame of the joiner was late for (the source's frames held up with it).
    let gaps = (run.remote_gaps.frames, late, s.remote_gaps.clone());
    // The recording starts on the servo; a frame that comes after a block whose servo read
    // wanted it hands that block to the count path (an entry each way).
    let timing = s.remote_timing.clone();
    let first = timing[0];
    assert_eq!((first.channel, first.frame), (1, 0));
    let rate = match first.placed {
        raw::RemotePlacement::Tracked { ppm } => ppm,
        x => panic!("{x:?}"),
    };
    assert!((rate - 7.0).abs() < 0.5, "{rate}");

    let t0 = Instant::now();
    let mut delays = Vec::new();
    let mut late_seen = remote(&mut p.ca).inputs[0].late_frames;
    while t0.elapsed() < RUN {
        std::thread::sleep(Duration::from_secs(10));
        let r = rig_b(&mut p.ca).unwrap();
        // The late frames and the least margin of the last minute as they go: a late frame
        // is a delivery stall (load) unless it comes with the margin trending down.
        let input = remote(&mut p.ca).inputs.remove(0);
        // A frame that came after the block that wanted it leaves that block's placement
        // outside the audio held, and the relation does not vouch for it: Measuring, with
        // the servo still tracking. Only a frame late since the last look excuses it.
        let stalled = input.late_frames > late_seen
            && r.clock.relation == PeerRelation::Measuring
            && matches!(
                r.clock.tracking.map(|t| t.mode),
                Some(TrackingMode::Tracking { .. })
            );
        assert!(tracked(&r) || stalled, "{r:?}; late {}", input.late_frames);
        late_seen = input.late_frames;
        eprintln!(
            "at {:.0} s: late {}, margin {:?}",
            p.b0.elapsed().as_secs_f64(),
            input.late_frames,
            input.arrival_margin
        );
        if let Some(d) = find(&mut p.ca, m.id) {
            delays.push(d);
        }
    }
    eprintln!("delays {delays:?}");
    assert!(delays.len() >= 6, "{delays:?}");
    let spread = delays.iter().fold(f64::NEG_INFINITY, |a, &d| a.max(d))
        - delays.iter().fold(f64::INFINITY, |a, &d| a.min(d));
    assert!(
        delays.iter().all(|d| (d - delays[0]).abs() <= 0.5),
        "{delays:?}"
    );
    eprintln!("delay spread {spread:.3} samples over {RUN:?}");
    let st = remote(&mut p.ca);
    let input = &st.inputs[0];
    assert_eq!(input.audio, RemoteAudio::Streaming);
    let exact = kept.exact(&mut p.ca);
    // A slip is the joiner taking up frames that came later than the link offset holds
    // them for: the input is then placed by their count, no longer by system time. It
    // takes a host that did not keep time to make one here.
    if exact || input.slips == 0 {
        assert_eq!(input.anchor, Some(Anchor::SystemTime), "{input:?}");
    }
    assert_eq!(st.rigs[0].clock.tracking.map(|t| t.reacquired), Some(0));
    if exact {
        // No audio lost: the hand-over's move is the servo taking over, no slip.
        assert_eq!(input.slips, 0, "{input:?}");
        let (frames, late, spans) = &gaps;
        // After the first entry the servo leaves the column to the count path only for blocks
        // its kernel read past what had arrived, and takes it back on the rate it held:
        // stretches placed by count, each an entry each way (the last may run to the
        // recording's end). Each block of a stretch read a frame that had not come, a frame
        // late for it; with one period on both rigs here, the stretches' audio is at most the
        // late frames' and there are no more stretches than late frames. The delays above,
        // read across them, hold within half a sample: the count path's map follows the servo
        // to the nearest sample.
        let rest = &timing[1..];
        let recorded = s.end.as_ref().expect("ended").frames;
        let mut by_count = 0;
        for pair in rest.chunks(2) {
            assert_eq!(pair[0].placed, raw::RemotePlacement::Exact, "{timing:?}");
            let back = match pair.get(1) {
                Some(back) => {
                    assert_eq!(
                        back.placed,
                        raw::RemotePlacement::Tracked { ppm: rate },
                        "{timing:?}"
                    );
                    back.frame
                }
                None => recorded,
            };
            by_count += back - pair[0].frame;
        }
        let stretches = rest.len().div_ceil(2) as u64;
        assert!(stretches <= *late, "{late} frames late: {timing:?}");
        assert!(
            by_count <= late * u64::from(BLOCK),
            "{by_count} frames by count, {late} frames late: {timing:?}"
        );
        // And in all: a stretch lasts as long as frames are held up past the servo's margin
        // with the source's frame edge in the kernel's lookahead past a block end, and its
        // audio is no more than the late frames'. A host that kept time holds its frames up
        // under a second of the recording's six, so the count path places under a quarter of
        // it; a lasting fault places most of it.
        assert!(
            by_count * 4 <= recorded,
            "{by_count} of {recorded} frames by count: {timing:?}"
        );
        assert!(
            *frames <= late * u64::from(BLOCK),
            "{late} frames late: {spans:?}"
        );
    }
    p.a.shutdown();
    p.b.shutdown();
}

/// Waits for `at` past B's stream start.
/// The applied delay of `meas`, samples.
fn delay_of(c: &mut Client, meas: ac2_proto::units::MeasId) -> f64 {
    c.state()
        .delays
        .into_iter()
        .find(|d| d.meas == meas)
        .expect("a delay")
        .applied_samples
}

/// No slip marked on `meas`, its delay still `fixed`, and, where `arrival` is given, the
/// delay the finder finds now within half a sample of it: the alignment held, not only the
/// set delay. The input's slips now.
fn held(c: &mut Client, meas: ac2_proto::units::MeasId, fixed: f64, arrival: Option<f64>) -> u32 {
    let st = remote(c);
    let x = st
        .transfers
        .iter()
        .find(|x| x.meas == meas)
        .expect("cross-rig");
    assert_eq!(x.slip, None, "{x:?}");
    assert_eq!(delay_of(c, meas), fixed);
    if let Some(a) = arrival {
        let d = found(c, meas);
        assert!((d - a).abs() <= 0.5, "{d} samples against {a} before");
    }
    st.inputs[0].slips
}

fn at(p: &Pair, at: f64) {
    std::thread::sleep(Duration::from_secs_f64(at).saturating_sub(p.b0.elapsed()));
}

/// A tracked source rides out a gap of its own (TRACKED throughout), its capture stamps
/// stopping for 75 s (coasting, TRACKED for a minute, then *stamps stopped*, then TRACKED
/// again once they are back) and a +5.6 ppm rate step (one re-acquire, *measuring*, then
/// TRACKED again). A transfer function across the rigs on a fixed delay keeps it through
/// all of them: the servo places the input where it would have had it throughout, so no
/// slip moves the delay. A meter on the input reads through all of them. On a host that kept
/// time ([`time::Kept`]) the input does not slip at all: the source's loss is gaps at their
/// own index, no move of the count path's map.
#[test]
fn slow_a_tracked_source_rides_out_a_gap_lost_stamps_and_a_rate_step() {
    // The first fault at T + 60 s of B's stream, once the servo is engaged: B's stream runs
    // [`LEAD`] (70 s) before A takes its input, and acquisition and the fast tier's five
    // stamps take some 30 s from there (at most 45 s simulated).
    const T: f64 = 60.0;
    let block = |s: f64| (s * BLOCKS_S) as u64;
    let faults = vec![
        FakeFault::Xrun {
            at_block: block(T + 60.0),
            lost_frames: 2400,
        },
        FakeFault::NoCaptureStamps {
            at_block: block(T + 80.0),
            blocks: block(75.0),
        },
        FakeFault::ClockStep {
            at_block: block(T + 180.0),
            ppb: 5600,
        },
    ];
    let mut p = pair(device(0.0, Vec::new()), device(7.0, faults));
    let (r, seen) = until(&mut p.ca, Duration::from_secs(70), tracked);
    assert!(r.is_some(), "never tracked: {seen:?}");
    let m = p.ca.measurement(Command::MeasCreate {
        config: ac2_proto::model::MeasConfig {
            kind: MeasKind::Transfer {
                config: TransferConfig::with_inputs(0, REMOTE_BASE),
            },
            ..transfer("across")
        },
    });
    p.ca.ok(Command::MeasStart { meas: m.id });
    p.ca.ok(Command::DelaySet(DelaySetArgs {
        meas: m.id,
        delay: Seconds(0.0005),
    }));
    let fixed = delay_of(&mut p.ca, m.id);
    let arrival = found(&mut p.ca, m.id);
    let slips = remote(&mut p.ca).inputs[0].slips;
    let kept = time::Kept::start(&mut p);
    // The input's slips at each check against those expected, held to them once the run is
    // known to have kept time.
    let mut checked = Vec::new();
    let mut ok = |c: &mut Client, slips: u32, found: bool, at: &'static str| {
        checked.push((at, held(c, m.id, fixed, found.then_some(arrival)), slips));
    };
    // And a meter on the same input reads every second of it, a recording of it counting
    // what never arrived.
    let (meter, _) = spl::Meter::start(&mut p);
    let (early, ..) = meter.read();

    // The source's gap: tracked throughout.
    at(&p, T + 55.0);
    let (r, seen) = until(&mut p.ca, Duration::from_secs(20), |r| !tracked(r));
    // The whole rig report where it left: a servo Tracking with a placement outside the audio
    // held reads Measuring for a faulted block; one Acquiring was re-anchored.
    assert!(
        r.is_none(),
        "left tracked over the gap: {r:?}; seen {seen:?}"
    );

    // The source's own loss: its index jumps over the lost frames, so the count path's map
    // needs no move; the lost frames come out as gaps at their own index. On a host that kept
    // time the input has not slipped (checked at the end, as every count is).
    let gap = remote(&mut p.ca).inputs.remove(0);

    // No stamps from T + 80 s: coasting, still tracked, for a minute.
    at(&p, T + 90.0);
    ok(&mut p.ca, slips, true, "coasting");
    let r = rig_b(&mut p.ca).unwrap();
    assert!(tracked(&r), "{r:?}");
    assert!(
        matches!(
            r.clock.tracking.map(|t| t.mode),
            Some(TrackingMode::Coasting { .. })
        ),
        "{r:?}"
    );
    let (r, seen) = until(&mut p.ca, Duration::from_secs(60), |r| !tracked(r));
    let r = r.unwrap_or_else(|| panic!("tracked without stamps: {seen:?}"));
    let stopped_at = p.b0.elapsed().as_secs_f64();
    eprintln!("stamps stopped shown at {stopped_at:.1} s");
    assert_eq!(
        r.clock.relation,
        PeerRelation::CantTell {
            reason: CantTellReason::StampsStopped { rig: r.rig }
        }
    );
    // The stamps stop at a block count of a real-time fake: on a loaded machine its blocks,
    // and so the fault, can come late against the wall clock this reads.
    assert!((T + 138.0..T + 160.0).contains(&stopped_at), "{stopped_at}");
    ok(&mut p.ca, slips, false, "stamps stopped");
    let (r, seen) = until(&mut p.ca, Duration::from_secs(30), tracked);
    assert!(
        r.is_some(),
        "not tracked after the stamps came back: {seen:?}"
    );
    eprintln!("tracked again at {:.1} s", p.b0.elapsed().as_secs_f64());
    ok(&mut p.ca, slips, true, "stamps back");

    // A rate step at T + 180 s: one re-acquire, measuring, then tracked again.
    at(&p, T + 175.0);
    let (r, seen) = until(&mut p.ca, Duration::from_secs(60), |r| !tracked(r));
    let r = r.unwrap_or_else(|| panic!("the step never seen: {seen:?}"));
    let step_seen = p.b0.elapsed().as_secs_f64() - (T + 180.0);
    assert_eq!(
        r.clock.relation,
        PeerRelation::Measuring,
        "{r:?}; seen {seen:?}"
    );
    assert_eq!(
        r.clock.tracking.map(|t| t.reacquired),
        Some(1),
        "{r:?}; seen {seen:?}"
    );
    ok(&mut p.ca, slips, false, "measuring after the step");
    let (r, seen) = until(&mut p.ca, Duration::from_secs(80), tracked);
    let r = r.unwrap_or_else(|| panic!("not tracked after the step: {seen:?}"));
    let back = p.b0.elapsed().as_secs_f64() - (T + 180.0);
    eprintln!("re-acquired {step_seen:.1} s after the step, tracked again at {back:.1} s");
    // 21 s to detect, 23 s to acquire and the ticks (§4.2), with slack for a loaded machine.
    assert!(back < 80.0, "{back}");
    assert!(!seen.iter().any(not_locked), "{seen:?}");
    match r.clock.tracking.map(|t| (t.mode, t.reacquired)) {
        // Just re-acquired: the model's sd of the rate is 1 ppm at acquisition.
        Some((TrackingMode::Tracking { rate_ppm, .. }, 1)) => {
            assert!((rate_ppm - 12.6).abs() < 3.0, "{rate_ppm}")
        }
        x => panic!("{x:?}"),
    }
    ok(&mut p.ca, slips, true, "tracked after the step");
    let i = remote(&mut p.ca).inputs.remove(0);
    assert_eq!(i.anchor, Some(Anchor::SystemTime), "{i:?}");
    let exact = kept.exact(&mut p.ca);
    meter.check(early, 150.0, exact, &mut p);
    eprintln!("slips at each check (seen, expected): {checked:?}; at the gap {gap:?}");
    if exact {
        // Nothing moved the count path's map: not the source's loss, nor anything after.
        assert_eq!(gap.slips, slips, "{gap:?}");
        assert_eq!(i.slips, slips, "{i:?}");
        for (at, seen, want) in &checked {
            assert_eq!(seen, want, "{at}: {checked:?}");
        }
    }
    p.a.shutdown();
    p.b.shutdown();
}

/// Two rigs on clocks that agree: the relation reads Agree, no servo is started, and a
/// recording places the remote channel as sent.
#[test]
fn slow_an_agreeing_pair_is_never_tracked() {
    let mut p = pair(device(0.0, Vec::new()), device(0.0, Vec::new()));
    let (r, seen) = until(&mut p.ca, Duration::from_secs(80), |r| {
        r.clock.relation == PeerRelation::Agree
    });
    let r = r.unwrap_or_else(|| panic!("never agreed: {seen:?}"));
    assert_eq!(r.clock.tracking, None);
    assert!(!seen.iter().any(not_locked), "{seen:?}");
    let rec = p.ca.recording(Command::RecStart {
        request: RecordRequest {
            inputs: vec![0, REMOTE_BASE],
            name: Some("agreed".into()),
            max_duration: Seconds(60.0),
            max_bytes: None,
        },
    });
    std::thread::sleep(Duration::from_secs(2));
    p.ca.recording(Command::RecStop);
    let dir = p._dir.path().join("rig-a").join("recordings");
    let s = raw::read_sidecar(&dir, &rec.name).unwrap();
    assert_eq!(
        s.remote_timing.iter().map(|t| t.placed).collect::<Vec<_>>(),
        vec![raw::RemotePlacement::Exact]
    );
    let _: RigId = r.rig;
    p.a.shutdown();
    p.b.shutdown();
}
