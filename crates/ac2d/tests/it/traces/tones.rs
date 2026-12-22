//! A spectrum captured while the generator's sine is read: displayed as the live curve was.
use super::*;
use ac2_proto::model::{Resolution, SpecAveraging, SpecLevel, SpecResolution};

/// The capture, re-smoothed by the store, against the live frame of the same spectrum:
/// tones at their reading, lobes out of the smoothing, floor smoothed. One FFT's bins
/// gather into the live display columns by their maximum; a multi-resolution spectrum's
/// columns are the same on both sides.
fn capture_reads_as_the_live_frame(name: &str, resolution: SpecResolution, level: SpecLevel) {
    let mut r = rig(name);
    let (mut c2, sub) = connect(&r.h, &[b"d/2/spec"]);
    r.c.arm_fire(
        r.tok,
        GeneratorSettings {
            signal: Signal::Sine {
                freq: Hz(1234.5),
                on_bin: false,
            },
            level: Dbfs(-20.0),
            band: None,
            outputs: vec![0],
        },
    );
    c2.ok(Command::MeasCreate {
        config: MeasConfig {
            scope: ac2_proto::model::MeasScope::Session,
            name: "fft".into(),
            kind: MeasKind::Spectrum {
                config: SpectrumConfig {
                    resolution,
                    level,
                    smoothing: Some(SmoothingFraction::Sixth),
                    averaging: SpecAveraging::Fifo { frames: 4 },
                    ..SpectrumConfig::on_input(1)
                },
            },
            stimulus: None,
        },
    });
    c2.ok(Command::MeasStart { meas: MeasId(2) });
    for _ in 0..8 {
        run(&mut r.d, 0.5);
        r.c.ok(Command::GenRefresh { lease_token: r.tok });
    }
    let t = c2.trace(Command::TraceCapture {
        meas: MeasId(2),
        name: "fft".into(),
        slot: None,
    });
    let ac2_proto::model::TraceSource::Captured { at_sample, .. } = t.source else {
        panic!("{:?}", t.source)
    };
    let f = sub
        .frame(T, |f| {
            matches!(f.data, FrameData::Spec(_)) && f.stamp.audio_sample == at_sample
        })
        .expect("the live frame of the captured spectrum");
    let FrameData::Spec(live) = f.data else {
        unreachable!()
    };
    let Some(ac2_proto::frame::HarmonicReading::Read { fundamental, .. }) =
        live.meta.harmonics.as_ref().map(|h| h.reading.clone())
    else {
        panic!("the sine unread: {:?}", live.meta.harmonics)
    };
    let tones = &t.spectrum.as_ref().expect("a spectrum's analysis").tones;
    assert_eq!((tones[0].order, tones[0].freq), (1, Hz(1234.5)));
    let read = (level == SpecLevel::Tone).then_some(fundamental);
    assert_eq!(tones[0].level.is_some(), read.is_some());
    if let (Some(a), Some(b)) = (tones[0].level, read) {
        assert!((a - b).abs() < 1e-3, "{a} vs {b}");
    }

    let served = data(&mut c2, t.id).mag_db;
    let first_bin: Vec<u32> = match resolution {
        SpecResolution::Fixed { fft_len } => {
            ac2_proto::BinColumns::new(f64::from(FS), fft_len, 96).first_bin
        }
        SpecResolution::Multi { .. } => (0..=served.len() as u32).collect(),
    };
    assert_eq!(live.level.len() + 1, first_bin.len());
    let mut compared = 0;
    for (c, w) in first_bin.windows(2).enumerate() {
        let bins = &served[w[0] as usize..w[1] as usize];
        let got = match level {
            SpecLevel::Tone => bins.iter().copied().fold(f32::NAN, f32::max),
            // A display column is the mean density of its bins.
            SpecLevel::Density => {
                let p = bins.iter().map(|l| 10f64.powf(f64::from(*l) / 10.0));
                (10.0 * (p.sum::<f64>() / bins.len() as f64).log10()) as f32
            }
        };
        if !(got.is_finite() && live.level[c].is_finite()) {
            continue;
        }
        compared += 1;
        assert!(
            (live.level[c] - got).abs() < 0.02,
            "column {c}: live {} vs the capture's {got}",
            live.level[c]
        );
    }
    assert!(compared > 100, "{compared} columns compared");
    drop(r.backend);
    r.h.shutdown();
}

#[test]
fn a_smoothed_capture_of_a_sine_reads_as_the_live_curve() {
    capture_reads_as_the_live_frame(
        "tones-fixed",
        SpecResolution::Fixed { fft_len: 8192 },
        SpecLevel::Tone,
    );
}

#[test]
fn a_smoothed_density_capture_of_a_sine_reads_as_the_live_curve() {
    capture_reads_as_the_live_frame(
        "tones-density",
        SpecResolution::Fixed { fft_len: 8192 },
        SpecLevel::Density,
    );
}

#[test]
fn a_smoothed_multires_capture_of_a_sine_reads_as_the_live_curve() {
    capture_reads_as_the_live_frame(
        "tones-multi",
        SpecResolution::Multi {
            grid: Resolution::FortyEighth,
        },
        SpecLevel::Tone,
    );
}
