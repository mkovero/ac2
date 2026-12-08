//! The generator's sine read under a calibration: the fundamental is what the frame shows
//! for it, and the harmonics and THD+N carry the mic curve's difference to it. A change of
//! the sine reads *settling* until the input and the average hold the new one only.

use std::sync::Arc;

use ac2_audio::BlockFlags;
use ac2_core::mic_curve::MicCurve;
use ac2_proto::frame::{HarmonicReading, SpecHarmonics, ThdnReading, ThdnUnreadable};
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

fn tone(hz: f64) -> Option<SineTone> {
    Some(SineTone { hz, latency: 0 })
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
    s.set_tone(None);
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
