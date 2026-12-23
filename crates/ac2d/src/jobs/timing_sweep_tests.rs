//! The timing job under sweeps this rig plays: played through the real output path, back over
//! a loopback the test computes from what the output wrote, so its delay may lie between
//! samples, change, or its signal be gone.

use std::f64::consts::PI;

use ac2_audio::{
    DuplexRequest, DuplexStream, FakeBackend, FakeConfig, FakeDriver, GeneratorHandle,
    HistoryReader, HistoryRequest, MaxLevel, OutputSource, Route, SignalSource, Slot, SourceLevel,
    generator,
};
use ac2_core::generator::{BandLimit, EssConfig, Generator, GeneratorConfig, Signal, dbfs_to_rms};
use ac2_core::grid::LogGrid;
use ac2_core::sweep::{DEFAULT_MAX_ORDER, LfHarmonics, SweepSpec, SweepTiming};
use ac2_proto::model::{LoopbackRoute, TimingState, TimingStatus};
use ac2_proto::units::{Samples, StreamEpoch};

use super::Timing;
use crate::control::ControlMsg;
use crate::fanout::pop_block;
use crate::jobs::Analysis;
use crate::stimulus::{CoreSource, SweepTrain};

const DELAY: f64 = 1024.0;
/// Interpolator taps on each side.
const HALF: i64 = 6;

/// What the loopback does at a capture sample.
#[derive(Clone, Copy)]
enum Loop {
    /// Returns the output this many samples late.
    Late(f64),
    /// Returns noise at −60 dBFS alone.
    Dead,
}

struct Sim {
    fs: u32,
    stream: DuplexStream,
    driver: FakeDriver,
    generator: GeneratorHandle,
    history: HistoryReader,
    job: Timing,
    _control: std::sync::mpsc::Receiver<ControlMsg>,
    /// All the output wrote.
    out: Vec<f32>,
    path: Box<dyn Fn(u64) -> Loop>,
    noise: Generator,
    /// The interpolator's taps, and the fraction they are for.
    taps: (f64, Vec<f64>),
    /// The status after each window.
    seen: Vec<TimingStatus>,
}

impl Sim {
    fn new(fs: u32, path: impl Fn(u64) -> Loop + 'static) -> Self {
        let backend = FakeBackend::new(FakeConfig {
            sample_rate: fs,
            paths: Vec::new(),
            ..FakeConfig::default()
        })
        .expect("config");
        let (mut generator, port) = generator(1).expect("outputs");
        generator.set_ceiling_rms(1.0).expect("ceiling");
        generator
            .set_routes(Slot::FIRST, &[Route::unity(0)])
            .expect("routes");
        let mut req = DuplexRequest::new(vec![0], 1, MaxLevel::from_peak_db(0.0).expect("level"));
        req.output = OutputSource::Generator(port);
        req.history = Some(HistoryRequest::channel(0));
        let (stream, driver) = backend.open_manual(req).expect("open");
        let history = stream.history().expect("history").clone();
        let (tx, control) = std::sync::mpsc::channel();
        let initial = TimingStatus {
            epoch: 0,
            state: TimingState::NoStimulus,
            last_lock: None,
            drift: None,
            internal_reference: false,
        };
        let route = LoopbackRoute {
            output: 0,
            input: 0,
        };
        let job = Timing::new(fs, route, 0, history.clone(), tx, StreamEpoch(1), initial);
        Self {
            fs,
            stream,
            driver,
            generator,
            history,
            job,
            _control: control,
            out: Vec::new(),
            path: Box::new(path),
            noise: core(fs, Signal::White, -60.0),
            taps: (0.0, Vec::new()),
            seen: Vec::new(),
        }
    }

    fn returned(&mut self, i: u64) -> f32 {
        let at = |j: i64| {
            usize::try_from(j)
                .ok()
                .and_then(|j| self.out.get(j))
                .map_or(0.0, |v| f64::from(*v))
        };
        let v = match (self.path)(i) {
            Loop::Dead => {
                let mut v = [0.0];
                self.noise.fill(&mut v);
                f64::from(v[0])
            }
            Loop::Late(d) => {
                let from = i as f64 - d;
                let (whole, frac) = (from.floor() as i64, from - from.floor());
                if frac == 0.0 {
                    at(whole)
                } else {
                    if self.taps.0 != frac {
                        let tap = |k: i64| {
                            let x = k as f64 - frac;
                            let taper = (0.5 * PI * x / (HALF as f64 + 1.0)).cos().powi(2);
                            (PI * x).sin() / (PI * x) * taper
                        };
                        self.taps = (frac, (1 - HALF..=HALF).map(tap).collect());
                    }
                    (1 - HALF..=HALF)
                        .zip(&self.taps.1)
                        .map(|(k, t)| at(whole + k) * t)
                        .sum()
                }
            }
        };
        v as f32
    }

    /// Runs `seconds` of audio; returns the statuses of the windows judged on the way.
    fn run(&mut self, seconds: f64) -> &[TimingStatus] {
        let from = self.seen.len();
        let blocks = (seconds * f64::from(self.fs) / 256.0).round() as u64;
        for _ in 0..blocks {
            self.driver.run_blocks(1);
            while let Some(mut b) = pop_block(&mut self.stream) {
                let had = self.out.len();
                let end = self.history.written_end() as usize;
                self.out.resize(end, 0.0);
                self.history
                    .read(had as u64, &mut self.out[had..])
                    .expect("history");
                let data = (b.start_sample..b.end_sample())
                    .map(|i| self.returned(i))
                    .collect::<Vec<_>>();
                b.data = data;
                let before = self.job.generation;
                self.job.push(&b);
                if self.job.generation > before {
                    self.seen.push(self.job.status);
                }
            }
        }
        &self.seen[from..]
    }

    fn play(&mut self, source: Box<dyn SignalSource>, level: SourceLevel, seconds: f64) -> usize {
        let from = self.seen.len();
        let g = self
            .generator
            .set_source(Slot::FIRST, source, level)
            .expect("queue");
        self.generator.fire(Slot::FIRST, g, None).expect("fire");
        self.run(seconds);
        from
    }

    /// Noise for `seconds`, then stopped; the index of its first status.
    fn pink(&mut self, seconds: f64) -> usize {
        let g = core(self.fs, Signal::Pink, -20.0);
        let from = self.play(
            Box::new(CoreSource(g)),
            SourceLevel::fixed(0.1, 6.0),
            seconds,
        );
        self.generator.stop(Slot::FIRST);
        self.run(0.1);
        from
    }

    /// `count` sweeps of `duration_s`, `gap_s` after each; the index of their first status.
    fn sweeps(&mut self, count: usize, duration_s: f64, gap_s: f64) -> usize {
        let fs = f64::from(self.fs);
        let spec = SweepSpec {
            ess: EssConfig {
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
            lf_harmonics: LfHarmonics::Standard,
        };
        let t = SweepTiming::new(&spec).expect("timing");
        let each = t.sweep_samples() as f64 / fs + gap_s;
        let train = SweepTrain::new(
            (0..count)
                .map(|_| core(self.fs, Signal::Ess(t.emitted), -10.0))
                .collect(),
            t.sweep_samples(),
            (gap_s * fs) as usize,
        );
        let level = SourceLevel::fixed(dbfs_to_rms(-10.0), std::f64::consts::SQRT_2);
        self.play(Box::new(train), level, count as f64 * each)
    }

    fn jumps(&self) -> Vec<(i64, i64)> {
        self.seen
            .iter()
            .filter_map(|s| match s.state {
                TimingState::Jumped { from, to } => Some((from.0, to.0)),
                _ => None,
            })
            .collect()
    }

    fn saw(&self, state: TimingState) -> bool {
        self.seen.iter().any(|s| s.state == state)
    }

    fn warned(&self) -> bool {
        self.seen.iter().any(|s| s.drift.is_some_and(|d| d.warning))
    }
}

fn core(fs: u32, signal: Signal, level_dbfs: f64) -> Generator {
    Generator::new(&GeneratorConfig {
        signal,
        sample_rate: f64::from(fs),
        seed: 3,
        band: BandLimit::NONE,
        level_dbfs,
        ceiling_dbfs: -3.0,
    })
    .expect("generator")
}

fn locked(offset: f64) -> TimingState {
    TimingState::Locked {
        offset: Samples(offset as i64),
    }
}

/// Noise, three sweeps, noise over a loopback that never changes: no window under a sweep
/// gives a figure, and nothing is ever told of the path.
fn sweeps_tell_nothing(fs: u32, duration_s: f64, gap_s: f64, delay: f64) {
    let what = format!("{fs} Hz, {duration_s} s sweeps {gap_s} s apart, delay {delay}");
    let mut s = Sim::new(fs, move |_| Loop::Late(delay));
    s.pink(4.0);
    s.run(1.0);
    let from = s.sweeps(3, duration_s, gap_s);
    let under = s.seen.len();
    s.pink(5.0);
    for st in &s.seen[from..under] {
        assert!(
            matches!(st.state, TimingState::Sweeping | TimingState::NoStimulus),
            "{what}: {st:?}"
        );
        assert!(!st.internal_reference, "{what}");
        assert_eq!(
            st.last_lock.map(|l| l.offset),
            Some(Samples(DELAY as i64)),
            "{what}"
        );
    }
    assert!(
        s.seen[from..under]
            .iter()
            .any(|s| s.state == TimingState::Sweeping)
    );
    assert_eq!(s.jumps(), [], "{what}");
    assert!(!s.saw(TimingState::Lost), "{what}");
    assert!(!s.warned(), "{what}");
    assert!(
        s.seen[under..].iter().any(|s| s.state == locked(DELAY)),
        "{what}: no lock after the sweeps"
    );
}

#[test]
fn sweeps_read_no_jump_no_drift_and_no_loss() {
    sweeps_tell_nothing(48_000, 5.5, 0.5, 1024.25);
    sweeps_tell_nothing(96_000, 5.5, 2.0, 1024.0);
}

fn every_gap(fs: u32, delay: f64, durations_s: &[f64]) {
    for &duration_s in durations_s {
        for gap_s in [0.5, 2.0, 7.0] {
            sweeps_tell_nothing(fs, duration_s, gap_s, delay);
        }
    }
}

const TO_20_S: [f64; 4] = [5.0, 5.5, 10.0, 20.0];

#[test]
fn slow_sweeps_to_20_s_on_a_whole_delay_at_48_khz() {
    every_gap(48_000, 1024.0, &TO_20_S);
}

#[test]
fn slow_minute_sweeps_on_a_whole_delay_at_48_khz() {
    every_gap(48_000, 1024.0, &[60.0]);
}

#[test]
fn slow_sweeps_to_20_s_between_samples_at_48_khz() {
    every_gap(48_000, 1024.25, &TO_20_S);
}

#[test]
fn slow_minute_sweeps_between_samples_at_48_khz() {
    every_gap(48_000, 1024.25, &[60.0]);
}

#[test]
fn slow_sweeps_to_20_s_on_a_whole_delay_at_96_khz() {
    every_gap(96_000, 1024.0, &TO_20_S);
}

#[test]
fn slow_minute_sweeps_on_a_whole_delay_at_96_khz() {
    every_gap(96_000, 1024.0, &[60.0]);
}

#[test]
fn slow_sweeps_to_20_s_between_samples_at_96_khz() {
    every_gap(96_000, 1024.25, &TO_20_S);
}

#[test]
fn slow_minute_sweeps_between_samples_at_96_khz() {
    every_gap(96_000, 1024.25, &[60.0]);
}

/// A rig that only ever plays sweeps states no timing at all rather than a wrong one.
#[test]
fn sweeps_alone_never_lock() {
    let mut s = Sim::new(48_000, |_| Loop::Late(1024.25));
    s.sweeps(3, 5.5, 2.0);
    assert!(s.seen.iter().all(|s| s.last_lock.is_none()
        && s.drift.is_none()
        && matches!(s.state, TimingState::Sweeping | TimingState::NoStimulus)));
}

/// The loopback goes as the sweep starts: under the sweep nothing says locked, and the noise
/// after it finds the loopback lost.
fn a_loopback_gone_under_a_sweep(duration_s: f64) {
    let gone = 6 * 48_000;
    let mut s = Sim::new(48_000, move |i| {
        if i < gone {
            Loop::Late(DELAY)
        } else {
            Loop::Dead
        }
    });
    s.pink(4.9);
    s.run(1.0);
    assert!(s.saw(locked(DELAY)));
    let from = s.sweeps(1, duration_s, 1.0);
    assert!(s.seen[from..].iter().all(|s| !s.internal_reference
        && matches!(s.state, TimingState::Sweeping | TimingState::NoStimulus)));
    let after = s.pink(4.0);
    assert!(s.seen[after..].iter().any(|s| s.state == TimingState::Lost));
    assert_eq!(s.jumps(), []);
}

#[test]
fn a_loopback_gone_under_a_sweep_is_lost_after_it() {
    a_loopback_gone_under_a_sweep(5.5);
}

#[test]
fn slow_a_loopback_gone_under_a_minutes_sweep_is_lost_after_it() {
    a_loopback_gone_under_a_sweep(60.0);
}

/// Output dropped or added under the sweep: told once, by the first lock after it, against the
/// offset from before.
#[test]
fn a_jump_under_a_sweep_is_told_after_it() {
    for to in [1007.0, 1500.0] {
        let at = 9 * 48_000;
        let mut s = Sim::new(48_000, move |i| Loop::Late(if i < at { DELAY } else { to }));
        s.pink(4.9);
        s.run(1.0);
        s.sweeps(1, 10.0, 0.5);
        assert_eq!(s.jumps(), [], "under the sweep");
        s.pink(5.0);
        assert_eq!(s.jumps(), [(DELAY as i64, to as i64)]);
        assert!(!s.warned());
    }
}

/// Clocks 20 ppm apart, noise on both sides of a sweep: the line runs on under it, so the
/// drift is judged and nothing jumps.
#[test]
fn drift_in_noise_is_judged_across_a_sweep() {
    let mut s = Sim::new(48_000, |i| Loop::Late(DELAY + 20e-6 * i as f64));
    s.pink(12.0);
    s.run(1.0);
    s.sweeps(1, 5.5, 1.0);
    s.pink(5.0);
    assert_eq!(s.jumps(), []);
    let d = s.job.status.drift.expect("drift");
    assert!(d.warning && (d.ppm - 20.0).abs() < 1.0, "{d:?}");
}
