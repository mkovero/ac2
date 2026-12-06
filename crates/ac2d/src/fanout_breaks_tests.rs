use std::sync::{Arc, Mutex};

use ac2_audio::fake::FakeFault;
use ac2_audio::{DuplexRequest, FakeBackend, FakeConfig, MaxLevel};

use super::*;

const RATE: u64 = 48_000;
const PERIOD: u32 = 256;

/// The log lines written while `f` runs.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Log {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("log").extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Log {
    type Writer = Log;
    fn make_writer(&'a self) -> Log {
        self.clone()
    }
}

fn logged<T>(f: impl FnOnce() -> T) -> (T, String) {
    let log = Log::default();
    let sub = tracing_subscriber::fmt()
        .with_writer(log.clone())
        .with_ansi(false)
        .finish();
    let out = tracing::subscriber::with_default(sub, f);
    let text = String::from_utf8(log.0.lock().expect("log").clone()).expect("utf-8");
    (out, text)
}

/// A fake device's blocks for `seconds`, through the fan-out's break bookkeeping as it pops
/// them: each block's start and flags after it, and the count.
fn pop_through(faults: Vec<FakeFault>, seconds: u64) -> (Vec<(u64, BlockFlags)>, u64) {
    let backend = FakeBackend::new(FakeConfig {
        faults,
        ..FakeConfig::default()
    })
    .expect("fake");
    let req = DuplexRequest::new(vec![0], 0, MaxLevel::from_peak_db(-6.0).expect("level"));
    let (mut stream, mut driver) = backend.open_manual(req).expect("open");
    let mut breaks = Breaks::new(RATE as f64, PERIOD, true);
    let mut seen = Vec::new();
    let mut reuse = None;
    for _ in 0..seconds * RATE / u64::from(PERIOD) {
        driver.step();
        while let Some(mut b) = crate::fanout::pop_block_into(&mut stream, reuse.take()) {
            breaks.block(Instant::now(), &mut b);
            seen.push((b.start_sample, b.flags));
            reuse = Some(b);
        }
    }
    (seen, breaks.count())
}

/// Block at `s` seconds of the fake's whole-block cadence.
fn block_at(s: u64) -> u64 {
    s * RATE / u64::from(PERIOD)
}

/// The fake's stamps move 23 ms later against the count at 30 s, with no flag and no gap in
/// the index: within 4 s a block carries the discontinuity, marked as the stamps' move, the
/// break is counted once and the warning given once.
#[test]
fn a_silent_move_of_the_stamps_breaks_the_stream_once() {
    let at = block_at(30);
    let ((seen, count), log) = logged(|| {
        pop_through(
            vec![FakeFault::CaptureStampStep {
                at_block: at,
                ns: 23_350_000,
            }],
            40,
        )
    });
    let moved = at * u64::from(PERIOD);
    let flagged: Vec<_> = seen.iter().filter(|b| b.1.breaks_continuity()).collect();
    assert_eq!(flagged.len(), 1, "{flagged:?}");
    let (start, flags) = *flagged[0];
    assert!(flags.contains(BlockFlags::DISCONTINUITY | BlockFlags::STAMPS_MOVED));
    assert!(
        start > moved && start - moved <= 4 * RATE,
        "{start} vs {moved}"
    );
    // The index runs on unrenumbered.
    assert!(
        seen.windows(2)
            .all(|w| w[1].0 == w[0].0 + u64::from(PERIOD))
    );
    assert_eq!(count, 1);
    let warned: Vec<&str> = log
        .lines()
        .filter(|l| l.contains("capture stamps moved"))
        .collect();
    assert_eq!(warned.len(), 1, "{log}");
    // The move's own line only: no capture discontinuity line beside it.
    assert!(!log.contains("capture discontinuit"), "{log}");
    let w = warned[0];
    assert!(w.contains("WARN"), "{w}");
    assert!(w.contains("moved +23.35 ms against the frame count"), "{w}");
    assert!(
        w.contains("frames lost, or this host's time stepped; as frames: about 1121 at 48000 Hz"),
        "{w}"
    );
    assert!(
        w.contains("spread not yet measured, taken as ±150 µs, told beyond ±1200 µs"),
        "{w}"
    );
    assert!(
        w.contains("the 3 s since the move were stamped on the old line"),
        "{w}"
    );
}

/// The other way: the host's time stepped back.
#[test]
fn a_move_back_says_the_hosts_time_stepped_back() {
    let ((_, count), log) = logged(|| {
        pop_through(
            vec![FakeFault::CaptureStampStep {
                at_block: block_at(24),
                ns: -23_350_000,
            }],
            30,
        )
    });
    assert_eq!(count, 1);
    assert!(
        log.contains("moved -23.35 ms against the frame count at sample")
            && log.contains("(this host's time stepped back)"),
        "{log}"
    );
}

/// Latency swings of ±140 µs, held for seconds, never break the stream.
#[test]
fn swings_of_the_stamps_break_nothing() {
    let faults = (0..12)
        .map(|k| FakeFault::CaptureStampStep {
            at_block: block_at(20 + 3 * k),
            ns: match k {
                0 => 140_000,
                _ if k % 2 == 1 => -280_000,
                _ => 280_000,
            },
        })
        .collect();
    let ((seen, count), log) = logged(|| pop_through(faults, 60));
    assert_eq!(count, 0);
    assert!(seen.iter().all(|b| !b.1.breaks_continuity()));
    assert!(!log.contains("capture stamps moved"), "{log}");
}

/// The hourly words: the spread, the bound, the hour's breaks, and on a stream whose bound
/// is over one period, that a single lost period is below what it can tell.
#[test]
fn the_hourly_words_name_spread_bound_and_what_cannot_be_told() {
    let mut own = OwnStamps::new(96_000.0, 64);
    assert_eq!(
        own.hour_text(),
        "; capture stamps against the frame count: spread not yet measured, taken as ±150 µs, \
         breaks told beyond ±1200 µs, 0 break(s) this hour, so a single lost period (0.67 ms) \
         is below what this stream can tell"
    );
    let mut own = OwnStamps::new(48_000.0, 256);
    assert!(!own.hour_text().contains("lost period"));
    let mut b = Breaks::new(48_000.0, 256, false);
    assert_eq!(b.hour_text(), "", "a replay is not watched");
}
