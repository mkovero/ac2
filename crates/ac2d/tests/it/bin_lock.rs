//! The bin lock end to end: a sine sent as typed with its lock is played on the nearest bin
//! of the shortest running spectrum's FFT, the generator state says so, and the sine
//! follows the spectra while it fires.
#![allow(clippy::unwrap_used)]

use std::time::Duration;

use ac2_proto::Command;
use ac2_proto::frame::{FrameData, HarmonicReading, SpecHarmonics, ThdnReading};
use ac2_proto::model::*;
use ac2_proto::units::*;
use ac2d::Daemon;

use crate::common::*;

const T: Duration = Duration::from_secs(10);
const LEVEL: f64 = -20.0;
const TYPED: f64 = 1000.0;
/// The bin nearest 1 kHz of the 4096-point FFT at 48 kHz (11.72 Hz apart): the 85th.
const BIN_4096: f64 = 85.0 * FS as f64 / 4096.0;
/// Of the 2048-point FFT (23.44 Hz apart): the 43rd.
const BIN_2048: f64 = 43.0 * FS as f64 / 2048.0;

struct Rig {
    h: ac2d::Handle,
    c: Client,
    sub: Sub,
    tok: LeaseToken,
    d: ac2_audio::FakeDriver,
    _dir: tempfile::TempDir,
}

fn start(name: &str) -> Rig {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let backend = manual_rig();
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
    fn spectrum(&mut self, fft_len: u32) -> MeasId {
        let m = self.c.measurement(Command::MeasCreate {
            config: MeasConfig {
                scope: MeasScope::Session,
                name: format!("{fft_len}"),
                kind: MeasKind::Spectrum {
                    config: SpectrumConfig {
                        resolution: SpecResolution::Fixed { fft_len },
                        window: Window::Hann,
                        ..SpectrumConfig::on_input(0)
                    },
                },
                stimulus: None,
            },
        });
        self.c.ok(Command::MeasStart { meas: m.id });
        m.id
    }

    fn sine(&mut self, on_bin: bool) -> Generator {
        self.c.sound(
            self.tok,
            GeneratorSettings {
                signal: Signal::Sine {
                    freq: Hz(TYPED),
                    on_bin,
                },
                level: Dbfs(LEVEL),
                band: None,
                outputs: vec![0],
            },
        )
    }

    fn generator(&mut self) -> Generator {
        self.c.state().generator
    }

    /// A second of audio, then what the newest frame of `meas` says of the sine.
    fn reading(&mut self, meas: MeasId) -> SpecHarmonics {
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
        *s.meta.harmonics.expect("a sine fires")
    }
}

fn played(freq: f64, bins_of: Option<u32>) -> Option<Played> {
    Some(Played {
        freq: Hz(freq),
        bins_of,
    })
}

fn applies(meas: &[MeasId]) -> Vec<SpectrumBinLock> {
    meas.iter()
        .map(|&meas| SpectrumBinLock {
            meas,
            lock: BinLock::Applies,
        })
        .collect()
}

/// A sine with no spectrum running plays as typed; once one runs it moves onto its bin,
/// and onto the shorter FFT's bin when a second spectrum starts: in place, at the same
/// level, read clean by every spectrum. The fake device runs its inputs and outputs in one
/// callback, so the lock applies to each.
#[test]
fn a_locked_sine_follows_the_running_spectra() {
    let mut r = start("bin-lock-follows");
    let g = r.sine(true);
    assert_eq!(g.played, played(TYPED, None), "no spectrum: as typed");
    assert!(g.bin_lock.is_empty());

    let long = r.spectrum(4096);
    let g = r.generator();
    assert_eq!(g.played, played(BIN_4096, Some(4096)));
    assert_eq!(g.bin_lock, applies(&[long]));
    let h = r.reading(long);
    assert_eq!((h.f0, h.on_bin), (Hz(BIN_4096), true));

    let short = r.spectrum(2048);
    let g = r.generator();
    assert_eq!(g.played, played(BIN_2048, Some(2048)));
    assert_eq!(g.bin_lock, applies(&[long, short]));
    assert!(g.firing, "retuned in place, still firing");
    for m in [long, short] {
        let h = r.reading(m);
        assert_eq!(h.f0, Hz(BIN_2048), "{m:?}");
        let HarmonicReading::Read { fundamental, .. } = h.reading else {
            panic!("{m:?}: {:?}", h.reading)
        };
        assert!((fundamental - LEVEL).abs() < 0.01, "{m:?}: {fundamental}");
        let ThdnReading::Read { ratio, .. } = h.thd_n else {
            panic!("{m:?}: {:?}", h.thd_n)
        };
        assert!(ratio.0 < -120.0, "{m:?}: {ratio:?}");
    }

    // The shorter spectrum stops: back onto the longer one's bin.
    r.c.ok(Command::MeasStop { meas: short });
    assert_eq!(r.generator().played, played(BIN_4096, Some(4096)));

    r.c.ok(Command::GenStop);
    let g = r.generator();
    assert_eq!((g.played, g.bin_lock.is_empty()), (None, true));
    shutdown_driving(r.h, Some(r.d));
}

/// With the lock off a sine plays as typed and never moves, whatever spectra start; the
/// lock turned on while it fires moves it onto the bin.
#[test]
fn a_sine_without_the_lock_never_moves() {
    let mut r = start("bin-lock-off");
    let long = r.spectrum(4096);
    let g = r.sine(false);
    assert_eq!(g.played, played(TYPED, None));
    assert!(g.bin_lock.is_empty());
    r.spectrum(2048);
    let g = r.generator();
    assert_eq!(
        (g.played, g.bin_lock.is_empty()),
        (played(TYPED, None), true)
    );
    let h = r.reading(long);
    assert_eq!(h.f0, Hz(TYPED));

    let g = r.sine(true);
    assert_eq!(g.played, played(BIN_2048, Some(2048)));
    assert!(g.firing);
    shutdown_driving(r.h, Some(r.d));
}
