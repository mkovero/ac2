//! What a display column of a multi-resolution spectrum says of the generator's tone in it,
//! over many frames: a lone tone is never called something louder, and a louder one always is.

use ac2_audio::BlockFlags;
use ac2_proto::frame::HarmonicReading;
use ac2_proto::model::{SpecAveraging, SpecLevel, SpecResolution, Window};
use ac2_proto::units::{MeasId, Rev};

use super::*;

const FS: u32 = 48_000;
const BLOCK: u32 = 256;
const WINDOWS: [Window; 3] = [Window::Hann, Window::BlackmanHarris4, Window::FlatTop];

/// White Gaussian noise of RMS 1.
fn noise() -> impl FnMut() -> f64 {
    let mut seed = 0x0AC2_1222_u64;
    let mut uniform = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 11) as f64 / (1u64 << 53) as f64
    };
    // Twelve uniforms sum to a variance of 1.
    move || (0..12).map(|_| uniform()).sum::<f64>() - 6.0
}

fn amp(dbfs: f64) -> f64 {
    10f64.powf(dbfs / 20.0)
}

fn sine(hz: f64, n: u64) -> f64 {
    (std::f64::consts::TAU * (hz * n as f64 / f64::from(FS)).fract()).sin()
}

/// One displayed frame of a spectrum with the generator's sine in it.
#[derive(Debug, Clone, Copy)]
struct Shown {
    /// Something in the sine's column is said to be louder.
    louder: bool,
    /// The level read for the sine.
    read: f64,
    /// The sine's column as drawn, and as captured.
    drawn: f64,
    kept: f64,
}

/// Every frame of `seconds` of `signal` through a multi-resolution spectrum that reads a
/// sine at `hz` in it.
fn frames(window: Window, hz: f64, seconds: f64, mut signal: impl FnMut(u64) -> f64) -> Vec<Shown> {
    let cfg = WireConfig {
        input: 0,
        resolution: SpecResolution::MULTI,
        window,
        averaging: SpecAveraging::Off,
        smoothing: None,
        level: SpecLevel::Tone,
        display: Default::default(),
    };
    let mut s =
        Spectrum::new(MeasId(1), cfg, FS, BLOCK, 0, InputCal::none(), Rev(1)).expect("spectrum");
    s.set_tone(ToneFeed::Sine(SineTone { hz, latency: 0 }));
    let mut out = Vec::new();
    let mut seen = s.generation;
    for b in 0..(seconds * f64::from(FS / BLOCK)) as u64 {
        let start = b * u64::from(BLOCK);
        let data = (start..start + u64::from(BLOCK))
            .map(|n| signal(n) as f32)
            .collect();
        s.push(&Block::new(start, BLOCK, 1, BlockFlags::NONE, 1, data));
        if s.generation == seen || !s.fill_power() {
            continue;
        }
        seen = s.generation;
        let Some(h) = s.harmonics() else { continue };
        let HarmonicReading::Read { fundamental, .. } = &h.reading else {
            continue;
        };
        let Engine::Multi(e) = &s.engine else {
            panic!("multi")
        };
        let c = tones::log_column(&e.grid, hz).expect("a column");
        out.push(Shown {
            louder: h.louder.iter().any(|l| l.order == 1),
            read: *fundamental,
            drawn: f64::from(s.live_levels(Some(&h))[c]),
            kept: f64::from(s.capture_levels()[c]),
        });
    }
    out
}

/// Across the range: on a bin of the longest FFT (1000.488 Hz), between two (57.8613 Hz),
/// and where one window is read alone or two are blended.
const TONES: [f64; 10] = [
    30.3, 57.8613, 100.0, 440.0, 1000.0, 1000.488, 1167.0, 3000.3, 9871.0, 19_990.0,
];

/// Every frame of a tone at -20 dBFS alone in noise says so, live and captured: nothing
/// louder, and the column at the level read. `gain` is the tone's over time.
fn lone(window: Window, noises: &[f64], seconds: f64, gain: impl Fn(f64) -> f64) {
    for hz in TONES {
        for dbfs in noises {
            let mut g = noise();
            let shown = frames(window, hz, seconds, |n| {
                let a = gain(n as f64 / f64::from(FS));
                a * amp(-20.0) * sine(hz, n) + amp(*dbfs) * g()
            });
            assert!(shown.len() > 20, "{} frames", shown.len());
            let marked = shown.iter().filter(|s| s.louder).count();
            let of = shown.len();
            let at = format!("{window:?}, {hz} Hz, noise {dbfs} dBFS");
            assert_eq!(marked, 0, "{at}: marked in {marked} of {of} frames");
            for s in shown {
                assert!((s.drawn - s.read).abs() < 1e-3, "{at}: {s:?}");
            }
        }
    }
}

/// The windows of a blend ripple differently between bins (0.0044 dB for the flat-top), so
/// the column's own value stands above the reading by that in every frame.
#[test]
fn a_steady_lone_tone_is_never_called_louder() {
    for window in WINDOWS {
        lone(window, &[-120.0, -60.0], 1.2, |_| 1.0);
    }
}

/// Silent for its first second, then moving by half a dB either way every two seconds: the
/// short windows are ahead of the longest, which the level is read from.
fn moving(t: f64) -> f64 {
    if t < 1.0 {
        0.0
    } else {
        amp(0.5 * (std::f64::consts::PI * t).sin())
    }
}

#[test]
fn a_moving_lone_tone_is_never_called_louder_hann() {
    lone(Window::Hann, &[-100.0, -60.0], 3.0, moving);
}

#[test]
fn a_moving_lone_tone_is_never_called_louder_blackman_harris() {
    lone(Window::BlackmanHarris4, &[-100.0, -60.0], 3.0, moving);
}

#[test]
fn a_moving_lone_tone_is_never_called_louder_flat_top() {
    lone(Window::FlatTop, &[-120.0, -80.0], 3.0, moving);
}

/// Another tone clear of the sine's lobe and louder than it by more than the window's
/// scallop is called louder in every frame, and the column never reads less than it: the
/// short windows, which do not part the two, beat between their sum and their difference.
#[test]
fn a_louder_tone_is_called_louder_in_every_frame() {
    let bin = f64::from(FS) / 32_768.0;
    for (window, scallop) in [
        (Window::Hann, 1.43),
        (Window::BlackmanHarris4, 0.83),
        (Window::FlatTop, 0.01),
    ] {
        for hz in [2400.3, 9871.0] {
            for apart in [6.3, 9.0] {
                for over in [3.0, 6.0, 20.0] {
                    let mut g = noise();
                    let shown = frames(window, hz, 2.0, |n| {
                        amp(-40.0) * sine(hz, n)
                            + amp(-40.0 + over) * sine(hz + apart * bin, n)
                            + 1e-5 * g()
                    });
                    let at = format!("{window:?}, {hz} Hz, {over} dB over it {apart} bins up");
                    assert!(shown.len() > 60, "{at}: {} frames", shown.len());
                    let marked = shown.iter().filter(|s| s.louder).count();
                    assert_eq!(marked, shown.len(), "{at}: frames marked");
                    let sum = 20.0 * (amp(-40.0) + amp(-40.0 + over)).log10();
                    for s in shown {
                        let range = -40.0 + over - scallop - 0.1..=sum + 0.1;
                        assert!(range.contains(&s.drawn), "{at}: {s:?}, {range:?}");
                        assert_eq!(s.drawn, s.kept, "{at}: captured");
                    }
                }
            }
        }
    }
}
