//! The generator's sine on a spectrum's input: THD+N by sine fit on the job's thread, and
//! when the averaged spectrum the harmonics are read from has turned over since the sine
//! last changed.

use ac2_core::spectrum::{Averaging, SpectrumAnalyzer};
use ac2_core::thdn::{Thdn, ThdnAnalyzer, ThdnConfig, ThdnUnreadable};

use super::alone::Doubts;
use crate::calstore::InputCal;
use crate::jobs::SineTone;

/// A fit every this many frames of the FFT read: one per N/2 samples at the default hop of
/// N/8, which covers the input twice over with half-overlapping blocks while costing a
/// quarter of a fit per frame. Lowered only with a CPU measurement on the slowest host.
const FIT_EVERY: usize = 4;

/// Consecutive fits, all off the frequency played on the same side, before a spectrum's
/// fit is said to keep the sine off its bin. One fit lands beyond 3σ on a given side by
/// chance 0.135 % of the time, and fits half overlap, so only every other one is
/// independent: 8 in a row on one side or the other happen by chance about
/// 2 · 0.00135⁴ ≈ 7·10⁻¹² of the time. At the most fits a spectrum makes (a 1024-point FFT
/// at 192 kHz: 375 a second, 3·10⁷ a day) that is once in about 4,600 days, while a real
/// offset is told within 8 fits (under 6 s with a 65536-point FFT at 48 kHz). Fits are
/// counted, not the buffers pushed between them ([`ac2_core::thdn::Thdn::fits`]).
const OFF_FITS: u32 = 8;

/// The sine a spectrum reads, and its THD+N.
pub(super) struct Sine {
    pub(super) tone: SineTone,
    /// Built when the sine starts, dropped when it stops: a 64-input rig holds no fitter
    /// per input while no sine fires.
    thdn: Box<ThdnAnalyzer>,
    /// Samples pushed since the sine last changed, saturating.
    since: u64,
    /// Samples after a change before the averaged spectrum holds only the new sine: the
    /// round trip, one FFT, and the average's turnover.
    turnover: u64,
    /// The fit was reported off the frequency played: once per sine is enough, control
    /// keeps it until the sine fires anew.
    told_off: bool,
    /// The newest fit judged ([`ac2_core::thdn::Thdn::fits`]).
    judged: u64,
    /// Consecutive fits off the frequency played, all on the side `above` says.
    off_run: u32,
    above: bool,
    /// What the reading leaves out as not the sine's.
    pub(super) doubts: Doubts,
}

impl Sine {
    /// The sine `tone` on the analyzer `fft` reads harmonics from; `None` when the analyzer
    /// cannot carry a fitter (it always can: its configuration was validated). `fresh`:
    /// nothing has been analysed yet, so the average holds nothing from before.
    pub(super) fn new(
        tone: SineTone,
        fft: &SpectrumAnalyzer,
        cal: &InputCal,
        fresh: bool,
    ) -> Option<Self> {
        let c = fft.config();
        let mut thdn = ThdnAnalyzer::new(ThdnConfig {
            fs: c.fs,
            n: c.n,
            hop: c.hop,
            every: FIT_EVERY,
            averaging: c.averaging,
        })
        .ok()?;
        thdn.set_tone(Some(tone.hz), tone.latency);
        let turnover = tone.latency
            + c.n as u64
            + match c.averaging {
                Averaging::Off => 0,
                Averaging::Fifo { frames } => (frames.saturating_sub(1) * c.hop) as u64,
                // Three time constants leave 5 % of the old sine's power in the average:
                // its harmonics read 13 dB below it, not hidden but no longer mixed in.
                Averaging::Exponential { time_constant_s } => (3.0 * time_constant_s * c.fs) as u64,
            };
        let mut sine = Self {
            tone,
            thdn: Box::new(thdn),
            since: if fresh { turnover } else { 0 },
            turnover,
            told_off: false,
            judged: 0,
            off_run: 0,
            above: false,
            doubts: Doubts::new(c.n, c.fs),
        };
        sine.set_cal(cal);
        Some(sine)
    }

    /// The mic curve weighs the residual as the spectrum's bins are weighed; the
    /// sensitivity scales sine and residual alike and drops out of the ratio.
    pub(super) fn set_cal(&mut self, cal: &InputCal) {
        let curve = cal.correction.clone();
        self.thdn
            .set_gain(move |f| 10f64.powf(-curve.as_ref().map_or(0.0, |c| c.db(f)) / 10.0));
    }

    /// The input stopped being continuous: no fit may straddle the break.
    pub(super) fn restart_input(&mut self) {
        self.thdn.restart_input();
        self.doubts.clear();
    }

    /// Each analysed frame's input, for the fitter.
    pub(super) fn frame(&mut self, ring: (&[f64], &[f64])) {
        self.thdn.frame(ring);
    }

    pub(super) fn pushed(&mut self, samples: usize) {
        self.since = self.since.saturating_add(samples as u64);
    }

    /// Samples pushed since the sine last changed.
    pub(super) fn since(&self) -> u64 {
        self.since
    }

    /// The averaged spectrum still holds frames from before the sine changed.
    pub(super) fn harmonics_settling(&self) -> bool {
        self.since < self.turnover
    }

    /// The fitted frequency, once, when [`OFF_FITS`] consecutive steady fits put the sine
    /// on the same side of the frequency played, each further from it than three of its
    /// standard deviations plus an estimate of how far the residual's tones pulled it and
    /// the fit's arithmetic (10⁻¹¹ relative). The input then holds the sine off the bin it
    /// was put on: sampled on another clock than the output's, or carried over an acoustic
    /// path whose length changes (1 ppm is 0.34 mm/s: a draught, a moving mic), which a fit
    /// cannot tell apart. A fit within the allowance, or none, starts the count again.
    pub(super) fn off_played(&mut self) -> Option<f64> {
        if self.told_off {
            return None;
        }
        let Some(Ok(r)) = self.thdn.reading() else {
            self.off_run = 0;
            return None;
        };
        if r.fits == self.judged {
            return None;
        }
        self.judged = r.fits;
        let d = r.f_fit - self.tone.hz;
        let allowed = 3.0 * r.f_fit_sigma + r.f_fit_leak + 1e-11 * self.tone.hz;
        if d.abs() <= allowed {
            self.off_run = 0;
            return None;
        }
        let above = d > 0.0;
        self.off_run = if self.off_run > 0 && self.above == above {
            self.off_run + 1
        } else {
            1
        };
        self.above = above;
        self.told_off = self.off_run >= OFF_FITS;
        self.told_off.then_some(r.f_fit)
    }

    pub(super) fn thd_n(&self) -> Result<Thdn, ThdnUnreadable> {
        self.thdn.reading().unwrap_or(Err(ThdnUnreadable::Settling))
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::TAU;

    use ac2_core::spectrum::{Averaging, SpectrumConfig};
    use ac2_core::window::Window;

    use super::*;

    const FS: f64 = 48_000.0;
    const N: usize = 4096;
    /// The 85th bin of the 4096-point FFT at 48 kHz.
    const PLAYED: f64 = 85.0 * FS / N as f64;

    /// A tiny deterministic Gaussian source (xorshift and Box–Muller).
    struct Noise(u64);

    impl Noise {
        fn uniform(&mut self) -> f64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            ((self.0 >> 11) as f64 + 0.5) / (1u64 << 53) as f64
        }

        fn gauss(&mut self) -> f64 {
            (-2.0 * self.uniform().ln()).sqrt() * (TAU * self.uniform()).cos()
        }
    }

    /// What a fitter of a sine played at `played` reports of `x` through an `n`-point
    /// analyzer: the frames analysed, the fits read, those beyond their allowance one at a
    /// time, and what it reports off the frequency played the first time and every later
    /// time asked.
    fn judged(n: usize, played: f64, x: &[f64]) -> (usize, u64, usize, Option<f64>, Option<f64>) {
        let mut fft = SpectrumAnalyzer::new(SpectrumConfig {
            fs: FS,
            n,
            hop: n / 8,
            window: Window::Hann,
            averaging: Averaging::Off,
            peak_hold: None,
        })
        .expect("spectrum");
        let tone = SineTone {
            hz: played,
            latency: 0,
        };
        let mut s = Sine::new(tone, &fft, &InputCal::none(), true).expect("a fitter");
        let (mut frames, mut beyond, mut seen) = (0, 0, 0);
        let (mut first, mut later) = (None, None);
        for chunk in x.chunks(256) {
            fft.push_with(chunk, |h| {
                frames += 1;
                s.frame(h);
            });
            if let Some(Ok(r)) = s.thdn.reading()
                && r.fits != seen
            {
                seen = r.fits;
                let allowed = 3.0 * r.f_fit_sigma + r.f_fit_leak + 1e-11 * played;
                beyond += usize::from((r.f_fit - played).abs() > allowed);
            }
            match (first, s.off_played()) {
                (None, f) => first = f,
                (Some(_), Some(f)) => later = Some(f),
                (Some(_), None) => {}
            }
        }
        (frames, seen, beyond, first, later)
    }

    fn peak(dbfs: f64) -> f64 {
        2f64.sqrt() * 10f64.powf(dbfs / 20.0)
    }

    /// `seconds` of a −20 dBFS sine at `hz` with white noise at −90 dBFS, 50 Hz hum at
    /// −70 dBFS and a third harmonic at −80 dBFS, judged as played at `PLAYED`.
    fn told(hz: f64, seconds: f64) -> (usize, Option<f64>, Option<f64>) {
        let mut noise = Noise(0x9e37_79b9_7f4a_7c15);
        let x: Vec<f64> = (0..(seconds * FS) as usize)
            .map(|i| {
                let t = i as f64 / FS;
                peak(-20.0) * (TAU * hz * t).sin()
                    + peak(-80.0) * (TAU * 3.0 * hz * t).sin()
                    + peak(-70.0) * (TAU * 50.0 * t + 0.3).sin()
                    + 10f64.powf(-90.0 / 20.0) * noise.gauss()
            })
            .collect();
        let (frames, _, _, first, later) = judged(N, PLAYED, &x);
        (frames, first, later)
    }

    /// A 70 Hz sine on a bin of a long FFT with a 50 Hz hum stronger than its harmonics
    /// (−50 dBFS, not a harmonic, 20 Hz away): held for two minutes, never reported.
    #[test]
    fn hum_beside_a_low_sine_is_no_other_clock() {
        for n in [16_384, 65_536] {
            let played = (70.0 * n as f64 / FS).round() * FS / n as f64;
            let mut noise = Noise(0x2545_f491_4f6c_dd1d);
            let x: Vec<f64> = (0..(120.0 * FS) as usize)
                .map(|i| {
                    let t = i as f64 / FS;
                    peak(-20.0) * (TAU * played * t).sin()
                        + peak(-50.0) * (TAU * 50.0 * t + 1.1).sin()
                        + peak(-80.0) * (TAU * 2.0 * played * t).sin()
                        + 10f64.powf(-90.0 / 20.0) * noise.gauss()
                })
                .collect();
            let (_, fits, beyond, first, later) = judged(n, played, &x);
            assert!(fits > 150, "{n}: {fits} fits read");
            assert_eq!((first, later), (None, None), "{n}: {beyond} fits beyond");
        }
    }

    /// A sine read where it was played is never reported, however long it is held, over
    /// noise, hum and a harmonic; one the input samples 2 ppm off (another clock) is, at
    /// the fitted frequency, and once.
    #[test]
    fn a_sine_read_off_its_bin_is_told_once() {
        let (frames, first, later) = told(PLAYED, 120.0);
        assert!(frames > 10_000, "{frames}");
        assert_eq!((first, later), (None, None));
        let off = PLAYED * (1.0 + 2e-6);
        let (_, first, later) = told(off, 4.0);
        let f = first.expect("2 ppm off its bin");
        assert!((f - off).abs() < 1e-4, "{f}");
        assert_eq!(later, None);
    }
}
