//! What the spectrograph says about a tone whose level was stepped at a known moment: how
//! loud it was before and after, when it changed, and where on the frequency axis it is.

use super::harness::R;
use super::truth_rig::{FS, Rig, cable, now, number, sine};
use ac2_proto::model::{MeasKind, SpecResolution, SpectrumConfig};
use ac2_scene::primitives::{HeatmapAxes, Viewport};
use ac2_scene::spectrograph::SpectrographScene;
use ac2_scene::theme::Theme;
use ac2_scene::view::SpectrumMode;
use ac2_ui::state::PaneId;
use std::time::{Duration, Instant};

/// Half a digit, and as much for the correction of a tone between two bins.
const LEVEL_TOLERANCE_DB: f64 = 0.1;

/// A window of 85 ms, short beside the seconds between the levels, so the picture's time can
/// be checked: a row shows what its whole window held.
const FFT: u32 = 4096;

fn scene(rig: &Rig, pane: PaneId) -> SpectrographScene {
    let size = Viewport::new(1600.0, 900.0);
    ac2_ui::scenes::spectrograph(&rig.d.st, pane, &Theme::dark(), size, now())
}

/// The cursor put on the picture at `hz`, `before_s` back from the newest frame: how long
/// ago it says that is, the level it reads, its whole text.
fn read(rig: &mut Rig, pane: PaneId, hz: f64, before_s: f64) -> R<(f64, f64, String)> {
    let id = rig.d.st.pane_meas(pane).ok_or("the measurement")?.id;
    let history = rig.d.st.rig.folded.spectrographs.get(&id);
    let end = history
        .and_then(ac2_scene::spectrograph::SpectrographHistory::newest_end_s)
        .ok_or("no history")?;
    rig.d.st.view.cursor_hz = Some(hz);
    rig.d.st.view.spectrum.spectrograph.cursor_at_s = Some(end - before_s);
    let s = scene(rig, pane);
    let c = s.cursor.ok_or("no cursor")?;
    let [_, row] = c.lines.as_slice() else {
        return Err(format!("the cursor's lines: {:?}", c.lines).into());
    };
    let (ago, level) = row.split_once(" ago").ok_or("no age")?;
    Ok((
        number(ago).ok_or("no age")?,
        number(level.trim_start()).ok_or_else(|| format!("no level in {row}"))?,
        row.clone(),
    ))
}

#[test]
fn slow_a_stepped_tone_reads_its_levels_when_they_were() -> R {
    const F: f64 = 1000.0;
    let mut rig = Rig::new(2, vec![cable(0, 1.0), cable(1, 0.5)], 1e-5)?;
    let mut config = SpectrumConfig::on_input(1);
    config.display.spectrograph_span_s = 10;
    config.resolution = SpecResolution::Fixed { fft_len: FFT };
    let id = rig.measure("House", MeasKind::Spectrum { config }, true)?;
    let pane = rig.show(id);
    rig.d.key("G");
    assert_eq!(
        rig.d.st.pane_modes(pane).spectrum,
        SpectrumMode::Spectrograph
    );

    let (loud, quiet) = (-20.0 + 20.0 * 0.5f64.log10(), -40.0 + 20.0 * 0.5f64.log10());
    let lease = rig.cli.lease(sine(F, -20.0))?;
    rig.wait(Duration::from_millis(3000));
    rig.cli.block_on(lease.settings(sine(F, -40.0)))?;
    let stepped = Instant::now();
    rig.wait(Duration::from_millis(3000));
    let since = stepped.elapsed().as_secs_f64();

    // Well clear of the step on either side, the level is the tone's.
    for (before, want) in [(0.5, quiet), (since - 1.0, quiet), (since + 1.0, loud)] {
        let (ago, level, text) = read(&mut rig, pane, F, before)?;
        assert!(
            (level - want).abs() <= LEVEL_TOLERANCE_DB,
            "{before:.2} s back: {text}, the tone was {want:.2}"
        );
        assert!(text.ends_with(" dBFS (tone)"), "{text}");
        assert!((ago - before).abs() <= 0.06, "{before:.2} s back: {text}");
    }

    // The step stands where it happened: the level crosses half way within a window of it,
    // read in steps of 0.05 s; the sound trails the command, and the newest row the clock,
    // by a few blocks and a publishing interval, 0.1 s between them.
    let half = f64::midpoint(loud, quiet);
    let mut crossed = None;
    let mut before = 0.0;
    while before < 6.0 {
        if read(&mut rig, pane, F, before)?.1 > half {
            crossed = Some(before);
            break;
        }
        before += 0.05;
    }
    let crossed = crossed.ok_or("the louder tone is not in the picture")?;
    assert!(
        (crossed - since).abs() <= f64::from(FFT) / FS + 0.05 + 0.1,
        "the step shows {crossed:.2} s back, it was {since:.2} s ago"
    );

    // The picture: the time axis runs from now at the top to its span at the bottom, and the
    // brightest cell of the newest rows is at the tone's frequency on the axis, one cell and
    // one analysis bin of it.
    let s = scene(&rig, pane);
    assert_eq!(s.time_axis.mapping.to_px(0.0), s.plot.y);
    assert_eq!(s.time_axis.mapping.to_px(10.0), s.plot.bottom());
    assert!(
        s.caption.starts_with("Input 2 · last 10 s · dBFS (tone)"),
        "{}",
        s.caption
    );
    assert_eq!(s.legend_shown, ["House"]);
    let picture = s
        .scene
        .layers
        .iter()
        .flat_map(|l| &l.heatmaps)
        .find(|h| h.axes == HeatmapAxes::TimeUp)
        .ok_or("no picture")?;
    let cells = picture.rows as f32;
    let mut held = 0;
    for column in picture.data.iter().flatten() {
        let (row, level) = column
            .iter()
            .enumerate()
            .filter(|(_, v)| v.is_finite())
            .max_by(|a, b| a.1.total_cmp(b.1))
            .ok_or("an empty column")?;
        // Before the tone began there is only the noise.
        if f64::from(*level) < quiet - 1.0 {
            continue;
        }
        held += 1;
        let x = picture.rect.x + picture.rect.w * (row as f32 + 0.5) / cells;
        let apart = (x - s.x_axis.mapping.to_px(F)).abs();
        let bin = s.x_axis.mapping.to_px(F + FS / f64::from(FFT)) - s.x_axis.mapping.to_px(F);
        assert!(
            apart <= picture.rect.w / cells + bin,
            "the tone is drawn {apart} px from {F} Hz"
        );
    }
    assert!(held > 100, "{held} columns hold the tone");
    Ok(())
}
