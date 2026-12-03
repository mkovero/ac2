//! The block stamp trace on scripted stamps, and on a fake device's own.

use ac2_audio::fake::FakeFault;
use ac2_audio::{BlockFlags, DuplexRequest, FakeBackend, FakeConfig, MaxLevel};

use super::*;

const RATE: u32 = 48_000;
const PERIOD: u32 = 256;
/// A period, ns.
const PERIOD_NS: u64 = PERIOD as u64 * 1_000_000_000 / RATE as u64;

fn ring() -> StampTrace {
    StampTrace::new(f64::from(RATE), PERIOD, true, false)
}

fn ring_of(t: &mut StampTrace) -> &mut Ring {
    t.0.as_mut().expect("traced")
}

/// A block at `start` whose capture stamp lies `stamp_ns` and whose wake `wake_ns` off the
/// true time of its frames (the wake a period and 40 µs after the capture).
fn block(start: u64, stamp_ns: i64, wake_ns: i64, flags: BlockFlags) -> Block {
    let t = start * 1_000_000_000 / u64::from(RATE) + 5_000_000_000;
    let mut b = Block::new(start, PERIOD, 1, flags, 0, vec![0.0; PERIOD as usize]);
    b.host_ns = t.saturating_add_signed(stamp_ns);
    b.capture_stamp = true;
    b.callback_ns = (t + PERIOD_NS + 40_000).saturating_add_signed(wake_ns);
    b
}

/// `secs` of blocks from index 0, each displaced by `off(seconds)` = (stamp, wake) ns,
/// flagged by `flags(seconds)`; the later block if one came due.
fn feed(
    t: &mut StampTrace,
    from_s: f64,
    secs: f64,
    off: impl Fn(f64) -> (i64, i64),
    flags: impl Fn(u64) -> BlockFlags,
) -> Option<String> {
    let r = ring_of(t);
    let from = (from_s * f64::from(RATE)) as u64 / u64::from(PERIOD);
    let n = (secs * f64::from(RATE)) as u64 / u64::from(PERIOD);
    let mut later = None;
    for k in from..from + n {
        let start = k * u64::from(PERIOD);
        let (s, w) = off(start as f64 / f64::from(RATE));
        later = later.or(r.push(&block(start, s, w, flags(k))).map(|t| t.text));
    }
    later
}

fn note(first_s: f64, before_s: f64) -> TripNote {
    TripNote {
        who: "far (2)".to_owned(),
        first: (first_s * f64::from(RATE)) as u64,
        fit_end: ((first_s - before_s) * f64::from(RATE)) as u64,
    }
}

/// The row starting at `at` s.
fn row<'a>(text: &'a str, at: &str) -> &'a str {
    text.lines()
        .find(|l| l.trim_start().starts_with(at))
        .unwrap_or_else(|| panic!("no row {at}: {text}"))
}

/// 40 s at the block rate: 7 501 blocks of 32 bytes.
#[test]
fn the_ring_holds_forty_seconds_of_blocks_in_fixed_storage() {
    let mut t = ring();
    let r = ring_of(&mut t);
    assert_eq!(r.entries.len(), 7_501);
    assert_eq!(std::mem::size_of::<Entry>(), 32);
    let cap = r.entries.capacity();
    feed(&mut t, 0.0, 100.0, |_| (0, 0), |_| BlockFlags::NONE);
    assert_eq!(ring_of(&mut t).entries.capacity(), cap);
}

/// The capture stamp alone 60 µs late for 1.5 s from the first stamp beyond the gate: the
/// rows over it read the stamp −60 µs (late: a remote capture placed earlier) with the
/// wake's least-late on the line, the server's filter holding the offset; before and
/// after, both on the line. The second block gives the later seconds in whole ones.
#[test]
fn a_kick_in_the_filtered_stamp_only_leaves_the_wake_on_the_line() {
    let mut t = ring();
    let kick = |s: f64| if (30.0..31.5).contains(&s) { 60_000 } else { 0 };
    feed(&mut t, 0.0, 33.5, |s| (kick(s), 0), |_| BlockFlags::NONE);
    let text = ring_of(&mut t).first(note(30.0, 2.0)).text;
    println!("{text}");
    assert!(
        text.contains("least squares over 16.0 s (3000 blocks) ending 2.0 s before 0"),
        "{text}"
    );
    assert!(text.contains("+0.00 ppm"), "{text}");
    assert!(text.contains("0 continuity break(s)"), "{text}");
    assert!(row(&text, "-10.0 s").contains("stamp +0 / +0 / +0   wake +0 / +0"));
    assert!(row(&text, "-0.1 s").contains("stamp +0 / +0 / +0   wake +0 / +0"));
    assert!(row(&text, "+0.0 s").contains("stamp -60 / -60 / -60   wake +0 / +0"));
    assert!(row(&text, "+1.4 s").contains("stamp -60 / -60 / -60   wake +0 / +0"));
    assert!(row(&text, "+1.5 s").contains("stamp +0 / +0 / +0   wake +0 / +0"));
    let rows = |t: &str, at: &str| t.lines().filter(|l| l.trim_start().starts_with(at)).count();
    assert_eq!(rows(&text, "+3.5 s"), 0, "only what was seen: {text}");
    // The second block once ten seconds of the hold have run: 1 s rows from where the
    // first stopped.
    assert!(feed(&mut t, 33.5, 9.9, |_| (0, 0), |_| BlockFlags::NONE).is_none());
    let later = feed(&mut t, 43.4, 0.2, |_| (0, 0), |_| BlockFlags::NONE).expect("due");
    println!("{later}");
    assert!(row(&later, "+3.5 s").contains("stamp +0 / +0 / +0   wake +0 / +0"));
    assert!(row(&later, "+12.5 s").contains("stamp +0"));
    assert_eq!(rows(&later, "+0.0 s"), 0, "{later}");
}

/// The capture stamp and the wake both 60 µs late: the cycle itself moved against the
/// sample count, which the row reads as both displaced.
#[test]
fn a_kick_in_both_stamps_reads_both_displaced() {
    let mut t = ring();
    let kick = |s: f64| if (30.0..31.5).contains(&s) { 60_000 } else { 0 };
    feed(
        &mut t,
        0.0,
        33.5,
        |s| (kick(s), kick(s)),
        |_| BlockFlags::NONE,
    );
    let text = ring_of(&mut t).first(note(30.0, 2.0)).text;
    assert!(row(&text, "+0.5 s").contains("stamp -60 / -60 / -60   wake -60 / -60"));
    assert!(row(&text, "-2.0 s").contains("stamp +0 / +0 / +0   wake +0 / +0"));
}

/// The time base moved, the stamps with it: D read once a second beside the rows, in the
/// row its read falls in, against its line; none in the rows without a read.
#[test]
fn d_reads_beside_the_stamps_in_their_rows() {
    let mut t = ring();
    let kick = |s: f64| if (30.0..31.5).contains(&s) { 60_000 } else { 0 };
    feed(
        &mut t,
        0.0,
        33.5,
        |s| (kick(s), kick(s)),
        |_| BlockFlags::NONE,
    );
    // The stamp clock of index `s` s is `s` s + 5 s (see `block`).
    t.time_base(|d| {
        d.line = Some(d_line());
        d.points = (20..34)
            .map(|k| d_point(f64::from(k) + 0.05, kick(f64::from(k) + 0.05) as f64))
            .collect();
    });
    let text = ring_of(&mut t).first(note(30.0, 2.0)).text;
    assert!(text.contains("its line +8.40 ppm"), "{text}");
    assert!(
        text.contains("stamps and D moving together = the time base moved"),
        "{text}"
    );
    // The time base 60 µs ahead (D +60) put the block stamps 60 µs late: rows of −60.
    assert!(
        text.contains("the time base moving +x shows as stamp rows of about −x"),
        "{text}"
    );
    assert!(
        row(&text, "+0.5 s").contains("stamp -60 / -60 / -60"),
        "{text}"
    );
    assert!(row(&text, "+0.0 s").ends_with("D +60.0"), "{text}");
    assert!(row(&text, "+1.0 s").ends_with("D +60.0"), "{text}");
    assert!(row(&text, "+2.0 s").ends_with("D +0.0"), "{text}");
    assert!(row(&text, "-1.0 s").ends_with("D +0.0"), "{text}");
    assert!(!row(&text, "+0.5 s").contains(" D "), "{text}");
    // One second rows further out take theirs too.
    assert!(row(&text, "-8.0 s").ends_with("D +0.0"), "{text}");
}

/// D's line, 8.4 ppm, with raw time read as the stamp clock.
fn d_line() -> crate::time_base::DLine {
    crate::time_base::fit_d([(0, 0.0), (1_000_000_000, 8_400.0)].into_iter()).expect("a line")
}

/// D at index `s` s moved `by` off [`d_line`]: stamp clock, raw time, D.
fn d_point(s: f64, by: f64) -> (u64, u64, f64) {
    let at = (s * 1e9) as u64 + 5_000_000_000;
    (at, at, d_line().at(at) + by)
}

/// A ramp of the time base: +100 µs over 1.5 s from 30 s, held after.
fn ramp(s: f64) -> f64 {
    100_000.0 * ((s - 30.0) / 1.5).clamp(0.0, 1.0)
}

/// D read ten times a second from 0 to `to` s, its moves `d(seconds)` on a line of 8.4 ppm,
/// on the stamp clock (index `s` s is `s` s + 5 s there), and once a second for the D
/// column; the stamps on the steered clock.
fn fine(t: &mut StampTrace, to: f64, d: impl Fn(f64) -> f64) {
    fine_with(t, to, d, StampClockRuns::Steered);
}

fn fine_with(t: &mut StampTrace, to: f64, d: impl Fn(f64) -> f64, runs: StampClockRuns) {
    t.time_base(|dt| {
        dt.line = Some(d_line());
        dt.points = (0..to as u32)
            .map(|k| d_point(f64::from(k) + 0.05, d(f64::from(k) + 0.05)))
            .collect();
        dt.runs = Some(runs);
        dt.fine = (0..(to * 10.0) as u32)
            .map(|k| {
                let s = f64::from(k) / 10.0 + 0.03;
                ((s * 1e9) as u64 + 5_000_000_000, 3e9 + 8_400.0 * s + d(s))
            })
            .collect();
    });
}

/// The time base ramped +100 µs and the block stamps with it (late by as much): the stamp
/// rows read −100 through the ramp and after, `stamp less D` stays flat at 0 within the
/// reading of D between its reads. D read with the sign flipped, or the stamps moving
/// alone, leaves the ramp in it.
#[test]
fn stamp_less_d_is_flat_through_a_ramp_of_the_time_base() {
    let mut t = ring();
    feed(
        &mut t,
        0.0,
        33.5,
        |s| (ramp(s) as i64, ramp(s) as i64),
        |_| BlockFlags::NONE,
    );
    fine(&mut t, 33.6, ramp);
    let text = ring_of(&mut t).first(note(30.0, 2.0)).text;
    assert!(
        text.contains("block stamps run with the steered clock\n"),
        "{text}"
    );
    assert!(
        text.contains("stamp less D flat through a ramp of stamp and D: the move is the time base's and removing D removes it"),
        "{text}"
    );
    assert!(
        row(&text, "+2.0 s").contains("stamp -100 / -100 / -100"),
        "{text}"
    );
    assert!(
        row(&text, "+0.7 s").contains("stamp -53 / -50 / -47"),
        "{text}"
    );
    let less = |text: &str, at: &str| -> f64 {
        let r = row(text, at);
        let v = r
            .split("stamp less D ")
            .nth(1)
            .unwrap_or_else(|| panic!("{r}"));
        v.trim().parse().expect("a number")
    };
    for at in [
        "-8.0 s", "-1.0 s", "+0.0 s", "+0.7 s", "+1.4 s", "+2.0 s", "+3.0 s",
    ] {
        assert!(less(&text, at).abs() <= 1.0, "{at}: {text}");
    }
    for d in [|s| -ramp(s), |_| 0.0] {
        let mut t = ring();
        feed(
            &mut t,
            0.0,
            33.5,
            |s| (ramp(s) as i64, ramp(s) as i64),
            |_| BlockFlags::NONE,
        );
        fine(&mut t, 33.6, d);
        let text = ring_of(&mut t).first(note(30.0, 2.0)).text;
        assert!(less(&text, "+2.0 s").abs() >= 99.0, "{text}");
    }
}

/// What the shadow means is said for the clock the stamps run with. On the free-running
/// clock the stamps stay put through a ramp of the time base: D reads +100 and `stamp less
/// D` the same sign, +100.
#[test]
fn the_shadow_is_read_for_the_clock_the_stamps_run_with() {
    let mut t = ring();
    feed(&mut t, 0.0, 33.5, |_| (0, 0), |_| BlockFlags::NONE);
    fine_with(&mut t, 33.6, ramp, StampClockRuns::Free);
    let text = ring_of(&mut t).first(note(30.0, 2.0)).text;
    assert!(
        text.contains("stamp less D then shows D's move, same sign as the D column, and proves nothing about the stamps"),
        "{text}"
    );
    let r = row(&text, "+2.0 s");
    assert!(r.contains("stamp +0 / +0 / +0"), "{text}");
    assert!(r.ends_with("D +100.0   stamp less D +100"), "{text}");
    let runs = StampClockRuns::NotMeasured(crate::time_base::RunsNotMeasured::ClocksTooClose {
        d_ppm: 0.2,
    });
    let mut t = ring();
    feed(&mut t, 0.0, 33.5, |_| (0, 0), |_| BlockFlags::NONE);
    fine_with(&mut t, 33.6, |_| 0.0, runs);
    let text = ring_of(&mut t).first(note(30.0, 2.0)).text;
    assert!(
        text.contains("stamp less D cannot say which moved"),
        "{text}"
    );
    assert!(
        text.contains(&format!("block stamps {}", runs.words())),
        "{text}"
    );
}

/// Without D near enough of the fitted blocks the trace says there is no `stamp less D`
/// rather than describe a column it does not give.
#[test]
fn no_shadow_is_said_and_not_described() {
    let mut t = ring();
    feed(&mut t, 0.0, 33.5, |_| (0, 0), |_| BlockFlags::NONE);
    fine_with(&mut t, 33.6, |_| 0.0, StampClockRuns::Steered);
    t.time_base(|d| d.fine.retain(|p| p.0 > 31_000_000_000));
    let text = ring_of(&mut t).first(note(30.0, 2.0)).text;
    assert!(text.contains("no stamp less D in this trace"), "{text}");
    assert!(!text.contains("stamp less D ="), "{text}");
    assert!(!text.contains("stamp less D +"), "{text}");
}

/// A ramp ending just before the trip: D handed over a second ago does not reach the
/// first block's newest rows, which have no `stamp less D`. The later block gives that
/// second again, with D read since, and the ramp's end is flat in it.
#[test]
fn the_later_block_gives_the_first_blocks_newest_second_again() {
    let mut t = ring();
    feed(
        &mut t,
        0.0,
        33.5,
        |s| (ramp(s) as i64, ramp(s) as i64),
        |_| BlockFlags::NONE,
    );
    fine(&mut t, 32.6, ramp);
    let first = ring_of(&mut t).first(note(30.0, 2.0)).text;
    assert!(!row(&first, "+3.0 s").contains("stamp less D"), "{first}");
    fine(&mut t, 44.0, ramp);
    let later = feed(
        &mut t,
        33.5,
        10.5,
        |s| (ramp(s) as i64, ramp(s) as i64),
        |_| BlockFlags::NONE,
    )
    .expect("later");
    assert!(later.contains("its first second again"), "{later}");
    let r = row(&later, "+2.5 s");
    let v: f64 = r
        .split("stamp less D ")
        .nth(1)
        .unwrap_or_else(|| panic!("{later}"))
        .trim()
        .parse()
        .expect("a number");
    assert!(v.abs() <= 1.0, "{later}");
}

/// D between its reads: linear; held a little way past the ends; nothing across a long
/// gap or far from any read.
#[test]
fn d_is_read_linearly_between_its_reads() {
    let fine = [
        (1_000_000_000, 0.0),
        (1_100_000_000, 1_000.0),
        (4_000_000_000, 0.0),
    ];
    assert_eq!(less_d::d_at(&fine, 1_050_000_000), Some(500.0));
    assert_eq!(less_d::d_at(&fine, 1_100_000_000), Some(1_000.0));
    assert_eq!(less_d::d_at(&fine, 900_000_000), Some(0.0));
    assert_eq!(less_d::d_at(&fine, 800_000_000), None);
    assert_eq!(less_d::d_at(&fine, 2_000_000_000), None);
    assert_eq!(less_d::d_at(&fine, 4_100_000_000), Some(0.0));
    assert_eq!(less_d::d_at(&[], 4_100_000_000), None);
}

/// The newest second against the 16 s line before it: a ramp of the time base of 40 µs
/// over half a second in it is a miss of tens of µs as the stamps came, and under half a µs
/// with D taken out; no figure without 12 s of line.
#[test]
fn the_seconds_miss_is_the_moves_and_none_less_d() {
    let mut t = ring();
    feed(&mut t, 0.0, 10.0, |_| (0, 0), |_| BlockFlags::NONE);
    assert_eq!(t.time_base(|_| {}), None);
    let step = |s: f64| 40_000.0 * ((s - 28.9) / 0.5).clamp(0.0, 1.0);
    feed(
        &mut t,
        10.0,
        20.0,
        |s| (step(s) as i64, 0),
        |_| BlockFlags::NONE,
    );
    fine(&mut t, 30.1, step);
    let m = t.time_base(|_| {}).expect("a second");
    assert!(m.raw_ns > 25_000.0, "{m:?}");
    assert!(m.less_d_ns.expect("D held").abs() < 500.0, "{m:?}");
}

/// An xrun inside the window: counted in its row and in the header's window.
#[test]
fn an_xrun_in_the_window_is_counted_in_its_row() {
    let mut t = ring();
    let xrun = 6048; // 32.256 s
    let flags = |k| {
        if k == xrun {
            BlockFlags::XRUN
        } else {
            BlockFlags::NONE
        }
    };
    feed(&mut t, 0.0, 33.5, |_| (0, 0), flags);
    let text = ring_of(&mut t).first(note(30.0, 2.0)).text;
    assert!(row(&text, "+2.2 s").contains("1 break(s)"), "{text}");
    assert!(!row(&text, "+2.1 s").contains("break"), "{text}");
    assert!(text.contains("1 continuity break(s)"), "{text}");
}

/// A run that came two seconds into the stream: under the four seconds a line is fitted
/// on before it, so nothing is told, and why; no later block either.
#[test]
fn too_few_seconds_before_the_run_is_not_told() {
    let mut t = ring();
    feed(&mut t, 0.0, 6.0, |_| (0, 0), |_| BlockFlags::NONE);
    let text = ring_of(&mut t).first(note(3.0, 1.0)).text;
    assert!(
        text.ends_with("not told: 2.0 s of stamped blocks before the run held, under the 4 s a line is fitted on"),
        "{text}"
    );
    assert!(ring_of(&mut t).pending.is_none());
    // The seconds before the run gone from the ring.
    let mut t = ring();
    feed(&mut t, 0.0, 80.0, |_| (0, 0), |_| BlockFlags::NONE);
    let text = ring_of(&mut t).first(note(30.0, 2.0)).text;
    assert!(
        text.ends_with("not told: the ring no longer holds the seconds before the run"),
        "{text}"
    );
}

/// A break inside the seconds before the run, the stamps offset 200 µs before it: the line
/// is fitted on the blocks after it only, and the header says so and how long they span. A
/// break that leaves under four seconds after it refuses, and says why.
#[test]
fn a_break_before_the_run_cuts_the_fit_to_after_it() {
    let at = |secs: f64| (secs * f64::from(RATE)) as u64 / u64::from(PERIOD);
    // At 20.496 s, inside the row from −10 s.
    let brk = at(20.5);
    let flags = move |k| {
        if k == brk {
            BlockFlags::DISCONTINUITY
        } else {
            BlockFlags::NONE
        }
    };
    let mut t = ring();
    let late = |s: f64| (if s < 20.49 { 200_000 } else { 0 }, 0);
    feed(&mut t, 0.0, 33.5, late, flags);
    let text = ring_of(&mut t).first(note(30.0, 2.0)).text;
    println!("{text}");
    assert!(
        text.contains(
            "only after the last of 1 continuity break(s) there (7.5 s of them remained)"
        ),
        "{text}"
    );
    assert!(
        row(&text, "-9.0 s").contains("stamp +0 / +0 / +0"),
        "{text}"
    );
    assert!(row(&text, "-10.0 s").contains("stamp -200 / "), "{text}");
    assert!(row(&text, "-10.0 s").contains("1 break(s)"), "{text}");

    let brk = at(25.0);
    let flags = move |k| {
        if k == brk {
            BlockFlags::DISCONTINUITY
        } else {
            BlockFlags::NONE
        }
    };
    let mut t = ring();
    feed(&mut t, 0.0, 33.5, |_| (0, 0), flags);
    let text = ring_of(&mut t).first(note(30.0, 2.0)).text;
    assert!(
        text.ends_with("not told: 1 continuity break(s) in the seconds before the run leave 3.0 s of stamped blocks after the last, under the 4 s a line is fitted on"),
        "{text}"
    );
}

/// The ring's oldest block inside a row, a break flagged on it: nothing before it to count
/// the break from, so its row reads none (and a row with no stamped block still gives its
/// breaks).
#[test]
fn the_rings_oldest_block_counts_no_break_of_its_own() {
    let mut t = ring();
    feed(
        &mut t,
        0.0,
        33.5,
        |_| (0, 0),
        |k| {
            if k == 0 {
                BlockFlags::DISCONTINUITY
            } else {
                BlockFlags::NONE
            }
        },
    );
    let r = ring_of(&mut t);
    let mut rows = [Row::new(-30.0, -29.0)];
    let line = r.fit(note(30.0, 2.0).fit_end).expect("a line");
    let lines = Lines {
        stamps: &line,
        less: None,
        d: None,
    };
    r.fill(&mut rows, &lines, note(30.0, 0.0).first);
    let mut text = String::new();
    rows[0].text(&mut text);
    assert!(!text.contains("break"), "{text}");
    let mut empty = Row::new(0.0, 1.0);
    empty.breaks = Some((0, 2));
    let mut text = String::new();
    empty.text(&mut text);
    assert!(text.ends_with("no stamped block   2 break(s)"), "{text}");
}

/// A second rig's step while the first's later block is pending: the first's is given
/// now, cut short and saying by whose step; with nothing new since its first block it is
/// not given at all. Each block's lines carry one prefix naming its rig and step.
#[test]
fn a_second_rigs_step_cuts_the_first_ones_later_block_short() {
    let near = TripNote {
        who: "near (3)".to_owned(),
        ..note(31.0, 2.0)
    };
    let mut t = ring();
    feed(&mut t, 0.0, 33.5, |_| (0, 0), |_| BlockFlags::NONE);
    let first = t.trip_text(note(30.0, 2.0));
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].prefix, "far (2): step at 30.0 s:");
    // Nothing new since the first block: no later block.
    let told = t.trip_text(near.clone());
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!(told[0].prefix, "near (3): step at 31.0 s:");

    let mut t = ring();
    feed(&mut t, 0.0, 33.5, |_| (0, 0), |_| BlockFlags::NONE);
    t.trip_text(note(30.0, 2.0));
    feed(&mut t, 33.5, 2.0, |_| (0, 0), |_| BlockFlags::NONE);
    let told = t.trip_text(near);
    assert_eq!(told.len(), 2, "{told:?}");
    assert_eq!(told[0].prefix, "far (2): step at 30.0 s:");
    assert!(
        told[0].text.starts_with("this rig's own block stamps since the step's first trace, against the same lines, its first second again (then given without D's newest reads), cut short by near (3)'s step"),
        "{}",
        told[0].text
    );
    assert!(
        row(&told[0].text, "+4.5 s").contains("stamp +0"),
        "{}",
        told[0].text
    );
    assert_eq!(told[1].prefix, "near (3): step at 31.0 s:");
}

/// A step of this rig's own stamps trips both rigs tracked on them at once, with the same
/// seconds: the second's trip gives one line naming the trace already given, and the first's
/// later block still comes when due.
#[test]
fn rigs_tripped_by_one_step_of_ours_share_one_trace() {
    let mut t = ring();
    feed(&mut t, 0.0, 33.5, |_| (0, 0), |_| BlockFlags::NONE);
    t.trip_text(note(30.0, 2.0));
    let near = TripNote {
        who: "near (3)".to_owned(),
        ..note(30.0, 2.0)
    };
    let told = t.trip_text(near);
    let [told] = &told[..] else {
        panic!("one line: {told:?}");
    };
    assert_eq!(told.prefix, "near (3): step at 30.0 s:");
    assert_eq!(told.text, "same trace as far (2)'s");
    let later = feed(&mut t, 33.5, 10.2, |_| (0, 0), |_| BlockFlags::NONE).expect("due");
    assert!(row(&later, "+3.5 s").contains("stamp +0"), "{later}");
}

/// A replay and a backend without a stamp clock are not traced; a trip says why.
#[test]
fn no_trace_without_both_stamps_says_why() {
    let t = StampTrace::new(f64::from(RATE), PERIOD, false, false);
    assert!(matches!(t.0, Err(w) if w.contains("no callback time")));
    let t = StampTrace::new(f64::from(RATE), PERIOD, true, true);
    assert!(matches!(t.0, Err(w) if w.contains("replay")));
}

/// A fake device's own stamps through the fan-out's pop: its clock steps 100 ppm faster at
/// 30 s (its samples come faster against its stamps: the cycle moves against the sample
/// count) and an xrun is flagged at 31 s. The rows after the step read both stamp and wake
/// displaced by the growing offset, the xrun counted. The fake's start-up stamp error is
/// no use here: it decays from the stream's start, not from a moment the run can be put at.
#[test]
fn a_fake_devices_clock_step_reads_both_displaced() {
    let blocks_s = u64::from(RATE / PERIOD);
    let backend = FakeBackend::new(FakeConfig {
        faults: vec![
            FakeFault::ClockStep {
                at_block: 30 * blocks_s,
                ppb: 100_000,
            },
            FakeFault::XrunFlag {
                at_block: 31 * blocks_s,
            },
        ],
        ..FakeConfig::default()
    })
    .expect("fake");
    let req = DuplexRequest::new(vec![0], 0, MaxLevel::from_peak_db(-6.0).expect("level"));
    let (mut stream, mut driver) = backend.open_manual(req).expect("open");
    let mut t = StampTrace::new(
        f64::from(RATE),
        PERIOD,
        stream.stamp_clock().is_some(),
        false,
    );
    let mut reuse = None;
    for _ in 0..(33 * blocks_s + blocks_s / 2) {
        driver.step();
        while let Some(b) = crate::fanout::pop_block_into(&mut stream, reuse.take()) {
            t.block(&b);
            reuse = Some(b);
        }
    }
    let text = ring_of(&mut t).first(note(30.0, 2.0)).text;
    println!("{text}");
    assert!(
        row(&text, "-1.0 s").contains("stamp +0 / +0 / +0   wake +0 / +0"),
        "{text}"
    );
    // The step at block 5 610 (29.92 s, the fake's whole blocks a second): by the 2.5 s row's
    // middle its samples have run 100 ppm fast for 2.63 s, 263 µs early against the line,
    // the stamp and the wake alike.
    let r = row(&text, "+2.5 s");
    let figs: Vec<f64> = r
        .split(|c: char| !(c.is_ascii_digit() || c == '+' || c == '-' || c == '.'))
        .filter_map(|w| w.parse().ok())
        .collect();
    let (stamp, wake) = (figs[2], figs[5]);
    assert!(
        (stamp - 263.0).abs() < 3.0 && (wake - stamp).abs() < 2.0,
        "{r}"
    );
    // The xrun at block 5 797: 30.92 s.
    assert!(row(&text, "+0.9 s").contains("1 break(s)"), "{text}");
}
