//! The seconds rows two hosts are differenced by, the events' three series, and the hourly
//! figures a host reads on its own.

use super::*;

#[test]
fn wake_shadow_seconds_row_follows_each_minute_row() {
    let mut s = Sim::new(256);
    s.run(250.0, steady);
    let all = s.all();
    let minutes: Vec<usize> = (0..all.len())
        .filter(|&k| all[k].0 == Row::Minute)
        .collect();
    assert_eq!(minutes.len(), 3, "{all:#?}");
    assert_eq!(s.rows(Row::Seconds).len(), 3);
    let stamp = (STAMP_NS - LAT_NS) / 1e3 - period_us(256);
    for (m, &k) in minutes.iter().enumerate() {
        let (kind, row) = &all[k + 1];
        assert_eq!(*kind, Row::Seconds, "{row}");
        let (first, line, [floor, st, fit]) = decode(row);
        assert_eq!(first, 1_764_892_860 + 60 * m as u64, "{row}");
        assert_eq!(line, 1);
        assert_eq!(after(row, " line "), "1/1764892800", "{row}");
        for v in &floor {
            assert!(v.expect("every second").abs() <= 0.1, "{row}");
        }
        for v in &st {
            assert!((v.expect("every second") - stamp).abs() <= 0.2, "{row}");
        }
        assert!(fit.iter().all(Option::is_some), "{row}");
        // The minute row's spread is the same seconds'.
        let lo = tri(&all[k].1, "stamp")[0];
        let least = st.iter().flatten().copied().fold(f64::INFINITY, f64::min);
        assert!((least - lo).abs() <= 0.1, "{row} / {}", all[k].1);
        assert!(row.len() < 700, "{} B: {row}", row.len());
    }
}

/// Two hosts on one audio clock: the same wakes, but host A's stamps step by 100 µs. The
/// seconds rows, paired by wall second and subtracted, show the step in the stamp at its
/// second and nothing in the floor.
#[test]
fn wake_shadow_two_hosts_seconds_rows_difference_by_wall_second() {
    let step = |t: f64| (0.0, if t >= 200.0 { 100_000.0 } else { 0.0 });
    let mut a = Sim::new(256);
    a.run(250.0, step);
    let mut b = Sim::new(256);
    b.run(250.0, steady);
    let (ra, rb) = (a.rows(Row::Seconds), b.rows(Row::Seconds));
    assert_eq!(ra.len(), rb.len());
    let mut jumps = Vec::new();
    for (x, y) in ra.iter().zip(&rb) {
        let (fa, la, sa) = decode(x);
        let (fb, lb, sb) = decode(y);
        assert_eq!((fa, la), (fb, lb));
        for k in 0..60 {
            let d = |s: usize| sa[s][k].zip(sb[s][k]).map(|(p, q)| p - q);
            assert!(d(0).expect("a floor").abs() <= 0.1, "{x}\n{y}");
            if d(1).expect("a stamp") > 50.0 {
                jumps.push(fa + k as u64);
            }
        }
    }
    // The step's wall second holds one block from before it.
    assert_eq!(jumps.first(), Some(&1_764_893_000), "{jumps:?}");
    assert_eq!(jumps.len(), 40, "{jumps:?}");
}

#[test]
fn wake_shadow_event_names_every_series_and_counts_them() {
    let mut s = Sim::new(1024);
    // Only the stamps move: the candidate holds while the stamp fails.
    s.run(3_601.0, |t| (0.0, if t >= 200.0 { 100_000.0 } else { 0.0 }));
    let head = s
        .rows(Row::Second)
        .into_iter()
        .find(|r| r.contains(": event on line"))
        .expect("an event");
    assert!(num(&head, " floor ").abs() < 1.0, "{head}");
    assert!(num(&head, " stamp ") > 40.0, "{head}");
    assert!(num(&head, " fit ").abs() < 1.0, "{head}");
    let h = &s.rows(Row::Hour)[0];
    assert!(
        h.contains("; events 1 (floor 0 stamp 1 fit 0 beyond the gate; 1 shown); withheld 0;"),
        "{h}"
    );
}

/// A level step of 100 µs on a wall 10-minute edge: the pieces on the wall's 10 minutes
/// take it up in their two lines, the pieces 5 minutes off have it mid-piece.
#[test]
fn wake_shadow_hourly_figures_see_a_step_on_a_piece_edge() {
    let at = (600 + 2_941_488 * 600) as u64;
    let hour: Vec<HourSec> = (0..3600u64)
        .map(|k| {
            let v = if k >= 600 { 100_000.0 } else { 0.0 };
            HourSec {
                line: 1,
                wall_s: at - 600 + k,
                frame: k * 48_000,
                floor: v,
                stamp: f64::NAN,
                fit: 0.0,
                ..HourSec::default()
            }
        })
        .collect();
    let mut scratch = vec![0.0; HOUR_S];
    let on = stats::detrended(&hour, &mut scratch, &|h: &HourSec| (0.0, h.floor), 0);
    assert!(on.pp < 1.0 && on.run == 0, "{on:?}");
    let g = stats::hour_figures(&hour, 0, &mut scratch, |h| (0.0, h.floor));
    assert!(g.pp > 90.0e3, "{g:?}");
    assert!(g.lo < -40.0e3 && g.hi > 40.0e3, "{g:?}");
    // About 40 s each side of the step stand beyond ±40 µs of the piece's line.
    assert!((70..=90).contains(&g.run), "{g:?}");
    let none = stats::hour_figures(&hour, 0, &mut scratch, |h| (0.0, h.stamp));
    assert!(none.pp.is_nan() && none.run == 0, "{none:?}");
}

#[test]
fn wake_shadow_hourly_row_prints_least_most_and_runs() {
    let mut s = Sim::new(1024);
    // A 60 µs excursion of the floor for 6 s, mid-piece.
    s.run(3_601.0, |t| {
        let w = if (1_000.0..1_006.0).contains(&t) {
            60_000.0
        } else {
            0.0
        };
        (w, 0.0)
    });
    let h = &s.rows(Row::Hour)[0];
    let mad: f64 = after(h, " floor ")
        .split('/')
        .next()
        .and_then(|v| v.parse().ok())
        .expect("a spread");
    assert!(mad < 1.0, "{h}");
    let at = h.find(" floor ").expect("floor");
    let floor = &h[at..];
    // The bump tilts its piece's line a little: a few µs below it elsewhere.
    assert!(num(floor, " lo ").abs() < 3.0, "{h}");
    assert!((num(floor, " hi ") - 60.0).abs() < 1.0, "{h}");
    assert!((5.0..=7.0).contains(&num(floor, " run ")), "{h}");
    assert_eq!(
        num(&h[h.find(" stamp ").expect("stamp")..], " run "),
        0.0,
        "{h}"
    );
    assert!(!h.contains("not kept"), "{h}");
    // No close began the first hour; the second's row times the close that began it, two
    // detrends over 3600 seconds.
    assert_eq!(num(h, "hour close "), 0.0, "{h}");
    s.stop();
    let h = &s.rows(Row::Hour)[1];
    assert!(num(h, "hour close ") >= 1.0, "{h}");
}

/// A 100 µs floor step at a wall hour: on the wall's 10 minutes it is the edge of a piece
/// in both hours, and an hour's store ends there too; the pieces 5 minutes off run on from
/// the last hour's last 5 minutes, so the second hour's row has it mid-piece.
#[test]
fn wake_shadow_hourly_figures_see_a_step_on_the_hour() {
    let mut s = Sim::new(4096);
    // Mid-way through the hour's last wall second: its least-late wake is before the
    // step, the hour's first second's after it.
    s.run(7_201.0, |t| {
        (if t >= 3_599.5 { 100_000.0 } else { 0.0 }, 0.0)
    });
    let rows = s.rows(Row::Seconds);
    let edge = rows
        .iter()
        .map(|r| decode(r))
        .find(|(first, ..)| *first == 1_764_896_340)
        .expect("the hour's last minute");
    assert!(edge.2[0][59].expect("a floor").abs() < 1.0, "{edge:?}");
    let next = rows
        .iter()
        .map(|r| decode(r))
        .find(|(first, ..)| *first == 1_764_896_400)
        .expect("the next hour's first minute");
    assert!(
        (next.2[0][0].expect("a floor") - 100.0).abs() < 1.0,
        "{next:?}"
    );
    let hours = s.rows(Row::Hour);
    assert_eq!(hours.len(), 2, "{hours:#?}");
    let floor = |h: &str| h[h.find(" floor ").expect("floor")..].to_owned();
    let pp = |h: &str| -> f64 {
        after(&floor(h), " floor ")
            .split('/')
            .nth(1)
            .and_then(|v| v.parse().ok())
            .expect("a peak-to-peak")
    };
    assert!(pp(&hours[0]) < 5.0, "{}", hours[0]);
    let h = &hours[1];
    assert!(h.contains(" (3600 s)") || h.contains(" (3599 s)"), "{h}");
    assert!(
        h.contains("(off ones span the hour's edge: every edge mid-piece once)"),
        "{h}"
    );
    assert!(pp(h) > 90.0, "{h}");
    assert!(num(&floor(h), " run ") >= 60.0, "{h}");
}

#[test]
fn wake_shadow_hourly_row_says_when_seconds_were_not_kept() {
    let mut s = Sim::new(1024);
    // A break every eighth block: every break closes a short second.
    while s.t() < 3_601.0 {
        let flags = if s.k % 8 == 7 {
            BlockFlags::XRUN
        } else {
            BlockFlags::NONE
        };
        s.step(flags, steady);
    }
    s.flush();
    let h = &s.rows(Row::Hour)[0];
    let kept = num(h, " (");
    assert_eq!(kept, 3600.0, "{h}");
    assert!(
        num(h, " s, ") > 10_000.0 && h.contains(" more not kept)"),
        "{h}"
    );
}
