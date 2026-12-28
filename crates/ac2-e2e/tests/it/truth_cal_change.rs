//! A meter across a change of its sensitivity: the same tone reads what each calibration
//! makes of it, and no figure is ever made of seconds from both.

use super::harness::{R, scene_texts};
use super::truth_rig::{Rig, cable, now, number, sine};
use ac2_proto::model::{LeqWindow, MeasKind, SplConfig, SplLogWhich, TimeWeighting, Weighting};
use ac2_proto::units::{Db, DbSpl, MeasId, Seconds};
use ac2_scene::primitives::Viewport;
use ac2_scene::theme::Theme;
use ac2_ui::state::PaneId;
use std::time::{Duration, Instant};

/// The tone declared 94 dB SPL, then the same tone declared 104.
const BEFORE: f64 = 94.0;
const AFTER: f64 = 104.0;
/// The tone at the mic: −20 dBFS through half the voltage. A sensitivity is what 0 dBFS is.
const TONE_DBFS: f64 = -26.0206;
const TOLERANCE_DB: f64 = 0.1;
const WINDOW: f64 = 4.0;

/// The meter's figures by name: the large number, the statistics, the window's Leq.
fn figures(rig: &Rig, pane: PaneId) -> R<Vec<(String, Option<f64>)>> {
    let size = Viewport::new(1280.0, 720.0);
    let s = ac2_ui::scenes::spl(&rig.d.st, pane, &rig.d.keys, &Theme::dark(), size, now());
    let texts = scene_texts(&s.ok_or("no meter")?.scene);
    let mut v = Vec::new();
    if let Some(i) = texts.iter().position(|t| t == "LAF · dB SPL · held 0.5 s") {
        v.push(("LAF".to_owned(), number(&texts[i - 1])));
    }
    for name in ["LAFmax", "LAFmin", "LAeq", "LCpeak"] {
        let text = texts.iter().find_map(|t| t.strip_prefix(name));
        let less = if name == "LCpeak" { 3.0103 } else { 0.0 };
        if let Some(t) = text {
            v.push((name.to_owned(), number(t.trim_start()).map(|x| x - less)));
        }
    }
    for t in super::spl::tiles(&rig.d.st) {
        v.push((format!("{} tile", t.name), number(&t.value)));
    }
    Ok(v)
}

fn all_read(rig: &Rig, pane: PaneId, want: f64) -> R {
    let f = figures(rig, pane)?;
    assert_eq!(f.len(), 6, "{f:?}");
    for (name, v) in &f {
        let v = v.ok_or_else(|| format!("no {name} in {f:?}"))?;
        assert!((v - want).abs() <= TOLERANCE_DB, "{name} of {want}: {f:?}");
    }
    Ok(())
}

/// The current log as the app and `ac2 leq` export it.
fn log(rig: &Rig, id: MeasId) -> R<String> {
    let c = rig.cli.client();
    let d = rig
        .cli
        .block_on(ac2_client::spl_log::all_rows(c, id, SplLogWhich::Current))?;
    let state = rig.cli.state().ok_or("no state")?;
    let m = state.measurements.iter().find(|m| m.id == id);
    let info =
        ac2_client::spl_log::log_info(&state, m.ok_or("no meter")?, d.started_at, d.curve.clone());
    Ok(ac2_proto::spl_log::export_csv(
        &info.ok_or("no log")?,
        &d.rows,
    ))
}

/// Field `name` of every whole second of the log `csv`.
fn column(csv: &str, name: &str) -> R<Vec<f64>> {
    let mut lines = csv.lines().filter(|l| !l.starts_with('#'));
    let head: Vec<&str> = lines.next().ok_or("no columns")?.split(',').collect();
    let at = |n: &str| head.iter().position(|h| *h == n);
    let (i, whole) = (
        at(name).ok_or("no column")?,
        at("measured_s").ok_or("no s")?,
    );
    let mut v = Vec::new();
    for l in lines {
        let f: Vec<&str> = l.split(',').collect();
        if f[whole].parse::<f64>()? > 0.9 {
            v.push(f[i].parse()?);
        }
    }
    Ok(v)
}

/// The same tone, calibrated again as 10 dB louder: every figure of the meter goes from the
/// one level to the other. A minimum, a maximum or an average over the two sensitivities
/// would stand at the old level or between them.
#[test]
fn slow_a_new_calibration_starts_every_figure_and_the_log_over() -> R {
    let mut rig = Rig::new(2, vec![cable(0, 1.0), cable(1, 0.5)], 0.0)?;
    let _lease = rig.cli.lease(sine(1000.0, -20.0))?;
    rig.wait(Duration::from_millis(1000));
    rig.calibrate_mic(1, BEFORE)?;
    let mut config = SplConfig::on_input(1, Weighting::A, TimeWeighting::Fast);
    config.leq.windows = vec![LeqWindow {
        duration: Seconds(WINDOW),
        weighting: Weighting::A,
        limit: Some(DbSpl(99.0)),
        warn_margin: Db(3.0),
        cue: None,
    }];
    let id = rig.measure("FOH", MeasKind::Spl { config }, true)?;
    let pane = rig.show(id);
    // Past the meter's own start from silence, then every figure over the steady tone.
    rig.wait(Duration::from_millis(1000));
    rig.cli.call(ac2_proto::Command::MeasReset { meas: id })?;
    rig.wait(Duration::from_millis(6500));
    all_read(&rig, pane, BEFORE)?;
    let old = log(&rig, id)?;

    rig.calibrate_mic(1, AFTER)?;
    // From the change on, no figure stands between the two levels, or at the old one once
    // the large number is at the new.
    let end = Instant::now() + Duration::from_millis(7000);
    let mut seen = Vec::new();
    while Instant::now() < end {
        rig.d.pump();
        let f = figures(&rig, pane)?;
        let of = |want: f64, v: f64| (v - want).abs() <= TOLERANCE_DB;
        let new = f
            .iter()
            .any(|(n, v)| n == "LAF" && v.is_some_and(|v| of(AFTER, v)));
        for (name, v) in &f {
            let Some(v) = *v else { continue };
            if !(of(AFTER, v) || (!new && of(BEFORE, v))) {
                seen.push(format!("{name} {v:.1} (new: {new})"));
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    seen.dedup();
    assert!(seen.is_empty(), "neither {BEFORE} nor {AFTER}: {seen:?}");
    all_read(&rig, pane, AFTER)?;

    let new = log(&rig, id)?;
    let started = |csv: &str| -> R<String> {
        let l = csv.lines().find(|l| l.starts_with("# started"));
        Ok(l.ok_or_else(|| format!("no start in {csv}"))?.to_owned())
    };
    assert_ne!(started(&old)?, started(&new)?, "one log over both");
    for (csv, level) in [(&old, BEFORE), (&new, AFTER)] {
        let (levels, sens) = (column(csv, "laeq_1s")?, column(csv, "sensitivity_db")?);
        assert!(levels.len() >= 5, "{csv}");
        // The meter's first second holds the start from silence.
        for l in &levels[1..] {
            assert!((l - level).abs() <= TOLERANCE_DB, "{level}: {csv}");
        }
        for s in sens {
            assert!((s - (level - TONE_DBFS)).abs() <= TOLERANCE_DB, "{csv}");
        }
    }
    Ok(())
}
