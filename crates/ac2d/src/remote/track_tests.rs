use super::*;
use crate::remote::stamp_noise::StampNoise;
use ac2_resampler::servo::Mode;

const RATE: u32 = 48_000;

/// Frames of `frames` samples from remote index `next`, each captured at local
/// `origin.1 + (remote − origin.0) / (1 + ppm)`.
pub(in crate::remote) struct Sim {
    pub(in crate::remote) t: RigTrack,
    windows: CrossWindows,
    ppm: f64,
    frames: u32,
    next: u64,
    /// (remote, local) where the rate last changed.
    origin: (u64, f64),
    noise: Option<StampNoise>,
    /// Local index time has reached: the end of the last run, or the start of the newest
    /// frame. A frame overshoots a run's end by up to its length; the next run counts from
    /// the end, not from where that frame ended, or a long frame at a fast remote (shorter
    /// in local time) would fit once more in every run and its time would run ahead of the
    /// count.
    clock: f64,
}

impl Sim {
    /// The step rule judges against the servo's gate alone: the relation's spread pinned
    /// under it, as on a relation whose stamps reach no further than the noise model.
    fn new(ppm: f64, frames: u32) -> Self {
        let mut t = RigTrack::new(RATE, "far (2)".to_owned());
        t.gate_only();
        assert!(t.start(0, 0));
        Self {
            t,
            windows: CrossWindows::new(f64::from(RATE)),
            ppm,
            frames,
            next: 0,
            origin: (0, 0.0),
            noise: None,
            clock: 0.0,
        }
    }

    /// With the stamp noise the servo is configured for.
    pub(in crate::remote) fn noisy(ppm: f64, frames: u32, seed: u64) -> Self {
        let mut s = Self::new(ppm, frames);
        s.noise = Some(StampNoise::new(seed, RATE, frames));
        s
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
        self.clock = self.clock.max(local);
        if let Ok(l) = placed {
            let ns = (l * 1e9 / f64::from(RATE)) as u64;
            self.windows.push(self.next, ns, false);
        }
        let latest = (local + f64::from(self.frames)) as u64;
        self.t
            .frame(self.next, self.frames, placed, None, &self.windows, latest);
        self.next += u64::from(self.frames);
    }

    pub(in crate::remote) fn run(&mut self, secs: f64) {
        let until = self.clock + secs * f64::from(RATE);
        self.clock = until;
        while self.local(self.next) < until {
            let err = self
                .noise
                .as_mut()
                .map_or(0.0, |n| n.next_s() * f64::from(RATE));
            self.frame(Ok(self.local(self.next) + err));
        }
    }

    pub(in crate::remote) fn latest(&self) -> u64 {
        self.local(self.next) as u64
    }

    fn report(&self) -> ServoReport {
        self.t
            .report(self.latest(), &self.windows)
            .servo
            .expect("started")
    }
}

#[test]
fn a_seconds_stamp_is_the_mean_of_its_frames_at_their_mean_index() {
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
            let n = of.len() as f64;
            let index = of.iter().map(|(s, _)| *s as f64).sum::<f64>() / n;
            let mean = of.iter().map(|(_, l)| l).sum::<f64>() / n;
            let (at, local) = sec.stamp();
            assert!((at as f64 - index).abs() <= 0.5, "{frames}: {at} {index}");
            // Moved from the mean index to the whole one at the nominal rate.
            let want = mean + (at as f64 - index);
            assert!((local - want).abs() < 1e-6, "{frames}: {local} {want}");
            assert!(sec.full(RATE));
        }
    }
}

/// Frames at uneven spacing, out of order within the second, on a map exactly linear in the
/// remote index at 1000 ppm and far from index 0: the stamp lies on the map, whatever
/// the frames' spacing.
#[test]
fn a_seconds_stamp_lies_on_a_linear_map_whatever_the_frames_spacing() {
    let from = 1u64 << 40;
    let map = |remote: u64| 1.0e9 + (remote - from) as f64 * (1.0 + 1000e-6);
    let lengths = [64u32, 1024, 300, 7, 4096, 513, 2048, 129];
    let mut starts = Vec::new();
    let mut at = from;
    for k in 0..400 {
        starts.push((at, lengths[k % lengths.len()]));
        at += u64::from(lengths[k % lengths.len()]);
    }
    // Neighbours swapped now and then, as bunched frames arrive.
    for k in (0..starts.len() - 1).step_by(5) {
        starts.swap(k, k + 1);
    }
    let mut open = None;
    let mut closed = Vec::new();
    for &(s, frames) in &starts {
        closed.extend(Second::add(&mut open, RATE, s, frames, map(s)));
    }
    assert!(closed.len() >= 5, "{}", closed.len());
    for sec in &closed {
        let (index, local) = sec.stamp();
        let off = local - map(index);
        assert!(off.abs() < 1e-3, "{index}: {off} samples off the map");
    }
}

/// A broken peer's indices at either end of `u64` within one second: the sum neither wraps
/// nor overflows, and the stamp's index is their mean.
#[test]
fn indices_at_either_end_of_their_range_sum_exactly() {
    let mut open = None;
    let ends = [0, u64::MAX - 1, 0, u64::MAX - 1];
    for (n, start) in ends.into_iter().enumerate() {
        let local = 47_000.0 + n as f64;
        assert!(Second::add(&mut open, RATE, start, 256, local).is_none());
    }
    let s = open.expect("open");
    assert_eq!((s.n, s.stamp().0), (4, u64::MAX / 2));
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
    let mut t = RigTrack::new(RATE, "far (2)".to_owned());
    assert!(!t.start(1, 0), "stale");
    assert!(t.start(0, 0));
    assert!(!t.start(0, 0), "duplicate");
    t.bump();
    assert!(!t.started());
    assert!(!t.start(0, 0), "an old stream's");
    assert!(t.start(1, 0));
    assert_eq!(t.report(0, &CrossWindows::new(f64::from(RATE))).stream, 1);
}

/// The fast tier: 7 ppm stands over 6 sd from acquisition on, so a handful of stamps
/// after it engages, the slow run far from its minute.
#[test]
fn seven_ppm_engages_a_few_stamps_after_acquisition() {
    let mut s = Sim::noisy(7.0, 256, 3);
    let mut acquired = None;
    let mut t = 0;
    while !s.report().engaged {
        assert!(t < 60, "not engaged: {:?}", s.report());
        s.run(1.0);
        t += 1;
        if acquired.is_none() && s.report().status.mode != Mode::Acquiring {
            acquired = Some(t);
        }
    }
    let from = acquired.expect("acquired before engaging");
    // ENGAGE_FAST.stamps one-second stamps, give or take the one a run lands on.
    let run = t - from;
    assert!(
        (ENGAGE_FAST.stamps - 1..=ENGAGE_FAST.stamps + 1).contains(&run),
        "{from} → {t}"
    );
    assert!(s.t.clear_run < ENGAGE_SLOW.stamps);
    let r = s.report();
    let ppm = r.status.rate_ppm.expect("acquired");
    assert!((ppm - 7.0).abs() < 1.0, "{ppm}");
    let mark = s.t.mark().expect("engaged");
    assert!((mark as f64 * 1e-3 - ppm).abs() < 1.0, "{mark} {ppm}");
    // Vouched up to the last stamp.
    assert!(r.unvouched_s < 1.1, "{r:?}");
    assert_eq!(r.reacquired, 0);
}

/// The slow tier: 1 ppm is under the fast tier's floor, so it engages on the minute of
/// stamps once 4 sd has fallen below it, and only then.
#[test]
fn one_ppm_engages_on_the_slow_tier_alone() {
    let mut s = Sim::new(1.0, 1024);
    let mut t = 0;
    while !s.report().engaged {
        assert!(t < 400, "not engaged: {:?}", s.report());
        s.run(1.0);
        t += 1;
        assert_eq!(s.t.fast_run, 0);
    }
    assert!(s.t.clear_run >= ENGAGE_SLOW.stamps);
    let sd = s.report().status.rate_sd_ppm.expect("acquired");
    assert!(ENGAGE_SLOW.sd * sd < 1.0, "{sd}");
    // 4 sd falls below 1 ppm at some 180 s of stamps, the run a minute after.
    assert!((200..300).contains(&t), "{t}");
}

/// Pairs whose clocks agree, with the stamp noise the servo is configured for: of 10 000
/// simulated starts of 300 s, the four with the longest slow-tier runs (35, 23, 21 and 18
/// stamps; none of them had a stamp clear by the fast tier).
#[test]
fn an_agreeing_pair_with_stamp_noise_never_engages() {
    for seed in [2131u64, 1496, 6670, 3516] {
        let mut s = Sim::noisy(0.0, 24_000, seed);
        s.run(300.0);
        let r = s.report();
        assert!(r.status.rate_ppm.is_some(), "{seed}");
        assert!(!r.engaged, "{seed}: {r:?}");
        assert_eq!(s.t.mark(), None);
    }
}

/// The engage rule against its false-engage figures: 200 starts of 300 s at 0 ppm, which
/// neither tier engages, and 200 at ±0.3 ppm (a word-clocked pair's own-line error), which
/// the fast tier never comes near.
#[test]
fn slow_an_agreeing_pair_never_engages_over_two_hundred_starts() {
    let mut top = [0u32; 2];
    for seed in 0..200u64 {
        // A frame of half a second keeps a second's stamp whole and the run short.
        let mut s = Sim::noisy(0.0, 24_000, seed + 1);
        for _ in 0..300 {
            s.run(1.0);
            top = [top[0].max(s.t.clear_run), top[1].max(s.t.fast_run)];
        }
        assert!(!s.report().engaged, "{seed}");
    }
    assert!(
        top[0] < ENGAGE_SLOW.stamps && top[1] < ENGAGE_FAST.stamps,
        "{top:?}"
    );
    let mut fast = 0;
    for seed in 0..200u64 {
        let ppm = if seed % 2 == 0 { 0.3 } else { -0.3 };
        let mut s = Sim::noisy(ppm, 24_000, 20_001 + seed);
        for _ in 0..300 {
            s.run(1.0);
            fast = fast.max(s.t.fast_run);
        }
    }
    assert!(fast < ENGAGE_FAST.stamps, "{fast}");
}

/// Runs of a second step a second of local time whatever the rate, so a count of them is
/// the time: a half-second frame at a fast remote, shorter in local time, does not fit once
/// more in every run.
#[test]
fn runs_of_a_second_keep_local_time_at_either_sign() {
    for ppm in [7.0, -7.0] {
        let mut s = Sim::new(ppm, 24_000);
        for _ in 0..100 {
            s.run(1.0);
        }
        let ran = s.local(s.next) / f64::from(RATE);
        assert!((ran - 100.0).abs() <= 0.5, "{ppm}: {ran} s");
    }
}

#[test]
fn a_rate_step_reacquires_once_back_to_the_tripped_windows_start() {
    let mut s = Sim::new(7.0, 256);
    s.run(100.0);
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
    // Unvouched back to the start of the 40 s window, which began before the step: 40 s
    // and the part of a second the check lands in.
    assert!(
        r.unvouched_s > f64::from(n) && r.unvouched_s < 41.5,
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

#[test]
fn the_mark_holds_its_rate_between_full_resets() {
    let mut s = Sim::noisy(7.0, 256, 5);
    let mut engaged_at = None;
    while engaged_at.is_none() {
        s.run(1.0);
        engaged_at = s.t.mark();
    }
    let held = engaged_at.expect("engaged");
    // The servo's rate moves each second; the mark does not, nor across a phase reset.
    let mut seen = std::collections::BTreeSet::new();
    for n in 0..60 {
        s.run(1.0);
        seen.insert(s.report().status.rate_ppm.map(|p| (p * 1e3).round() as i64));
        if n == 30 {
            s.t.reset_phase(s.latest());
        }
        assert_eq!(s.t.mark(), Some(held), "after {n} s");
    }
    assert!(seen.len() > 1, "the servo's rate moved: {seen:?}");
    // A full re-acquire: the mark takes the new rate once, then holds it.
    s.step(12.6);
    while s.report().reacquired == 0 {
        s.run(1.0);
    }
    let mut marks = std::collections::BTreeSet::new();
    for _ in 0..60 {
        s.run(1.0);
        marks.extend(s.t.mark());
    }
    let new: Vec<_> = marks.iter().filter(|&&m| m != held).collect();
    assert_eq!(new.len(), 1, "{marks:?}");
    // The rate as first acquired: its sd under the servo's 1 ppm.
    assert!((*new[0] as f64 * 1e-3 - 12.6).abs() < 2.0, "{new:?}");
}

#[test]
fn a_track_at_a_rate_no_servo_runs_at_is_refused_and_reported() {
    let rate = ac2_resampler::servo::Servo::MAX_NOMINAL_RATE + 1;
    let mut t = RigTrack::new(rate, "far (2)".to_owned());
    assert_eq!(
        t.report(0, &CrossWindows::new(f64::from(RATE))).refused_s,
        None
    );
    assert!(!t.start(0, 0));
    assert!(!t.started());
    let r = t.report(u64::from(rate) * 61, &CrossWindows::new(f64::from(rate)));
    assert_eq!(r.servo, None);
    assert_eq!(r.refused_s, Some(61.0));
    // A stream of its own: the refusal goes with the old one.
    t.bump();
    assert_eq!(
        t.report(0, &CrossWindows::new(f64::from(RATE))).refused_s,
        None
    );
}

/// Only the cross rate apart: each rig's own line off by 1.2 ppm the other way, 2.4 ppm
/// between the interfaces. Under the fast tier's floor, it engages on the slow tier.
#[test]
fn a_pair_only_the_cross_rate_apart_engages_within_three_minutes() {
    for seed in [1u64, 2, 3] {
        let mut s = Sim::noisy(2.4, 24_000, seed);
        let mut t = 0;
        while !s.report().engaged {
            assert!(t < 180, "{seed}: not engaged: {:?}", s.report());
            s.run(1.0);
            t += 1;
        }
        let ppm = s.report().status.rate_ppm.expect("acquired");
        assert!((ppm - 2.4).abs() < 0.5, "{seed}: {ppm}");
    }
}

/// A pair that agreed, its servo running unengaged, then an interface steps 5.6 ppm: the
/// rate engages it, no re-acquire needed (nothing was engaged to vouch for).
#[test]
fn an_agreeing_pair_that_steps_engages() {
    let mut s = Sim::noisy(0.0, 24_000, 7);
    s.run(120.0);
    assert!(!s.report().engaged);
    s.step(5.6);
    let mut t = 0;
    while !s.report().engaged {
        assert!(t < 400, "not engaged: {:?}", s.report());
        s.run(1.0);
        t += 1;
    }
    let ppm = s.report().status.rate_ppm.expect("acquired");
    assert!((ppm - 5.6).abs() < 1.0, "{t} s: {ppm}");
}

/// A source restart is a new stream: the old one's engagement goes with it, and the new
/// stream acquires and engages again.
#[test]
fn a_new_stream_engages_again() {
    let mut s = Sim::noisy(7.0, 256, 9);
    while !s.report().engaged {
        s.run(1.0);
    }
    s.t.bump();
    assert!(!s.t.started());
    assert!(s.t.start(1, s.latest()));
    assert!(!s.report().engaged);
    let mut t = 0;
    while !s.report().engaged {
        assert!(t < 60, "not engaged: {:?}", s.report());
        s.run(1.0);
        t += 1;
    }
    assert_eq!(s.report().reacquired, 0);
}

/// Past the resampler's ±0.1 %: the servo acquires the rate, clamped, and never engages, so
/// the rig is not tracked (its relation held: Not locked at that rate).
#[test]
fn a_rate_past_the_resamplers_range_never_engages() {
    let mut s = Sim::new(1500.0, 1024);
    for _ in 0..300 {
        s.run(1.0);
        assert!(!s.report().engaged);
    }
    let r = s.report();
    assert_eq!(r.status.mode, Mode::Saturated, "{r:?}");
    let ppm = r.status.rate_ppm.expect("acquired");
    assert!(ppm > 1000.0, "{ppm}");
    assert_eq!(s.t.mark(), None);
}

/// One second's stamp far off (a bunched second, a stamp read late) is one outlier, not a
/// step: only stamps beyond the gate on consecutive seconds are.
#[test]
fn one_stamp_beyond_the_gate_is_no_step() {
    let mut s = Sim::noisy(7.0, 256, 11);
    while !s.report().engaged {
        s.run(1.0);
    }
    s.run(5.0);
    for _ in 0..2 {
        // A whole second placed 0.2 ms late (five times the gate), then clean stamps.
        let until = s.local(s.next) + f64::from(RATE);
        while s.local(s.next) < until {
            s.frame(Ok(s.local(s.next) + 9.6));
        }
        s.run(10.0);
        let r = s.report();
        assert!(!r.stepped && r.reacquired == 0, "{r:?}");
        assert_eq!(r.status.mode, Mode::Tracking);
    }
}

impl Sim {
    /// `secs` seconds, every third one's stamps placed 0.2 ms late (five times the gate):
    /// a stamp beyond the gate now and then, never three of four.
    fn run_with_outliers(&mut self, secs: u32) {
        for n in 0..secs {
            if n % 3 == 0 {
                let until = self.clock + f64::from(RATE);
                self.clock = until;
                while self.local(self.next) < until {
                    self.frame(Ok(self.local(self.next) + 9.6));
                }
            } else {
                self.run(1.0);
            }
        }
    }
}

/// Stamps beyond the gate now and then (a periodic stall, scatter above the configured
/// jitter) defer an engagement and a re-acquire only while they could still become a step:
/// a servo engages through them, and a rate step under them is still re-acquired.
#[test]
fn stamps_beyond_the_gate_now_and_then_never_hold_the_servo() {
    let mut s = Sim::new(7.0, 256);
    s.run_with_outliers(100);
    let r = s.report();
    assert!(r.engaged && !r.stepped, "{r:?}");
    let onset = s.latest();
    s.step(12.6);
    // The rate step's lag places the capture earlier, the outliers later. The step rule
    // counts stamps on one side only, and the lag's own stamps, each pulled towards as it
    // comes, are not three of four beyond the gate on the early side: no step of time. The
    // outliers defer the windows only for the first seconds of their run, so the windows
    // re-acquire the new rate, with no hold.
    let mut at = None;
    for n in 0..30 {
        // Three seconds at a time: the pattern's period.
        s.run_with_outliers(3);
        let r = s.report();
        assert!(!r.stepped, "{r:?}");
        if r.reacquired >= 1 {
            at = Some(3 * n);
            break;
        }
    }
    let at = at.unwrap_or_else(|| panic!("not re-acquired in 90 s: {:?}", s.report()));
    // Re-acquired by the short window, its reach unvouching back over the rate step's onset:
    // the placement that lagged the new rate is not left vouched for.
    assert!(at < 40, "after {at} s");
    let vouched = s.t.vouched.expect("vouched");
    assert!(
        vouched <= onset,
        "vouched to {vouched}, the rate stepped at {onset}"
    );
    s.run_with_outliers(60);
    let rate = s.report().status.rate_ppm.expect("acquired");
    assert!((rate - 12.6).abs() < 0.5, "{rate}");
}

/// A second's frames, `n` of them evenly over it, placed at this rig's second `j` (rate
/// [`RATE`]); the second each closed.
fn second_of(open: &mut Option<Second>, j: u64, n: u32) -> Vec<Second> {
    let frames = RATE / n;
    (0..n)
        .filter_map(|f| {
            let local = (j * u64::from(RATE) + u64::from(f * frames)) as f64;
            Second::add(open, RATE, local as u64 + 1000, frames, local)
        })
        .collect()
}

/// A frame placed in the next second closes the open one; a later one closes it too, the
/// seconds skipped empty; a frame placed in the second before the open one (bunched behind
/// a later one) is dropped, nothing reopened.
#[test]
fn a_frame_in_a_later_second_closes_the_open_one_and_one_behind_is_dropped() {
    let mut open = None;
    assert!(second_of(&mut open, 10, 100).is_empty());
    let closed = second_of(&mut open, 11, 100);
    assert_eq!(closed.len(), 1);
    assert!(closed[0].j == 10 && closed[0].full(RATE), "{closed:?}");
    // Behind: dropped, the open second untouched.
    let n = open.map(|s| s.n);
    assert!(Second::add(&mut open, RATE, 0, RATE / 100, 10.5 * f64::from(RATE)).is_none());
    assert!(open.is_some_and(|s| s.j == 11) && open.map(|s| s.n) == n);
    // Three seconds on: 11 closes, 12 and 13 are never fed, 14 opens.
    let closed = second_of(&mut open, 14, 100);
    assert!(closed.len() == 1 && closed[0].j == 11, "{closed:?}");
    assert!(open.is_some_and(|s| s.j == 14));
}

/// A single stray frame placed far ahead opens its second and closes the real one; the next
/// real frame closes the stray (too few frames to be fed) and the seconds go on: a stray
/// costs at most one stamp and never holds the ones after it.
#[test]
fn a_stray_frame_far_ahead_never_wedges_the_seconds() {
    let mut open = None;
    second_of(&mut open, 10, 100);
    let far = 1_000_000.0 * f64::from(RATE);
    let closed = Second::add(&mut open, RATE, 5000, RATE / 100, far);
    assert!(closed.is_some_and(|s| s.j == 10));
    let closed = second_of(&mut open, 11, 100);
    assert!(
        closed.len() == 1 && closed[0].j == 1_000_000 && !closed[0].full(RATE),
        "{closed:?}"
    );
    let closed = second_of(&mut open, 12, 100);
    assert!(
        closed.len() == 1 && closed[0].j == 11 && closed[0].full(RATE),
        "{closed:?}"
    );
}

impl Sim {
    pub(in crate::remote) fn engage(&mut self) {
        let mut t = 0;
        while !self.report().engaged {
            assert!(t < 120, "not engaged: {:?}", self.report());
            self.run(1.0);
            t += 1;
        }
    }

    /// The rig's inputs re-anchored: the next stream started and engaged.
    fn restart(&mut self) {
        let stream = self.t.report(self.latest(), &self.windows).stream;
        assert!(self.t.start(stream, self.latest()));
        self.engage();
    }

    /// Blocks of this rig, each placed (`fault`: outside the audio held, the ring holding
    /// it) for up to `secs`: when the inputs should re-anchor, s.
    fn place(&mut self, fault: bool, secs: f64) -> Option<f64> {
        let block = 1024.0 / f64::from(RATE);
        let mut t = 0.0;
        while t < secs {
            self.run(block);
            if fault {
                self.t.faulted(true);
            }
            self.t.placed(self.latest());
            t += block;
            if self.t.wants_reanchor(self.latest()) {
                return Some(t);
            }
        }
        None
    }
}

/// Each re-anchor of an incarnation doubles how long the servo must place outside the audio
/// before the next; ten minutes of clean placement refill it, a re-anchor for clocks that
/// agree again keeps the count and a new stream of the rig clears it.
#[test]
fn each_reanchor_doubles_the_next_wait_and_clean_placement_refills_it() {
    let mut s = Sim::noisy(7.0, 256, 9);
    s.engage();
    let mut waits = Vec::new();
    for _ in 0..3 {
        waits.push(s.place(true, 200.0).expect("re-anchors"));
        s.t.bump_reanchored();
        s.restart();
    }
    for (got, want) in waits.iter().zip([20.0, 40.0, 80.0]) {
        assert!((got - want).abs() < 0.1, "{waits:?}");
    }
    assert_eq!(s.t.reanchors(), 3);
    s.t.bump_kept();
    s.restart();
    assert_eq!(s.t.reanchors(), 3, "kept over clocks that agree again");
    // Nine minutes clean is not ten: the count stands.
    assert_eq!(s.place(false, 540.0), None);
    assert_eq!(s.t.reanchors(), 3);
    assert_eq!(s.place(false, 61.0), None);
    assert_eq!(s.t.reanchors(), 0, "ten minutes clean");
    let w = s.place(true, 200.0).expect("re-anchors");
    assert!((w - 20.0).abs() < 0.1, "{w}");
    s.t.bump_reanchored();
    s.t.bump();
    assert_eq!(s.t.reanchors(), 0, "a new stream");
}

/// Stamps placing the capture before this rig's stream must do so for a second of
/// consecutive frames: two strays a second apart with a stall between are no run.
#[test]
fn stamps_before_the_stream_hold_only_after_a_second_of_them_in_a_row() {
    let mut s = Sim::new(7.0, 256);
    s.run(5.0);
    s.frame(Ok(-1.0));
    // A stall of a second, then one more.
    s.clock += f64::from(RATE);
    s.origin = (s.next, s.clock);
    s.frame(Ok(-1.0));
    assert!(!s.t.held(), "two strays a second apart");
    for _ in 0..(RATE / 256 + 2) {
        s.frame(Ok(-1.0));
    }
    assert!(s.t.held(), "a second of them in a row");
    s.run(0.1);
    assert!(!s.t.held(), "a good frame clears it");
}

impl Sim {
    /// `secs` seconds, every frame's capture placed `late` samples later than the clocks say.
    /// With the stamp noise of a [`Sim::noisy`] on top, as [`Sim::run`].
    fn run_late(&mut self, secs: f64, late: f64) {
        let until = self.clock + secs * f64::from(RATE);
        self.clock = until;
        while self.local(self.next) < until {
            let err = self
                .noise
                .as_mut()
                .map_or(0.0, |n| n.next_s() * f64::from(RATE));
            self.frame(Ok(self.local(self.next) + late + err));
        }
    }
}

/// Stamps late (or early) by a steady 200 µs from some second on: the step's line gives
/// each of them as +200 µs (−200) against the line put back, where as judged when each came
/// they read smaller and falling (each against a line the ones before had pulled); the hold's
/// line gives the seconds set aside against the coasting line, +200 µs while still late and
/// back inside the gate once they are not.
#[test]
fn a_steady_offset_reads_as_itself_in_the_step_and_its_hold() {
    for sign in [1.0, -1.0] {
        let mut s = Sim::new(7.0, 256);
        while !s.report().engaged {
            s.run(1.0);
        }
        s.run(5.0);
        let late = sign * 9.6;
        let mut t = 0;
        while !s.report().stepped {
            assert!(t < 10, "no step");
            s.run_late(1.0, late);
            t += 1;
        }
        let st = s.t.step_stamps;
        let us = |i: Option<ac2_resampler::servo::Innovation>| -i.expect("predicted").ahead_s * 1e6;
        assert!(us(st.against[0]).abs() < 5.0, "{st:?}");
        for j in 1..4 {
            assert!(
                (us(st.against[j]) - sign * 200.0).abs() < 5.0,
                "{j}: {st:?}"
            );
            assert!(st.kept[j].expect("kept").beyond, "{j}: {st:?}");
        }
        assert!(
            sign * us(st.kept[3].and_then(|k| k.judged)) < 190.0,
            "as judged, pulled: {st:?}"
        );
        let text = st.text();
        let want = if sign > 0.0 { "+200 µs*" } else { "-200 µs*" };
        assert_eq!(text.matches(want).count(), 3, "{text}");
        println!("{text}");

        // Still late for 4 s of the hold, then on time.
        s.run_late(4.0, late);
        s.run(70.0);
        assert!(!s.report().stepped, "hold over");
        let h = s.t.hold.expect("a hold");
        let (t0, i0) = h.each[0].expect("a second set aside");
        assert!(t0 <= 1, "{h:?}");
        assert!((-i0.ahead_s * 1e6 - sign * 200.0).abs() < 10.0, "{h:?}");
        let back = h.back.expect("back inside");
        assert!((4..=7).contains(&back), "{h:?}");
        let (lo, hi, _, n) = h.rest.expect("more than ten seconds");
        assert!(n > 40 && lo.abs() < 20e-6 && hi.abs() < 20e-6, "{h:?}");
        let text = h.text();
        assert!(
            text.contains(&format!(
                "back inside the gate from {back} s, 0 s beyond it after"
            )),
            "{text}"
        );
        println!("{text}");
    }
}

#[path = "track_step_tests.rs"]
mod step_rule;
