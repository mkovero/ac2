use super::*;

/// Raw time of the scripts' zero, s: far from the clock's origin.
const T0: f64 = 10_000.0;

/// A deterministic generator: xorshift64, uniform and normal.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }

    fn normal(&mut self) -> f64 {
        let (u, v) = (self.next().max(1e-12), self.next());
        (-2.0 * u.ln()).sqrt() * (std::f64::consts::TAU * v).cos()
    }
}

/// A clean D like this host's: 8.4 ppm against the raw clock, steered in one 4 s interval
/// of five by up to ±1.5 ppm, the phase pulled back over 6 s, and 0.2 µs of read scatter.
/// Its 16 s lines miss the next second by 0.4–0.5 µs as a rule, 4 µs at the 99th
/// percentile and about 6 µs at worst over an hour: a little worse than measured here
/// (0.26, 3.8 and 6.2 µs), so it is no kinder than the host.
struct Clean {
    rng: Rng,
    phase_us: f64,
    dev_ppm: f64,
    second: i64,
    noise: bool,
}

impl Clean {
    fn new(seed: u64, noise: bool) -> Self {
        Self {
            rng: Rng(seed),
            phase_us: 0.0,
            dev_ppm: 0.0,
            second: i64::MIN,
            noise,
        }
    }

    /// D at `t` s, µs (calls come in time order).
    fn at(&mut self, t: f64) -> f64 {
        if !self.noise {
            return 8.4 * t;
        }
        let s = t.floor() as i64;
        while self.second < s {
            if self.second == i64::MIN {
                self.second = s - 1;
            }
            self.second += 1;
            if self.second.rem_euclid(4) == 0 {
                let kick = if self.rng.next() < 0.2 {
                    1.5 * (self.rng.next() * 2.0 - 1.0)
                } else {
                    0.0
                };
                self.dev_ppm = kick - self.phase_us / 6.0;
            }
            self.phase_us += self.dev_ppm;
        }
        8.4 * t + self.phase_us + 0.2 * self.rng.normal()
    }
}

/// Piecewise linear through `pts` (s, µs); the first value before them, the last after.
fn lerp(pts: &[(f64, f64)], t: f64) -> f64 {
    if t <= pts[0].0 {
        return pts[0].1;
    }
    for w in pts.windows(2) {
        let ((t0, y0), (t1, y1)) = (w[0], w[1]);
        if t <= t1 {
            return y0 + (y1 - y0) * (t - t0) / (t1 - t0);
        }
    }
    pts[pts.len() - 1].1
}

/// A: a lasting ramp, holding +117…+124 to +12 and staying.
fn shape_a(t: f64) -> f64 {
    if t > 2.0 {
        return 120.5 + 3.5 * (1.3 * t.min(12.0)).sin();
    }
    lerp(
        &[
            (-1.4, 0.0),
            (-1.3, 6.0),
            (-1.0, 27.0),
            (-0.5, 54.0),
            (0.0, 57.0),
            (1.0, 76.0),
            (2.0, 120.0),
        ],
        t,
    )
}

/// B: a ramp, then most of the way back, staying near +25.
fn shape_b(t: f64) -> f64 {
    lerp(
        &[
            (-0.2, 0.0),
            (0.0, 19.0),
            (1.0, 91.0),
            (2.6, 86.0),
            (3.0, 55.0),
            (12.0, 25.0),
        ],
        t,
    )
}

/// C: a bump both ways, then a lasting move holding −84…−122 to +12 and staying.
fn shape_c(t: f64) -> f64 {
    if t > 2.1 {
        return -103.0 - 19.0 * (0.9 * (t.min(12.0) - 2.1)).cos();
    }
    lerp(
        &[
            (-5.1, 0.0),
            (-5.0, -24.0),
            (-4.0, -7.0),
            (-3.0, 45.0),
            (-1.3, 68.0),
            (-1.0, 34.0),
            (-0.7, -6.0),
            (0.0, -71.0),
            (2.1, -121.0),
        ],
        t,
    )
}

/// What a run of the detector saw.
#[derive(Debug, Default)]
struct Run {
    told: Vec<(f64, Told)>,
    /// Seconds at which the state was Unsteady, and the newest state.
    unsteady: Vec<f64>,
    states: Vec<(f64, TimeBaseState)>,
}

impl Run {
    fn moved(&self) -> Vec<Disturbance> {
        self.told
            .iter()
            .filter_map(|(_, t)| match t {
                Told::Moved(d) => Some(*d),
                Told::Settled { .. } | Told::Unsettled { .. } => None,
            })
            .collect()
    }

    fn settled(&self) -> Vec<(f64, f64)> {
        self.told
            .iter()
            .filter_map(|(at, t)| match t {
                Told::Settled { by_ns, .. } => Some((*at, *by_ns)),
                Told::Moved(_) | Told::Unsettled { .. } => None,
            })
            .collect()
    }
}

/// Samples once a second from `from` to `to` s (shifted by `phase`) of a clean D plus
/// `shape` µs; `refuse` says which samples are refused.
fn run(
    det: &mut Detector,
    clean: &mut Clean,
    shape: impl Fn(f64) -> f64,
    (from, to, phase): (i64, i64, f64),
    refuse: impl Fn(f64) -> bool,
) -> Run {
    let mut out = Run::default();
    for k in from..=to {
        let t = k as f64 + phase;
        let d = clean.at(t) + shape(t);
        let at = ((T0 + t) * 1e9) as u64;
        let d = (!refuse(t)).then_some(d * 1e3);
        if let Some(told) = det.push(at, d) {
            out.told.push((t, told));
        }
        let st = det.state();
        if matches!(st, TimeBaseState::Unsteady { .. }) {
            out.unsteady.push(t);
        }
        out.states.push((t, st));
    }
    out
}

/// One disturbance from a script, as the tests below judge it.
fn one(shape: impl Fn(f64) -> f64, phase: f64, seed: u64) -> (Disturbance, f64, Run) {
    let (mut det, mut clean) = (Detector::new(), Clean::new(seed, true));
    let r = run(&mut det, &mut clean, shape, (-60, 200, phase), |_| false);
    let moved = r.moved();
    let settled = r.settled();
    assert_eq!(moved.len(), 1, "one move told: {:?}", r.told);
    assert_eq!(settled.len(), 1, "one settle told: {:?}", r.told);
    assert_eq!(det.last_hour().0, 1);
    let (at, by) = settled[0];
    assert_eq!(by, det.last_hour().1.expect("held").by_ns);
    // Unsteady without a break from the onset to the settle.
    let (first, last) = (r.unsteady[0], *r.unsteady.last().expect("held"));
    assert_eq!(
        r.unsteady.len() as f64,
        last - first + 1.0,
        "{:?}",
        r.unsteady
    );
    assert_eq!(last + 1.0, at);
    (det.last_hour().1.expect("held"), at, r)
}

fn us(ns: f64) -> f64 {
    ns / 1e3
}

#[test]
fn a_lasting_ramp_is_one_move_of_its_full_size_settling_a_minute_after_it_stops() {
    for (phase, seed) in [(0.0, 1), (0.5, 2), (0.0, 3), (0.5, 4)] {
        let (d, at, _) = one(shape_a, phase, seed);
        assert!((115.0..=127.0).contains(&us(d.by_ns)), "{phase}: {d:?}");
        // The growth stops at +2: the first second after it that holds starts the minute.
        assert!((62.0..=63.5).contains(&at), "{phase}: settled at {at}");
        assert!(d.over_s <= 13.0, "{d:?}");
    }
}

#[test]
fn a_ramp_then_partial_return_is_one_move_the_size_of_its_peak() {
    for (phase, seed) in [(0.0, 5), (0.5, 6), (0.0, 7), (0.5, 8)] {
        let (d, at, _) = one(shape_b, phase, seed);
        assert!(
            (84.0..=97.0).contains(&us(d.by_ns)),
            "{phase}: {d:?}, not the 25 it came to"
        );
        // It keeps moving back until +12.
        assert!((70.0..=74.0).contains(&at), "{phase}: settled at {at}");
    }
}

#[test]
fn a_bump_then_a_lasting_move_is_one_move_never_told_back() {
    for (phase, seed) in [(0.0, 9), (0.5, 10), (0.0, 11), (0.5, 12)] {
        let (d, at, r) = one(shape_c, phase, seed);
        assert!((-126.0..=-112.0).contains(&us(d.by_ns)), "{phase}: {d:?}");
        // The bump opens it: never Steady between the bump and the lasting move.
        assert!(
            r.unsteady[0] <= -4.5,
            "{phase}: opened at {}",
            r.unsteady[0]
        );
        assert!((70.0..=74.0).contains(&at), "{phase}: settled at {at}");
    }
}

/// Lasting moves a receiving rig's gate caught from one side only, A's ramp scaled.
#[test]
fn smaller_lasting_moves_are_found_at_their_size() {
    for (size, seed) in [(-71.0, 21), (-67.0, 22), (-58.0, 23)] {
        for phase in [0.0, 0.5] {
            let k = size / 120.5;
            let (d, at, _) = one(|t| k * shape_a(t), phase, seed);
            // The clean D's own excursion off its 16 s line over the seconds of the move,
            // up to about 6 µs, rides on the size.
            assert!((us(d.by_ns) - size).abs() <= 9.0, "{size} {phase}: {d:?}");
            // A hold sample read against the last moving one carries both their clean
            // excursions: a steering kick in the first seconds of the hold can still read as
            // moving, and puts the settle a few seconds later.
            assert!(
                (62.0..=66.0).contains(&at),
                "{size} {phase}: settled at {at}"
            );
        }
    }
}

#[test]
fn refused_samples_inside_a_ramp_are_gaps() {
    let (mut det, mut clean) = (Detector::new(), Clean::new(31, true));
    let r = run(&mut det, &mut clean, shape_a, (-60, 200, 0.0), |t| {
        (-1.0..=1.0).contains(&t) || t == 5.0
    });
    assert_eq!(r.moved().len(), 1, "{:?}", r.told);
    assert_eq!(r.settled().len(), 1, "{:?}", r.told);
    let d = det.last_hour().1.expect("held");
    // The onset is the first sample read: +120 at +2.
    assert_eq!(d.at, ((T0 + 2.0) * 1e9) as u64);
    assert!((115.0..=127.0).contains(&us(d.by_ns)), "{d:?}");
    assert_eq!(r.settled()[0].0, 62.0);
}

#[test]
fn a_further_move_before_the_settle_restarts_it_and_keeps_the_larger_size() {
    // +60 more at +30: 180 from the original line, larger than either alone.
    let (mut det, mut clean) = (Detector::new(), Clean::new(41, false));
    let r = run(
        &mut det,
        &mut clean,
        |t| shape_a(t) + if t >= 30.0 { 60.0 } else { 0.0 },
        (-60, 200, 0.0),
        |_| false,
    );
    assert_eq!((r.moved().len(), r.settled().len()), (1, 1), "{:?}", r.told);
    let st = |at: f64| r.states.iter().find(|s| s.0 == at).expect("held").1;
    assert!(
        matches!(
            st(29.0),
            TimeBaseState::Unsteady {
                settles_in_s: 33,
                ..
            }
        ),
        "{:?}",
        st(29.0)
    );
    assert!(
        matches!(
            st(30.0),
            TimeBaseState::Unsteady {
                settles_in_s: 60,
                ..
            }
        ),
        "{:?}",
        st(30.0)
    );
    let (at, by) = r.settled()[0];
    assert_eq!(at, 90.0);
    assert!((us(by) - 180.0).abs() < 4.0, "{by}");
    // Back by 200 at +30: −76 from the original line, smaller than the +124 before.
    let (mut det, mut clean) = (Detector::new(), Clean::new(42, false));
    let r = run(
        &mut det,
        &mut clean,
        |t| shape_a(t) - if t >= 30.0 { 200.0 } else { 0.0 },
        (-60, 200, 0.0),
        |_| false,
    );
    assert_eq!((r.moved().len(), r.settled().len()), (1, 1), "{:?}", r.told);
    let (at, by) = r.settled()[0];
    assert_eq!(at, 90.0);
    assert!((us(by) - 124.0).abs() < 1.0, "{by}");
}

#[test]
fn the_settle_comes_on_the_second() {
    let (mut det, mut clean) = (Detector::new(), Clean::new(0, false));
    let r = run(&mut det, &mut clean, shape_a, (-60, 70, 0.0), |_| false);
    let st = |at: f64| r.states.iter().find(|s| s.0 == at).expect("held").1;
    // Growth stops at +2; the hold within the bound from +3.
    for (at, left) in [(2.0, 60), (3.0, 59), (32.0, 30), (61.0, 1)] {
        match st(at) {
            TimeBaseState::Unsteady {
                settles_in_s,
                since_ns,
                ..
            } => {
                assert_eq!(settles_in_s, left, "{at}");
                assert_eq!(since_ns, ((T0 - 1.0) * 1e9) as u64);
            }
            other => panic!("{at}: {other:?}"),
        }
    }
    assert!(
        matches!(st(62.0), TimeBaseState::Steady { .. }),
        "{:?}",
        st(62.0)
    );
    assert_eq!(
        r.settled(),
        vec![(62.0, det.last_hour().1.expect("held").by_ns)]
    );
}

#[test]
fn a_clean_hour_never_moves() {
    for seed in [51, 52, 53] {
        let (mut det, mut clean) = (Detector::new(), Clean::new(seed, true));
        let r = run(
            &mut det,
            &mut clean,
            |_| 0.0,
            (0, 3600, 0.0),
            |t| t % 97.0 == 13.0,
        );
        assert!(r.told.is_empty(), "{seed}: {:?}", r.told);
        match det.state() {
            TimeBaseState::Steady {
                rate_ppm,
                scatter_ns,
                bound_ns,
                rate_change,
            } => {
                assert!((rate_ppm - 8.4).abs() < 1.0, "{rate_ppm}");
                assert!(scatter_ns < bound_ns, "{scatter_ns}");
                assert_eq!(rate_change.map(|r| r.minutes), Some(RATE_MINUTES));
            }
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn a_slow_change_of_rate_is_not_a_move() {
    // 0.5 ppm more from +100 s, at once and over 20 s.
    for ramp in [0.0, 20.0] {
        let (mut det, mut clean) = (Detector::new(), Clean::new(61, true));
        let extra = |t: f64| {
            let u = (t - 100.0).max(0.0);
            // Integral of a rate rising linearly to 0.5 ppm over `ramp` s, µs.
            if ramp == 0.0 || u >= ramp {
                0.5 * (u - ramp / 2.0).max(0.0)
            } else {
                0.25 * u * u / ramp
            }
        };
        let r = run(&mut det, &mut clean, extra, (0, 900, 0.0), |_| false);
        assert!(
            r.told.is_empty() && r.unsteady.is_empty(),
            "{ramp}: {:?}",
            r.told
        );
    }
}

#[test]
fn a_wander_inside_the_bound_shows_as_rate_change_not_a_move() {
    // ±10 µs, two-minute period: the rate swings ±0.52 ppm, and one-minute fits, each over
    // half a period, average that to about half: here 0.52 ppm apart, and never a move.
    let w = |t: f64| 10.0 * (std::f64::consts::TAU * t / 120.0 + 0.7).sin();
    let (mut det, mut clean) = (Detector::new(), Clean::new(71, false));
    let r = run(&mut det, &mut clean, w, (0, 900, 0.0), |_| false);
    assert!(r.told.is_empty() && r.unsteady.is_empty(), "{:?}", r.told);
    // The spread the one-minute fits of the wander give, fitted here directly.
    let fit_rate = |a: f64| {
        let pts: Vec<_> = (0..=60).map(|k| (a + k as f64, w(a + k as f64))).collect();
        let n = pts.len() as f64;
        let (mx, my) = (
            pts.iter().map(|p| p.0).sum::<f64>() / n,
            pts.iter().map(|p| p.1).sum::<f64>() / n,
        );
        pts.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum::<f64>()
            / pts.iter().map(|p| (p.0 - mx).powi(2)).sum::<f64>()
    };
    let want = (fit_rate(0.0) - fit_rate(60.0)).abs();
    match det.state() {
        TimeBaseState::Steady {
            rate_change: Some(c),
            ..
        } => {
            assert_eq!(c.minutes, RATE_MINUTES);
            println!("{c:?} against {want}");
            assert!(c.ppm > 0.3, "{c:?}");
            assert!((c.ppm - want).abs() < 0.1 * want, "{c:?} against {want}");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn too_few_samples_cannot_tell() {
    let mut det = Detector::new();
    assert_eq!(
        det.state(),
        TimeBaseState::CannotTell(CannotTell::FewSamples {
            held: 0,
            need: MIN_FIT
        })
    );
    let mut clean = Clean::new(81, false);
    let r = run(&mut det, &mut clean, |_| 0.0, (0, 8, 0.0), |_| false);
    assert_eq!(
        r.states[7].1,
        TimeBaseState::CannotTell(CannotTell::FewSamples {
            held: 7,
            need: MIN_FIT
        })
    );
    assert!(matches!(r.states[8].1, TimeBaseState::Steady { .. }));
    // Refused samples are not counted towards a line: 9 s with 5 refused is under it.
    let mut det = Detector::new();
    let r = run(
        &mut det,
        &mut clean,
        |_| 0.0,
        (100, 120, 0.0),
        |t| t % 2.0 == 0.0,
    );
    assert!(
        matches!(r.states[16].1, TimeBaseState::CannotTell(_)),
        "{:?}",
        r.states[16]
    );
    assert!(
        matches!(r.states[17].1, TimeBaseState::Steady { .. }),
        "{:?}",
        r.states[17]
    );
}

/// A time base that moves 50 µs and then wanders for good, ±30 µs with a 90 s period, for
/// two hours: it is told still unsettled about once a minute and no more, and the move
/// keeps its size, of the order of the wander. Steered 0.5 ppm faster after the onset as
/// well (3.6 ms over the two hours against the line before it), the size still holds.
#[test]
fn a_wander_that_never_settles_keeps_its_size_and_tells_once_a_minute() {
    for faster in [0.0, 500.0] {
        let mut det = Detector::new();
        let (mut told, mut unsettled) = (0, 0);
        let mut by: f64 = 0.0;
        for k in 0..(3 * 3600u64) {
            let t = k as f64;
            let wander = if k >= 3600 {
                50_000.0
                    + faster * (t - 3600.0)
                    + 30_000.0 * (2.0 * std::f64::consts::PI * t / 90.0).sin()
            } else {
                0.0
            };
            let d = 8_400.0 * t + wander + 70.0 * ((k * 7_919) % 11) as f64;
            if let Some(x) = det.push(((T0 + t) * 1e9) as u64, Some(d)) {
                told += 1;
                unsettled += usize::from(matches!(x, Told::Unsettled { .. }));
            }
            if let TimeBaseState::Unsteady { by_ns, .. } = det.state() {
                by = by.max(by_ns.abs());
            }
        }
        assert!(by > 40_000.0 && by < 150_000.0, "{faster}: {by}");
        assert!(told <= 2 * 60 + 2, "{faster}: {told} lines over two hours");
        if faster == 0.0 {
            assert!(unsettled >= 2 * 60 - 2, "{unsettled} of {told} line(s)");
            assert!(matches!(
                det.state(),
                TimeBaseState::Unsteady {
                    unsettled_s: Some(7_100..),
                    ..
                }
            ));
        }
    }
}

/// A move followed by a lasting change of rate, 3 ppm: the samples after each move, held
/// at the old line's rate, leave it within a few seconds, so the disturbance would never
/// settle on the old line. The minute's refit takes the new rate, the time base is steady
/// again within three minutes of the onset, and the next hour's figures are there.
#[test]
fn a_lasting_change_of_rate_settles_on_a_refitted_line() {
    let mut det = Detector::new();
    let onset = 3_600u64;
    let (mut steady_again, mut opened) = (None, false);
    let mut figures = None;
    for k in 0..(3 * 3600u64) {
        let t = k as f64;
        let moved = if k >= onset {
            50_000.0 + 3_000.0 * (t - onset as f64)
        } else {
            0.0
        };
        let d = 8_400.0 * t + moved + 70.0 * ((k * 7_919) % 11) as f64;
        let at = ((T0 + t) * 1e9) as u64;
        det.push(at, Some(d));
        match det.state() {
            TimeBaseState::Unsteady { .. } => opened = true,
            TimeBaseState::Steady { .. } if opened && steady_again.is_none() => {
                steady_again = Some(k - onset);
            }
            _ => {}
        }
        if let Some(f) = det.take_hour(at) {
            figures = Some(f);
        }
    }
    let back = steady_again.expect("steady again");
    eprintln!("steady again {back} s after the onset");
    assert!(back <= 180, "{back}");
    assert!(
        figures.is_some_and(|f| f.worst_miss_ns.is_some()),
        "{figures:?}"
    );
    let TimeBaseState::Steady { rate_ppm, .. } = det.state() else {
        panic!("{:?}", det.state());
    };
    assert!((rate_ppm - 11.4).abs() < 0.05, "{rate_ppm}");
}
