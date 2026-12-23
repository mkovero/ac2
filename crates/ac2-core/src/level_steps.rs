//! Level steps: one step of a sine held at one level, read as a spectrum's harmonics reading
//! reads it. The reference and every measured input are each analysed by the spectrum's
//! own analyzer (an averaged periodogram, [`crate::harmonics::read_harmonics`] on it) and
//! the THD+N sine fit ([`crate::thdn::ThdnAnalyzer`]) fed the very frames that analyzer
//! saw, so a step and the harmonics plate agree by construction. The gain is the measured
//! input's fundamental re the reference's.
//!
//! A step's reader starts empty after the level change has reached the inputs, so its
//! average holds the new level only; the caller decides where that is.

use crate::harmonics::{Harmonics, Unreadable, read_harmonics, snap_to_bin};
use crate::spectrum::{Averaging, SpectrumAnalyzer, SpectrumConfig};
use crate::thdn::{Thdn, ThdnAnalyzer, ThdnConfig, ThdnUnreadable};
use crate::window::Window;

/// Shortest FFT of a step's analysis.
pub const MIN_FFT: usize = 4096;
/// Longest FFT of a step's analysis: the spectrum's finest.
pub const MAX_FFT: usize = 65536;
/// The window a step is read through: the spectrum's default.
pub const WINDOW: Window = Window::Hann;
/// A fit of the sine every this many frames, as the spectrum fits it.
const FIT_EVERY: usize = 4;

/// The FFT length a step of `dwell_s` seconds at `fs` is read with: the longest power of
/// two that fits four times into the dwell, within [`MIN_FFT`] … [`MAX_FFT`]. Four lengths
/// give the sine fit, one fit per half length after the first full one, six fits to
/// average and the averaged periodogram as many frames again at the hop of an eighth.
pub fn fft_len(dwell_s: f64, fs: f64) -> usize {
    let quarter = (dwell_s * fs / 4.0).max(1.0) as usize;
    let p = 1usize << (usize::BITS - 1 - quarter.leading_zeros());
    p.clamp(MIN_FFT, MAX_FFT)
}

/// The frequency `f` is played at: on a bin of the `n`-point analysis, so a sine captured
/// on the output's clock has a whole number of cycles in every frame and leaks into no
/// harmonic's bins.
pub fn play_freq(f: f64, fs: f64, n: usize) -> f64 {
    snap_to_bin(f, fs, n)
}

/// What one channel's step read.
#[derive(Debug, Clone, PartialEq)]
pub struct ChannelReading {
    /// The harmonics on the averaged periodogram; `None` before its first frame.
    pub harmonics: Option<Result<Harmonics, Unreadable>>,
    /// THD+N by sine fit.
    pub thd_n: Result<Thdn, ThdnUnreadable>,
    /// Largest sample magnitude read, full scale = 1.
    pub peak: f32,
}

impl ChannelReading {
    /// The fundamental's power (mean square), when the harmonics were read.
    pub fn fundamental(&self) -> Option<f64> {
        match &self.harmonics {
            Some(Ok(h)) if h.fundamental > 0.0 => Some(h.fundamental),
            _ => None,
        }
    }
}

struct Channel {
    fft: SpectrumAnalyzer,
    thdn: ThdnAnalyzer,
    scratch: Vec<f64>,
    peak: f32,
}

impl Channel {
    fn new(fs: f64, n: usize, frames: usize, f0: f64) -> Self {
        let hop = n / 8;
        let averaging = Averaging::Fifo { frames };
        let fft = SpectrumAnalyzer::new(SpectrumConfig {
            fs,
            n,
            hop,
            window: WINDOW,
            averaging,
            peak_hold: None,
        })
        .expect("a power-of-two FFT at a positive rate is a valid analyzer");
        let mut thdn = ThdnAnalyzer::new(ThdnConfig {
            fs,
            n,
            hop,
            every: FIT_EVERY,
            averaging,
        })
        .expect("the analyzer's own configuration is a valid fitter's");
        // The reader starts once the level has reached the input: nothing to wait for.
        thdn.set_tone(Some(f0), 0);
        Self {
            fft,
            thdn,
            scratch: Vec::new(),
            peak: 0.0,
        }
    }

    fn push(&mut self, x: &[f32]) {
        self.scratch.clear();
        self.scratch.extend(x.iter().map(|&v| f64::from(v)));
        self.peak = x.iter().fold(self.peak, |p, v| p.max(v.abs()));
        let thdn = &mut self.thdn;
        self.fft.push_with(&self.scratch, |ring| thdn.frame(ring));
    }

    fn read(&self, f0: f64, max_order: u32) -> ChannelReading {
        ChannelReading {
            harmonics: self
                .fft
                .average()
                .map(|s| read_harmonics(&s, WINDOW, f0, max_order)),
            thd_n: self.thdn.reading().unwrap_or(Err(ThdnUnreadable::Settling)),
            peak: self.peak,
        }
    }
}

/// One step's reader: the reference and the measured inputs from the first sample of the
/// step's dwell to its last.
pub struct StepReader {
    f0: f64,
    max_order: u32,
    reference: Channel,
    inputs: Vec<Channel>,
}

impl std::fmt::Debug for StepReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StepReader")
            .field("f0", &self.f0)
            .field("inputs", &self.inputs.len())
            .finish_non_exhaustive()
    }
}

impl StepReader {
    /// A reader of `inputs` measured inputs beside the reference, for a dwell of
    /// `dwell_samples` read with an `n`-point FFT ([`fft_len`]) at `fs`, of the sine played
    /// at `f0`; harmonics up to `max_order` are summed into THD.
    pub fn new(
        fs: f64,
        n: usize,
        dwell_samples: usize,
        f0: f64,
        max_order: u32,
        inputs: usize,
    ) -> Self {
        // Every frame of the dwell is averaged: the FIFO holds them all.
        let frames = (dwell_samples / (n / 8)).max(1);
        Self {
            f0,
            max_order,
            reference: Channel::new(fs, n, frames, f0),
            inputs: (0..inputs)
                .map(|_| Channel::new(fs, n, frames, f0))
                .collect(),
        }
    }

    /// The next samples of the reference and of each measured input, all of one length.
    pub fn push(&mut self, reference: &[f32], inputs: &[&[f32]]) {
        self.reference.push(reference);
        for (c, x) in self.inputs.iter_mut().zip(inputs) {
            c.push(x);
        }
    }

    /// The reading of the reference and of each measured input.
    pub fn read(&self) -> (ChannelReading, Vec<ChannelReading>) {
        (
            self.reference.read(self.f0, self.max_order),
            self.inputs
                .iter()
                .map(|c| c.read(self.f0, self.max_order))
                .collect(),
        )
    }
}

/// A distortion figure as a power ratio re the fundamental.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Figure {
    /// Read.
    Ratio(f64),
    /// Not told from the noise: at most this ratio.
    AtMost(f64),
    /// Not readable.
    CantTell,
}

/// THD: the resolved harmonics' sum where all of them together stand above their floors as a
/// sweep's THD must ([`Harmonics::thd_clear`]), else the bound their levels and floors set.
pub fn thd(h: &Option<Result<Harmonics, Unreadable>>) -> Figure {
    match h {
        Some(Ok(h)) if h.thd_clear => Figure::Ratio(h.thd),
        Some(Ok(h)) => h.thd_bound.map_or(Figure::CantTell, Figure::AtMost),
        _ => Figure::CantTell,
    }
}

/// THD+N by sine fit. The input's noise is part of the figure, so no noise floor hides it;
/// what a sample resolves is the caller's limit, as for every figure.
pub fn thd_n(t: &Result<Thdn, ThdnUnreadable>) -> Figure {
    match t {
        Ok(t) if t.ratio > 0.0 => Figure::Ratio(t.ratio),
        Ok(t) if t.ratio == 0.0 => Figure::AtMost(0.0),
        _ => Figure::CantTell,
    }
}

/// `measured`'s fundamental re `reference`'s, dB; `None` unless both were read.
pub fn gain_db(reference: &ChannelReading, measured: &ChannelReading) -> Option<f64> {
    Some(10.0 * (measured.fundamental()? / reference.fundamental()?).log10())
}

#[cfg(test)]
mod tests;
