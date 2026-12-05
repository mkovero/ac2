//! The shadow fed simulated blocks: a device clock a little off nominal, callbacks that
//! wake a scripted latency after each block's capture, stamps a server filter would give,
//! and a wall clock beside the stamp clock.

use std::cell::RefCell;
use std::rc::Rc;

use ac2_audio::BlockFlags;

use super::*;

mod bounds;
mod breaks;
mod budget;
mod figures;
mod glide;
mod night;
mod streams;
mod wall;

const RATE: u32 = 48_000;
const T0_NS: u64 = 1_000_000_000_000;
/// A wall clock on a minute's turn, so the sim's buckets fall where the asserts expect.
const WALL0_NS: u64 = 1_764_892_800_000_000_000;
const PPM: f64 = 10.0;
/// Least wake latency after a block's last frame, and the stamp's place after capture.
const LAT_NS: f64 = 2e6;
const STAMP_NS: f64 = 5e5;

type Log = Rc<RefCell<Vec<(Row, String)>>>;

#[derive(Debug, Default, Clone)]
struct Rows(Log);

/// The longest a row of `kind` may be, for any input.
fn limit(kind: Row) -> usize {
    match kind {
        Row::Seconds => 1300,
        Row::Hour => 900,
        _ => 600,
    }
}

impl Out for Rows {
    fn row(&mut self, kind: Row, text: &str) {
        assert!(
            text.len() <= limit(kind),
            "{kind:?} row {} bytes: {text}",
            text.len()
        );
        self.0.borrow_mut().push((kind, text.to_owned()));
    }
}

/// A simulated stream: blocks of `period` frames, wake jitter cycling through 0..84 µs
/// often enough that every second holds a least-late wake on the floor. Blocks are popped
/// as the fan-out pops them, `batch` at a time, each reading the wall clock at its pop: the
/// newest block's wake plus the hand-off's wait, the others a µs apart after it.
struct Sim {
    shadow: Option<WakeShadow<Rows>>,
    log: Log,
    rate: u32,
    period: u32,
    frame0: u64,
    t0: u64,
    /// Blocks per jitter cycle.
    cycle: u64,
    k: u64,
    /// Added to the wall clock from now on, ns.
    wall_shift: i64,
    /// The stamp clock's rate against the device clock, ppm, and its change, ppm a second
    /// of audio.
    ppm: f64,
    curve: f64,
    /// Whether blocks carry a capture stamp of their own.
    stamped: bool,
    /// Blocks per hand-off, and the hand-off's blocks so far.
    batch: usize,
    pending: Vec<Block>,
    held: usize,
    /// The newest held block's wake, ns from `t0`, and hand-offs so far.
    last_cb: i64,
    passes: u64,
}

impl Sim {
    fn new(period: u32) -> Self {
        Self::with(RATE, period, 0, T0_NS, false)
    }

    fn with(rate: u32, period: u32, frame0: u64, t0: u64, replay: bool) -> Self {
        let rows = Rows::default();
        let log = Rc::clone(&rows.0);
        let per_s = (u64::from(rate) / u64::from(period)).max(1);
        // A hand-off about every 20 ms, as the fan-out's at its usual publish rates.
        let batch = ((0.02 * f64::from(rate) / f64::from(period)).round() as usize).max(1);
        let mut s = Self {
            shadow: Some(WakeShadow::with_out(f64::from(rate), replay, rows)),
            log,
            rate,
            period,
            frame0,
            t0,
            cycle: (per_s / 2).clamp(1, 13),
            k: 0,
            wall_shift: 0,
            ppm: PPM,
            curve: 0.0,
            stamped: true,
            batch: 0,
            pending: Vec::new(),
            held: 0,
            last_cb: 0,
            passes: 0,
        };
        s.set_batch(batch);
        s
    }

    fn set_batch(&mut self, batch: usize) {
        self.flush();
        self.batch = batch.max(1);
        let p = self.period;
        self.pending = (0..self.batch)
            .map(|_| Block::new(0, p, 1, BlockFlags::NONE, 0, vec![0.0; p as usize]))
            .collect();
    }

    /// Stamp-clock ns of `frame` on the simulated device clock; integer origin so a
    /// Unix-sized clock keeps every ns.
    fn capture_ns(&self, frame: u64) -> u64 {
        let n = (frame - self.frame0) as f64;
        let t = n / f64::from(self.rate);
        let dt = n * 1e9 / f64::from(self.rate) * (1.0 + (self.ppm + 0.5 * self.curve * t) * 1e-6);
        self.t0 + dt.round() as u64
    }

    fn t(&self) -> f64 {
        (self.k * u64::from(self.period)) as f64 / f64::from(self.rate)
    }

    /// Runs until `until_s` of audio; `level(t)` gives the extra wake latency and stamp
    /// offset at time `t`, ns. Ends with a hand-off.
    fn run(&mut self, until_s: f64, level: impl Fn(f64) -> (f64, f64)) {
        while self.t() < until_s {
            self.step(BlockFlags::NONE, &level);
        }
        self.flush();
    }

    fn step(&mut self, flags: BlockFlags, level: impl Fn(f64) -> (f64, f64)) {
        self.step_edit(flags, level, |_| {});
    }

    /// One block, changed by `edit` before it is held for its hand-off.
    fn step_edit(
        &mut self,
        flags: BlockFlags,
        level: impl Fn(f64) -> (f64, f64),
        edit: impl FnOnce(&mut Block),
    ) {
        let start = self.frame0 + self.k * u64::from(self.period);
        let (wake, stamp) = level(self.t());
        let cap = self.capture_ns(start);
        let jitter = (self.k * 7 % self.cycle) as f64 * 84_000.0 / self.cycle as f64;
        // Offsets from the origin in integer ns first: an f64 of a Unix-sized clock
        // reading is only good to 256 ns.
        let cb = ((self.capture_ns(start + u64::from(self.period)) - self.t0) as f64
            + LAT_NS
            + jitter
            + wake) as i64;
        let b = &mut self.pending[self.held];
        b.start_sample = start;
        b.flags = flags;
        b.callback_ns = self.t0.wrapping_add_signed(cb);
        b.host_ns = if self.stamped {
            (cap as i64 + (STAMP_NS + stamp) as i64) as u64
        } else {
            b.callback_ns
        };
        b.capture_stamp = self.stamped;
        edit(b);
        self.last_cb = cb;
        self.held += 1;
        self.k += 1;
        if self.held == self.batch {
            self.flush();
        }
    }

    /// The hand-off: every held block popped at once, after the newest one's wake.
    fn flush(&mut self) {
        let wait = 100_000 + (self.passes * 3 % 7) as i64 * 300_000;
        let pop = WALL0_NS.wrapping_add_signed(self.last_cb + wait + self.wall_shift);
        let shadow = self.shadow.as_mut().expect("running");
        for (j, b) in self.pending[..self.held].iter_mut().enumerate() {
            b.wall_ns = pop + j as u64 * 1_000;
            shadow.block(b);
        }
        if self.held > 0 {
            self.passes += 1;
        }
        self.held = 0;
    }

    /// Skips `n` blocks' worth of frames, as a gap in the sample index.
    fn skip(&mut self, n: u64) {
        self.flush();
        self.k += n;
    }

    /// Ends the stream (the shadow is dropped).
    fn stop(&mut self) {
        self.flush();
        self.shadow = None;
    }

    /// Ends the stream and opens it again after `gap_s` of audio, into the same rows.
    fn reopen(&mut self, gap_s: f64) {
        self.stop();
        self.k += (gap_s * f64::from(self.rate) / f64::from(self.period)) as u64;
        let rows = Rows(Rc::clone(&self.log));
        self.shadow = Some(WakeShadow::with_out(f64::from(self.rate), false, rows));
    }

    fn rows(&self, kind: Row) -> Vec<String> {
        self.log
            .borrow()
            .iter()
            .filter(|(k, _)| *k == kind)
            .map(|(_, t)| t.clone())
            .collect()
    }

    fn all(&self) -> Vec<(Row, String)> {
        self.log.borrow().clone()
    }
}

fn after<'a>(row: &'a str, key: &str) -> &'a str {
    let at = row
        .find(key)
        .unwrap_or_else(|| panic!("no {key:?} in {row}"));
    row[at + key.len()..]
        .split([' ', ';', ',', ')', '('])
        .next()
        .expect("a value")
}

/// A seconds row read back: its first wall second, its line's counter, and per series each
/// second's value in µs (`None` for `-` or `over`); what cut the minute short is left out.
fn decode(row: &str) -> (u64, u32, [Vec<Option<f64>>; 3]) {
    let body = row
        .strip_prefix("wake shadow, seconds: ")
        .unwrap_or_else(|| panic!("not a seconds row: {row}"));
    let body = body.split(';').next().expect("a body");
    let mut it = body.split(' ');
    let mut next = || it.next().unwrap_or_else(|| panic!("short: {row}"));
    let first: u64 = next().parse().expect("a second");
    assert_eq!(next(), "line", "{row}");
    let (line, opened) = next().split_once('/').expect("line/open");
    let line: u32 = line.parse().expect("a line");
    let _: u64 = opened.parse().expect("an open second");
    assert_eq!([next(), next(), next()], ["in", "0.1", "µs:"], "{row}");
    let series = ["floor", "stamp", "fit"].map(|name| {
        assert_eq!(next(), name, "{row}");
        let m = next().parse::<i64>().ok();
        (0..60)
            .map(|_| {
                let d = next().parse::<i64>().ok();
                Some((m? + d?) as f64 / 10.0)
            })
            .collect()
    });
    assert!(it.next().is_none(), "{row}");
    (first, line, series)
}

/// What cut a minute short, as its minute row ends; empty for a whole minute.
fn end_of(row: &str) -> &str {
    [
        "; wall time and frame",
        "; ended by a break",
        "; stream stopped",
    ]
    .iter()
    .find_map(|k| row.find(k))
    .map_or("", |i| &row[i..])
}

/// Every minute row is followed by its seconds row, which ends as it does; returns how
/// many were cut short.
fn ends_carried(s: &Sim) -> usize {
    let all = s.all();
    let mut cut = 0;
    for (k, (kind, row)) in all.iter().enumerate() {
        if *kind != Row::Minute {
            continue;
        }
        let (next, seconds) = &all[k + 1];
        assert_eq!(*next, Row::Seconds, "{seconds}");
        assert_eq!(end_of(seconds), end_of(row), "{row}\n{seconds}");
        cut += usize::from(!end_of(row).is_empty());
    }
    cut
}

fn num(row: &str, key: &str) -> f64 {
    after(row, key)
        .parse()
        .unwrap_or_else(|_| panic!("no number after {key:?} in {row}"))
}

fn tri(row: &str, name: &str) -> [f64; 3] {
    let v: Vec<f64> = after(row, &format!(" {name} "))
        .split('/')
        .map(|x| x.parse().unwrap_or_else(|_| panic!("{name} in {row}")))
        .collect();
    [v[0], v[1], v[2]]
}

/// No level: the steady figures of the script.
fn steady(_: f64) -> (f64, f64) {
    (0.0, 0.0)
}

/// The block period in µs on the simulated device clock.
fn period_us(period: u32) -> f64 {
    f64::from(period) / f64::from(RATE) * 1e6 * (1.0 + PPM * 1e-6)
}

fn events(s: &Sim) -> usize {
    s.rows(Row::Second)
        .iter()
        .filter(|r| r.contains(": event on line"))
        .count()
        + s.rows(Row::Event).len()
}

#[test]
fn wake_shadow_steady_stream_gives_a_minute_row_a_minute() {
    let mut s = Sim::new(256);
    s.run(300.1, steady);
    let notices = s.rows(Row::Notice);
    assert_eq!(notices.len(), 1, "{notices:#?}");
    assert!(
        notices[0].starts_with(
            "wake shadow, line 1 of the stream opened at 1764892800 frozen at 1764892860."
        ),
        "{}",
        notices[0]
    );
    assert!(notices[0].contains("epoch frame 0 host 1000007333387 ns "));
    assert!(!notices[0].contains("no capture stamp"));
    let rows = s.rows(Row::Minute);
    // The first wall minute closes before the line has its 60 whole seconds.
    assert_eq!(rows.len(), 4, "{rows:#?}");
    assert!(s.rows(Row::Second).is_empty());
    let stamp = (STAMP_NS - LAT_NS) / 1e3 - period_us(256);
    for (m, r) in rows.iter().enumerate() {
        assert!(
            r.starts_with(&format!(
                "wake shadow, minute: at {}.0",
                1_764_892_860 + 60 * m
            )),
            "{r}"
        );
        assert_eq!(after(r, " ("), "60", "{r}");
        assert_eq!(after(r, " line "), "1");
        assert_eq!(after(r, "epoch frame "), "0");
        assert_eq!(after(r, " host "), "1000007333387");
        assert!((num(r, " ns, ") - PPM).abs() < 0.01, "{r}");
        for v in tri(r, "floor") {
            assert!(v.abs() <= 0.1, "{r}");
        }
        let wake = tri(r, "wake");
        // The jitter's mean, 6/13 of 84 µs.
        assert!((wake[1] - 38.8).abs() < 1.0, "{r}");
        for v in tri(r, "stamp") {
            assert!((v - stamp).abs() <= 0.2, "{r}");
        }
        let srv = tri(r, "srv-cb");
        assert!((srv[1] - (stamp - wake[1])).abs() <= 1.0, "{r}");
        assert!(num(r, "floor slope ").abs() < 0.01, "{r}");
        let blocks = num(r, "blocks ");
        assert!((blocks - 11_250.0).abs() <= 1.0, "{r}");
        assert_eq!(num(r, "breaks "), 0.0, "{r}");
        assert!(!r.contains("no-wake"), "{r}");
        assert!(r.len() < 480, "{} B: {r}", r.len());
    }
    let last = &rows[3];
    assert!(last.contains("; Settled (settled 60/60 s)"), "{last}");
    for v in tri(last, "fit") {
        assert!(v.abs() < 5.0, "{last}");
    }
}

#[test]
fn wake_shadow_level_shift_opens_an_event_window() {
    let mut s = Sim::new(256);
    // The wakes go 100 µs later at 200 s; the stamps follow over 2 s, as a server's
    // filtered cycle time does.
    let shift = |t: f64| {
        let w = if t >= 200.0 { 100_000.0 } else { 0.0 };
        (w, 100_000.0 * ((t - 200.0) / 2.0).clamp(0.0, 1.0))
    };
    s.run(260.0, shift);
    let seconds = s.rows(Row::Second);
    assert_eq!(seconds.len(), 32, "{seconds:#?}");
    let head = &seconds[0];
    assert!(
        head.starts_with("wake shadow, second: event on line 1 at 1764892800.0")
            || head.starts_with("wake shadow, second: event on line 1 at 1764893000."),
        "{head}"
    );
    // The trigger is the wall second the shift fell in, its blocks part before, part
    // after; the next second carries the whole move.
    assert!(
        head.contains(": µs off the trend of the previous 30 s floor "),
        "{head}"
    );
    let moved = num(head, " floor ");
    assert!(moved > 40.0 && moved < 100.5, "{head}");
    assert!(head.contains("positive = later than it"));
    assert!(seconds[1].starts_with("wake shadow, second: line 1 t-10 wall 1764892990 frame "));
    assert!(seconds[11].starts_with("wake shadow, second: line 1 t+0 wall 1764893000 frame "));
    assert!(seconds[31].starts_with("wake shadow, second: line 1 t+20 wall 1764893020 "));
    assert!(num(&seconds[10], "floor ").abs() < 0.2, "{}", seconds[10]);
    assert!(
        (num(&seconds[12], "floor ") - 100.0).abs() < 0.5,
        "{}",
        seconds[12]
    );
    assert!((num(&seconds[14], "stamp ") - num(&seconds[1], "stamp ") - 100.0).abs() < 1.0);
    let minutes = s.rows(Row::Minute);
    let r = &minutes[2];
    assert!(r.starts_with("wake shadow, minute: at 1764892980."), "{r}");
    let floor = tri(r, "floor");
    assert!(
        floor[0].abs() < 0.2 && (floor[2] - 100.0).abs() < 0.5,
        "{r}"
    );
    let stamp = tri(r, "stamp");
    assert!((stamp[2] - stamp[0] - 100.0).abs() < 0.5, "{r}");
    assert!(!r.contains("; Settled ("), "{r}");
}

#[test]
fn wake_shadow_says_nothing_for_a_replay() {
    let mut s = Sim::with(RATE, 256, 0, T0_NS, true);
    s.run(70.0, steady);
    assert!(s.shadow.as_ref().expect("running").out().is_none());
    s.stop();
    assert!(s.all().is_empty());
}

#[test]
fn wake_shadow_limits_event_windows_an_hour() {
    let mut s = Sim::new(1024);
    // The wake level toggles every 35 s: each toggle stands 100 µs off its previous trend.
    let toggle = |t: f64| {
        let w = if (t / 35.0) as u64 % 2 == 1 {
            100_000.0
        } else {
            0.0
        };
        (w, w)
    };
    s.run(3_620.0, toggle);
    let all = s.all();
    let end = all
        .iter()
        .position(|(k, _)| *k == Row::Hour)
        .expect("an hour row");
    let hour = &all[..end];
    let windows = hour
        .iter()
        .filter(|(_, r)| r.contains(": event on line"))
        .count();
    let limits = hour.iter().filter(|(_, r)| r.contains("the limit")).count();
    assert_eq!(windows, MAX_EVENTS_PER_HOUR as usize);
    assert_eq!(limits, 1);
    let capped: Vec<&String> = hour
        .iter()
        .filter(|(k, _)| *k == Row::Event)
        .map(|(_, r)| r)
        .collect();
    assert!(!capped.is_empty());
    let c = capped[0];
    assert!(c.starts_with("wake shadow, event: at 17648"), "{c}");
    assert!(
        c.contains(" frame ") && c.contains(" line 1; µs off trend floor "),
        "{c}"
    );
    assert!(c.contains(" stamp ") && c.contains(" fit "), "{c}");
    // One capped line per toggle at most, and never two within 20 s.
    let at: Vec<f64> = capped.iter().map(|r| num(r, " at ")).collect();
    for w in at.windows(2) {
        assert!(w[1] - w[0] >= 20.0, "{at:?}");
    }
    let h = &all[end].1;
    assert!(num(h, "events ") > f64::from(MAX_EVENTS_PER_HOUR), "{h}");
    assert!(h.contains("; 30 shown)"), "{h}");
}

#[test]
fn wake_shadow_hourly_row_of_a_steady_stream() {
    let mut s = Sim::new(1024);
    s.run(3_601.0, steady);
    let hours = s.rows(Row::Hour);
    // The first, partial wall hour closes at the first block of the next.
    assert_eq!(hours.len(), 1, "{hours:#?}");
    let h = &hours[0];
    assert!(h.starts_with("wake shadow, hour: at 1764892800.0"), "{h}");
    assert!(
        h.contains(" (3599 s); ") || h.contains(" (3600 s); "),
        "{h}"
    );
    assert!(h.contains("less a line per 10 min per frozen line"), "{h}");
    for name in ["floor", "stamp", "fit"] {
        let v: Vec<f64> = after(h, &format!(" {name} "))
            .split('/')
            .map(|x| x.parse().expect("a number"))
            .collect();
        assert!(v[0] < 1.0 && v[1] < 5.0, "{name}: {h}");
    }
    assert_eq!(num(h, "events "), 0.0);
    assert_eq!(num(h, "breaks "), 0.0);
    let settled: f64 = after(h, "; settled ")
        .trim_end_matches('%')
        .parse()
        .expect("a share");
    assert!(settled >= 90.0, "{h}");
    assert!(num(h, "journal ") > 59.0 * 300.0, "{h}");
    assert!(num(h, "mean ") > 0.0, "{h}");
    assert!(num(h, "rows ") >= 59.0, "{h}");
}

#[test]
fn wake_shadow_stop_writes_the_last_partial_minute_and_hour() {
    let mut s = Sim::new(1024);
    s.run(150.5, steady);
    assert_eq!(s.rows(Row::Minute).len(), 1);
    s.stop();
    let minutes = s.rows(Row::Minute);
    assert_eq!(minutes.len(), 2, "{minutes:#?}");
    let last = &minutes[1];
    assert!(
        last.starts_with("wake shadow, minute: at 1764892920.0"),
        "{last}"
    );
    // 30 whole seconds and the one the stop fell in.
    assert_eq!(after(last, " ("), "31", "{last}");
    assert!(last.ends_with("; stream stopped"), "{last}");
    assert_eq!(ends_carried(&s), 1);
    let hours = s.rows(Row::Hour);
    assert_eq!(hours.len(), 1, "{hours:#?}");
    assert!(hours[0].ends_with("; stream stopped"), "{}", hours[0]);
}
