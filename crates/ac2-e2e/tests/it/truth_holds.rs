//! Peak hold and the min / max band over a known rise and fall: the hold stands at the
//! highest level there was, the band between the lowest and the highest, the curve at the
//! level there is; a reset starts them over from there.

use super::harness::R;
use super::truth_rig::{FS, Rig, cable, drawn_at, now, sine};
use ac2_audio::fake::FakePath;
use ac2_proto::model::{
    BandFraction, MeasKind, PeakMode, RtaConfig, SpecAveraging, SpecLevel, SpecResolution,
    SpectrumConfig, SpectrumDisplay, SpectrumStyle, TfAveraging, TransferConfig, Window,
};
use ac2_scene::primitives::Viewport;
use ac2_scene::tf::TfPaneKind;
use ac2_scene::theme::Theme;
use ac2_ui::state::{PaneId, TransferView};
use std::time::Duration;

const SIZE: Viewport = Viewport::new(1600.0, 900.0);
const TOLERANCE_DB: f64 = 0.1;
const N: u32 = 8192;
/// A bin of the FFT, inside a third octave.
const TONE_HZ: f64 = 171.0 * FS / N as f64;

/// What `pane` draws at the tone: curves top to bottom, band edges.
type Drawn = (Vec<f64>, Vec<(f64, f64)>);

fn level_pane(rig: &Rig, pane: PaneId) -> R<Drawn> {
    let s = ac2_ui::scenes::spectrum(&rig.d.st, pane, &Theme::dark(), SIZE, now());
    let x = s.x_axis.mapping.to_px(TONE_HZ);
    Ok(drawn_at(&s.scene, &s.y_axis.mapping, x))
}

/// An RTA draws a band at its middle.
fn rta_pane(rig: &Rig, pane: PaneId) -> R<Drawn> {
    let s = ac2_ui::scenes::spectrum(&rig.d.st, pane, &Theme::dark(), SIZE, now());
    let x = s.x_axis.mapping.to_px(1000.0);
    Ok(drawn_at(&s.scene, &s.y_axis.mapping, x))
}

fn transfer_pane(rig: &Rig, pane: PaneId) -> R<Drawn> {
    let s = ac2_ui::scenes::transfer(&rig.d.st, pane, &Theme::dark(), SIZE, now());
    let m = s.panes.iter().find(|p| p.kind == TfPaneKind::Magnitude);
    let y = m.ok_or("no magnitude")?.y_axis.mapping;
    let x = s.x_axis.mapping.to_px(1000.0);
    Ok(drawn_at(&s.scene, &y, x))
}

#[track_caller]
fn stands(what: &str, (curves, bands): &Drawn, now: f64, low: f64, high: f64) {
    let near = |a: f64, b: f64| (a - b).abs() <= TOLERANCE_DB;
    let [hold, curve] = curves.as_slice() else {
        panic!("{what}: a hold and a curve: {curves:?}");
    };
    let [(lo, hi)] = bands.as_slice() else {
        panic!("{what}: one band: {bands:?}");
    };
    assert!(
        near(*hold, high) && near(*curve, now) && near(*lo, low) && near(*hi, high),
        "{what}: hold {hold:.2}, curve {curve:.2}, band {lo:.2} … {hi:.2}; it is at {now:.2}, \
         was {low:.2} … {high:.2}"
    );
}

/// What each view reads of a tone at `dbfs`.
type Law = fn(f64) -> f64;

/// Peak hold and min / max switched on over each view with the tone at the first level, then
/// the tone taken through the others and the view read; a reset, and it is read again.
fn rise_and_fall(rig: &mut Rig, levels: &[f64], panes: &[(&str, PaneId, Read, Law)]) -> R {
    let lease = rig.cli.lease(sine(TONE_HZ, levels[0]))?;
    rig.wait(Duration::from_millis(2000));
    for (_, pane, ..) in panes {
        rig.d.st.layout.focus = *pane;
        rig.d.key("M");
        // Whatever was held of the start goes.
        rig.d.key("R");
    }
    rig.wait(Duration::from_millis(1500));
    let mut seen: Vec<f64> = Vec::new();
    for &level in levels {
        rig.cli.block_on(lease.settings(sine(TONE_HZ, level)))?;
        rig.wait(Duration::from_millis(1500));
        seen.push(level);
        for (what, pane, read, law) in panes {
            let was = seen.iter().map(|l| law(*l));
            let low = was.clone().fold(f64::INFINITY, f64::min);
            let high = was.fold(f64::NEG_INFINITY, f64::max);
            let what = format!("{what} at {level} dBFS");
            stands(&what, &read(rig, *pane)?, law(level), low, high);
        }
    }
    let last = *levels.last().ok_or("no levels")?;
    for (what, pane, read, law) in panes {
        rig.d.st.layout.focus = *pane;
        rig.d.key("R");
        rig.wait(Duration::from_millis(1500));
        let at = law(last);
        stands(&format!("{what} reset"), &read(rig, *pane)?, at, at, at);
    }
    Ok(())
}

type Read = fn(&Rig, PaneId) -> R<Drawn>;

#[test]
fn slow_the_holds_of_a_level_stand_where_it_has_been() -> R {
    let mut rig = Rig::new(2, vec![cable(0, 1.0), cable(1, 0.5)], 1e-6)?;
    let display = SpectrumDisplay {
        peak: PeakMode::Hold,
        style: SpectrumStyle::Line,
        ..Default::default()
    };
    let config = SpectrumConfig {
        input: 1,
        resolution: SpecResolution::Fixed { fft_len: N },
        window: Window::Hann,
        averaging: SpecAveraging::Fifo { frames: 4 },
        smoothing: None,
        level: SpecLevel::Tone,
        display,
    };
    let spec = rig.measure("Lines", MeasKind::Spectrum { config }, true)?;
    let spec = rig.show(spec);
    let mut config = RtaConfig::on_input(1, BandFraction::Third);
    config.averaging = SpecAveraging::Fifo { frames: 10 };
    config.display = display;
    let rta = rig.measure("Bands", MeasKind::Rta { config }, true)?;
    let rta = rig.show(rta);
    let law: Law = |l| l + 20.0 * 0.5f64.log10();
    rise_and_fall(
        &mut rig,
        &[-30.0, -20.0, -26.0, -40.0, -35.0],
        &[
            ("spectrum", spec, level_pane, law),
            ("RTA", rta, rta_pane, law),
        ],
    )
}

/// The path expands: `x + 8·x³` has `1 + ¾·8·A²` the gain for a sine of peak `A`, so its
/// transfer at the tone rises and falls with the level by a known amount.
#[test]
fn slow_the_holds_of_a_transfer_stand_where_it_has_been() -> R {
    const C3: f64 = 8.0;
    let paths = vec![
        cable(0, 1.0),
        FakePath {
            nonlinearity: vec![0.0, C3],
            ..cable(1, 0.5)
        },
    ];
    let mut rig = Rig::new(2, paths, 1e-6)?;
    let config = TransferConfig {
        averaging: TfAveraging::Fifo { blocks: 4 },
        peak: PeakMode::Hold,
        ..TransferConfig::with_inputs(0, 1)
    };
    let id = rig.measure("Path", MeasKind::Transfer { config }, true)?;
    let pane = rig.show(id);
    let view = rig.d.st.layout.view_mut(pane).ok_or("no pane")?;
    view.modes.transfer = TransferView::Magnitude;
    let law: Law = |l| {
        let a2 = 10f64.powf(l / 10.0);
        20.0 * (0.5 * (1.0 + 0.75 * C3 * a2)).log10()
    };
    rise_and_fall(
        &mut rig,
        &[-20.0, -12.0, -16.0, -30.0, -24.0],
        &[("transfer", pane, transfer_pane, law)],
    )
}
