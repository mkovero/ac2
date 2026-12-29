//! A spatial walk's average over positions of known levels: the power average, and the band
//! its positions range over.

use super::harness::{R, scene_texts};
use super::truth_rig::{FS, Rig, cable, drawn_at, now, number, pink};
use ac2_audio::fake::FakePath;
use ac2_proto::model::{WalkKind, WalkPointSpec};
use ac2_proto::{Command, ReplyBody, WalkCaptureArgs, WalkNewArgs};
use ac2_scene::primitives::Viewport;
use ac2_scene::tf::TfPaneKind;
use ac2_scene::theme::Theme;
use ac2_ui::state::TransferView;
use std::time::Duration;

const SIZE: Viewport = Viewport::new(1600.0, 900.0);
const TOLERANCE_DB: f64 = 0.1;

/// The level at rank `p` of `levels`, sorted, linear between ranks `0 … n − 1`.
fn percentile(levels: &[f64], p: f64) -> f64 {
    let mut v = levels.to_vec();
    v.sort_by(f64::total_cmp);
    let at = p * (v.len() - 1) as f64;
    let i = (at.floor() as usize).min(v.len() - 2);
    v[i] + (at - i as f64) * (v[i + 1] - v[i])
}

/// A mic at every point at once, each hearing its own level and arrival, its delay left for
/// the walk's tracking to find or `typed` right before.
fn walked(levels: &[f64], range: &str, band: (f64, f64), typed: bool) -> R {
    let n = levels.len();
    let mut paths = vec![cable(0, 1.0)];
    for (i, l) in levels.iter().enumerate() {
        paths.push(FakePath {
            delay_frames: 32 + 40 * i as u32,
            ..cable(i as u16 + 1, 10f64.powf(l / 20.0) as f32)
        });
    }
    let mut rig = Rig::new(n as u16 + 1, paths, 1e-6)?;
    let _lease = rig.cli.lease(pink())?;
    let mut meas = Vec::new();
    for i in 0..n {
        let delay = if typed { 40 * i as u32 } else { 0 };
        meas.push(rig.transfer(&format!("Mic {}", i + 1), i as u16 + 1, delay)?);
    }
    rig.cli.call(Command::PlanSave {
        plan: ac2_proto::samples::plan(),
    })?;
    let points = (0..n)
        .map(|i| WalkPointSpec {
            label: format!("P{}", i + 1),
            at: [4.0 + 1.5 * i as f64, 12.0, 1.2],
        })
        .collect();
    let ReplyBody::Walk(w) = rig.cli.call(Command::WalkNew(WalkNewArgs {
        name: "Mains".into(),
        plan: "Hall".into(),
        kind: WalkKind::LiveTransfer,
        meas,
        points,
    }))?
    else {
        return Err("no walk".into());
    };
    rig.wait(Duration::from_millis(5000));
    let r = rig
        .cli
        .call(Command::WalkCapture(WalkCaptureArgs { walk: w.id }))?;
    let ReplyBody::Walk(w) = r else {
        return Err("no walk".into());
    };
    let average = w.average.ok_or("no average")?;
    rig.d.until("the average", |s| s.meas(average).is_some())?;
    let pane = rig.show(average);
    let view = rig.d.st.layout.view_mut(pane).ok_or("no pane")?;
    view.modes.transfer = TransferView::Magnitude;
    rig.wait(Duration::from_millis(1500));

    let power = levels.iter().map(|l| 10f64.powf(l / 10.0)).sum::<f64>() / n as f64;
    let want = 10.0 * power.log10();
    for hz in [200.0, 1000.0, 5000.0, FS / 4.0] {
        rig.d.st.view.cursor_hz = Some(hz);
        let s = ac2_ui::scenes::transfer(&rig.d.st, pane, &Theme::dark(), SIZE, now());
        let c = s.cursor.as_ref().ok_or("no cursor")?;
        let row = c.rows.first().ok_or("no row")?;
        let is = number(&row.magnitude).ok_or("no level")?;
        assert!(
            (is - want).abs() <= TOLERANCE_DB,
            "{hz} Hz: {} reads {}, the positions average {want:.2}",
            row.name,
            row.magnitude
        );
        let m = s.panes.iter().find(|p| p.kind == TfPaneKind::Magnitude);
        let y = m.ok_or("no magnitude")?.y_axis.mapping;
        let x = s.x_axis.mapping.to_px(c.freq_hz);
        let (_, bands) = drawn_at(&s.scene, &y, x);
        let [(lo, hi)] = bands.as_slice() else {
            return Err(format!("{hz} Hz: one band: {bands:?}").into());
        };
        assert!(
            (lo - band.0).abs() <= TOLERANCE_DB && (hi - band.1).abs() <= TOLERANCE_DB,
            "{hz} Hz: band {lo:.2} … {hi:.2}, the positions {band:?}"
        );
        let texts = scene_texts(&s.scene);
        let legend = s.legend.iter().any(|l| l.tags.iter().any(|t| t == range));
        assert!(legend, "no {range} in {texts:?}");
    }
    Ok(())
}

#[test]
fn slow_a_walk_of_four_reads_its_power_average_and_whole_range() -> R {
    let levels = [0.0, -3.0, -9.0, -14.0];
    walked(&levels, "range of 4 positions", (-14.0, 0.0), false)
}

/// From six positions on the band leaves out the stray seats: the 10th to the 90th
/// percentile.
#[test]
fn slow_a_walk_of_seven_reads_its_percentiles() -> R {
    let levels = [0.0, -2.0, -3.0, -5.0, -6.0, -8.0, -20.0];
    let band = (percentile(&levels, 0.1), percentile(&levels, 0.9));
    walked(&levels, "10–90 % of 7 positions", band, false)
}

/// A delay typed right before the walk is the arrival, not an offset added to it: doubled, it
/// would leave the highs low.
#[test]
fn slow_a_walk_with_typed_delays_reads_the_same() -> R {
    let levels = [0.0, -3.0, -9.0, -14.0];
    walked(&levels, "range of 4 positions", (-14.0, 0.0), true)
}
