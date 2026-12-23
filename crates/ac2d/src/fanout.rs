//! Capture fan-out: the one consumer of the stream's capture ring.
//!
//! The audio callback only writes the wait-free ring (no allocation, no syscall, so it
//! cannot wake anyone). This thread therefore wakes on a fixed hand-off period, pops every
//! whole block that arrived since, and hands the lot to every attached job as one shared
//! [`Batch`]: one wakeup per hand-off for the fan-out and for each job, however short the
//! device period. A job that falls behind by more than [`JOB_QUEUE_S`] of audio loses
//! batches, counted for the health meter ([`FanoutLoad`]); it sees the gap as a jump in
//! `start_sample` and restarts its averages, it never splices.
//!
//! Per-channel block statistics (sum of squares, peak) are computed once, when a block is
//! popped, and travel with it: the running levels for `cal.spl`, the stream meters
//! published from here, and every job's own meters all read them instead of rescanning
//! the samples. The stream's programme meters take each batch on workers of their own
//! ([`crate::stream_meters`]). The fan-out also watches for configuration changes.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::time::{Duration, Instant};

use ac2_audio::timer::{Sleeper, Waker};
use ac2_audio::{BlockFlags, Delivery, DuplexStream};
use ac2_proto::frame::LevelsMark;
use ac2_proto::model::StopCause;
use ac2_proto::units::{Rev, RigId, SampleIndex, StreamEpoch, WallNs};

use crate::batch_pool::Pool;
use crate::burst::BurstDetector;
use crate::capture_clock::CaptureClock;
use crate::control::ControlMsg;
use crate::hop_wake::{HopWake, WakeLog, in_by, next_frame_end, schedule};
use crate::jobs::meters::{StreamLevels, meter_period};
use crate::jobs::{Emitter, JobEnv, JobMsg};
use crate::load::{FanoutLoad, PassMeter};
use crate::remote::ColumnMarks;
use crate::remote::join::Joiner;
use crate::remote::peer_levels::RemoteRows;
use crate::remote::standing::{LocalClock, LocalMark};
use crate::remote::tap::SourceTap;
use crate::stamp_trace::StampTrace;
use crate::stream_meters::{Part, StreamMeters, Workers};
use crate::time_base::TimeBase;
use crate::util::wall_ns;

/// Sum of squares and peak magnitude of one channel of one block.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct ChanStats {
    pub(crate) sum_sq: f64,
    pub(crate) peak: f32,
}

/// One captured block.
#[derive(Debug)]
pub(crate) struct Block {
    /// Stream sample index of the first frame.
    pub(crate) start_sample: u64,
    pub(crate) frames: u32,
    pub(crate) channels: u16,
    pub(crate) flags: BlockFlags,
    /// Daemon wall clock when the fan-out received the block (Unix ns).
    pub(crate) wall_ns: u64,
    /// The backend's host-clock stamp of the block: when its first frame was sampled where
    /// the backend estimates it, else when its callback ran.
    pub(crate) host_ns: u64,
    /// `host_ns` is the backend's capture stamp, not the callback's time.
    pub(crate) capture_stamp: bool,
    /// When the block's callback ran, on the backend's clock: about when it arrived.
    pub(crate) callback_ns: u64,
    /// The joined feed's marks on its remote columns (`crate::remote::join`).
    pub(crate) marks: ColumnMarks,
    /// Interleaved samples.
    pub(crate) data: Vec<f32>,
    /// Per block channel.
    pub(crate) stats: Vec<ChanStats>,
}

impl Block {
    /// A block of interleaved `data`, its statistics computed.
    #[cfg(test)]
    pub(crate) fn new(
        start_sample: u64,
        frames: u32,
        channels: u16,
        flags: BlockFlags,
        wall_ns: u64,
        data: Vec<f32>,
    ) -> Self {
        let mut b = Self {
            start_sample,
            frames,
            channels,
            flags,
            wall_ns,
            host_ns: wall_ns,
            capture_stamp: false,
            callback_ns: wall_ns,
            marks: ColumnMarks::default(),
            data,
            stats: Vec::new(),
        };
        b.compute_stats();
        b
    }

    pub(crate) fn end_sample(&self) -> u64 {
        self.start_sample + u64::from(self.frames)
    }

    /// Whether averages over block channels `columns` restart before this block: its
    /// samples do not continue the previous block's, or a remote column among them has a
    /// gap or a slip.
    pub(crate) fn restarts_averages(&self, columns: &[usize]) -> bool {
        self.flags.breaks_continuity() || columns.iter().any(|&c| self.marks.breaks(c))
    }

    /// Copies block channel `ch` into `out`.
    pub(crate) fn channel_into(&self, ch: usize, out: &mut Vec<f32>) {
        out.clear();
        let n = usize::from(self.channels);
        out.extend(self.data.iter().skip(ch).step_by(n.max(1)).copied());
    }

    /// One pass over the interleaved samples, all channels at once.
    pub(crate) fn compute_stats(&mut self) {
        let n = usize::from(self.channels).max(1);
        self.stats.clear();
        self.stats.resize(n, ChanStats::default());
        for frame in self.data.chunks_exact(n) {
            for (st, &v) in self.stats.iter_mut().zip(frame) {
                st.sum_sq += f64::from(v) * f64::from(v);
                st.peak = st.peak.max(v.abs());
            }
        }
    }
}

/// Blocks popped in one hand-off, shared by every job.
pub(crate) type Batch = Arc<Vec<Block>>;

/// Per-input running mean square, f64 bits; read by `cal.spl` and `cal.spl_electrical`.
/// Two time constants: the 1 s one is the reading, the 0.2 s one tells whether the level
/// has been steady long enough for the slow one to have settled ([`Self::settled`]). Beside
/// them, where the input last reached full scale: a clipped tone reads low, so a
/// calibration taken from it would be wrong by an unknown amount.
#[derive(Debug)]
pub(crate) struct InputMeters {
    ms: Box<[AtomicU64]>,
    /// One past the last sample of the newest block that reached [`CLIP_FULL_SCALE`]; 0 =
    /// never.
    clip_end: Box<[AtomicU64]>,
    /// Samples up to the newest block's end over which the two mean squares have
    /// agreed without a break.
    agreed: Box<[AtomicU64]>,
}

/// Sample magnitude counted as clipping: within 0.01 dB of full scale.
pub(crate) const CLIP_FULL_SCALE: f32 = 0.9989;

/// Time constants of [`InputMeters`], s.
const METER_SLOW_S: f64 = 1.0;
const METER_FAST_S: f64 = 0.2;

/// Largest difference between the two mean squares of [`InputMeters`] that counts as
/// agreement, dB.
const METER_AGREE_DB: f64 = 0.05;

/// How long they must have agreed for a settled reading, s of audio.
const METER_SETTLED_S: f64 = 1.0;

/// An input reading no more than this carries no signal to calibrate on, dBFS.
pub(crate) const CAL_FLOOR_DBFS: f64 = -80.0;

impl InputMeters {
    fn new(channels: usize) -> Self {
        Self {
            ms: (0..channels).map(|_| AtomicU64::new(0)).collect(),
            clip_end: (0..channels).map(|_| AtomicU64::new(0)).collect(),
            agreed: (0..channels).map(|_| AtomicU64::new(0)).collect(),
        }
    }

    /// One past the last sample of the newest block in which block channel `ch` reached
    /// full scale, `None` if it never did.
    pub(crate) fn clipped_until(&self, ch: usize) -> Option<u64> {
        let v = self.clip_end.get(ch)?.load(Ordering::Acquire);
        (v > 0).then_some(v)
    }

    /// Mean square of block channel `ch` (τ = 1 s).
    pub(crate) fn mean_square(&self, ch: usize) -> Option<f64> {
        Some(f64::from_bits(self.ms.get(ch)?.load(Ordering::Acquire)))
    }

    /// Whether the τ = 1 s mean square of block channel `ch` has settled on a steady level:
    /// the fast one has agreed with it through the last second of audio. Agreement at one
    /// instant is not enough: when a tone follows a louder and then a quieter sound, the
    /// rising fast mean crosses the slow one while both are still far below the tone.
    ///
    /// With `R` = fast − slow, a constant input `x` gives x − slow = 1.25·R + 0.25·R′, so
    /// |R| ≤ ε through a second bounds the mean of x − slow over it by 1.75·ε, and its value
    /// at the end, decaying with τ = 1 s, by 1.02·ε: 0.05 dB.
    pub(crate) fn settled(&self, ch: usize, rate: f64) -> bool {
        self.agreed
            .get(ch)
            .is_some_and(|a| a.load(Ordering::Acquire) as f64 >= METER_SETTLED_S * rate)
    }
}

/// The next whole captured block, stamped with the daemon's wall clock. `reuse` is a block
/// whose buffers may be refilled instead of allocating new ones.
pub(crate) fn pop_block_into(stream: &mut DuplexStream, reuse: Option<Block>) -> Option<Block> {
    stream.capture().pop_with(|h, a, b| {
        let mut block = reuse.unwrap_or_else(|| Block {
            start_sample: 0,
            frames: 0,
            channels: 0,
            flags: BlockFlags::NONE,
            wall_ns: 0,
            host_ns: 0,
            capture_stamp: false,
            callback_ns: 0,
            marks: ColumnMarks::default(),
            data: Vec::with_capacity(a.len() + b.len()),
            stats: Vec::new(),
        });
        block.start_sample = h.start_sample;
        block.frames = h.frames;
        block.channels = h.channels;
        block.flags = h.flags;
        block.wall_ns = wall_ns();
        block.host_ns = h.capture_ns.unwrap_or(h.callback_ns);
        block.capture_stamp = h.capture_ns.is_some();
        block.callback_ns = h.callback_ns;
        block.marks.clear();
        block.data.clear();
        block.data.extend_from_slice(a);
        block.data.extend_from_slice(b);
        block.compute_stats();
        block
    })
}

/// [`pop_block_into`] with fresh buffers.
pub(crate) fn pop_block(stream: &mut DuplexStream) -> Option<Block> {
    pop_block_into(stream, None)
}

/// What a job and the fan-out share about the job's queue.
#[derive(Debug, Default)]
pub(crate) struct Queue {
    /// Frames sent and not yet consumed by the job.
    pub(crate) frames: AtomicU64,
    /// Queued frames at which a job sleeping through hand-offs is woken
    /// ([`crate::jobs::Analysis::frames_needed`]); 0 while it wakes for every hand-off.
    pub(crate) wake_at: AtomicU64,
    /// Frames this consumer may have queued; 0 = [`JOB_QUEUE_S`] of audio.
    pub(crate) limit: AtomicU64,
    /// One past the last sample of the block that completes the job's next result, as of
    /// its last drain ([`crate::jobs::Analysis::frames_needed`] past the audio it took); 0
    /// before it has said.
    pub(crate) due: AtomicU64,
    /// The job's passes, for the health meter; a pass's budget is the audio it took in.
    pub(crate) busy: PassMeter,
    /// The stream's sample rate, to put the audio a pass took in on time.
    pub(crate) rate_hz: AtomicU64,
    /// The consumer's thread ended (meter workers): found without sending to it.
    pub(crate) gone: AtomicBool,
}

/// What the fan-out feeds one job through.
pub(crate) struct JobFeed {
    pub(crate) tx: Sender<JobMsg>,
    pub(crate) queue: Arc<Queue>,
    /// The job's thread, unparked once `queue.wake_at` frames are queued.
    pub(crate) thread: std::thread::Thread,
    /// The job's results come every this many samples, on whole device periods
    /// ([`crate::jobs::Analysis::frame_hop`]): while it is attached the fan-out wakes for
    /// the block that completes each ([`HopWake`]).
    pub(crate) per_period: Option<u64>,
}

pub(crate) enum FanoutMsg {
    Attach(u64, JobFeed),
    /// A job reading a remote input: it is fed the joined feed.
    AttachJoined(u64, JobFeed),
    /// Serve the captured channels to other rigs (`None`: stop).
    Tap(Option<Box<SourceTap>>),
    /// Join the remote inputs into the stream's blocks (`None`: no remote input).
    Join(Option<Box<Joiner>>),
    /// Start the clock servo of a remote rig's stream in the joiner.
    Track {
        rig: RigId,
        stream: u32,
    },
    /// Run this once every message sent before it is handled.
    Then(Box<dyn FnOnce() + Send>),
    Detach(u64),
    /// Publish the stream input meters of a stream capturing `input_map`, stamped with
    /// `config_rev`.
    Levels {
        env: JobEnv,
        input_map: Vec<u16>,
        /// The remote inputs, their rows read from their rigs' own meters.
        remote: RemoteRows,
        config_rev: Rev,
        /// The programme meters' workers.
        workers: Workers,
        /// Where this rig's own timing mark goes for the links to other rigs.
        local: Arc<LocalClock>,
    },
    /// A meter worker's readings of a frame.
    MeterPart(Part),
    /// The system clock's status, as the control thread read it.
    SystemClock(ac2_proto::model::SystemClock),
    Stop,
}

/// Running fan-out thread.
pub(crate) struct Fanout {
    tx: Sender<FanoutMsg>,
    /// Ends the thread's sleep between hand-offs, so a message is handled at once.
    pub(crate) waker: Waker,
    thread: Option<std::thread::JoinHandle<()>>,
    pub(crate) meters: Arc<InputMeters>,
    /// One past the newest captured sample.
    pub(crate) latest: Arc<AtomicU64>,
    /// How busy the fan-out and its jobs are, and what they lost.
    pub(crate) load: Arc<FanoutLoad>,
    pub(crate) sample_rate: u32,
    /// Where the meter workers answer.
    pub(crate) answers: Sender<Part>,
}

/// The capture clock is measured over the last minute of stamps (`docs/design/multi-rig.md`
/// §4, [`CaptureClock`]) and read every 5 s of audio.
pub(crate) const CLOCK_EVERY_S: f64 = 5.0;

/// Time to wait for the final fade-out before tearing the stream down regardless.
const STOP_TIMEOUT: Duration = Duration::from_millis(300);

/// Audio a job may have queued. More means the job cannot keep up; it loses blocks and
/// restarts rather than lagging further. Counted in time, not blocks, so a short device
/// period does not shrink it.
pub(crate) const JOB_QUEUE_S: f64 = 2.0;

/// Most blocks popped in one hand-off: the capture ring holds about 2 s, so this only
/// bounds one pass after a long stall rather than limiting normal operation.
const MAX_BATCH: usize = 4096;

/// How often captured audio is handed on. Jobs publish at most `fps` times a second and
/// the stream meters [`ac2_proto::frame::METER_FPS`] times; handing off at twice the
/// meter rate (or the publish rate, if faster) lets both publish on schedule while every
/// thread downstream wakes once per hand-off rather than once per device period. Never
/// shorter than one device period: waking between blocks finds nothing.
pub(crate) fn handoff_period(fps: u32, block_period: Option<Duration>) -> Duration {
    let publish = Duration::from_secs_f64(1.0 / f64::from(fps.max(1)));
    let p = publish.min(meter_period() / 2);
    block_period.map_or(p, |b| p.max(b))
}

/// Silence that counts as a stopped stream: 20 device periods, never under 1 s. A device
/// on its own clock delivers a block every period, so 20 missing in a row is no scheduling
/// hiccup (an overloaded machine late by a few periods catches up with a burst) but a
/// device or server that stopped; the 1 s floor keeps short periods (2.7 ms at 128 / 48 kHz)
/// from calling a page fault or a busy CPU an outage, and bounds the wait at large ones
/// (8192 / 44.1 kHz = 186 ms, 3.7 s) so the operator learns of it within seconds. A
/// stream a test steps by hand ([`Delivery::Stepped`]) is never stopped: its pauses are
/// the test's.
pub(crate) fn stall_after(delivery: Delivery, block_period: Option<Duration>) -> Option<Duration> {
    const PERIODS: u32 = 20;
    const FLOOR: Duration = Duration::from_secs(1);
    match delivery {
        Delivery::Stepped => None,
        Delivery::Device => Some(block_period.map_or(FLOOR, |p| (p * PERIODS).max(FLOOR))),
    }
}

impl Fanout {
    /// A `lossless` stream (a replay, which can wait) is popped only as fast as every
    /// consumer takes its audio, so nobody ever loses a block; a device stream is popped
    /// whole at every hand-off, and a consumer that falls behind loses batches.
    pub(crate) fn spawn(
        stream: DuplexStream,
        epoch: StreamEpoch,
        to_control: Sender<ControlMsg>,
        fps: u32,
        lossless: bool,
        marks: Option<Arc<crate::remote::replay::ReplayMarks>>,
    ) -> std::io::Result<Self> {
        let n = stream.negotiated();
        let channels = usize::from(n.input_channels);
        let rate = f64::from(n.sample_rate);
        let block_period = n
            .buffer_frames
            .filter(|&f| f > 0 && rate > 0.0)
            .map(|f| Duration::from_secs_f64(f64::from(f) / rate));
        let bursts = BurstDetector::new(n.sample_rate, crate::burst::label(n));
        let sample_rate = n.sample_rate;
        let (tx, rx) = std::sync::mpsc::channel();
        let (answers, parts) = std::sync::mpsc::channel();
        let (sleeper, waker) = ac2_audio::timer::sleeper()?;
        let meters = Arc::new(InputMeters::new(channels));
        let latest = Arc::new(AtomicU64::new(0));
        let m = Arc::clone(&meters);
        let l = Arc::clone(&latest);
        let load = Arc::new(FanoutLoad::new(Instant::now()));
        let cfg = Config {
            load: Arc::clone(&load),
            epoch,
            rate,
            sample_rate: n.sample_rate,
            handoff: handoff_period(fps, block_period),
            block_period,
            lossless: lossless.then(|| u64::from(n.buffer_frames.unwrap_or(4096).max(1))),
            stall_after: stall_after(n.delivery, block_period),
            marks,
        };
        let thread = std::thread::Builder::new()
            .name("ac2d-fanout".into())
            .spawn(move || {
                // The capture ring holds about 2 s. Windows lifts an ordinary thread that
                // busy analysis threads starve only after about 4 s, so this one asks for
                // audio scheduling there instead.
                let _pro_audio = ac2_audio::timer::pro_audio_thread()
                    .inspect_err(|e| tracing::warn!("no MMCSS audio scheduling: {e}"));
                let wait = Wait { rx, parts, sleeper };
                run(stream, &wait, &cfg, &to_control, &m, &l, bursts);
            })?;
        Ok(Self {
            tx,
            waker,
            thread: Some(thread),
            meters,
            latest,
            load,
            sample_rate,
            answers,
        })
    }

    fn send(&self, m: FanoutMsg) {
        let _ = self.tx.send(m);
        self.waker.wake();
    }

    pub(crate) fn attach(&self, id: u64, feed: JobFeed) {
        self.watch(&feed);
        self.send(FanoutMsg::Attach(id, feed));
    }

    pub(crate) fn attach_joined(&self, id: u64, feed: JobFeed) {
        self.watch(&feed);
        self.send(FanoutMsg::AttachJoined(id, feed));
    }

    fn watch(&self, feed: &JobFeed) {
        let rate = u64::from(self.sample_rate);
        feed.queue.rate_hz.store(rate, Ordering::Relaxed);
        self.load.watch(&feed.queue);
    }

    pub(crate) fn tap(&self, tap: Option<SourceTap>) {
        self.send(FanoutMsg::Tap(tap.map(Box::new)));
    }

    pub(crate) fn join(&self, joiner: Option<Joiner>) {
        self.send(FanoutMsg::Join(joiner.map(Box::new)));
    }

    pub(crate) fn track(&self, rig: RigId, stream: u32) {
        self.send(FanoutMsg::Track { rig, stream });
    }

    /// The system clock's status, for the time base's hourly row.
    pub(crate) fn system_clock(&self, c: ac2_proto::model::SystemClock) {
        self.send(FanoutMsg::SystemClock(c));
    }

    pub(crate) fn detach(&self, id: u64) {
        self.send(FanoutMsg::Detach(id));
    }

    /// Runs `f` on the fan-out thread after the messages sent before it (consumers
    /// attached by then receive every block popped after `f` ran).
    pub(crate) fn then(&self, f: Box<dyn FnOnce() + Send>) {
        self.send(FanoutMsg::Then(f));
    }

    /// Starts publishing the stream input meters, the programme meters on `workers`.
    pub(crate) fn start_levels(
        &self,
        env: JobEnv,
        input_map: Vec<u16>,
        remote: RemoteRows,
        config_rev: Rev,
        workers: Workers,
        local: Arc<LocalClock>,
    ) {
        self.send(FanoutMsg::Levels {
            env,
            input_map,
            remote,
            config_rev,
            workers,
            local,
        });
    }

    /// Fades out, stops the stream and joins the thread.
    pub(crate) fn stop(mut self) {
        self.stop_inner();
    }

    fn stop_inner(&mut self) {
        self.send(FanoutMsg::Stop);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Fanout {
    fn drop(&mut self) {
        self.stop_inner();
    }
}

/// What the fan-out thread sleeps on between hand-offs: messages, and a timer that wakes it
/// on time (see [`ac2_audio::timer`]).
struct Wait {
    rx: Receiver<FanoutMsg>,
    /// The meter workers' readings, handed on as [`FanoutMsg::MeterPart`].
    parts: Receiver<Part>,
    sleeper: Sleeper,
}

impl Wait {
    /// The next message, or `None` once `deadline` has passed with none pending.
    /// Disconnection reads as [`FanoutMsg::Stop`].
    fn until(&self, deadline: Instant) -> Option<FanoutMsg> {
        loop {
            match self.rx.try_recv() {
                Ok(m) => return Some(m),
                Err(TryRecvError::Disconnected) => return Some(FanoutMsg::Stop),
                Err(TryRecvError::Empty) => {}
            }
            if let Ok(p) = self.parts.try_recv() {
                return Some(FanoutMsg::MeterPart(p));
            }
            if Instant::now() >= deadline {
                return None;
            }
            self.sleeper.sleep_until(deadline);
        }
    }
}

struct Config {
    load: Arc<FanoutLoad>,
    epoch: StreamEpoch,
    rate: f64,
    sample_rate: u32,
    handoff: Duration,
    /// The device period, when the backend states one.
    block_period: Option<Duration>,
    /// Lossless: the largest block the stream delivers, frames.
    lossless: Option<u64>,
    /// No block for this long means the stream stopped ([`stall_after`]).
    stall_after: Option<Duration>,
    /// A replayed recording's remote-channel marks, put back on its blocks.
    marks: Option<Arc<crate::remote::replay::ReplayMarks>>,
}

fn run(
    mut stream: DuplexStream,
    wait: &Wait,
    cfg: &Config,
    to_control: &Sender<ControlMsg>,
    meters: &InputMeters,
    latest: &AtomicU64,
    mut bursts: BurstDetector,
) {
    let mut jobs: BTreeMap<u64, JobFeed> = BTreeMap::new();
    let mut joined_jobs: BTreeMap<u64, JobFeed> = BTreeMap::new();
    let mut tap: Option<Box<SourceTap>> = None;
    let mut joiner: Option<Box<Joiner>> = None;
    let mut ms: Vec<(f64, f64)> = vec![(0.0, 0.0); meters.ms.len()];
    let mut levels: Option<(StreamMeters, Emitter)> = None;
    // This rig's timing (`remote::standing`): the newest stamped block, and the cell the
    // links read it from.
    let mut stamped: Option<(u64, u64)> = None;
    let mut local_clock: Option<Arc<LocalClock>> = None;
    let period_frames = cfg
        .block_period
        .map_or(0, |p| (p.as_secs_f64() * cfg.rate).round() as u32);
    let slack = (cfg.handoff.as_secs_f64() * cfg.rate) as u64 + u64::from(period_frames);
    let has_clock = stream.stamp_clock().is_some();
    let mut breaks = Breaks::new(cfg.rate, period_frames, cfg.lossless.is_none());
    let mut trace = StampTrace::new(cfg.rate, period_frames, has_clock, cfg.lossless.is_some());
    let mut pool = Pool::default();
    let queue_limit = (JOB_QUEUE_S * cfg.rate) as u64;
    // Meter frames are due every other hand-off; a frame may go half a hand-off ahead of
    // its slot, so a hand-off a little early takes it rather than the one after.
    let meter_early = cfg.handoff / 2;
    let mut next = Instant::now();
    let mut hop = cfg.block_period.map(|p| HopWake::new(cfg.rate, p));
    let mut wake_log = WakeLog::new(Instant::now());
    let stamps = stream.stamp_clock();
    // When audio last arrived, on both clocks; the open counts as the first arrival, so a
    // stream that never delivers is stopped too.
    let mut last_audio = (Instant::now(), wall_ns());
    let mut stop_reported = false;
    // A lossless stream is a replay, whose stamps are its sample index: no clock to measure.
    let mut clock = cfg
        .lossless
        .is_none()
        .then(|| (CaptureClock::new(cfg.rate, stream.stamp_clock()), 0u64));
    // The time base, read beside the stamp map's pairs; a replay has no host timing to read.
    let mut time_base = cfg
        .lossless
        .is_none()
        .then(|| TimeBase::new(stream.stamp_clock()));
    let _end_on_exit = cfg.load.passes.ends_on_exit();
    loop {
        // Control messages wake the thread at once; otherwise it sleeps until the next
        // hand-off. A message's handling is busy time too; its two clock reads are paid
        // only when a message comes, so a hand-off with none reads the clock twice.
        while let Some(msg) = wait.until(next) {
            let began = Instant::now();
            cfg.load.passes.begin(began);
            match msg {
                FanoutMsg::Attach(id, feed) => {
                    jobs.insert(id, feed);
                }
                FanoutMsg::AttachJoined(id, feed) => {
                    joined_jobs.insert(id, feed);
                }
                FanoutMsg::Tap(t) => tap = t,
                FanoutMsg::Join(j) => joiner = j,
                FanoutMsg::Track { rig, stream } => {
                    if let Some(j) = &mut joiner {
                        j.track(rig, stream);
                    }
                }
                FanoutMsg::Detach(id) => {
                    jobs.remove(&id);
                    joined_jobs.remove(&id);
                }
                FanoutMsg::Then(f) => f(),
                FanoutMsg::SystemClock(c) => {
                    if let Some(tb) = &mut time_base {
                        tb.system_clock(c);
                    }
                }
                FanoutMsg::Levels {
                    env,
                    input_map,
                    remote,
                    config_rev,
                    workers,
                    local,
                } => match Emitter::connect(env) {
                    Ok(em) => {
                        let l = StreamLevels::new(
                            &input_map,
                            remote,
                            cfg.sample_rate,
                            config_rev,
                            meter_early,
                        );
                        levels = Some((StreamMeters::new(l, workers), em));
                        local_clock = Some(local);
                    }
                    Err(e) => tracing::error!("cannot start the stream meters: {e}"),
                },
                FanoutMsg::MeterPart(p) => {
                    if let Some((l, em)) = &mut levels {
                        l.answer(em, p);
                    }
                }
                FanoutMsg::Stop => {
                    if let Some(c) = &local_clock {
                        c.set(None);
                    }
                    let outcome = stream.stop(STOP_TIMEOUT);
                    tracing::info!("audio stream stopped: {outcome:?}");
                    return;
                }
            }
            cfg.load.passes.end(began, Instant::now(), None);
        }
        let now = Instant::now();
        cfg.load.passes.begin(now);

        pool.reclaim();
        let mut batch = pool.batch();
        let mut frames = 0u64;
        // Lossless: pop no more than the fullest consumer has room for, counting the next
        // block at the largest size the stream delivers.
        let room = cfg.lossless.and_then(|_| {
            let meters = levels.iter().flat_map(|(l, _)| l.queues());
            jobs.values()
                .map(|f| &*f.queue)
                .chain(meters)
                .map(|q| {
                    consumer_limit(q, queue_limit).saturating_sub(q.frames.load(Ordering::Acquire))
                })
                .min()
        });
        while batch.len() < MAX_BATCH {
            if let (Some(room), Some(block)) = (room, cfg.lossless)
                && frames + block > room
            {
                break;
            }
            let Some(mut block) = pop_block_into(&mut stream, pool.spare_blocks.pop()) else {
                break;
            };
            if let Some(m) = &cfg.marks {
                m.stamp(&mut block);
            }
            bursts.observe(now, block.frames);
            frames += u64::from(block.frames);
            if block.flags.contains(BlockFlags::CONFIG_CHANGE) {
                tracing::warn!(
                    "audio configuration changed at sample {}",
                    block.start_sample
                );
                let _ = to_control.send(ControlMsg::DeviceChanged { epoch: cfg.epoch });
            }
            breaks.block(now, &mut block);
            if block.capture_stamp {
                stamped = Some((block.start_sample, block.host_ns));
            }
            trace.block(&block);
            if let Some((w, _)) = &mut clock {
                w.block(
                    block.start_sample,
                    block.host_ns,
                    block.flags.breaks_continuity(),
                );
            }
            batch.push(block);
        }
        breaks.flush(now);
        if let Some((w, _)) = &mut clock {
            w.pair();
        }
        if let Some(tb) = &mut time_base
            && tb.tick(|| breaks.hour_text())
            && let Some(m) = trace.time_base(|d| tb.trace(d))
        {
            tb.stamp_miss(m);
        }
        if !time_base.as_ref().is_some_and(TimeBase::rows_hourly) {
            breaks.hour_alone(now);
        }
        // This wake took the block a spectrum frame waited for.
        let mut took_frame = false;
        if let (Some(h), Some(b)) = (&mut hop, batch.last()) {
            // Popped by now: an upper bound on when the newest block arrived, tightened to
            // its callback's time where the stream's clock can be read here.
            let popped = Instant::now();
            let stamp_now = stamps.as_ref().and_then(|c| c.now_ns());
            let (at, exact) = in_by(popped, stamp_now, b.callback_ns);
            h.seen(at, b.end_sample(), exact);
            let t = h.target();
            if let Some(f) = batch
                .iter()
                .find(|b| b.start_sample < t && b.end_sample() >= t)
            {
                took_frame = true;
                if let Some(n) = stamp_now {
                    wake_log.pickup(n.saturating_sub(f.callback_ns));
                }
            }
        }
        if let Some(b) = batch.last() {
            latest.store(b.end_sample(), Ordering::Release);
            last_audio = (now, b.wall_ns);
            // Read by audio time, so the reading keeps pace with the audio however the
            // stream is stepped.
            if let Some((w, next)) = &mut clock
                && b.end_sample() >= *next
            {
                *next = b.end_sample() + (CLOCK_EVERY_S * cfg.rate) as u64;
                let _ = to_control.send(ControlMsg::SampleClock {
                    epoch: cfg.epoch,
                    rate: w.reading(),
                    stamp_map: w.stamp_line().map(crate::conv::stamp_map),
                    stamp_watch: breaks.watch(),
                });
            }
        }
        let line = clock.as_ref().and_then(|(w, _)| w.stamp_line());
        // The newest stamped block on system time: the mark another rig relates its own
        // clock to. No stamps or no map yet: no mark, never one made up.
        let levels_mark = line.zip(stamped).map(|(l, (sample, ns))| LevelsMark {
            sample: SampleIndex(sample),
            system_ns: l.system_of(ns) as u64,
            breaks: breaks.count(),
            moves: breaks.moves(),
        });
        if let (Some(c), Some(l), Some(reference), false) =
            (&local_clock, line, stamped, batch.is_empty())
        {
            c.set(Some(LocalMark {
                epoch: cfg.epoch,
                rate: cfg.sample_rate,
                reference,
                line: l,
                latest: latest.load(Ordering::Relaxed),
                slack,
                period: period_frames.max(1),
                breaks: breaks.count(),
                moves: breaks.moves(),
                at: now,
            }));
        }
        stamp_arrivals(&mut batch, cfg.rate);
        // The jobs first: a frame waits on its job, the meters below on nothing.
        let fed = !jobs.is_empty() || levels.is_some();
        let handed: Option<Batch> = (!batch.is_empty() && fed).then(|| {
            let b: Batch = Arc::new(std::mem::take(&mut batch));
            // A replay pops only what every job has room for: its queues cannot lose audio,
            // so their fill is back pressure, not load.
            let fill = cfg.lossless.is_none();
            deliver(&mut jobs, &b, frames, queue_limit, &cfg.load, fill);
            b
        });
        if took_frame && handed.is_some() && !jobs.is_empty() {
            wake_log.handed(now.elapsed());
        }
        let blocks: &[Block] = handed.as_deref().map_or(&batch, |b| b);
        for block in blocks {
            update_input_meters(meters, &mut ms, block, cfg.rate);
            if let Some((l, _)) = &mut levels {
                l.push(block);
            }
        }
        if let Some(t) = &mut tap
            && t.active()
        {
            blocks.iter().for_each(|b| t.send(b, line));
        }
        if let Some(j) = &mut joiner {
            if let Some((w, _)) = &clock {
                j.own_pairs(w.pair_tally());
            }
            let joined = j.push(blocks, line, now);
            j.take_trips(|t| trace.trip(t));
            let n: u64 = joined.iter().map(|b| u64::from(b.frames)).sum();
            if !joined.is_empty() {
                deliver(
                    &mut joined_jobs,
                    &Arc::new(joined),
                    n,
                    queue_limit,
                    &cfg.load,
                    // The joiner hands on what the link brought, room or not, on a replay
                    // too: these queues can lose audio, so their fill always counts.
                    true,
                );
            }
        }
        if let Some((l, em)) = &mut levels {
            let fill = cfg.lossless.is_none();
            let h = handed.as_ref();
            l.hand_off(em, h, frames, levels_mark, &cfg.load, queue_limit, fill);
        }
        match handed {
            Some(b) => pool.hand_out(b),
            None => pool.give_back(batch),
        }
        // Audio for another rig and a remote input waiting on this rig's blocks each add a
        // hand-off to the latency: they go every device period instead. A live spectrum
        // framing on whole device periods wakes it for the block that ends each frame.
        let every_period = joiner.is_some()
            || tap.as_mut().is_some_and(|t| t.active())
            || joined_jobs.values().any(|f| f.per_period.is_some());
        let due = next;
        // The cadence the hand-offs keep; a wake the hop moves onto a block's end is judged
        // against it too, not against the shortened interval to that end.
        let cadence = cfg
            .block_period
            .filter(|_| every_period)
            .unwrap_or(cfg.handoff);
        next = match (cfg.block_period, &mut hop) {
            (Some(p), _) if every_period => schedule(next, now, p),
            (Some(_), Some(h)) if jobs.values().any(|f| f.per_period.is_some()) => {
                let end = latest.load(Ordering::Relaxed);
                // Other jobs and the meters keep at least their own cadence.
                h.next(now, next_frame_end(&jobs, end))
                    .min(now + cfg.handoff)
            }
            _ => schedule(next, now, cfg.handoff),
        };

        // Hand-off done: the pass's one clock read beyond its wake.
        let done = Instant::now();
        cfg.load.hand_off(now, due, done, cadence);
        if hop.is_some() {
            wake_log.wake(done);
        }

        // Output timing records are not used yet; keep the ring from overflowing.
        while stream.pop_output_tick().is_some() {}
        // Once either is reported the control thread tears this stream down; it is never
        // trusted again, so blocks arriving late cannot splice onto the audio before the gap.
        let ev = stream.events();
        if !stop_reported && ev.ended {
            stop_reported = true;
            let cause = if let Some(r) = ev.reset {
                tracing::warn!(
                    "the audio driver reset the stream or its clock changed ({r:?}); output cut"
                );
                StopCause::DriverReset {
                    reason: crate::conv::reset_reason(r),
                }
            } else {
                tracing::error!("audio stream ended by the host");
                StopCause::HostEnded
            };
            let _ = to_control.send(ControlMsg::AudioStopped {
                epoch: cfg.epoch,
                since: WallNs(last_audio.1),
                cause,
            });
        }
        if let Some(after) = cfg.stall_after
            && !stop_reported
            && now.duration_since(last_audio.0) > after
        {
            stop_reported = true;
            tracing::error!(
                "audio stopped: no audio for {} ms and no error from the backend",
                now.duration_since(last_audio.0).as_millis()
            );
            let _ = to_control.send(ControlMsg::AudioStopped {
                epoch: cfg.epoch,
                since: WallNs(last_audio.1),
                cause: StopCause::NotDelivering {
                    after_ms: u32::try_from(after.as_millis()).unwrap_or(u32::MAX),
                },
            });
        }
    }
}

/// Wall clock of each block of a hand-off, as if it had been received the moment its last
/// sample was captured. All of them were popped at about the same instant, but the older
/// ones arrived earlier by the audio captured after them; the SPL log places seconds by
/// these stamps, so they must not jump by a hand-off period.
fn stamp_arrivals(batch: &mut [Block], rate: f64) {
    let Some(newest) = batch.last().map(|b| (b.end_sample(), b.wall_ns)) else {
        return;
    };
    if rate <= 0.0 {
        return;
    }
    let (end, wall) = newest;
    for b in batch.iter_mut() {
        let after_ns = (end - b.end_sample()) as f64 / rate * 1e9;
        b.wall_ns = wall.saturating_sub(after_ns as u64);
    }
}

#[path = "fanout_meters.rs"]
mod input_meters;
use input_meters::update_input_meters;

#[path = "fanout_breaks.rs"]
mod capture_breaks;
use capture_breaks::Breaks;
pub(crate) use capture_breaks::opening_watch;

#[path = "fanout_deliver.rs"]
mod deliver;
use deliver::{consumer_limit, deliver};

#[cfg(test)]
#[path = "fanout_tests.rs"]
mod tests;
