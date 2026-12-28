//! What the spectrograph says about a tone whose level was stepped at a known moment: how
//! loud it was before and after, when it changed, and where on the frequency axis it is.

use super::harness::R;
use super::truth_rig::{FS, Rig, cable, now, number, sine};
use ac2_proto::model::{
    GeneratorSettings, MeasKind, Resolution, Signal, SpecResolution, SpectrumConfig,
};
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

    // The step stands where it happened: the level in dB crosses half way within a quarter
    // window of it, read in steps of 0.05 s; the sound trails the command, and the newest
    // row the clock, by a few blocks and a publishing interval, 0.1 s between them.
    let half = f64::midpoint(loud, quiet);
    let mut crossed = None;
    // From the middle of the first window that is not yet complete.
    let mut before = f64::from(FFT) / FS;
    while before < 6.0 {
        if read(&mut rig, pane, F, before)?.1 > half {
            crossed = Some(before);
            break;
        }
        before += 0.05;
    }
    let crossed = crossed.ok_or("the louder tone is not in the picture")?;
    assert!(
        (crossed - since).abs() <= f64::from(FFT) / FS / 4.0 + 0.05 + 0.1,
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

/// A pane drawing `resolution` over ten seconds of input 2.
fn drawing(resolution: SpecResolution) -> R<(Rig, PaneId)> {
    let mut rig = Rig::new(2, vec![cable(0, 1.0), cable(1, 0.5)], 1e-6)?;
    // The time axis runs on the display's clock, as the app has it unless told otherwise.
    rig.d.st.prefs.spec_ease = true;
    let mut config = SpectrumConfig::on_input(1);
    config.display.spectrograph_span_s = 10;
    config.resolution = resolution;
    let id = rig.measure("House", MeasKind::Spectrum { config }, true)?;
    let pane = rig.show(id);
    rig.d.key("G");
    Ok((rig, pane))
}

/// The picture's levels at `hz`, newest first: how long ago each time row of it stands
/// (seconds from the top edge to its middle), and its level.
fn column(s: &SpectrographScene, hz: f64) -> R<Vec<(f64, f64)>> {
    let h = s
        .scene
        .layers
        .iter()
        .flat_map(|l| &l.heatmaps)
        .find(|h| h.axes == HeatmapAxes::TimeUp)
        .ok_or("no picture")?;
    let x = (s.x_axis.mapping.to_px(hz) - h.rect.x) / h.rect.w;
    let row = (x * h.rows as f32) as usize;
    let n = h.columns as usize;
    let span = s.time_axis.mapping.from_px(s.plot.bottom());
    Ok((0..n)
        .map(|back| {
            let at = (h.scroll as usize + n - 1 - back) % n;
            let level = h.data[at].as_ref().map_or(f32::NAN, |c| c[row]);
            let ago = (back as f64 + 0.5 + f64::from(h.lead)) * span / n as f64;
            (ago, f64::from(level))
        })
        .collect())
}

/// How long ago the picture has a tone falling from `loud` to `quiet`: where its amplitude
/// is half way. A symmetric window centred on the step holds as much of either, so there
/// the amplitude is the mean of the two (in dB it is not the mean of the levels).
fn stepped_ago(rows: &[(f64, f64)], loud: f64, quiet: f64) -> R<f64> {
    let a = |db: f64| 10f64.powf(db / 20.0);
    let half = 20.0 * f64::midpoint(a(loud), a(quiet)).log10();
    let i = rows
        .iter()
        .position(|r| r.1 > half)
        .ok_or("the louder tone is not in the picture")?;
    Ok(f64::midpoint(rows[i].0, rows[i.saturating_sub(1)].0))
}

/// How long ago the picture has a short sound: the middle of its power over time.
fn click_ago(rows: &[(f64, f64)]) -> f64 {
    let (sum, at) = rows
        .iter()
        .filter(|r| r.1.is_finite())
        .map(|&(ago, db)| (10f64.powf(db / 10.0), ago))
        .fold((0.0, 0.0), |(s, a), (p, ago)| (s + p, a + p * ago));
    at / sum
}

/// What the picture may be off by beside its rows, s: the command's way to the output, the
/// audio block it lands in and the newest frame's way to the screen, a few blocks each.
const WAY_S: f64 = 0.08;

/// A click and a level step stand where they happened, `ago` the seconds since: in the
/// picture and under the cursor. The picture is right to half the stretch a spectrum
/// stands for (`hop_s`), a row and [`WAY_S`]. Clicks are read at `clicks` Hz, which must
/// also agree among each other to `apart_s`.
fn stands_when_it_was(resolution: SpecResolution, hop_s: f64, clicks: &[f64], apart_s: f64) -> R {
    const F: f64 = 1500.0;
    let (mut rig, pane) = drawing(resolution)?;
    let within = hop_s / 2.0 + 1.0 / f64::from(ac2_scene::spectrograph::SLOTS_PER_S) + WAY_S;
    // A full window of silence first.
    rig.wait(Duration::from_millis(2500));

    let noise = GeneratorSettings {
        signal: Signal::White,
        ..sine(F, -20.0)
    };
    let lease = rig.cli.armed_lease(noise)?;
    let from = Instant::now();
    rig.cli.block_on(lease.fire())?;
    rig.wait(Duration::from_millis(20));
    rig.cli.block_on(lease.end())?;
    let to = Instant::now();
    rig.wait(Duration::from_millis(3000));
    let s = scene(&rig, pane);
    let since = f64::midpoint(from.elapsed().as_secs_f64(), to.elapsed().as_secs_f64());
    let mut shown = Vec::new();
    for &hz in clicks {
        let ago = click_ago(&column(&s, hz)?);
        assert!(
            (ago - since).abs() <= within,
            "the click shows {ago:.3} s back at {hz} Hz, it was {since:.3} s ago"
        );
        shown.push(ago);
    }
    let (a, b) = shown
        .iter()
        .fold((f64::MAX, f64::MIN), |(a, b), v| (a.min(*v), b.max(*v)));
    assert!(
        b - a <= apart_s,
        "the click leans over frequency: {shown:?}"
    );

    let (loud, quiet) = (-20.0 + 20.0 * 0.5f64.log10(), -40.0 + 20.0 * 0.5f64.log10());
    let lease = rig.cli.lease(sine(F, -20.0))?;
    rig.wait(Duration::from_millis(3000));
    rig.cli.block_on(lease.settings(sine(F, -40.0)))?;
    let stepped = Instant::now();
    rig.wait(Duration::from_millis(3000));
    let s = scene(&rig, pane);
    let since = stepped.elapsed().as_secs_f64();
    let rows = column(&s, F)?;
    let ago = stepped_ago(&rows, loud, quiet)?;
    assert!(
        (ago - since).abs() <= within,
        "the step shows {ago:.3} s back, it was {since:.3} s ago"
    );

    // The cursor put beside the step reads the level there and says when that was.
    let top_s = s.times.ok_or("no time axis")?.top_s;
    let clear = within + rows_between(&rows, loud, quiet);
    for (before, want) in [(since - clear, quiet), (since + clear, loud)] {
        rig.d.st.view.cursor_hz = Some(F);
        rig.d.st.view.spectrum.spectrograph.cursor_at_s = Some(top_s - before);
        let s = scene(&rig, pane);
        // The axis has moved on since.
        let before = before + s.times.ok_or("no time axis")?.top_s - top_s;
        let text = s.cursor.ok_or("no cursor")?.lines.join("  ");
        let (age, level) = text
            .split_once("kHz")
            .and_then(|(_, t)| t.trim().split_once(" ago"))
            .ok_or_else(|| text.clone())?;
        let (age, level) = (number(age), number(level.trim_start()));
        assert!(
            age.is_some_and(|a| (a - before).abs() <= 0.051),
            "{before:.3}: {text}"
        );
        assert!(
            level.is_some_and(|l| (l - want).abs() <= 0.5),
            "{want:.1}: {text}"
        );
    }
    Ok(())
}

/// How long the picture takes from one level to the other, to half a dB of each, s: the
/// window's length as far as it can be seen.
fn rows_between(rows: &[(f64, f64)], loud: f64, quiet: f64) -> f64 {
    let first = rows.iter().find(|r| r.1 > quiet + 0.4).map_or(0.0, |r| r.0);
    let last = rows.iter().find(|r| r.1 > loud - 0.4).map_or(0.0, |r| r.0);
    last - first
}

/// The time between two spectra of `fft` samples at the daemon's default overlap, s.
fn hop_s(fft: u32) -> f64 {
    f64::from(fft) * 0.13 / FS
}

const CLICKS: [f64; 5] = [300.0, 600.0, 3000.0, 6000.0, 12_000.0];

#[test]
fn slow_a_sound_stands_when_it_was_with_the_shortest_fft() -> R {
    let one = SpecResolution::Fixed { fft_len: 64 };
    stands_when_it_was(one, hop_s(64), &[3000.0, 6000.0, 12_000.0], 0.035)
}

#[test]
fn slow_a_sound_stands_when_it_was_with_a_middling_fft() -> R {
    let one = SpecResolution::Fixed { fft_len: 16_384 };
    stands_when_it_was(one, hop_s(16_384), &CLICKS, 0.035)
}

/// The default is also the longest.
#[test]
fn slow_a_sound_stands_when_it_was_with_the_default_fft() -> R {
    let default = SpectrumConfig::on_input(1).resolution;
    assert_eq!(default, SpecResolution::Fixed { fft_len: 65_536 });
    stands_when_it_was(default, hop_s(65_536), &CLICKS, 0.035)
}

/// Windows from 0.7 s at the bottom to 21 ms at the top show one click level. Between two
/// bands' frequencies a column is placed by its share of either, which is right for a steady
/// sound; a click reads four times the power in the half as long window, so its middle is
/// up to a third of the way between their middles nearer that one's: 57 ms at the low end.
#[test]
fn slow_a_sound_stands_when_it_was_with_windows_of_several_lengths() -> R {
    let multi = SpecResolution::Multi {
        grid: Resolution::FortyEighth,
    };
    let hz = [100.0, 300.0, 600.0, 3000.0, 6000.0, 12_000.0];
    stands_when_it_was(multi, 0.096, &hz, 0.057 + 0.034)
}
