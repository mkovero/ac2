//! The linearity check: each input's delay and gain at the pilot, and whether that gain is
//! the gain 6 dB below it.

use super::dsp::{Boxcar, carries_carrier, centred_at, median, rise_centroid};
use super::*;

impl Analyser {
    pub(super) fn run_check(&mut self) -> Result<(), DynamicsError> {
        let Some(grid) = self.grid else {
            return Ok(());
        };
        let p = self.p;
        let h = self.h();
        let b0 = grid.e6 + u64::from(self.prog.check_periods) * p;
        let fs = self.fs;
        let sec = |s: f64| (s * fs).round() as u64;
        let r = self.store.reference();
        let n = self.store.inputs.len();
        let (mut delay, mut shift, mut g0) = (vec![None; n], vec![0i64; n], vec![None; n]);
        let mut worst: Option<(f64, usize)> = None;
        for i in 0..n {
            let y = self.store.input(i, 0);
            // An input that does not hold the carrier has no gain to compare: it reads "no
            // signal", and the others are measured.
            if !carries_carrier(y, grid.e6 + sec(0.5), grid.e6 + sec(1.5), fs, &self.mx) {
                continue;
            }
            let level = |from: u64, to: u64| {
                let mut v: Vec<f64> = (from..to)
                    .step_by(p as usize)
                    .map(|u| centred_at(y, u, &self.mx).norm())
                    .collect();
                median(&mut v)
            };
            let yl = level(grid.e6 - sec(1.5), grid.e6 - sec(0.5));
            let yh = level(grid.e6 + sec(0.5), grid.e6 + sec(1.5));
            // Where the input's step is, roughly: its midpoint crossing.
            let th = (yl + yh) / 2.0;
            let from = grid.e6 - p - 1;
            let mut b = Boxcar::new(y, &self.mx, from);
            let mut prev = b.value(y, &self.mx).norm();
            let mut x_y = None;
            for u in from + 1..=grid.e6 + sec(MAX_DELAY_SECONDS) {
                b.advance(y, &self.mx);
                let v = b.value(y, &self.mx).norm();
                if prev < th && v >= th {
                    x_y = Some((u - 1) as f64 + (th - prev) / (v - prev));
                    break;
                }
                prev = v;
            }
            // The delay is the difference of the two steps' mean times (the centroids of
            // their envelopes' rise). A delay shifts the envelope's magnitude whole, so the
            // centroid moves with it exactly; a midpoint crossing would not do: a zero-onset
            // step's envelope is nearly flat at its midpoint, and any small level change
            // there (an even-order distortion's DC stepping with the level) moves the
            // crossing by samples.
            let dl = x_y.map_or(0.0, |x| {
                let i0 = grid.x6.round() as u64;
                rise_centroid(y, x.round() as u64, p, &self.mx) - rise_centroid(r, i0, p, &self.mx)
            });
            let d = dl.round() as i64;
            let ys = self.store.input(i, d);
            let gain = |from: u64, to: u64| {
                let mut rb = Boxcar::new(r, &self.mx, from);
                let mut yb = Boxcar::new(ys, &self.mx, from);
                let mut v = Vec::with_capacity((to - from) as usize);
                for _ in from..to {
                    v.push(
                        20.0 * (yb.value(ys, &self.mx).norm() / rb.value(r, &self.mx).norm())
                            .log10(),
                    );
                    rb.advance(r, &self.mx);
                    yb.advance(ys, &self.mx);
                }
                median(&mut v)
            };
            let low = gain(grid.e6 - sec(1.0), grid.e6 - p - h);
            let high = gain(b0 - sec(1.0), b0 - p - h);
            if !high.is_finite() {
                // Digitally silent before the first burst.
                continue;
            }
            // Infinite where the input passes nothing at all 6 dB below the pilot.
            let diff = high - low;
            if diff.abs() > PILOT_GATE_DB && worst.is_none_or(|w| diff.abs() > w.0.abs()) {
                worst = Some((diff, i));
            }
            delay[i] = Some(dl);
            shift[i] = d;
            g0[i] = Some(high);
        }
        if let Some((diff_db, input)) = worst {
            return Err(DynamicsError::PilotNotBelowThreshold { diff_db, input });
        }
        if g0.iter().all(Option::is_none) {
            // Nothing is measured.
            return Err(DynamicsError::NoCarrier);
        }
        for (res, (&dl, &g)) in self.results.iter_mut().zip(delay.iter().zip(&g0)) {
            res.delay_samples = dl;
            res.g0_db = g;
        }
        let cal = Cal { shift, g0 };
        let keep = self.ctx().pre() + self.ctx().margin() + cal.shift_abs() + p;
        self.cal = Some(cal);
        self.store.trim(b0.saturating_sub(keep));
        Ok(())
    }
}
