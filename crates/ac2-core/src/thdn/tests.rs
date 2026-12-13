use super::*;
use crate::sine_fit::tests::{FS, N};
use crate::spectrum::{SpectrumAnalyzer, SpectrumConfig};
use ac2_testkit::golden::GoldenSet;

mod leakage;

/// xorshift64*: seeded, so every run draws the same noise.
pub(crate) struct Rng(pub u64);

impl Rng {
    fn uniform(&mut self) -> f64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        ((self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    }

    pub(crate) fn gauss(&mut self) -> f64 {
        let (u1, u2) = (self.uniform(), self.uniform());
        (-2.0 * u1.ln()).sqrt() * (TAU * u2).cos()
    }
}

const HOP: usize = N / 8;
const EVERY: usize = 4;

fn db(r: f64) -> f64 {
    10.0 * r.log10()
}

/// A spectrum analyzer and THD+N analyzer fed together, as the spectrum job feeds them.
struct Rig {
    spectrum: SpectrumAnalyzer,
    thdn: ThdnAnalyzer,
}

impl Rig {
    fn new(averaging: Averaging) -> Self {
        let spectrum = SpectrumAnalyzer::new(SpectrumConfig {
            fs: FS,
            n: N,
            hop: HOP,
            window: Window::Hann,
            averaging,
            peak_hold: None,
        })
        .expect("spectrum");
        let thdn = ThdnAnalyzer::new(ThdnConfig {
            fs: FS,
            n: N,
            hop: HOP,
            every: EVERY,
            averaging,
        })
        .expect("thdn");
        Self { spectrum, thdn }
    }

    fn tone(mut self, f: f64) -> Self {
        self.thdn.set_tone(Some(f), 0);
        self
    }

    fn push(&mut self, x: &[f64]) {
        let thdn = &mut self.thdn;
        self.spectrum.push_with(x, |h| thdn.frame(h));
    }

    fn reading(&self) -> Result<Thdn, ThdnUnreadable> {
        self.thdn.reading().expect("a tone")
    }
}

/// `seconds` of a signal `at(i)` (i the sample index), from sample `from`, pushed in
/// device periods; the sample after the last.
fn feed(rig: &mut Rig, from: usize, seconds: f64, mut at: impl FnMut(usize) -> f64) -> usize {
    let len = (seconds * FS) as usize;
    let x: Vec<f64> = (from..from + len).map(&mut at).collect();
    for chunk in x.chunks(1024) {
        rig.push(chunk);
    }
    from + len
}

/// Sum of tones (rows of frequency, amplitude, phase) at sample `i`.
fn tones(rows: &[f64]) -> impl Fn(usize) -> f64 + '_ {
    move |i| {
        rows.chunks_exact(3)
            .map(|r| {
                let c = r[0] / FS * i as f64;
                r[1] * (TAU * (c - c.round()) + r[2]).cos()
            })
            .sum()
    }
}

/// White noise of variance `sigma²` read in the band, re a sine of amplitude `a`.
fn white_in_band(sigma: f64, a: f64) -> f64 {
    let df = FS / N as f64;
    let (lo, hi) = band(FS);
    let share = ((hi / df).floor() - (lo / df).ceil() + 1.0) * 2.0 / N as f64;
    sigma * sigma * share / (a * a / 2.0)
}

#[test]
fn harmonics_count_in_band_only() {
    let g = GoldenSet::load("thdn_fit").expect("golden set");
    let rows = g.f64("harmonics").expect("rows");
    let mut rig = Rig::new(Averaging::Fifo { frames: 8 }).tone(rows[0]);
    feed(&mut rig, 0, 4.0, tones(&rows));
    let r = rig.reading().expect("read");
    let want = g.scalar("harmonics_thdn_db").expect("thdn");
    assert!(
        (db(r.ratio) - want).abs() < 0.01,
        "{} vs {want}",
        db(r.ratio)
    );
    assert!((r.f_fit - rows[0]).abs() < 1e-6);
}

#[test]
fn deterministic_noise_reads_its_band_power() {
    let g = GoldenSet::load("thdn_fit").expect("golden set");
    let rows = g.f64("noise_tones").expect("rows");
    let mut rig = Rig::new(Averaging::Fifo { frames: 8 }).tone(rows[0]);
    feed(&mut rig, 0, 4.0, tones(&rows));
    let r = rig.reading().expect("read");
    let want = g.scalar("noise_tones_thdn_db").expect("thdn");
    assert!(
        (db(r.ratio) - want).abs() < 0.01,
        "{} vs {want}",
        db(r.ratio)
    );
}

#[test]
fn white_noise_reads_its_band_share() {
    let mut rng = Rng(0xAC2);
    let sigma: f64 = 1e-4;
    let mut rig = Rig::new(Averaging::Fifo { frames: 32 }).tone(1000.0);
    let sine = tones(&[1000.0, 0.5, 0.2]);
    feed(&mut rig, 0, 4.0, |i| sine(i) + sigma * rng.gauss());
    let r = rig.reading().expect("read");
    let want = white_in_band(sigma, 0.5);
    // Several fits of ~27 000 bins each: the band power's own spread is well under 0.05 dB.
    assert!(
        (db(r.ratio) - db(want)).abs() < 0.05,
        "{:.3} vs {:.3}",
        db(r.ratio),
        db(want)
    );
    assert!(r.close_in < 1e-3);
}

#[test]
fn exponential_average_reads_the_same() {
    let mut rng = Rng(0xE4);
    let sigma: f64 = 1e-4;
    let mut rig = Rig::new(Averaging::Exponential {
        time_constant_s: 1.0,
    })
    .tone(997.0);
    let sine = tones(&[997.0, 0.5, 0.2]);
    feed(&mut rig, 0, 5.0, |i| sine(i) + sigma * rng.gauss());
    let r = rig.reading().expect("read");
    let want = white_in_band(sigma, 0.5);
    assert!((db(r.ratio) - db(want)).abs() < 0.1, "{}", db(r.ratio));
}

#[test]
fn settles_after_a_change_then_reads() {
    let mut rig = Rig::new(Averaging::Fifo { frames: 8 }).tone(1000.0);
    let sine = tones(&[1000.0, 0.5, 0.2]);
    let at = feed(&mut rig, 0, 0.5, &sine);
    assert_eq!(rig.reading(), Err(ThdnUnreadable::Settling));
    feed(&mut rig, at, 2.5, &sine);
    assert!(rig.reading().is_ok());
    // A new tone: settling again, whatever was averaged.
    rig.thdn.set_tone(Some(2000.0), 4800);
    assert_eq!(rig.reading(), Err(ThdnUnreadable::Settling));
}

#[test]
fn cold_start_reads_a_sine_off_by_a_crystal() {
    let df = FS / N as f64;
    for off in [0.0, 0.25, 0.5] {
        let nominal = (683.0 + off) * df;
        let f = nominal * (1.0 + 250e-6);
        let mut rig = Rig::new(Averaging::Fifo { frames: 8 }).tone(nominal);
        feed(&mut rig, 0, 3.0, tones(&[f, 0.5, 0.3]));
        let r = rig.reading().expect("read");
        assert!((r.f_fit - f).abs() < 1e-6, "{off}: {}", r.f_fit);
    }
}

#[test]
fn a_sine_beyond_the_crystals_is_not_the_generators() {
    let f = 1000.0 * (1.0 + 400e-6);
    let mut rig = Rig::new(Averaging::Fifo { frames: 8 }).tone(1000.0);
    feed(&mut rig, 0, 3.0, tones(&[f, 0.5, 0.3]));
    match rig.reading() {
        Err(ThdnUnreadable::OffNominal { f_fit }) => assert!((f_fit - 1000.4).abs() < 1e-6),
        other => panic!("{other:?}"),
    }
    // At 20 kHz 400 ppm is 5.5 bins, beyond the 4.1-bin search: no sine there.
    let f = 20_000.0 * (1.0 + 400e-6);
    let mut rig = Rig::new(Averaging::Fifo { frames: 8 }).tone(20_000.0);
    let mut rng = Rng(1);
    feed(&mut rig, 0, 3.0, |i| {
        tones(&[f, 0.5, 0.3])(i) + 1e-7 * rng.gauss()
    });
    assert_eq!(rig.reading(), Err(ThdnUnreadable::NoSine));
}

/// Feeds `after` in short pieces until the reading turns unreadable; that reason.
fn first_unreadable(
    rig: &mut Rig,
    mut from: usize,
    mut after: impl FnMut(usize) -> f64,
) -> Option<ThdnUnreadable> {
    for _ in 0..12 {
        from = feed(rig, from, 0.1, &mut after);
        if let Err(u) = rig.reading() {
            return Some(u);
        }
    }
    None
}

#[test]
fn a_level_step_is_level_moving() {
    let mut rig = Rig::new(Averaging::Fifo { frames: 8 }).tone(1000.0);
    let mut rng = Rng(3);
    let at = feed(&mut rig, 0, 3.0, |i| {
        tones(&[1000.0, 0.5, 0.2])(i) + 1e-6 * rng.gauss()
    });
    assert!(rig.reading().is_ok());
    let louder = 0.5 * 10f64.powf(0.1 / 20.0);
    match first_unreadable(&mut rig, at, |i| {
        tones(&[1000.0, louder, 0.2])(i) + 1e-6 * rng.gauss()
    }) {
        Some(ThdnUnreadable::NotSteady { f_fit, why }) => {
            assert!((f_fit - 1000.0).abs() < 0.1, "{f_fit}");
            assert_eq!(why, Unsteady::LevelMoving);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_frequency_step_is_not_steady() {
    let mut rig = Rig::new(Averaging::Fifo { frames: 8 }).tone(1000.0);
    let mut rng = Rng(9);
    let at = feed(&mut rig, 0, 3.0, |i| {
        tones(&[1000.0, 0.5, 0.2])(i) + 1e-6 * rng.gauss()
    });
    assert!(rig.reading().is_ok());
    match first_unreadable(&mut rig, at, |i| {
        tones(&[1000.1, 0.5, 0.2])(i) + 1e-6 * rng.gauss()
    }) {
        // The fit whose block holds the step sees a level change and a bent chirp as
        // well; whichever it names, it states where it found the sine.
        Some(ThdnUnreadable::NotSteady { f_fit, .. }) => {
            assert!((f_fit - 1000.05).abs() < 0.3, "{f_fit}");
        }
        other => panic!("{other:?}"),
    }
}

/// A 0.1 Hz step between two fits, each of a clean block.
#[test]
fn a_step_between_fits_is_frequency_moving() {
    let fitted = |f: f64| {
        let x = crate::sine_fit::tests::synth(&[f, 0.5, 0.2], N, FS);
        let fit = sine_fit::fit(&x, FS, FitStart { f, rho: 0.0 }).expect("fit");
        let mut r = vec![0.0; N];
        // −110 dBc of residual, as a good converter leaves.
        let residual = (fit.subtract_into(&x, &mut r)).max(fit.power() * 1e-11);
        Fitted { fit, residual }
    };
    let dt = (EVERY * HOP) as f64 / FS;
    assert_eq!(unsteady(&fitted(1000.0), &fitted(1000.0), dt), None);
    assert_eq!(
        unsteady(&fitted(1000.0), &fitted(1000.1), dt),
        Some(Unsteady::FrequencyMoving)
    );
    assert_eq!(
        unsteady(&fitted(1000.0), &fitted(1000.0 * (1.0 + 1e-7)), dt),
        Some(Unsteady::FrequencyMoving)
    );
}

#[test]
fn two_tones_three_bins_apart_are_not_steady() {
    let df = FS / N as f64;
    let rows = [1000.0, 0.5, 0.2, 1000.0 + 3.0 * df, 0.5, 1.1];
    let mut rig = Rig::new(Averaging::Fifo { frames: 8 }).tone(1000.0);
    feed(&mut rig, 0, 4.0, tones(&rows));
    // The beat bends each fit's chirp and moves its level: never a reading.
    match rig.reading() {
        Err(ThdnUnreadable::NotSteady { f_fit, .. }) => {
            assert!((f_fit - 1000.0).abs() < 4.0 * df, "{f_fit}");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn slow_am_lies_beside_the_sine() {
    // 1 Hz AM, sidebands ±1 Hz (inside ±4 bins) at −80 dBc each. At −60 dBc the level
    // itself swings ±0.017 dB, ±0.007 dB averaged over a 0.68 s block: two fits differ by
    // more than the 0.01 dB the level gate allows, and the sine is rightly not steady.
    let m = 2.0 * 10f64.powf(-80.0 / 20.0);
    let mut rig = Rig::new(Averaging::Fifo { frames: 8 }).tone(1000.0);
    let mut rng = Rng(11);
    feed(&mut rig, 0, 4.0, |i| {
        let t = i as f64 / FS;
        0.5 * (1.0 + m * (TAU * t).cos()) * (TAU * 1000.0 * t).cos() + 1e-7 * rng.gauss()
    });
    let r = rig.reading().expect("read");
    assert!(r.close_in > 0.5, "{}", r.close_in);
}

#[test]
fn nine_hertz_has_too_few_cycles_and_twenty_five_khz_is_out_of_band() {
    let mut rig = Rig::new(Averaging::Off).tone(9.0);
    feed(&mut rig, 0, 1.5, tones(&[9.0, 0.5, 0.0]));
    assert_eq!(rig.reading(), Err(ThdnUnreadable::TooFewCycles));
    rig.thdn.set_tone(Some(25_000.0), 0);
    assert_eq!(rig.reading(), Err(ThdnUnreadable::OutOfBand));
}

#[test]
fn a_sweep_is_sweeping() {
    let rho = 20e-6 * 1000.0;
    let mut rig = Rig::new(Averaging::Off).tone(1000.0);
    // A slow linear sweep through 1 kHz: at 20 ppm/s it stays within the search for
    // seconds.
    feed(&mut rig, 0, 3.0, |i| {
        let t = i as f64 / FS - 1.5;
        let c = 1000.0 * t + 0.5 * rho * t * t;
        0.5 * (TAU * (c - c.round())).cos()
    });
    match rig.reading() {
        Err(ThdnUnreadable::NotSteady { f_fit, why }) => {
            assert_eq!(why, Unsteady::Sweeping);
            assert!((f_fit - 1000.0).abs() < 0.1, "{f_fit}");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_drifting_clock_reads() {
    // 1 ppm/s at 1 kHz with white noise at 110 dB SNR: the prediction passes the gate.
    let rho = 1e-3;
    let a: f64 = 0.5;
    let sigma = a / 2f64.sqrt() * 10f64.powf(-110.0 / 20.0);
    let mut rng = Rng(5);
    let mut rig = Rig::new(Averaging::Fifo { frames: 8 }).tone(1000.0);
    feed(&mut rig, 0, 5.0, |i| {
        let t = i as f64 / FS;
        let c = 1000.0 * t + 0.5 * rho * t * t;
        a * (TAU * (c - c.round())).cos() + sigma * rng.gauss()
    });
    let r = rig.reading().expect("read");
    let want = white_in_band(sigma, a);
    assert!(
        (db(r.ratio) - db(want)).abs() < 0.1,
        "{} vs {}",
        db(r.ratio),
        db(want)
    );
}

#[test]
fn wandering_frequency_reads_beside_the_sine() {
    // Random-walk frequency noise on 20 kHz: its phase wander is the whole residual. Each
    // walk is its own draw of the moves between fits the gate must let through.
    for seed in 1..=20 {
        let mut rng = Rng(seed * 7919);
        let mut rig = Rig::new(Averaging::Fifo { frames: 8 }).tone(20_000.0);
        let (mut phase, mut f) = (0.0f64, 20_000.0f64);
        let step = 2e-4 / FS.sqrt();
        feed(&mut rig, 0, 5.0, |_| {
            f += step * rng.gauss();
            phase += f / FS;
            phase -= phase.round();
            0.5 * (TAU * phase).cos()
        });
        let r = rig
            .reading()
            .unwrap_or_else(|e| panic!("seed {seed}: {e:?}"));
        assert!(r.close_in > 0.5, "seed {seed}: {}", r.close_in);
    }
}

#[test]
fn a_mic_curve_weighs_the_residual_and_the_fundamental() {
    let g = GoldenSet::load("thdn_fit").expect("golden set");
    let rows = g.f64("harmonics").expect("rows");
    let mut rig = Rig::new(Averaging::Fifo { frames: 8 }).tone(rows[0]);
    // +6 dB above 10 kHz: H2 (12 kHz) and H3 (18 kHz) gain 6 dB, the fundamental none.
    rig.thdn
        .set_gain(|f| if f > 10_000.0 { 10f64.powf(0.6) } else { 1.0 });
    feed(&mut rig, 0, 4.0, tones(&rows));
    let r = rig.reading().expect("read");
    let want = g.scalar("harmonics_thdn_db").expect("thdn") + 6.0;
    assert!(
        (db(r.ratio) - want).abs() < 0.01,
        "{} vs {want}",
        db(r.ratio)
    );
}

/// An on-bin sine read by the lobe sum and by the fit: one fundamental.
#[test]
fn lobe_sum_and_fit_agree_on_a_bin() {
    let df = FS / N as f64;
    let f = 683.0 * df;
    let mut rig = Rig::new(Averaging::Fifo { frames: 8 }).tone(f);
    feed(&mut rig, 0, 3.0, tones(&[f, 0.5, 0.3]));
    let fit = rig.reading().expect("read").fundamental;
    let lobe =
        crate::harmonics::tone_power(&rig.spectrum.average().expect("spectrum"), Window::Hann, f)
            .expect("lobe");
    assert!(
        (db(fit) - db(lobe)).abs() < 0.001,
        "{} vs {}",
        db(fit),
        db(lobe)
    );
}

/// A 10 kHz sine off its bin whose 2nd harmonic lies on the band's 20 kHz edge, with noise:
/// THD and THD+N count the same share of that harmonic, so THD never reads above THD+N.
#[test]
fn a_harmonic_on_the_band_edge_counts_alike_in_thd_and_thdn() {
    let (f, a) = (10_000.0, 10f64.powf(-3.0 / 20.0));
    let h2 = a * 10f64.powf(-68.0 / 20.0);
    let sigma = a * 10f64.powf(-95.0 / 20.0);
    let mut rig = Rig::new(Averaging::Fifo { frames: 8 }).tone(f);
    let rows = [f, a, 0.3, 2.0 * f, h2, 1.1];
    let sine = tones(&rows);
    let mut rng = Rng(0x1234_5678_9abc_def1);
    feed(&mut rig, 0, 4.0, |i| sine(i) + sigma * rng.gauss());
    let thdn = rig.reading().expect("read").ratio;
    let spectrum = rig.spectrum.average().expect("spectrum");
    let h = crate::harmonics::read_harmonics(&spectrum, Window::Hann, f, 9).expect("harmonics");
    assert!(h.harmonics[0].resolved, "{:?}", h.harmonics[0]);
    assert!(h.thd <= thdn, "THD {} dB, THD+N {} dB", db(h.thd), db(thdn));
    // The harmonic is most of the residual: the two agree but for the noise.
    assert!(
        db(thdn) - db(h.thd) < 0.5,
        "THD {} dB, THD+N {} dB",
        db(h.thd),
        db(thdn)
    );
    // Only part of the harmonic's lobe lies in the band.
    assert!(db(h.thd) < -68.1, "{} dB", db(h.thd));
}
