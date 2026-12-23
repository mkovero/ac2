//! What the plate is told of a sine another tone stands beside, of one that is not there, and
//! that a sine alone is told nothing but its figures.

use ac2_audio::BlockFlags;
use ac2_core::harmonics::{Harmonics, read_harmonics};
use ac2_proto::frame::{HarmonicReading, HarmonicUnreadable, ThdnReading, ThdnUnreadable};
use ac2_proto::model::{
    Resolution, SmoothingFraction, SpecAveraging, SpecLevel, SpecResolution, Window,
};
use ac2_proto::units::{MeasId, Rev};

use super::*;

const WINDOWS: [Window; 3] = [Window::Hann, Window::BlackmanHarris4, Window::FlatTop];
const FIXED: SpecResolution = SpecResolution::Fixed { fft_len: 65_536 };
const SHORT: SpecResolution = SpecResolution::Fixed { fft_len: 8192 };
const AVERAGINGS: [SpecAveraging; 2] = [SpecAveraging::Off, SpecAveraging::Fifo { frames: 8 }];

fn amp(dbfs: f64) -> f64 {
    10f64.powf(dbfs / 20.0)
}

/// White noise of RMS 1.
fn noise(mut seed: u64) -> impl FnMut() -> f64 {
    move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        ((seed >> 11) as f64 / (1u64 << 53) as f64 - 0.5) * 12f64.sqrt()
    }
}

/// A spectrum of an input at `fs` while the generator fires a sine at `hz`.
#[derive(Debug, Clone, Copy)]
struct Of {
    resolution: SpecResolution,
    window: Window,
    averaging: SpecAveraging,
    fs: u32,
    hz: f64,
}

impl Of {
    /// Every frame's reading of `seconds` of `signal` (of the time in s), and the plain sums of
    /// the lobes it is made of.
    fn summed(
        self,
        seconds: f64,
        mut signal: impl FnMut(f64) -> f64,
    ) -> Vec<(SpecHarmonics, Harmonics)> {
        const BLOCK: u32 = 256;
        let cfg = WireConfig {
            input: 0,
            resolution: self.resolution,
            window: self.window,
            averaging: self.averaging,
            smoothing: None,
            level: SpecLevel::Tone,
            display: Default::default(),
        };
        let cal = InputCal::none();
        let mut s =
            Spectrum::new(MeasId(1), cfg, self.fs, BLOCK, 0, cal, Rev(1)).expect("spectrum");
        s.set_tone(ToneFeed::Sine(SineTone {
            hz: self.hz,
            latency: 0,
        }));
        let (mut out, mut seen) = (Vec::new(), s.generation);
        for b in 0..(seconds * f64::from(self.fs / BLOCK)) as u64 {
            let start = b * u64::from(BLOCK);
            let data = (start..start + u64::from(BLOCK))
                .map(|n| signal(n as f64 / f64::from(self.fs)) as f32)
                .collect();
            s.push(&Block::new(start, BLOCK, 1, BlockFlags::NONE, 1, data));
            if s.generation != seen && s.fill_power() {
                seen = s.generation;
                let Some(spectrum) = s.engine.finest().average() else {
                    continue;
                };
                let summed = read_harmonics(
                    &spectrum,
                    conv::window(self.window),
                    self.hz,
                    HARMONIC_MAX_ORDER,
                );
                let h = s.harmonics().map(|h| *h);
                out.extend(h.map(|h| (h, summed.expect("a sine"))));
            }
        }
        out
    }

    fn frames(self, seconds: f64, signal: impl FnMut(f64) -> f64) -> Vec<SpecHarmonics> {
        self.summed(seconds, signal)
            .into_iter()
            .map(|f| f.0)
            .collect()
    }

    /// `frames` of `tones` (Hz, dBFS) and noise at `floor` dBFS.
    fn tones(self, seconds: f64, tones: &[(f64, f64)], floor: f64) -> Vec<SpecHarmonics> {
        let mut g = noise(0x0AC2_1223);
        self.frames(seconds, |t| {
            tones.iter().map(|&(f, db)| sine(f, db, t)).sum::<f64>() + amp(floor) * g()
        })
    }

    /// The bin width of the FFT the sine is read from.
    fn bin(self) -> f64 {
        let n = match self.resolution {
            SpecResolution::Fixed { fft_len } => fft_len,
            SpecResolution::Multi { .. } if self.fs > 48_000 => 65_536,
            SpecResolution::Multi { .. } => 32_768,
        };
        f64::from(self.fs) / f64::from(n)
    }
}

fn sine(hz: f64, dbfs: f64, t: f64) -> f64 {
    amp(dbfs) * (std::f64::consts::TAU * (hz * t).fract()).sin()
}

/// What a frame says of the sine, with every figure left out.
fn state(h: &SpecHarmonics) -> String {
    let sine = match &h.reading {
        HarmonicReading::Read {
            harmonics,
            thd,
            thd_bound,
            ..
        } => {
            let others: Vec<u8> = harmonics
                .iter()
                .filter(|k| k.other_tone)
                .map(|k| k.order)
                .collect();
            let thd = thd.is_some() || thd_bound.is_some();
            format!("read, others at {others:?}, thd {thd}")
        }
        r => format!("{r:?}"),
    };
    let thd_n = match h.thd_n {
        ThdnReading::Read { .. } => "read".to_owned(),
        ThdnReading::Unreadable { reason } => match reason {
            // The fit's own account of a sine it cannot hold is not this test's.
            ThdnUnreadable::NotSteady { .. } | ThdnUnreadable::Settling => "unsettled".to_owned(),
            ThdnUnreadable::OffNominal { .. } => "off".to_owned(),
            r => format!("{r:?}"),
        },
    };
    format!("{sine}; thd+n {thd_n}")
}

/// How often the states of `frames` change.
fn changes(frames: &[SpecHarmonics]) -> usize {
    let states: Vec<String> = frames.iter().map(state).collect();
    states.windows(2).filter(|w| w[0] != w[1]).count()
}

/// Every frame of a sine at -20 dBFS, its second harmonic at each of `levels` dBc and its third
/// 5 dB lower, gives each lobe's plain sum.
fn alone_and_own(of: Of, levels: &[f64], floor: f64) {
    for &dbc in levels {
        let f = of.hz;
        let tones = [(f, -20.0), (2.0 * f, dbc - 20.0), (3.0 * f, dbc - 25.0)];
        let mut g = noise(0x0AC2_1223);
        let frames = of.summed(9.0 / of.bin(), |t| {
            tones.iter().map(|&(f, db)| sine(f, db, t)).sum::<f64>() + amp(floor) * g()
        });
        let at = format!("{of:?}, {dbc} dBc in {floor}");
        assert!(frames.len() > 8, "{at}: {} frames", frames.len());
        for (h, summed) in &frames {
            let HarmonicReading::Read {
                fundamental,
                harmonics,
                thd,
                ..
            } = &h.reading
            else {
                panic!("{at}: {:?}", h.reading)
            };
            let db = |ratio: f64| 10.0 * ratio.log10();
            let own = ac2_core::spectrum::power_dbfs(summed.fundamental);
            assert!(
                (fundamental - own).abs() < 1e-9,
                "{at}: {fundamental}, {own}"
            );
            assert_eq!(harmonics.len(), summed.harmonics.len(), "{at}");
            for (k, s) in harmonics.iter().zip(&summed.harmonics) {
                let level = db(s.power / summed.fundamental);
                assert!((k.level.0 - level).abs() < 1e-9, "{at}: {k:?}, {level}");
                assert!(!k.other_tone, "{at}: {k:?}");
                // A harmonic at the noise may lose its bin to it, and is then a bound.
                let bound = s.resolved && k.level.0 - k.floor.0 < 16.0;
                assert!(k.resolved == s.resolved || bound, "{at}: {k:?}");
            }
            if summed.thd_clear && db(summed.thd) > -140.0 {
                let thd = thd.expect("a figure").0;
                assert!((thd - db(summed.thd)).abs() < 1e-9, "{at}: {thd}");
            }
            let other = ThdnReading::Unreadable {
                reason: ThdnUnreadable::OtherTone,
            };
            assert_ne!(h.thd_n, other, "{at}");
        }
    }
}

/// A device's second and third harmonic are its sine's, and every figure of a clean sine is
/// what it was, however it is read.
#[test]
fn a_clean_sine_and_its_own_distortion_keep_every_figure() {
    for window in WINDOWS {
        for averaging in AVERAGINGS {
            let of = |resolution, fs, hz| Of {
                resolution,
                window,
                averaging,
                fs,
                hz,
            };
            alone_and_own(of(SHORT, 48_000, 1000.0), &[-20.0, -60.0, -90.0], -160.0);
            alone_and_own(of(SHORT, 48_000, 1000.0), &[-20.0, -60.0, -100.0], -90.0);
        }
    }
}

#[test]
fn slow_a_clean_sine_and_its_own_distortion_keep_every_figure() {
    for window in WINDOWS {
        for averaging in AVERAGINGS {
            for (resolution, fs) in [
                (FIXED, 48_000),
                (SHORT, 96_000),
                (SpecResolution::MULTI, 48_000),
                (SpecResolution::MULTI, 96_000),
            ] {
                let of = Of {
                    resolution,
                    window,
                    averaging,
                    fs,
                    hz: 1000.0,
                };
                alone_and_own(of, &[-20.0, -60.0, -90.0], -160.0);
                alone_and_own(of, &[-40.0, -80.0, -100.0], -90.0);
            }
        }
    }
}

/// Mains hum with its harmonics, and its sidebands about the sine and its harmonics, beside a
/// 1 kHz sine: nothing is called another tone.
#[test]
fn hum_and_its_sidebands_are_no_other_tone() {
    for window in WINDOWS {
        for resolution in [SHORT, SpecResolution::MULTI] {
            let of = Of {
                resolution,
                window,
                averaging: SpecAveraging::Off,
                fs: 48_000,
                hz: 1000.0,
            };
            let mut tones = vec![(1000.0, -20.0), (2000.0, -70.0), (3000.0, -80.0)];
            for k in 1..=30 {
                tones.push((50.0 * f64::from(k), -70.0 - 20.0 * f64::from(k).log10()));
            }
            for (f, db) in [(1000.0, -90.0), (2000.0, -90.0), (3000.0, -95.0)] {
                tones.extend([-100.0, -50.0, 50.0, 100.0].map(|d| (f + d, db)));
            }
            let frames = of.tones(4.0, &tones, -110.0);
            for h in frames
                .iter()
                .filter(|h| h.reading != HarmonicReading::Settling)
            {
                let s = state(h);
                assert!(s.starts_with("read, others at [], thd true"), "{of:?}: {s}");
            }
            assert!(state(frames.last().expect("frames")).ends_with("thd+n read"));
        }
    }
}

/// Another tone beside the generator's sine: no frame gives a level more than 1.3 dB off the
/// sine's own, and a moment later the plate says so and gives no figure at all.
#[test]
fn another_tone_beside_the_sine_leaves_no_figure() {
    for window in WINDOWS {
        for averaging in AVERAGINGS {
            for (resolution, own, other, apart) in [
                // 2.7 bins; the neighbour column; 5 Hz in a multi-resolution spectrum.
                (FIXED, -42.0, -12.0, 2.7 * 48_000.0 / 65_536.0),
                (FIXED, -40.0, -10.0, 2.0),
                (SpecResolution::MULTI, -42.0, -12.0, 5.0),
            ] {
                let of = Of {
                    resolution,
                    window,
                    averaging,
                    fs: 48_000,
                    hz: 1000.0,
                };
                let frames = of.tones(6.0, &[(1000.0, own), (1000.0 + apart, other)], -100.0);
                for h in &frames {
                    if let HarmonicReading::Read { fundamental, .. } = h.reading {
                        let at = format!("{of:?} {apart} Hz: {fundamental}");
                        assert!((fundamental - own).abs() < 1.3, "{at}");
                    }
                }
                let last = &frames[frames.len() * 2 / 3..];
                for h in last {
                    let s = state(h);
                    assert!(
                        s.contains("OtherTone") && !s.ends_with("read"),
                        "{of:?} {apart} Hz: {s}"
                    );
                }
            }
        }
    }
}

/// Another tone beside the second harmonic: that harmonic has no figure, nor have the THD and
/// THD+N it is in; the sine and its third harmonic keep theirs.
#[test]
fn another_tone_beside_a_harmonic_takes_its_figure_and_the_sums() {
    for window in WINDOWS {
        for averaging in AVERAGINGS {
            for resolution in [FIXED, SpecResolution::MULTI] {
                let of = Of {
                    resolution,
                    window,
                    averaging,
                    fs: 48_000,
                    hz: 1000.0,
                };
                let beside = 2000.0 + 2.7 * of.bin();
                let tones = [
                    (1000.0, -20.0),
                    (2000.0, -72.0),
                    (3000.0, -80.0),
                    (beside, -26.0),
                ];
                let frames = of.tones(5.0, &tones, -110.0);
                for h in frames
                    .iter()
                    .filter(|h| h.reading != HarmonicReading::Settling)
                {
                    let s = state(h);
                    assert!(
                        s.starts_with("read, others at [2], thd false"),
                        "{of:?}: {s}"
                    );
                    assert!(!s.ends_with("thd+n read"), "{of:?}: {s}");
                    let HarmonicReading::Read {
                        fundamental,
                        harmonics,
                        ..
                    } = &h.reading
                    else {
                        unreachable!("read");
                    };
                    assert!((fundamental + 20.0).abs() < 0.01, "{of:?}: {fundamental}");
                    let third = harmonics[1].level.0;
                    assert!((third + 60.0).abs() < 0.1, "{of:?}: {third}");
                }
            }
        }
    }
}

/// A tone beside a harmonic far under the others leaves the sums, which it does not move.
#[test]
fn another_tone_beside_a_negligible_harmonic_leaves_the_sums() {
    let of = Of {
        resolution: FIXED,
        window: Window::Hann,
        averaging: SpecAveraging::Off,
        fs: 48_000,
        hz: 1000.0,
    };
    let tones = [
        (1000.0, -20.0),
        (2000.0, -60.0),
        (5000.0, -105.0),
        (5001.5, -100.0),
    ];
    let frames = of.tones(5.0, &tones, -130.0);
    let s = state(frames.last().expect("frames"));
    assert_eq!(s, "read, others at [5], thd true; thd+n read");
}

/// The generator fires and nothing arrives: said once, and it stays said.
#[test]
fn a_sine_that_does_not_arrive_is_said_not_to_be_there() {
    for window in WINDOWS {
        for resolution in [SHORT, SpecResolution::MULTI] {
            let of = Of {
                resolution,
                window,
                averaging: SpecAveraging::Off,
                fs: 48_000,
                hz: 1000.0,
            };
            let frames = of.tones(11.0, &[], -60.0);
            let named = frames
                .iter()
                .filter(|h| matches!(h.reading, HarmonicReading::Read { .. }))
                .count();
            assert_eq!(named, 0, "{of:?}: of {}", frames.len());
            assert!(changes(&frames) <= 2, "{of:?}: {}", changes(&frames));
            let last = frames.last().expect("frames");
            let missing = HarmonicReading::Unreadable {
                reason: HarmonicUnreadable::NoFundamental,
            };
            assert_eq!(last.reading, missing, "{of:?}");
            let none = ThdnReading::Unreadable {
                reason: ThdnUnreadable::NoSine,
            };
            assert_eq!(last.thd_n, none, "{of:?}");
        }
    }
}

/// A step of the generator's own level, up or down, is at no moment another tone.
#[test]
fn a_level_step_is_no_other_tone() {
    for window in WINDOWS {
        for step in [-30.0, -6.0, 6.0] {
            let of = Of {
                resolution: SHORT,
                window,
                averaging: SpecAveraging::Off,
                fs: 48_000,
                hz: 1000.0,
            };
            let mut g = noise(7);
            let frames = of.frames(4.0, |t| {
                sine(1000.0, if t < 2.0 { -30.0 } else { -30.0 + step }, t) + amp(-100.0) * g()
            });
            for h in &frames {
                assert!(
                    !state(h).contains("Unreadable"),
                    "{window:?} {step} dB: {}",
                    state(h)
                );
            }
            let last = frames.last().expect("frames");
            assert!(
                matches!(last.reading, HarmonicReading::Read { .. }),
                "{window:?} {step} dB"
            );
        }
    }
}

/// Another tone at every level through the thresholds beside the sine and beside its second
/// harmonic, steady: what is said settles and then stays.
#[test]
fn slow_a_steady_input_is_told_one_thing() {
    let (mut runs, mut moved, mut most) = (0, 0, 0);
    for window in WINDOWS {
        for order in [1.0, 2.0] {
            for apart in [1.3, 2.7] {
                for rel in (-34..=6).step_by(4) {
                    let of = Of {
                        resolution: SHORT,
                        window,
                        averaging: SpecAveraging::Off,
                        fs: 48_000,
                        hz: 1000.0,
                    };
                    let level = if order < 2.0 { -20.0 } else { -60.0 };
                    let tones = [
                        (1000.0, -20.0),
                        (2000.0, -60.0),
                        (order * 1000.0 + apart * of.bin(), level + f64::from(rel)),
                    ];
                    let frames = of.tones(12.0, &tones, -90.0);
                    let n = changes(&frames[frames.len() / 4..]);
                    runs += 1;
                    moved += usize::from(n > 0);
                    most = most.max(n);
                    if n > 0 {
                        println!("{window:?} H{order} {apart} bins {rel} dB: {n} changes");
                    }
                }
            }
        }
    }
    println!("{moved} of {runs} steady inputs change what is said, at most {most} times in 9 s");
    assert!(
        most <= 2 && moved * 20 <= runs,
        "{moved} of {runs}, at most {most}"
    );
}

/// Another clock's sine, up to 100 ppm off, is the generator's and not another tone.
#[test]
fn another_clocks_sine_is_read() {
    for window in WINDOWS {
        for (hz, ppm) in [(1000.0, 100.0), (1000.0, -100.0), (5000.0, 50.0)] {
            let of = Of {
                resolution: SpecResolution::MULTI,
                window,
                averaging: SpecAveraging::Off,
                fs: 48_000,
                hz,
            };
            let f = hz * (1.0 + ppm * 1e-6);
            let frames = of.tones(
                5.0,
                &[(f, -20.0), (2.0 * f, -60.0), (3.0 * f, -70.0)],
                -100.0,
            );
            for h in frames
                .iter()
                .filter(|h| h.reading != HarmonicReading::Settling)
            {
                let s = state(h);
                assert!(
                    s.starts_with("read, others at [], thd true"),
                    "{of:?} {ppm} ppm: {s}"
                );
            }
        }
    }
}

/// Where a tone stands in its log column says nothing of the curve beside it: its lobe is out
/// of the smoothing in every column it reaches into, and those clear of it keep their floor,
/// live and captured, but for the window's own side lobes.
#[test]
fn a_smoothed_multi_resolution_floor_holds_nothing_of_the_tone() {
    for (window, most) in [
        (Window::Hann, -55.0),
        (Window::BlackmanHarris4, -90.0),
        (Window::FlatTop, -90.0),
    ] {
        for grid in [Resolution::Twelfth, Resolution::FortyEighth] {
            for near in [1000.0, 8000.0, 13_500.0] {
                for step in [0.0, 1.0, 3.0, 5.0, 8.0] {
                    let hz = near * 2f64.powf(step / 480.0);
                    let cfg = WireConfig {
                        input: 0,
                        resolution: SpecResolution::Multi { grid },
                        window,
                        averaging: SpecAveraging::Off,
                        smoothing: Some(SmoothingFraction::Sixth),
                        level: SpecLevel::Tone,
                        display: Default::default(),
                    };
                    let cal = InputCal::none();
                    let mut s = Spectrum::new(MeasId(1), cfg.clone(), 48_000, 256, 0, cal, Rev(1))
                        .expect("spectrum");
                    s.set_tone(ToneFeed::Sine(SineTone { hz, latency: 0 }));
                    let mut g = noise(5);
                    for start in (0..72_000).step_by(256) {
                        let data = (start..start + 256)
                            .map(|n| sine(hz, -20.0, n as f64 / 48_000.0) + amp(-80.0) * g())
                            .map(|v| v as f32)
                            .collect();
                        s.push(&Block::new(start, 256, 1, BlockFlags::NONE, 1, data));
                    }
                    assert!(s.fill_power());
                    let h = s.harmonics().expect("a sine");
                    let live = s.live_levels(Some(&h));
                    let meta = s.meta(0, Some(h), None);
                    let kept = captured_tones(&meta, &cfg, &capture_grid(&cfg, 48_000));
                    let Engine::Multi(e) = &s.engine else {
                        unreachable!("multi-resolution");
                    };
                    let half = conv::window(window).lobe_half_width() as f64;
                    let half = half * e.analyzer.ladder().cell_hz(hz);
                    for (i, level) in live.iter().enumerate() {
                        let (lo, hi) = e.grid.edges(i);
                        let at = format!("{window:?} {grid:?} {hz:.1} Hz, column {i}: {level}");
                        let inside = lo < hz + half && hi > hz - half;
                        assert!(inside || f64::from(*level) < most, "{at}");
                        let lobe = kept[0].lobe;
                        let f = e.grid.frequency(i);
                        assert_eq!(inside, lobe.lo_hz.0 < f && f < lobe.hi_hz.0, "{at}");
                    }
                }
            }
        }
    }
}
