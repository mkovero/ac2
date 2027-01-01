//! What a live RTA says about signals whose band levels follow from their definition: a
//! tone's whole power in its band, less the band weighting there, and white noise's density
//! times the band's width.

use super::harness::R;
use super::truth_rig::{FS, Rig, cable, now, number, sine, weighting_db};
use ac2_proto::model::{
    BandFraction, GeneratorSettings, MeasKind, RtaConfig, Signal, SpecAveraging, Weighting,
};
use ac2_proto::units::MeasId;
use ac2_scene::primitives::Viewport;
use ac2_scene::spectrum::SpectrumScene;
use ac2_scene::theme::Theme;
use ac2_ui::state::PaneId;
use std::time::Duration;

/// Half a digit of a level written to 0.1 dB, and as much for the band's own reading of a
/// tone at its centre: the band filters are flat there and the tone is steady.
const TONE_TOLERANCE_DB: f64 = 0.1;

fn rta(rig: &mut Rig, name: &str, weighting: Weighting, frames: u32) -> R<(MeasId, PaneId)> {
    let mut config = RtaConfig::on_input(1, BandFraction::Third);
    config.weighting = weighting;
    config.averaging = SpecAveraging::Fifo { frames };
    let id = rig.measure(name, MeasKind::Rta { config }, true)?;
    let pane = rig.show(id);
    Ok((id, pane))
}

/// The pane with its cursor at `hz`.
fn at(rig: &mut Rig, pane: PaneId, hz: f64) -> SpectrumScene {
    rig.d.st.view.cursor_hz = Some(hz);
    let size = Viewport::new(1600.0, 900.0);
    ac2_ui::scenes::spectrum(&rig.d.st, pane, &Theme::dark(), size, now())
}

/// The cursor row of the only curve: its name, its level, the row's text.
fn cursor(s: &SpectrumScene) -> R<(String, f64, String)> {
    let rows = &s.cursor.as_ref().ok_or("no cursor")?.rows;
    let [(name, text)] = rows.as_slice() else {
        return Err(format!("one curve, one row: {rows:?}").into());
    };
    let v = number(text).ok_or_else(|| format!("no level in {text}"))?;
    Ok((name.clone(), v, text.clone()))
}

/// The tops of the bars standing on the plot's bottom, each with its left and right edge.
fn bars(s: &SpectrumScene) -> Vec<(f32, f32, f32)> {
    let bottom = s.y_axis.mapping.px_lo;
    // The plot's background and frame are as wide as the plot; a band is a narrow part of it.
    let plot_w = s.x_axis.mapping.px_hi - s.x_axis.mapping.px_lo;
    s.scene
        .layers
        .iter()
        .flat_map(|l| &l.rects)
        .map(|r| r.rect)
        .filter(|r| (r.y + r.h - bottom).abs() < 0.5 && r.w > 10.0 && r.w < plot_w / 5.0)
        .map(|r| (r.x, r.x + r.w, r.y))
        .collect()
}

/// A tone in the middle of a band puts all its power there. The band reads the tone's level
/// plus the weighting's gain at that frequency; Z is no weighting, and every curve says which
/// it has. At 1 kHz the three agree; at 100 Hz A takes 19.1 dB and C 0.3 dB.
#[test]
fn a_tone_reads_its_weighted_level_in_its_band() -> R {
    let mut rig = Rig::new(2, vec![cable(0, 1.0), cable(1, 0.5)], 1e-5)?;
    let through = 20.0 * 0.5f64.log10();
    // The tone first: a pane frames its level axis for what it opens on.
    let lease = rig.cli.lease(sine(1000.0, -20.0))?;
    rig.wait(Duration::from_millis(500));
    let mut panes = Vec::new();
    for (name, w, caption) in [
        ("House Z", Weighting::Z, "1/3 oct · Z (unweighted)"),
        ("House A", Weighting::A, "1/3 oct · A-weighted"),
        ("House C", Weighting::C, "1/3 oct · C-weighted"),
    ] {
        panes.push((name, w, caption, rta(&mut rig, name, w, 30)?.1));
    }
    for hz in [1000.0, 100.0] {
        rig.cli.block_on(lease.settings(sine(hz, -20.0)))?;
        // The 30 frames averaged are half a second; the rest is the window filling.
        rig.wait(Duration::from_millis(1500));
        let (a, c) = weighting_db(hz);
        for &(name, w, caption, pane) in &panes {
            let gain = match w {
                Weighting::Z => 0.0,
                Weighting::A => a,
                Weighting::C => c,
            };
            let want = -20.0 + through + gain;
            let s = at(&mut rig, pane, hz);
            let (row, level, text) = cursor(&s)?;
            assert_eq!(row, name);
            assert!(
                (level - want).abs() <= TONE_TOLERANCE_DB,
                "{name} at {hz} Hz: {text}, the tone is {want:.2}"
            );
            // A band holds a power, and says so; the weighting is in the caption.
            assert!(text.ends_with(" dBFS (band)"), "{text}");
            assert_eq!(s.unit, "dBFS (band)");
            assert_eq!(s.caption, format!("Input 2 · {caption}"));

            // The picture says the same: the tallest bar is the tone's band, its top at the
            // level on the axis.
            let x = s.x_axis.mapping.to_px(hz);
            let bars = bars(&s);
            let top = bars
                .iter()
                .copied()
                .min_by(|a, b| a.2.total_cmp(&b.2))
                .ok_or("no bars")?;
            assert!(top.0 <= x && x <= top.1, "{name} {hz} Hz: {top:?}, x {x}");
            let drawn = s.y_axis.mapping.from_px(top.2);
            assert!(
                (drawn - want).abs() <= TONE_TOLERANCE_DB,
                "{name} at {hz} Hz drawn at {drawn:.2}, the tone is {want:.2}"
            );
        }
    }
    Ok(())
}

/// The band nominally 20 Hz has its centre at 19.95 Hz and runs from 17.8 to 22.4 Hz: a
/// measurement from 20 Hz up has it, its bar stands at the axis's left end, and the cursor
/// on it reads it and not the 25 Hz band beside it.
#[test]
fn the_20_hz_band_is_drawn_and_read() -> R {
    let mut rig = Rig::new(2, vec![cable(0, 1.0), cable(1, 1.0)], 1e-5)?;
    let centre = 1000.0 * 10f64.powf(-1.7);
    let _lease = rig.cli.lease(sine(centre, -20.0))?;
    rig.wait(Duration::from_millis(500));
    let mut config = RtaConfig::on_input(1, BandFraction::Third);
    config.averaging = SpecAveraging::Fifo { frames: 60 };
    let id = rig.measure("Sub", MeasKind::Rta { config }, true)?;
    rig.wait(Duration::from_millis(2500));
    // The band full first: a pane frames its level axis for what it opens on.
    let pane = rig.show(id);
    // Less 30 dB and more one band up: third-order filters, a tone a whole band away.
    let beside = -20.0 + 10.0 * share(centre, 1000.0 * 10f64.powf(-1.6)).log10();
    for (hz, want) in [(20.1, -20.0), (21.0, -20.0), (22.3, -20.0), (22.6, beside)] {
        let s = at(&mut rig, pane, hz);
        let (_, level, text) = cursor(&s)?;
        assert!(
            (level - want).abs() <= 0.35,
            "{hz} Hz: {text}, want {want:.2}"
        );
        let x = s.x_axis.mapping.to_px(hz);
        let bar = bars(&s).into_iter().find(|b| b.0 <= x && x <= b.1);
        let drawn = s.y_axis.mapping.from_px(bar.ok_or("no bar")?.2);
        assert!(
            (drawn - level).abs() <= 0.06,
            "{hz} Hz: {text}, bar {drawn:.2}"
        );
    }
    Ok(())
}

/// White Gaussian noise of RMS σ has the power 2σ² re a full-scale sine's, spread evenly up
/// to half the sample rate: a third-octave band holds its width's share of it, 10 dB more a
/// decade up. Bands an octave and more apart, so no two readings share a fluctuation.
#[test]
fn slow_white_noise_reads_its_density_times_each_band() -> R {
    const SIGMA: f64 = 0.01;
    // Frames come 60 a second.
    const FRAMES: u32 = 240;
    let mut rig = Rig::new(2, vec![cable(0, 1.0)], SIGMA as f32)?;
    let (_, pane) = rta(&mut rig, "Noise", Weighting::Z, FRAMES)?;
    rig.wait(Duration::from_millis(5500));
    // A band is 10^(±1/20) around its centre (IEC 61260-1, base ten).
    let half = 10f64.powf(0.05);
    for centre in [
        10f64.powf(2.7),
        1000.0,
        10f64.powf(3.3),
        10f64.powf(3.6),
        10_000.0,
    ] {
        let width = centre * (half - 1.0 / half);
        let want = 10.0 * (2.0 * SIGMA * SIGMA * width / (FS / 2.0)).log10();
        // The power of a band B wide averaged over T has a relative deviation of 1/√(BT);
        // four of them, and half a digit.
        let bt = width * f64::from(FRAMES) / 60.0;
        let tolerance = 4.0 * 10.0 / std::f64::consts::LN_10 / bt.sqrt() + 0.05;
        let s = at(&mut rig, pane, centre);
        let (_, level, text) = cursor(&s)?;
        assert!(
            (level - want).abs() <= tolerance,
            "{centre:.0} Hz: {text}, the noise there is {want:.2} ± {tolerance:.2}"
        );
    }
    Ok(())
}

/// Third-octave bands from `lo` to `hi` by their number re 1 kHz: centre and level read.
fn bands(rig: &mut Rig, pane: PaneId, lo: i32, hi: i32) -> R<Vec<(f64, f64)>> {
    let mut v = Vec::new();
    for k in lo..=hi {
        let centre = 1000.0 * 10f64.powf(f64::from(k) / 10.0);
        let s = at(rig, pane, centre);
        v.push((centre, cursor(&s)?.1));
    }
    Ok(v)
}

/// The powers of `bands` added, dB.
fn total(bands: &[(f64, f64)]) -> f64 {
    let p: f64 = bands.iter().map(|b| 10f64.powf(b.1 / 10.0)).sum();
    10.0 * p.log10()
}

/// The share of a tone at `hz` that the band about `centre` passes: a third-order
/// Butterworth band-pass, half the power on either edge (IEC 61260-1 puts the edges at
/// −3 dB), `1/(1 + x⁶)` with `x` the distance from the centre in half widths.
fn share(hz: f64, centre: f64) -> f64 {
    let r = hz / centre;
    let half = 10f64.powf(0.05);
    let x = (r - 1.0 / r) / (half - 1.0 / half);
    1.0 / (1.0 + x.powi(6))
}

/// A tone exactly on the edge between two bands puts half its power in each, and the bands
/// add up to the tone.
#[test]
fn slow_a_tone_on_a_band_edge_is_split_and_adds_up_to_itself() -> R {
    const LEVEL: f64 = -20.0;
    let mut rig = Rig::new(2, vec![cable(0, 1.0), cable(1, 1.0)], 1e-6)?;
    let lease = rig.cli.lease(sine(1000.0, LEVEL))?;
    rig.wait(Duration::from_millis(500));
    let (_, pane) = rta(&mut rig, "Edge", Weighting::Z, 30)?;
    for (hz, what) in [
        (1000.0, "a centre"),
        (1000.0 * 10f64.powf(0.05), "an edge"),
        (1000.0 * 10f64.powf(-0.95), "a low edge"),
        (1000.0 * 10f64.powf(0.75), "a high edge"),
    ] {
        rig.cli.block_on(lease.settings(sine(hz, LEVEL)))?;
        rig.wait(Duration::from_millis(2500));
        let v = bands(&mut rig, pane, -13, 12)?;
        let sum = total(&v);
        eprintln!("{what}, {hz:.1} Hz: total {sum:.2} dBFS");
        let mut want_sum = 0.0;
        for &(centre, is) in &v {
            let p = share(hz, centre);
            want_sum += p;
            let want = LEVEL + 10.0 * p.log10();
            // Further down a digital filter's skirts depart from the analog one's.
            let under = if want > LEVEL - 20.0 { 0.35 } else { 1.5 };
            if want > LEVEL - 35.0 {
                eprintln!("  {centre:.0} Hz reads {is}, {want:.2}");
                assert!(
                    (is - want).abs() <= under,
                    "{what}: {centre:.0} Hz: {is}, {want:.2}"
                );
            }
        }
        let want_sum = LEVEL + 10.0 * want_sum.log10();
        assert!(
            (sum - want_sum).abs() <= 0.1,
            "{what}: {sum:.2}, {want_sum:.2}"
        );
        assert!(
            (sum - LEVEL).abs() <= 0.2,
            "{what}: {sum:.2} for a tone of {LEVEL}"
        );
    }
    Ok(())
}

/// White noise added up over the bands is the noise's power between the first band's lower
/// edge and the last one's upper, and each band is its share. A third-order band passes
/// `(π/6)/sin(π/6)` of its nominal width: 0.2 dB more than an ideal one.
#[test]
fn slow_white_noise_adds_up_over_the_bands() -> R {
    const LEVEL: f64 = -20.0;
    // Frames come 60 a second.
    const FRAMES: u32 = 600;
    let mut rig = Rig::new(2, vec![cable(0, 1.0), cable(1, 1.0)], 1e-6)?;
    let _lease = rig.cli.lease(GeneratorSettings {
        signal: Signal::White,
        ..sine(1000.0, LEVEL)
    })?;
    rig.wait(Duration::from_millis(500));
    let (_, pane) = rta(&mut rig, "White", Weighting::Z, FRAMES)?;
    rig.wait(Duration::from_millis(11_500));
    // 125 Hz … 16 kHz.
    let v = bands(&mut rig, pane, -9, 12)?;
    let half = 10f64.powf(0.05);
    let nominal = |width: f64| LEVEL + 10.0 * (width / (FS / 2.0)).log10();
    let sixth = std::f64::consts::PI / 6.0;
    let wider = 10.0 * (sixth / sixth.sin()).log10();
    for &(centre, is) in &v {
        let width = centre * (half - 1.0 / half);
        let bt = width * f64::from(FRAMES) / 60.0;
        let tolerance = 4.0 * 10.0 / std::f64::consts::LN_10 / bt.sqrt() + 0.1;
        let over = is - nominal(width);
        eprintln!("{centre:.0} Hz reads {is}, {over:+.2} dB over its nominal width's");
        assert!(
            (over - wider).abs() <= tolerance,
            "{centre:.0} Hz: {over:+.2} dB"
        );
    }
    let (first, last) = (v[0].0, v[v.len() - 1].0);
    let sum = total(&v);
    let over = sum - nominal(last * half - first / half);
    eprintln!("total {sum:.2} dBFS, {over:+.2} dB over the noise there");
    assert!((over - wider).abs() <= 0.1, "{over:+.2} dB");
    Ok(())
}
