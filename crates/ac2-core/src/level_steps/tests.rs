//! Analytic models only: an ideal gain, a static cubic, a noise floor and a hard clipper.

use std::f64::consts::TAU;

use super::*;

const FS: f64 = 48_000.0;
const DWELL: f64 = 1.0;
const ORDER: u32 = 10;

struct Noise(u64);
impl Noise {
    fn uniform(&mut self) -> f64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        ((self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    }
    fn gauss(&mut self) -> f64 {
        let (u1, u2) = (self.uniform(), self.uniform());
        (-2.0 * u1.ln()).sqrt() * (TAU * u2).cos()
    }
}

/// One step at peak amplitude `a`: the reference is the sine, the measured input `dut` of
/// it (plus `noise` of it), read in blocks of 1000 samples as the job feeds them.
fn step(a: f64, dut: impl Fn(f64) -> f64, noise_rms: f64) -> (ChannelReading, ChannelReading) {
    let n = fft_len(DWELL, FS);
    let f0 = play_freq(1000.0, FS, n);
    let len = (DWELL * FS) as usize;
    let mut rng = Noise(0x9e37_79b9_7f4a_7c15);
    let x: Vec<f32> = (0..len)
        .map(|i| (a * (TAU * f0 * i as f64 / FS).sin()) as f32)
        .collect();
    let y: Vec<f32> = x
        .iter()
        .map(|&v| (dut(f64::from(v)) + noise_rms * rng.gauss()) as f32)
        .collect();
    let mut r = StepReader::new(FS, n, len, f0, ORDER, 1);
    for (xs, ys) in x.chunks(1000).zip(y.chunks(1000)) {
        r.push(xs, &[ys]);
    }
    let (reference, mut inputs) = r.read();
    (reference, inputs.remove(0))
}

fn db(r: f64) -> f64 {
    10.0 * r.log10()
}

fn amp(dbfs: f64) -> f64 {
    // dBFS of a sine re a full-scale sine: peak 1 at 0 dBFS.
    10f64.powf(dbfs / 20.0)
}

#[test]
fn the_fft_fits_four_times_into_the_dwell() {
    assert_eq!(fft_len(1.0, 48_000.0), 8192);
    assert_eq!(fft_len(2.0, 48_000.0), 16384);
    assert_eq!(fft_len(0.5, 44_100.0), 4096);
    assert_eq!(fft_len(30.0, 192_000.0), MAX_FFT);
    assert!(crate::harmonics::is_on_bin(
        play_freq(997.0, FS, 8192),
        FS,
        8192
    ));
}

#[test]
fn an_ideal_gain_reads_exact_at_every_level() {
    let g = 10f64.powf(-28.1 / 20.0);
    for level in [-60.0, -40.0, -20.0, -6.0, 0.0] {
        let (r, m) = step(amp(level), |v| g * v, 0.0);
        let gain = gain_db(&r, &m).expect("both read");
        assert!((gain + 28.1).abs() < 0.01, "{level}: {gain}");
        let fundamental = db(r.fundamental().expect("read") * 2.0);
        assert!((fundamental - level).abs() < 0.01, "{level}: {fundamental}");
    }
}

#[test]
fn a_static_cubic_reads_its_third_harmonic_at_each_level() {
    // y = x + c·x³ on x = A·sin: x³ = A³(¾ sin − ¼ sin 3ωt), so H3 = c·A³/4 over a
    // fundamental of A + ¾·c·A³.
    let c = 0.05;
    for level in [-20.0, -10.0, -3.0] {
        let a = amp(level);
        let (_, m) = step(a, |v| v + c * v * v * v, 0.0);
        let h3 = c * a * a * a / 4.0;
        let h1 = a + 0.75 * c * a * a * a;
        let want = 20.0 * (h3 / h1).log10();
        let Figure::Ratio(got) = thd(&m.harmonics) else {
            panic!("{level}: {:?}", thd(&m.harmonics));
        };
        assert!(
            (db(got) - want).abs() < 0.05,
            "{level}: {} vs {want}",
            db(got)
        );
        // The sine fit reads the same residual: THD+N is the THD here.
        let Figure::Ratio(n) = thd_n(&m.thd_n) else {
            panic!("{level}: {:?}", m.thd_n);
        };
        assert!((db(n) - want).abs() < 0.1, "{level}: {} vs {want}", db(n));
    }
}

#[test]
fn over_a_noise_floor_thd_n_follows_the_level_and_thd_is_a_bound() {
    let sigma = 1e-4;
    let mut last: Option<f64> = None;
    for level in [-60.0, -50.0, -40.0] {
        let (_, m) = step(amp(level), |v| v, sigma);
        assert!(
            matches!(thd(&m.harmonics), Figure::AtMost(_)),
            "{level}: {:?}",
            thd(&m.harmonics)
        );
        let Figure::Ratio(n) = thd_n(&m.thd_n) else {
            panic!("{level}: {:?}", m.thd_n);
        };
        // White noise of σ over 20 Hz … 20 kHz of 0 … 24 kHz, re the sine's A²/2.
        let a = amp(level);
        let want = db(sigma * sigma * (20_000.0 - 20.0) / 24_000.0 / (a * a / 2.0));
        assert!((db(n) - want).abs() < 0.5, "{level}: {} vs {want}", db(n));
        if let Some(prev) = last {
            assert!(
                (prev - db(n) - 10.0).abs() < 0.5,
                "{level}: {prev} → {}",
                db(n)
            );
        }
        last = Some(db(n));
    }
}

/// White noise and an H2 that stands some 8 dB above its own floor, alone of nine orders: the
/// sum of all of them is not 6 dB above the sum of their floors, so it is no THD but a bound,
/// as a sweep's THD at such a point is. With the H2 20 dB higher the sum is a level.
#[test]
fn one_barely_resolved_harmonic_makes_no_thd_figure() {
    let sigma = 1e-4;
    let a = amp(-20.0);
    let with_h2 = |peak: f64| step(a, |v| v + 2.0 * peak / (a * a) * v * v, sigma).1;
    let m = with_h2(7.8e-6);
    let h = m.harmonics.clone().expect("averaged").expect("read");
    let resolved: Vec<u32> = h
        .harmonics
        .iter()
        .filter(|h| h.resolved)
        .map(|h| h.order)
        .collect();
    assert_eq!(resolved, [2], "the case under test");
    let Figure::AtMost(bound) = thd(&m.harmonics) else {
        panic!("{:?}", thd(&m.harmonics));
    };
    let power: f64 = h.harmonics.iter().map(|h| h.power).sum::<f64>() / h.fundamental;
    assert!(bound >= power, "{} < {}", db(bound), db(power));

    let clear = with_h2(7.8e-5);
    let Figure::Ratio(got) = thd(&clear.harmonics) else {
        panic!("{:?}", thd(&clear.harmonics));
    };
    let want = 20.0 * (7.8e-5 / a).log10();
    assert!((db(got) - want).abs() < 0.5, "{} vs {want}", db(got));
}

#[test]
fn a_hard_clipper_reaches_full_scale_from_its_level_up() {
    let clip = |v: f64| v.clamp(-0.5, 0.5);
    let (_, below) = step(amp(-7.0), clip, 0.0);
    assert!(below.peak < 0.45, "{}", below.peak);
    let (_, at) = step(amp(0.0), |v| 2.0 * clip(v), 0.0);
    assert!(at.peak >= 0.9989, "{}", at.peak);
    assert!(matches!(thd(&at.harmonics), Figure::Ratio(r) if db(r) > -20.0));
}
