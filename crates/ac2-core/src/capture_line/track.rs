//! The line after the opening: the crystal-rate estimate, steering, and the figures.

use super::gather::Fit;
use super::{
    Anchor, Bucket, CaptureLine, Entry, LEAVE_SETTLED, Line, LineFigures, LineMode,
    MAX_WINDOW_BUCKETS, RATE_COVER, STEP_SPREADS, robust_spread,
};

impl CaptureLine {
    /// Opens the line on the opening fit, at `pivot`, the first frame of the bucket after
    /// the gathered ones.
    pub(super) fn open_line(&mut self, pivot: u64, fit: Fit) {
        let Some((base_frame, base_ns)) = self.base else {
            return;
        };
        // Through the centroid at the clamped rate (residuals are against nominal from the
        // base), then moved to the pivot.
        let mut line = Line {
            frame: fit.f0,
            ns: base_ns,
            frac: fit.f0.wrapping_sub(base_frame) as f64 * self.nominal_ns + fit.my
                - fit.mx * self.nominal_ns * fit.rate,
            rate: fit.rate,
        };
        line.pivot(pivot, self.nominal_ns);
        self.rate_est = fit.rate;
        self.reading_gap = 0.0;
        self.reading_age = 0.0;
        self.steer_ns = 0.0;
        self.est_ns = 0.0;
        let nominal_ns = self.nominal_ns;
        let secs = move |f: u64| (f.wrapping_sub(fit.f0) as f64 - fit.mx) * nominal_ns * 1e-9;
        // Time is counted from the centroid, where the fit's offset is best known.
        self.elapsed_s = secs(pivot);
        self.quiet_run = 0;
        self.loud_run = 0;
        self.mode = LineMode::Opening;
        self.quiet_steer = 0.0;
        self.episode = 0.0;
        self.glided = 0.0;
        self.ring_len = 0;
        self.ring_head = 0;
        let mut lag = 0.0;
        for b in 0..self.gather.len() {
            let p = self.gather.floor(b);
            lag = fit.residual(p);
            self.push(Entry {
                res: lag as f32,
                steer: 0.0,
                rate: fit.rate as f32,
                t: secs(p.0),
            });
        }
        self.since_step = u32::try_from(self.gather.len()).unwrap_or(u32::MAX);
        self.line = Some(line);
        // The opening anchor, at the centroid: the fit's own evidence (filled in by the
        // refresh), and its slope's cover.
        self.anchor = Anchor {
            steer: 0.0,
            est: 0.0,
            rate: fit.rate,
            t: 0.0,
            base: 0.0,
            rate_cover: RATE_COVER * fit.slope_se / self.nominal_ns,
        };
        self.anchor_pending = true;
        self.refresh(lag, None);
    }

    /// One tracker step on bucket `b` (its floor residual against `line`).
    pub(super) fn track(&mut self, mut line: Line, b: &Bucket, pivot: u64, mean_lateness: f64) {
        // Bounded by the gap limit in `observe`.
        let dt = pivot.wrapping_sub(line.frame) as f64 * self.nominal_ns * 1e-9;
        // A long gap is not many buckets of evidence: rates move by one bucket's worth.
        let dt_step = dt.min(self.bucket_s);
        self.steer_ns += (line.rate - self.rate_est) * dt * 1e9;
        self.est_ns += self.rate_est * dt * 1e9;
        self.elapsed_s += dt;
        line.pivot(pivot, self.nominal_ns);
        let e = b.floor_res;

        self.update_rate(e, dt_step);

        let e_s = e * 1e-9;
        // Linear steer for a small lag; for a large one the fastest rate from which the
        // line can still brake to zero lag at the planning slew, so it never overshoots.
        let steer = (e_s.abs() / self.steer_tau).min((2.0 * self.brake * e_s.abs()).sqrt());
        let target = self.rate_est + steer.copysign(e_s);
        let step = self.slew * dt_step;
        line.rate = (line.rate + (target - line.rate).clamp(-step, step))
            .clamp(-self.max_rate, self.max_rate);
        self.line = Some(line);

        self.push(Entry {
            res: e as f32,
            steer: self.steer_ns,
            rate: self.rate_est as f32,
            t: self.elapsed_s,
        });
        self.refresh(e, Some(mean_lateness));
    }

    /// Moves the crystal-rate estimate on the newest floor residual `e` (against the line
    /// now, with this bucket's steering already counted).
    ///
    /// Floor residuals carried to now with the line's steering taken off drift at exactly
    /// the estimate's rate error, whatever the lag: their slope is the lag's own motion plus
    /// the steering applied. So the rate error is read as the least-squares slope of the
    /// newest carried floors against time, over a span set by physics: floors scattered by
    /// σ, one per bucket b, give a slope over span T scattered by σ·√(12·b) / T^1.5, while
    /// a crystal ramping at the slew limit ρ moves the true rate by ρ·T/2 within it. Their
    /// sum is least at T^2.5 = 3·σ·√(12·b) / ρ: about 7 s for dense wakes (σ ≈ 0.7 µs),
    /// 30 s for ten wakes a second (σ ≈ 23 µs). A latency step tilts such a slope, so a new
    /// floor far off the line through the few before it, further than their scatter and
    /// than a crystal at the slew limit could bend it, is taken as a step: it moves
    /// nothing, and the span starts again from it. A step lost in sparse floors' scatter
    /// tilts the slope by at most its size over the span while it is inside. The estimate
    /// moves toward the slope's reading by a bucket over `rate_tau` of the difference, and
    /// per bucket by no more than a crystal can change in that time, so the line, under the
    /// same limit, follows it exactly and its steering stays a clean record of where it
    /// left the crystal.
    fn update_rate(&mut self, e: f64, dt_step: f64) {
        let k = (self.since_step as usize)
            .min(self.open_n)
            .min(self.ring_len);
        self.since_step = self.since_step.saturating_add(1);
        if k == 0 {
            return;
        }
        let now = self.steer_ns;
        let carried = |en: Entry| f64::from(en.res) - (now - en.steer);
        // The new floor against the line through the k before it, carried on to now: a
        // rate error, even one still growing, continues that line, a latency step does not.
        let kf = k as f64;
        let (mut mt, mut mz) = (0.0, 0.0);
        for i in self.ring_len - k..self.ring_len {
            let en = self.entry(i);
            mt += en.t / kf;
            mz += carried(en) / kf;
        }
        let (mut stt, mut stz) = (0.0, 0.0);
        for i in self.ring_len - k..self.ring_len {
            let en = self.entry(i);
            stt += (en.t - mt) * (en.t - mt);
            stz += (en.t - mt) * (carried(en) - mz);
        }
        let d = self.elapsed_s - mt;
        let (slope, reach) = if k >= 3 && stt > 0.0 {
            (stz / stt, 1.0 + 1.0 / kf + d * d / stt)
        } else {
            (0.0, 1.0 + 1.0 / kf)
        };
        let dev = e - (mz + slope * d);
        let scatter = self.figures.map_or(0.0, |f| f.floor_spread_ns);
        // Beyond the scatter, what a crystal at the slew limit bends off a straight line
        // over the span since the oldest of those floors.
        let oldest = self.entry(self.ring_len - k).t;
        let bend = 0.5 * self.slew * (self.elapsed_s - oldest).powi(2) * 1e9;
        if scatter > 0.0 && dev.abs() > STEP_SPREADS * scatter * reach.sqrt() + bend {
            // The step's own floor starts the next span.
            self.since_step = 1;
            return;
        }
        // The span: floors since the last step, at most the window, at most the span
        // where scatter and a limit ramp weigh equally; at least three points.
        let (best, _) = self.reading_span(scatter);
        let want = (best / self.bucket_s).ceil().max(2.0) as usize;
        let n = (self.since_step as usize - 1).min(self.ring_len).min(want);
        if n < 2 {
            return;
        }
        // Least squares over the n newest entries plus the new floor at now.
        let pts = || {
            (self.ring_len - n..self.ring_len)
                .map(|i| {
                    let en = self.entry(i);
                    (en.t, carried(en), f64::from(en.rate))
                })
                .chain(std::iter::once((self.elapsed_s, e, self.rate_est)))
        };
        let m = (n + 1) as f64;
        let (mt, mzz, mr) = pts().fold((0.0, 0.0, 0.0), |(a, b, c), (t, z, r)| {
            (a + t / m, b + z / m, c + r / m)
        });
        let (stt, stz) = pts().fold((0.0, 0.0), |(a, b), (t, z, _)| {
            (a + (t - mt) * (t - mt), b + (t - mt) * (z - mzz))
        });
        if stt.is_nan() || stt <= 0.0 {
            return;
        }
        // The slope is the true rate against the estimates the window ran at, on average.
        let reading = mr + stz / stt * 1e-9;
        let step = self.slew * dt_step;
        self.rate_est = (self.rate_est
            + (self.rate_gain * (reading - self.rate_est)).clamp(-step, step))
        .clamp(-self.max_rate, self.max_rate);
        self.reading_gap = (reading - self.rate_est).abs();
        self.reading_age = self.elapsed_s - mt;
    }

    /// The span a rate reading rests on for floors scattered by `scatter` ns (see
    /// [`update_rate`](Self::update_rate)), s, and the scatter of that reading, a
    /// fraction.
    fn reading_span(&self, scatter: f64) -> (f64, f64) {
        let noise = scatter * 1e-9 * (12.0 * self.bucket_s).sqrt();
        let span = (3.0 * noise / self.slew).powf(0.4).max(self.bucket_s);
        (span, noise / span.powf(1.5))
    }

    fn push(&mut self, entry: Entry) {
        let at = (self.ring_head + self.ring_len) % MAX_WINDOW_BUCKETS;
        if self.ring_len == self.window_n {
            self.ring_head = (self.ring_head + 1) % MAX_WINDOW_BUCKETS;
        } else {
            self.ring_len += 1;
        }
        self.ring[at] = entry;
    }

    fn entry(&self, i: usize) -> Entry {
        self.ring[(self.ring_head + i) % MAX_WINDOW_BUCKETS]
    }

    /// Recomputes the figures after a bucket closed with residual `lag`.
    fn refresh(&mut self, lag: f64, mean_lateness: Option<f64>) {
        if self.line.is_none() || self.ring_len == 0 {
            return;
        }
        let n = self.ring_len;
        let now = self.steer_ns;
        let mut z = [0.0f64; MAX_WINDOW_BUCKETS];
        let mut scratch = [0.0f64; MAX_WINDOW_BUCKETS];
        for (i, slot) in z[..n].iter_mut().enumerate() {
            let e = self.entry(i);
            *slot = f64::from(e.res) - (now - e.steer);
        }
        let z = &z[..n];
        let (lo, hi) = z
            .iter()
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), &r| {
                (l.min(r), h.max(r))
            });
        let spread = robust_spread(z, &mut scratch);
        let moved = hi - lo;
        let evidence = lo.abs().max(hi.abs()).max(moved);
        let rate_unc = self.rate_uncertainty(z);

        // Quiet: the mean lag of the last opening span is inside the linear region (or,
        // with sparse wakes, inside what that mean resolves), and the line has not steered
        // across the window by more than that and what the rate estimate's scatter makes
        // it steer. Loud, the opposite judged against twice
        // that: a settled line leaves only when loud for several buckets in a row, so a
        // statistic wandering near its bound does not flicker the mode, while a lasting
        // shift of the floor goes far past both.
        let k = self.open_n.min(n);
        let mean_lag = z[n - k..].iter().sum::<f64>() / k as f64;
        let region = self.linear_ns.max(RATE_COVER * spread / (k as f64).sqrt());
        // The steering also answers the rate estimate's own scatter: a reading scattered by
        // σ and renewed every span T wanders the line by about σ · √(W · T) over a window
        // W, which steering takes back; RATE_COVER of that is allowed beside the region.
        let (span, scatter) = self.reading_span(spread);
        let window = (self.elapsed_s - self.entry(0).t).max(0.0);
        let steer_region = region + RATE_COVER * scatter * (window * span).sqrt() * 1e9;
        let net_steer = now - self.entry(0).steer;
        let quiet = mean_lag.abs() <= region && net_steer.abs() <= steer_region;
        let loud = mean_lag.abs() > 2.0 * region || net_steer.abs() > 2.0 * steer_region;

        // The accepted glide sums what the line steered away from its last quiet position
        // while gliding.
        if quiet {
            if self.mode == LineMode::Gliding {
                self.glided += self.episode;
            }
            self.episode = 0.0;
            self.quiet_steer = now;
            self.quiet_run = self.quiet_run.saturating_add(1);
        } else {
            self.episode = self.episode.max((now - self.quiet_steer).abs());
            self.quiet_run = 0;
        }
        self.loud_run = if loud {
            self.loud_run.saturating_add(1)
        } else {
            0
        };
        self.mode = match self.mode {
            LineMode::Opening | LineMode::Gliding if self.quiet_run >= self.open_n as u32 => {
                LineMode::Settled
            }
            LineMode::Settled if self.loud_run >= LEAVE_SETTLED => LineMode::Gliding,
            m => m,
        };
        if self.anchor_pending {
            // The opening line's offset and slope errors add up away from the centroid.
            self.anchor.base = evidence;
            self.anchor_pending = false;
        }
        if self.mode == LineMode::Settled && quiet && n == self.window_n {
            self.anchor = Anchor {
                steer: now,
                est: self.est_ns,
                rate: self.rate_est,
                t: self.elapsed_s,
                base: evidence,
                rate_cover: rate_unc,
            };
        }
        let a = self.anchor;
        // Where the line has moved since the anchor, against where it would be had it kept
        // the anchor's rate: its steering and its estimate's change alike.
        let since = self.elapsed_s - a.t;
        let moved_off = (now - a.steer) + (self.est_ns - a.est) - a.rate * since * 1e9;
        let glide = a.base + moved_off.abs() + a.rate_cover * since * 1e9;
        self.figures = Some(LineFigures {
            mode: self.mode,
            rate_ppm: self.rate_est * 1e6,
            rate_uncertainty_ppm: rate_unc * 1e6,
            lag_ns: lag,
            floor_spread_ns: spread,
            floor_moved_ns: moved,
            mean_lateness_ns: mean_lateness,
            uncertainty_ns: evidence.max(glide),
            accepted_glide_ns: self.glided
                + if self.mode == LineMode::Gliding {
                    self.episode
                } else {
                    0.0
                },
            dropped: self.dropped,
        });
    }

    /// How far the crystal-rate estimate may be off, a fraction, from the carried floor
    /// residuals `z` of the window: had the estimate been off by δ across the window, they
    /// would climb at δ. Their least-squares slope, plus [`RATE_COVER`] standard errors of
    /// it from their own scatter about it, plus the estimate's distance from its mean over
    /// the window (the slope speaks for that mean, not for the newest estimate). With
    /// fewer than three floors the slope is unresolved: the opening's cover stands.
    fn rate_uncertainty(&self, z: &[f64]) -> f64 {
        let n = z.len();
        if n < 3 {
            return self.anchor.rate_cover;
        }
        let nf = n as f64;
        let (mut mt, mut mz, mut mr) = (0.0, 0.0, 0.0);
        for (i, &zi) in z.iter().enumerate() {
            let e = self.entry(i);
            mt += e.t / nf;
            mz += zi / nf;
            mr += f64::from(e.rate) / nf;
        }
        let (mut stt, mut stz) = (0.0, 0.0);
        for (i, &zi) in z.iter().enumerate() {
            let dt = self.entry(i).t - mt;
            stt += dt * dt;
            stz += dt * (zi - mz);
        }
        if stt.is_nan() || stt <= 0.0 {
            return self.anchor.rate_cover;
        }
        let slope = stz / stt;
        let ss = z.iter().enumerate().fold(0.0, |a, (i, &zi)| {
            let r = zi - mz - (self.entry(i).t - mt) * slope;
            a + r * r
        });
        let se = (ss / (nf - 2.0) / stt).sqrt();
        (slope.abs() + RATE_COVER * se) * 1e-9 + (self.rate_est - mr).abs() + self.reading_gap
    }
}
