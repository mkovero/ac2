//! Rates, periods, a long night on a Unix-sized stamp clock, a backend without capture
//! stamps.

use super::*;

/// Runs `secs` at `rate`/`period` and checks the minute rows' floor and rate.
fn check(rate: u32, period: u32, secs: f64) {
    let mut s = Sim::with(rate, period, 0, T0_NS, false);
    s.run(secs, steady);
    let minutes = s.rows(Row::Minute);
    assert!(!minutes.is_empty(), "{rate}/{period}");
    // Blocks per wall minute: the device clock runs PPM fast of the wall clock.
    let per_min = 60.0 * f64::from(rate) / f64::from(period) / (1.0 + PPM * 1e-6);
    for r in &minutes {
        for v in tri(r, "floor") {
            assert!(v.abs() <= 0.2, "{rate}/{period}: {r}");
        }
        assert!((num(r, " ns, ") - PPM).abs() < 0.01, "{rate}/{period}: {r}");
        assert!(
            (num(r, "blocks ") - per_min).abs() <= 2.0,
            "{rate}/{period}: {r}"
        );
    }
    assert_eq!(events(&s), 0, "{rate}/{period}");
}

#[test]
fn wake_shadow_rates_and_periods() {
    // 16 frames at 768 kHz would be 6 million blocks; 64 is the shortest period there.
    for (rate, periods) in [
        (44_100, [16, 256, 4096]),
        (96_000, [16, 256, 4096]),
        (768_000, [64, 256, 4096]),
    ] {
        for period in periods {
            check(rate, period, 125.0);
        }
    }
}

#[test]
fn wake_shadow_sixteen_hours_on_a_unix_sized_clock() {
    let t0 = 1_764_892_800_123_456_789;
    let mut s = Sim::with(RATE, 4096, 1_000_000_000_000, t0, false);
    s.run(16.0 * 3_600.0, steady);
    let minutes = s.rows(Row::Minute);
    assert!(minutes.len() >= 958, "{}", minutes.len());
    let notice = &s.rows(Row::Notice)[0];
    assert!(
        notice.contains("epoch frame 1000000000000 host 1764892800210790976 ns"),
        "{notice}"
    );
    let stamp = (STAMP_NS - LAT_NS) / 1e3 - period_us(4096);
    for r in &minutes {
        for v in tri(r, "floor") {
            assert!(v.abs() <= 0.1, "{r}");
        }
        for v in tri(r, "stamp") {
            assert!((v - stamp).abs() <= 0.1 + 0.05, "{r}");
        }
        assert!((num(r, " ns, ") - PPM).abs() < 0.001, "{r}");
    }
    let hours = s.rows(Row::Hour);
    assert!(hours.len() >= 15, "{}", hours.len());
    for h in &hours {
        let v: Vec<f64> = after(h, " floor ")
            .split('/')
            .map(|x| x.parse().expect("a number"))
            .collect();
        assert!(v[1] <= 0.2, "{h}");
    }
}

#[test]
fn wake_shadow_backend_without_capture_stamps() {
    let mut s = Sim::new(256);
    s.stamped = false;
    let shift = |t: f64| (if t >= 200.0 { 100_000.0 } else { 0.0 }, 0.0);
    s.run(250.0, shift);
    let notice = &s.rows(Row::Notice)[0];
    assert!(
        notice.ends_with(
            "; no capture stamp of the backend's own on this stream (its stamp is the wake): \
             stamp and srv-cb read -"
        ),
        "{notice}"
    );
    for r in s.rows(Row::Minute) {
        assert!(r.contains(" stamp -/-/- srv-cb -/-/- "), "{r}");
        for v in tri(&r, "fit") {
            assert!(v.is_finite(), "{r}");
        }
    }
    let seconds = s.rows(Row::Second);
    assert_eq!(seconds.len(), 32, "{seconds:#?}");
    assert!(
        seconds[11].contains(" stamp - srv-cb - "),
        "{}",
        seconds[11]
    );
}

/// A stream opened again restarts the line counter; the seconds rows tell the two lines
/// apart by the second each stream opened.
#[test]
fn wake_shadow_seconds_rows_name_the_stream_open() {
    let mut s = Sim::new(1024);
    s.run(130.0, steady);
    s.reopen(5.0);
    s.run(270.0, steady);
    s.stop();
    let lines: Vec<String> = s
        .rows(Row::Seconds)
        .iter()
        .map(|r| after(r, " line ").to_owned())
        .collect();
    assert_eq!(
        lines,
        [
            "1/1764892800",
            "1/1764892800",
            "1/1764892935",
            "1/1764892935"
        ],
        "{:#?}",
        s.rows(Row::Seconds)
    );
    let notices = s.rows(Row::Notice);
    assert!(notices[1].starts_with("wake shadow, line 1 of the stream opened at 1764892935 "));
}
