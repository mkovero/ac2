//! No input makes a row too long or the shadow panic; blocks without a wake time.

use super::*;

/// A small deterministic generator for garbage inputs.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0
    }

    fn f(&mut self) -> f64 {
        const ODD: [f64; 8] = [
            f64::MAX,
            f64::MIN,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            -1e300,
            1e-300,
            -123_456_789_012.0,
        ];
        ODD[(self.next() % 8) as usize]
    }
}

/// The largest Unix second a wall reading in u64 ns can name: a minute's first second and
/// a stream's open second are never longer.
const WALL_S_MAX: u64 = u64::MAX / 1_000_000_000;

/// The longest end a minute can have.
const END_MAX: End = End::Stepped {
    by_ns: -1e300,
    untold: u32::MAX,
};

#[test]
fn wake_shadow_rows_stay_within_their_bounds_for_any_values() {
    let mut g = Lcg(7);
    let secs: Vec<Sec> = (0..60)
        .map(|_| Sec {
            seq: u64::MAX,
            wall_s: u64::MAX,
            at_ns: u64::MAX,
            frame: g.next(),
            floor: g.f(),
            floor_x: g.f(),
            mean_x: g.f(),
            stamp_x: g.f(),
            wake: g.f(),
            stamp: g.f(),
            srv_cb: g.f(),
            fit: g.f(),
            lag: g.f(),
            unc: g.f(),
            mode: Fit::Gathering,
            blocks: u32::MAX,
        })
        .collect();
    let line = Line {
        id: u32::MAX,
        frame: u64::MAX,
        ns: u64::MAX,
        frozen: None,
        seq: u64::MAX,
        stamped: true,
    };
    for (a, b) in [(f64::MAX, 1e300), (-1e300, -1e300), (f64::NAN, 1e-300)] {
        let frozen = Frozen {
            frame0: u64::MAX,
            a,
            b,
        };
        for end in [
            End::Turn,
            End::Stepped {
                by_ns: f64::NAN,
                untold: 0,
            },
            End::Break(Reason::IndexBack),
            End::Stop,
            END_MAX,
        ] {
            let mut out = String::new();
            rows::minute(
                &mut out,
                &rows::MinuteIn {
                    secs: &secs,
                    line: &line,
                    frozen: &frozen,
                    nom_ns: 1e-300,
                    at_ns: u64::MAX,
                    blocks: u32::MAX,
                    breaks: u32::MAX,
                    no_wake: u32::MAX,
                    end,
                },
            );
            assert!(out.len() <= limit(Row::Minute), "{} B: {out}", out.len());
            out.clear();
            rows::second(&mut out, u32::MAX, i64::MIN, &secs[3], &frozen);
            assert!(out.len() <= limit(Row::Second), "{} B: {out}", out.len());
            out.clear();
            rows::seconds(
                &mut out,
                &rows::SecondsIn {
                    first_s: WALL_S_MAX,
                    line: u32::MAX,
                    opened_s: WALL_S_MAX,
                    secs: &secs,
                    frozen: &frozen,
                    end,
                },
            );
            assert!(out.len() <= limit(Row::Seconds), "{} B: {out}", out.len());
            let g = stats::HourFigures {
                mad: f64::MAX,
                pp: -1e300,
                lo: -1e300,
                hi: f64::NAN,
                run: u32::MAX,
            };
            out.clear();
            rows::hour(
                &mut out,
                &rows::HourIn {
                    at_ns: u64::MAX,
                    seconds: usize::MAX,
                    lost: u32::MAX,
                    figures: [g; 3],
                    events: u32::MAX,
                    series_events: [u32::MAX; 3],
                    shown: u32::MAX,
                    withheld: u32::MAX,
                    breaks: u32::MAX,
                    settled_share: f64::NAN,
                    cost_mean_ns: u64::MAX,
                    cost_max_ns: u64::MAX,
                    close_ns: u64::MAX,
                    rows: u32::MAX,
                    rows_max_ns: u64::MAX,
                    bytes: u64::MAX,
                    end: END_MAX,
                },
            );
            assert!(out.len() <= limit(Row::Hour), "{} B: {out}", out.len());
        }
    }
}

/// The seconds row at its longest: the longest Unix seconds and line, every median and
/// difference at the most characters it prints as a number, and the longest end.
#[test]
fn wake_shadow_seconds_row_stays_within_its_bound_at_the_extremes() {
    let frozen = Frozen {
        frame0: 0,
        a: 0.0,
        b: 0.0,
    };
    let base = Sec {
        seq: 0,
        wall_s: 0,
        at_ns: 0,
        frame: 0,
        floor: 0.0,
        floor_x: 0.0,
        mean_x: 0.0,
        stamp_x: 0.0,
        wake: 0.0,
        stamp: 0.0,
        srv_cb: 0.0,
        fit: 0.0,
        lag: 0.0,
        unc: 0.0,
        mode: Fit::Settled,
        blocks: 1,
    };
    let first = WALL_S_MAX - 59;
    let row = |secs: &[Sec], line: u32, end: End| {
        let mut out = String::new();
        rows::seconds(
            &mut out,
            &rows::SecondsIn {
                first_s: first,
                line,
                opened_s: WALL_S_MAX,
                secs,
                frozen: &frozen,
                end,
            },
        );
        out
    };
    // Half the seconds 9 999 tenths under a median of −9 999 999, half 9 999 over it, and
    // the same mirrored: the widest numbers each side can print.
    for m in [-9_999_999.0, 9_999_999.0, -9_999_998.6] {
        let secs: Vec<Sec> = (0..60u64)
            .map(|k| {
                let d = if k % 2 == 0 { -9_999.0 } else { 9_999.0 };
                let v = (m + d) * 100.0;
                Sec {
                    wall_s: first + k,
                    floor: v,
                    stamp: v,
                    fit: v,
                    ..base
                }
            })
            .collect();
        let out = row(&secs, u32::MAX, END_MAX);
        assert!(out.len() <= limit(Row::Seconds), "{} B: {out}", out.len());
        assert!(
            out.contains(" (4294967295 more since the last such close)"),
            "{out}"
        );
        assert!(
            !out[..out.find(';').expect("an end")].contains("over"),
            "{out}"
        );
        assert!(out.contains(" -9999 "), "{out}");
    }
    // Beyond the bounds: `over`; no value: `-`.
    let secs: Vec<Sec> = (0..60u64)
        .map(|k| Sec {
            wall_s: first + k,
            floor: if k == 3 { 1e12 } else { 2e9 },
            stamp: f64::NAN,
            fit: if k < 30 { -1e300 } else { 1e300 },
            ..base
        })
        .collect();
    let out = row(&secs[..59], 7, End::Turn);
    assert!(
        out.starts_with(&format!(
            "wake shadow, seconds: {first} line 7/{WALL_S_MAX} in 0.1 µs: floor over"
        )),
        "{out}"
    );
    assert!(out.contains(" stamp - - - "), "{out}");
    assert!(out.contains(" fit over 0 0 "), "{out}");
    assert!(out.ends_with(" over -"), "{out}");
    // A difference just past a millisecond is `over`, one at it a number.
    let secs: Vec<Sec> = (0..60u64)
        .map(|k| Sec {
            wall_s: first + k,
            floor: match k {
                1 => 999_900.0,
                2 => 1_000_000.0,
                _ => 0.0,
            },
            ..base
        })
        .collect();
    let out = row(&secs, 7, End::Stop);
    assert!(out.contains(" floor 0 0 9999 over 0 "), "{out}");
    assert!(out.ends_with("; stream stopped"), "{out}");
    assert!(out.len() <= limit(Row::Seconds), "{} B: {out}", out.len());
}

#[test]
fn wake_shadow_takes_garbage_blocks_without_panic() {
    let mut g = Lcg(11);
    let rows = Rows::default();
    let log = Rc::clone(&rows.0);
    let mut shadow = WakeShadow::with_out(48_000.0, false, rows);
    let mut b = Block::new(0, 256, 1, BlockFlags::NONE, 0, vec![0.0; 256]);
    // Runs of sane blocks broken by garbage, so lines freeze and rows get written too.
    let mut frame = 0u64;
    let mut ns = 1u64 << 62;
    for k in 0..400_000u64 {
        if k % 5_000 < 30 {
            b.start_sample = g.next();
            b.frames = (g.next() % 5_000) as u32;
            b.callback_ns = g.next() % 3;
            b.host_ns = g.next();
            b.wall_ns = g.next();
            b.capture_stamp = g.next().is_multiple_of(2);
            b.flags = if g.next().is_multiple_of(3) {
                BlockFlags::XRUN
            } else {
                BlockFlags::NONE
            };
        } else {
            frame = frame.wrapping_add(256);
            ns = ns.wrapping_add(5_333_333 + g.next() % 50_000);
            b.start_sample = frame;
            b.frames = 256;
            b.callback_ns = ns;
            b.host_ns = ns.wrapping_sub(g.next() % 4_000_000);
            b.wall_ns = ns;
            b.capture_stamp = true;
            b.flags = BlockFlags::NONE;
        }
        shadow.block(&b);
    }
    drop(shadow);
    assert!(!log.borrow().is_empty());
}

#[test]
fn wake_shadow_skips_and_counts_a_block_without_a_wake_time() {
    let mut s = Sim::new(256);
    s.run(150.0, steady);
    // One block in the 150th second carries no wake time; the stream goes on.
    s.step_edit(BlockFlags::NONE, steady, |b| b.callback_ns = 0);
    s.run(250.0, steady);
    assert!(s.rows(Row::Notice).iter().all(|r| !r.contains("wake time")));
    let minutes = s.rows(Row::Minute);
    let counted: Vec<&String> = minutes.iter().filter(|r| r.contains("no-wake")).collect();
    assert_eq!(counted.len(), 1, "{minutes:#?}");
    assert_eq!(num(counted[0], "no-wake blocks "), 1.0, "{}", counted[0]);
    assert!(counted[0].starts_with("wake shadow, minute: at 1764892920."));
    assert_eq!(s.rows(Row::Break).len(), 0);
    assert_eq!(minutes.len(), 3, "{minutes:#?}");
}

#[test]
fn wake_shadow_without_wake_times_says_so_once() {
    let mut s = Sim::new(256);
    let mut b = Block::new(0, 256, 1, BlockFlags::NONE, 0, vec![0.0; 256]);
    for k in 0..40_000u64 {
        b.start_sample = k * 256;
        b.callback_ns = 0;
        b.host_ns = 1_000 + k;
        b.wall_ns = WALL0_NS + k * 5_333_333;
        s.shadow.as_mut().expect("running").block(&b);
    }
    s.stop();
    let rows = s.all();
    assert_eq!(rows.len(), 1, "{rows:#?}");
    assert_eq!(rows[0].0, Row::Notice);
    assert!(
        rows[0]
            .1
            .contains("a whole minute of blocks without a wake time on this stream at 17648"),
        "{}",
        rows[0].1
    );
}
