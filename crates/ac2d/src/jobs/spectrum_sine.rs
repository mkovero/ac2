//! The generator's sine on a spectrum's input: THD+N by sine fit on the job's thread, and
//! when the averaged spectrum the harmonics are read from has turned over since the sine
//! last changed.

use ac2_core::spectrum::{Averaging, SpectrumAnalyzer};
use ac2_core::thdn::{Thdn, ThdnAnalyzer, ThdnConfig, ThdnUnreadable};

use crate::calstore::InputCal;
use crate::jobs::SineTone;

/// A fit every this many frames of the FFT read: one per N/2 samples at the default hop of
/// N/8, which covers the input twice over with half-overlapping blocks while costing a
/// quarter of a fit per frame. Lowered only with a CPU measurement on the slowest host.
const FIT_EVERY: usize = 4;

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
    }

    /// Each analysed frame's input, for the fitter.
    pub(super) fn frame(&mut self, ring: (&[f64], &[f64])) {
        self.thdn.frame(ring);
    }

    pub(super) fn pushed(&mut self, samples: usize) {
        self.since = self.since.saturating_add(samples as u64);
    }

    /// The averaged spectrum still holds frames from before the sine changed.
    pub(super) fn harmonics_settling(&self) -> bool {
        self.since < self.turnover
    }

    /// The fitted frequency, once, when a steady fit puts the sine further from the
    /// frequency played than three of its standard deviations plus the fit's arithmetic
    /// (10⁻¹¹ relative): the input samples the sine on another clock than the output's,
    /// so a sine put on a bin of the output's clock is not on one of the input's.
    pub(super) fn off_played(&mut self) -> Option<f64> {
        if self.told_off {
            return None;
        }
        let r = self.thdn.reading()?.ok()?;
        let allowed = 3.0 * r.f_fit_sigma + 1e-11 * self.tone.hz;
        let off = (r.f_fit - self.tone.hz).abs() > allowed;
        self.told_off = off;
        off.then_some(r.f_fit)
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

    /// Two seconds of a sine at `hz` through the analyzer and the fitter of a sine played
    /// at `PLAYED`; what the fitter then reports off the frequency played, each time asked.
    fn told(hz: f64) -> (Option<f64>, Option<f64>) {
        let mut fft = SpectrumAnalyzer::new(SpectrumConfig {
            fs: FS,
            n: N,
            hop: N / 8,
            window: Window::Hann,
            averaging: Averaging::Off,
            peak_hold: None,
        })
        .expect("spectrum");
        let tone = SineTone {
            hz: PLAYED,
            latency: 0,
        };
        let mut s = Sine::new(tone, &fft, &InputCal::none(), true).expect("a fitter");
        let x: Vec<f64> = (0..(2.0 * FS) as usize)
            .map(|i| 0.1 * (TAU * hz / FS * i as f64).sin())
            .collect();
        for chunk in x.chunks(256) {
            fft.push_with(chunk, |h| s.frame(h));
        }
        (s.off_played(), s.off_played())
    }

    /// A sine read where it was played is never reported; one the input samples 20 ppm off
    /// (another clock) is, at the fitted frequency, and once.
    #[test]
    fn a_sine_read_off_its_bin_is_told_once() {
        assert_eq!(told(PLAYED), (None, None));
        let (first, again) = told(PLAYED * (1.0 + 20e-6));
        let f = first.expect("20 ppm off its bin");
        assert!((f - PLAYED * (1.0 + 20e-6)).abs() < 1e-3, "{f}");
        assert_eq!(again, None);
    }
}
