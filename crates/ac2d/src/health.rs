//! The figures of the health meter keepalives carry: whole-host CPU use, the stream's
//! real-time load (callback, fan-out, jobs, their queues), xruns and what was lost, and the
//! daemon's own memory.
//!
//! Everything here runs on the control thread when a keepalive is due. The audio callback,
//! the fan-out and the jobs only add to counters ([`ac2_audio::StreamHealth`],
//! [`FanoutLoad`]); the windows, the counts and the CPU samples are made here, about once
//! a second.

use std::sync::Arc;
use std::time::{Duration, Instant};

use ac2_audio::{LoadTotals, StreamHealth};
use ac2_proto::frame::{AudioHealth, Busiest, DaemonHealth, LoadOwner, ThreadLoad};
use ac2_proto::units::WallNs;

use crate::load::{FanoutLoad, busy_share};

/// How long one reading spans. A second holds hundreds of callbacks at any buffer size, so
/// the mean is steady, and an operator reads a number that changes once a second.
pub(crate) const WINDOW: Duration = Duration::from_secs(1);

/// Whole-host CPU use, every process on every core.
struct HostCpu {
    sys: sysinfo::System,
    /// The first refresh only sets the baseline: use is a difference of two samples.
    primed: bool,
}

impl HostCpu {
    fn new() -> Self {
        Self {
            sys: sysinfo::System::new(),
            primed: false,
        }
    }

    /// Use since the previous call, as a share of capacity; `None` on the first call.
    fn sample(&mut self) -> Option<f64> {
        self.sys.refresh_cpu_usage();
        let primed = std::mem::replace(&mut self.primed, true);
        let pct = f64::from(self.sys.global_cpu_usage());
        (primed && pct.is_finite()).then(|| (pct / 100.0).clamp(0.0, 1.0))
    }
}

/// Memory this process holds itself, bytes: its private pages (`RssAnon`). The resident size
/// would add JACK's shared memory and the program file, which are not the daemon's to free.
#[cfg(target_os = "linux")]
fn own_memory() -> Option<u64> {
    rss_anon(&std::fs::read_to_string("/proc/self/status").ok()?)
}

/// No such figure is read on this platform.
#[cfg(not(target_os = "linux"))]
fn own_memory() -> Option<u64> {
    None
}

/// `RssAnon` of a `/proc/<pid>/status`, bytes (the kernel writes it in KiB).
#[cfg(any(target_os = "linux", test))]
fn rss_anon(status: &str) -> Option<u64> {
    let kib = status
        .lines()
        .find_map(|l| l.strip_prefix("RssAnon:"))?
        .trim()
        .strip_suffix(" kB")?;
    kib.trim().parse::<u64>().ok()?.checked_mul(1024)
}

/// The open stream's audio across the device streams it ran on: a recovery opens a new
/// device stream, and the counts keep counting across it.
struct StreamAudio {
    stream: StreamHealth,
    /// The current device stream's fan-out and jobs.
    load: Arc<FanoutLoad>,
    /// When the running window of the thread shares began.
    read_at: Instant,
    /// Counts of the stream's earlier device streams.
    carried_xruns: u64,
    carried_lost: u64,
    carried_dropped: u64,
    carried_late: u64,
    carried_discontinuities: u64,
    /// The current stream's callback totals when the running window began.
    window_start: LoadTotals,
    shown: AudioHealth,
}

impl StreamAudio {
    /// Starts on a stream as it opened: what ran before the first look counts in the first
    /// window.
    fn new(stream: StreamHealth, load: Arc<FanoutLoad>) -> Self {
        let xruns = stream.xruns();
        let dropped_blocks = stream.dropped_blocks();
        Self {
            stream,
            read_at: load.opened,
            load,
            carried_xruns: 0,
            carried_lost: 0,
            carried_dropped: 0,
            carried_late: 0,
            carried_discontinuities: 0,
            window_start: LoadTotals::default(),
            shown: AudioHealth {
                load: None,
                peak: None,
                xruns,
                fanout: None,
                jobs: None,
                queue: None,
                busiest: None,
                lost_blocks: 0,
                dropped_blocks,
                late_handoffs: 0,
                discontinuities: 0,
                last_discontinuity: None,
            },
        }
    }

    /// The stream's audio moved, at `at`, to device stream `stream`, run by the fan-out
    /// `load` reports on.
    fn switch_to(&mut self, at: Instant, stream: StreamHealth, load: Arc<FanoutLoad>) {
        self.carried_xruns += self.stream.xruns();
        let gone = self.load.read(at);
        self.carried_lost += gone.lost_blocks;
        self.carried_dropped += self.stream.dropped_blocks();
        self.carried_late += gone.late;
        self.carried_discontinuities += gone.discontinuities;
        if let Some(at) = gone.last_discontinuity {
            self.shown.last_discontinuity = Some(WallNs(at));
        }
        self.window_start = LoadTotals::default();
        self.stream = stream;
        self.read_at = load.opened;
        self.load = load;
        self.shown.xruns = self.carried_xruns + self.stream.xruns();
        self.shown.dropped_blocks = self.carried_dropped + self.stream.dropped_blocks();
    }

    /// Ends a window at `at`: the reading over it. A thread that ran no pass in it (a
    /// stopped device stream, one not yet started) has no share, which is not a share of 0.
    fn read(&mut self, at: Instant) {
        let now = self.stream.load_totals();
        let load = now.since(&self.window_start);
        let peak = self.stream.take_peak();
        self.window_start = now;
        let wall = at.saturating_duration_since(self.read_at);
        self.read_at = at;
        let r = self.load.read(at);
        let thread = |(busy, peak): (Duration, Option<f64>)| {
            busy_share(busy, wall).map(|load| ThreadLoad { load, peak })
        };
        let fanout = r.fanout.and_then(thread);
        let jobs = r.jobs.and_then(thread);
        self.shown = AudioHealth {
            load,
            peak,
            xruns: self.carried_xruns + self.stream.xruns(),
            fanout,
            jobs,
            queue: r.queue,
            busiest: busiest([
                (LoadOwner::Callback, load),
                (LoadOwner::Fanout, fanout.map(|t| t.load)),
                (LoadOwner::Job, jobs.map(|t| t.load)),
                (LoadOwner::Queue, r.queue),
            ]),
            lost_blocks: self.carried_lost + r.lost_blocks,
            dropped_blocks: self.carried_dropped + self.stream.dropped_blocks(),
            late_handoffs: self.carried_late + r.late,
            discontinuities: self.carried_discontinuities + r.discontinuities,
            last_discontinuity: r
                .last_discontinuity
                .map(WallNs)
                .or(self.shown.last_discontinuity),
        };
    }
}

/// The largest share and whose it is; on a tie the first, in the order the audio passes
/// through them.
fn busiest(shares: [(LoadOwner, Option<f64>); 4]) -> Option<Busiest> {
    shares
        .into_iter()
        .filter_map(|(owner, s)| s.map(|share| Busiest { owner, share }))
        // A share that is not a finite number is past any limit: it wins, the first such.
        .reduce(|a, b| {
            if a.share.is_finite() && (!b.share.is_finite() || b.share > a.share) {
                b
            } else {
                a
            }
        })
}

/// What the stream's audio is, as the control thread knows it.
pub(crate) enum StreamState<'a> {
    /// No stream open.
    Closed,
    /// A stream is open and runs on this device stream and fan-out.
    Running(&'a StreamHealth, &'a Arc<FanoutLoad>),
    /// A stream is open but its device stream stopped and is being reopened.
    Recovering,
}

/// The health meter's state.
pub(crate) struct Health {
    host: String,
    cpu: HostCpu,
    cpu_shown: Option<f64>,
    memory: Option<u64>,
    audio: Option<StreamAudio>,
    window_end: Option<Instant>,
}

impl Health {
    pub(crate) fn new() -> Self {
        Self {
            host: ac2_discovery::local_host_label(),
            cpu: HostCpu::new(),
            cpu_shown: None,
            memory: None,
            audio: None,
            window_end: None,
        }
    }

    /// Brings the figures up to `now` for a stream in state `state`: follows the device stream
    /// at once, and ends a window when one is due.
    pub(crate) fn tick(&mut self, now: Instant, state: StreamState<'_>) {
        match (state, &mut self.audio) {
            (StreamState::Closed, a) => *a = None,
            (StreamState::Running(s, l), Some(a)) if !a.stream.same_stream(s) => {
                a.switch_to(now, s.clone(), Arc::clone(l));
            }
            (StreamState::Running(s, l), a @ None) => {
                *a = Some(StreamAudio::new(s.clone(), Arc::clone(l)));
            }
            (StreamState::Running(..) | StreamState::Recovering, _) => {}
        }
        if self.window_end.is_some_and(|t| now < t) {
            return;
        }
        self.window_end = Some(now + WINDOW);
        self.cpu_shown = self.cpu.sample();
        self.memory = own_memory();
        if let Some(a) = &mut self.audio {
            a.read(now);
        }
    }

    /// A new stream (a client opened one): nothing of an earlier one carries over.
    pub(crate) fn stream_closed(&mut self) {
        self.audio = None;
    }

    /// The figures to send.
    pub(crate) fn snapshot(&self) -> DaemonHealth {
        DaemonHealth {
            host: self.host.clone(),
            cpu: self.cpu_shown,
            memory: self.memory,
            audio: self.audio.as_ref().map(|a| a.shown),
        }
    }
}

#[cfg(test)]
mod tests {
    use ac2_audio::{DuplexRequest, DuplexStream, FakeBackend, FakeConfig, FakeDriver, MaxLevel};

    use std::sync::atomic::Ordering;

    use super::*;

    fn fake_stream() -> (DuplexStream, FakeDriver) {
        let backend = FakeBackend::new(FakeConfig::default()).expect("fake");
        let req = DuplexRequest::new(vec![0], 1, MaxLevel::from_peak_db(-6.0).expect("level"));
        backend.open_manual(req).expect("open")
    }

    #[test]
    fn audio_figures_follow_the_stream_and_carry_across_a_reopen() {
        let mut h = Health::new();
        let t0 = crate::load::test_now();
        h.tick(t0, StreamState::Closed);
        assert_eq!(h.snapshot().audio, None, "no stream, no audio figures");

        let (a, mut drive_a) = fake_stream();
        let load_a = Arc::new(FanoutLoad::new(t0));
        h.tick(t0, StreamState::Running(&a.health(), &load_a));
        let first = h.snapshot().audio.expect("a stream");
        assert_eq!(first.load, None, "no window ended yet: nothing, not zero");

        drive_a.run_blocks(20);
        load_a.passes.pass(t0, t0 + WINDOW / 10, None);
        load_a.lost_blocks.fetch_add(3, Ordering::Relaxed);
        load_a.late.fetch_add(1, Ordering::Relaxed);
        load_a.discontinuity(7_000);
        h.tick(t0 + WINDOW, StreamState::Running(&a.health(), &load_a));
        let read = h.snapshot().audio.expect("a stream");
        let load = read.load.expect("the fake device's callback ran");
        assert!((0.0..1.0).contains(&load), "{load}");
        assert!(read.peak.is_some() && read.fanout.is_some());

        // The device stream stopped and is being reopened: its fan-out runs no pass, so a
        // window ending now has no fan-out share, not a share of 0.
        h.tick(t0 + 2 * WINDOW, StreamState::Recovering);
        let stopped = h.snapshot().audio.expect("still the stream");
        assert_eq!(
            (stopped.fanout, stopped.jobs, stopped.busiest),
            (None, None, None)
        );

        // A recovery reopens the stream: the counts keep counting.
        let (b, _drive_b) = fake_stream();
        let load_b = Arc::new(FanoutLoad::new(t0 + 2 * WINDOW));
        load_b.lost_blocks.fetch_add(2, Ordering::Relaxed);
        h.tick(t0 + 2 * WINDOW, StreamState::Running(&b.health(), &load_b));
        h.tick(t0 + 3 * WINDOW, StreamState::Running(&b.health(), &load_b));
        let after = h.snapshot().audio.expect("still the stream");
        assert_eq!(
            (after.lost_blocks, after.late_handoffs),
            (5, 1),
            "the overload counts carry across the reopen"
        );
        assert_eq!(
            (after.discontinuities, after.last_discontinuity),
            (1, Some(WallNs(7_000))),
            "so do the discontinuities and the last one's time"
        );
        load_b.discontinuity(9_000);
        h.tick(t0 + 4 * WINDOW, StreamState::Running(&b.health(), &load_b));
        let again = h.snapshot().audio.expect("still the stream");
        assert_eq!(
            (again.discontinuities, again.last_discontinuity),
            (2, Some(WallNs(9_000)))
        );
        assert_eq!(after.load, None, "no block on the new stream yet");
        assert_eq!(
            (after.fanout, after.busiest),
            (None, None),
            "the new fan-out ran no pass yet"
        );

        h.stream_closed();
        h.tick(t0 + 5 * WINDOW, StreamState::Closed);
        assert_eq!(h.snapshot().audio, None);
    }

    #[test]
    fn own_memory_is_the_private_pages_and_absent_where_not_stated() {
        let status = "VmRSS:\t  300000 kB\nRssAnon:\t  142000 kB\nRssShmem:\t  100000 kB\n";
        assert_eq!(rss_anon(status), Some(142_000 * 1024));
        assert_eq!(
            rss_anon("VmRSS:\t  300000 kB\n"),
            None,
            "left out, not zero"
        );
        #[cfg(target_os = "linux")]
        assert!(own_memory().is_some_and(|b| b > 100_000));
    }

    /// A fake stream whose capture ring holds 9 blocks of 256 frames.
    fn small_ring_stream() -> (DuplexStream, FakeDriver) {
        let backend = FakeBackend::new(FakeConfig::default()).expect("fake");
        let mut req = DuplexRequest::new(vec![0], 1, MaxLevel::from_peak_db(-6.0).expect("level"));
        req.ring_seconds = 0.05;
        backend.open_manual(req).expect("open")
    }

    #[test]
    fn capture_ring_drops_count_and_carry_across_a_reopen() {
        let mut h = Health::new();
        let t0 = crate::load::test_now();
        // Nothing pops the fake's capture ring: past its capacity, blocks are dropped.
        let (a, mut drive_a) = small_ring_stream();
        let load_a = Arc::new(FanoutLoad::new(t0));
        h.tick(t0, StreamState::Running(&a.health(), &load_a));
        drive_a.run_blocks(40);
        let dropped_a = a.transport_stats().blocks_dropped;
        assert_eq!(dropped_a, 40 - 9, "the ring overflowed");
        h.tick(t0 + WINDOW, StreamState::Running(&a.health(), &load_a));
        let read = h.snapshot().audio.expect("a stream");
        assert_eq!(
            (read.dropped_blocks, read.xruns, read.lost_blocks),
            (dropped_a, 0, 0),
            "dropped at capture: no xrun, no job's loss"
        );

        let (b, mut drive_b) = small_ring_stream();
        let load_b = Arc::new(FanoutLoad::new(t0 + WINDOW));
        h.tick(t0 + WINDOW, StreamState::Running(&b.health(), &load_b));
        drive_b.run_blocks(40);
        h.tick(t0 + 2 * WINDOW, StreamState::Running(&b.health(), &load_b));
        let after = h.snapshot().audio.expect("still the stream");
        assert_eq!(
            after.dropped_blocks,
            dropped_a + b.transport_stats().blocks_dropped,
            "the drops carry across the reopen"
        );
    }

    #[test]
    fn the_thread_shares_are_busy_over_wall_and_the_busiest_is_named() {
        let mut h = Health::new();
        let t0 = crate::load::test_now();
        let (a, _drive) = fake_stream();
        let load = Arc::new(FanoutLoad::new(t0));
        h.tick(t0, StreamState::Running(&a.health(), &load));
        let queue = Arc::new(crate::fanout::Queue::default());
        load.watch(&queue);
        let ms = Duration::from_millis(1);
        // A second of 50 passes of 4 ms each, 20 ms apart: 20 % busy, 20 % peak.
        for k in 0..50u32 {
            let due = t0 + 20 * k * ms;
            load.passes.begin(due);
            load.hand_off(due, due, due + 4 * ms, 20 * ms);
        }
        // One pass ran past the next hand-off: late.
        load.passes.begin(t0);
        load.hand_off(t0, t0, t0 + 45 * ms, 20 * ms);
        queue.busy.pass(t0, t0 + 300 * ms, Some(400 * ms));
        load.queue_fill(0.1);
        h.tick(t0 + WINDOW, StreamState::Running(&a.health(), &load));
        let r = h.snapshot().audio.expect("a stream");
        let f = r.fanout.expect("the fan-out");
        assert!((f.load - 0.245).abs() < 1e-6, "{f:?}");
        assert_eq!(f.peak, Some(2.25));
        let j = r.jobs.expect("a job");
        assert!((j.load - 0.3).abs() < 1e-6 && j.peak == Some(0.75), "{j:?}");
        assert_eq!(r.queue, Some(0.1));
        assert_eq!(r.late_handoffs, 1);
        let b = r.busiest.expect("named");
        assert_eq!(b.owner, LoadOwner::Job, "{r:?}");
        assert!((b.share - 0.3).abs() < 1e-6);
    }

    #[test]
    fn the_busiest_is_the_largest_share_and_a_tie_goes_upstream() {
        let b = busiest([
            (LoadOwner::Callback, None),
            (LoadOwner::Fanout, Some(0.5)),
            (LoadOwner::Job, Some(0.5)),
            (LoadOwner::Queue, Some(0.2)),
        ]);
        assert_eq!(b.map(|b| b.owner), Some(LoadOwner::Fanout));
        assert_eq!(busiest([(LoadOwner::Callback, None); 4]), None);
        let owner = |shares| busiest(shares).map(|b| b.owner);
        assert_eq!(
            owner([
                (LoadOwner::Callback, Some(0.9)),
                (LoadOwner::Fanout, Some(f64::NAN)),
                (LoadOwner::Job, Some(f64::INFINITY)),
                (LoadOwner::Queue, Some(1.0)),
            ]),
            Some(LoadOwner::Fanout),
            "not a number wins, the first such"
        );
        assert_eq!(
            owner([
                (LoadOwner::Callback, Some(0.9)),
                (LoadOwner::Fanout, None),
                (LoadOwner::Job, Some(f64::INFINITY)),
                (LoadOwner::Queue, Some(1.0)),
            ]),
            Some(LoadOwner::Job)
        );
    }

    #[test]
    fn the_host_is_named_and_cpu_needs_two_samples() {
        let mut h = Health::new();
        let t0 = Instant::now();
        h.tick(t0, StreamState::Closed);
        let s = h.snapshot();
        assert!(!s.host.is_empty());
        assert_eq!(s.cpu, None, "one sample is a baseline, not a figure");
        std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
        h.tick(t0 + WINDOW, StreamState::Closed);
        let cpu = h.snapshot().cpu.expect("two samples");
        assert!((0.0..=1.0).contains(&cpu), "{cpu}");
    }
}
