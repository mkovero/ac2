//! The joiner's tracked path: a remote rig whose clock runs `ppm` fast, its two inputs
//! resampled onto this rig's.

use std::ops::Range;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};

use ac2_audio::BlockFlags;
use ac2_proto::PROTO_VERSION;
use ac2_proto::frame::AudioHeader;
use ac2_proto::model::{CalStatus, Clocks, SourceInput, SourceStream, SystemClock};
use ac2_proto::units::DaemonIncarnation;

use super::super::track::ResetKind;
use super::*;
use crate::remote::stamp_noise::StampNoise;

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
    source_of(THEIRS)
}

/// The source's state, its period `theirs`.
fn source_of(theirs: u32) -> Box<SourceState> {
    let input = |channel| SourceInput {
        channel,
        spare: false,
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
            rtc: ac2_proto::model::RtcState::NotRead,
            capture: None,
            stamp_map: None,
            stamp_watch: None,
        },
        stream: Some(SourceStream {
            incarnation: inc(1),
            sample_rate_hz: RATE,
            buffer_frames: theirs,
            replaying: false,
            capture_stamps: true,
            device_latency: None,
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
    /// The remote rig's period.
    theirs: u32,
    /// (remote, local) where the rate last changed.
    origin: (u64, f64),
    /// Frames of channel 4 from these remote indices are lost on the link.
    lose: Option<Range<u64>>,
    /// A channel the source never sends: not captured there.
    silent: Option<u16>,
    /// The remote rig's frames from these indices carry no `capture_system_ns`.
    unstamped: Option<Range<u64>>,
    /// The remote rig loses this many samples of capture before its frame at this index,
    /// flagged GAP, its index counting them (as a backend with an exact frame counter or
    /// sample time does).
    gap: Option<(u64, u64)>,
    /// As `gap`, its index counting on over the loss: a device that restarted its IO (Core
    /// Audio's sample time going back, or valid again elsewhere after a stretch without one;
    /// an ASIO driver's sample position restarting), where the size is not known.
    restart: Option<(u64, u64)>,
    /// The flags of the remote rig's next frame.
    flags: AudioFlags,
    incarnation: StreamIncarnation,
    blocks: Vec<Block>,
    /// The capture stamps' noise, as the servo is configured for; none: exact stamps.
    noise: Option<StampNoise>,
    /// The remote rig's stamp line and this rig's, each with its system clock stepped; none:
    /// exact lines.
    b_line: Option<SteppedLine>,
    /// Delivery after capture, samples of this rig: the link's transit.
    transit: f64,
    a_line: Option<SteppedLine>,
    /// The remote rig's capture system times moved by ns for captures at these samples of
    /// this rig; its capture stamps and system times moved together; this rig's stamp line
    /// moved for blocks ending in them; this rig's capture stamps moved for blocks ending in
    /// them.
    their_map: Option<(Range<u64>, i64)>,
    their_stamps: Option<(Range<u64>, i64)>,
    our_map: Option<(Range<u64>, i64)>,
    our_stamps: Option<(Range<u64>, i64)>,
    /// This rig's map pairs as they stand from blocks ending at each index, in order.
    own_pairs: Vec<(u64, crate::capture_clock::PairTally)>,
}

/// A host's stamp line as the daemon fits it (`capture_clock`: a minute of pairs, one per
/// 0.25 s), its system clock stepped by `step_ns` from stamp `at_ns` on (and by each of
/// `then`), and slewed by `slew` (from stamp, ppm, until moved by ns). The stamp clock is
/// the harness's true time.
pub(super) struct SteppedLine {
    w: ac2_core::clock_map::MapWindow,
    next: u64,
    steps: Vec<(u64, i64)>,
    slew: Option<(u64, f64, i64)>,
}

impl SteppedLine {
    pub(super) fn new(at_ns: u64, step_ns: i64) -> Self {
        Self {
            w: ac2_core::clock_map::MapWindow::new(60.0, 0.25, 2.0),
            next: 0,
            steps: vec![(at_ns, step_ns)],
            slew: None,
        }
    }

    /// Stepped again by `step_ns` from stamp `at_ns` on.
    pub(super) fn then(mut self, at_ns: u64, step_ns: i64) -> Self {
        self.steps.push((at_ns, step_ns));
        self
    }

    /// Slewed at `ppm` from stamp `from_ns` until moved by `by_ns` (its sign the slew's).
    pub(super) fn slewing(mut self, from_ns: u64, ppm: f64, by_ns: i64) -> Self {
        self.slew = Some((from_ns, ppm, by_ns));
        self
    }

    /// What the system clock reads ahead of the stamp clock at stamp `t`, ns.
    fn ahead_ns(&self, t: u64) -> i64 {
        let stepped: i64 = self.steps.iter().filter(|s| t >= s.0).map(|s| s.1).sum();
        let slewed = self.slew.map_or(0, |(from, ppm, by)| {
            let moved = (t.saturating_sub(from) as f64 * ppm.abs() * 1e-6) as i64;
            moved.min(by.abs()) * by.signum()
        });
        stepped + slewed
    }

    /// The line fitted to the pairs read up to `stamp_ns`.
    pub(super) fn line(&mut self, stamp_ns: u64) -> StampLine {
        while self.next <= stamp_ns {
            let ahead = self.ahead_ns(self.next);
            self.w
                .push(self.next, self.next.saturating_add_signed(ahead));
            self.next += 250_000_000;
        }
        // Before the window spans a fit, the pair read now: a clock already off at boot.
        self.w.line().unwrap_or(StampLine {
            epoch_stamp_ns: stamp_ns,
            system_ns: stamp_ns.saturating_add_signed(self.ahead_ns(stamp_ns)),
            ppm: 0.0,
        })
    }

    /// What the line adds to stamp `stamp_ns` to make it system time, ns.
    fn offset_ns(&mut self, stamp_ns: u64) -> f64 {
        self.line(stamp_ns).system_of(stamp_ns) - stamp_ns as f64
    }
}

impl Pair {
    fn new(ppm: f64) -> Self {
        Self::of(ppm, THEIRS)
    }

    /// The remote rig's period `theirs`.
    fn of(ppm: f64, theirs: u32) -> Self {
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
            rigs: vec![(RIG, "far".to_owned(), rx)],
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
        link.try_send(LinkFrame::Source(source_of(theirs)))
            .expect("queued");
        Self {
            joiner,
            link,
            control,
            t0: Instant::now(),
            next: 0,
            remote: AHEAD,
            ppm,
            theirs,
            origin: (AHEAD, 0.0),
            lose: None,
            silent: None,
            unstamped: None,
            gap: None,
            restart: None,
            flags: AudioFlags::NONE,
            incarnation: inc(1),
            blocks: Vec::new(),
            noise: None,
            b_line: None,
            transit: 0.0,
            a_line: None,
            their_map: None,
            their_stamps: None,
            our_map: None,
            our_stamps: None,
            own_pairs: Vec::new(),
        }
    }

    /// The remote rig's capture running `secs` before this rig's: its index that much on.
    fn head_start(mut self, secs: f64) -> Self {
        self.remote = AHEAD + (secs * f64::from(RATE)) as u64;
        self.origin = (self.remote, 0.0);
        self
    }

    /// With the stamp noise the servo is configured for.
    fn noisy(ppm: f64, seed: u64) -> Self {
        let mut p = Self::new(ppm);
        p.noise = Some(StampNoise::new(seed, RATE, THEIRS));
        p
    }

    /// This rig's (fractional) sample captured with remote sample `remote`.
    fn local(&self, remote: u64) -> f64 {
        self.origin.1 + (remote - self.origin.0) as f64 / (1.0 + self.ppm * 1e-6)
    }

    /// The remote sample captured with this rig's sample `local`, on the rate since the
    /// last step.
    fn remote_at(&self, local: u64) -> f64 {
        self.origin.0 as f64 + (local as f64 - self.origin.1) * (1.0 + self.ppm * 1e-6)
    }

    /// The remote rig's clock steps to `ppm` from its next frame.
    fn step(&mut self, ppm: f64) {
        self.origin = (self.remote, self.local(self.remote));
        self.ppm = ppm;
    }

    /// This rig's (fractional) sample at which the remote frame ending before remote sample
    /// `end` arrives. The source's fan-out hands frames on at a timer of its nominal period
    /// on its own monotonic clock (the harness's true time, this rig's sample clock), which
    /// the audio callback cannot wake: each frame waits from its capture end to the next
    /// tick, a phase in `[0, period)` that walks at the source's rate against true time and
    /// wraps by a period. Then the link's transit.
    fn arrival(&self, end: u64) -> f64 {
        let p = f64::from(self.theirs);
        (self.local(end) / p).ceil() * p + self.transit
    }

    /// The remote frames handed on and delivered by this rig's sample `until`.
    fn send(&mut self, until: u64) {
        loop {
            if let Some((at, lost)) = self.gap
                && at == self.remote
            {
                self.remote += lost;
                self.gap = None;
                self.flags = AudioFlags::GAP;
            }
            if let Some((at, lost)) = self.restart
                && at == self.remote
            {
                self.origin = (at, self.local(at) + lost as f64 / (1.0 + self.ppm * 1e-6));
                self.restart = None;
                self.flags = AudioFlags::GAP;
            }
            if self.arrival(self.remote + u64::from(self.theirs)) > until as f64 {
                break;
            }
            let start = self.remote;
            let local = self.local(start);
            let stamped = !self.unstamped.as_ref().is_some_and(|u| u.contains(&start));
            let line_ns = self
                .b_line
                .as_mut()
                .map_or(0.0, |l| l.offset_ns(stamp(local)));
            let system = local
                + self
                    .noise
                    .as_mut()
                    .map_or(0.0, |n| n.next_s() * f64::from(RATE))
                + line_ns * 1e-9 * f64::from(RATE);
            let moved = |m: &Option<(Range<u64>, i64)>| {
                m.as_ref()
                    .filter(|m| m.0.contains(&(local as u64)))
                    .map_or(0.0, |m| m.1 as f64 * 1e-9 * f64::from(RATE))
            };
            let (map, stamps) = (moved(&self.their_map), moved(&self.their_stamps));
            for channel in [3u16, 4] {
                if self.silent == Some(channel)
                    || channel == 4 && self.lose.as_ref().is_some_and(|l| l.contains(&start))
                {
                    continue;
                }
                let header = AudioHeader {
                    v: PROTO_VERSION,
                    start_sample: start,
                    frames: self.theirs,
                    flags: self.flags,
                    capture_ns: Some(stamp(local + stamps)),
                    capture_system_ns: stamped.then(|| stamp(system + stamps + map)),
                    sample_rate_hz: RATE,
                    incarnation: self.incarnation,
                };
                let samples = (start..start + u64::from(self.theirs))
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
            self.remote += u64::from(self.theirs);
            self.flags = AudioFlags::NONE;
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
        if let Some((r, ns)) = &self.our_stamps
            && r.contains(&end)
        {
            b.host_ns = b.host_ns.saturating_add_signed(*ns);
        }
        b.capture_stamp = true;
        self.next = end;
        let mut line = match &mut self.a_line {
            Some(l) => l.line(stamp(end as f64)),
            None => StampLine {
                epoch_stamp_ns: 0,
                system_ns: 0,
                ppm: 0.0,
            },
        };
        if let Some((r, ns)) = &self.our_map
            && r.contains(&end)
        {
            line.system_ns = line.system_ns.saturating_add_signed(*ns);
        }
        while let Some(&(at, t)) = self.own_pairs.first()
            && at <= end
        {
            self.joiner.own_pairs(t);
            self.own_pairs.remove(0);
        }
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

#[path = "join_fallback_tests.rs"]
mod fallback;

#[path = "join_redecide_tests.rs"]
mod redecide;

#[path = "join_anchoring_tests.rs"]
mod anchoring;

#[path = "join_split_tests.rs"]
mod split;

#[path = "join_moved_tests.rs"]
mod moved;

#[test]
fn a_tracked_rig_hands_over_then_resamples_onto_its_true_time() {
    let mut p = Pair::new(7.0);
    let stream = p.track();
    assert_eq!(stream, 1, "the first anchoring bumps the stream");
    // Acquired in about 23 s, then the fast tier's five stamps.
    let took = p.engage(100.0);
    assert!((20.0..35.0).contains(&took), "{took}");
    // Engagement takes effect at the next released block: the hand-over, from the count
    // path (`join_fallback_tests`), then the servo's.
    p.run(0.2);
    let blocks = p.take();
    let hand = blocks
        .iter()
        .position(|b| b.marks.get(1).is_some_and(|m| m.tracked.is_some()))
        .expect("tracked");
    for col in [1, 2] {
        let m = blocks[hand].marks.get(col).expect("marked");
        assert!(m.gaps.is_empty(), "column {col}");
        assert!(m.switched, "column {col}");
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
        // The hand-over moves the map, no audio: no slip counted.
        assert_eq!(i.slips, 0, "{i:?}");
        assert_eq!(i.late_frames, 0);
        let m = i.arrival_margin.expect("margin").0;
        // At least this rig's hand-off plus the 0.2 ms slack, within the link offset.
        assert!(m > 0.0 && m < p.joiner.link_seconds(), "{m}");
    }
}

/// With the stamp noise the servo is configured for: a seed whose rate stands beyond 3 sd
/// for twenty stamps in a row from about 95 s, which one crossing would have engaged.
#[test]
fn an_agreeing_pair_is_never_engaged_and_joins_bit_exact() {
    let mut p = Pair::noisy(0.0, 54);
    p.track();
    p.run(130.0);
    let (_, rigs) = p.report().expect("reported");
    let servo = rigs[0].tracking.servo.expect("started");
    assert!(servo.status.rate_ppm.is_some());
    assert!(!servo.engaged);
    let blocks = p.take();
    // Placed by whole samples from noisy stamps: the offset is AHEAD give or take the
    // stamps' scatter, then held.
    let b = &blocks[10];
    let at = |k: u64, b: &Block| {
        (0..b.frames as usize)
            .all(|f| b.data[3 * f + 1] == value((k + b.start_sample + f as u64) as f64))
    };
    let k = (AHEAD - 50..AHEAD + 50)
        .find(|&k| at(k, b))
        .expect("bit-exact at some offset");
    for b in blocks.iter().skip(10) {
        for col in [1, 2] {
            assert!(b.marks.get(col).is_none(), "marked at {}", b.start_sample);
        }
        assert!(at(k, b), "moved at {}", b.start_sample);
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
    p.engage(100.0);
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
fn link_side_loss_is_a_zero_filled_hole_marked_gap_on_its_input_alone() {
    let mut p = Pair::new(7.0);
    p.track();
    p.engage(100.0);
    p.run(2.0);
    p.take();
    let (_, rigs) = p.report().expect("reported");
    let before = rigs[0].tracking.servo.expect("started");
    let base = |p: &Pair| p.joiner.inputs[1].track.as_ref().map(|t| t.base());
    let base_before = base(&p);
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
    // The other input of the rig: untouched.
    assert_eq!(gaps(1), 0);
    let (err, _) = worst(&p, &blocks, 1);
    assert!(err < 0.005, "{err}");
    // The lost frames and the kernel's 27 + 28 samples about them, in one span: zeros held
    // their place, so the input before the hole, which the released blocks still need a
    // link offset after it arrived, is kept, and the resampler not started over.
    let lost = gaps(2);
    assert!(
        (2 * THEIRS + 55..2 * THEIRS + 60).contains(&lost),
        "{lost} frames of gap"
    );
    let spans: Vec<_> = blocks
        .iter()
        .flat_map(|b| {
            b.marks
                .gaps(2)
                .iter()
                .map(move |g| b.start_sample + u64::from(g.start))
        })
        .collect();
    assert!(
        spans.len() <= 2,
        "one span, split at most by a block edge: {spans:?}"
    );
    assert_eq!(base(&p), base_before, "the resampler kept its input");
    assert!(!p.joiner.rigs[0].track.warned, "a hole is no fault");
    // Outside the hole's span the input is placed as before.
    let (err, _) = worst(&p, &blocks, 2);
    assert!(err < 0.005, "{err}");
    // The servo: no reset, no stamp lost (the other channel carries the stamps too).
    let (inputs, rigs) = p.report().expect("reported");
    let servo = rigs[0].tracking.servo.expect("started");
    assert_eq!(servo.last_reset, (ResetKind::Full, servo.last_reset.1));
    assert!(servo.last_reset.1 > before.last_reset.1, "{servo:?}");
    assert_eq!(servo.reacquired, 0);
    assert!(servo.engaged);
    // Loss is a gap, not late audio.
    assert_eq!(inputs[1].late_frames, 0);
}

/// Frames that never come in time: a gap, not late audio, so loss raises no cue to lengthen
/// the link offset.
#[test]
fn frames_lost_past_the_link_offset_are_a_gap_not_late() {
    let mut p = Pair::new(7.0);
    p.track();
    p.engage(100.0);
    p.run(2.0);
    p.take();
    let from = p.remote;
    p.lose = Some(from..from + u64::from(RATE));
    p.run(3.0);
    let blocks = p.take();
    let gap: u32 = blocks
        .iter()
        .flat_map(|b| b.marks.gaps(2).iter().map(|g| g.end - g.start))
        .sum();
    assert!(gap >= RATE, "{gap}");
    assert!(
        blocks
            .iter()
            .all(|b| b.marks.get(2).is_none_or(|m| !m.late))
    );
    let (inputs, _) = p.report().expect("reported");
    assert_eq!(inputs[1].late_frames, 0);
    assert_eq!(inputs[0].late_frames, 0);
}

#[test]
fn a_stalled_frame_is_late_and_the_margin_falls_by_the_stall() {
    let mut p = Pair::new(7.0);
    p.track();
    p.engage(100.0);
    p.run(2.0);
    p.take();
    let (inputs, _) = p.report().expect("reported");
    let steady = inputs[0].arrival_margin.expect("margin").0;
    let slips = inputs[0].slips;
    assert_eq!(inputs[0].late_frames, 0);
    // The remote rig's frames held back on the link 50 ms past the margin, then arriving at
    // once.
    let stall_s = steady + 0.05;
    let stall_until = p.next + (stall_s * f64::from(RATE)) as u64;
    while p.next < stall_until {
        p.push_with(BlockFlags::NONE, false);
    }
    // Past the next once-a-second report.
    p.run(2.0);
    let blocks = p.take();
    let late_blocks = blocks
        .iter()
        .filter(|b| b.marks.get(1).is_some_and(|m| m.late))
        .count();
    let (inputs, _) = p.report().expect("reported");
    // The margin, measured from the pushed index to each pulled block's end, fell by the
    // stall, less up to a block of this rig (the stall ends at a block's end) and a remote
    // frame (input counts once a whole frame is in).
    let low = inputs[0].arrival_margin.expect("margin").0;
    let block = f64::from(OURS + THEIRS) / f64::from(RATE);
    let fell = steady - low;
    assert!(
        fell <= stall_s + 1e-3 && fell > stall_s - 1.5 * block,
        "steady {steady} s, during the stall {low} s"
    );
    // Frames came after blocks wanting them were released: late, and marked so.
    assert!(low < 0.0, "{low}");
    assert!(late_blocks > 0);
    assert!(inputs[0].late_frames > 0);
    assert_eq!(inputs[0].slips, slips, "a tracked input never slips");
}

#[test]
fn missing_stamps_coast_and_name_the_remote_rig_then_reset_the_phase() {
    let mut p = Pair::new(7.0);
    p.track();
    p.engage(100.0);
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
    p.engage(100.0);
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

/// What a recording notes of a tracked rig's columns, from the joined blocks' marks: tracking
/// starting; the count path's blocks while the servo re-acquires (its phase or in full) as
/// placed as sent, then tracked again, at the new rate after a full re-acquire; tracking
/// stopping. Not a gap of whole blocks the servo still places.
#[test]
fn slow_a_recording_notes_tracking_the_count_path_and_full_reacquires() {
    use crate::jobs::record::Placements;
    // Stamp noise moves the servo's rate each second, as on a real link.
    let mut p = Pair::noisy(7.0, 9);
    let mut notes = Placements::default();
    // Column 2: the input whose frames are lost below.
    let mut entries: Vec<(u64, Option<i64>)> = Vec::new();
    let mut gap_blocks = 0;
    let mut note = |p: &mut Pair, entries: &mut Vec<(u64, Option<i64>)>| {
        for b in p.take() {
            if matches!(b.marks.gaps(2), [g] if *g == (0..OURS)) {
                gap_blocks += 1;
            }
            let tracked = b.marks.get(2).and_then(|m| m.tracked);
            if notes.changed(0, 1, tracked) {
                entries.push((b.start_sample, tracked));
            }
        }
        gap_blocks
    };
    p.track();
    p.engage(100.0);
    p.run(5.0);
    let handed_over = note(&mut p, &mut entries);
    assert_eq!(entries.len(), 2, "{entries:?}");
    assert_eq!(entries[0].1, None);
    let first = entries[1].1.expect("tracked");
    // A phase re-acquire: a break on this rig.
    p.push_with(BlockFlags::XRUN, true);
    p.run(5.0);
    note(&mut p, &mut entries);
    assert_eq!(entries.len(), 4, "{entries:?}");
    assert_eq!(
        entries[2].1, None,
        "the count path while the phase re-acquires"
    );
    assert_eq!(
        entries[3].1,
        Some(first),
        "the mark's rate held across a phase reset"
    );
    // A whole-block gap on one input: its frames lost on the link.
    let from = p.remote + u64::from(THEIRS) * 8;
    p.lose = Some(from..from + u64::from(OURS) * 3);
    p.run(5.0);
    assert!(
        note(&mut p, &mut entries) > handed_over,
        "whole blocks of gap"
    );
    assert_eq!(entries.len(), 4, "a gap is no entry: {entries:?}");
    // A rate step: the servo re-acquires in full, and the mark takes the new rate once.
    p.step(12.6);
    for _ in 0..60 {
        p.run(1.0);
        note(&mut p, &mut entries);
    }
    let (_, rigs) = p.report().expect("reported");
    assert_eq!(rigs[0].tracking.servo.expect("started").reacquired, 1);
    assert_eq!(entries.len(), 6, "{entries:?}");
    assert_eq!(entries[4].1, None, "the count path while it re-acquires");
    let second = entries[5].1.expect("tracked");
    assert_ne!(second, first);
    assert!((second as f64 * 1e-3 - 12.6).abs() < 2.0, "{second}");
    // A new incarnation: tracking stops with the stream.
    p.incarnation = inc(2);
    p.run(3.0);
    note(&mut p, &mut entries);
    assert_eq!(entries.len(), 7, "{entries:?}");
    assert_eq!(entries[6].1, None);
}

/// A gap on the remote rig, flagged GAP, its index counting the loss or (an IO restart)
/// counting on over it while its capture time jumps. The servo re-acquires the phase (rate
/// kept, no re-acquire counted), every input's resampler starts over at the flagged frame,
/// the cross-rate windows do not read the jump as a rate, and the inputs are placed on the
/// new capture times after it.
#[test]
fn a_gap_on_the_remote_rig_resets_the_phase_and_every_resampler() {
    for counted in [true, false] {
        gap_on_the_remote_rig(counted);
    }
}

fn gap_on_the_remote_rig(counted: bool) {
    eprintln!("the index counting the loss: {counted}");
    let mut p = Pair::new(7.0);
    p.track();
    p.engage(100.0);
    p.run(2.0);
    p.take();
    let at = p.remote + u64::from(THEIRS) * 4;
    let flagged = if counted {
        p.gap = Some((at, 2400));
        at + 2400
    } else {
        p.restart = Some((at, 2400));
        at
    };
    // Past the next once-a-second report.
    p.run(2.0);
    let (_, rigs) = p.report().expect("reported");
    let servo = rigs[0].tracking.servo.expect("started");
    assert_eq!(servo.last_reset.0, ResetKind::Phase, "{servo:?}");
    assert!(servo.engaged);
    assert_eq!(servo.reacquired, 0);
    for i in &p.joiner.inputs {
        assert_eq!(
            i.track.as_ref().map(|t| t.base()),
            Some(flagged),
            "slot {}",
            i.slot
        );
    }
    p.run(5.0);
    let blocks = p.take();
    for col in [1, 2] {
        // While the phase re-acquires, the count path takes the column.
        assert!(
            blocks.iter().any(|b| b.marks.counted(col)),
            "column {col} counted"
        );
        let gap: u32 = blocks
            .iter()
            .flat_map(|b| b.marks.gaps(col).iter().map(|g| g.end - g.start))
            .sum();
        eprintln!("column {col}: {gap} samples of gap");
        assert!(gap <= 2 * RATE, "column {col}: {gap}");
        // The servo places the new capture times where the lost span left them: the input's
        // map never moved, whatever the count path slipped by meanwhile.
        assert_eq!(fallback::slips(&blocks, col), 0, "column {col}");
    }
    // The frames behind the remote gap, waited for on the count path while the phase
    // re-acquires, were never sent: none is late.
    for i in &p.joiner.inputs {
        assert_eq!(i.late, 0, "slot {}", i.slot);
    }
    let (_, rigs) = p.report().expect("reported");
    let servo = rigs[0].tracking.servo.expect("started");
    assert_eq!(servo.reacquired, 0);
    assert!((servo.status.rate_ppm.expect("acquired") - 7.0).abs() < 0.5);
    for (ppm, _) in [rigs[0].short, rigs[0].long].into_iter().flatten() {
        assert!((ppm - 7.0).abs() < 1.0, "the windows read {ppm} ppm");
    }
    let tail = &blocks[blocks.len() - 20..];
    assert!(tail.iter().all(|b| b.marks.gaps(1).is_empty()));
    let (err, n) = worst(&p, tail, 1);
    assert!(n > 0 && err < 0.005, "{err}");
}
