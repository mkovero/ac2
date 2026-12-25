//! The generator's sine read from spectrum measurements on the fake rig: a `spec` frame
//! carries its harmonics while the sine fires, from every spectrum, with whatever window
//! can read it, and THD+N by sine fit whatever the window and the clocks.
#![allow(clippy::unwrap_used)]

use std::time::Duration;

use ac2_audio::fake::{FakeDrive, FakePath};
use ac2_audio::{FakeBackend, FakeConfig, FakeDriver};
use ac2_proto::Command;
use ac2_proto::frame::{
    FrameData, HarmonicReading, HarmonicUnreadable, SpecHarmonics, ThdnReading,
};
use ac2_proto::model::*;
use ac2_proto::units::*;
use ac2d::Daemon;

use crate::common::*;

const T: Duration = Duration::from_secs(10);
const FFT: u32 = 4096;
const LEVEL: f64 = -20.0;
/// A bin centre of the 4096-point FFT and of the multi-resolution spectrum's longest
/// (32 768 points at 48 kHz) alike.
const ON_BIN: f64 = 85.0 * FS as f64 / FFT as f64;
const OFF_BIN: f64 = 1000.0;

struct Rig {
    h: ac2d::Handle,
    c: Client,
    sub: Sub,
    tok: LeaseToken,
    d: FakeDriver,
    _dir: tempfile::TempDir,
}

fn start(name: &str, backend: FakeBackend) -> Rig {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = steady_config(backend.clone(), inproc(name));
    cfg.session_dir = Some(dir.path().join("sessions"));
    let h = Daemon::start(cfg).unwrap();
    let (mut c, sub) = connect(&h, &[b"d/1/spec", b"d/2/spec", b"d/3/spec"]);
    c.ok(Command::StreamOpen {
        config: stream(false),
    });
    let tok = c.acquire();
    let d = driver(&backend);
    Rig {
        h,
        c,
        sub,
        tok,
        d,
        _dir: dir,
    }
}

impl Rig {
    /// A spectrum of the loopback input, started.
    fn spectrum(&mut self, resolution: SpecResolution, window: Window) -> MeasId {
        let m = self.c.measurement(Command::MeasCreate {
            config: MeasConfig {
                scope: MeasScope::Session,
                name: format!("{window:?}"),
                kind: MeasKind::Spectrum {
                    config: SpectrumConfig {
                        resolution,
                        window,
                        ..SpectrumConfig::on_input(0)
                    },
                },
                stimulus: None,
            },
        });
        self.c.ok(Command::MeasStart { meas: m.id });
        m.id
    }

    fn sine(&mut self, freq: f64, firing: bool) {
        let settings = GeneratorSettings {
            signal: Signal::Sine {
                freq: Hz(freq),
                on_bin: false,
            },
            level: Dbfs(LEVEL),
            band: None,
            outputs: vec![0],
        };
        if firing {
            self.c.sound(self.tok, settings);
        } else {
            self.c.arm(self.tok, settings);
        }
    }

    /// Runs a second of audio (the longest window, 0.68 s, filled with what plays now) and
    /// returns what the newest frame of `meas` says of the sine.
    fn reading(&mut self, meas: MeasId) -> Option<SpecHarmonics> {
        run(&mut self.d, 1.0);
        let end = end_sample(&self.d);
        let f = self
            .sub
            .frame(T, |f| {
                matches!(&f.data, FrameData::Spec(s) if s.meas == meas)
                    && f.stamp.audio_sample.0 + u64::from(FS) / 4 >= end
            })
            .expect("spec frame");
        let FrameData::Spec(s) = f.data else {
            unreachable!()
        };
        s.meta.harmonics.map(|h| *h)
    }
}

/// THD+N read, dB.
fn thd_n(h: &SpecHarmonics) -> f64 {
    match h.thd_n {
        ThdnReading::Read { ratio, .. } => ratio.0,
        ThdnReading::Unreadable { reason } => panic!("{reason:?}"),
    }
}

fn fixed() -> SpecResolution {
    SpecResolution::Fixed { fft_len: FFT }
}

#[test]
fn spectra_read_the_firing_sine_and_stop_with_it() {
    let mut r = start("harmonics", manual_rig());
    let rect = r.spectrum(fixed(), Window::Rectangular);
    assert_eq!(r.reading(rect), None, "nothing fires");
    // Armed is not firing.
    r.sine(ON_BIN, false);
    assert_eq!(r.reading(rect), None, "armed only");

    r.sine(ON_BIN, true);
    let h = r.reading(rect).expect("the sine is read");
    assert_eq!((h.f0, h.on_bin), (Hz(ON_BIN), true));
    let HarmonicReading::Read {
        fundamental,
        harmonics,
        thd,
        thd_bound,
    } = h.reading.clone()
    else {
        panic!("on a bin a rectangular window reads: {:?}", h.reading)
    };
    // The loopback is a cable: the sine comes back at the level it was sent.
    assert!((fundamental - LEVEL).abs() < 0.01, "{fundamental}");
    assert_eq!(
        harmonics.iter().map(|x| x.order).collect::<Vec<_>>(),
        (2..=10).collect::<Vec<u8>>()
    );
    // A clean sine: whatever stands above the floor is the f32 samples' rounding.
    assert!(thd.is_none_or(|t| t.0 < -120.0), "{thd:?}");
    assert!(thd_bound.is_some_and(|b| b.0 < -120.0), "{thd_bound:?}");
    assert!(thd_n(&h) < -120.0, "{:?}", h.thd_n);
    assert!(
        harmonics.iter().all(|x| x.level.0 < -120.0),
        "{harmonics:?}"
    );

    // Spectra made while the sine fires read it from their first frames.
    let bh = r.spectrum(fixed(), Window::BlackmanHarris4);
    let multi = r.spectrum(SpecResolution::MULTI, Window::Hann);
    for m in [bh, multi] {
        let h = r.reading(m).expect("read from the start");
        assert_eq!((h.f0, h.on_bin), (Hz(ON_BIN), true), "{m:?}");
        let HarmonicReading::Read { fundamental, .. } = h.reading else {
            panic!("{m:?}: {:?}", h.reading)
        };
        assert!((fundamental - LEVEL).abs() < 0.01, "{m:?}: {fundamental}");
    }

    // The frequency changes under the firing generator, to between two bins.
    r.sine(OFF_BIN, true);
    let h = r.reading(rect).expect("still a sine");
    assert_eq!((h.f0, h.on_bin), (Hz(OFF_BIN), false));
    assert_eq!(
        h.reading,
        HarmonicReading::Unreadable {
            reason: HarmonicUnreadable::RectangularOffBin
        }
    );
    assert_eq!((h.band.lo_hz, h.band.hi_hz), (Hz(20.0), Hz(20_000.0)));
    // The fit does not depend on the window: a rectangular spectrum reads THD+N between
    // bins, to the f32 samples' rounding.
    assert!(thd_n(&h) < -120.0, "{:?}", h.thd_n);
    let h = r.reading(bh).expect("still a sine");
    assert_eq!((h.f0, h.on_bin), (Hz(OFF_BIN), false));
    let HarmonicReading::Read { fundamental, .. } = h.reading else {
        panic!(
            "a Blackman-Harris window reads between bins: {:?}",
            h.reading
        )
    };
    assert!((fundamental - LEVEL).abs() < 0.01, "{fundamental}");
    assert!(thd_n(&h) < -120.0, "{:?}", h.thd_n);

    // Noise is no sine.
    r.c.arm_fire(
        r.tok,
        GeneratorSettings {
            signal: Signal::Pink,
            level: Dbfs(LEVEL),
            band: None,
            outputs: vec![0],
        },
    );
    assert_eq!(r.reading(bh), None, "pink noise");
    r.sine(OFF_BIN, true);
    assert!(r.reading(bh).is_some());
    r.c.ok(Command::GenStop {
        which: ac2_proto::model::GenWhich::All,
    });
    for m in [rect, bh, multi] {
        assert_eq!(r.reading(m), None, "stopped: {m:?}");
    }
    shutdown_driving(r.h, Some(r.d));
}

/// A path with y = x + c2·x² puts a second harmonic c2·A/2 below a sine of peak A
/// (`FakePath::nonlinearity`): the frame states it, and a distortion of that alone.
#[test]
fn a_known_second_harmonic_is_read_at_its_level() {
    const C2: f64 = 0.1;
    let backend = FakeBackend::new(FakeConfig {
        sample_rate: FS,
        block_frames: BLOCK,
        inputs: 2,
        outputs: 2,
        drive: FakeDrive::Manual,
        paths: vec![FakePath {
            nonlinearity: vec![C2],
            ..FakePath::loopback(0, 0, LOOP_DELAY)
        }],
        ..FakeConfig::default()
    })
    .unwrap();
    let mut r = start("harmonics-h2", backend);
    let bh = r.spectrum(fixed(), Window::BlackmanHarris4);
    r.sine(OFF_BIN, true);
    let h = r.reading(bh).expect("the sine is read");
    let HarmonicReading::Read {
        fundamental,
        harmonics,
        thd,
        thd_bound,
        ..
    } = h.reading.clone()
    else {
        panic!("{:?}", h.reading)
    };
    assert!((fundamental - LEVEL).abs() < 0.01, "{fundamental}");
    // 0 dBFS is a sine of peak 1.
    let peak = 10f64.powf(LEVEL / 20.0);
    let want = 20.0 * (C2 * peak / 2.0).log10();
    let second = harmonics[0];
    assert_eq!((second.order, second.resolved), (2, true));
    assert!(
        (second.level.0 - want).abs() < 0.01,
        "{second:?} for {want}"
    );
    assert!(second.floor.0 < want - 60.0, "{second:?}");
    assert!(
        harmonics[1..].iter().all(|x| x.level.0 < want - 60.0),
        "{harmonics:?}"
    );
    let thd = thd.expect("a resolved harmonic");
    assert!((thd.0 - want).abs() < 0.01, "{thd:?}");
    let thd_bound = thd_bound.expect("harmonics in the band");
    assert!(
        thd_bound.0 >= thd.0 && thd_bound.0 < want + 0.01,
        "{thd_bound:?}"
    );
    assert!((thd_n(&h) - want).abs() < 0.01, "{:?}", h.thd_n);
    shutdown_driving(r.h, Some(r.d));
}

/// A sine between bins through a device whose noise lies 110 dB under it in 20 Hz–20 kHz:
/// THD+N reads that, where a window's leakage alone would read tens of dB higher. From a
/// DAC on its own clock (50 ppm fast) the input reads the sine that much high, and THD+N
/// still reads: the fake device's resampler for that drift leaves its own residual near
/// −88 dBc, which bounds the figure there. That a drifting clock reads its noise within
/// 0.2 dB, as the locked one does here, rests on `ac2_core`'s `a_drifting_clock_reads`
/// (a clean drift, no resampler); this test shows only that the daemon passes the drift
/// through and the gates let it read.
#[test]
fn an_unlocked_sine_through_a_quiet_device_reads_its_noise() {
    let peak = 10f64.powf(LEVEL / 20.0);
    // White noise of variance σ² puts (20 kHz − 20 Hz)/(fs/2) of it in the band.
    let share = (20_000.0 - 20.0) / (f64::from(FS) / 2.0);
    let want = -110.0;
    let sigma = (peak * peak / 2.0 * 10f64.powf(want / 10.0) / share).sqrt();
    for drift_ppm in [0.0, 50.0] {
        let backend = FakeBackend::new(FakeConfig {
            sample_rate: FS,
            block_frames: BLOCK,
            inputs: 2,
            outputs: 2,
            drive: FakeDrive::Manual,
            drift_ppm,
            paths: vec![FakePath {
                noise_rms: sigma as f32,
                ..FakePath::loopback(0, 0, LOOP_DELAY)
            }],
            ..FakeConfig::default()
        })
        .unwrap();
        let mut r = start(&format!("harmonics-thdn-{drift_ppm}"), backend);
        let m = r.c.measurement(Command::MeasCreate {
            config: MeasConfig {
                scope: MeasScope::Session,
                name: "fifo".into(),
                kind: MeasKind::Spectrum {
                    config: SpectrumConfig {
                        resolution: SpecResolution::Fixed { fft_len: 16_384 },
                        averaging: SpecAveraging::Fifo { frames: 64 },
                        ..SpectrumConfig::on_input(0)
                    },
                },
                stimulus: None,
            },
        });
        r.c.ok(Command::MeasStart { meas: m.id });
        r.sine(OFF_BIN, true);
        run(&mut r.d, 4.0);
        let h = r.reading(m.id).expect("the sine");
        let ThdnReading::Read {
            ratio,
            f_fit,
            f_fit_sigma,
            close_in,
            below: None,
        } = h.thd_n
        else {
            panic!("{drift_ppm} ppm: {:?}", h.thd_n)
        };
        let off = (f_fit.0 / OFF_BIN - 1.0) * 1e6;
        assert!((off - drift_ppm).abs() < 0.1, "{off} ppm for {drift_ppm}");
        assert!(f_fit_sigma.0 < 1e-4, "{f_fit_sigma:?}");
        if drift_ppm == 0.0 {
            assert!((ratio.0 - want).abs() < 0.2, "{ratio:?} for {want}");
            assert!(close_in < 0.01, "{close_in}");
        } else {
            assert!(ratio.0 < -85.0, "{ratio:?}");
        }
        shutdown_driving(r.h, Some(r.d));
    }
}

/// Under an exponential average a new sine reads *settling*, then THD+N settles on the
/// device's noise; a retune starts it over.
#[test]
fn slow_thdn_exponential_average_settles() {
    let peak = 10f64.powf(LEVEL / 20.0);
    let share = (20_000.0 - 20.0) / (f64::from(FS) / 2.0);
    let want = -100.0;
    let sigma = (peak * peak / 2.0 * 10f64.powf(want / 10.0) / share).sqrt();
    let backend = FakeBackend::new(FakeConfig {
        sample_rate: FS,
        block_frames: BLOCK,
        inputs: 2,
        outputs: 2,
        drive: FakeDrive::Manual,
        paths: vec![FakePath {
            noise_rms: sigma as f32,
            ..FakePath::loopback(0, 0, LOOP_DELAY)
        }],
        ..FakeConfig::default()
    })
    .unwrap();
    let mut r = start("harmonics-thdn-exp", backend);
    let m = r.c.measurement(Command::MeasCreate {
        config: MeasConfig {
            scope: MeasScope::Session,
            name: "exponential".into(),
            kind: MeasKind::Spectrum {
                config: SpectrumConfig {
                    resolution: SpecResolution::Fixed { fft_len: 16_384 },
                    averaging: SpecAveraging::Exponential {
                        time_constant: Seconds(2.0),
                    },
                    ..SpectrumConfig::on_input(0)
                },
            },
            stimulus: None,
        },
    });
    r.c.ok(Command::MeasStart { meas: m.id });
    run(&mut r.d, 1.0);
    for f in [OFF_BIN, 1234.5] {
        r.sine(f, true);
        let h = r.reading(m.id).expect("the sine");
        // A second in: the 2 s average has not turned over.
        assert_eq!(h.reading, HarmonicReading::Settling, "{f}");
        run(&mut r.d, 9.0);
        let h = r.reading(m.id).expect("the sine");
        assert!(
            matches!(h.reading, HarmonicReading::Read { .. }),
            "{f}: {:?}",
            h.reading
        );
        assert!((thd_n(&h) - want).abs() < 0.2, "{f}: {:?}", h.thd_n);
    }
    shutdown_driving(r.h, Some(r.d));
}
