//! Curves that are not measured but computed: a target, an EQ set and what it would make of
//! a measured system, each at named frequencies against its own formula; and a spectrum put
//! together from windows of six lengths, whose level may not step where one takes over from
//! the next.

use super::harness::{Cli, R};
use super::truth_rig::{FS, Rig, cable, drawn_at, now, number, pink, sine};
use ac2_proto::model::{
    Alignment, Bandwidth, EqEdit, EqRealisation, EqSection, EqShape, LfShelf, MeasKind, PeakQ,
    ShelfFreq, ShelfOrder, ShelfSlope, SpecAveraging, SpecLevel, SpecResolution, SpectrumConfig,
    SpectrumDisplay, TargetCurve, TraceOwner, TraceSource, Window,
};
use ac2_proto::units::{Db, Hz, MeasId, TraceId};
use ac2_proto::{Command, TraceTargetArgs};
use ac2_scene::primitives::Viewport;
use ac2_scene::spectrum::SpectrumScene;
use ac2_scene::tf::TfPaneKind;
use ac2_scene::theme::Theme;
use ac2_scene::trace::TraceKey;
use ac2_ui::state::{PaneId, TransferView};
use std::time::Duration;

const SIZE: Viewport = Viewport::new(1600.0, 900.0);
/// Half of a level's last place, and an f32 pixel's rounding.
const TEXT_DB: f64 = 0.052;

fn db(power: f64) -> f64 {
    10.0 * power.log10()
}

/// A complex number as (re, im), enough for the second-order sections below.
type C = (f64, f64);

/// `|n / d|²`.
fn ratio(n: C, d: C) -> f64 {
    (n.0 * n.0 + n.1 * n.1) / (d.0 * d.0 + d.1 * d.1)
}

/// The Audio EQ Cookbook's peaking section at `w = f / f0` on its analog prototype,
/// `(s² + s·A/Q + 1) / (s² + s/(A·Q) + 1)`, `A = 10^(gain/40)`, `s = j·w`, power gain.
fn peaking(w: f64, gain_db: f64, q: f64) -> f64 {
    let a = 10f64.powf(gain_db / 40.0);
    ratio((1.0 - w * w, w * a / q), (1.0 - w * w, w / (a * q)))
}

/// The cookbook's low shelf, `A·(s² + s·√A/Q + A) / (A·s² + s·√A/Q + 1)`, at slope 1, where
/// `1/Q = √2`.
fn low_shelf(w: f64, gain_db: f64) -> f64 {
    let a = 10f64.powf(gain_db / 40.0);
    let mid = w * (2.0 * a).sqrt();
    a * a * ratio((a - w * w, mid), (1.0 - a * w * w, mid))
}

/// A second-order Butterworth high-pass: `w⁴ / (1 + w⁴)`.
fn high_pass(w: f64) -> f64 {
    w.powi(4) / (1.0 + w.powi(4))
}

/// The analog prototype's frequency a digital filter at [`FS`] has at `f`, re its corner: the
/// bilinear transform, prewarped at the corner.
fn warped(f: f64, f0: f64) -> f64 {
    let t = |f: f64| (std::f64::consts::PI * f / FS).tan();
    t(f) / t(f0)
}

fn section(shape: EqShape) -> EqSection {
    EqSection {
        enabled: true,
        shape,
    }
}

/// The transfer pane with its cursor at `hz` reads curve `key` as `want(f)` there, and draws
/// a curve through that value.
fn reads(
    rig: &mut Rig,
    pane: PaneId,
    key: TraceKey,
    hz: f64,
    tolerance: f64,
    want: &dyn Fn(f64) -> f64,
) -> R {
    rig.d.st.view.cursor_hz = Some(hz);
    let s = ac2_ui::scenes::transfer(&rig.d.st, pane, &Theme::dark(), SIZE, now());
    let c = s.cursor.as_ref().ok_or("no cursor")?;
    let row = c.rows.iter().find(|r| r.key == key);
    let row = row.ok_or_else(|| format!("no row of {key:?}: {:?}", c.rows))?;
    let want = want(c.freq_hz);
    let is =
        number(&row.magnitude).ok_or_else(|| format!("{hz} Hz, {}: {:?}", row.name, c.rows))?;
    assert!(
        (is - want).abs() <= tolerance,
        "{:.1} Hz: {} reads {}, it is {want:.3}",
        c.freq_hz,
        row.name,
        row.magnitude
    );
    let m = s.panes.iter().find(|p| p.kind == TfPaneKind::Magnitude);
    let m = m.ok_or("no magnitude")?;
    let y = m.y_axis.mapping;
    let top = y.from_px(m.plot.y);
    let bottom = y.from_px(m.plot.bottom());
    if want < top && want > bottom {
        let (curves, _) = drawn_at(&s.scene, &y, s.x_axis.mapping.to_px(c.freq_hz));
        assert!(
            curves.iter().any(|v| (v - want).abs() <= tolerance),
            "{:.1} Hz: {} drawn nowhere at {want:.3}: {curves:?}",
            c.freq_hz,
            row.name
        );
    }
    Ok(())
}

const NAMED_HZ: [f64; 9] = [
    31.5, 63.0, 100.0, 250.0, 500.0, 1000.0, 2000.0, 8000.0, 16_000.0,
];

/// A system of −6.02 dB two milliseconds late, as any room is: the same signal on both
/// inputs at once is taken for a wrong patch, and nothing is predicted from it.
/// Its transfer in a pane of its own, magnitude alone.
fn system() -> R<(Rig, ac2_client::StimulusLease, MeasId, PaneId)> {
    const LATE: u32 = 96;
    let mut late = cable(1, 0.5);
    late.delay_frames += LATE;
    let mut rig = Rig::new(2, vec![cable(0, 1.0), late], 1e-6)?;
    let lease = rig.cli.lease(pink())?;
    let meas = rig.transfer("Main", 1, LATE)?;
    let pane = rig.show(meas);
    let v = rig.d.st.layout.view_mut(pane).ok_or("no pane")?;
    v.modes.transfer = TransferView::Magnitude;
    Ok((rig, lease, meas, pane))
}

fn target(cli: &Cli, curve: TargetCurve, name: &str, meas: MeasId) -> R {
    cli.call(Command::TraceTarget(TraceTargetArgs {
        curve,
        name: name.into(),
        owner: TraceOwner::Meas { meas },
    }))?;
    Ok(())
}

/// A tilt with a low shelf, and a flat target: `slope·log₂(f/pivot)` plus the shelf's own
/// gain, on the plate and as drawn.
#[test]
fn a_target_reads_its_formula() -> R {
    let (mut rig, _lease, meas, pane) = system()?;
    let tilt = TargetCurve::Tilt {
        slope_db_per_oct: -1.5,
        pivot: Hz(500.0),
        lf_shelf: Some(LfShelf {
            gain: Db(6.0),
            corner: Hz(100.0),
        }),
    };
    target(&rig.cli, tilt, "House", meas)?;
    target(&rig.cli, TargetCurve::Flat, "Flat", meas)?;
    rig.d.until("both targets", |s| s.rig.traces.len() == 2)?;
    rig.wait(Duration::from_millis(500));
    let id = |rig: &Rig, name: &str| -> R<TraceId> {
        let list = rig.d.st.trace_list();
        let t = list.iter().find(|t| t.edit.name == name);
        Ok(t.ok_or("no target")?.id)
    };
    let (house, flat) = (id(&rig, "House")?, id(&rig, "Flat")?);
    for hz in NAMED_HZ {
        reads(&mut rig, pane, TraceKey::Stored(house), hz, TEXT_DB, &|f| {
            -1.5 * (f / 500.0).log2() + db(low_shelf(f / 100.0, 6.0))
        })?;
        reads(&mut rig, pane, TraceKey::Stored(flat), hz, TEXT_DB, &|_| {
            0.0
        })?;
    }
    Ok(())
}

/// A set of a bell, a low shelf and a high-pass, as an analog and as a digital unit makes
/// it: the set's own curve is the product of its sections, and the system after it that
/// times the measured −6.02 dB.
fn eq_reads_its_formula(realisation: EqRealisation) -> R {
    let (mut rig, _lease, meas, pane) = system()?;
    rig.cli.call(Command::MeasEq {
        meas,
        edit: EqEdit::New {
            name: Some("Desk".into()),
            realisation: Some(realisation),
            peak_q: None,
            sections: vec![
                section(EqShape::Peaking {
                    f: Hz(8000.0),
                    gain: Db(-6.0),
                    bw: Bandwidth::Q { value: 1.4 },
                    q_measured: Some(PeakQ::HalfGain),
                }),
                section(EqShape::LowShelf {
                    f: Hz(250.0),
                    gain: Db(5.0),
                    order: ShelfOrder::Second {
                        slope: ShelfSlope::S { value: 1.0 },
                    },
                    f_at: ShelfFreq::Midpoint,
                }),
                section(EqShape::HighPass {
                    f: Hz(40.0),
                    alignment: Alignment::Butterworth,
                    order: 2,
                }),
            ],
        },
    })?;
    rig.d.until("the set's curve and prediction", |s| {
        let eq = |t: &ac2_proto::model::TraceMeta| matches!(t.source, TraceSource::Eq { .. });
        s.trace_list().iter().any(|t| eq(t)) && s.measurements().len() == 2
    })?;
    rig.wait(Duration::from_millis(3500));
    let w = |f: f64, f0: f64| match realisation {
        EqRealisation::Analog => f / f0,
        EqRealisation::Digital { .. } => warped(f, f0),
    };
    let set = |f: f64| {
        db(peaking(w(f, 8000.0), -6.0, 1.4))
            + db(low_shelf(w(f, 250.0), 5.0))
            + db(high_pass(w(f, 40.0)))
    };
    let list = rig.d.st.trace_list();
    let curve = list
        .iter()
        .find(|t| matches!(t.source, TraceSource::Eq { .. }))
        .ok_or("no curve of the set")?
        .id;
    let after = rig.d.st.measurements().iter().map(|m| m.id).max();
    let after = after.ok_or("no prediction")?;
    let through = 20.0 * 0.5f64.log10();
    for hz in NAMED_HZ {
        reads(&mut rig, pane, TraceKey::Stored(curve), hz, TEXT_DB, &set)?;
        // The measured half stands in noise of −120 dBFS: a hundredth of a dB.
        reads(&mut rig, pane, TraceKey::Live(after), hz, 0.1, &|f| {
            through + set(f)
        })?;
    }
    Ok(())
}

#[test]
fn slow_an_analog_eq_set_and_the_system_after_it_read_their_formula() -> R {
    eq_reads_its_formula(EqRealisation::Analog)
}

#[test]
fn slow_a_digital_eq_set_and_the_system_after_it_read_their_formula() -> R {
    eq_reads_its_formula(EqRealisation::Digital {
        sample_rate_hz: Hz(FS),
    })
}

/// The frequencies from which each window alone serves, longest first: `2κ·Δf` with `Δf` the
/// window's bin and `κ = 1/(2^(1/96) − 2^(−1/96))`, the bin that fits a 1/48-octave column.
fn joins() -> Vec<f64> {
    let kappa = 1.0 / ((1.0f64 / 96.0).exp2() - (-1.0f64 / 96.0).exp2());
    (0..6)
        .map(|b| 2.0 * kappa * FS / f64::from(32_768 >> b))
        .collect()
}

fn stitched(rig: &mut Rig, level: SpecLevel, frames: u32) -> R<PaneId> {
    let config = SpectrumConfig {
        input: 1,
        resolution: SpecResolution::MULTI,
        window: Window::Hann,
        averaging: SpecAveraging::Fifo { frames },
        smoothing: None,
        level,
        display: SpectrumDisplay::default(),
    };
    let id = rig.measure("Stitched", MeasKind::Spectrum { config }, true)?;
    Ok(rig.show(id))
}

fn spectrum(rig: &mut Rig, pane: PaneId, hz: f64) -> SpectrumScene {
    rig.d.st.view.cursor_hz = Some(hz);
    ac2_ui::scenes::spectrum(&rig.d.st, pane, &Theme::dark(), SIZE, now())
}

fn level(s: &SpectrumScene) -> R<f64> {
    let row = s.cursor.as_ref().and_then(|c| c.rows.first());
    let (_, text) = row.ok_or("no row")?;
    number(text).ok_or_else(|| format!("no level in {text}").into())
}

/// One tone on each join, just below and just above it and midway to the next: its own level
/// everywhere, on the plate and as the line is drawn; and a line stands at each join.
#[test]
fn slow_a_tone_reads_its_level_at_every_join_of_a_stitched_spectrum() -> R {
    let mut rig = Rig::new(2, vec![cable(0, 1.0), cable(1, 0.5)], 1e-6)?;
    let want = -20.0 + 20.0 * 0.5f64.log10();
    let lease = rig.cli.lease(sine(1000.0, -20.0))?;
    let pane = stitched(&mut rig, SpecLevel::Tone, 4)?;
    for join in joins() {
        for hz in [join / 1.02, join, join * 1.02, join * 1.5] {
            rig.cli.block_on(lease.settings(sine(hz, -20.0)))?;
            rig.wait(Duration::from_millis(1800));
            let s = spectrum(&mut rig, pane, hz);
            let is = level(&s)?;
            eprintln!("{hz:.1} Hz: reads {is}, the tone is {want:.2}");
            // Half a digit, and as much for the tone's level between two bins.
            assert!((is - want).abs() <= 0.1, "{hz:.1} Hz: {is}, not {want:.2}");
            let x = s.x_axis.mapping.to_px(hz);
            let (curves, _) = drawn_at(&s.scene, &s.y_axis.mapping, x);
            let top = curves.first().ok_or("no curve")?;
            assert!((top - want).abs() <= 0.1, "{hz:.1} Hz drawn at {top:.2}");
            let at = s.x_axis.mapping.to_px(join);
            let lines = s.scene.layers.iter().flat_map(|l| &l.polylines);
            let mut upright = lines
                .filter(|l| l.points.len() == 2 && l.points[0][0] == l.points[1][0])
                .map(|l| l.points[0][0]);
            assert!(upright.any(|x| (x - at).abs() < 0.1), "no line at {join}");
        }
    }
    Ok(())
}

/// White noise as a density is one level at every frequency: the columns either side of each
/// join read it, and no step stands between them.
#[test]
fn slow_white_noise_has_no_step_at_any_join_of_a_stitched_spectrum() -> R {
    const SIGMA: f64 = 0.01;
    let mut rig = Rig::new(2, vec![cable(0, 1.0)], SIGMA as f32)?;
    let pane = stitched(&mut rig, SpecLevel::Density, 128)?;
    // 128 frames of the longest window, a quarter of it apart, come to 22 s.
    rig.wait(Duration::from_millis(26_000));
    let want = db(2.0 * SIGMA * SIGMA / (FS / 2.0));
    for join in joins() {
        // A third of an octave each side, a column at a time, averaged in power.
        let side = |rig: &mut Rig, sign: f64| -> R<f64> {
            let mut p = 0.0;
            for k in 1..=16 {
                let hz = join * (sign * f64::from(k) / 48.0).exp2();
                p += 10f64.powf(level(&spectrum(rig, pane, hz))? / 10.0);
            }
            Ok(db(p / 16.0))
        };
        let (below, above) = (side(&mut rig, -1.0)?, side(&mut rig, 1.0)?);
        eprintln!("{join:.0} Hz: {below:.2} below, {above:.2} above, the noise {want:.2}");
        for is in [below, above] {
            assert!(
                (is - want).abs() <= 0.35,
                "{join:.0} Hz: {is:.2}, {want:.2}"
            );
        }
        assert!((below - above).abs() <= 0.45, "{join:.0} Hz: a step");
    }
    Ok(())
}
