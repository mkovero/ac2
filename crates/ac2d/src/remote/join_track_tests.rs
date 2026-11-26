//! The joiner's tracked path: a remote rig whose clock runs `ppm` fast, its two inputs
//! resampled onto this rig's.

use std::ops::Range;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};

use ac2_audio::BlockFlags;
use ac2_proto::PROTO_VERSION;
use ac2_proto::frame::AudioHeader;
use ac2_proto::model::{CalStatus, Clocks, SourceInput, SourceStream};
use ac2_proto::units::DaemonIncarnation;

use super::super::track::ResetKind;
use super::*;

const RATE: u32 = 48_000;
/// This rig's period, and the remote rig's.
const OURS: u32 = 1024;
const THEIRS: u32 = 256;
/// The remote rig's index at this rig's sample 0.
const AHEAD: u64 = 5000;
const RIG: RigId = RigId(2);

/// A band-limited signal of the remote rig's sample time, so a resampled value can be
/// compared with the one at the position the servo should hand out.
fn value(remote: f64) -> f32 {
    (std::f64::consts::TAU * 200.0 * remote / f64::from(RATE)).sin() as f32
}

fn stamp(local: f64) -> u64 {
    (local * 1e9 / f64::from(RATE)).round() as u64
}

fn inc(epoch: u32) -> StreamIncarnation {
    StreamIncarnation {
        daemon: DaemonIncarnation(7),
        epoch: StreamEpoch(epoch),
    }
}

fn source() -> Box<SourceState> {
    let input = |channel| SourceInput {
        channel,
        setup: None,
        cal_status: CalStatus::Uncalibrated,
        calibration: None,
        curve: None,
    };
    Box::new(SourceState {
        rig: RIG,
        name: "ketunkolo".into(),
        clocks: Clocks {
            system: SystemClock::Synced { maxerror_us: 100 },
            rtc: true,
            capture: None,
            stamp_map: None,
        },
        stream: Some(SourceStream {
            incarnation: inc(1),
            sample_rate_hz: RATE,
            buffer_frames: THEIRS,
            replaying: false,
            capture_stamps: true,
            inputs: vec![input(3), input(4)],
        }),
    })
}

struct Pair {
    joiner: Joiner,
    link: SyncSender<LinkFrame>,
    control: Receiver<ControlMsg>,
    t0: Instant,
    /// This rig's next block.
    next: u64,
    /// The remote rig's next frame.
    remote: u64,
    ppm: f64,
    /// Frames of channel 4 from these remote indices are lost on the link.
    lose: Option<Range<u64>>,
    /// The remote rig's frames from these indices carry no `capture_system_ns`.
    unstamped: Option<Range<u64>>,
    incarnation: StreamIncarnation,
    blocks: Vec<Block>,
}

impl Pair {
    fn new(ppm: f64) -> Self {
        let (link, rx) = sync_channel(1 << 16);
        let (to_control, control) = std::sync::mpsc::channel();
        let joiner = Joiner::new(JoinSetup {
            inputs: [3u16, 4]
                .iter()
                .enumerate()
                .map(|(slot, &channel)| JoinInput {
                    slot: slot as u16,
                    rig: RIG,
                    channel,
                })
                .collect(),
            rigs: vec![(RIG, rx)],
            local_columns: 1,
            rate: RATE,
            period: OURS,
            link_offset: None,
            system_synced: Arc::new(AtomicBool::new(true)),
            to_control,
            epoch: StreamEpoch(1),
            own: RigId(1),
            kernel: Arc::new(ac2_resampler::Kernel::measurement()),
        });
        link.try_send(LinkFrame::Source(source())).expect("queued");
        Self {
            joiner,
            link,
            control,
            t0: Instant::now(),
            next: 0,
            remote: AHEAD,
            ppm,
            lose: None,
            unstamped: None,
            incarnation: inc(1),
            blocks: Vec::new(),
        }
    }

    /// This rig's (fractional) sample captured with remote sample `remote`.
    fn local(&self, remote: u64) -> f64 {
        (remote - AHEAD) as f64 / (1.0 + self.ppm * 1e-6)
    }

    /// The remote sample captured with this rig's sample `local`.
    fn remote_at(&self, local: u64) -> f64 {
        AHEAD as f64 + local as f64 * (1.0 + self.ppm * 1e-6)
    }

    /// The remote frames whose last sample was captured by this rig's sample `until`.
    fn send(&mut self, until: u64) {
        while self.local(self.remote + u64::from(THEIRS)) <= until as f64 {
            let start = self.remote;
            let local = self.local(start);
            let stamped = !self.unstamped.as_ref().is_some_and(|u| u.contains(&start));
            for channel in [3u16, 4] {
                if channel == 4 && self.lose.as_ref().is_some_and(|l| l.contains(&start)) {
                    continue;
                }
                let header = AudioHeader {
                    v: PROTO_VERSION,
                    start_sample: start,
                    frames: THEIRS,
                    flags: AudioFlags::NONE,
                    capture_ns: Some(stamp(local)),
                    capture_system_ns: stamped.then(|| stamp(local)),
                    sample_rate_hz: RATE,
                    incarnation: self.incarnation,
                };
                let samples = (start..start + u64::from(THEIRS))
                    .map(|s| value(s as f64))
                    .collect();
                self.link
                    .try_send(LinkFrame::Audio(AudioFrame {
                        channel,
                        header,
                        samples,
                    }))
                    .expect("queued");
            }
            self.remote += u64::from(THEIRS);
        }
    }

    /// One of this rig's blocks, with every remote frame captured by its end.
    fn push(&mut self) {
        self.push_with(BlockFlags::NONE, true);
    }

    /// One of this rig's blocks flagged `flags`; `send`: with the remote frames captured
    /// by its end (else they wait: a stall on the link).
    fn push_with(&mut self, flags: BlockFlags, send: bool) {
        let end = self.next + u64::from(OURS);
        if send {
            self.send(end);
        }
        let mut b = Block::new(self.next, OURS, 1, flags, 0, vec![0.25; OURS as usize]);
        b.host_ns = stamp(self.next as f64);
        b.capture_stamp = true;
        self.next = end;
        let line = StampLine {
            epoch_stamp_ns: 0,
            system_ns: 0,
            ppm: 0.0,
        };
        let now = self.t0 + Duration::from_nanos(stamp(end as f64));
        let out = self.joiner.push(&[b], Some(line), now);
        self.blocks.extend(out);
    }

    fn run(&mut self, secs: f64) {
        let until = self.next + (secs * f64::from(RATE)) as u64;
        while self.next < until {
            self.push();
        }
    }

    fn report(&self) -> Option<(Vec<InputReport>, Vec<RigReport>)> {
        let mut last = None;
        while let Ok(m) = self.control.try_recv() {
            if let ControlMsg::Remote(RemoteMsg::Joined { inputs, rigs, .. }) = m {
                last = Some((inputs, rigs));
            }
        }
        last
    }

    /// Runs until the rig's report shows a stream, then starts tracking it.
    fn track(&mut self) -> u32 {
        self.run(2.0);
        let (_, rigs) = self.report().expect("reported");
        let stream = rigs[0].tracking.stream;
        self.joiner.track(RIG, stream);
        stream
    }

    /// Runs until the rig engages; the seconds it took.
    fn engage(&mut self, within: f64) -> f64 {
        let from = self.next;
        while (self.next - from) as f64 / f64::from(RATE) < within {
            self.run(1.0);
            if self.joiner.rigs[0].track.mark().is_some() {
                return (self.next - from) as f64 / f64::from(RATE);
            }
        }
        panic!("not engaged in {within} s: {:?}", self.report());
    }

    /// The blocks joined since the last call.
    fn take(&mut self) -> Vec<Block> {
        std::mem::take(&mut self.blocks)
    }
}

/// The worst error of column `col`'s resampled values against the signal where the remote
/// rig's sample time is, over the blocks' frames that are not gaps.
fn worst(p: &Pair, blocks: &[Block], col: usize) -> (f32, usize) {
    let mut worst = 0.0f32;
    let mut n = 0;
    for b in blocks {
        let gaps = b.marks.gaps(col);
        for f in 0..b.frames as usize {
            if gaps.iter().any(|g| g.contains(&(f as u32))) {
                continue;
            }
            let at = b.start_sample + f as u64;
            let want = value(p.remote_at(at));
            worst = worst.max((b.data[3 * f + col] - want).abs());
            n += 1;
        }
    }
    (worst, n)
}

#[test]
fn a_tracked_rig_hands_over_with_one_gap_block_then_resamples_onto_its_true_time() {
    let mut p = Pair::new(7.0);
    let stream = p.track();
    assert_eq!(stream, 1, "the first anchoring bumps the stream");
    let took = p.engage(40.0);
    assert!(took < 35.0, "{took}");
    // Engagement takes effect at the next released block: the hand-over, all gap.
    p.run(0.2);
    let blocks = p.take();
    let hand = blocks
        .iter()
        .position(|b| b.marks.get(1).is_some_and(|m| m.tracked.is_some()))
        .expect("tracked");
    for col in [1, 2] {
        let m = blocks[hand].marks.get(col).expect("marked");
        assert_eq!(m.gaps, vec![0..OURS], "column {col}");
        assert_eq!(m.slip, 0);
    }
    for b in &blocks[..hand] {
        assert!(b.marks.get(1).is_none_or(|m| m.tracked.is_none()));
    }
    p.run(30.0);
    let blocks = p.take();
    for b in &blocks {
        for col in [1, 2] {
            let m = b.marks.get(col).expect("every tracked block is marked");
            assert!(m.gaps.is_empty(), "gap at {} column {col}", b.start_sample);
            assert_eq!(m.slip, 0);
            assert!(!m.late);
            let ppb = m.tracked.expect("tracked");
            assert!((ppb - 7000).abs() < 300, "{ppb}");
        }
    }
    let (err, n) = worst(&p, &blocks, 1);
    assert!(n > 1_000_000);
    // A 200 Hz sine off by 0.1 sample errs by 0.003.
    assert!(err < 0.005, "{err}");
    let (inputs, rigs) = p.report().expect("reported");
    let servo = rigs[0].tracking.servo.expect("started");
    assert!(servo.engaged);
    assert_eq!(servo.reacquired, 0);
    assert_eq!(servo.stamps_from, None);
    for i in &inputs {
        assert_eq!(i.slips, 0);
        assert_eq!(i.late_frames, 0);
        let m = i.arrival_margin.expect("margin").0;
        // At least this rig's hand-off plus the 0.2 ms slack, within the link offset.
        assert!(m > 0.0 && m < p.joiner.link_seconds(), "{m}");
    }
}

#[test]
fn an_agreeing_pair_is_never_engaged_and_joins_bit_exact() {
    let mut p = Pair::new(0.0);
    p.track();
    p.run(60.0);
    let (_, rigs) = p.report().expect("reported");
    let servo = rigs[0].tracking.servo.expect("started");
    assert!(servo.status.rate_ppm.is_some());
    assert!(!servo.engaged);
    for b in p.take().iter().skip(10) {
        for col in [1, 2] {
            assert!(b.marks.get(col).is_none(), "marked at {}", b.start_sample);
        }
        for f in 0..b.frames as usize {
            let want = value((AHEAD + b.start_sample + f as u64) as f64);
            assert_eq!(b.data[3 * f + 1], want);
        }
    }
}

#[test]
fn a_stale_or_duplicate_track_is_ignored() {
    let mut p = Pair::new(7.0);
    p.run(2.0);
    let (_, rigs) = p.report().expect("reported");
    let stream = rigs[0].tracking.stream;
    p.joiner.track(RIG, stream + 1);
    p.joiner.track(RigId(9), stream);
    p.run(1.0);
    let (_, rigs) = p.report().expect("reported");
    assert!(rigs[0].tracking.servo.is_none(), "stale");
    p.joiner.track(RIG, stream);
    p.run(30.0);
    p.joiner.track(RIG, stream);
    p.run(1.0);
    let (_, rigs) = p.report().expect("reported");
    let servo = rigs[0].tracking.servo.expect("started");
    // A duplicate would have reset it: its last reset would be under a second old.
    assert_eq!(servo.last_reset.0, ResetKind::Full);
    assert!(servo.last_reset.1 > 25.0, "{servo:?}");
}

#[test]
fn a_new_incarnation_bumps_the_stream_once_and_reanchors_every_input() {
    let mut p = Pair::new(7.0);
    let stream = p.track();
    p.engage(40.0);
    p.incarnation = inc(2);
    p.run(3.0);
    let (inputs, rigs) = p.report().expect("reported");
    assert_eq!(rigs[0].tracking.stream, stream + 1);
    assert!(rigs[0].tracking.servo.is_none(), "dropped with the stream");
    for i in &inputs {
        assert_eq!(i.anchor, Some(Anchor::SystemTime));
    }
    assert!(p.joiner.rigs[0].track.mark().is_none());
    // Untracked again: the k-placed feed, no tracked marks.
    let blocks = p.take();
    let last = blocks.last().expect("blocks");
    assert!(last.marks.get(1).is_none_or(|m| m.tracked.is_none()));
}

#[test]
fn link_side_loss_resets_one_inputs_resampler_not_the_servo() {
    let mut p = Pair::new(7.0);
    p.track();
    p.engage(40.0);
    p.run(2.0);
    p.take();
    let from = p.remote + u64::from(THEIRS) * 8;
    p.lose = Some(from..from + u64::from(THEIRS) * 2);
    p.run(2.0);
    let blocks = p.take();
    let gaps = |col: usize| -> u32 {
        blocks
            .iter()
            .flat_map(|b| b.marks.gaps(col).iter().map(|g| g.end - g.start))
            .sum()
    };
    assert_eq!(gaps(1), 0);
    // The lost frames and the kernel's 27 + 28 samples about them: the input before the
    // hole, which the released blocks still need a link offset after it arrived, is kept.
    let lost = gaps(2);
    assert!(
        (2 * THEIRS + 55..2 * THEIRS + 60).contains(&lost),
        "{lost} frames of gap"
    );
    let (_, rigs) = p.report().expect("reported");
    let servo = rigs[0].tracking.servo.expect("started");
    assert_eq!(servo.last_reset.0, ResetKind::Full, "{servo:?}");
    assert!(!p.joiner.rigs[0].track.warned, "a reset's head is no fault");
    let (err, _) = worst(&p, &blocks, 2);
    assert!(err < 0.005, "{err}");
}

#[test]
fn frames_short_of_a_block_are_late_and_margin_is_measured_from_the_pushed_index() {
    let mut p = Pair::new(7.0);
    p.track();
    p.engage(40.0);
    p.run(2.0);
    p.report();
    p.take();
    // The remote rig's frames held back on the link for 0.1 s, past the link offset.
    let stall_until = p.next + u64::from(RATE) / 10;
    while p.next < stall_until {
        p.push_with(BlockFlags::NONE, false);
    }
    p.run(2.0);
    let late_blocks = p
        .take()
        .iter()
        .filter(|b| b.marks.get(1).is_some_and(|m| m.late))
        .count();
    assert!(late_blocks > 0);
    let (inputs, _) = p.report().expect("reported");
    assert!(inputs[0].late_frames > 0);
    assert_eq!(inputs[0].slips, 0, "a tracked input never slips");
}

#[test]
fn missing_stamps_coast_and_name_the_remote_rig_then_reset_the_phase() {
    let mut p = Pair::new(7.0);
    p.track();
    p.engage(40.0);
    p.run(2.0);
    let from = p.remote;
    p.unstamped = Some(from..from + 5 * u64::from(RATE));
    p.run(4.0);
    let (_, rigs) = p.report().expect("reported");
    let servo = rigs[0].tracking.servo.expect("started");
    assert_eq!(servo.stamps_from, Some(RIG));
    assert!(servo.since_stamp_s.expect("fed before") > 3.0);
    assert_eq!(servo.status.mode, ac2_resampler::servo::Mode::Coasting);
    // Still placed on the held rate: no gap.
    let blocks = p.take();
    let tail = &blocks[blocks.len() - 20..];
    let (err, n) = worst(&p, tail, 1);
    assert!(n > 0 && err < 0.005, "{err}");
    p.run(4.0);
    let (_, rigs) = p.report().expect("reported");
    let servo = rigs[0].tracking.servo.expect("started");
    assert_eq!(servo.stamps_from, None);
    assert_eq!(servo.last_reset.0, ResetKind::Phase);
}

#[test]
fn a_break_on_this_rig_resets_every_servos_phase() {
    let mut p = Pair::new(7.0);
    p.track();
    p.engage(40.0);
    p.run(2.0);
    p.push_with(BlockFlags::XRUN, true);
    p.run(1.0);
    let (_, rigs) = p.report().expect("reported");
    let servo = rigs[0].tracking.servo.expect("started");
    assert_eq!(servo.last_reset.0, ResetKind::Phase, "{servo:?}");
    // Re-acquired from two full seconds of stamps; the rate kept throughout.
    p.run(4.0);
    let blocks = p.take();
    let tail = &blocks[blocks.len() - 20..];
    assert!(tail.iter().all(|b| b.marks.gaps(1).is_empty()));
    let (err, _) = worst(&p, tail, 1);
    assert!(err < 0.005, "{err}");
}
