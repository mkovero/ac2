use super::*;

const RATE: u32 = 48_000;

/// Frames of `frames` samples from remote index `next`, each captured at local
/// `origin.1 + (remote − origin.0) / (1 + ppm)`.
struct Sim {
    t: RigTrack,
    short: RateWindow,
    long: RateWindow,
    ppm: f64,
    frames: u32,
    next: u64,
    /// (remote, local) where the rate last changed.
    origin: (u64, f64),
}

impl Sim {
    fn new(ppm: f64, frames: u32) -> Self {
        let mut t = RigTrack::new(RATE);
        assert!(t.start(0, 0));
        Self {
            t,
            short: RateWindow::new(f64::from(RATE), 40.0, 0.05),
            long: RateWindow::new(f64::from(RATE), 60.0, 0.05),
            ppm,
            frames,
            next: 0,
            origin: (0, 0.0),
        }
    }

    fn local(&self, remote: u64) -> f64 {
        self.origin.1 + (remote - self.origin.0) as f64 / (1.0 + self.ppm * 1e-6)
    }

    fn step(&mut self, ppm: f64) {
        self.origin = (self.next, self.local(self.next));
        self.ppm = ppm;
    }

    fn frame(&mut self, placed: Result<f64, Option<RigId>>) {
        let local = self.local(self.next);
        if let Ok(l) = placed {
            let ns = (l * 1e9 / f64::from(RATE)) as u64;
            self.short.push(self.next, ns, false);
            self.long.push(self.next, ns, false);
        }
        let latest = (local + f64::from(self.frames)) as u64;
        self.t.frame(
            self.next,
            self.frames,
            placed,
            [&self.short, &self.long],
            latest,
        );
        self.next += u64::from(self.frames);
    }

    fn run(&mut self, secs: f64) {
        let until = self.local(self.next) + secs * f64::from(RATE);
        while self.local(self.next) < until {
            self.frame(Ok(self.local(self.next)));
        }
    }

    fn latest(&self) -> u64 {
        self.local(self.next) as u64
    }

    fn report(&self) -> ServoReport {
        self.t.report(self.latest()).servo.expect("started")
    }
}

#[test]
fn a_seconds_stamp_is_the_mean_of_its_frames_moved_to_its_newest_index() {
    for frames in [256u32, 1024] {
        let mut open = None;
        let jitter = [30.0, -10.0, 5.0, -25.0];
        let mut closed = Vec::new();
        let mut placed = Vec::new();
        for (n, s) in (0..3 * u64::from(RATE))
            .step_by(frames as usize)
            .enumerate()
        {
            // The capture placed 100 samples later, jittered by a few samples.
            let local = s as f64 + 100.0 + jitter[n % 4];
            placed.push((s, local));
            closed.extend(Second::add(&mut open, RATE, s, frames, local));
        }
        assert_eq!(closed.len(), 2, "{frames}");
        for (j, sec) in closed.iter().enumerate() {
            let of: Vec<_> = placed
                .iter()
                .filter(|(_, l)| (l / f64::from(RATE)).floor() as usize == j)
                .collect();
            let newest = of.iter().map(|(s, _)| *s).max().expect("frames");
            let mean =
                of.iter().map(|(s, l)| l + (newest - s) as f64).sum::<f64>() / of.len() as f64;
            let (at, local) = sec.stamp();
            assert_eq!(at, newest);
            assert!((local - mean).abs() < 1e-6, "{frames}: {local} {mean}");
            assert!(sec.full(RATE));
        }
    }
}

#[test]
fn a_frame_bunched_behind_a_closed_second_is_dropped_and_a_part_second_is_not_full() {
    let mut open = None;
    assert!(Second::add(&mut open, RATE, 0, 256, 47_000.0).is_none());
    let closed = Second::add(&mut open, RATE, 256, 256, 48_100.0).expect("closed");
    assert_eq!(closed.n, 1);
    assert!(!closed.full(RATE));
    // Placed back in the closed second: nothing changes.
    assert!(Second::add(&mut open, RATE, 512, 256, 47_900.0).is_none());
    assert_eq!(open.map(|s| (s.j, s.n)), Some((1, 1)));
}

#[test]
fn a_second_under_nine_tenths_of_frames_is_not_fed() {
    let mut s = Sim::new(7.0, 256);
    // Every fourth frame lost on the link: three quarters of each second.
    let until = s.local(s.next) + 10.0 * f64::from(RATE);
    let mut n = 0;
    while s.local(s.next) < until {
        if n % 4 == 0 {
            s.next += 256;
        } else {
            s.frame(Ok(s.local(s.next)));
        }
        n += 1;
    }
    assert_eq!(s.report().since_stamp_s, None);
    s.run(3.0);
    assert!(s.report().since_stamp_s.is_some());
}

#[test]
fn a_second_cut_by_missing_stamps_is_dropped_and_names_whose() {
    let mut s = Sim::new(7.0, 256);
    s.run(2.5);
    let fed = s.report().since_stamp_s.expect("fed");
    s.frame(Err(Some(RigId(2))));
    let r = s.report();
    assert_eq!(r.stamps_from, Some(RigId(2)));
    assert!(r.since_stamp_s.expect("kept") >= fed);
    s.run(0.2);
    assert_eq!(s.report().stamps_from, None);
    // The cut second is not fed whole: the next stamp is the following second's.
    let before = s.report().since_stamp_s.expect("kept");
    assert!(before > 0.6, "{before}");
    s.run(2.0);
    assert!(s.report().since_stamp_s.expect("fed") < 1.1);
}

#[test]
fn a_stale_or_duplicate_start_is_ignored() {
    let mut t = RigTrack::new(RATE);
    assert!(!t.start(1, 0), "stale");
    assert!(t.start(0, 0));
    assert!(!t.start(0, 0), "duplicate");
    t.bump();
    assert!(!t.started());
    assert!(!t.start(0, 0), "an old stream's");
    assert!(t.start(1, 0));
    assert_eq!(t.report(0).stream, 1);
}

#[test]
fn seven_ppm_engages_once_acquired_and_an_agreeing_pair_never_does() {
    let mut s = Sim::new(7.0, 256);
    s.run(15.0);
    assert!(!s.report().engaged);
    s.run(20.0);
    assert!(s.report().engaged, "{:?}", s.report());
    let r = s.report();
    let ppm = r.status.rate_ppm.expect("acquired");
    assert!((ppm - 7.0).abs() < 0.5, "{ppm}");
    assert_eq!(s.t.mark(), Some((ppm * 1e3).round() as i64));
    // Vouched up to the last stamp.
    assert!(r.unvouched_s < 1.1, "{r:?}");
    assert_eq!(r.reacquired, 0);

    let mut s = Sim::new(0.0, 256);
    s.run(60.0);
    let r = s.report();
    assert!(r.status.rate_ppm.is_some());
    assert!(!r.engaged);
    assert_eq!(s.t.mark(), None);
}

#[test]
fn a_rate_step_reacquires_once_back_to_the_tripped_windows_start() {
    let mut s = Sim::new(7.0, 256);
    s.run(70.0);
    assert!(s.report().engaged);
    s.step(12.6);
    let mut at = None;
    for n in 0..60 {
        s.run(1.0);
        if s.report().reacquired == 1 {
            at = Some((n, s.report()));
            break;
        }
    }
    let (n, r) = at.expect("re-acquired");
    // The 40 s window crosses 3 ppm about 21 s after a 5.6 ppm step (§4.2).
    assert!((15..30).contains(&n), "after {n} s");
    assert_eq!(r.last_reset.0, ResetKind::Full);
    // Unvouched back to the start of the 40 s window, which began before the step.
    assert!(
        r.unvouched_s > f64::from(n) && r.unvouched_s < 41.0,
        "{r:?}"
    );
    assert!(s.report().engaged, "engagement is sticky");
    s.run(120.0);
    let r = s.report();
    assert_eq!(r.reacquired, 1, "{r:?}");
    assert!((r.status.rate_ppm.expect("acquired") - 12.6).abs() < 0.5);
    assert!(r.unvouched_s < 1.1);
}

#[test]
fn a_phase_reset_of_a_servo_not_acquired_since_keeps_the_full_one() {
    let mut s = Sim::new(7.0, 256);
    s.run(5.0);
    s.t.reset_phase(s.latest());
    assert_eq!(s.report().last_reset.0, ResetKind::Full);
    s.run(30.0);
    s.t.reset_phase(s.latest());
    let r = s.report();
    assert_eq!(r.last_reset.0, ResetKind::Phase);
    assert!(r.last_reset.1 < 0.01);
    // The rate is kept: the phase re-acquires from two full seconds.
    s.run(4.0);
    assert!(s.report().status.rate_ppm.is_some());
}
