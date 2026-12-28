//! What the 3D spectrograph says about a tone that was loud for a known time: its level as
//! the cursor reads it and as its spikes are high, its frequency along the floor, and when
//! it was loud along the floor's depth.

use super::harness::R;
use super::truth_rig::{Rig, cable, now, number, sine};
use ac2_proto::model::{MeasKind, SpecResolution, SpectrumConfig};
use ac2_scene::primitives::{SkylineTier, Viewport};
use ac2_scene::spectrograph_3d::{
    FLOOR_DEPTH, FLOOR_HALF_W, LabelAxis, MAX_HEIGHT, Spectrograph3dScene,
};
use ac2_scene::theme::Theme;
use ac2_scene::view::SpectrumMode;
use ac2_ui::scenes::PaneSkylines;
use ac2_ui::state::PaneId;
use std::time::{Duration, Instant};

/// Half a digit, and as much for the correction of a tone between two bins.
const TOLERANCE_DB: f64 = 0.1;
/// A window of 85 ms, short beside the seconds between the levels.
const FFT: u32 = 4096;
/// The command's way to the sound, and the newest row's behind the clock, s.
const WAY_S: f64 = 0.1;

fn scene(rig: &Rig, pane: PaneId, kept: &mut PaneSkylines) -> Spectrograph3dScene {
    ac2_ui::scenes::spectrograph_3d(
        &rig.d.st,
        pane,
        kept,
        (SkylineTier::Full, false),
        (1.0, None),
        &Theme::dark(),
        Viewport::new(1600.0, 900.0),
        now(),
    )
}

/// Where the point `p` of the box is on screen.
fn on_screen(s: &Spectrograph3dScene, p: [f64; 3]) -> R<[f32; 2]> {
    let [x, y] = s.view_proj.ndc(p).ok_or("behind the eye")?;
    Ok([
        s.plot.x + ((x + 1.0) / 2.0) as f32 * s.plot.w,
        s.plot.y + ((1.0 - y) / 2.0) as f32 * s.plot.h,
    ])
}

#[test]
fn slow_a_tones_spikes_stand_at_its_level_frequency_and_time() -> R {
    const F: f64 = 1000.0;
    const SPAN_S: u32 = 30;
    let mut rig = Rig::new(2, vec![cable(0, 1.0), cable(1, 0.5)], 1e-5)?;
    let mut config = SpectrumConfig::on_input(1);
    config.display.spectrograph_span_s = SPAN_S;
    config.resolution = SpecResolution::Fixed { fft_len: FFT };
    let id = rig.measure("House", MeasKind::Spectrum { config }, true)?;
    let pane = rig.show(id);
    rig.d.key("G");
    rig.d.key("G");
    assert_eq!(
        rig.d.st.pane_modes(pane).spectrum,
        SpectrumMode::Spectrograph3d
    );

    let half = 20.0 * 0.5f64.log10();
    let (loud, quiet) = (-20.0 + half, -40.0 + half);
    let lease = rig.cli.lease(sine(F, -40.0))?;
    rig.wait(Duration::from_millis(3000));
    rig.cli.block_on(lease.settings(sine(F, -20.0)))?;
    let up = Instant::now();
    rig.wait(Duration::from_millis(3000));
    rig.cli.block_on(lease.settings(sine(F, -40.0)))?;
    let down = Instant::now();
    rig.wait(Duration::from_millis(3000));
    let (up, down) = (up.elapsed().as_secs_f64(), down.elapsed().as_secs_f64());

    let mut kept = PaneSkylines::default();
    let s = scene(&rig, pane, &mut kept);
    let picture = s
        .scene
        .layers
        .iter()
        .flat_map(|l| &l.skylines)
        .next()
        .ok_or("no picture")?
        .clone();
    let row_s = kept.own.row_s();
    let depth_s = row_s * f64::from(picture.rows);

    // The cursor: the level where it is put, and how long ago that was.
    let end = kept.own.newest_end_s().ok_or("no frames")?;
    rig.d.st.view.cursor_hz = Some(F);
    let (lo, hi) = kept.own.span_hz().ok_or("no span")?;
    let [bottom, top] = s.pick.ok_or("no picture")?.range;
    let pitch = 2.0 * FLOOR_HALF_W / f64::from(picture.cols);
    for (before, want) in [
        (0.5, quiet),
        (down - 0.7, quiet),
        (f64::midpoint(up, down), loud),
        (up + 0.7, quiet),
    ] {
        rig.d.st.view.spectrum.spectrograph.cursor_at_s = Some(end - before);
        let s = scene(&rig, pane, &mut kept);
        let c = s.cursor.as_ref().ok_or("no cursor")?;
        let text = &c.lines[1];
        let (ago, level) = text.split_once(" ago").ok_or("no age")?;
        let (ago, level) = (number(ago), number(level.trim_start()));
        assert!(
            level.is_some_and(|v| (v - want).abs() <= TOLERANCE_DB),
            "{before:.2} s back: {text}, the tone was {want:.2}"
        );
        assert!(ago.is_some_and(|v| (v - before).abs() <= 0.06), "{text}");

        // Its spike's tip is where that level, frequency and age are in the box: within a
        // column of the frequency, a row and the scatter in it of the age.
        let tip = c.tip.ok_or("no spike")?;
        let x = -FLOOR_HALF_W + 2.0 * FLOOR_HALF_W * (F / lo).ln() / (hi / lo).ln();
        let y = MAX_HEIGHT * (want - bottom) / (top - bottom);
        let z = FLOOR_DEPTH * before / depth_s;
        let row = FLOOR_DEPTH / f64::from(picture.rows);
        let at = on_screen(&s, [x, y, z])?;
        let mut within = [1.0f32; 2];
        for (dx, dz) in [(-1.0, -1.35), (-1.0, 1.35), (1.0, -1.35), (1.0, 1.35)] {
            let q = on_screen(&s, [x + dx * pitch, y, (z + dz * row).max(0.0)])?;
            within = [0, 1].map(|i| within[i].max((q[i] - at[i]).abs() + 1.0));
        }
        println!("{before:.2} s back: the tip at {tip:?}, the tone's place {at:?} ± {within:?}");
        assert!(
            (0..2).all(|i| (tip[i] - at[i]).abs() <= within[i]),
            "{before:.2} s back: the tip stands at {tip:?}, the tone at {at:?} ± {within:?}"
        );
    }

    // The axes name those places: each number stands at its own.
    let side = if s.time_right {
        FLOOR_HALF_W
    } else {
        -FLOOR_HALF_W
    };
    let mut named = [0; 3];
    for l in &s.labels {
        let Some(v) = number(l.text.trim_end_matches(" s")) else {
            continue;
        };
        let v = if l.text.ends_with('k') { v * 1000.0 } else { v };
        let (k, p, axis) = match l.axis {
            LabelAxis::Time => (0, [side, 0.0, FLOOR_DEPTH * -v / depth_s], 1),
            LabelAxis::Level => (
                1,
                [side, MAX_HEIGHT * (v - bottom) / (top - bottom), 0.0],
                1,
            ),
            LabelAxis::Frequency => {
                let x = 2.0 * (v / lo).ln() / (hi / lo).ln() - 1.0;
                (2, [FLOOR_HALF_W * x, 0.0, 0.0], 0)
            }
            LabelAxis::Unit => continue,
        };
        named[k] += 1;
        let at = on_screen(&s, p)?;
        assert!(
            (l.pos[axis] - at[axis]).abs() <= 1.0,
            "{} stands at {:?}, its place is {at:?}",
            l.text,
            l.pos
        );
    }
    assert!(named.iter().all(|n| *n >= 2), "{named:?}: {:?}", s.labels);

    // The spikes themselves, as the renderer stands them (`z = (j + phase) · depth / rows`):
    // the highest of each row is in the tone's column, and the loud ones run from the step
    // up to the step down.
    let column = ((F / lo).ln() / (hi / lo).ln() * f64::from(picture.cols)) as usize;
    let (mut loud_ago, mut loud_levels) = (Vec::new(), Vec::new());
    for j in 0..picture.rows {
        let ring = (picture.newest + picture.rows - j) % picture.rows;
        let Some(row) = &picture.data[ring as usize] else {
            continue;
        };
        let (i, v) = row.iter().enumerate().filter(|(_, v)| v.is_finite()).fold(
            (0, f32::NEG_INFINITY),
            |a, (i, v)| if *v > a.1 { (i, *v) } else { a },
        );
        if f64::from(v) < quiet - 1.0 {
            continue;
        }
        assert!(
            i.abs_diff(column) <= 1,
            "row {j}: the tone in column {i}, not {column}"
        );
        if f64::from(v) > f64::midpoint(loud, quiet) {
            loud_ago.push((f64::from(j) + f64::from(picture.phase)) * row_s);
            loud_levels.push(f64::from(v));
        }
    }
    let (first, last) = (
        *loud_ago.last().ok_or("no loud row")?,
        *loud_ago.first().ok_or("no loud row")?,
    );
    // All but the rows the steps fall in hold the loud tone alone.
    let whole = loud_levels
        .get(1..loud_levels.len() - 1)
        .ok_or("no whole row")?;
    assert!(
        whole.len() > 5 && whole.iter().all(|v| (v - loud).abs() <= TOLERANCE_DB),
        "{whole:?}, the tone was {loud:.2}"
    );
    println!(
        "rows of {row_s:.3} s: up at {first:.2}, was {up:.2}; down at {last:.2}, was {down:.2}"
    );
    for (what, drawn, was) in [("up", first, up), ("down", last, down)] {
        assert!(
            (drawn - was).abs() <= row_s + f64::from(FFT) / 48_000.0 / 4.0 + WAY_S,
            "the step {what} stands {drawn:.2} s back, it was {was:.2} s ago"
        );
    }
    Ok(())
}
