//! The bin lock end to end: a sine sent as typed with its lock is played on the nearest bin
//! of the shortest running spectrum's FFT, the generator state says so, and the sine
//! follows the spectra while it fires; each spectrum's lock judged from its input and the
//! clocks, and a spectrum whose fit keeps the sine off its bin dropped from the lock.
#![allow(clippy::unwrap_used)]

use std::time::{Duration, Instant};

use ac2_audio::fake::{FAKE_INPUT_ID, FAKE_OUTPUT_ID, FakeDrive, FakePath};
use ac2_audio::{FakeBackend, FakeConfig, FakeEndpoints};

use ac2_proto::Command;
use ac2_proto::frame::{FrameData, HarmonicReading, SpecHarmonics, ThdnReading, ThdnUnreadable};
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
    start_on(name, manual_rig(), stream(false))
}

/// A fake rig with one loopback whose output clock runs `drift_ppm` off its input's, its
/// inputs and outputs on one device (`Duplex`) or two (`Split`).
fn clock_rig(drift_ppm: f64, endpoints: FakeEndpoints) -> FakeBackend {
    FakeBackend::new(FakeConfig {
        sample_rate: FS,
        block_frames: BLOCK,
        inputs: 2,
        outputs: 2,
        drive: FakeDrive::Manual,
        seed: 5,
        paths: vec![FakePath::loopback(0, 0, LOOP_DELAY)],
        drift_ppm,
        drift_horizon_seconds: 120.0,
        endpoints,
        ..FakeConfig::default()
    })
    .unwrap()
}

/// A stream from the split rig's input device to its output device.
fn split_stream(loopback: bool) -> StreamConfig {
    let id = |s: &str| DeviceSelector::Id {
        id: DeviceId(s.into()),
    };
    StreamConfig {
        input_device: id(FAKE_INPUT_ID),
        output_device: id(FAKE_OUTPUT_ID),
        ..stream(loopback)
    }
}

fn start_on(name: &str, backend: FakeBackend, config: StreamConfig) -> Rig {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = steady_config(backend.clone(), inproc(name));
    cfg.session_dir = Some(dir.path().join("sessions"));
    let h = Daemon::start(cfg).unwrap();
    let (mut c, sub) = connect(&h, &[b"d/1/spec", b"d/2/spec", b"d/3/spec"]);
    c.ok(Command::StreamOpen { config });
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
        self.spectrum_of(0, fft_len)
    }

    /// A spectrum of `input`, started.
    fn spectrum_of(&mut self, input: u16, fft_len: u32) -> MeasId {
        let m = self.c.measurement(Command::MeasCreate {
            config: MeasConfig {
                scope: MeasScope::Session,
                name: format!("{fft_len}"),
                kind: MeasKind::Spectrum {
                    config: SpectrumConfig {
                        resolution: SpecResolution::Fixed { fft_len },
                        window: Window::Hann,
                        ..SpectrumConfig::on_input(input)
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

    /// What the first frame of `meas` reading the sine at `f0` says of it.
    fn first_at(&mut self, meas: MeasId, f0: f64) -> SpecHarmonics {
        run(&mut self.d, 0.2);
        let f = self
            .sub
            .frame(T, |f| {
                matches!(&f.data, FrameData::Spec(s) if s.meas == meas
                    && s.meta.harmonics.as_ref().is_some_and(|h| h.f0 == Hz(f0)))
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

fn locked(meas: MeasId, lock: BinLock) -> SpectrumBinLock {
    SpectrumBinLock { meas, lock }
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
    assert_eq!(g.played(), played(TYPED, None), "no spectrum: as typed");
    assert!(g.bin_lock.is_empty());

    let long = r.spectrum(4096);
    let g = r.generator();
    assert_eq!(g.played(), played(BIN_4096, Some(4096)));
    assert_eq!(g.bin_lock, applies(&[long]));
    let h = r.reading(long);
    assert_eq!((h.f0, h.on_bin), (Hz(BIN_4096), true));

    let short = r.spectrum(2048);
    let g = r.generator();
    assert_eq!(g.played(), played(BIN_2048, Some(2048)));
    assert_eq!(g.bin_lock, applies(&[long, short]));
    assert!(g.firing(), "retuned in place, still firing");
    // Right after the move the averaged spectrum still holds the old frequency: the
    // readings settle rather than mix the two.
    let h = r.first_at(long, BIN_2048);
    assert_eq!(
        (h.reading, h.thd_n),
        (
            HarmonicReading::Settling,
            ThdnReading::Unreadable {
                reason: ThdnUnreadable::Settling
            }
        )
    );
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
    // The move is committed before the stop is answered.
    r.c.ok(Command::MeasStop { meas: short });
    assert_eq!(r.generator().played(), played(BIN_4096, Some(4096)));

    r.c.ok(Command::GenStop {
        which: ac2_proto::model::GenWhich::All,
    });
    let g = r.generator();
    assert_eq!((g.played(), g.bin_lock.is_empty()), (None, true));
    shutdown_driving(r.h, Some(r.d));
}

/// With the lock off a sine plays as typed and never moves, whatever spectra start; the
/// lock turned on while it fires moves it onto the bin.
#[test]
fn a_sine_without_the_lock_never_moves() {
    let mut r = start("bin-lock-off");
    let long = r.spectrum(4096);
    let g = r.sine(false);
    assert_eq!(g.played(), played(TYPED, None));
    assert!(g.bin_lock.is_empty());
    r.spectrum(2048);
    let g = r.generator();
    assert_eq!(
        (g.played(), g.bin_lock.is_empty()),
        (played(TYPED, None), true)
    );
    let h = r.reading(long);
    assert_eq!(h.f0, Hz(TYPED));

    let g = r.sine(true);
    assert_eq!(g.played(), played(BIN_2048, Some(2048)));
    assert!(g.firing());
    shutdown_driving(r.h, Some(r.d));
}

/// A remote input is never on the output's clock to the sample: its spectrum does not
/// set the bin, and with no other spectrum the sine plays as typed; a local spectrum
/// beside it does.
#[test]
fn a_remote_input_does_not_set_the_bin() {
    let config = StreamConfig {
        input_channels: vec![0, 1, REMOTE_BASE],
        remote_inputs: vec![RemoteInput {
            slot: 0,
            rig: RigId(0x5eed),
            rig_name: "elsewhere".into(),
            channel: 0,
        }],
        ..stream(false)
    };
    let mut r = start_on("bin-lock-remote", manual_rig(), config);
    let remote = r.spectrum_of(REMOTE_BASE, 4096);
    let g = r.sine(true);
    let off = BinLock::DoesNotApply {
        why: LockOff::RemoteInput,
    };
    assert_eq!(g.played(), played(TYPED, None));
    assert_eq!(g.bin_lock, vec![locked(remote, off)]);
    let local = r.spectrum(4096);
    let g = r.generator();
    assert_eq!(g.played(), played(BIN_4096, Some(4096)));
    assert_eq!(
        g.bin_lock,
        vec![locked(remote, off), locked(local, BinLock::Applies)]
    );
    shutdown_driving(r.h, Some(r.d));
}

/// Inputs and outputs on two devices: with no loopback nothing says whether their clocks
/// are one, so the lock cannot tell, though the bin is taken; with a loopback the drift
/// judged over too short a span cannot tell either, and one judged long enough, without a
/// warning, applies.
#[test]
fn two_devices_cannot_tell_until_the_drift_is_judged() {
    let mut r = start_on(
        "bin-lock-split",
        clock_rig(0.0, FakeEndpoints::Split),
        split_stream(false),
    );
    let m = r.spectrum(4096);
    let g = r.sine(true);
    assert_eq!(g.played(), played(BIN_4096, Some(4096)));
    let unknown = |why| BinLock::CantTell { why };
    assert_eq!(
        g.bin_lock,
        vec![locked(m, unknown(LockUnknown::NoLoopback))]
    );
    shutdown_driving(r.h, Some(r.d));

    let mut r = start_on(
        "bin-lock-split-loop",
        clock_rig(0.0, FakeEndpoints::Split),
        split_stream(true),
    );
    let m = r.spectrum(4096);
    r.c.sound(
        r.tok,
        GeneratorSettings {
            signal: Signal::Pink,
            level: Dbfs(LEVEL),
            band: None,
            outputs: vec![0],
        },
    );
    r.drive_until("a drift on a short span", |s| {
        s.timing.drift.is_some_and(|d| d.span.0 < 8.0)
    });
    let g = r.sine(true);
    assert_eq!(g.played(), played(BIN_4096, Some(4096)));
    assert_eq!(
        g.bin_lock,
        vec![locked(m, unknown(LockUnknown::DriftSpanShort))]
    );
    // The drift is the pink's: judged long enough it says one clock.
    r.c.ok(Command::GenStop {
        which: ac2_proto::model::GenWhich::All,
    });
    r.c.sound(
        r.tok,
        GeneratorSettings {
            signal: Signal::Pink,
            level: Dbfs(LEVEL),
            band: None,
            outputs: vec![0],
        },
    );
    r.drive_until("the drift judged", |s| {
        s.timing
            .drift
            .is_some_and(|d| d.span.0 >= 10.0 && !d.warning)
    });
    let g = r.sine(true);
    assert_eq!(g.bin_lock, applies(&[m]));
    shutdown_driving(r.h, Some(r.d));
}

/// The output 50 ppm off the input: the drift says another clock, so the lock does not
/// apply and the sine plays as typed.
#[test]
fn another_clock_by_drift_plays_as_typed() {
    let mut r = start_on(
        "bin-lock-drift",
        clock_rig(-50.0, FakeEndpoints::Split),
        split_stream(true),
    );
    let m = r.spectrum(4096);
    r.c.sound(
        r.tok,
        GeneratorSettings {
            signal: Signal::Pink,
            level: Dbfs(LEVEL),
            band: None,
            outputs: vec![0],
        },
    );
    r.drive_until("another clock", |s| {
        s.timing.drift.is_some_and(|d| d.warning)
    });
    let g = r.sine(true);
    assert_eq!(g.played(), played(TYPED, None));
    assert_eq!(
        g.bin_lock,
        vec![locked(
            m,
            BinLock::DoesNotApply {
                why: LockOff::OtherClock
            }
        )]
    );
    shutdown_driving(r.h, Some(r.d));
}

/// One device whose output runs 50 ppm off its input (a bridge putting another crystal in
/// one callback): the callback claims one clock, so the lock applies and the sine goes on
/// the bin, until the spectrum's fit reads it off the bin. Then that spectrum is dropped
/// from the lock and the firing sine moves back to the frequency typed, in place; the
/// judgement holds until the sine fires anew.
#[test]
fn a_fit_off_the_bin_drops_the_spectrum_and_moves_the_sine() {
    let mut r = start_on(
        "bin-lock-fit",
        clock_rig(-50.0, FakeEndpoints::Duplex),
        stream(false),
    );
    let m = r.spectrum(4096);
    let g = r.sine(true);
    assert_eq!(g.played(), played(BIN_4096, Some(4096)));
    assert_eq!(g.bin_lock, applies(&[m]));
    let off = BinLock::DoesNotApply {
        why: LockOff::FitOffBin,
    };
    r.drive_until("the fit off the bin", |s| {
        s.generator.bin_lock == vec![locked(m, off)]
    });
    let g = r.generator();
    assert!(g.firing(), "moved in place");
    assert_eq!(g.played(), played(TYPED, None));
    run(&mut r.d, 1.0);
    assert_eq!(r.generator().bin_lock, vec![locked(m, off)], "latched");

    r.c.ok(Command::GenStop {
        which: ac2_proto::model::GenWhich::All,
    });
    let g = r.sine(true);
    assert_eq!(g.played(), played(BIN_4096, Some(4096)), "fired anew");
    assert_eq!(g.bin_lock, applies(&[m]));
    shutdown_driving(r.h, Some(r.d));
}

impl Rig {
    /// Drives audio half a second at a time, keeping the lease, until the state says
    /// `done`; 60 s of audio at most.
    fn drive_until(&mut self, what: &str, done: impl Fn(&State) -> bool) {
        let start = Instant::now();
        for _ in 0..120 {
            run(&mut self.d, 0.5);
            self.c.ok(Command::GenRefresh {
                lease_token: self.tok,
            });
            let s = self.c.state();
            if done(&s) {
                return;
            }
        }
        panic!(
            "never {what} ({:?}): {:?}",
            start.elapsed(),
            self.c.state().timing
        );
    }
}
