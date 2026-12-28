//! Display truth of the narrowband spectrum (`docs/design/display-truth.md`): a sine of known
//! level through a known path, read back from every element of the pane that names it —
//! the curve as drawn, the H marks, the harmonics plate, the cursor and the tracked peak —
//! and from the analytic value. All of them must agree, smoothed or not, on a bin or
//! between bins.
//!
//! The rig: one output wired to one input through a cable (gain 1, no delay to speak of)
//! with a memoryless `x + c2·x²` in front of it, so the second harmonic is known exactly,
//! and white noise on the input as the floor.

use super::harness::{Cli, Driver, NAME, R};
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

const SIZE: Viewport = Viewport::new(1600.0, 900.0);
/// FFT length: 5.86 Hz bins at 48 kHz, a frame every few display frames, so the average
/// fills in well under a second.
const N: u32 = 8192;
/// The sine's level, dBFS: re a full-scale sine, so its peak is `10^(L/20)` of full scale.
const LEVEL_DB: f64 = -20.0;
/// `c2` of the path: a sine of peak `A` gets a second harmonic of `c2·A²/2`, i.e.
/// `20·lg(c2·A/2)` dB re the fundamental: −52.0 dB at −20 dBFS.
const C2: f64 = 0.05;
/// RMS of the white floor: −80 dBFS over the band, about −114 dBFS per 5.86 Hz bin as a
/// tone level, so it adds nothing a tenth of a dB could show to either line.
const NOISE_RMS: f32 = 1e-4;

/// Analytic level of the second harmonic, dBFS.
fn h2_analytic() -> f64 {
    let a = 10f64.powf(LEVEL_DB / 20.0);
    LEVEL_DB + 20.0 * (C2 * a / 2.0).log10()
}

fn device() -> R<Arc<dyn ac2_audio::Backend>> {
    use ac2_audio::fake::{FakeConfig, FakeDrive, FakePath, Pace};
    let b = ac2_audio::FakeBackend::new(FakeConfig {
        drive: FakeDrive::Thread(Pace::Realtime),
        inputs: 1,
        outputs: 1,
        paths: vec![FakePath {
            output: 0,
            input: 0,
            delay_frames: 32,
            fir: vec![1.0],
            noise_rms: NOISE_RMS,
            nonlinearity: vec![C2],
            reverb: None,
            compressor: None,
        }],
        ..FakeConfig::default()
    })?;
    Ok(Arc::new(b))
}

/// A number in `text` after `after` (the first one), read as the scene writes it (`−`).
pub(super) fn number_after(text: &str, after: &str) -> Option<f64> {
    let rest = &text[text.find(after)? + after.len()..];
    let t: String = rest
        .trim_start()
        .chars()
        .take_while(|c| *c == '−' || *c == '-' || *c == '+' || *c == '.' || c.is_ascii_digit())
        .map(|c| if c == '−' { '-' } else { c })
        .collect();
    t.parse().ok()
}

fn scene(s: &AppState, p: PaneId) -> SpectrumScene {
    let now = ac2_ui::scenes::Now {
        instant: Instant::now(),
        wall: ac2_proto::units::WallNs(0),
    };
    ac2_ui::scenes::spectrum(s, p, &Theme::dark(), SIZE, now)
}

/// The curve as drawn at `hz`: the highest vertex of the longest polyline (the curve; the
/// marks are short) within half a pixel of `hz`'s x, read back through the level axis.
fn curve_peak_at(sc: &SpectrumScene, hz: f64) -> Option<f64> {
    let x = sc.x_axis.mapping.to_px(hz);
    let line = sc
        .scene
        .layers
        .iter()
        .flat_map(|l| &l.polylines)
        .max_by_key(|p| p.points.len())?;
    let y = line
        .points
        .iter()
        .filter(|p| p[1].is_finite() && (p[0] - x).abs() <= 0.5)
        .map(|p| p[1])
        .min_by(f32::total_cmp)?;
    Some(sc.y_axis.mapping.from_px(y))
}

/// The truth of one spectrum (`smoothing`) of a sine at `bins` bins of the FFT.
fn tone_reads_the_same_everywhere(bins: f64, smoothing: Option<SmoothingFraction>) -> R {
    let dev = device()?;
    let daemon: SimDaemon = sim_daemon_with(Setup::Empty, |c| c.backends = vec![Arc::clone(&dev)])?;
    let cli = Cli::connect(daemon.endpoints())?;
    let mut stream = ac2_ui::sim::demo_stream();
    stream.input_channels = vec![0];
    stream.loopback = None;
    cli.call(Command::StreamOpen { config: stream })?;
    cli.call(Command::MeasCreate {
        config: MeasConfig {
            scope: MeasScope::Session,
            name: "truth".into(),
            kind: MeasKind::Spectrum {
                config: SpectrumConfig {
                    input: 0,
                    resolution: SpecResolution::Fixed { fft_len: N },
                    window: Window::Hann,
                    averaging: SpecAveraging::Fifo { frames: 4 },
                    smoothing,
                    level: SpecLevel::Tone,
                    // Tracked peaks on from the start (P's last step).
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
    let fs = 48_000.0;
    let f0 = bins * fs / f64::from(N);
    let _lease = cli.lease(GeneratorSettings {
        signal: Signal::Sine {
            freq: Hz(f0),
            on_bin: false,
        },
        level: Dbfs(LEVEL_DB),
        band: None,
        outputs: vec![0],
    })?;
    d.st.view.cursor_hz = Some(f0);
    let read = |s: &AppState| {
        let sc = scene(s, p);
        let plate = sc.harmonic_list.clone()?;
        let h1 = number_after(&plate, "H1")?;
        let h2 = number_after(&plate, "H2")?;
        sc.peaks.first()?.rows.first()?;
        Some((sc, h1, h2))
    };
    d.until("the sine read on the plate", |s| read(s).is_some())?;
    // Let the average turn over once more after the first reading.
    std::thread::sleep(std::time::Duration::from_millis(800));
    d.pump();
    let (sc, h1, h2_re) = read(&d.st).ok_or("no reading")?;
    let h2 = h1 + h2_re;
    let what = format!("{bins} bins, smoothing {smoothing:?}");
    let plate = sc.harmonic_list.clone().unwrap_or_default();

    // The plate's between-bins estimate against the analytic level: the lobe sum is exact
    // for any position of the sine; the floor adds < 0.001 dB; the text rounds to 0.05.
    assert!(
        (h1 - LEVEL_DB).abs() <= 0.1,
        "{what}: plate H1 {h1}\n{plate}"
    );
    assert!(
        (h2 - h2_analytic()).abs() <= 0.1,
        "{what}: plate H2 {h2} vs {}\n{plate}",
        h2_analytic()
    );
    // The curve as drawn at the tone and at its harmonic reads the plate: the same number
    // drawn, so only the plate's rounding (0.05) and a pixel's f32 parts are between them.
    let tol = 0.06;
    let c1 = curve_peak_at(&sc, f0).ok_or("no curve at f0")?;
    assert!((c1 - h1).abs() <= tol, "{what}: curve {c1} vs plate {h1}");
    let c2 = curve_peak_at(&sc, 2.0 * f0).ok_or("no curve at 2·f0")?;
    assert!((c2 - h2).abs() <= tol, "{what}: curve {c2} vs plate {h2}");
    // Each mark sits on the curve: at the tone's frequency, at the drawn level.
    let marks = &sc.harmonics.first().ok_or("no harmonics")?.marks;
    for (order, level) in [(1u8, c1), (2, c2)] {
        let m = marks
            .iter()
            .find(|m| m.order == order)
            .ok_or(format!("{what}: no H{order} mark"))?;
        let hz = f0 * f64::from(order);
        assert!(
            (m.at[0] - sc.x_axis.mapping.to_px(hz)).abs() <= 0.5,
            "{what}: H{order} mark off the tone's x"
        );
        let y = sc.y_axis.mapping.from_px(m.at[1]);
        assert!(
            (y - level).abs() <= 0.01,
            "{what}: H{order} mark {y} vs curve {level}"
        );
    }
    // The cursor on the tone reads the curve there (its text rounds to 0.05).
    let cursor = sc.cursor.as_ref().ok_or("no cursor")?;
    let row = &cursor.rows.first().ok_or("no cursor row")?.1;
    let at = number_after(row, "").ok_or(format!("cursor row {row}"))?;
    assert!((at - c1).abs() <= tol, "{what}: cursor {row} vs curve {c1}");
    // So does a cursor where a pointer puts it, on the whole pixel nearest the tone.
    let xm = sc.x_axis.mapping;
    d.st.view.cursor_hz = Some(xm.from_px(xm.to_px(f0).round()));
    let pointed = scene(&d.st, p).cursor.ok_or("no cursor on the pixel")?.rows[0]
        .1
        .clone();
    let v = number_after(&pointed, "").ok_or(format!("cursor row {pointed}"))?;
    assert!(
        (v - c1).abs() <= tol && pointed.contains("tone"),
        "{what}: cursor on the pixel {pointed} vs curve {c1}"
    );
    d.st.view.cursor_hz = Some(f0);
    // The tracked peak on the tone reads the curve there, at the tone's frequency.
    let peak = &sc.peaks[0].rows[0];
    assert!(
        (peak.level - c1).abs() <= 0.01,
        "{what}: peak {} vs curve {c1}",
        peak.text
    );
    assert!(
        (peak.freq_hz - f0).abs() <= 0.5 * fs / f64::from(N),
        "{what}: peak at {} Hz",
        peak.freq_hz
    );
    // What the readings say they are: the tone is never smoothed, the floor as set.
    let (unit, note) = match smoothing {
        None => ("dBFS per 5.86 Hz bin (tone)", "(tone)"),
        Some(_) => (
            "dBFS per 5.86 Hz bin (generator's tones unsmoothed, rest 1/6 oct smoothed)",
            "(generator's tone, unsmoothed)",
        ),
    };
    assert_eq!(sc.unit, unit, "{what}");
    assert!(row.ends_with(note), "{what}: cursor {row}");
    assert!(peak.text.ends_with(note), "{what}: peak {}", peak.text);
    // Captured, the stored curve reads at the tone what the live one reads, and beside the
    // tone the floor, not the tone smeared over the smoothing's width.
    cli.call(Command::TraceCapture {
        meas: id,
        name: "kept".into(),
        slot: None,
    })?;
    let rows = |s: &AppState| -> Option<[String; 2]> {
        let c = scene(s, p).cursor?;
        let row = |name: &str| {
            c.rows
                .iter()
                .find(|r| r.0.contains(name))
                .map(|r| r.1.clone())
        };
        Some([row("truth")?, row("kept")?])
    };
    d.until("the stored curve under the cursor", |s| rows(s).is_some())?;
    let [live, kept] = rows(&d.st).ok_or("no rows")?;
    let stored = number_after(&kept, "").ok_or(format!("stored row {kept}"))?;
    assert!((stored - h1).abs() <= tol, "{what}: {kept} vs plate {h1}");
    assert!(kept.ends_with(note), "{what}: {kept}, live {live}");
    // 1/12 octave up: inside the smoothing's reach, outside the lobe. Hann's sidelobes and
    // the floor are there, over 40 dB down; the tone averaged in would stand 15 dB down.
    d.st.view.cursor_hz = Some(f0 * 1.06);
    let [live, kept] = rows(&d.st).ok_or("no rows beside the tone")?;
    for row in [&live, &kept] {
        let v = number_after(row, "").ok_or(format!("row {row}"))?;
        assert!(v < LEVEL_DB - 40.0, "{what}: beside the tone {row}");
    }
    Ok(())
}

#[test]
fn a_tone_between_bins_unsmoothed_reads_the_same_everywhere() -> R {
    tone_reads_the_same_everywhere(170.5, None)
}

#[test]
fn a_tone_between_bins_smoothed_reads_the_same_everywhere() -> R {
    tone_reads_the_same_everywhere(170.5, Some(SmoothingFraction::Sixth))
}

#[test]
fn a_tone_on_a_bin_unsmoothed_reads_the_same_everywhere() -> R {
    tone_reads_the_same_everywhere(171.0, None)
}

#[test]
fn a_tone_on_a_bin_smoothed_reads_the_same_everywhere() -> R {
    tone_reads_the_same_everywhere(171.0, Some(SmoothingFraction::Sixth))
}
