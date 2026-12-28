//! The generator's sine read under a calibration: the fundamental is what the frame shows
//! for it, and the harmonics and THD+N carry the mic curve's difference to it. A change of
//! the sine reads *settling* until the input and the average hold the new one only.

use std::sync::Arc;

use ac2_audio::BlockFlags;
use ac2_core::mic_curve::MicCurve;
use ac2_proto::frame::{HarmonicReading, NoiseReading, SpecHarmonics, ThdnReading, ThdnUnreadable};
use ac2_proto::model::{CalStatus, SpecAveraging, SpecLevel, SpecResolution, Window};
use ac2_proto::units::{MeasId, Rev, Seconds};

use super::*;

const FS: u32 = 48_000;
const BLOCK: u32 = 256;
/// A bin centre of a 4096-point FFT and of the multi-resolution spectrum's longest.
const F0: f64 = 85.0 * FS as f64 / 4096.0;
/// dB SPL of 0 dBFS.
const SENSITIVITY: f64 = 120.0;
const LEVEL_DBFS: f64 = -20.0;
const SECOND_DBC: f64 = -40.0;

/// A curve that is not flat between the sine and its second harmonic.
fn cal() -> InputCal {
    let curve =
        MicCurve::from_points(&[(20.0, 0.0), (500.0, -1.0), (4000.0, 5.0), (20_000.0, 5.0)])
            .expect("curve");
    InputCal {
        status: CalStatus::Uncalibrated,
        sensitivity: Some(SENSITIVITY),
        correction: Some(Arc::new(curve.normalised(1000.0))),
        spl_entry: None,
        curve: None,
        known: true,
    }
}

fn spectrum(
    resolution: SpecResolution,
    level: SpecLevel,
    averaging: SpecAveraging,
    cal: InputCal,
) -> Spectrum {
    let cfg = WireConfig {
        input: 0,
        resolution,
        window: Window::Hann,
        averaging,
        smoothing: None,
        level,
        display: Default::default(),
    };
    Spectrum::new(MeasId(1), cfg, FS, BLOCK, 0, cal, Rev(1)).expect("spectrum")
}

fn tone(hz: f64) -> ToneFeed {
    ToneFeed::Sine(SineTone { hz, latency: 0 })
}

/// Pushes `seconds` of the sine `f` with its second harmonic from sample `from`; the
/// sample after.
fn feed(s: &mut Spectrum, f: f64, from: u64, seconds: f64) -> u64 {
    let a = 10f64.powf(LEVEL_DBFS / 20.0);
    let w = std::f64::consts::TAU * f / f64::from(FS);
    let blocks = (seconds * f64::from(FS / BLOCK)) as u64;
    for b in 0..blocks {
        let start = from + b * u64::from(BLOCK);
        let data = (start..start + u64::from(BLOCK))
            .map(|n| {
                let t = n as f64 * w;
                (a * (t.sin() + 10f64.powf(SECOND_DBC / 20.0) * (2.0 * t).sin())) as f32
            })
            .collect();
        s.push(&Block::new(start, BLOCK, 1, BlockFlags::NONE, 1, data));
    }
    from + blocks * u64::from(BLOCK)
}

/// Two seconds of the sine with its second harmonic through a spectrum of `resolution`:
/// the longest FFT (32 768 points) and a few fits after it.
fn read(resolution: SpecResolution, level: SpecLevel, cal: InputCal) -> (Spectrum, SpecHarmonics) {
    let mut s = spectrum(resolution, level, SpecAveraging::Off, cal);
    s.set_tone(tone(F0));
    feed(&mut s, F0, 0, 2.0);
    let h = *s.harmonics().expect("a sine and a spectrum");
    (s, h)
}

fn parts(h: &SpecHarmonics) -> (f64, f64, f64, f64) {
    let HarmonicReading::Read {
        fundamental,
        harmonics,
        thd,
        ..
    } = &h.reading
    else {
        panic!("{:?}", h.reading)
    };
    assert!(
        harmonics[0].resolved && harmonics[0].order == 2,
        "{harmonics:?}"
    );
    (
        *fundamental,
        harmonics[0].level.0,
        thd.expect("a resolved harmonic").0,
        thd_n(h),
    )
}

fn thd_n(h: &SpecHarmonics) -> f64 {
    match h.thd_n {
        ThdnReading::Read { ratio, .. } => ratio.0,
        ThdnReading::Unreadable { reason } => panic!("{reason:?}"),
    }
}

#[test]
fn uncalibrated_reads_dbfs_and_dbc() {
    let (_, h) = read(
        SpecResolution::Fixed { fft_len: 4096 },
        SpecLevel::Tone,
        InputCal::none(),
    );
    assert!(h.on_bin);
    let (fundamental, second, thd, thd_n) = parts(&h);
    assert!((fundamental - LEVEL_DBFS).abs() < 1e-3, "{fundamental}");
    for v in [second, thd] {
        assert!((v - SECOND_DBC).abs() < 1e-3, "{v}");
    }
    assert!((thd_n - SECOND_DBC).abs() < 0.01, "{thd_n}");
}

#[test]
fn calibrated_reads_what_the_frame_shows() {
    let cal = cal();
    let c = cal.correction.clone().expect("curve");
    let (c1, c2) = (c.db(F0), c.db(2.0 * F0));
    assert!((c2 - c1).abs() > 1.0, "the curve must tilt: {c1} {c2}");
    for (resolution, level) in [
        (SpecResolution::Fixed { fft_len: 4096 }, SpecLevel::Tone),
        // The reading does not depend on how the frame scales its levels.
        (SpecResolution::Fixed { fft_len: 4096 }, SpecLevel::Density),
        (SpecResolution::MULTI, SpecLevel::Tone),
    ] {
        let (mut s, h) = read(resolution, level, cal.clone());
        let (fundamental, second, thd, thd_n) = parts(&h);
        let want = LEVEL_DBFS + SENSITIVITY - c1;
        assert!(
            (fundamental - want).abs() < 1e-3,
            "{resolution:?}: {fundamental} for {want}"
        );
        let want = SECOND_DBC - (c2 - c1);
        for v in [second, thd] {
            assert!((v - want).abs() < 1e-3, "{resolution:?}: {v} for {want}");
        }
        // The residual's bins are weighed by the curve at their centres: the harmonic's
        // lobe spans three of them on the curve's slope.
        assert!(
            (thd_n - want).abs() < 0.02,
            "{resolution:?}: {thd_n} for {want}"
        );
        // On a bin the frame's tone level at the sine is the same number, but for the
        // curve's slope across the three bins a Hann window spreads the sine over.
        if let (Engine::Fixed(_), SpecLevel::Tone) = (&s.engine, level) {
            assert!(s.fill_power());
            let Engine::Fixed(e) = &s.engine else {
                unreachable!()
            };
            let shown = 10.0 * e.power[85].log10();
            assert!(
                (shown - fundamental).abs() < 1e-3,
                "{shown} against {fundamental}"
            );
        }
    }
}

#[test]
fn no_sine_no_reading() {
    let (mut s, _) = read(
        SpecResolution::Fixed { fft_len: 4096 },
        SpecLevel::Tone,
        InputCal::none(),
    );
    s.set_tone(ToneFeed::Quiet);
    assert_eq!(s.harmonics(), None);
}

/// After a change of the sine both readings say *settling*, THD+N until a block holds the
/// new sine alone and two fits agree, the harmonics until the averaged spectrum has
/// turned over; then both read, under either average.
#[test]
fn a_new_sine_settles_then_reads() {
    for averaging in [
        SpecAveraging::Fifo { frames: 8 },
        SpecAveraging::Exponential {
            time_constant: Seconds(0.25),
        },
    ] {
        let mut s = spectrum(
            SpecResolution::Fixed { fft_len: 4096 },
            SpecLevel::Tone,
            averaging,
            cal(),
        );
        s.set_tone(tone(F0));
        let at = feed(&mut s, F0, 0, 2.0);
        let h = s.harmonics().expect("read");
        assert!(
            matches!(h.reading, HarmonicReading::Read { .. }),
            "{averaging:?}"
        );
        assert!(matches!(h.thd_n, ThdnReading::Read { .. }), "{averaging:?}");
        let f1 = 2.0 * F0;
        s.set_tone(tone(f1));
        let at = feed(&mut s, f1, at, 0.05);
        let h = s.harmonics().expect("a sine");
        assert_eq!(h.reading, HarmonicReading::Settling, "{averaging:?}");
        assert_eq!(
            h.thd_n,
            ThdnReading::Unreadable {
                reason: ThdnUnreadable::Settling
            },
            "{averaging:?}"
        );
        feed(&mut s, f1, at, 2.0);
        let h = s.harmonics().expect("read");
        assert!(
            matches!(h.reading, HarmonicReading::Read { .. }),
            "{averaging:?}: {:?}",
            h.reading
        );
        assert!(
            matches!(h.thd_n, ThdnReading::Read { .. }),
            "{averaging:?}: {:?}",
            h.thd_n
        );
    }
}

/// A gap in the input restarts the fits: none straddles it.
#[test]
fn a_gap_restarts_thd_n() {
    let mut s = spectrum(
        SpecResolution::Fixed { fft_len: 4096 },
        SpecLevel::Tone,
        SpecAveraging::Off,
        InputCal::none(),
    );
    s.set_tone(tone(F0));
    let at = feed(&mut s, F0, 0, 1.0);
    assert!(matches!(
        s.harmonics().expect("read").thd_n,
        ThdnReading::Read { .. }
    ));
    feed(&mut s, F0, at + 1000, 0.01);
    let sine = s.sine.as_ref().expect("a sine");
    assert_eq!(sine.thd_n(), Err(ac2_core::thdn::ThdnUnreadable::Settling));
}

/// Pushes one block of the sine from sample `from`; the sample after.
/// One block of the sine (a FFT frame or none), so a test can watch every frame arrive.
fn feed_block(s: &mut Spectrum, from: u64) -> u64 {
    let w = std::f64::consts::TAU * F0 / f64::from(FS);
    let a = 10f64.powf(LEVEL_DBFS / 20.0);
    let data = (from..from + u64::from(BLOCK))
        .map(|n| (a * (n as f64 * w).sin()) as f32)
        .collect();
    s.push(&Block::new(from, BLOCK, 1, BlockFlags::NONE, 1, data));
    from + u64::from(BLOCK)
}

fn noise_read(s: &mut Spectrum) -> f64 {
    match s.noise().expect("no sine: a band level").reading {
        NoiseReading::Read { level } => level,
        NoiseReading::Settling => panic!("settling"),
    }
}

/// Without a sine the spectrum reads its band level; with one, the harmonics instead.
#[test]
fn the_band_level_stands_in_for_the_harmonics() {
    let mut s = spectrum(
        SpecResolution::Fixed { fft_len: 4096 },
        SpecLevel::Tone,
        SpecAveraging::Off,
        InputCal::none(),
    );
    feed(&mut s, F0, 0, 1.0);
    assert_eq!(s.harmonics(), None);
    let n = s.noise().expect("a band level");
    assert_eq!((n.band.lo_hz.0, n.band.hi_hz.0), (20.0, 20_000.0));
    // The sine at −20 dBFS and its second 40 dB below: their powers add.
    let level = noise_read(&mut s);
    let p = |db: f64| 10f64.powf(db / 10.0);
    let want = 10.0 * (p(LEVEL_DBFS) + p(LEVEL_DBFS + SECOND_DBC)).log10();
    assert!((level - want).abs() < 1e-3, "{level} for {want}");
    s.set_tone(tone(F0));
    assert_eq!(s.noise(), None);
    assert!(s.harmonics().is_some());
}

/// The frame says a lobe is kept out of its smoothing exactly when one is, and exactly when a capture keeps a tone: a sine whose lobe
/// would reach below DC (30 Hz on a 4096-point FFT) is smoothed with the floor in both.
#[test]
fn a_kept_lobe_is_said_only_when_one_is_kept() {
    let fixed = |fft_len| SpecResolution::Fixed { fft_len };
    let multi = SpecResolution::MULTI;
    for (resolution, f0, kept) in [
        (fixed(4096), 30.0, false),
        // Its lobe's first bin is DC's: just kept.
        (fixed(4096), 40.0, true),
        (fixed(4096), 1000.0, true),
        (fixed(16_384), 40.0, true),
        (multi, 40.0, true),
    ] {
        let cfg = WireConfig {
            input: 0,
            resolution,
            window: Window::BlackmanHarris4,
            averaging: SpecAveraging::Off,
            smoothing: Some(ac2_proto::model::SmoothingFraction::Sixth),
            level: SpecLevel::Tone,
            display: Default::default(),
        };
        let mut s = Spectrum::new(
            MeasId(1),
            cfg.clone(),
            FS,
            BLOCK,
            0,
            InputCal::none(),
            Rev(1),
        )
        .expect("spectrum");
        s.set_tone(tone(f0));
        feed(&mut s, f0, 0, 2.0);
        let at = format!("{f0} Hz, {resolution:?}");
        let h = s.harmonics().expect("a sine and a spectrum");
        assert_eq!(h.lobe_kept, kept, "{at}");
        assert!(s.fill_power());
        // The smoothing alone: the column drawn at the tone's own level is left out.
        let mut unread = (*h).clone();
        unread.reading = HarmonicReading::Settling;
        let with = s.live_levels(Some(&unread));
        let out = match &s.engine {
            Engine::Fixed(e) => e.keep.contains(&false),
            Engine::Multi(_) => with != s.live_levels(None),
        };
        assert_eq!(out, kept, "{at}");
        let config = ac2_proto::model::SpectrumConfig {
            window: cfg.window,
            resolution,
            ..ac2_proto::model::SpectrumConfig::on_input(0)
        };
        let meta = s.meta(0, Some(h), None);
        let tones = captured_tones(&meta, &config, &capture_grid(&cfg, FS));
        assert_eq!(!tones.is_empty(), kept, "{at}");
    }
}

/// With several sines firing and none its own, the frame says so and reads neither the
/// harmonics nor the band level; told a sine again, it reads that.
#[test]
fn several_tones_read_neither() {
    let mut s = spectrum(
        SpecResolution::Fixed { fft_len: 4096 },
        SpecLevel::Tone,
        SpecAveraging::Off,
        InputCal::none(),
    );
    feed(&mut s, F0, 0, 1.0);
    s.set_tone(ToneFeed::Several);
    assert_eq!((s.harmonics(), s.noise()), (None, None));
    assert_eq!(s.meta(0, None, None).no_tone, Some(NoTone::SeveralTones));
    s.set_tone(tone(F0));
    assert_eq!(s.meta(0, None, None).no_tone, None);
    s.set_tone(ToneFeed::Quiet);
    assert!(s.noise().is_some());
}

/// A calibrated input reads dB SPL with the mic curve applied, whatever the display's
/// level scaling.
#[test]
fn a_calibrated_band_level_reads_db_spl() {
    let c = cal().correction.expect("curve");
    let p = |db: f64| 10f64.powf(db / 10.0);
    let want = 10.0
        * (p(LEVEL_DBFS - c.db(F0)) + p(LEVEL_DBFS + SECOND_DBC - c.db(2.0 * F0))).log10()
        + SENSITIVITY;
    for (resolution, level) in [
        (SpecResolution::Fixed { fft_len: 4096 }, SpecLevel::Tone),
        (SpecResolution::Fixed { fft_len: 4096 }, SpecLevel::Density),
        (SpecResolution::MULTI, SpecLevel::Density),
    ] {
        let mut s = spectrum(resolution, level, SpecAveraging::Off, cal());
        feed(&mut s, F0, 0, 2.0);
        let got = noise_read(&mut s);
        assert!(
            (got - want).abs() < 1e-3,
            "{resolution:?} {level:?}: {got} for {want}"
        );
    }
}

/// A FIFO of n frames reads once it holds n since it last restarted: from the start, and
/// after its average was reset.
#[test]
fn the_band_level_settles_with_the_average() {
    const N: u64 = 4;
    let mut s = spectrum(
        SpecResolution::Fixed { fft_len: 4096 },
        SpecLevel::Tone,
        SpecAveraging::Fifo { frames: N as u32 },
        InputCal::none(),
    );
    let settling = |s: &mut Spectrum| s.noise().expect("no sine").reading == NoiseReading::Settling;
    let mut at = 0;
    assert!(settling(&mut s));
    for _ in 0..2 {
        while s.engine.finest().frames() < N - 1 {
            at = feed_block(&mut s, at);
            assert!(settling(&mut s), "{} frames", s.engine.finest().frames());
        }
        while s.engine.finest().frames() < N {
            at = feed_block(&mut s, at);
        }
        assert!(!settling(&mut s));
        s.command(JobCmd::Reset);
        assert!(settling(&mut s));
    }
}

/// A lone sine in noise 30 dB under it per bin, unaveraged, on a bin and between bins: the
/// noise puts its highest bin above the lobe's sum now and then by tenths of a dB, and the
/// column reads the plate's level all the same, never as something louder.
#[test]
fn noise_on_a_lone_sine_does_not_lift_it_off_the_reading() {
    let mut seed = 0x0AC2_1222_u64;
    let mut uniform = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 11) as f64 / (1u64 << 53) as f64
    };
    // Twelve uniforms sum to a variance of 1.
    let mut gauss = move || (0..12).map(|_| uniform()).sum::<f64>() - 6.0;
    let bin = f64::from(FS) / 4096.0;
    let mut lifted = 0;
    for (window, resolution) in [
        (Window::Hann, SpecResolution::Fixed { fft_len: 4096 }),
        (
            Window::BlackmanHarris4,
            SpecResolution::Fixed { fft_len: 4096 },
        ),
        (Window::FlatTop, SpecResolution::Fixed { fft_len: 4096 }),
        (Window::Hann, SpecResolution::MULTI),
    ] {
        for f0 in [400.0 * bin, 400.5 * bin] {
            let cfg = WireConfig {
                input: 0,
                resolution,
                window,
                averaging: SpecAveraging::Off,
                smoothing: None,
                level: SpecLevel::Tone,
                display: Default::default(),
            };
            let mut s = Spectrum::new(MeasId(1), cfg, FS, BLOCK, 0, InputCal::none(), Rev(1))
                .expect("spectrum");
            s.set_tone(tone(f0));
            let amp = 10f64.powf(LEVEL_DBFS / 20.0);
            let w = std::f64::consts::TAU / f64::from(FS);
            let mut read = 0;
            for b in 0..1500_u64 {
                let start = b * u64::from(BLOCK);
                let data = (start..start + u64::from(BLOCK))
                    .map(|n| {
                        let t = n as f64 * w;
                        (amp * (t * f0).sin() + 0.083 * gauss()) as f32
                    })
                    .collect();
                s.push(&Block::new(start, BLOCK, 1, BlockFlags::NONE, 1, data));
                if b < 300 || b % 10 != 0 || !s.fill_power() {
                    continue;
                }
                let h = *s.harmonics().expect("a sine");
                let HarmonicReading::Read { fundamental, .. } = &h.reading else {
                    continue;
                };
                let levels = s.live_levels(Some(&h));
                let (c, raw) = match &s.engine {
                    Engine::Fixed(e) => {
                        let c = tones::bin_column(&e.edges, f0).expect("a column");
                        (c, column_max(&e.power, &e.first_bin).nth(c))
                    }
                    Engine::Multi(e) => {
                        let c = tones::log_column(&e.grid, f0).expect("a column");
                        (c, e.power.get(c).copied())
                    }
                };
                let raw = f64::from(db(raw.expect("a level")));
                let at = format!("{window:?}, {resolution:?}, {f0} Hz, block {b}");
                let louder = h.louder.iter().any(|l| l.order == 1);
                assert!(!louder, "{at}: {fundamental} read, {raw} highest");
                assert!((f64::from(levels[c]) - fundamental).abs() < 1e-3, "{at}");
                lifted += usize::from(raw > fundamental + 0.05);
                read += 1;
            }
            assert!(read > 50, "{read} spectra read");
        }
    }
    assert!(lifted > 20, "the noise lifted {lifted} spectra");
}

/// A frame states the same moment for the middle of its audio however far on the stream is
/// when it goes out: half a window before the end of the spectrum, and with a FIFO half of
/// what the FIFO holds further back.
#[test]
fn a_frame_says_when_its_audio_was() {
    let middles = |s: &mut Spectrum| -> Vec<f64> {
        let (at, data) = s.curve().expect("a spectrum");
        let FrameData::Spec(f) = data else { panic!() };
        let end = (at.audio_sample + 1) as f64;
        let ages = f.meta.centres.iter().map(|c| c.age.0 * f64::from(FS));
        ages.map(|a| end - a).collect()
    };
    let fixed = SpecResolution::Fixed { fft_len: 4096 };
    let multi = SpecResolution::Multi {
        grid: Resolution::FortyEighth,
    };
    for (resolution, averaging) in [
        (fixed, SpecAveraging::Off),
        (fixed, SpecAveraging::Fifo { frames: 8 }),
        (multi, SpecAveraging::Off),
    ] {
        let mut s = spectrum(resolution, SpecLevel::Tone, averaging, InputCal::none());
        let fed = feed(&mut s, F0, 0, 2.0);
        let at_once = middles(&mut s);
        let newest = s.result.expect("a spectrum").0 as f64;
        let behind = |n: f64| (at_once[0] - (newest - n / 2.0)).abs();
        match (&s.engine, averaging) {
            (Engine::Fixed(_), SpecAveraging::Off) => assert!(behind(4096.0) < 1e-6),
            (Engine::Fixed(e), _) => {
                let held = 7 * e.analyzer.config().hop;
                assert!(behind((4096 + held) as f64) < 1e-6);
            }
            (Engine::Multi(_), _) => {
                assert_eq!(at_once.len(), 6);
                // The longer the window, the further back its middle.
                assert!(at_once.is_sorted(), "{at_once:?}");
                assert!((fed as f64 - at_once[5]) < 1024.0, "{at_once:?}");
            }
        }
        // The same spectra sent again under the newest block's stamp.
        s.fresh = false;
        for (a, b) in at_once.iter().zip(middles(&mut s)) {
            assert!((a - b).abs() < 1e-6, "{a} then {b}");
        }
    }
}
