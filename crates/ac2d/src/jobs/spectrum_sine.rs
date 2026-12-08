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

    pub(super) fn thd_n(&self) -> Result<Thdn, ThdnUnreadable> {
        self.thdn.reading().unwrap_or(Err(ThdnUnreadable::Settling))
    }
}
