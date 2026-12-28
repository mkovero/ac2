//! What a dynamics run says about two devices whose gain at every level is stated: one that
//! takes gain away the louder it gets, with the distortion that makes, and a plain cable; and
//! about compressors whose gain takes a stated time to follow the level.

use super::harness::R;
use super::truth_rig::{FS, Rig, cable, now, number, peak_of};
use ac2_audio::fake::FakeCompressor;
use ac2_proto::model::{DynamicsConfig, DynamicsOnset, MeasKind};
use ac2_proto::units::{Dbfs, Hz, Seconds};
use ac2_scene::dynamics::{DynamicsScene, DynamicsView};
use ac2_scene::primitives::Viewport;
use ac2_scene::theme::Theme;
use ac2_ui::state::{PaneId, StimPhase};
use std::time::Duration;

/// `y = x − 2·x³` before the gain of a half: a level-dependent gain that follows at once.
const C3: f64 = -2.0;
/// Half a digit of 0.1 dB, and as much for the measurement.
const TOLERANCE_DB: f64 = 0.1;

/// The gain, as a ratio, of the cubic for a sine of peak `a`: x³ gives three quarters of
/// its peak back at the fundamental.
fn gain(a: f64) -> f64 {
    1.0 + 0.75 * C3 * a * a
}

fn scene(rig: &Rig, pane: PaneId) -> DynamicsScene {
    let size = Viewport::new(1600.0, 900.0);
    ac2_ui::scenes::dynamics(&rig.d.st, pane, &rig.d.keys, &Theme::dark(), size, now())
}

/// The pane once `ready`: a stored run's data arrives after its name.
fn drawn(rig: &mut Rig, pane: PaneId, ready: impl Fn(&DynamicsScene) -> bool) -> R<DynamicsScene> {
    for _ in 0..100 {
        let s = scene(rig, pane);
        if ready(&s) {
            return Ok(s);
        }
        rig.wait(Duration::from_millis(100));
    }
    Err("the run is not drawn".into())
}

#[track_caller]
fn reads(what: &str, text: &str, want: f64) {
    assert!(
        number(text).is_some_and(|v| (v - want).abs() <= TOLERANCE_DB) && text.ends_with(" dB"),
        "{what} reads {text}, it is {want:.2} dB"
    );
}

#[test]
fn slow_a_dynamics_run_reads_the_gain_each_level_loses() -> R {
    let bursts = [-16.0, -10.0];
    let durations = [0.1, 0.3];
    let mut device = cable(1, 0.5);
    device.nonlinearity = vec![0.0, C3];
    device.noise_rms = 1e-5;
    let mut plain = cable(2, 0.5);
    plain.noise_rms = 1e-5;
    // The loop the edges are read from has an interface's noise too.
    let mut reference = cable(0, 1.0);
    reference.noise_rms = 1e-5;
    let mut rig = Rig::new(3, vec![reference, device, plain], 0.0)?;
    let config = DynamicsConfig {
        reference_input: 0,
        measurement_inputs: vec![1, 2],
        outputs: vec![0],
        carrier: Hz(1000.0),
        onset: DynamicsOnset::Zero,
        pilot: Dbfs(PILOT),
        bursts: bursts.map(Dbfs).to_vec(),
        durations: durations.map(Seconds).to_vec(),
        rest_max: Seconds(2.0),
    };
    let id = rig.measure("Device", MeasKind::Dynamics { config }, false)?;
    let pane = rig.show(id);
    rig.d.key("Space");
    rig.d
        .until("armed", |s| s.rig.stimulus.phase == StimPhase::Armed)?;
    rig.d.key("Enter");
    rig.d.until("the run stored and selected", |s| {
        s.rig.selected_trace.is_some() && s.rig.dynamics_run.run.is_none()
    })?;
    // The gain reduction and THD of the device at a burst's level, dB. The reduction is from
    // the gain at the pilot, which the cubic leaves alone to 0.0003 dB.
    let reduction = |l: f64| 20.0 * (gain(peak_of(PILOT)) / gain(peak_of(l))).log10();
    let thd = |l: f64| {
        let a = peak_of(l);
        20.0 * (C3.abs() * a * a / 4.0 / gain(a)).log10()
    };

    // Steps: device less cable in each cell, the loudest level on top.
    let s = drawn(&mut rig, pane, |s| !s.cell_texts.is_empty())?;
    assert_eq!(
        s.caption,
        "Input 2 · Run 1 − Input 3 · Run 1 · GR end · −16 dBFS · 300 ms"
    );
    assert_eq!(s.cell_texts.len(), bursts.len());
    for (row, l) in s.cell_texts.iter().zip(bursts.iter().rev()) {
        assert_eq!(row.len(), durations.len());
        for text in row {
            reads(&format!("the cell at {l}"), text, reduction(*l));
        }
    }
    // The verdicts: a reduction under 1 dB is none.
    let [device, plain] = s.verdicts.as_slice() else {
        return Err(format!("two verdicts: {:?}", s.verdicts).into());
    };
    let said = device
        .strip_prefix("Input 2 · Run 1: gain reduction from −10.0 dBFS up: ")
        .and_then(|t| t.strip_suffix(" at −10.0 dBFS (settled)"))
        .ok_or_else(|| device.clone())?;
    reads("the verdict", said, reduction(-10.0));
    assert_eq!(plain, "Input 3 · Run 1: no gain reduction at any level");

    // Envelopes: between 10 and 100 ms into the burst each curve lies at the level's
    // reduction on the axis its labels make.
    rig.d.key("G");
    assert_eq!(
        rig.d.st.layout.focused().modes.dynamics.view,
        DynamicsView::Envelopes
    );
    let s = drawn(&mut rig, pane, |s| {
        s.scene.layers.iter().any(|l| l.polylines.len() >= 4)
    })?;
    let onset = s.plots[0];
    let labelled = |text: &str| {
        s.scene
            .layers
            .iter()
            .flat_map(|l| &l.labels)
            .find(|l| l.text == text && l.pos[1] <= onset.bottom() + 10.0)
            .map(|l| l.pos)
            .ok_or_else(|| format!("no {text} on the axis"))
    };
    let (zero, one) = (labelled("0.0")?[1], labelled("1.0")?[1]);
    let (from, to) = (labelled("10 ms")?[0], labelled("100 ms")?[0]);
    let [a, b] = s.legend.as_slice() else {
        return Err(format!("two curves: {:?}", s.legend).into());
    };
    for (entry, want) in [(a, reduction(-16.0)), (b, 0.0)] {
        let mut read = 0;
        for p in s
            .scene
            .layers
            .iter()
            .flat_map(|l| &l.polylines)
            .filter(|p| p.stroke.color == entry.color)
            .flat_map(|p| &p.points)
            .filter(|p| p[0] > from && p[0] < to && p[1] < onset.bottom())
        {
            read += 1;
            let db = f64::from((zero - p[1]) / (zero - one));
            assert!(
                (db - want).abs() <= TOLERANCE_DB / 2.0,
                "{} is drawn at {db:.2} dB, it is {want:.2}",
                entry.name
            );
        }
        assert!(read > 20, "{read} points of {}", entry.name);
    }

    // The table: rows of device, cable and their difference, step by step in play order.
    rig.d.key("G");
    rig.d.key("G");
    let table = scene(&rig, pane).table;
    let column = |name: &str| {
        table[0]
            .iter()
            .position(|h| h == name)
            .ok_or_else(|| format!("no {name} column: {:?}", table[0]))
    };
    let (gr, set) = (column("GR end")?, column("THD set")?);
    let steps: Vec<(f64, &str)> = bursts
        .iter()
        .flat_map(|l| [(*l, "100 ms"), (*l, "300 ms")])
        .collect();
    assert_eq!(table.len(), 1 + 3 * steps.len());
    for (rows, (l, burst)) in table[1..].chunks(3).zip(steps) {
        assert_eq!(rows[0][0], format!("−{:.0} dBFS · {burst}", -l));
        let what = format!("{l} dBFS, {burst}");
        reads(&what, &rows[0][gr], reduction(l));
        reads(&what, &rows[1][gr], 0.0);
        reads(&what, &rows[2][gr], reduction(l));
        reads(&what, &rows[0][column("THD atk")?], thd(l));
        reads(&what, &rows[0][set], thd(l));
        // The cable has none, and its input's noise is not stated as any; at the pilot, after
        // the burst, the device's lies under the noise too.
        for name in ["THD atk", "THD set", "THD rel"] {
            assert_eq!(rows[1][column(name)?], "< floor+6 dB", "{name} at {what}");
        }
        assert_eq!(rows[0][column("THD rel")?], "< floor+6 dB");
        for row in &rows[..2] {
            reads(&what, &row[column("ovs")?], 0.0);
            reads(&what, &row[column("gain drift")?], 0.0);
        }
        // A gain that follows at once has no time to state, and where the gain is taken for
        // unreduced there is none to time.
        for name in ["atk τ", "set 0.5", "rel τ", "rec 0.5"] {
            let want = if reduction(l) < 1.0 {
                "no GR"
            } else {
                "≤ 1 period"
            };
            assert_eq!(rows[0][column(name)?], want, "{name} at {what}");
            assert_eq!(rows[1][column(name)?], "no GR", "{name} at {what}");
        }
    }
    Ok(())
}

/// The compressors' threshold and ratio, and the quiet level every run starts and rests at.
const THRESHOLD: f64 = -30.0;
const RATIO: f64 = 4.0;
const PILOT: f64 = -46.0;
/// How fast the compressors' DC decays, s.
const DC_DECAY: f64 = 0.1;
const NOISE_RMS: f32 = 5e-7;
/// The most that noise moves a gain read at the pilot over a period of 48 samples, dB: eight
/// times its deviation √(2/48)·5·10⁻⁷ re the pilot's peak behind the gain of a half. In a burst
/// the output is at least five times as loud.
const NOISE_DB: f64 = 0.003;
/// The compressors' detector sees a step up to two samples early, s.
const DETECTOR: f64 = 2.0 / FS;
/// What the 8th-order Butterworth low-pass at 200 Hz the thump is read through delays slow DC by, s:
/// Σ 1/(Q·ω) of its four pole pairs.
const LOW_PASS_DELAY: f64 = 5.1258 / (std::f64::consts::TAU * 200.0);

/// A compressor, and what it does at a burst from its law alone ([`FakeCompressor`]).
#[derive(Clone, Copy)]
struct Law {
    attack: f64,
    release: f64,
    /// DC per dB of gain reduction.
    dc: f64,
    /// `y = x + square·x²` ahead of the gain.
    square: f64,
}

/// A burst of `level` lasting `length` s at `carrier` Hz, in a run whose longest is `longest`.
#[derive(Clone, Copy)]
struct Burst {
    level: f64,
    length: f64,
    longest: f64,
    carrier: f64,
    onset: DynamicsOnset,
}

impl Law {
    /// The gain reduction the burst's level ends at if held for good, dB.
    fn full(b: Burst) -> f64 {
        (1.0 - 1.0 / RATIO) * (b.level - THRESHOLD)
    }

    /// The gain reduction `t` into the burst, dB.
    fn reduction(self, b: Burst, t: f64) -> f64 {
        Self::full(b) * (1.0 - (-t / self.attack).exp())
    }

    /// `GR end`: the reduction over a burst's last period, at that period's middle.
    fn end(self, b: Burst, length: f64) -> f64 {
        self.reduction(b, length - 0.5 / b.carrier)
    }

    /// When the reduction passes `x` dB, s into the burst; `None`: not in this burst.
    fn reaches(self, b: Burst, x: f64) -> Option<f64> {
        let t = -self.attack * (1.0 - x / Self::full(b)).ln();
        (t < b.length).then_some(t)
    }

    /// When it is back under `x` dB, s after the burst.
    fn recovers(self, b: Burst, x: f64) -> f64 {
        self.release * (self.reduction(b, b.length) / x).ln()
    }

    /// What a reduction that nears its goal by `g` dB with time constant `tau` leaves of its DC
    /// behind the coupling capacitor after `t`.
    fn dc_of(self, g: f64, tau: f64, t: f64) -> f64 {
        let (fast, slow) = ((-t / tau).exp(), (-t / DC_DECAY).exp());
        self.dc * g / tau * (slow - fast) / (1.0 / tau - 1.0 / DC_DECAY)
    }

    /// The DC `t` into the burst, and `t` after it.
    fn dc_in(self, b: Burst, t: f64) -> f64 {
        self.dc_of(Self::full(b), self.attack, t)
    }
    fn dc_after(self, b: Burst, t: f64) -> f64 {
        self.dc_in(b, b.length) * (-t / DC_DECAY).exp()
            - self.dc_of(self.reduction(b, b.length), self.release, t)
    }

    /// The highest sample of the burst's output between `from` and `to` s into it.
    fn peak(self, b: Burst, from: f64, to: f64) -> f64 {
        let quarter = if b.onset == DynamicsOnset::Peak {
            0.25
        } else {
            0.0
        };
        samples(from, to)
            .map(|t| {
                let sine = (std::f64::consts::TAU * (b.carrier * t + quarter)).sin();
                let gain = 0.5 * 10f64.powf(-self.reduction(b, t) / 20.0);
                (peak_of(b.level) * gain * sine + self.dc_in(b, t)).abs()
            })
            .fold(0.0, f64::max)
    }

    /// `ovs`: the burst's peak over that of the longest burst's last tenth, dB.
    fn overshoot(self, b: Burst) -> f64 {
        let settled = self.peak(b, 0.9 * b.longest, b.longest);
        20.0 * (self.peak(b, 0.0, b.length) / settled).log10()
    }

    /// The square term's second harmonic re the fundamental, dB: the gain takes both alike.
    fn thd(self, b: Burst) -> f64 {
        20.0 * (self.square * peak_of(b.level) / 2.0).log10()
    }

    /// `thump st` and `thump end`: the most the low-pass lets through in the 200 ms after an
    /// edge, re the burst's peak, dB. A Butterworth passes DC that moves over milliseconds at
    /// its height, late by its delay: what comes out first is from before the edge.
    fn thumps(self, b: Burst) -> [f64; 2] {
        let most = |dc: &dyn Fn(f64) -> f64| {
            samples(0.0, 0.2)
                .map(|t| dc(t - LOW_PASS_DELAY).abs())
                .fold(0.0, f64::max)
        };
        let start = most(&|t| {
            if t < 0.0 {
                0.0
            } else if t < b.length {
                self.dc_in(b, t)
            } else {
                self.dc_after(b, t - b.length)
            }
        });
        let end = most(&|t| {
            if t < 0.0 {
                self.dc_in(b, b.length + t)
            } else {
                self.dc_after(b, t)
            }
        });
        [start, end].map(|v| 20.0 * (v / self.peak(b, 0.0, b.length)).log10())
    }

    fn device(self, input: u16, carrier: f64) -> ac2_audio::fake::FakePath {
        let mut path = cable(input, 0.5);
        path.noise_rms = NOISE_RMS;
        path.nonlinearity = vec![self.square];
        path.compressor = Some(FakeCompressor {
            threshold_dbfs: THRESHOLD,
            ratio: RATIO,
            attack_s: self.attack,
            release_s: self.release,
            detector_hz: carrier,
            thump_per_db: self.dc,
            thump_decay_s: DC_DECAY,
        });
        path
    }
}

fn samples(from: f64, to: f64) -> impl Iterator<Item = f64> {
    ((from * FS).round() as u64..(to * FS).round() as u64).map(|n| n as f64 / FS)
}

/// The table of a run of `laws` at `carrier`, against what each law gives.
fn timed_run(laws: [Law; 2], carrier: f64, onset: DynamicsOnset) -> R {
    let bursts = [-16.0, -10.0];
    let durations = [0.1, 0.4];
    let mut reference = cable(0, 1.0);
    reference.noise_rms = NOISE_RMS;
    let mut paths = vec![reference];
    paths.extend(laws.iter().zip(1..).map(|(l, i)| l.device(i, carrier)));
    let mut rig = Rig::new(3, paths, 0.0)?;
    let config = DynamicsConfig {
        reference_input: 0,
        measurement_inputs: vec![1, 2],
        outputs: vec![0],
        carrier: Hz(carrier),
        onset,
        pilot: Dbfs(PILOT),
        bursts: bursts.map(Dbfs).to_vec(),
        durations: durations.map(Seconds).to_vec(),
        rest_max: Seconds(6.0),
    };
    let id = rig.measure("Compressors", MeasKind::Dynamics { config }, false)?;
    let pane = rig.show(id);
    rig.d.key("Space");
    rig.d
        .until("armed", |s| s.rig.stimulus.phase == StimPhase::Armed)?;
    rig.d.key("Enter");
    rig.d.until("the run stored and selected", |s| {
        s.rig.selected_trace.is_some() && s.rig.dynamics_run.run.is_none()
    })?;
    drawn(&mut rig, pane, |s| !s.cell_texts.is_empty())?;
    for _ in 0..3 {
        rig.d.key("G");
    }
    let table = scene(&rig, pane).table;
    let steps = bursts.iter().flat_map(|&level| {
        durations.iter().map(move |&length| Burst {
            level,
            length,
            longest: durations[1],
            carrier,
            onset,
        })
    });
    assert_eq!(table.len(), 1 + 3 * bursts.len() * durations.len());
    for (rows, b) in table[1..].chunks(3).zip(steps) {
        for (row, law) in rows.iter().zip(laws) {
            let Burst { level, length, .. } = b;
            let cell = |name: &str| {
                let at = table[0].iter().position(|h| h == name);
                &row[at.unwrap_or_else(|| panic!("no {name} column: {:?}", table[0]))]
            };
            let what = format!("{level} dBFS, {length} s, attack {} s", law.attack);
            let near = |name: &str, want: f64, tolerance: f64| {
                let text = cell(name);
                let read = number(text).filter(|_| text.ends_with(" dB"));
                assert!(
                    read.is_some_and(|v| (v - want).abs() <= tolerance),
                    "{name} at {what} reads {text}, it is {want:.3} dB within {tolerance:.3}"
                );
            };
            // `slope`: how fast the gain passes the point the time is read at, dB/s; `noise`:
            // the most the input's noise moves the gain there, dB.
            let time = |name: &str, want: Option<f64>, slope: f64, noise: f64| {
                let text = cell(name);
                let Some(want) = want else {
                    assert_eq!(text, "can't tell", "{name} at {what}");
                    return;
                };
                let (read, rounding) = match number(text) {
                    Some(v) if text.ends_with(" ms") && v < 10.0 => (v / 1e3, 5e-6),
                    Some(v) if text.ends_with(" ms") => (v / 1e3, 5e-5),
                    _ => panic!("{name} at {what} reads {text}, it is {want:.5} s"),
                };
                // The one-period average of a gain moving by s per period keeps s/4π of the
                // carrier's image, which the gain makes good 1/4π of a period sooner or later.
                let image = 1.0 / (2.0 * std::f64::consts::TAU * carrier);
                let tolerance = rounding + image + DETECTOR + noise / slope;
                assert!(
                    (read - want).abs() <= tolerance,
                    "{name} at {what} reads {text}, it is {want:.5} s within {tolerance:.5}"
                );
            };
            let (end, settled) = (law.end(b, length), law.end(b, b.longest));
            near("GR end", end, TOLERANCE_DB);
            // What the detector's sample or two of a step take off the first crest.
            let early = Law::full(b) * DETECTOR / law.attack;
            near("ovs", law.overshoot(b), TOLERANCE_DB + early);
            if law.dc > 0.0 {
                // The edge's own low frequencies lie some 30 dB under this DC.
                for (name, want) in ["thump st", "thump end"].iter().zip(law.thumps(b)) {
                    near(name, want, TOLERANCE_DB + early);
                }
                // DC that moves within a period leaks into the gain, by more than a time's
                // resolution where it is louder than the pilot: no time is checked here.
                continue;
            }
            for name in ["thump st", "thump end"] {
                assert_eq!(cell(name), "< floor+6 dB", "{name} at {what}");
            }
            for (name, x) in [
                ("atk τ", 0.63 * settled),
                ("atk 2dB", settled - 2.0),
                ("set 0.5", settled - 0.5),
            ] {
                let slope = (Law::full(b) - x) / law.attack;
                time(name, law.reaches(b, x), slope, NOISE_DB / 5.0);
            }
            for (name, x) in [("rel τ", 0.37 * end), ("rec 2dB", 2.0), ("rec 0.5", 0.5)] {
                time(name, Some(law.recovers(b, x)), x / law.release, NOISE_DB);
            }
            if law.square > 0.0 {
                // The noise lies 20 dB or more under it: over the 7 ms a short burst's window
                // averages it moves the sum by a tenth or two of a dB.
                near("THD set", law.thd(b), 0.6);
            } else {
                assert_eq!(cell("THD set"), "< floor+6 dB", "{what}");
            }
        }
    }
    Ok(())
}

const FAST: Law = Law {
    attack: 0.005,
    release: 0.03,
    dc: 0.0,
    // −74 dB of second harmonic at −10 dBFS, −80 at −16.
    square: 1.262e-3,
};
const SLOW: Law = Law {
    attack: 0.04,
    release: 0.25,
    dc: 0.0,
    square: 0.0,
};

#[test]
fn slow_a_compressors_times_and_overshoot_are_its_own() -> R {
    timed_run([FAST, SLOW], 1000.0, DynamicsOnset::Zero)
}

#[test]
fn slow_a_compressors_thump_is_its_own() -> R {
    let thumping = |l: Law| Law { dc: 0.0016, ..l };
    timed_run([FAST, SLOW].map(thumping), 4000.0, DynamicsOnset::Peak)
}
