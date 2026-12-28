//! Programmes read through modelled converters and analogue loops.

use super::*;

/// A converter pair's linear-phase low-pass at 0.45 of the sample rate (a Hann-windowed sinc
/// 64 samples long), `late` samples later than its centre: like a real one it rings before a
/// step as well as after it, so a burst is in the capture some samples before its first one.
#[derive(Debug, Clone)]
pub(super) struct Converter {
    taps: Vec<f64>,
    line: VecDeque<f64>,
}

impl Converter {
    pub(super) fn new(late: f64) -> Self {
        let pi = std::f64::consts::PI;
        let taps: Vec<f64> = (0..=64)
            .map(|n| {
                let t = f64::from(n) - 32.0 - late;
                let sinc = if t.abs() < 1e-12 {
                    0.9
                } else {
                    (pi * 0.9 * t).sin() / (pi * t)
                };
                sinc * (0.5 + 0.5 * (pi * t / 33.0).cos())
            })
            .collect();
        Self {
            line: vec![0.0; taps.len()].into(),
            taps,
        }
    }

    pub(super) fn next(&mut self, x: f32) -> f32 {
        self.line.pop_back();
        self.line.push_front(f64::from(x));
        let y: f64 = self.taps.iter().zip(&self.line).map(|(a, b)| a * b).sum();
        y as f32
    }
}

/// A modelled analogue loop for the reference: an AC-coupling first-order high-pass, a
/// converter's pure delay and a second-order Butterworth low-pass (bilinear transforms).
#[derive(Debug, Clone)]
struct RefPath {
    hp: (f64, f64, f64),
    hp_state: (f64, f64),
    line: VecDeque<f64>,
    lp: [f64; 5],
    lp_state: [f64; 4],
}

impl RefPath {
    fn new(fs: f64, high_pass_hz: f64, delay: usize, low_pass_hz: f64) -> Self {
        let k = (std::f64::consts::PI * high_pass_hz / fs).tan();
        let hp = (1.0 / (1.0 + k), -1.0 / (1.0 + k), (1.0 - k) / (1.0 + k));
        let w = (std::f64::consts::PI * low_pass_hz / fs).tan();
        let q = std::f64::consts::FRAC_1_SQRT_2;
        let n = 1.0 / (1.0 + w / q + w * w);
        let b0 = w * w * n;
        let lp = [
            b0,
            2.0 * b0,
            b0,
            2.0 * (w * w - 1.0) * n,
            (1.0 - w / q + w * w) * n,
        ];
        Self {
            hp,
            hp_state: (0.0, 0.0),
            line: std::iter::repeat_n(0.0, delay).collect(),
            lp,
            lp_state: [0.0; 4],
        }
    }

    fn process(&mut self, x: &[f32]) -> Vec<f32> {
        x.iter()
            .map(|&v| {
                let v = f64::from(v);
                let (b0, b1, a1) = self.hp;
                let (x1, y1) = self.hp_state;
                let h = b0 * v + b1 * x1 + a1 * y1;
                self.hp_state = (v, h);
                self.line.push_back(h);
                let d = self.line.pop_front().unwrap_or(0.0);
                let [b0, b1, b2, a1, a2] = self.lp;
                let [x1, x2, y1, y2] = self.lp_state;
                let y = b0 * d + b1 * x1 + b2 * x2 - a1 * y1 - a2 * y2;
                self.lp_state = [d, x1, y, y1];
                y as f32
            })
            .collect()
    }
}

/// A zero-onset 100 Hz programme read through a modelled analogue reference loop at 96 kHz
/// (5 Hz AC-coupling high-pass, 5 samples of converter delay, 40 kHz low-pass) finds every
/// edge on the programme, as do 1 kHz and 8 kHz; a burst one period longer than the
/// programme's is still refused.
#[test]
fn edges_through_an_ac_coupled_reference_loop() {
    let fs = 96_000.0;
    let field = |carrier: f64, onset, durations: &[f64]| {
        let mut cfg = config(carrier, onset, &[-11.0, -8.0, -4.0, -1.0], durations, 2.0);
        cfg.pilot_dbfs = -39.0;
        programme(&cfg, fs)
    };
    let path = || {
        let mut p = RefPath::new(fs, 5.0, 5, 40_000.0);
        move |x: &[f32]| p.process(x)
    };
    for (carrier, onset) in [
        (100.0, Onset::Zero),
        (100.0, Onset::Peak),
        (1000.0, Onset::Zero),
        (1000.0, Onset::Peak),
        (8000.0, Onset::Zero),
        (8000.0, Onset::Peak),
    ] {
        let prog = field(carrier, onset, &[0.03, 0.3]);
        let lim = Limiter::new(&prog, THRESHOLD, 0.010, 0.040).delay(3);
        let run = run_path(&prog, &prog, &mut [lim], 256, 777, Some(&mut path()));
        assert!(
            run.result.is_ok(),
            "{carrier} Hz {onset:?}: {:?}",
            run.result
        );
    }
    // One period longer than the programme says, and one period shorter.
    for (played, analysed, want) in [
        (0.04, 0.03, "step 1's burst did not end after 3 periods"),
        (0.03, 0.04, "step 1's end is -959.9"),
    ] {
        let played = field(100.0, Onset::Zero, &[played, 0.3]);
        let analysed = field(100.0, Onset::Zero, &[analysed, 0.3]);
        let lim = Limiter::new(&played, THRESHOLD, 0.010, 0.040).delay(3);
        let run = run_path(&played, &analysed, &mut [lim], 256, 777, Some(&mut path()));
        assert!(
            matches!(&run.result, Err(DynamicsError::Mismatch(m)) if m.contains(want)),
            "{want}: {:?}",
            run.result
        );
    }
}

/// The gain a processor lost for good reads as its drift whatever burst follows. The next
/// burst, up to 38 dB louder than the pilot, is in the capture before its first sample (the
/// converters ring ahead of a step, and an input lies up to half a sample off the reference):
/// none of it may be in the reading. The last step, with no burst after it, reads the same.
#[test]
fn drift_is_the_rest_gain_not_the_next_burst() {
    let fs = 96_000.0;
    let mut seen = Vec::new();
    let mut worst = 0f64;
    for (carrier, onset) in [
        (1000.0, Onset::Peak),
        (8000.0, Onset::Zero),
        (8000.0, Onset::Peak),
    ] {
        let mut cfg = config(carrier, onset, &[-11.0, -1.0], &[0.03], 2.5);
        cfg.pilot_dbfs = -39.0;
        let prog = programme(&cfg, fs);
        let lates = [0.0, 0.45, -0.45];
        let mut procs = lates.map(|late| {
            Limiter::new(&prog, THRESHOLD, 0.010, 0.040)
                .fading(0.15)
                .through(Converter::new(late))
        });
        let mut loopback = Converter::new(0.0);
        let mut path = |x: &[f32]| x.iter().map(|&v| loopback.next(v)).collect::<Vec<_>>();
        let run = run_path(&prog, &prog, &mut procs, 256, 777, Some(&mut path));
        for (input, late) in result(&run).inputs.iter().zip(lates) {
            let drifts: Vec<f64> = input.rows.iter().map(|r| gain(r.drift)).collect();
            worst = drifts.iter().fold(worst, |w, d| w.max((d + 0.15).abs()));
            seen.push(format!(
                "{carrier} Hz {onset:?} {late:+} samples: {drifts:.3?}"
            ));
        }
    }
    assert!(worst <= 0.05, "off by {worst:.3} dB\n{}", seen.join("\n"));
}
