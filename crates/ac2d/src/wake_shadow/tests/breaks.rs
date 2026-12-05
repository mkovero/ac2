//! Discontinuities: notices, new lines, windows and hours they cut.

use super::*;

#[test]
fn wake_shadow_discontinuity_starts_a_new_line() {
    let mut s = Sim::new(256);
    s.run(90.0, steady);
    s.step(BlockFlags::XRUN, steady);
    s.run(211.0, steady);
    let breaks = s.rows(Row::Break);
    assert_eq!(breaks.len(), 1, "{breaks:#?}");
    let b = &breaks[0];
    assert!(
        b.starts_with("wake shadow, break: line 1 ended at 1764892890."),
        "{b}"
    );
    assert_eq!(num(b, " frame "), 90.0 * f64::from(RATE), "{b}");
    assert_eq!(num(b, " after "), 90.0, "{b}");
    assert!(b.ends_with(" s, frozen; flag"), "{b}");
    // Line 1 froze at 61 s: its one row is the minute the break cut short; line 2's first
    // wall minute closes before it froze, its second is whole.
    let rows = s.rows(Row::Minute);
    assert_eq!(rows.len(), 2, "{rows:#?}");
    assert_eq!(after(&rows[0], " line "), "1");
    assert!(rows[0].starts_with("wake shadow, minute: at 1764892860."));
    assert_eq!(after(&rows[0], " ("), "31", "{}", rows[0]);
    assert_eq!(num(&rows[0], "breaks "), 1.0, "{}", rows[0]);
    assert!(
        rows[0].ends_with("; ended by a break (flag)"),
        "{}",
        rows[0]
    );
    assert_eq!(ends_carried(&s), 1);
    assert_eq!(after(&rows[1], " line "), "2");
    assert!(rows[1].starts_with("wake shadow, minute: at 1764892920."));
    assert_eq!(num(&rows[1], "epoch frame "), 90.0 * f64::from(RATE));
    assert_eq!(num(&rows[1], "breaks "), 0.0);
    for v in tri(&rows[1], "floor") {
        assert!(v.abs() <= 0.1, "{}", rows[1]);
    }
}

#[test]
fn wake_shadow_names_why_a_line_ended() {
    let mut s = Sim::new(1024);
    s.run(30.0, steady);
    // More than a second of frames missing, then the index run back.
    s.skip(100);
    s.run(60.0, steady);
    s.k -= 200;
    s.run(70.0, steady);
    let breaks = s.rows(Row::Break);
    assert_eq!(breaks.len(), 2, "{breaks:#?}");
    assert!(
        breaks[0].ends_with(" s, not frozen; index gap"),
        "{}",
        breaks[0]
    );
    assert!(
        breaks[1].ends_with(" s, not frozen; index back"),
        "{}",
        breaks[1]
    );
    assert!(
        breaks[1].starts_with("wake shadow, break: line 2 "),
        "{}",
        breaks[1]
    );
}

#[test]
fn wake_shadow_stream_breaking_more_often_than_its_freeze_leaves_notices() {
    let mut s = Sim::new(1024);
    for k in 1..=72 {
        s.run(f64::from(k) * 50.0, steady);
        s.step(BlockFlags::XRUN, steady);
    }
    s.run(3_620.0, steady);
    let breaks = s.rows(Row::Break);
    assert!((71..=73).contains(&breaks.len()), "{}", breaks.len());
    for b in &breaks {
        assert!(b.ends_with(" s, not frozen; flag"), "{b}");
        let lived = num(b, " after ");
        assert!((49.0..=51.0).contains(&lived), "{b}");
    }
    assert!(s.rows(Row::Minute).is_empty());
    assert!(s.rows(Row::Notice).is_empty());
    let hours = s.rows(Row::Hour);
    assert_eq!(hours.len(), 1, "{hours:#?}");
    assert!(
        (71.0..=72.0).contains(&num(&hours[0], "breaks ")),
        "{}",
        hours[0]
    );
}

#[test]
fn wake_shadow_break_notices_are_spaced_and_counted() {
    let mut s = Sim::new(256);
    s.run(10.0, steady);
    // A break every block for a while: one notice per 10 s, the rest counted.
    for _ in 0..4_000 {
        s.step(BlockFlags::XRUN, steady);
    }
    s.run(40.0, steady);
    s.step(BlockFlags::XRUN, steady);
    s.flush();
    let breaks = s.rows(Row::Break);
    assert!((3..=4).contains(&breaks.len()), "{breaks:#?}");
    let counted: u32 = breaks
        .iter()
        .filter_map(|b| {
            let at = b.rfind("; ")?;
            b[at + 2..].split(' ').next()?.parse::<u32>().ok()
        })
        .sum();
    assert_eq!(counted as usize + breaks.len(), 4_001, "{breaks:#?}");
}

#[test]
fn wake_shadow_break_inside_an_event_window_closes_it() {
    let mut s = Sim::new(256);
    let shift = |t: f64| {
        let w = if t >= 200.0 { 100_000.0 } else { 0.0 };
        (w, w)
    };
    s.run(205.0, shift);
    s.step(BlockFlags::XRUN, shift);
    s.run(240.0, shift);
    let seconds = s.rows(Row::Second);
    let last = seconds.last().expect("rows");
    assert!(
        last.starts_with("wake shadow, second: window of line 1 closed by a break (flag) at 17648")
            && last.contains(" t+"),
        "{seconds:#?}"
    );
    assert_eq!(
        seconds
            .iter()
            .filter(|r| r.contains(": event on line"))
            .count(),
        1
    );
}

#[test]
fn wake_shadow_break_at_an_hour_boundary() {
    let mut s = Sim::new(1024);
    // To the first block of the second wall hour, which breaks.
    while (s.capture_ns(s.frame0 + (s.k + 1) * 1024) - s.t0) as f64 + LAT_NS < 3_600e9 {
        s.step(BlockFlags::NONE, steady);
    }
    s.step(BlockFlags::XRUN, steady);
    s.run(3_740.0, steady);
    let hours = s.rows(Row::Hour);
    assert_eq!(hours.len(), 1, "{hours:#?}");
    assert!(
        hours[0].starts_with("wake shadow, hour: at 1764892800."),
        "{}",
        hours[0]
    );
    let breaks = s.rows(Row::Break);
    assert_eq!(breaks.len(), 1, "{breaks:#?}");
    assert!(breaks[0].starts_with("wake shadow, break: line 1 ended at 1764896400."));
    assert!(breaks[0].ends_with(", frozen; flag"), "{}", breaks[0]);
    let minutes = s.rows(Row::Minute);
    let line2: Vec<&String> = minutes.iter().filter(|r| r.contains(" line 2 ")).collect();
    assert_eq!(line2.len(), 1, "{minutes:#?}");
    assert!(line2[0].starts_with("wake shadow, minute: at 1764896460."));
    let ended: Vec<&String> = minutes.iter().filter(|r| r.contains("ended by")).collect();
    assert!(ended.len() <= 1, "{ended:#?}");
}
