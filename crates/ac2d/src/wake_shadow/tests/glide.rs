//! A steady offset rate against the frozen line is not an event; a step on top of it is;
//! a crystal's slow change of rate leaves the hourly row flat.

use super::*;

/// Wakes and stamps gliding at `us_per_s` against the frozen line from when it froze.
fn glide(us_per_s: f64) -> impl Fn(f64) -> (f64, f64) {
    move |t: f64| {
        let g = us_per_s * 1e3 * (t - 60.0).max(0.0);
        (g, g)
    }
}

#[test]
fn wake_shadow_steady_glide_is_no_event() {
    for rate in [3.0, 10.0] {
        let mut s = Sim::new(1024);
        s.run(3_700.0, glide(rate));
        assert_eq!(events(&s), 0, "{rate} µs/s: {:#?}", s.rows(Row::Second));
        let hours = s.rows(Row::Hour);
        assert_eq!(num(&hours[0], "events "), 0.0, "{}", hours[0]);
        // The minute rows read the glide: about 60 s × rate across a minute.
        let m = &s.rows(Row::Minute)[10];
        let floor = tri(m, "floor");
        assert!(
            ((floor[2] - floor[0]) - 59.0 * rate).abs() < 1.5 * rate,
            "{rate}: {m}"
        );
    }
}

#[test]
fn wake_shadow_step_on_a_glide_is_one_event() {
    for rate in [3.0, 10.0] {
        let mut s = Sim::new(1024);
        let g = glide(rate);
        s.run(3_700.0, |t| {
            let (w, st) = g(t);
            let step = if t >= 1_800.0 { 100_000.0 } else { 0.0 };
            (w + step, st + step)
        });
        assert_eq!(events(&s), 1, "{rate} µs/s: {:#?}", s.rows(Row::Second));
        let head = s
            .rows(Row::Second)
            .into_iter()
            .find(|r| r.contains(": event on line"))
            .expect("an event");
        assert!(head.contains(" at 1764894600."), "{head}");
        // The trigger second holds blocks from both sides of the step: its floor, a least,
        // may still read the level before, its mean stamp part of the step.
        let moved = num(&head, " floor ").max(num(&head, " stamp "));
        assert!(moved > 40.0 && moved < 101.0, "{head}");
    }
}

#[test]
fn wake_shadow_hourly_row_takes_a_line_out_per_ten_minutes() {
    let mut s = Sim::new(1024);
    // The device clock's rate against the stamp clock changes by 0.05 ppm across the hour:
    // a straight line per hour would leave about 22 µs of curvature, one per 10 minutes
    // under a µs.
    let bend = |t: f64| {
        let ns = 0.5 * (0.05e-6 / 3_600.0) * t * t * 1e9;
        (ns, ns)
    };
    s.run(3_601.0, bend);
    let h = &s.rows(Row::Hour)[0];
    for name in ["floor", "stamp"] {
        let v: Vec<f64> = after(h, &format!(" {name} "))
            .split('/')
            .map(|x| x.parse().expect("a number"))
            .collect();
        assert!(v[1] < 1.5, "{name}: {h}");
    }
    assert_eq!(num(h, "events "), 0.0, "{h}");
}
