//! What the shadow holds back for the journal's rate limit, a flapping wall clock, and
//! blocks that arrive in batches.

use super::*;

fn inner(w: &mut WakeShadow<Rows>) -> &mut Shadow<Rows> {
    w.0.as_mut().expect("a capture stream")
}

#[test]
fn wake_shadow_withholds_rows_past_the_budget_but_never_minute_or_hour_rows() {
    let rows = Rows::default();
    let log = Rc::clone(&rows.0);
    let mut w = WakeShadow::with_out(48_000.0, false, rows);
    let s = inner(&mut w);
    for k in 0..50 {
        s.text = format!("notice {k}");
        s.emit(Row::Notice);
    }
    for kind in [Row::Minute, Row::Seconds, Row::Hour] {
        s.text = format!("{kind:?}");
        s.emit(kind);
    }
    assert_eq!(s.withheld, 18);
    let written = log.borrow().len();
    assert_eq!(written, 32 + 3);
    // The next span of audio has the budget again.
    s.elapsed += BUDGET_S * 48_000;
    s.roll_budget();
    s.text = "notice after".into();
    s.emit(Row::Notice);
    assert_eq!(log.borrow().len(), written + 1);
    // The hourly row says how many were withheld, and starts the count again.
    s.hr.key = Some(1);
    s.close_hour(End::Turn, Some(2));
    let h = log.borrow().last().expect("a row").1.clone();
    assert!(h.contains("; withheld 18; "), "{h}");
    assert_eq!(s.withheld, 0);
}

#[test]
fn wake_shadow_close_for_a_disagreement_keeps_the_hours_window_cap() {
    let mut w = WakeShadow::with_out(48_000.0, false, Rows::default());
    let s = inner(&mut w);
    let stepped = End::Stepped {
        by_ns: 3e9,
        untold: 0,
    };
    s.cap_shown = MAX_EVENTS_PER_HOUR;
    s.limit_told = true;
    s.hr.key = Some(1);
    s.close_hour(stepped, Some(1));
    assert_eq!(s.cap_shown, MAX_EVENTS_PER_HOUR);
    assert!(s.limit_told);
    s.hr.key = Some(1);
    s.close_hour(End::Turn, Some(2));
    assert_eq!(s.cap_shown, 0);
    assert!(!s.limit_told);
    // A step into another wall hour is in that hour's allowance.
    s.cap_shown = MAX_EVENTS_PER_HOUR;
    s.limit_told = true;
    s.hr.key = Some(2);
    s.close_hour(stepped, Some(4));
    assert_eq!(s.cap_shown, 0);
    assert!(!s.limit_told);
}

#[test]
fn wake_shadow_flapping_wall_clock_closes_at_most_once_per_gap() {
    let mut s = Sim::new(1024);
    s.run(150.0, steady);
    // For a minute the wall clock reads 3 s ahead at every other hand-off.
    let mut flip = false;
    while s.t() < 210.0 {
        flip = !flip;
        s.wall_shift = if flip { 3_000_000_000 } else { 0 };
        s.step(BlockFlags::NONE, steady);
    }
    s.wall_shift = 0;
    s.run(330.0, steady);
    let closed: Vec<String> = s
        .rows(Row::Minute)
        .into_iter()
        .filter(|r| r.contains("; wall time and frame count disagree by "))
        .collect();
    assert!((2..=7).contains(&closed.len()), "{closed:#?}");
    assert!(
        closed
            .iter()
            .any(|r| r.contains(" more since the last such close)")),
        "{closed:#?}"
    );
    let hours = s.rows(Row::Hour);
    assert!(hours.len() <= 8, "{hours:#?}");
    assert!(s.rows(Row::Break).is_empty());
    // The line went on: only the wall clock flapped.
    assert!(
        s.rows(Row::Minute)
            .iter()
            .all(|r| after(r, " line ") == "1")
    );
}

/// The fan-out pops every block since the last hand-off at one instant: a batch of 1, 8 or
/// 64 blocks (64 × 256 frames is a third of a second) reads one wall time, yet every wall
/// second gets its own blocks, none split off into the next or left empty.
#[test]
fn wake_shadow_seconds_hold_their_own_blocks_whatever_the_batch() {
    for batch in [1, 8, 64] {
        let mut s = Sim::new(256);
        s.set_batch(batch);
        s.run(250.0, steady);
        let minutes = s.rows(Row::Minute);
        assert_eq!(minutes.len(), 3, "batch {batch}: {minutes:#?}");
        for r in &minutes {
            assert_eq!(after(r, " ("), "60", "batch {batch}: {r}");
            assert!(
                (num(r, "blocks ") - 11_250.0).abs() <= 1.0,
                "batch {batch}: {r}"
            );
            assert!(!r.contains("disagree"), "batch {batch}: {r}");
        }
        for r in s.rows(Row::Seconds) {
            let (_, _, [floor, ..]) = decode(&r);
            for v in floor {
                assert!(v.expect("every second").abs() <= 0.1, "batch {batch}: {r}");
            }
        }
        assert_eq!(events(&s), 0, "batch {batch}");
    }
}

#[test]
fn wake_shadow_event_windows_open_a_minute_apart_at_least() {
    let mut s = Sim::new(1024);
    // The wake level toggles every 35 s: an event at every toggle.
    let toggle = |t: f64| {
        let w = if (t / 35.0) as u64 % 2 == 1 {
            100_000.0
        } else {
            0.0
        };
        (w, w)
    };
    s.run(600.0, toggle);
    let heads: Vec<f64> = s
        .rows(Row::Second)
        .iter()
        .filter(|r| r.contains(": event on line"))
        .map(|r| {
            after(r, " at ")
                .trim_end_matches(':')
                .parse::<f64>()
                .expect("a time")
        })
        .collect();
    assert!(heads.len() >= 6, "{heads:?}");
    for w in heads.windows(2) {
        assert!(w[1] - w[0] >= 60.0, "{heads:?}");
    }
    // The toggles in between each wrote their one line.
    let lines = s.rows(Row::Event);
    assert!(lines.len() >= 5, "{lines:#?}");
    assert!(s.rows(Row::Second).iter().all(|r| !r.contains("the limit")));
}
