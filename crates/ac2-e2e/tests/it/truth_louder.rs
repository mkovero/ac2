//! Display truth of the narrowband spectrum where another, louder tone shares the display
//! column of the generator's sine or of one of its harmonics: the column shows the louder
//! one, live and captured, smoothed or not, and nothing calls it the generator's.
//!
//! The rig: an input that carries a tone of its own (the fake device's `Tones`: 1280 Hz at
//! −12 dBFS), and an output wired to it whose sine adds to that tone.

use super::harness::{Cli, Driver, NAME, R};
use super::truth_spectrum::number_after;
use ac2_audio::fake::{FakeConfig, FakeDrive, FakePath, InputContent, Pace, tone_dbfs, tone_hz};
use ac2_e2e::{Setup, SimDaemon, sim_daemon_with};
use ac2_proto::Command;
use ac2_proto::model::{
    GeneratorSettings, MeasConfig, MeasKind, MeasScope, PeakMode, Signal, SmoothingFraction,
    SpecAveraging, SpecLevel, SpecResolution, SpectrumConfig, SpectrumDisplay, Window,
};
use ac2_proto::units::{Dbfs, Hz};
use ac2_scene::primitives::Viewport;
use ac2_scene::spectrum::SpectrumScene;
use ac2_scene::theme::Theme;
use ac2_ui::state::{AppState, PaneId};
use std::sync::Arc;
use std::time::Instant;

/// The input whose tone is 1280 Hz at −12 dBFS.
const INPUT: u16 = 40;
/// The path's second-order term: a sine at −20 dBFS gets its second harmonic at −72 dBFS.
const C2: f64 = 0.05;
/// Hann reads a tone at most this much low on its highest bin.
const SCALLOP_DB: f64 = 1.43;

/// What a smoothed curve's reading says of the generator's tone and of nothing else.
const NAMED: &str = "(generator's tone, unsmoothed)";

/// One case: the generator's sine, and which of its tones shares the louder one's column.
#[derive(Clone, Copy, Debug)]
struct Case {
    hz: f64,
    level: f64,
    order: u8,
}

// The louder tone is near the lower edge of its display column (1279.0–1288.3 Hz).

/// 2.7 bins (of 65 536 at 48 kHz) above the louder tone, whose lobe overlaps the sine's: the
/// plate says so and gives no level.
const BESIDE: Case = Case {
    hz: 1282.0,
    level: -42.0,
    order: 1,
};
/// 6.8 bins above it: the lobes are apart, so the plate reads the sine right (in a
/// multi-resolution spectrum they are not).
const APART: Case = Case {
    hz: 1285.0,
    level: -42.0,
    order: 1,
};
/// The second harmonic 2.7 bins above it.
const HARMONIC: Case = Case {
    hz: 641.0,
    level: -20.0,
    order: 2,
};

fn scene(s: &AppState, p: PaneId, width: f32) -> SpectrumScene {
    let now = ac2_ui::scenes::Now {
        instant: Instant::now(),
        wall: ac2_proto::units::WallNs(0),
    };
    ac2_ui::scenes::spectrum(s, p, &Theme::dark(), Viewport::new(width, 900.0), now)
}

/// The cursor's row of the curve named `name` at `hz`.
fn row_at(d: &mut Driver, p: PaneId, width: f32, hz: f64, name: &str) -> Option<String> {
    d.st.view.cursor_hz = Some(hz);
    let c = scene(&d.st, p, width).cursor?;
    c.rows.into_iter().find(|r| r.0.contains(name)).map(|r| r.1)
}

fn a_louder_tone_is_shown(
    case: Case,
    resolution: SpecResolution,
    smoothing: Option<SmoothingFraction>,
) -> R {
    let (loud_hz, loud_db) = (f64::from(tone_hz(INPUT)), tone_dbfs(INPUT));
    let dev: Arc<dyn ac2_audio::Backend> = Arc::new(ac2_audio::FakeBackend::new(FakeConfig {
        drive: FakeDrive::Thread(Pace::Realtime),
        inputs: INPUT + 1,
        outputs: 1,
        input_content: InputContent::Tones,
        paths: vec![FakePath {
            output: 0,
            input: INPUT,
            delay_frames: 32,
            fir: vec![1.0],
            noise_rms: 1e-5,
            nonlinearity: vec![C2],
            reverb: None,
        }],
        ..FakeConfig::default()
    })?);
    let daemon: SimDaemon = sim_daemon_with(Setup::Empty, |c| c.backends = vec![Arc::clone(&dev)])?;
    let cli = Cli::connect(daemon.endpoints())?;
    let mut stream = ac2_ui::sim::demo_stream();
    stream.input_channels = vec![INPUT];
    stream.loopback = None;
    cli.call(Command::StreamOpen { config: stream })?;
    cli.call(Command::MeasCreate {
        config: MeasConfig {
            scope: MeasScope::Session,
            name: "truth".into(),
            kind: MeasKind::Spectrum {
                config: SpectrumConfig {
                    input: INPUT,
                    resolution,
                    window: Window::Hann,
                    averaging: SpecAveraging::Off,
                    smoothing,
                    level: SpecLevel::Tone,
                    display: SpectrumDisplay {
                        peak: PeakMode::Track,
                        ..Default::default()
                    },
                },
            },
            stimulus: None,
        },
    })?;
    let mut d = Driver::connect(daemon.client_config(NAME), &daemon.describe())?;
    d.synced()?;
    d.until("the spectrum", |s| s.measurements().len() == 1)?;
    let id = d.st.measurements()[0].id;
    cli.call(Command::MeasStart { meas: id })?;
    d.key("Alt+2");
    let p = d.st.layout.focus;
    d.drop_meas(p, id);
    let _lease = cli.lease(GeneratorSettings {
        signal: Signal::Sine {
            freq: Hz(case.hz),
            on_bin: false,
        },
        level: Dbfs(case.level),
        band: None,
        outputs: vec![0],
    })?;
    let what = format!("{case:?}, {resolution:?}, {smoothing:?}");
    let own_hz = case.hz * f64::from(case.order);
    d.st.view.cursor_hz = Some(own_hz);
    // The longest FFT of a multi-resolution spectrum is half as long: 5 Hz is 3.4 of its bins.
    let beside = case.hz == BESIDE.hz || (case.hz == APART.hz && resolution != FIXED);
    d.until("what the plate says of the sine", |s| {
        let sc = scene(s, p, 1600.0);
        let plate = sc.harmonic_list.as_deref().unwrap_or_default();
        let said = if beside {
            plate.contains("not read: another tone here")
        } else {
            number_after(plate, "H1").is_some()
        };
        said && sc.peaks.first().is_some_and(|p| !p.rows.is_empty())
    })?;
    std::thread::sleep(std::time::Duration::from_millis(400));
    d.pump();
    let is_loud = |v: f64| (loud_db - SCALLOP_DB..=loud_db + 0.1).contains(&v);
    let live_level = |d: &mut Driver, width: f32| -> R<f64> {
        let row = row_at(d, p, width, own_hz, "truth").ok_or("no live row")?;
        assert!(!row.contains(NAMED), "{what}, {width}: cursor {row}");
        Ok(number_after(&row, "").ok_or(format!("cursor row {row}"))?)
    };
    for width in [800.0, 1600.0] {
        let v = live_level(&mut d, width)?;
        assert!(is_loud(v), "{what}, {width}: the cursor reads {v}");
        let sc = scene(&d.st, p, width);
        let plate = sc.harmonic_list.clone().unwrap_or_default();
        let marks = sc.harmonics.first().map_or(&[][..], |h| &h.marks);
        assert!(
            marks.iter().all(|m| m.order != case.order),
            "{what}, {width}: {marks:?}"
        );
        if case.order == 2 {
            let row = plate.lines().find(|l| l.starts_with("H2  "));
            let row = row.ok_or("no H2")?;
            assert!(row.contains("another tone here"), "{what}: {plate}");
        }
        if beside {
            assert_eq!(number_after(&plate, "H1"), None, "{what}: {plate}");
        }
        // The louder tone leads the list, at its own frequency as far as a column says.
        let first = &sc.peaks[0].rows[0];
        assert!(is_loud(first.level), "{what}, {width}: {}", first.text);
        assert!(!first.text.contains(NAMED), "{what}: {}", first.text);
        assert!(
            first.freq_hz != own_hz && (first.freq_hz / loud_hz).log2().abs() < 1.0 / 48.0,
            "{what}, {width}: {}",
            first.text
        );
        if case.hz == APART.hz && resolution == FIXED {
            // Read right, so the drawn point is another's by its level alone.
            let h1 = number_after(&plate, "H1").ok_or("no H1")?;
            assert!((h1 - case.level).abs() <= 0.1, "{what}: {plate}");
        }
    }
    // Captured, the louder tone is where it is, at the level the live column shows.
    cli.call(Command::TraceCapture {
        meas: id,
        name: "kept".into(),
        slot: None,
    })?;
    d.until("the stored curve under the cursor", |s| {
        scene(s, p, 1600.0)
            .cursor
            .is_some_and(|c| c.rows.iter().any(|r| r.0.contains("kept")))
    })?;
    for width in [800.0, 1600.0] {
        let live = live_level(&mut d, width)?;
        let row = row_at(&mut d, p, width, loud_hz, "kept").ok_or("no stored row")?;
        let kept = number_after(&row, "").ok_or(format!("stored row {row}"))?;
        assert!(
            (kept - live).abs() <= 0.11 && !row.contains(NAMED),
            "{what}, {width}: stored {row}, live {live}"
        );
    }
    Ok(())
}

const FIXED: SpecResolution = SpecResolution::Fixed { fft_len: 65_536 };
const SIXTH: Option<SmoothingFraction> = Some(SmoothingFraction::Sixth);

#[test]
fn a_louder_tone_in_the_sines_lobe_is_shown() -> R {
    a_louder_tone_is_shown(BESIDE, FIXED, None)
}

#[test]
fn a_louder_tone_in_the_sines_lobe_is_shown_smoothed() -> R {
    a_louder_tone_is_shown(BESIDE, FIXED, SIXTH)
}

#[test]
fn a_louder_tone_in_the_sines_column_is_shown() -> R {
    a_louder_tone_is_shown(APART, FIXED, None)
}

#[test]
fn a_louder_tone_in_the_sines_column_is_shown_smoothed() -> R {
    a_louder_tone_is_shown(APART, FIXED, SIXTH)
}

#[test]
fn a_louder_tone_in_a_harmonics_column_is_shown() -> R {
    a_louder_tone_is_shown(HARMONIC, FIXED, None)
}

#[test]
fn a_louder_tone_in_a_harmonics_column_is_shown_smoothed() -> R {
    a_louder_tone_is_shown(HARMONIC, FIXED, SIXTH)
}

#[test]
fn a_louder_tone_in_a_multi_resolution_column_is_shown() -> R {
    a_louder_tone_is_shown(APART, SpecResolution::MULTI, None)
}

#[test]
fn a_louder_tone_in_a_multi_resolution_column_is_shown_smoothed() -> R {
    a_louder_tone_is_shown(APART, SpecResolution::MULTI, SIXTH)
}
