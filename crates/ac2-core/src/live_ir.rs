//! The live impulse response of a transfer measurement: its own analysis window, longer than
//! the transfer curve's, and the loss that is left taken out.
//!
//! Reference and measurement are cut by the same Hann window. An arrival `τ` after the
//! inserted delay then has only part of its sound in both windows, and the averaged
//! cross-spectrum holds it scaled by the window's autocorrelation at `τ`, whatever the
//! number of averages: through the transfer curve's 4096 points at 96 kHz an echo 20 ms late
//! reads 14 dB low. A window eight times the shown time before the inserted delay and four
//! times that after it keeps the loss under 3.7 dB everywhere shown, which dividing by the
//! autocorrelation undoes; what is not of the arrival (noise, the sound the windows do not
//! share) is lifted by the same factor, so the window must be long and not only corrected.

use num_complex::Complex64;

use crate::grid::LogGrid;
use crate::ir_view::{IrEngine, UniformTf};
use crate::mtw::estimator::matched_alpha;
use crate::mtw::{
    Averaging, ConfigError, DelayChange, DepthPolicy, Ladder, Mtw, MtwConfig, OverlapModel,
    PushError, PushOutcome, SampleGate, StageSpec,
};
use crate::window::Window;

/// Time shown before the inserted delay, s.
pub const BEFORE_S: f64 = 2048.0 / 48_000.0;
/// Time shown after it, s.
pub const AFTER_S: f64 = 4096.0 / 48_000.0;
/// Shortest analysis window, s: 16384 samples at 48 kHz.
pub const WINDOW_S: f64 = 4.0 * AFTER_S;
/// Blocks start a quarter of the window apart: a Hann window's blocks closer than that
/// share so much sound that they add cost and hardly any averaging.
const HOPS_PER_WINDOW: usize = 4;
/// Fewest blocks averaged. One block takes every sound the two windows do not share for part
/// of the response; four bring that some 70 dB under the direct sound.
pub const MIN_BLOCKS: usize = 4;

/// FFT length and hop at a sample rate: the smallest power of two that spans [`WINDOW_S`],
/// so no rate gets a shorter window, and with it a larger loss, than another.
pub fn framing(sample_rate_hz: f64) -> (usize, usize) {
    let nfft = ((WINDOW_S * sample_rate_hz - 1e-6).ceil().max(16.0) as usize).next_power_of_two();
    (nfft, nfft / HOPS_PER_WINDOW)
}

/// Samples shown before the inserted delay, and from it on.
pub fn shown(sample_rate_hz: f64) -> (usize, usize) {
    let n = |s: f64| (s * sample_rate_hz).round() as usize;
    (n(BEFORE_S), n(AFTER_S))
}

/// The averaging of the response for a transfer curve averaged by `curve` over blocks of
/// `stage`, its full-rate stage: the same time, but at least [`MIN_BLOCKS`] blocks, or the
/// exponential average with as many effective ones.
pub fn averaging(curve: Averaging, stage: &StageSpec, sample_rate_hz: f64) -> Averaging {
    let (nfft, hop) = framing(sample_rate_hz);
    match curve {
        Averaging::Fifo { blocks } => {
            let span = stage.nfft + (blocks.max(1) as usize - 1) * stage.hop;
            let cover = 1 + span.saturating_sub(nfft).div_ceil(hop);
            Averaging::Fifo {
                blocks: u32::try_from(cover.max(MIN_BLOCKS)).unwrap_or(u32::MAX),
            }
        }
        Averaging::Exponential { time_constant_s } => {
            // The overlap model depends on hop ÷ window only, so a short window stands in.
            let short = 16 * HOPS_PER_WINDOW;
            let model = OverlapModel::new(&Window::Hann.coefficients(short), 16);
            let alpha = matched_alpha(&model, model.neff_fifo(MIN_BLOCKS, 1));
            let least = hop as f64 / sample_rate_hz / -(1.0 - alpha).ln();
            Averaging::Exponential {
                time_constant_s: time_constant_s.max(least),
            }
        }
    }
}

/// The share of an arrival's sound that both of two equal Hann windows hold when it comes
/// `u` window lengths after the inserted delay: the window's normalised autocorrelation.
pub fn hann_overlap(u: f64) -> f64 {
    let u = u.abs().min(1.0);
    let turn = std::f64::consts::TAU * u;
    (1.0 - u) * (2.0 + turn.cos()) / 3.0 + turn.sin() / std::f64::consts::TAU
}

/// `1 / `[`hann_overlap`] for `before` samples ahead of the inserted delay and `after` from
/// it on, seen through a window of `nfft` samples.
pub fn overlap_gain(nfft: usize, before: usize, after: usize) -> Vec<f64> {
    (0..before + after)
        .map(|i| 1.0 / hann_overlap((i as f64 - before as f64) / nfft as f64))
        .collect()
}

/// `values` of a whole circle, time zero at its middle, cut to the shown span with the
/// window's loss undone by `gain` ([`overlap_gain`]).
pub fn undo_overlap(values: &[f64], before: usize, gain: &[f64], out: &mut Vec<f64>) {
    let first = values.len() / 2 - before;
    out.clear();
    out.extend(values[first..].iter().zip(gain).map(|(v, g)| v * g));
}

/// One live impulse response.
#[derive(Debug, Clone, Copy)]
pub struct Response<'a> {
    /// Samples; index `before` is time zero, the inserted delay.
    pub linear: &'a [f64],
    /// Hilbert envelope of the same samples.
    pub envelope: &'a [f64],
    /// Samples ahead of time zero.
    pub before: usize,
}

/// The estimator: fed with every block its transfer curve gets.
#[derive(Debug)]
pub struct LiveIr {
    mtw: Mtw,
    engine: IrEngine,
    before: usize,
    gain: Vec<f64>,
    h: Vec<Complex64>,
    linear: Vec<f64>,
    envelope: Vec<f64>,
}

impl LiveIr {
    /// An estimator beside a transfer curve of `curve` averaging, whose full-rate stage is
    /// `stage`.
    pub fn new(
        sample_rate_hz: f64,
        curve: Averaging,
        stage: &StageSpec,
        delay_samples: f64,
    ) -> Result<Self, ConfigError> {
        let (nfft, hop) = framing(sample_rate_hz);
        let mtw = Mtw::new(MtwConfig {
            sample_rate_hz,
            ladder: Ladder::Single { nfft, hop },
            averaging: averaging(curve, stage, sample_rate_hz),
            depth: DepthPolicy::EqualConfidence,
            // No column is read: the response is formed from the stage's own bins.
            grid: LogGrid {
                ppo: 1,
                k_min: 0,
                k_max: 0,
            },
            delay_samples,
        })?;
        let (before, after) = shown(sample_rate_hz);
        Ok(Self {
            mtw,
            engine: IrEngine::default(),
            before,
            gain: overlap_gain(nfft, before, after),
            h: Vec::new(),
            linear: Vec::new(),
            envelope: Vec::new(),
        })
    }

    /// See [`Mtw::push`].
    pub fn push<S: Copy + Into<f64>>(
        &mut self,
        start: u64,
        reference: &[S],
        measurement: &[S],
        gate: SampleGate,
    ) -> Result<PushOutcome, PushError> {
        self.mtw.push(start, reference, measurement, gate)
    }

    /// See [`Mtw::set_delay`].
    pub fn set_delay(&mut self, delay_samples: f64) -> DelayChange {
        self.mtw.set_delay(delay_samples)
    }

    /// See [`Mtw::restart`].
    pub fn restart(&mut self) {
        self.mtw.restart();
    }

    /// See [`Mtw::reset_averages`].
    pub fn reset_averages(&mut self) {
        self.mtw.reset_averages();
    }

    /// See [`Mtw::set_stale_after`].
    pub fn set_stale_after(&mut self, samples: u64) {
        self.mtw.set_stale_after(samples);
    }

    /// The newest input sample from before a pause while the average holds audio from
    /// before one: every sample of the response is formed from the whole average.
    pub fn stale_newest(&self) -> Option<u64> {
        self.mtw.stale_newest()
    }

    /// The response from the averages as they are; `None` before their first block.
    pub fn response(&mut self) -> Option<Response<'_>> {
        if !self.mtw.stage_h1_into(0, &mut self.h) {
            return None;
        }
        let tf = UniformTf {
            h: &self.h,
            sample_rate: self.mtw.config().sample_rate_hz,
            inserted_delay_s: 0.0,
        };
        let circle = self.engine.impulse(tf).ok()?;
        undo_overlap(circle, self.before, &self.gain, &mut self.linear);
        // The envelope is a transform of the whole circle, so it is taken before the cut.
        let circle = self.engine.envelope();
        undo_overlap(circle, self.before, &self.gain, &mut self.envelope);
        Some(Response {
            linear: &self.linear,
            envelope: &self.envelope,
            before: self.before,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mtw::Layout;

    fn full_rate_stage(fs: f64) -> StageSpec {
        Layout::new(fs, Ladder::Standard).expect("layout").stages[0].clone()
    }

    #[test]
    fn the_window_spans_a_third_of_a_second_at_every_rate() {
        assert_eq!(framing(48_000.0), (16_384, 4096));
        assert_eq!(framing(96_000.0), (32_768, 8192));
        assert_eq!(framing(192_000.0), (65_536, 16_384));
        assert_eq!(framing(44_100.0), (16_384, 4096));
        assert_eq!(framing(88_200.0), (32_768, 8192));
        assert_eq!(shown(48_000.0), (2048, 4096));
        assert_eq!(shown(96_000.0), (4096, 8192));
        for fs in [8_000.0, 32_000.0, 44_100.0, 48_000.0, 88_200.0, 176_400.0] {
            let (nfft, _) = framing(fs);
            let (before, after) = shown(fs);
            assert!(nfft as f64 / fs >= WINDOW_S - 1e-9, "{fs}");
            assert!((before as f64 / fs - BEFORE_S).abs() < 1.0 / fs);
            assert!((after as f64 / fs - AFTER_S).abs() < 1.0 / fs);
            let most = overlap_gain(nfft, before, after)
                .into_iter()
                .fold(0.0, f64::max);
            assert!(20.0 * most.log10() < 3.7, "{fs}: {most}");
        }
    }

    #[test]
    fn it_averages_as_long_as_the_curve_and_at_least_four_blocks() {
        let blocks =
            |fs: f64, blocks| match averaging(Averaging::Fifo { blocks }, &full_rate_stage(fs), fs)
            {
                Averaging::Fifo { blocks } => blocks,
                a => panic!("{a:?}"),
            };
        assert_eq!(blocks(48_000.0, 1), 4);
        assert_eq!(blocks(48_000.0, 8), 4);
        // 4096 + 31·2048 = 67584 samples: 16384 + 13·4096 is the first span to cover them.
        assert_eq!(blocks(48_000.0, 32), 14);
        assert_eq!(blocks(96_000.0, 32), 6);
        let tau = |t: f64| match averaging(
            Averaging::Exponential { time_constant_s: t },
            &full_rate_stage(48_000.0),
            48_000.0,
        ) {
            Averaging::Exponential { time_constant_s } => time_constant_s,
            a => panic!("{a:?}"),
        };
        assert!((tau(2.0) - 2.0).abs() < 1e-12);
        let least = tau(0.01);
        // As many effective averages as four blocks have, by the real window's model.
        let (nfft, hop) = framing(48_000.0);
        let model = OverlapModel::new(&Window::Hann.coefficients(nfft), hop);
        let alpha = 1.0 - (-(hop as f64) / 48_000.0 / least).exp();
        let (is, want) = (
            model.neff_exponential(alpha, None, 1),
            model.neff_fifo(MIN_BLOCKS, 1),
        );
        assert!((is / want - 1.0).abs() < 0.01, "{is} {want}");
    }

    #[test]
    fn the_overlap_is_the_windows_autocorrelation() {
        let n = 1024;
        let w = Window::Hann.coefficients(n);
        let e2: f64 = w.iter().map(|v| v * v).sum();
        for r in [0, 1, 100, 256, 512, 1000] {
            let sum: f64 = w.iter().zip(&w[r..]).map(|(a, b)| a * b).sum();
            let is = hann_overlap(r as f64 / n as f64);
            assert!((is - sum / e2).abs() < 1e-6, "{r}: {is} {}", sum / e2);
            assert_eq!(is, hann_overlap(-(r as f64) / n as f64));
        }
        assert!(hann_overlap(1.0).abs() < 1e-12 && hann_overlap(3.0).abs() < 1e-12);
    }

    #[test]
    fn undoing_the_overlap_restores_each_sample() {
        let (nfft, before, after) = (64, 8, 16);
        let full: Vec<f64> = (0..nfft)
            .map(|i| {
                let t = i as f64 - 32.0;
                (t + 100.0) * hann_overlap(t / nfft as f64)
            })
            .collect();
        let mut out = vec![7.0; 3];
        undo_overlap(&full, before, &overlap_gain(nfft, before, after), &mut out);
        assert_eq!(out.len(), before + after);
        for (i, v) in out.iter().enumerate() {
            assert!((v - (92.0 + i as f64)).abs() < 1e-9, "{i}: {v}");
        }
    }

    /// White noise through a direct path and one echo, over the shown span and both signs.
    fn echo_db(fs: f64, later_ms: f64) -> f64 {
        const DELAY: usize = 9600;
        let mut s = 0x2545_f491_4f6c_dd1du64;
        let x: Vec<f64> = (0..(1.5 * fs) as usize)
            .map(|_| {
                s ^= s << 13;
                s ^= s >> 7;
                s ^= s << 17;
                (s >> 11) as f64 / (1u64 << 53) as f64 - 0.5
            })
            .collect();
        let later = (later_ms / 1000.0 * fs).round() as i64;
        let from = |i: usize, d: i64| {
            usize::try_from(i as i64 - d)
                .ok()
                .and_then(|j| x.get(j))
                .copied()
                .unwrap_or(0.0)
        };
        let y: Vec<f64> = (0..x.len())
            .map(|i| from(i, DELAY as i64) + 0.4 * from(i, DELAY as i64 + later))
            .collect();
        let mut ir = LiveIr::new(
            fs,
            Averaging::Fifo { blocks: 8 },
            &full_rate_stage(fs),
            DELAY as f64,
        )
        .expect("an estimator");
        assert!(ir.response().is_none());
        for (b, (x, y)) in x.chunks(1024).zip(y.chunks(1024)).enumerate() {
            ir.push(b as u64 * 1024, x, y, SampleGate::Accept)
                .expect("equal lengths");
        }
        let r = ir.response().expect("a response");
        assert_eq!(r.linear.len(), shown(fs).0 + shown(fs).1);
        let db = |v: &[f64], i: i64| {
            20.0 * (v[(r.before as i64 + i) as usize] / v[r.before])
                .abs()
                .log10()
        };
        let (lin, env) = (db(r.linear, later), db(r.envelope, later));
        assert!((lin - env).abs() < 0.1, "{lin} {env}");
        lin
    }

    #[test]
    fn an_echo_reads_its_level_wherever_it_is_shown() {
        for fs in [44_100.0, 48_000.0, 96_000.0] {
            for ms in [-20.0, 2.0, 10.0, 20.0, 50.0] {
                let off = echo_db(fs, ms) - 20.0 * 0.4f64.log10();
                assert!(off.abs() < 0.3, "{fs} Hz, {ms} ms: {off:+.2} dB");
            }
        }
    }
}
