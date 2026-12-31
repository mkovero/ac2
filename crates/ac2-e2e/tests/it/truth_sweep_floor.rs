//! What smoothing does to a sweep near its noise floor: a deep notch, a harmonic whose own
//! notch lies in the noise, and orders that are noise alone. Each may move by what the mean
//! over the smoothing's width makes of it and no more.

use super::harness::R;
use super::truth_rig::{FS, Rig, cable, now};
use super::truth_spectrum::number_after;
use ac2_audio::fake::FakePath;
use ac2_proto::model::{
    EssSpec, LfHarmonics, Resolution, Smoothing, SmoothingFraction, SweepConfig,
};
use ac2_proto::units::{Dbfs, Hz, Seconds, TraceId};
use ac2_proto::{Command, GridDef};
use ac2_scene::primitives::Viewport;
use ac2_scene::theme::Theme;
use ac2_ui::scenes::SweepPane;
use ac2_ui::state::PaneId;
use std::f64::consts::{PI, TAU};

const SIZE: Viewport = Viewport::new(1600.0, 900.0);
/// A copy nearly as loud 0.5 ms later: notches of −30.5 dB at 1, 3, 5 … kHz.
const ECHO: f64 = 0.97;
const ECHO_FRAMES: usize = 24;
/// The path's square: a second harmonic of −40 dB before the comb at −20 dBFS.
const C2: f64 = 0.2;
const LEVEL: f64 = -20.0;
const PPO: i32 = 48;

/// `|G|²` of the comb at `hz`.
fn comb(hz: f64) -> f64 {
    let w = TAU * hz * ECHO_FRAMES as f64 / FS;
    1.0 + ECHO * ECHO + 2.0 * ECHO * w.cos()
}

/// The second harmonic of a fundamental at `hz`, power re that fundamental.
fn second(hz: f64) -> f64 {
    C2 * C2 * 10f64.powf(LEVEL / 10.0) / 4.0 * comb(2.0 * hz) / comb(hz)
}

/// The mean of `power(column)` over a Hann of full width 1.5/b octaves about `column`: what
/// a `1/b oct` label promises, dB. A column without a value has no weight.
fn over(power: impl Fn(i32) -> f64, column: i32, smoothing: Option<SmoothingFraction>) -> f64 {
    let half = match smoothing {
        Some(SmoothingFraction::Third) => 0.25,
        Some(SmoothingFraction::Sixth) => 0.125,
        _ => 0.0,
    };
    let (mut sum, mut weight) = (0.0, 0.0);
    for j in -PPO..=PPO {
        let oct = f64::from(j) / f64::from(PPO);
        let w = if j == 0 {
            1.0
        } else if oct.abs() < half {
            0.5 + 0.5 * (PI * oct / half).cos()
        } else {
            continue;
        };
        let p = power(column + j);
        if p.is_finite() {
            sum += w * p;
            weight += w;
        }
    }
    10.0 * (sum / weight).log10()
}

/// Columns re 1 kHz.
fn hz(k: i32) -> f64 {
    1000.0 * (f64::from(k) / f64::from(PPO)).exp2()
}

/// A curve of the trace as measured, before any smoothing: power per column.
struct Raw(i32, Vec<f32>);

impl Raw {
    fn power(&self, k: i32) -> f64 {
        let v = usize::try_from(k - self.0).ok().and_then(|i| self.1.get(i));
        v.map_or(f64::NAN, |v| 10f64.powf(f64::from(*v) / 10.0))
    }
}

/// The cursor row `name` at `hz`: its level, and whether it is only a bound on it.
fn read(rig: &mut Rig, pane: PaneId, name: &str, k: i32) -> R<(f64, bool)> {
    rig.d.st.view.cursor_hz = Some(hz(k));
    let p = ac2_ui::scenes::sweep(&rig.d.st, pane, &Theme::dark(), SIZE, now());
    let SweepPane::Distortion(s) = p else {
        return Err("not the response view".into());
    };
    let c = s.cursor.as_ref().ok_or("no cursor")?;
    let row = c.rows.iter().find(|r| r.0 == name);
    let text = &row.ok_or_else(|| format!("no {name}: {:?}", c.rows))?.1;
    let bound = text.starts_with('<');
    let v = number_after(text.trim_start_matches("< "), "");
    Ok((v.ok_or_else(|| format!("{name}: {text}"))?, bound))
}

fn smooth(rig: &mut Rig, trace: TraceId, s: Option<SmoothingFraction>) -> R {
    let mut edit = rig.d.st.rig.traces[&trace].0.meta.edit.clone();
    edit.smoothing = s.map(Smoothing::of);
    let want = edit.smoothing;
    rig.cli.call(Command::TraceUpdate { trace, edit })?;
    rig.d.until("the smoothing", |s| {
        s.rig.traces[&trace].0.meta.edit.smoothing == want
    })
}

#[test]
fn slow_smoothing_near_the_floor_moves_a_value_by_its_width_and_no_more() -> R {
    let mut fir = vec![0.0; ECHO_FRAMES + 1];
    (fir[0], fir[ECHO_FRAMES]) = (1.0, ECHO as f32);
    let path = FakePath {
        fir,
        nonlinearity: vec![C2],
        noise_rms: 1e-3,
        ..FakePath::loopback(0, 1, 96)
    };
    let mut rig = Rig::new(2, vec![cable(0, 1.0), path], 0.0)?;
    let (pane, trace) = rig.sweep(SweepConfig {
        reference_input: 0,
        measurement_inputs: vec![1],
        crosstalk_inputs: vec![],
        outputs: vec![0],
        levels: vec![Dbfs(LEVEL)],
        sweep: EssSpec::with_fades(Hz(80.0), Hz(8000.0), Seconds(1.0)),
        repeats: 1,
        gate: None,
        tail: None,
        lf_harmonics: LfHarmonics::Standard,
        resolution: Resolution::FortyEighth,
    })?;
    let (data, grid) = rig.d.st.rig.traces[&trace].clone();
    let GridDef::Log { ppo: 48, k_min, .. } = *grid else {
        return Err("not the grid asked for".into());
    };
    let response = Raw(k_min, data.mag_db.clone());
    let orders = &data.sweep.as_ref().ok_or("no sweep")?.harmonics;
    let order = |n: u8| orders.iter().find(|h| h.order == n).map(|h| &h.curve);
    let h2 = order(2).ok_or("no H2")?;
    let floor = Raw(k_min, h2.floor_db.clone());
    let h2 = Raw(k_min, h2.level_db.clone());
    let mut noise = Vec::new();
    for s in [
        None,
        Some(SmoothingFraction::Sixth),
        Some(SmoothingFraction::Third),
    ] {
        smooth(&mut rig, trace, s)?;
        // The response in its notch and on its top.
        for k in [0, PPO] {
            let (is, bound) = read(&mut rig, pane, "fund", k)?;
            let (own, path) = (
                over(|k| response.power(k), k, s),
                over(|k| comb(hz(k)), k, s),
            );
            eprintln!(
                "{s:?}: {:.0} Hz reads {is}, mean {own:.2}, path {path:.2}",
                hz(k)
            );
            assert!(!bound);
            assert!((is - own).abs() <= 0.06, "{s:?}: {is}, {own:.2}");
            // Unsmoothed the noise fills the bottom of the notch: it reads no deeper.
            let over = if s.is_none() && k == 0 { 2.5 } else { 0.6 };
            assert!(
                is - path <= over && path - is <= 0.6,
                "{s:?}: {is}, {path:.2}"
            );
        }
        // The second harmonic at 500 Hz falls in the notch at 1 kHz: in the noise. Alone
        // only a bound on it is known; the mean over the width stands over the noise.
        let (is, bound) = read(&mut rig, pane, "H2", -PPO)?;
        let own = over(|k| h2.power(k), -PPO, s);
        let path = over(|k| second(hz(k)), -PPO, s);
        // What is measured is the harmonic and the noise in its window.
        let sum = over(|k| second(hz(k)) + floor.power(k), -PPO, s);
        eprintln!(
            "{s:?}: H2 at 500 Hz reads {is} (bound {bound}), mean {own:.2}, path {path:.2}, with its noise {sum:.2}"
        );
        if bound {
            assert!(is >= path && is >= own - 0.06, "{is}, {own:.2}, {path:.2}");
        } else {
            assert!((is - own).abs() <= 0.06, "{s:?}: {is}, {own:.2}");
            assert!((is - sum).abs() <= 1.5, "{s:?}: {is}, {sum:.2}");
        }
        assert!(
            bound || s.is_some(),
            "a notch in the noise read as a value: {is}"
        );
        // The fourth order the path does not make: noise alone, a bound on it at every
        // column. Its mean over 1.3 octaves is the noise's whatever the smoothing.
        let (mut p, mut values) = (0.0, 0);
        for k in -72..-8 {
            let (is, bound) = read(&mut rig, pane, "H4", k)?;
            values += usize::from(!bound);
            // It is told re the fundamental, whose comb it carries upside down: that taken
            // out, smoothed as it is, a flat noise is left.
            p += 10f64.powf((is - over(|k| 1.0 / comb(hz(k)), k, s)) / 10.0);
        }
        let mean = 10.0 * (p / 64.0).log10();
        eprintln!("{s:?}: H4's bound {mean:.2} re the output, {values} read as values");
        noise.push((s, mean, values));
    }
    let unsmoothed = noise[0].1;
    for (s, mean, values) in noise {
        assert!((mean - unsmoothed).abs() <= 1.0, "{s:?}: {mean:.2}");
        assert!(
            values <= 6,
            "{s:?}: {values} of 64 columns of noise as values"
        );
    }
    Ok(())
}
