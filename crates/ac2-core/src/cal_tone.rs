//! Whether an input hears a calibration tone well enough to be calibrated on it: an acoustic
//! calibrator's, or the one whose voltage is measured at the input.
//!
//! The calibration reads the input's broadband level, so everything beside the tone is in the
//! reading: with the rest `r` dB under the tone it reads 10·lg(1 + 10^(−r/10)) high, and every
//! level taken with the calibration that much low: 0.41 dB at 10 dB, 0.043 dB at
//! [`TONE_OVER_REST_DB`].

use realfft::RealFftPlanner;

use crate::window::Window;

/// How far a calibrator's tone must stand over everything else in the reading, dB.
pub const TONE_OVER_REST_DB: f64 = 20.0;

/// How far from its nominal frequency a tone still is the calibrator's. IEC 60942 allows the
/// least accurate class ±2 %; a little more keeps one at that limit from being told it plays
/// another tone.
pub const FREQ_TOLERANCE: f64 = 0.03;

/// Harmonics taken as the calibrator's own distortion. What a calibrator distorts lies in
/// the first few; leaving out more would leave out noise with them.
const HARMONICS: usize = 10;

/// Another tone is what the input hears instead of the calibrator's when it stands this far
/// over it, dB, and is more than half of the whole signal.
const OTHER_OVER_TONE_DB: f64 = 10.0;

/// Bins either side of a tone's own that count as it: the window's main lobe (4) and room for
/// a tone that wanders a little within the recording.
const LOBE: usize = 6;

/// What an input heard while it was calibrated ([`judge`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CalTone {
    /// The tone over everything else but its harmonics, dB: −∞ without a tone, +∞ with
    /// nothing else.
    pub over_rest_db: f64,
    /// The frequency (Hz) of the tone heard instead, when there is one.
    pub other: Option<f64>,
}

/// Largest difference between the quarters of a recording that is [`even`], dB. A step that
/// large within it still spreads a tone by less than the noise [`judge`] is asked about.
const EVEN_DB: f64 = 1.0;

/// Whether `x` is at one level throughout, so [`judge`] tells its noise: a tone that went on
/// or changed within it is spread over the spectrum by that and reads as noise.
pub fn even(x: &[f64]) -> bool {
    let quarter = x.len() / 4;
    if quarter == 0 {
        return false;
    }
    let ms = x
        .chunks_exact(quarter)
        .map(|q| q.iter().map(|v| v * v).sum::<f64>());
    let (lo, hi) = ms.fold((f64::INFINITY, 0.0_f64), |(lo, hi), m| {
        (lo.min(m), hi.max(m))
    });
    lo > 0.0 && 10.0 * (hi / lo).log10() <= EVEN_DB
}

/// The tone within [`FREQ_TOLERANCE`] of `nominal` Hz in `x` (samples at `fs`, a second or
/// more: the bins are 1/duration wide), against everything else in it up to fs/2, an offset
/// included. Without `nominal`, whose frequency nobody stated: the strongest tone.
pub fn judge(x: &[f64], fs: f64, nominal: Option<f64>) -> CalTone {
    let p = power_spectrum(x);
    let hz = fs / x.len().max(1) as f64;
    let top = p.len().saturating_sub(1);
    let strongest =
        |lo: usize, hi: usize| (lo..=hi.min(top)).max_by(|&a, &b| p[a].total_cmp(&p[b]));
    let lobe = |k: usize| k.saturating_sub(LOBE)..=(k + LOBE).min(top);
    let power = |k: usize| p[lobe(k)].iter().sum::<f64>();
    let total: f64 = p.iter().sum();

    let (lo, hi) = nominal.map_or((LOBE, top), |f| {
        (
            (f * (1.0 - FREQ_TOLERANCE) / hz).floor().max(1.0) as usize,
            (f * (1.0 + FREQ_TOLERANCE) / hz).ceil() as usize,
        )
    });
    let found = strongest(lo, hi);
    let tone = found.map_or(0.0, power);
    // Above an offset's own lobe.
    let other = strongest(LOBE, top).filter(|&k| {
        found.is_none_or(|f| k.abs_diff(f) > LOBE)
            && power(k) > total / 2.0
            && power(k) > tone * 10f64.powf(OTHER_OVER_TONE_DB / 10.0)
    });

    let mut rest = total - tone;
    if let Some(k) = found {
        let centre = lobe(k).map(|i| i as f64 * p[i]).sum::<f64>() / tone;
        for h in 2..=HARMONICS {
            let at = (centre * h as f64).round();
            if at < top as f64 {
                // Neighbouring lobes of a tone lower than a few lobes overlap: no bin twice.
                let from = (at as usize).saturating_sub(LOBE);
                let from = from.max((centre * (h - 1) as f64).round() as usize + LOBE + 1);
                let to = (at as usize + LOBE).min(top);
                rest -= p.get(from..=to).map_or(0.0, |b| b.iter().sum());
            }
        }
    }
    CalTone {
        over_rest_db: if tone > 0.0 {
            10.0 * (tone / rest.max(0.0)).log10()
        } else {
            f64::NEG_INFINITY
        },
        other: other.map(|k| lobe(k).map(|i| i as f64 * p[i]).sum::<f64>() / power(k) * hz),
    }
}

/// Power per bin of `x` through a Blackman–Harris window, whose sidelobes (−92 dB) keep a tone
/// out of the noise beside it. The sum over the bins is the windowed mean square, up to one
/// factor for all.
fn power_spectrum(x: &[f64]) -> Vec<f64> {
    if x.is_empty() {
        return Vec::new();
    }
    let mut w = Window::BlackmanHarris4.coefficients(x.len());
    w.iter_mut().zip(x).for_each(|(w, x)| *w *= x);
    let fft = RealFftPlanner::<f64>::new().plan_fft_forward(x.len());
    let mut bins = fft.make_output_vec();
    if fft.process(&mut w, &mut bins).is_err() {
        return Vec::new();
    }
    let last = bins.len() - 1;
    let halved = |k: usize| k == 0 || (k == last && x.len().is_multiple_of(2));
    bins.iter()
        .enumerate()
        .map(|(k, c)| c.norm_sqr() * if halved(k) { 0.5 } else { 1.0 })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::TAU;

    const FS: f64 = 48_000.0;

    fn sine(f: f64, level_db: f64, fs: f64) -> impl Iterator<Item = f64> {
        let a = 10f64.powf(level_db / 20.0);
        (0..fs as usize).map(move |i| a * (TAU * f * i as f64 / fs + 0.3).sin())
    }

    fn mix(parts: &[(f64, f64)], fs: f64) -> Vec<f64> {
        let mut x = vec![0.0; fs as usize];
        for &(f, l) in parts {
            x.iter_mut().zip(sine(f, l, fs)).for_each(|(x, s)| *x += s);
        }
        x
    }

    /// Uniform white noise of a full-scale sine's power times 10^(level/10), reproducible.
    fn white(level_db: f64, n: usize) -> Vec<f64> {
        let peak = (3.0 * 0.5 * 10f64.powf(level_db / 10.0)).sqrt();
        let mut s = 0x9e37_79b9_7f4a_7c15_u64;
        (0..n)
            .map(|_| {
                s ^= s << 13;
                s ^= s >> 7;
                s ^= s << 17;
                peak * (2.0 * (s >> 11) as f64 / (1u64 << 53) as f64 - 1.0)
            })
            .collect()
    }

    fn close(got: f64, want: f64, tol: f64, what: &str) {
        assert!((got - want).abs() < tol, "{what}: {got}, not {want}");
    }

    /// White noise at a known level under the tone reads that far under it, at every rate and
    /// at both frequencies calibrators play, on a bin and between two.
    #[test]
    fn noise_reads_its_level_under_the_tone() {
        for fs in [44_100.0, 48_000.0, 96_000.0, 192_000.0] {
            for f in [250.0, 251.19, 1000.0, 1000.5] {
                for under in [3.0, 12.0, 20.0, 40.0] {
                    let mut x = mix(&[(f, -30.0)], fs);
                    let n = white(-30.0 - under, x.len());
                    x.iter_mut().zip(&n).for_each(|(x, n)| *x += n);
                    let t = judge(&x, fs, Some(if f < 500.0 { 250.0 } else { 1000.0 }));
                    close(t.over_rest_db, under, 0.3, &format!("{fs} {f} {under}"));
                    assert_eq!(t.other, None);
                }
            }
        }
    }

    /// Hum is counted, each of its lines with its power.
    #[test]
    fn hum_reads_its_level_under_the_tone() {
        let hum = [(50.0, -35.0), (100.0, -50.0), (150.0, -45.0)];
        let sum: f64 = hum.iter().map(|(_, l)| 10f64.powf(l / 10.0)).sum();
        let mut parts = vec![(1000.0, -20.0)];
        parts.extend(hum);
        let t = judge(&mix(&parts, FS), FS, Some(1000.0));
        close(t.over_rest_db, -20.0 - 10.0 * sum.log10(), 0.05, "hum");
    }

    /// An offset is in the broadband reading, so it counts.
    #[test]
    fn an_offset_counts() {
        let mut x = mix(&[(1000.0, -20.0)], FS);
        let dc = (0.5 * 10f64.powf(-3.5)).sqrt();
        x.iter_mut().for_each(|x| *x += dc);
        close(
            judge(&x, FS, Some(1000.0)).over_rest_db,
            15.0,
            0.05,
            "offset",
        );
    }

    /// The calibrator's own distortion, here 5 %, is no noise; a clean tone has nothing
    /// beside it down to the window's sidelobes.
    #[test]
    fn harmonics_are_the_calibrators() {
        for f in [31.5, 250.0, 1000.0, 1007.3] {
            let parts = [
                (f, -20.0),
                (2.0 * f, -46.0),
                (3.0 * f, -50.0),
                (5.0 * f, -55.0),
            ];
            let t = judge(&mix(&parts, FS), FS, Some(f));
            assert!(t.over_rest_db > 75.0, "{f}: {}", t.over_rest_db);
            assert_eq!(t.other, None);
        }
    }

    /// Within 2 % the tone is the calibrator's; another is named, a harmonic or a sub-harmonic
    /// of the nominal one too, and with noise around it.
    #[test]
    fn another_tone_is_named() {
        for f in [980.0, 1020.0] {
            let t = judge(&mix(&[(f, -20.0)], FS), FS, Some(1000.0));
            assert!(t.over_rest_db > 75.0 && t.other.is_none(), "{f}: {t:?}");
        }
        for (f, nominal) in [
            (1000.0, 250.0),
            (250.0, 1000.0),
            (1050.0, 1000.0),
            (50.0, 1000.0),
        ] {
            let mut x = mix(&[(f, -20.0), (3.0 * f, -50.0)], FS);
            let n = white(-35.0, x.len());
            x.iter_mut().zip(&n).for_each(|(x, n)| *x += n);
            let t = judge(&x, FS, Some(nominal));
            close(t.other.expect("another tone"), f, 0.5, "its frequency");
            assert!(t.over_rest_db < 0.0, "{f} for {nominal}: {t:?}");
        }
    }

    /// With no frequency stated the strongest tone is judged, wherever it lies; noise alone
    /// has none that stands out.
    #[test]
    fn an_unstated_tone_is_the_strongest() {
        for f in [50.0, 400.0, 997.3, 7000.0] {
            let mut x = mix(&[(f, -20.0), (3.0 * f, -50.0)], FS);
            let n = white(-32.0, x.len());
            x.iter_mut().zip(&n).for_each(|(x, n)| *x += n);
            let t = judge(&x, FS, None);
            close(t.over_rest_db, 12.0, 0.3, &format!("{f}"));
            assert_eq!(t.other, None);
        }
        assert!(judge(&white(-30.0, FS as usize), FS, None).over_rest_db < -10.0);
        assert_eq!(judge(&[], FS, None).over_rest_db, f64::NEG_INFINITY);
    }

    /// Without a tone nothing stands out, and no other is claimed; digital silence, a
    /// frequency over half the rate and no audio at all have none either.
    #[test]
    fn no_tone_is_no_tone() {
        let t = judge(&white(-30.0, FS as usize), FS, Some(1000.0));
        assert!(t.over_rest_db < -10.0 && t.other.is_none(), "{t:?}");
        let t = judge(&white(-30.0, FS as usize), FS, Some(40_000.0));
        assert!(t.over_rest_db < -10.0 && t.other.is_none(), "{t:?}");
        for x in [vec![0.0; 48_000], Vec::new()] {
            let t = judge(&x, FS, Some(1000.0));
            assert_eq!((t.over_rest_db, t.other), (f64::NEG_INFINITY, None));
        }
    }

    /// A steady tone is even, noise around it or not; one that went on within the recording is
    /// not. A step just small enough to be let through leaves the tone over the limit.
    #[test]
    fn a_tone_that_just_went_on_is_not_even() {
        let clean = mix(&[(1000.0, -20.0)], FS);
        assert!(even(&clean));
        let mut noisy = clean.clone();
        let n = white(-22.0, noisy.len());
        noisy.iter_mut().zip(&n).for_each(|(x, n)| *x += n);
        assert!(even(&noisy));
        assert!(!even(&[]) && !even(&[0.0; 48_000]));
        for at in [12_000, 24_000, 30_000, 47_000] {
            let step = |db: f64| {
                let mut x = clean.clone();
                x[..at].iter_mut().for_each(|x| *x *= 10f64.powf(db / 20.0));
                x
            };
            assert!(!even(&step(-40.0)), "{at}");
            let small = step(-1.0);
            assert!(judge(&small, FS, Some(1000.0)).over_rest_db > 30.0, "{at}");
        }
    }

    /// The level error the limit lets through, as the module documentation states it.
    #[test]
    fn error_at_the_limit() {
        let high = |r: f64| 10.0 * (1.0 + 10f64.powf(-r / 10.0)).log10();
        close(high(TONE_OVER_REST_DB), 0.0432, 1e-4, "at the limit");
        close(high(10.0), 0.414, 1e-3, "at 10 dB");
    }
}
