//! The shadow fed simulated blocks: a device clock a little off nominal, callbacks that
//! wake a scripted latency after each block's capture, and stamps a server filter would
//! give.

use ac2_audio::BlockFlags;

use super::*;

const RATE: u32 = 48_000;
const T0_NS: f64 = 1e12;
const PPM: f64 = 10.0;
/// Least wake latency after a block's last frame, and the stamp's place after capture.
const LAT_NS: f64 = 2e6;
const STAMP_NS: f64 = 5e5;

#[derive(Debug, Default)]
struct Rows(Vec<(Row, String)>);

impl Out for Rows {
    fn row(&mut self, kind: Row, text: &str) {
        assert!(
            kind != Row::Minute || text.len() < 600,
            "minute row {} bytes: {text}",
            text.len()
        );
        self.0.push((kind, text.to_owned()));
    }
}

/// A simulated stream: blocks of `period` frames, wake jitter cycling through 0..84 µs over
/// 13 blocks so every second holds a least-late wake on the floor.
struct Sim {
    shadow: WakeShadow<Rows>,
    period: u32,
    k: u64,
    block: Block,
}

impl Sim {
    fn new(period: u32) -> Self {
        Self::with(period, false)
    }

    fn with(period: u32, replay: bool) -> Self {
        Self {
            shadow: WakeShadow::with_out(f64::from(RATE), replay, Rows::default()),
            period,
            k: 0,
            block: Block::new(
                0,
                period,
                1,
                BlockFlags::NONE,
                0,
                vec![0.0; period as usize],
            ),
        }
    }

    fn capture_ns(frame: u64) -> f64 {
        T0_NS + frame as f64 * 1e9 / f64::from(RATE) * (1.0 + PPM * 1e-6)
    }

    /// Runs until `until_s` of audio; `level(t)` gives the extra wake latency and stamp
    /// offset at time `t`, ns.
    fn run(&mut self, until_s: f64, level: impl Fn(f64) -> (f64, f64)) {
        let p = u64::from(self.period);
        while (self.k * p) as f64 / f64::from(RATE) < until_s {
            self.step(BlockFlags::NONE, &level);
        }
    }

    fn step(&mut self, flags: BlockFlags, level: impl Fn(f64) -> (f64, f64)) {
        let start = self.k * u64::from(self.period);
        let t = start as f64 / f64::from(RATE);
        let (wake, stamp) = level(t);
        let cap = Self::capture_ns(start);
        let jitter = (self.k * 7 % 13) as f64 * 7_000.0;
        let b = &mut self.block;
        b.start_sample = start;
        b.flags = flags;
        b.callback_ns =
            (Self::capture_ns(start + u64::from(self.period)) + LAT_NS + jitter + wake) as u64;
        b.host_ns = (cap + STAMP_NS + stamp) as u64;
        b.capture_stamp = true;
        self.shadow.block(&self.block);
        self.k += 1;
    }

    fn rows(&self, kind: Row) -> Vec<&str> {
        self.shadow
            .out()
            .expect("measured")
            .0
            .iter()
            .filter(|(k, _)| *k == kind)
            .map(|(_, t)| t.as_str())
            .collect()
    }
}

fn after<'a>(row: &'a str, key: &str) -> &'a str {
    let at = row
        .find(key)
        .unwrap_or_else(|| panic!("no {key:?} in {row}"));
    row[at + key.len()..]
        .split([' ', ';', ',', ')'])
        .next()
        .expect("a value")
}

fn num(row: &str, key: &str) -> f64 {
    after(row, key).parse().expect("a number")
}

fn tri(row: &str, name: &str) -> [f64; 3] {
    let v: Vec<f64> = after(row, &format!(" {name} "))
        .split('/')
        .map(|x| x.parse().expect("a number"))
        .collect();
    [v[0], v[1], v[2]]
}

/// No level: the steady figures of the script.
fn steady(_: f64) -> (f64, f64) {
    (0.0, 0.0)
}

/// The block period in µs at 256 frames on the simulated device clock.
fn period_us(period: u32) -> f64 {
    f64::from(period) / f64::from(RATE) * 1e6 * (1.0 + PPM * 1e-6)
}

#[test]
fn wake_shadow_steady_stream_gives_a_minute_row_a_minute() {
    let mut s = Sim::new(256);
    s.run(300.0, steady);
    s.step(BlockFlags::NONE, steady);
    let rows = s.rows(Row::Minute);
    assert_eq!(rows.len(), 5, "{rows:#?}");
    assert!(s.rows(Row::Second).is_empty());
    let stamp = (STAMP_NS - LAT_NS) / 1e3 - period_us(256);
    for (m, r) in rows.iter().enumerate() {
        assert!(r.starts_with("wake shadow, minute: "), "{r}");
        assert_eq!(num(r, "frame "), (m * 60 * RATE as usize) as f64, "{r}");
        assert_eq!(after(r, " line "), "1");
        assert_eq!(after(r, "epoch frame "), "0");
        assert!((num(r, "ns, ") - PPM).abs() < 0.01, "{r}");
        for v in tri(r, "floor") {
            assert!(v.abs() <= 0.1, "{r}");
        }
        let wake = tri(r, "wake");
        assert!((wake[1] - 42.0).abs() < 2.0, "{r}");
        for v in tri(r, "stamp") {
            assert!((v - stamp).abs() <= 0.2, "{r}");
        }
        let srv = tri(r, "srv-cb");
        assert!((srv[1] - (stamp - wake[1])).abs() <= 1.0, "{r}");
        assert!(num(r, "floor slope ").abs() < 0.01, "{r}");
        assert_eq!(num(r, "blocks "), 11_250.0, "{r}");
        assert_eq!(num(r, "breaks "), 0.0, "{r}");
    }
    let last = rows[4];
    assert!(last.contains("; Settled (settled 60/60 s)"), "{last}");
    for v in [num(last, "fit start "), num(last, " end ")] {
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
    s.run(250.0, shift);
    let seconds = s.rows(Row::Second);
    assert_eq!(seconds.len(), 32, "{seconds:#?}");
    eprintln!("{}\n{}", seconds[0], seconds[11]);
    assert!(
        seconds[0].starts_with("wake shadow, second: event on line 1: floor moved "),
        "{}",
        seconds[0]
    );
    assert!(
        (num(seconds[0], "moved ") - 100.0).abs() < 0.2,
        "{}",
        seconds[0]
    );
    assert!(seconds[0].contains("positive = later than it"));
    assert!(seconds[1].starts_with("wake shadow, second: t-10 frame 9120000 "));
    assert!(seconds[11].starts_with("wake shadow, second: t+0 frame 9600000 "));
    assert!(seconds[31].starts_with("wake shadow, second: t+20 "));
    assert!((num(seconds[10], "floor ")).abs() < 0.2, "{}", seconds[10]);
    assert!(
        (num(seconds[11], "floor ") - 100.0).abs() < 0.2,
        "{}",
        seconds[11]
    );
    assert!((num(seconds[13], "stamp ") - num(seconds[1], "stamp ") - 100.0).abs() < 1.0);
    let minutes = s.rows(Row::Minute);
    let r = minutes[3];
    assert_eq!(num(r, "frame "), 180.0 * f64::from(RATE));
    let floor = tri(r, "floor");
    assert!(
        floor[0].abs() < 0.2 && (floor[2] - 100.0).abs() < 0.2,
        "{r}"
    );
    let stamp = tri(r, "stamp");
    assert!((stamp[2] - stamp[0] - 100.0).abs() < 0.5, "{r}");
    assert!(!r.contains("(settled 60/60 s)"), "{r}");
    assert!(!r.contains("; Settled ("), "{r}");
}

#[test]
fn wake_shadow_discontinuity_starts_a_new_line() {
    let mut s = Sim::new(256);
    s.run(90.0, steady);
    s.step(BlockFlags::XRUN, steady);
    s.run(151.0, steady);
    let rows = s.rows(Row::Minute);
    assert_eq!(rows.len(), 3, "{rows:#?}");
    assert_eq!(after(rows[0], " line "), "1");
    assert_eq!(after(rows[1], " line "), "1");
    assert_eq!(num(rows[1], "frame "), 60.0 * f64::from(RATE));
    assert_eq!(num(rows[1], "breaks "), 1.0, "{}", rows[1]);
    assert_eq!(after(rows[2], " line "), "2");
    assert_eq!(num(rows[2], "epoch frame "), 90.0 * f64::from(RATE));
    assert_eq!(num(rows[2], "breaks "), 0.0);
    for v in tri(rows[2], "floor") {
        assert!(v.abs() <= 0.1, "{}", rows[2]);
    }
}

#[test]
fn wake_shadow_says_nothing_for_a_replay() {
    let mut s = Sim::with(256, true);
    s.run(70.0, steady);
    assert!(s.shadow.out().is_none());
}

#[test]
fn wake_shadow_without_wake_times_says_so_once() {
    let mut s = Sim::new(256);
    for k in 0..20_000u64 {
        s.block.start_sample = k * 256;
        s.block.callback_ns = 0;
        s.block.host_ns = 1_000 + k;
        s.shadow.block(&s.block);
    }
    let rows = &s.shadow.out().expect("built").0;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].0, Row::Notice);
    assert!(rows[0].1.contains("no wake times on this stream"));
}

#[test]
fn wake_shadow_limits_event_windows_an_hour() {
    let mut s = Sim::new(1024);
    // The wake level toggles every 35 s: each toggle stands 100 µs off its previous 30 s.
    let toggle = |t: f64| {
        let w = if (t / 35.0) as u64 % 2 == 1 {
            100_000.0
        } else {
            0.0
        };
        (w, w)
    };
    s.run(3_700.0, toggle);
    // The hour's rows: up to its row, after which the count starts again.
    let all = &s.shadow.out().expect("measured").0;
    let end = all
        .iter()
        .position(|(k, _)| *k == Row::Hour)
        .expect("an hour row");
    let seconds: Vec<&str> = all[..end]
        .iter()
        .filter(|(k, _)| *k == Row::Second)
        .map(|(_, t)| t.as_str())
        .collect();
    let windows = seconds
        .iter()
        .filter(|r| r.contains(": event on line"))
        .count();
    let limits = seconds.iter().filter(|r| r.contains("the limit")).count();
    assert_eq!(windows, MAX_EVENTS_PER_HOUR as usize);
    assert_eq!(limits, 1);
    let hours = s.rows(Row::Hour);
    assert_eq!(hours.len(), 1, "{hours:#?}");
    let h = hours[0];
    assert!(num(h, "events ") > f64::from(MAX_EVENTS_PER_HOUR), "{h}");
    assert!(h.contains("(30 shown)"), "{h}");
}

#[test]
fn wake_shadow_hourly_row_of_a_steady_stream() {
    let mut s = Sim::new(1024);
    s.run(3_601.0, steady);
    let hours = s.rows(Row::Hour);
    assert_eq!(hours.len(), 1, "{hours:#?}");
    let h = hours[0];
    assert!(h.starts_with("wake shadow, last hour: 3600 s; "), "{h}");
    for name in ["floor", "stamp", "fit"] {
        let v: Vec<f64> = after(h, &format!(" {name} "))
            .split('/')
            .map(|x| x.parse().expect("a number"))
            .collect();
        assert!(v[0] < 1.0 && v[1] < 5.0, "{name}: {h}");
    }
    assert_eq!(num(h, "events "), 0.0);
    let settled: f64 = after(h, "; settled ")
        .trim_end_matches('%')
        .parse()
        .expect("a share");
    assert!(settled >= 90.0, "{h}");
    assert!(num(h, "journal ") > 59.0 * 300.0, "{h}");
    assert!(num(h, "mean ") > 0.0, "{h}");
    let minutes = s.rows(Row::Minute);
    let typical = minutes.last().expect("rows").len();
    eprintln!("minute row {typical} B: {}", minutes.last().expect("rows"));
    eprintln!("hour row: {h}");
}
