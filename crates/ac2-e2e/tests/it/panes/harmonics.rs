//! The harmonics plate, end to end: a sine fired as `ac2 gen sine` fires it or chosen in
//! the app, read by a spectrum of the app's making and shown on its pane's plate; without
//! a sine the plate reads the level over the band.

use super::new_spectrum;
use crate::harness::{Cli, R, measuring};
use ac2_proto::model::{GeneratorSettings, Signal};
use ac2_proto::samples::OneGen;
use ac2_proto::units::{Dbfs, Hz};
use ac2_scene::primitives::Viewport;
use ac2_scene::theme::Theme;
use ac2_ui::state::{AppState, Overlay, PaneId, StimPhase};
use std::time::Instant;

const SIZE: Viewport = Viewport::new(1600.0, 900.0);

/// The harmonics plate's text on pane `p`.
fn plate(s: &AppState, p: PaneId) -> Option<String> {
    let now = ac2_ui::scenes::Now {
        instant: Instant::now(),
        wall: ac2_proto::units::WallNs(0),
    };
    let sc = ac2_ui::scenes::spectrum(s, p, &Theme::dark(), SIZE, now);
    // The plate is one of the pane's, to drag like the others.
    assert_eq!(
        sc.harmonic_list.is_some(),
        sc.plates()
            .iter()
            .any(|b| b.kind == ac2_scene::plate::PlateKind::Harmonics)
    );
    sc.harmonic_list
}

/// The plate reads the band's level, unweighted and A-weighted (settled or not).
fn band_rows(t: &str) -> bool {
    let rows: Vec<&str> = t.lines().collect();
    rows.len() == 2
        && rows[0].starts_with("20 Hz – 20 kHz  ")
        && rows[1].starts_with("A-weighted  ")
}

/// From an empty daemon, a spectrum on its own pane and a sine from another client
/// through the simulated room (no real audio). 1.5 kHz is a bin centre of every
/// power-of-two FFT at 48 kHz, so the plate says *on bin* and reads a fundamental.
#[test]
fn a_fired_sine_shows_the_harmonics_plate_until_it_stops() -> R {
    let (daemon, mut d) = measuring()?;
    let spectrum = new_spectrum(&mut d, false)?;
    d.key("Alt+2");
    let p = d.st.layout.focus;
    d.drop_meas(p, spectrum);
    // Without a sine the plate reads the band's level, once the average has filled.
    d.until("the band's level on the plate", |s| {
        plate(s, p).is_some_and(|t| band_rows(&t) && !t.contains("settling"))
    })?;
    let text = plate(&d.st, p).unwrap_or_default();
    assert!(text.lines().all(|l| l.ends_with(" dBFS")), "{text}");
    let cli = Cli::connect(daemon.endpoints())?;
    let lease = cli.lease(GeneratorSettings {
        signal: Signal::Sine {
            freq: Hz(1500.0),
            on_bin: false,
        },
        level: Dbfs(-20.0),
        band: None,
        outputs: vec![0],
    })?;
    // A new sine settles first: the plate keeps its rows, without values, meanwhile.
    d.until("the sine read on the plate", |s| {
        plate(s, p).is_some_and(|t| t.lines().any(|l| l.starts_with("H1  ") && l != "H1  —"))
    })?;
    let text = plate(&d.st, p).unwrap_or_default();
    assert!(text.starts_with("sine 1500 Hz · on bin\n"), "{text}");
    drop(lease);
    d.until("the band's level back with the sine gone", |s| {
        plate(s, p).is_some_and(|t| band_rows(&t))
    })?;
    Ok(())
}

/// The app's own sine, with a spectrum running: the signal menu picks a sine at 1 kHz,
/// its bin lock on, sent as typed; Space and Enter arm and fire. The daemon plays it on the
/// bin of the spectrum (which 1 kHz is not at 48 kHz), the bar reads the bin's frequency
/// and `on bin`, and the plate reads it *on bin*; Esc stops it and the plate goes.
#[test]
fn a_sine_chosen_at_the_first_arm_is_fired_on_a_bin_of_the_running_spectrum() -> R {
    use ac2_proto::model::{MeasKind, SpecResolution, nearest_bin};
    let (_daemon, mut d) = measuring()?;
    let spectrum = new_spectrum(&mut d, false)?;
    d.key("Alt+2");
    let p = d.st.layout.focus;
    d.drop_meas(p, spectrum);
    d.until("the spectrum running", |s| {
        s.measurements()
            .iter()
            .any(|m| m.id == spectrum && m.running)
    })?;
    let fs =
        d.st.daemon()
            .and_then(|s| s.stream.open.as_ref())
            .map(|o| f64::from(o.sample_rate_hz))
            .ok_or("no stream")?;
    let running: Vec<SpecResolution> =
        d.st.measurements()
            .iter()
            .filter(|m| m.running)
            .filter_map(|m| match &m.config.kind {
                MeasKind::Spectrum { config } => Some(config.resolution),
                _ => None,
            })
            .collect();
    let n = SpecResolution::shared_sine_fft_len(running, fs).ok_or("no spectrum")?;
    let bin = nearest_bin(1000.0, fs, n);
    assert!(bin != 1000.0 && (bin - 1000.0).abs() < 3.0, "{bin}");

    // The pane focused is the transfer's: the bin is the running spectrum's all the same.
    d.key("Alt+1");
    // The noise the measurement was started with stopped; 0 opens the stimulus bar's
    // signal menu, and the sine (its last row) starts at 1 kHz on a bin of the running
    // spectrum.
    d.stop()?;
    d.key("0");
    for _ in 0..3 {
        d.key("ArrowDown");
    }
    d.key("Enter");
    assert_eq!(d.st.overlay, Overlay::None);
    assert_eq!(d.st.rig.stimulus.phase, StimPhase::Idle);
    let bar = d.st.stim_bar();
    let text = bar
        .second
        .map(|(_, f)| f.text)
        .ok_or("no frequency field")?;
    assert_eq!(text, "1000 Hz");
    assert_eq!(bar.lock.map(|l| l.text).as_deref(), Some("bin lock on"));
    d.arm()?;
    d.play()?;
    d.until("the sine played on the bin", |s| {
        s.daemon()
            .and_then(|s| s.generator.played())
            .is_some_and(|p| p.freq == Hz(bin) && p.bins_of == Some(n as u32))
    })?;
    let bar = d.st.stim_bar();
    let (text, tip) = bar.second.map(|(_, f)| (f.text, f.tip)).ok_or("no field")?;
    assert_eq!(text, ac2_scene::format::freq_exact(bin));
    assert!(
        tip.starts_with("typed 1000 Hz; nearest bin of the "),
        "{tip}"
    );
    assert_eq!(bar.lock.map(|l| l.text).as_deref(), Some("on bin"));
    // A new sine settles first: the plate keeps its rows, without values, meanwhile.
    d.until("the sine read on the plate", |s| {
        plate(s, p).is_some_and(|t| t.lines().any(|l| l.starts_with("H1  ") && l != "H1  —"))
    })?;
    let text = plate(&d.st, p).unwrap_or_default();
    let head = format!("sine {} · on bin\n", ac2_scene::format::freq_exact(bin));
    assert!(text.starts_with(&head), "{text}");
    d.stop()?;
    d.until("the band's level back with the sine gone", |s| {
        plate(s, p).is_some_and(|t| band_rows(&t))
    })?;
    Ok(())
}
