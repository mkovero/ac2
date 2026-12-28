//! The alignment aid on two systems of known delay, polarity and level: what it says to
//! delay and by how much, and the summation it draws before and after, against the vector
//! sum of the two.

use super::harness::R;
use super::truth_rig::{FS, SYSTEM_A, SYSTEM_B, now, number, pink, two_systems};
use super::truth_spectrum::number_after;
use ac2_proto::model::{
    AlignBand, MathConfig, MathDomain, MathExpr, MeasKind, Operand, TraceOwner,
};
use ac2_proto::units::{Hz, Seconds};
use ac2_scene::align::view::AlignScene;
use ac2_scene::primitives::Viewport;
use ac2_scene::theme::Theme;
use ac2_ui::state::{PaneKind, TransferView};
use std::f64::consts::TAU;
use std::time::Duration;

const SIZE: Viewport = Viewport::new(1600.0, 900.0);
/// The second system arrives this much later: 1 ms.
const LATER_FRAMES: u32 = 48;

/// The summation plot's axis, bottom and top, dB.
const SUM_AXIS: (f64, f64) = (-30.0, 3.0);

/// Phase and sum of a cursor row `as measured  +120°  −9.5 dB`.
fn pair(row: &str) -> R<(f64, f64)> {
    let mut cols = row.split("  ").skip(1);
    let mut next = || cols.next().and_then(number).ok_or(format!("in {row}"));
    Ok((next()?, next()?))
}

/// The curves drawn in the summation plot at `hz`, as measured and aligned,
/// read off its axis.
fn drawn_sums(s: &AlignScene, hz: f64) -> Vec<f64> {
    let (_, plot) = s.plots[1];
    let x = s.x_axis.mapping.to_px(hz);
    s.scene
        .layers
        .iter()
        .flat_map(|l| &l.polylines)
        .filter(|l| l.clip == Some(plot) && l.points.len() > 100)
        .filter_map(|l| {
            let p = l.points.iter().find(|p| (p[0] - x).abs() <= 0.1)?;
            let up = f64::from((plot.bottom() - p[1]) / plot.h);
            Some(SUM_AXIS.0 + up * (SUM_AXIS.1 - SUM_AXIS.0))
        })
        .collect()
}

#[test]
fn slow_the_fit_and_the_predicted_sum_are_the_two_systems() -> R {
    let mut rig = two_systems(LATER_FRAMES)?;
    let _lease = rig.cli.lease(pink())?;
    let a = rig.transfer("Main", 1, super::truth_rig::A_FRAMES)?;
    let b = rig.transfer("Sub", 2, super::truth_rig::A_FRAMES + LATER_FRAMES)?;
    rig.wait(Duration::from_millis(3000));
    let config = MathConfig::of(
        TraceOwner::Meas { meas: a },
        MathDomain::Transfer,
        MathExpr::Align {
            a: Operand::Meas { meas: a },
            b: Operand::Meas { meas: b },
            band: AlignBand {
                lo_hz: Hz(200.0),
                hi_hz: Hz(4000.0),
            },
            max_delay: Seconds(0.02),
        },
    );
    let id = rig.measure("Main ↔ Sub", MeasKind::Math { config }, true)?;
    let pane = rig.show(id);
    let view = rig.d.st.layout.view_mut(pane).ok_or("no pane")?;
    view.kind = PaneKind::Transfer;
    view.modes.transfer = TransferView::Alignment;
    rig.wait(Duration::from_millis(3000));
    let scene = |rig: &super::truth_rig::Rig| {
        ac2_ui::scenes::alignment(&rig.d.st, pane, &Theme::dark(), SIZE, now())
    };
    let r = scene(&rig).readout.ok_or("no readout")?;
    // The first system arrives first, so it waits; the second is the wrong way round.
    let later = f64::from(LATER_FRAMES) / FS;
    assert!(r.headline.starts_with("Main: delay 1.00 ms"), "{r:?}");
    assert!(r.headline.ends_with("polarity inverted"), "{r:?}");

    for hz in [250.0, 500.0, 750.0, 1000.0, 1700.0, 3000.0] {
        rig.d.st.view.cursor_hz = Some(hz);
        let s = scene(&rig);
        let c = s.cursor.as_ref().ok_or("no cursor")?;
        let turn = TAU * c.freq_hz * later;
        // A less B: B lags by the turn, and by half a one more for its polarity.
        let phase = turn.to_degrees() + 180.0;
        let (re, im) = (SYSTEM_A + SYSTEM_B * turn.cos(), -SYSTEM_B * turn.sin());
        let full = SYSTEM_A.abs() + SYSTEM_B.abs();
        let sum = 20.0 * (re.hypot(im) / full).log10();
        for (row, phase, sum) in [(&c.measured, phase, sum), (&c.aligned, 0.0, 0.0)] {
            let (p, l) = pair(row)?;
            let off = (p - phase + 180.0).rem_euclid(360.0) - 180.0;
            assert!(off.abs() <= 1.0, "{hz} Hz: {row}, it is {phase:.1}°");
            assert!((l - sum).abs() <= 0.1, "{hz} Hz: {row}, it is {sum:.2} dB");
        }
        let drawn = drawn_sums(&s, c.freq_hz);
        assert_eq!(drawn.len(), 2, "{hz} Hz: {drawn:?}");
        for (is, want) in drawn.iter().zip([sum, 0.0]) {
            assert!((is - want).abs() <= 0.1, "{hz} Hz: {drawn:?}, {sum:.2}");
        }
    }
    // The curve itself is the aligned sum: 0.8 + 0.4, +1.58 dB re the reference.
    let view = rig.d.st.layout.view_mut(pane).ok_or("no pane")?;
    view.modes.transfer = TransferView::Magnitude;
    rig.d.st.view.cursor_hz = Some(1000.0);
    rig.wait(Duration::from_millis(300));
    let s = ac2_ui::scenes::transfer(&rig.d.st, pane, &Theme::dark(), SIZE, now());
    let rows = &s.cursor.ok_or("no cursor")?.rows;
    let row = rows.iter().find(|r| r.name.starts_with("Main ↔ Sub"));
    let text = &row.ok_or_else(|| format!("{rows:?}"))?.magnitude;
    let level = number_after(text, "").ok_or("no level")?;
    assert!((level - 1.58).abs() <= 0.1, "aligned sum {text}");
    Ok(())
}
