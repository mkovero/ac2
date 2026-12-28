use crate::backend::{Backend, DeviceId, DeviceSelector, Direction, Presence};

use super::analog::{Compressor, SINC_HALF, SINC_PHASES, sinc_table};
use super::*;

/// The probe sees what a server socket would show: gone while vanished, there while
/// stalled, a new generation once back; another device is never there.
#[test]
fn probe_follows_the_outages() {
    let b = FakeBackend::new(FakeConfig::default()).expect("fake");
    let any = DeviceSelector::Default;
    let p0 = b.probe(&any);
    assert!(matches!(p0, Presence::Present { .. }));
    b.vanish(None);
    assert_eq!(b.probe(&any), Presence::Absent);
    b.restore();
    let p1 = b.probe(&any);
    assert!(matches!(p1, Presence::Present { .. }) && p1 != p0);
    b.stall(None);
    let p2 = b.probe(&any);
    assert!(matches!(p2, Presence::Present { .. }) && p2 != p1);
    b.restore();
    assert!(b.probe(&any) != p2);
    let other = DeviceSelector::Id(DeviceId("elsewhere".into()));
    assert_eq!(b.probe(&other), Presence::Absent);
}

#[test]
fn config_validation() {
    let bad = |c: FakeConfig| FakeBackend::new(c).err();
    assert_eq!(
        bad(FakeConfig {
            block_frames: 0,
            ..FakeConfig::default()
        }),
        Some(FakeConfigError::Zero("block_frames"))
    );
    assert!(matches!(
        bad(FakeConfig {
            paths: vec![FakePath::loopback(2, 0, 0)],
            ..FakeConfig::default()
        }),
        Some(FakeConfigError::PathChannel {
            direction: Direction::Output,
            ..
        })
    ));
    assert_eq!(
        bad(FakeConfig {
            faults: vec![
                FakeFault::DropOutputFrames {
                    at_output_sample: 100,
                    frames: 10
                },
                FakeFault::RepeatOutputFrames {
                    at_output_sample: 105,
                    frames: 10
                },
            ],
            ..FakeConfig::default()
        }),
        Some(FakeConfigError::OutputFaults)
    );
    assert!(
        bad(FakeConfig {
            drift_ppm: f64::NAN,
            ..FakeConfig::default()
        })
        .is_some()
    );
}

#[test]
fn sinc_rows_have_unit_dc_gain_and_integer_phase_is_a_unit_impulse() {
    let t = sinc_table();
    let taps = 2 * SINC_HALF;
    for p in [0, 1, SINC_PHASES / 2, SINC_PHASES] {
        let s: f32 = t[p * taps..(p + 1) * taps].iter().sum();
        assert!((s - 1.0).abs() < 1e-5);
    }
    let row0 = &t[..taps];
    assert!((row0[SINC_HALF - 1] - 1.0).abs() < 1e-6);
    assert!(
        row0.iter()
            .enumerate()
            .all(|(k, v)| k == SINC_HALF - 1 || v.abs() < 1e-6)
    );
}

/// The start-up stamp error is the stated offset at the first frame and gone a few time
/// constants on; without it every stamp is host time.
#[test]
fn a_start_up_stamp_error_decays_away() {
    let rate = 48_000_u64;
    let cfg = FakeConfig {
        start_stamp_error: Some(StartStampError {
            offset_ns: 2e6,
            decay_s: 0.5,
        }),
        ..FakeConfig::default()
    };
    let err = |f: u64| cfg.capture_ns(f) as i64 - cfg.host_ns(f) as i64;
    assert_eq!(err(0), 2_000_000);
    assert!((err(rate / 2) - 735_759).abs() <= 1, "{}", err(rate / 2));
    assert_eq!(err(10 * rate), 0);
    let exact = FakeConfig::default();
    assert_eq!(exact.capture_ns(rate), exact.host_ns(rate));
    assert_eq!(
        FakeBackend::new(FakeConfig {
            start_stamp_error: Some(StartStampError {
                offset_ns: 1e6,
                decay_s: 0.0,
            }),
            ..FakeConfig::default()
        })
        .err(),
        Some(FakeConfigError::BadNumber("start_stamp_error"))
    );
}

/// The compressor's gain and DC on a sine that steps over its threshold and back are the closed
/// forms its description states, from the second sample after each step on.
#[test]
fn a_compressor_follows_its_law() {
    let fs = 48_000.0;
    let law = FakeCompressor {
        threshold_dbfs: -30.0,
        ratio: 4.0,
        attack_s: 0.005,
        release_s: 0.03,
        detector_hz: 1000.0,
        thump_per_db: 0.001,
        thump_decay_s: 0.1,
    };
    let mut c = Compressor::new(law, fs);
    let (burst, end) = (4800_i64, 9600_i64);
    let x = |n: i64| {
        let peak = if (burst..end).contains(&n) {
            0.3
        } else {
            0.005
        };
        (peak * (std::f64::consts::TAU * n as f64 / 48.0).sin()) as f32
    };
    let full = 0.75 * (20.0 * 0.3f64.log10() + 30.0);
    let dc = |g: f64, tau: f64, t: f64| {
        0.001 * g / tau * ((-t / 0.1).exp() - (-t / tau).exp()) / (1.0 / tau - 10.0)
    };
    for n in 1..19_200 {
        // The gain and the DC apart: what a steady 1 comes out as, less what a 0 does.
        let mut silent = c.clone();
        let around = [x(n - 1), x(n), x(n + 1)];
        let offset = f64::from(silent.tick(around, 0.0));
        let gr = -20.0 * (f64::from(c.tick(around, 1.0)) - offset).log10();
        let (want_gr, want_dc) = if n < burst - 1 {
            (0.0, 0.0)
        } else if n < end {
            let t = (n - burst + 1) as f64 / fs;
            (full * (1.0 - (-t / 0.005).exp()), dc(full, 0.005, t))
        } else {
            let t = (n - end + 1) as f64 / fs;
            let left = dc(full, 0.005, 0.1) * (-t / 0.1).exp();
            (full * (-t / 0.03).exp(), left - dc(full, 0.03, t))
        };
        // A step's first sample shows the detector half of it.
        assert!((gr - want_gr).abs() < 0.05, "{n}: {gr} dB, not {want_gr}");
        assert!(
            (offset - want_dc).abs() < 6e-5,
            "{n}: {offset}, not {want_dc}"
        );
    }
}

/// The compressor's detector reads the output's next sample, which a path without a delay has
/// not got.
#[test]
fn a_compressor_needs_a_delay() {
    let path = |delay, ratio| FakePath {
        compressor: Some(FakeCompressor {
            threshold_dbfs: -30.0,
            ratio,
            attack_s: 0.005,
            release_s: 0.03,
            detector_hz: 1000.0,
            thump_per_db: 0.0,
            thump_decay_s: 0.1,
        }),
        ..FakePath::loopback(0, 0, delay)
    };
    let refused = |p| {
        FakeBackend::new(FakeConfig {
            paths: vec![p],
            ..FakeConfig::default()
        })
        .err()
    };
    assert_eq!(refused(path(1, 4.0)), None);
    let bad = Some(FakeConfigError::BadNumber("path compressor"));
    assert_eq!(refused(path(0, 4.0)), bad);
    assert_eq!(refused(path(1, 0.5)), bad);
}
