//! What an SPL meter says about a tone of known level: the weighted level, the peak above
//! it, the maximum held, and the energy average over a window in which the tone was loud for
//! a known part.

use super::harness::{R, scene_texts};
use super::truth_rig::{Rig, cable, now, number, sine, weighting_db};
use ac2_proto::model::{LeqWindow, MeasKind, SplConfig, TimeWeighting, Weighting};
use ac2_proto::units::{Db, DbSpl, Seconds};
use ac2_scene::primitives::Viewport;
use ac2_scene::theme::Theme;
use ac2_ui::state::PaneId;
use std::time::{Duration, Instant};

/// Half a digit of a level written to 0.1 dB, and the ripple of the Fast detector on the
/// rectified tone (under 0.05 dB at 100 Hz: 125 ms is 25 of its half periods).
const TOLERANCE_DB: f64 = 0.1;
/// A sine's peak over its RMS, dB.
const CREST_DB: f64 = 3.0103;

/// The meter's texts: the number, its caption, the statistics.
fn meter(rig: &Rig, pane: PaneId) -> R<Vec<String>> {
    let size = Viewport::new(1280.0, 720.0);
    let s = ac2_ui::scenes::spl(&rig.d.st, pane, &rig.d.keys, &Theme::dark(), size, now());
    Ok(scene_texts(&s.ok_or("no meter")?.scene))
}

/// The number the meter shows large, over the caption `caption`.
fn level(texts: &[String], caption: &str) -> R<f64> {
    let i = texts.iter().position(|t| t == caption);
    let i = i.ok_or_else(|| format!("no {caption} in {texts:?}"))?;
    number(&texts[i - 1]).ok_or_else(|| format!("no level over {caption}: {texts:?}").into())
}

/// The statistic `name`, as in `LAeq 94.0`.
fn stat(texts: &[String], name: &str) -> R<f64> {
    texts
        .iter()
        .find_map(|t| number(t.strip_prefix(name)?.trim_start()))
        .ok_or_else(|| format!("no {name} in {texts:?}").into())
}

#[track_caller]
fn reads(what: &str, got: f64, want: f64) {
    assert!(
        (got - want).abs() <= TOLERANCE_DB,
        "{what} reads {got}, it is {want:.2}"
    );
}

/// Uncalibrated, a meter reads dBFS, each weighting less what it takes at the tone's
/// frequency, and never says SPL.
#[test]
fn an_uncalibrated_meter_reads_the_weighted_level_in_dbfs() -> R {
    let mut rig = Rig::new(2, vec![cable(0, 1.0), cable(1, 0.5)], 0.0)?;
    let mut panes = Vec::new();
    let (a, c) = weighting_db(100.0);
    for (weighting, time, metric, gain) in [
        (Weighting::A, TimeWeighting::Fast, "LAF", a),
        (Weighting::C, TimeWeighting::Fast, "LCF", c),
        (Weighting::Z, TimeWeighting::Fast, "LZF", 0.0),
    ] {
        let config = SplConfig::on_input(1, weighting, time);
        let id = rig.measure(metric, MeasKind::Spl { config }, true)?;
        panes.push((rig.show(id), metric, gain));
    }
    let _lease = rig.cli.lease(sine(100.0, -20.0))?;
    // Fast is within 0.01 dB of a steady level after eight of its time constants.
    rig.wait(Duration::from_millis(2000));
    for (pane, metric, gain) in panes {
        let texts = meter(&rig, pane)?;
        let want = -20.0 + 20.0 * 0.5f64.log10() + gain;
        reads(
            metric,
            level(&texts, &format!("{metric} · dBFS · held 0.5 s"))?,
            want,
        );
        assert!(!texts.iter().any(|t| t.contains("SPL")), "{texts:?}");
    }
    Ok(())
}

/// Calibrated with a 94 dB tone, the meter reads every other level by its difference from
/// that one; the peak is the sine's crest above it, and the maximum stays when the tone
/// falls.
#[test]
fn slow_a_calibrated_meter_reads_db_spl_and_holds_its_maximum() -> R {
    let mut rig = Rig::new(2, vec![cable(0, 1.0), cable(1, 0.5)], 0.0)?;
    let config = SplConfig::on_input(1, Weighting::A, TimeWeighting::Fast);
    let id = rig.measure("FOH", MeasKind::Spl { config }, true)?;
    let pane = rig.show(id);
    let lease = rig.cli.lease(sine(1000.0, -20.0))?;
    rig.wait(Duration::from_millis(1000));
    rig.calibrate_mic(1, 94.0)?;
    rig.cli.block_on(lease.settings(sine(1000.0, -14.0)))?;
    rig.wait(Duration::from_millis(2500));
    let texts = meter(&rig, pane)?;
    let unit = "LAF · dB SPL · held 0.5 s";
    reads("LAF", level(&texts, unit)?, 100.0);
    reads("LAFmax", stat(&texts, "LAFmax")?, 100.0);
    reads("LCpeak", stat(&texts, "LCpeak")?, 100.0 + CREST_DB);
    assert!(texts.iter().any(|t| t == "Truth mic"), "{texts:?}");

    rig.cli.block_on(lease.settings(sine(1000.0, -40.0)))?;
    // Fast falls 34.7 dB a second: 26 dB and settled in two.
    rig.wait(Duration::from_millis(2500));
    let texts = meter(&rig, pane)?;
    reads("LAF", level(&texts, unit)?, 74.0);
    reads("LAFmin", stat(&texts, "LAFmin")?, 74.0);
    reads("LAFmax held", stat(&texts, "LAFmax")?, 100.0);
    reads("LCpeak held", stat(&texts, "LCpeak")?, 100.0 + CREST_DB);
    Ok(())
}

/// A window's Leq is the energy in it over its length: a tone at 94 dB for `on` seconds of
/// 12, at 74 dB for the rest. A 2 s window by then holds the quiet part only. Each is judged
/// against its own limit.
#[test]
fn slow_a_leq_window_reads_the_energy_average_of_what_it_holds() -> R {
    const WINDOW: f64 = 12.0;
    let mut rig = Rig::new(2, vec![cable(0, 1.0), cable(1, 0.5)], 0.0)?;
    let mut config = SplConfig::on_input(1, Weighting::A, TimeWeighting::Fast);
    config.leq.windows = [2.0, WINDOW]
        .map(|s| LeqWindow {
            duration: Seconds(s),
            weighting: Weighting::A,
            limit: Some(DbSpl(85.0)),
            warn_margin: Db(3.0),
            cue: None,
        })
        .to_vec();
    let id = rig.measure("FOH", MeasKind::Spl { config }, true)?;
    let pane = rig.show(id);
    let lease = rig.cli.lease(sine(1000.0, -20.0))?;
    rig.wait(Duration::from_millis(1000));
    rig.calibrate_mic(1, 94.0)?;
    rig.cli.block_on(lease.settings(sine(1000.0, -40.0)))?;
    rig.wait(Duration::from_millis(8000));
    rig.cli.block_on(lease.settings(sine(1000.0, -20.0)))?;
    let from = Instant::now();
    rig.wait(Duration::from_millis(4000));
    rig.cli.block_on(lease.settings(sine(1000.0, -40.0)))?;
    let on = from.elapsed().as_secs_f64();
    rig.wait(Duration::from_millis(4500));

    let tiles = super::spl::tiles(&rig.d.st);
    let [short, long] = tiles.as_slice() else {
        return Err(format!("two windows: {tiles:?}").into());
    };
    assert_eq!(
        (short.name.as_str(), long.name.as_str()),
        ("LAeq 2 s", "LAeq 12 s")
    );
    for t in &tiles {
        assert_eq!(t.weighted_unit, "dB SPL (A)");
        assert_eq!(t.limit.as_deref(), Some("limit 85.0 dB SPL (A)"));
        assert_eq!(t.filling, None);
    }
    let energy = |db: f64| 10f64.powf(db / 10.0);
    let want = 10.0 * ((on * energy(94.0) + (WINDOW - on) * energy(74.0)) / WINDOW).log10();
    reads(
        "the 12 s window",
        number(&long.value).ok_or("no Leq")?,
        want,
    );
    reads(
        "the 2 s window",
        number(&short.value).ok_or("no Leq")?,
        74.0,
    );
    assert_eq!(long.state_text.as_deref(), Some("OVER"));
    assert_eq!(short.state_text.as_deref(), Some("OK"));

    // The pane writes what the tiles hold, each number with its unit and weighting.
    let size = Viewport::new(1280.0, 720.0);
    let s = ac2_ui::scenes::leq(&rig.d.st, pane, &Theme::dark(), size, now()).ok_or("no Leq")?;
    let texts = scene_texts(&s.scene);
    for t in &tiles {
        let drawn = texts
            .windows(2)
            .any(|w| w[0] == t.value && w[1] == t.weighted_unit);
        assert!(drawn, "{} {} in {texts:?}", t.value, t.weighted_unit);
    }
    Ok(())
}
