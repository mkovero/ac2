//! Slow sweeps through an exact digital delay on one clock: the path is perfect, so every
//! offset off the delay, jump and drift is the sweep's own doing.

use super::*;
use crate::grid::LogGrid;
use crate::sweep::{DEFAULT_MAX_ORDER, SweepSpec, SweepTiming};

const DELAY: usize = 1024;

/// A 20 Hz – 20 kHz sweep as ac2 emits it.
fn sweep(fs: f64, duration_s: f64) -> Vec<f32> {
    let spec = SweepSpec {
        ess: crate::generator::EssConfig {
            start_hz: 20.0,
            end_hz: 20_000.0,
            duration_s,
            fade_in_s: 0.08,
            fade_out_s: 0.02,
        },
        level_dbfs: -10.0,
        sample_rate: fs,
        max_order: DEFAULT_MAX_ORDER,
        gate_s: None,
        tail_s: None,
        grid: LogGrid::covering(48, 20.0, 20_000.0),
        lf_harmonics: crate::sweep::LfHarmonics::Standard,
    };
    let t = SweepTiming::new(&spec).expect("timing");
    let amp = dbfs_to_rms(spec.level_dbfs) * std::f64::consts::SQRT_2;
    (0..t.sweep_samples())
        .map(|k| (amp * t.plan.sample(k)) as f32)
        .collect()
}

fn silence(fs: f64, s: f64) -> Vec<f32> {
    vec![0.0; (s * fs) as usize]
}

fn pink(fs: f64, s: f64) -> Vec<f32> {
    let mut x = silence(fs, s);
    Generator::new(&GeneratorConfig {
        signal: Signal::Pink,
        sample_rate: fs,
        seed: 3,
        band: BandLimit::NONE,
        level_dbfs: -20.0,
        ceiling_dbfs: -10.0,
    })
    .expect("generator")
    .fill(&mut x);
    x
}

/// Music-like: a kick, noise bursts (snare, hats) on a beat, and decaying chords with
/// harmonics falling 12 dB per octave.
fn programme(fs: f64, s: f64) -> Vec<f32> {
    use std::f64::consts::TAU;
    let mut rng = Rng::new(5);
    let roots = [110.0, 87.31, 130.81, 98.0];
    let mut last = 0.0;
    (0..(s * fs) as usize)
        .map(|i| {
            let t = i as f64 / fs;
            let beat = t % 0.5;
            let kick = 0.4 * (-beat * 12.0).exp() * (TAU * 50.0 * beat).sin();
            let n = rng.uniform_unit_rms();
            // First difference: hats are bright.
            let hat = 0.02 * (-(t % 0.25) * 40.0).exp() * (n - last);
            last = n;
            let snare = 0.05 * (-((t + 0.5) % 1.0) * 18.0).exp() * n;
            let root = roots[(t / 2.0) as usize % roots.len()];
            let env = (-(t % 1.0) * 2.0).exp();
            let chord: f64 = [1.0, 1.26, 1.498]
                .iter()
                .flat_map(|r| (1..=20).map(move |h| (r * root * f64::from(h), f64::from(h))))
                .map(|(f, h)| (TAU * f * t).sin() / (h * h))
                .sum();
            (kick + hat + snare + 0.05 * env * chord) as f32
        })
        .collect()
}

/// `out` as the loopback returns it: `delay(capture index)` samples late (between samples
/// interpolated, on a whole number exact), `noise_dbfs` added.
fn loopback(out: &[f32], noise_dbfs: f64, delay: impl Fn(usize) -> f64) -> Vec<f32> {
    let mut noise = Rng::new(9);
    let rms = dbfs_to_rms(noise_dbfs);
    (0..out.len())
        .map(|i| {
            let from = i as f64 - delay(i);
            let frac = (from - from.floor()) as f32;
            let at = |j: i64| usize::try_from(j).map_or(0.0, |j| out[j]);
            let a = at(from.floor() as i64);
            let b = if frac > 0.0 {
                at(from.floor() as i64 + 1)
            } else {
                a
            };
            a + (b - a) * frac + (noise.uniform_unit_rms() * rms) as f32
        })
        .collect()
}

struct Run {
    windows: Vec<WindowMeasurement>,
    events: Vec<TimingEvent>,
    drift: Option<DriftEstimate>,
}

impl Run {
    fn offsets(&self) -> Vec<f64> {
        self.windows
            .iter()
            .filter_map(|m| match m.outcome {
                Outcome::Offset(p) => Some(p.offset as f64 + p.fraction),
                _ => None,
            })
            .collect()
    }

    fn jumps(&self) -> Vec<(i64, i64)> {
        self.events
            .iter()
            .filter_map(|e| match e {
                TimingEvent::Jump { from, to, .. } => Some((*from, *to)),
                _ => None,
            })
            .collect()
    }

    fn count(&self, f: impl Fn(&TimingEvent) -> bool) -> usize {
        self.events.iter().filter(|e| f(e)).count()
    }
}

fn monitor(fs: f64, out: &[f32], cap: &[f32]) -> Run {
    let cfg = TimingConfig::for_rate(fs);
    let mut mon = LoopbackTiming::new(cfg);
    let (mut windows, mut events) = (Vec::new(), Vec::new());
    for start in (0..=cap.len() - cfg.window).step_by(cfg.hop) {
        let range = mon.search_range();
        let r0 = range.reference_start(start as u64);
        let reference: Vec<f32> = (r0..r0 + range.reference_len(cfg.window) as i64)
            .map(|i| {
                usize::try_from(i)
                    .ok()
                    .and_then(|i| out.get(i).copied())
                    .unwrap_or(0.0)
            })
            .collect();
        let capture = &cap[start..start + cfg.window];
        let (m, e) = mon
            .process_window(start as u64, capture, &reference, range)
            .expect("window");
        windows.push(m);
        events.extend(e.iter().copied());
    }
    Run {
        windows,
        events,
        drift: mon.tracker().drift(),
    }
}

/// Three sweeps `gap_s` apart. A slow one may give no offset at all, but no window may read
/// one the sweep pulled off the delay, so there is nothing for a jump, a loss or a drift to be
/// made of.
fn sweeps_read_true(fs: f64, duration_s: f64, gap_s: f64, noise_dbfs: f64) {
    let mut out = silence(fs, 0.6);
    for _ in 0..3 {
        out.extend(sweep(fs, duration_s));
        out.extend(silence(fs, gap_s));
    }
    let run = monitor(fs, &out, &loopback(&out, noise_dbfs, |_| DELAY as f64));
    let what = format!("{fs} Hz, {duration_s} s sweeps {gap_s} s apart, noise {noise_dbfs} dBFS");
    let offsets = run.offsets();
    let worst = offsets
        .iter()
        .map(|o| (o - DELAY as f64).abs())
        .fold(0.0, f64::max);
    assert!(
        duration_s > 6.0 || offsets.len() >= 12,
        "{what}: only {} windows timed",
        offsets.len()
    );
    assert!(worst < 0.25, "{what}: an offset {worst:.2} samples off");
    let verdicts = run.count(|e| {
        !matches!(
            e,
            TimingEvent::Locked { .. } | TimingEvent::StimulusOff { .. }
        )
    });
    assert_eq!(verdicts, 0, "{what}: {:?}", run.events);
    assert!(
        run.drift.is_none_or(|d| !d.warning),
        "{what}: {:?}",
        run.drift
    );
}

const DIGITAL: f64 = -400.0;

#[test]
fn sweeps_through_a_digital_delay_read_no_jump_and_no_drift() {
    sweeps_read_true(FS, 20.0, 0.5, DIGITAL);
    sweeps_read_true(2.0 * FS, 5.5, 0.5, DIGITAL);
}

fn every_gap(fs: f64, durations_s: &[f64]) {
    for &duration_s in durations_s {
        for gap_s in [0.5, 2.0, 7.3] {
            sweeps_read_true(fs, duration_s, gap_s, DIGITAL);
        }
    }
}

/// Noise buries the leakage, so only the band the sweep crosses is left to correlate.
fn every_noise(fs: f64, durations_s: &[f64]) {
    for &duration_s in durations_s {
        for noise_dbfs in [-100.0, -60.0] {
            sweeps_read_true(fs, duration_s, 2.0, noise_dbfs);
        }
    }
}

#[test]
fn slow_every_sweep_reads_true_at_48_khz() {
    every_gap(FS, &[5.0, 10.0, 20.0, 40.0, 60.0]);
}

#[test]
fn slow_every_sweep_reads_true_at_96_khz() {
    every_gap(2.0 * FS, &[5.0, 20.0, 60.0]);
}

#[test]
fn slow_every_sweep_in_noise_reads_true_at_48_khz() {
    every_noise(FS, &[5.0, 10.0, 20.0, 40.0, 60.0]);
}

#[test]
fn slow_every_sweep_in_noise_reads_true_at_96_khz() {
    every_noise(2.0 * FS, &[5.0, 20.0, 40.0]);
}

/// What the sweep's guard may not cost: every window of a stimulus that fills the band is
/// timed, clean or in noise.
#[test]
fn noise_and_programme_lose_no_window() {
    for fs in [FS, 2.0 * FS] {
        for (name, x) in [("pink", pink(fs, 6.0)), ("programme", programme(fs, 6.0))] {
            for noise_dbfs in [DIGITAL, -60.0, -20.0] {
                let run = monitor(fs, &x, &loopback(&x, noise_dbfs, |_| DELAY as f64));
                let (timed, all) = (run.offsets().len(), run.windows.len());
                assert_eq!(timed, all, "{fs} Hz {name}, noise {noise_dbfs} dBFS");
                assert!(run.jumps().is_empty(), "{:?}", run.events);
            }
        }
    }
}

/// One frame repeated in the noise after a slow sweep is one jump: the sweep left the line
/// where the noise before it put it.
#[test]
fn a_one_sample_step_after_a_slow_sweep_is_a_jump() {
    let mut out = pink(FS, 4.0);
    out.extend(sweep(FS, 20.0));
    out.extend(silence(FS, 1.0));
    out.extend(pink(FS, 7.0));
    let step_at = out.len() - (3.5 * FS) as usize;
    let delay = |i: usize| (DELAY + usize::from(i >= step_at)) as f64;
    let run = monitor(FS, &out, &loopback(&out, -60.0, delay));
    assert_eq!(run.jumps(), [(1024, 1025)], "{:?}", run.events);
    assert!(run.drift.is_some_and(|d| !d.warning), "{:?}", run.drift);
}

/// Clocks 20 ppm apart in noise around a slow sweep: the line runs on under the sweep, which
/// adds nothing to it, so the noise after it is where the line says and the drift is judged.
#[test]
fn drift_is_followed_across_a_slow_sweep() {
    let mut out = pink(FS, 6.0);
    out.extend(sweep(FS, 20.0));
    out.extend(silence(FS, 1.0));
    out.extend(pink(FS, 6.0));
    let delay = |i: usize| DELAY as f64 + 20e-6 * i as f64;
    let run = monitor(FS, &out, &loopback(&out, -60.0, delay));
    assert!(run.jumps().is_empty(), "{:?}", run.events);
    let d = run.drift.expect("drift");
    assert!(d.warning && (d.ppm - 20.0).abs() < 1.0, "{d:?}");
}
