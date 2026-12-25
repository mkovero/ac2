use std::sync::{Arc, Mutex};

use ac2_audio::fake::{FakeFault, StartStampError};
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
    pop_config(
        FakeConfig {
            faults,
            ..FakeConfig::default()
        },
        seconds,
    )
}

fn no_load() -> Arc<FanoutLoad> {
    Arc::new(FanoutLoad::new(Instant::now()))
}

/// The health meter's discontinuities after blocks of these flags, a millisecond of wall
/// time apart from 1 ms on, and the last one's time in ms.
fn uncounted(live: bool, blocks: &[BlockFlags]) -> (u64, Option<u64>) {
    let load = no_load();
    let mut u = Uncounted {
        live,
        pending: None,
    };
    let t = Instant::now();
    for (ms, f) in (1u64..).zip(blocks) {
        u.block(t, ms * 1_000_000, *f, &load);
        u.flush(t, &load);
    }
    u.flush(t + NEXT_BLOCK_WAIT, &load);
    let r = load.read(t);
    (
        r.discontinuities,
        r.last_discontinuity.map(|ns| ns / 1_000_000),
    )
}

/// One event is in one figure: a break the host calls an xrun, in its block or the one after,
/// or the ring a dropped block, is not a discontinuity too.
#[test]
fn a_break_another_figure_counts_is_not_counted_as_a_discontinuity() {
    let ok = BlockFlags::NONE;
    let gap = BlockFlags::DISCONTINUITY;
    let xrun = BlockFlags::XRUN;
    let ring = BlockFlags::OVERFLOW | BlockFlags::DISCONTINUITY;
    assert_eq!(uncounted(true, &[BlockFlags::FIRST, ok, ok]), (0, None));
    assert_eq!(uncounted(true, &[ok, gap, ok]), (1, Some(2)));
    assert_eq!(uncounted(true, &[ok, gap]), (1, Some(2)), "no block after");
    assert_eq!(uncounted(true, &[gap, gap, ok, gap, ok]), (3, Some(4)));
    assert_eq!(uncounted(true, &[ok, gap | xrun, ok, xrun, ok]), (0, None));
    assert_eq!(
        uncounted(true, &[ok, gap, xrun, ok]),
        (0, None),
        "told late"
    );
    assert_eq!(uncounted(true, &[ok, ring, ok]), (0, None));
    assert_eq!(uncounted(true, &[ok, gap, ring, ok]), (1, Some(2)));
    assert_eq!(
        uncounted(true, &[ok, BlockFlags::CONFIG_CHANGE, ok]),
        (1, Some(2))
    );
    // A replay: its host counts no xrun, so nothing else has the recorded ones.
    assert_eq!(uncounted(false, &[ok, gap | xrun, ok, xrun]), (2, Some(4)));
}

/// [`pop_through`] for any fake device.
fn pop_config(config: FakeConfig, seconds: u64) -> (Vec<(u64, BlockFlags)>, u64) {
    let (seen, breaks) = pop_breaks(config, seconds);
    (seen, breaks.count())
}

/// [`pop_config`], the bookkeeping as it ends.
fn pop_breaks(config: FakeConfig, seconds: u64) -> (Vec<(u64, BlockFlags)>, Breaks) {
    let backend = FakeBackend::new(config).expect("fake");
    let req = DuplexRequest::new(vec![0], 0, MaxLevel::from_peak_db(-6.0).expect("level"));
    let (mut stream, mut driver) = backend.open_manual(req).expect("open");
    let mut breaks = Breaks::new(RATE as f64, PERIOD, true, no_load());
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
    (seen, breaks)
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
        w.contains(
            "frames lost, or the capture path's delay rose; as frames: about 1121 at 48000 Hz"
        ),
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

/// The move half way through a second: its size is still the move's, to 100 µs, and so the
/// frames it would be, to 10.
#[test]
fn a_move_inside_a_second_reads_its_full_size() {
    // 187.5 blocks a second: block 94 of second 30 starts 0.501 s into it.
    let at = block_at(30) + 94;
    let (_, log) = logged(|| {
        pop_through(
            vec![FakeFault::CaptureStampStep {
                at_block: at,
                ns: 23_350_000,
            }],
            40,
        )
    });
    let w = log
        .lines()
        .find(|l| l.contains("capture stamps moved"))
        .unwrap_or_else(|| panic!("{log}"));
    let num = |after: &str, end: char| -> f64 {
        let from = w.find(after).unwrap_or_else(|| panic!("{w}")) + after.len();
        let text = &w[from..];
        text[..text.find(end).unwrap_or(text.len())]
            .parse()
            .unwrap_or_else(|e| panic!("{e}: {w}"))
    };
    let ms = num("moved +", ' ');
    assert!((ms - 23.35).abs() < 0.1, "{w}");
    let frames = num("as frames: about ", ' ');
    assert!((frames - 23.35e-3 * RATE as f64).abs() <= 10.0, "{w}");
}

/// The other way: frames cannot be un-lost, and the stamps' clock is monotonic, so a delay of
/// the capture path ended.
#[test]
fn a_move_back_says_the_capture_paths_delay_fell() {
    let ((_, count), log) = logged(|| {
        pop_through(
            vec![FakeFault::CaptureStampStep {
                at_block: block_at(34),
                ns: -23_350_000,
            }],
            40,
        )
    });
    assert_eq!(count, 1);
    assert!(
        log.contains("moved -23.35 ms against the frame count at sample")
            && log.contains("(the capture path's delay fell: frames cannot be un-lost)"),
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

/// Stamps that start 4 ms late and settle on the period, as a stamp filter's do at a
/// stream's start, with a half-second time constant and with one four times slower: no
/// frame was lost and no time stepped, so nothing is flagged, counted or warned of.
#[test]
fn stamps_settling_at_the_start_break_nothing() {
    for decay_s in [0.5, 2.0] {
        let ((seen, count), log) = logged(|| {
            pop_config(
                FakeConfig {
                    start_stamp_error: Some(StartStampError {
                        offset_ns: 4e6,
                        decay_s,
                    }),
                    ..FakeConfig::default()
                },
                60,
            )
        });
        assert_eq!(count, 0, "{decay_s}: {log}");
        assert!(
            seen.iter().all(|(_, f)| !f.breaks_continuity()),
            "{decay_s}"
        );
        assert!(!log.contains("capture stamps"), "{decay_s}: {log}");
    }
}

/// The hourly words: the spread, the bound, the hour's breaks, and on a stream whose bound
/// is over one period, that a single lost period is below what it can tell. An hour without
/// capture stamps tells no break at all, and says so rather than a bound.
#[test]
fn the_hourly_words_name_spread_bound_and_what_cannot_be_told() {
    let mut own = OwnStamps::new(96_000.0, 64);
    assert_eq!(
        own.hour_text(),
        "capture stamps against the frame count: breaks are not told on this stream (no \
         capture stamps)"
    );
    own.stamped_hour = true;
    assert_eq!(
        own.hour_text(),
        "capture stamps against the frame count: spread not yet measured, taken as ±150 µs, \
         breaks told beyond ±1200 µs from 10 s into the stream and after each break the backend \
         flags, 0 break(s) this hour, so a \
         single lost period (0.67 ms) is below what this stream can tell"
    );
    let mut own = OwnStamps::new(48_000.0, 256);
    own.stamped_hour = true;
    assert!(!own.hour_text().contains("lost period"));
}

/// A backend's break (an xrun with frames lost) after which the stamp filter settles again,
/// its stamps 4 ms late for three seconds and then back: the xrun is the one break, counted
/// once, and no move of the stamps follows it.
#[test]
fn stamps_settling_after_a_flagged_break_tell_no_move() {
    let at = block_at(30);
    let back = block_at(33);
    let ((seen, count), log) = logged(|| {
        pop_through(
            vec![
                FakeFault::Xrun {
                    at_block: at,
                    lost_frames: PERIOD,
                },
                FakeFault::CaptureStampStep {
                    at_block: at,
                    ns: 4_000_000,
                },
                FakeFault::CaptureStampStep {
                    at_block: back,
                    ns: -4_000_000,
                },
            ],
            50,
        )
    });
    assert_eq!(count, 1, "{log}");
    assert!(
        seen.iter()
            .all(|(_, f)| !f.contains(BlockFlags::STAMPS_MOVED)),
        "{log}"
    );
    assert!(!log.contains("capture stamps moved"), "{log}");
}

/// The fake's stamps hop 23 ms one way then the other every `every` s from 30 s on, `hops`
/// times: each block's flags, and the log.
fn hopping(every: u64, hops: u64, seconds: u64) -> ((Vec<(u64, BlockFlags)>, u64), String) {
    let faults = (0..hops)
        .map(|k| FakeFault::CaptureStampStep {
            at_block: block_at(30 + every * k),
            ns: if k % 2 == 0 { 23_350_000 } else { -23_350_000 },
        })
        .collect();
    logged(|| pop_through(faults, seconds))
}

/// Stamps that hop beyond the bound every 20 s: the first four moves are flagged and told,
/// then the watch says once that they move too often to be watched, and flags no more.
#[test]
fn stamps_that_move_too_often_are_flagged_four_times_then_left() {
    let ((seen, count), log) = hopping(20, 12, 300);
    let flagged = seen
        .iter()
        .filter(|(_, f)| f.contains(BlockFlags::STAMPS_MOVED))
        .count();
    assert_eq!(flagged, TOO_OFTEN, "{log}");
    assert_eq!(count, TOO_OFTEN as u64);
    assert_eq!(
        log.matches("capture stamps moved").count(),
        TOO_OFTEN + 1,
        "{log}"
    );
    let left: Vec<_> = log.lines().filter(|l| l.contains("too often")).collect();
    assert_eq!(left.len(), 1, "{log}");
    assert!(left[0].contains("WARN"), "{}", left[0]);
    assert!(!log.contains("flagged as breaks again"), "{log}");
}

/// Four moves spread over more than ten minutes are each flagged: the watch stays.
#[test]
fn moves_spread_over_more_than_ten_minutes_are_all_flagged() {
    let ((seen, _), log) = hopping(210, 4, 30 + 3 * 210 + 20);
    let flagged = seen
        .iter()
        .filter(|(_, f)| f.contains(BlockFlags::STAMPS_MOVED))
        .count();
    assert_eq!(flagged, 4, "{log}");
    assert!(!log.contains("too often"), "{log}");
}

/// Once quiet, the watch flags again after an hour without a move, says so once, and the
/// hourly words say which state it is in.
#[test]
fn the_watch_flags_again_after_an_hour_without_a_move() {
    let mut own = OwnStamps::new(RATE as f64, PERIOD);
    for k in 0..TOO_OFTEN as u64 {
        own.too_often(100 + 10 * k, (100 + 10 * k) * RATE);
    }
    assert!(own.quiet.is_some());
    own.stamped_hour = true;
    assert!(!own.flags_move(200));
    let text = own.hour_text();
    assert!(
        text.contains("moves not flagged as breaks since sample 6240000 (they came 4 times in 10 min), 1 move(s) this hour"),
        "{text}"
    );
    let (_, log) = logged(|| {
        own.quiet_over(200 + QUIET_S - 1);
        assert!(own.quiet.is_some());
        own.quiet_over(200 + QUIET_S);
    });
    assert!(own.quiet.is_none());
    assert_eq!(log.matches("flagged as breaks again").count(), 1, "{log}");
    assert!(own.flags_move(200 + QUIET_S + 1));
    own.stamped_hour = true;
    assert!(own.hour_text().contains("breaks told beyond"));
}

/// The watch as the state carries it: settling over the stream's first seconds, then watching
/// on the start spread (measuring it takes an hour of blocks); a move of 23 ms later is counted with its size and where it was
/// told. A replay is not watched.
#[test]
fn the_watch_says_its_state_and_the_last_move() {
    use ac2_proto::model::{StampMoveKind, StampSpread, StampWatchState};
    let config = |faults| FakeConfig {
        faults,
        ..FakeConfig::default()
    };
    let (_, early) = pop_breaks(config(Vec::new()), 5);
    let w = early.watch().expect("watched");
    assert_eq!(w.state, StampWatchState::Settling);
    assert_eq!((w.moves, w.last_move), (0, None));

    let at = block_at(30);
    let faults = vec![FakeFault::CaptureStampStep {
        at_block: at,
        ns: 23_350_000,
    }];
    let (seen, breaks) = pop_breaks(config(faults), 40);
    let w = breaks.watch().expect("watched");
    assert_eq!(w.state, StampWatchState::Watching);
    let start = ac2_core::stamp_spread::START_SPREAD_S;
    assert!(
        matches!(w.spread, StampSpread::NotMeasured { taken } if taken.0 >= start),
        "{w:?}"
    );
    assert!(w.break_bound.0 > 0.0);
    assert_eq!(w.moves, 1);
    let m = w.last_move.expect("a move");
    let flagged = seen.iter().find(|b| b.1.breaks_continuity()).expect("one");
    assert_eq!(m.told_at.0, flagged.0);
    match m.kind {
        StampMoveKind::Stayed { size, .. } => {
            assert!((size.0 - 23.35e-3).abs() < 0.5e-3, "{size:?}");
        }
        k @ StampMoveKind::RanAway { .. } => panic!("{k:?}"),
    }

    assert_eq!(
        Breaks::new(RATE as f64, PERIOD, false, no_load()).watch(),
        None
    );
}

/// The flagged moves a mark carries: one for a move that stayed and one for stamps that run
/// away from the count, each a break of the time line; none for a backend's xrun, a break
/// whose marks were never on a sliding line; and none for the moves the watch no longer flags
/// because they come too often.
#[test]
fn the_moves_count_rises_only_on_a_flagged_move_of_the_stamps() {
    use ac2_proto::model::StampMoveKind;
    let config = |faults| FakeConfig {
        faults,
        ..FakeConfig::default()
    };

    let moved = vec![FakeFault::CaptureStampStep {
        at_block: block_at(30),
        ns: 23_350_000,
    }];
    let (_, b) = pop_breaks(config(moved), 40);
    assert_eq!((b.count(), b.moves()), (1, 1));

    // Stamps gaining 600 µs a second on the count, four spreads of the start spread: no two
    // seconds agree on a level, so the line restarts as run away.
    let away = (0..40)
        .map(|k| FakeFault::CaptureStampStep {
            at_block: block_at(30 + k),
            ns: 600_000,
        })
        .collect();
    let (_, b) = pop_breaks(config(away), 75);
    let w = b.watch().expect("watched");
    assert!(
        matches!(
            w.last_move.map(|m| m.kind),
            Some(StampMoveKind::RanAway { .. })
        ),
        "{w:?}"
    );
    assert!(b.moves() >= 1, "{w:?}");
    assert_eq!(b.moves(), b.count(), "{w:?}");

    let xrun = vec![FakeFault::Xrun {
        at_block: block_at(30),
        lost_frames: PERIOD,
    }];
    let (_, b) = pop_breaks(config(xrun), 40);
    assert_eq!((b.count(), b.moves()), (1, 0));

    let faults = (0..12)
        .map(|k| FakeFault::CaptureStampStep {
            at_block: block_at(30 + 20 * k),
            ns: if k % 2 == 0 { 23_350_000 } else { -23_350_000 },
        })
        .collect();
    let (_, b) = pop_breaks(config(faults), 300);
    let w = b.watch().expect("watched");
    assert!(w.moves > TOO_OFTEN as u32, "{w:?}");
    assert_eq!(b.moves(), TOO_OFTEN as u64);
}
