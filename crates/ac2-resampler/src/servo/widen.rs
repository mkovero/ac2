//! Telling the servo that the clock its media time is read on moved, by a stated size, now.
//!
//! A move of the time base the stamps are read on is a move of the phase the stamps measure,
//! and nothing in the stamps alone tells it from the stamp path's wander or a change of
//! rate. A caller that measured such a move by other means states its size: the phase's
//! variance is widened by its square, and the stamps that follow are judged and weighed
//! against that. Only the phase's own variance grows: the rate, the wander, the cross terms
//! and the handed-out positions stay as they are. The gain from an innovation to the rate,
//! `P_rθ / (P_θθ + …)`, then falls while the gain to the phase rises, so the stamps of the
//! move are taken as phase and do not leak into the rate.

use super::Servo;
use super::filter::{RATE, THETA};

impl Servo {
    /// Widens the phase's variance by `by_s`² (seconds of input at the nominal rate): the
    /// clock the stamps are read on moved by up to that much. Nothing else of the estimate
    /// changes. False, and nothing done, without a line, or for a size that is not finite.
    pub fn widen_phase(&mut self, by_s: f64) -> bool {
        let fs = self.fs;
        match self.track.as_mut() {
            Some(t) if by_s.is_finite() => {
                t.f.p[THETA][THETA] += (by_s * fs).powi(2);
                true
            }
            _ => false,
        }
    }

    /// Widens the rate's variance by `by_ppm`²: the clock the stamps are read on changed its
    /// rate by up to that much. Nothing else of the estimate changes. False, and nothing
    /// done, without a line, or for a size that is not finite.
    pub fn widen_rate(&mut self, by_ppm: f64) -> bool {
        let fs = self.fs;
        match self.track.as_mut() {
            Some(t) if by_ppm.is_finite() => {
                t.f.p[RATE][RATE] += (by_ppm * 1e-6 * fs).powi(2);
                true
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::filter::WANDER;
    use super::super::{MediaTime, ServoConfig};
    use super::*;

    const FS: u32 = 48_000;

    /// A servo on two minutes of clean one-second stamps of a device 3 ppm fast.
    fn tracking() -> (Servo, u64) {
        let mut s = Servo::new(ServoConfig::cross_rig(), FS).expect("config");
        let mut k = 0;
        for _ in 0..120 {
            k += 1;
            s.observe_stamp(index(k, 0.0), media(k));
        }
        (s, k)
    }

    fn media(k: u64) -> MediaTime {
        MediaTime::from_nanos(1_000_000_000 + k * 1_000_000_000)
    }

    /// The device's index at second `k`, `off_s` ahead of its line.
    fn index(k: u64, off_s: f64) -> u64 {
        ((k as f64 + off_s) * f64::from(FS) * (1.0 + 3e-6)).round() as u64
    }

    /// The gains of a stamp (`h = [1, 0, 1, 0]`) to the phase and to the rate.
    fn gains(s: &Servo) -> (f64, f64) {
        let p = s.track.as_ref().expect("a line").f.p;
        let r = (7e-6 * f64::from(FS)).powi(2);
        let var = p[THETA][THETA] + p[WANDER][WANDER] + 2.0 * p[THETA][WANDER] + r;
        (
            (p[THETA][THETA] + p[THETA][WANDER]) / var,
            (p[RATE][THETA] + p[RATE][WANDER]) / var,
        )
    }

    #[test]
    fn widening_the_phase_raises_its_gain_and_lowers_the_rates() {
        let (plain, k) = tracking();
        let mut wide = plain.clone();
        assert!(wide.widen_phase(100e-6));
        let (pp, rp) = gains(&plain);
        let (pw, rw) = gains(&wide);
        assert!(pw > pp && pw > 0.9, "phase gain {pp} → {pw}");
        assert!(rw.abs() < rp.abs() / 10.0, "rate gain {rp} → {rw}");
        // Only the phase's own variance changed.
        let (a, b) = (
            plain.track.as_ref().expect("line").f,
            wide.track.as_ref().expect("line").f,
        );
        assert_eq!(a.x, b.x);
        for i in 0..4 {
            for j in 0..4 {
                if (i, j) != (THETA, THETA) {
                    assert_eq!(a.p[i][j], b.p[i][j], "P[{i}][{j}]");
                }
            }
        }
        // The same stamp 100 µs ahead: the widened servo takes it as phase, and its rate
        // moves less than the plain one's.
        let now = MediaTime::from_nanos(media(k + 1).nanos());
        let rate = |s: &Servo| s.status(now).rate_ppm.expect("rate");
        let (r0p, r0w) = (rate(&plain), rate(&wide));
        let (mut plain, mut wide) = (plain, wide);
        plain.observe_stamp(index(k + 1, 100e-6), media(k + 1));
        wide.observe_stamp(index(k + 1, 100e-6), media(k + 1));
        let (dp, dw) = ((rate(&plain) - r0p).abs(), (rate(&wide) - r0w).abs());
        assert!(dw < dp / 5.0, "rate moved {dp} plain, {dw} widened");
        let left = |s: &Servo| {
            s.innovation_of(index(k + 2, 100e-6), media(k + 2))
                .expect("a line")
                .ahead_s
        };
        assert!(left(&wide).abs() < 10e-6, "{}", left(&wide));
        assert!(left(&plain).abs() > 50e-6, "{}", left(&plain));
    }

    #[test]
    fn widening_the_rate_touches_its_variance_alone() {
        let (plain, _) = tracking();
        let mut wide = plain.clone();
        assert!(wide.widen_rate(0.67));
        let (a, b) = (
            plain.track.as_ref().expect("line").f,
            wide.track.as_ref().expect("line").f,
        );
        assert_eq!(a.x, b.x);
        let add = (0.67e-6 * f64::from(FS)).powi(2);
        assert!((b.p[RATE][RATE] - a.p[RATE][RATE] - add).abs() < 1e-9 * add);
        assert_eq!(a.p[RATE][THETA], b.p[RATE][THETA]);
    }

    #[test]
    fn nothing_to_widen_without_a_line_or_a_size() {
        let mut s = Servo::new(ServoConfig::cross_rig(), FS).expect("config");
        assert!(!s.widen_phase(1e-4) && !s.widen_rate(1.0));
        let (mut s, _) = tracking();
        assert!(!s.widen_phase(f64::NAN) && !s.widen_rate(f64::INFINITY));
    }
}
