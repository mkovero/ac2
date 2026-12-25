//! Math traces on a fake rig with three mic inputs (+3 dB, −3 dB and silent paths, the
//! second arriving `ACOUSTIC_DELAY` samples after the first):
//!
//! - the live average of three positions reads the analytic power average, the silent
//!   position is left out and said to be, and its capture names the positions;
//! - `Seat 1 ÷ Seat 2` reads +6 dB with the second position's later arrival in its phase,
//!   follows an edit to `×` (0 dB), and is captured into a trace;
//! - a capture of Seat 1 plus live Seat 2 predicts their acoustic sum (the comb of two
//!   arrivals), and the stored operand cannot be deleted under it;
//! - `Spectrum 1 − Spectrum 2` reads 6 dB on the spectrum stream;
//! - mixed kinds, levels with ÷ and an imported operand in a sum are refused; operands keep
//!   their kind and grid while named.
#![allow(clippy::unwrap_used)]

use crate::common;
use ac2_proto::DelaySetArgs;

use std::time::{Duration, Instant};

use ac2_audio::fake::FakePath;
use ac2_audio::{FakeBackend, FakeConfig, FakeDriver};
use ac2_proto::frame::{
    Frame, FrameData, MathQuantity, OperandStatus, ProtectionFlags, TfFrame, ValidityMask,
};
use ac2_proto::model::{
    AverageMethod, GeneratorSettings, ImportFormat, ImportRole, MathConfig, MathDomain, MathExpr,
    MathOp, MeasConfig, MeasKind, Operand, PhaseBasis, Signal, SpectrumConfig, TraceKind,
    TraceSource,
};
use ac2_proto::units::{Blob, Dbfs, LeaseToken, MeasId, Seconds, TraceId};
use ac2_proto::{Command, ErrorCode};
use ac2d::Daemon;
use common::*;

const T: Duration = Duration::from_secs(60);

fn rig3() -> FakeBackend {
    let db = |g: f32| 10f32.powf(g / 20.0);
    FakeBackend::new(FakeConfig {
        sample_rate: FS,
        block_frames: BLOCK,
        inputs: 4,
        outputs: 2,
        drive: ac2_audio::fake::FakeDrive::Manual,
        seed: 11,
        paths: vec![
            FakePath::loopback(0, 0, LOOP_DELAY),
            FakePath::acoustic(0, 1, LOOP_DELAY + ACOUSTIC_DELAY, vec![db(3.0)], 1e-5),
            FakePath::acoustic(0, 2, LOOP_DELAY + 2 * ACOUSTIC_DELAY, vec![db(-3.0)], 1e-5),
            // Input 3 hears nothing: its measurement has NO SIGNAL.
        ],
        ..FakeConfig::default()
    })
    .unwrap()
}

fn tf_on(name: &str, input: u16) -> MeasConfig {
    let mut m = transfer(name);
    if let MeasKind::Transfer { config } = &mut m.kind {
        config.measurement_input = input;
    }
    m
}

fn meas(m: u32) -> Operand {
    Operand::Meas { meas: MeasId(m) }
}

fn math(name: &str, domain: MathDomain, expr: MathExpr) -> MeasConfig {
    MeasConfig {
        scope: ac2_proto::model::MeasScope::Session,
        name: name.into(),
        kind: MeasKind::Math {
            config: MathConfig::of(ac2_proto::model::TraceOwner::Imported, domain, expr),
        },
        stimulus: None,
    }
}

pub(crate) fn average(name: &str, members: &[u32]) -> MeasConfig {
    MeasConfig {
        scope: ac2_proto::model::MeasScope::Session,
        name: name.into(),
        kind: MeasKind::Math {
            config: MathConfig::power_average(
                ac2_proto::model::TraceOwner::Imported,
                MathDomain::Transfer,
                members.iter().map(|m| meas(*m)).collect(),
            ),
        },
        stimulus: None,
    }
}

fn binary(name: &str, domain: MathDomain, a: Operand, op: MathOp, b: Operand) -> MeasConfig {
    math(name, domain, MathExpr::Binary { a, op, b })
}

fn grid_freq(i: usize) -> f64 {
    1000.0 * 2f64.powf((i as f64 - 336.0) / 48.0)
}

pub(crate) fn tf(f: &Frame) -> &TfFrame {
    match &f.data {
        FrameData::Tf(t) => t,
        _ => unreachable!(),
    }
}

/// Plays pink noise for `seconds`, keeping the lease.
pub(crate) fn play(d: &mut FakeDriver, c: &mut Client, tok: LeaseToken, seconds: f64) {
    let mut left = seconds;
    while left > 0.0 {
        let s = left.min(0.5);
        run(d, s);
        c.ok(Command::GenRefresh { lease_token: tok });
        left -= s;
    }
}

/// The frame of each measurement in `metas` that covers the audio played so far, read in
/// one pass: the daemon publishes the measurements' frames in no fixed order, so waiting for
/// one at a time would pass another's by. The DSP jobs may still be working through the
/// audio when the driver stops (a busy machine runs them slower than real time), hence the
/// long wait.
pub(crate) fn newest<const N: usize>(sub: &Sub, d: &FakeDriver, metas: [u32; N]) -> [Frame; N] {
    let end = end_sample(d);
    let mut got: [Option<Frame>; N] = std::array::from_fn(|_| None);
    let deadline = Instant::now() + T;
    while got.iter().any(Option::is_none) {
        let left = deadline.checked_duration_since(Instant::now());
        let Some(f) = left.and_then(|left| sub.frame(left, |f| f.stamp.audio_sample.0 + 1 >= end))
        else {
            let missing: Vec<u32> = (0..N)
                .filter(|&i| got[i].is_none())
                .map(|i| metas[i])
                .collect();
            panic!("no frame up to sample {end} of measurements {missing:?}");
        };
        if let Some(i) = metas.iter().position(|&m| of_meas(&f, m)) {
            got[i].get_or_insert(f);
        }
    }
    got.map(|f| f.expect("every one"))
}

fn of_meas(f: &Frame, m: u32) -> bool {
    match &f.data {
        FrameData::Tf(t) => t.meas == MeasId(m),
        FrameData::Spec(s) => s.meas == MeasId(m),
        _ => false,
    }
}

/// Columns of the 48 ppo grid from 300 Hz to 5 kHz with a value.
fn band(t: &TfFrame) -> Vec<usize> {
    (0..t.mag.len())
        .filter(|&i| (300.0..=5000.0).contains(&grid_freq(i)))
        .filter(|&i| t.validity[i] == ValidityMask::NONE)
        .collect()
}

pub(crate) struct Rig {
    pub(crate) h: ac2d::Handle,
    pub(crate) c: Client,
    pub(crate) sub: Sub,
    pub(crate) d: FakeDriver,
    pub(crate) tok: LeaseToken,
}

/// Three seats (transfer measurements 1–3 on inputs 1–3, each aligned to its arrival) and
/// pink noise playing; `prefixes` subscribed.
pub(crate) fn rig(name: &str, prefixes: &[&[u8]]) -> Rig {
    init_log();
    let backend = rig3();
    let mut cfg = config(backend.clone(), inproc(name));
    cfg.lease_expiry = Duration::from_secs(60);
    let h = Daemon::start(cfg).unwrap();
    let (mut c, sub) = connect(&h, prefixes);
    let mut s = stream(false);
    s.input_channels = vec![0, 1, 2, 3];
    c.ok(Command::StreamOpen { config: s });
    for (i, input) in [1u16, 2, 3].into_iter().enumerate() {
        c.ok(Command::MeasCreate {
            config: tf_on(&format!("Seat {}", i + 1), input),
        });
    }
    for (meas, n) in [(1u32, 1u32), (2, 2), (3, 1)] {
        c.ok(Command::DelaySet(DelaySetArgs {
            meas: MeasId(meas),
            delay: Seconds(f64::from(n * ACOUSTIC_DELAY) / f64::from(FS)),
        }));
        c.ok(Command::MeasStart { meas: MeasId(meas) });
    }
    let tok = c.acquire();
    c.arm_fire(
        tok,
        GeneratorSettings {
            signal: Signal::Pink,
            level: Dbfs(-20.0),
            band: None,
            outputs: vec![0],
        },
    );
    let d = driver(&backend);
    Rig { h, c, sub, d, tok }
}

#[test]
fn power_average_of_three_positions() {
    let mut r = rig("math-avg", &[b"d/4/tf"]);
    let c = &mut r.c;

    // Refused shapes: one operand, a duplicate, an unknown operand.
    for bad in [&[1u32][..], &[1, 1], &[1, 9]] {
        let e = c
            .call(Command::MeasCreate {
                config: average("bad", bad),
            })
            .unwrap_err();
        assert!(
            matches!(e.code, ErrorCode::Invalid | ErrorCode::NotFound),
            "{bad:?}: {e:?}"
        );
    }

    let audience = c.measurement(Command::MeasCreate {
        config: average("Audience", &[1, 2, 3]),
    });
    assert_eq!(audience.id, MeasId(4));
    // Its grid is its operands', known before it runs.
    assert!(audience.grid_id.is_some());
    assert!(c.state().delay(audience.id).is_none());
    c.ok(Command::MeasStart { meas: MeasId(4) });
    play(&mut r.d, c, r.tok, 3.5);
    let [f] = newest(&r.sub, &r.d, [4]);
    let t = tf(&f);
    assert_eq!(f.stamp.protection, ProtectionFlags::NONE);
    let a = t.meta.math.as_ref().expect("math metadata");
    let st: Vec<OperandStatus> = a.operands.iter().map(|m| m.status).collect();
    assert_eq!(st[..2], [OperandStatus::Included, OperandStatus::Included]);
    assert!(
        matches!(st[2], OperandStatus::Refused { protection } if protection.contains(ProtectionFlags::NO_SIGNAL)),
        "{st:?}"
    );
    assert_eq!(a.included(), 2);
    // The phase is referred to the first operand's delay.
    assert_eq!(
        t.meta.delay,
        Seconds(f64::from(ACOUSTIC_DELAY) / f64::from(FS))
    );
    let want = 10.0 * ((10f64.powf(0.3) + 10f64.powf(-0.3)) / 2.0).log10();
    let cols = band(t);
    assert!(cols.len() > 100, "valid columns {}", cols.len());
    for &i in &cols {
        assert!(
            (f64::from(t.mag[i]) - want).abs() < 0.3,
            "{:.0} Hz: {} vs {want}",
            grid_freq(i),
            t.mag[i]
        );
    }

    // Captured: a transfer trace on the average's grid naming the two positions averaged.
    let trace = c.trace(Command::TraceCapture {
        meas: MeasId(4),
        name: "audience".into(),
        slot: None,
    });
    match &trace.source {
        TraceSource::Math {
            meas,
            expr,
            operands,
            phase,
            ..
        } => {
            assert_eq!(*meas, MeasId(4));
            assert!(matches!(
                expr,
                MathExpr::Average {
                    method: AverageMethod::Power,
                    ..
                }
            ));
            let names: Vec<&str> = operands.iter().map(|m| m.name.as_str()).collect();
            assert_eq!(names, ["Seat 1", "Seat 2"]);
            assert_eq!(*phase, PhaseBasis::SharedTimeBase);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(trace.id, TraceId(1));
    assert!(
        trace.source.shared_epoch().is_some(),
        "an average keeps the epoch"
    );

    // Operands stay transfers on the math trace's grid, and are not deleted under it.
    let e = c
        .call(Command::MeasDelete {
            meas: MeasId(2),
            traces: ac2_proto::model::OwnedTraces::Keep,
        })
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    let mut other_grid = tf_on("Seat 2", 2);
    if let MeasKind::Transfer { config } = &mut other_grid.kind {
        config.resolution = ac2_proto::model::Resolution::TwentyFourth.into();
    }
    let e = c.update(MeasId(2), other_grid).unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    let e = c.call(Command::MeasReset { meas: MeasId(4) }).unwrap_err();
    assert_eq!(e.code, ErrorCode::Invalid, "{e:?}");

    // An operand stopped is left out as stopped; one usable operand is no average.
    c.ok(Command::MeasStop { meas: MeasId(2) });
    play(&mut r.d, c, r.tok, 0.5);
    let [f] = newest(&r.sub, &r.d, [4]);
    let t = tf(&f);
    let st: Vec<OperandStatus> = t
        .meta
        .math
        .as_ref()
        .unwrap()
        .operands
        .iter()
        .map(|m| m.status)
        .collect();
    assert_eq!(st[1], OperandStatus::Stopped);
    assert!(t.mag.iter().all(|m| m.is_nan()));
    assert!(t.validity.iter().all(|v| *v == ValidityMask::FEW_OPERANDS));
    let e = c
        .call(Command::TraceCapture {
            meas: MeasId(4),
            name: "one".into(),
            slot: None,
        })
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");

    // Deleting the math trace frees its operands.
    c.ok(Command::MeasDelete {
        meas: MeasId(4),
        traces: ac2_proto::model::OwnedTraces::Keep,
    });
    c.ok(Command::MeasDelete {
        meas: MeasId(2),
        traces: ac2_proto::model::OwnedTraces::Keep,
    });
    r.h.shutdown();
}

#[test]
fn ratio_edit_capture_and_summation() {
    let mut r = rig("math-ratio", &[b"d/4/tf", b"d/5/tf"]);
    let c = &mut r.c;
    let q = c
        .measurement(Command::MeasCreate {
            config: binary(
                "Seat 1 ÷ Seat 2",
                MathDomain::Transfer,
                meas(1),
                MathOp::Divide,
                meas(2),
            ),
        })
        .id;
    assert_eq!(q, MeasId(4));
    c.ok(Command::MeasStart { meas: q });
    play(&mut r.d, c, r.tok, 3.5);
    let [f] = newest(&r.sub, &r.d, [4]);
    let t = tf(&f);
    assert_eq!(
        t.meta.delay,
        Seconds(0.0),
        "a ratio states its relative arrival"
    );
    // Seat 2 arrives ACOUSTIC_DELAY after Seat 1: the ratio's phase leads by that much.
    let dt = f64::from(ACOUSTIC_DELAY) / f64::from(FS);
    let cols = band(t);
    assert!(cols.len() > 100, "valid columns {}", cols.len());
    for &i in &cols {
        assert!((t.mag[i] - 6.0).abs() < 0.3, "{} dB", t.mag[i]);
        let off =
            ac2_core::phase_turns::wrap_deg(f64::from(t.phase[i]) - 360.0 * grid_freq(i) * dt);
        assert!(off.abs() < 5.0, "{:.0} Hz: {}° off", grid_freq(i), off);
    }

    // Captured: the trace keeps +6 dB while the math trace is edited to ×.
    let captured = c.trace(Command::TraceCapture {
        meas: q,
        name: "ratio".into(),
        slot: Some(1),
    });
    assert_eq!(captured.kind, TraceKind::Transfer);
    match &captured.source {
        TraceSource::Math {
            expr: MathExpr::Binary {
                op: MathOp::Divide, ..
            },
            operands,
            phase: PhaseBasis::SharedTimeBase,
            ..
        } => {
            let names: Vec<&str> = operands.iter().map(|o| o.name.as_str()).collect();
            assert_eq!(names, ["Seat 1", "Seat 2"]);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(captured.source.shared_epoch(), None, "a ratio is relative");
    c.update_ok(
        q,
        binary(
            "Seat 1 × Seat 2",
            MathDomain::Transfer,
            meas(1),
            MathOp::Multiply,
            meas(2),
        ),
    );
    play(&mut r.d, c, r.tok, 1.0);
    let [f] = newest(&r.sub, &r.d, [4]);
    let t = tf(&f);
    for &i in &band(t) {
        assert!(t.mag[i].abs() < 0.3, "{} dB", t.mag[i]);
    }
    let data = c.trace_data(Command::TraceGet {
        trace: captured.id,
        peaks: Vec::new(),
    });
    for &i in &band(t) {
        assert!((data.mag_db[i] - 6.0).abs() < 0.3, "{}", data.mag_db[i]);
    }

    // Summation prediction: Seat 1 as captured plus Seat 2 live, in one epoch, is the sum of
    // the two arrivals, |g₁ + g₂·e^{−j2πfΔ}|.
    let seat1 = c.trace(Command::TraceCapture {
        meas: MeasId(1),
        name: "Seat 1 alone".into(),
        slot: Some(2),
    });
    let sum = c
        .measurement(Command::MeasCreate {
            config: binary(
                "Seat 1 + Seat 2",
                MathDomain::Transfer,
                Operand::Trace { trace: seat1.id },
                MathOp::Add,
                meas(2),
            ),
        })
        .id;
    assert_eq!(sum, MeasId(5));
    c.ok(Command::MeasStart { meas: sum });
    play(&mut r.d, c, r.tok, 1.0);
    let [f] = newest(&r.sub, &r.d, [5]);
    let t = tf(&f);
    assert_eq!(t.meta.delay, Seconds(dt), "referred to the first operand");
    assert!(t.coh.iter().all(|c| c.is_nan()), "a sum has no coherence");
    let (g1, g2) = (10f64.powf(3.0 / 20.0), 10f64.powf(-3.0 / 20.0));
    let mut checked = 0;
    for &i in &band(t) {
        let w = 2.0 * std::f64::consts::PI * grid_freq(i) * dt;
        let want = (g1 * g1 + g2 * g2 + 2.0 * g1 * g2 * w.cos()).sqrt();
        // Away from the shallow dips, where the dB value is steep.
        if want > 0.9 {
            assert!(
                (f64::from(t.mag[i]) - 20.0 * want.log10()).abs() < 0.5,
                "{:.0} Hz: {} vs {}",
                grid_freq(i),
                t.mag[i],
                20.0 * want.log10()
            );
            checked += 1;
        }
    }
    assert!(checked > 50, "{checked}");
    // The stored operand is not deleted under it.
    let e = c
        .call(Command::TraceDelete { trace: seat1.id })
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");

    // Refused: an imported operand in a sum (no shared time base), a spectrum operand in
    // transfer math, a math trace as an operand.
    let mut text = String::new();
    for k in 0..=30 {
        let f = 20.0 * 1000f64.powf(f64::from(k) / 30.0);
        text.push_str(&format!("{f} 0.0 0.0\n"));
    }
    let imp = c.import_trace(Import {
        file_name: "flat.txt".into(),
        format: ImportFormat::AnalyzerText,
        role: ImportRole::Trace,
        ir: None,
        content: Blob(text.into_bytes()),
        owner: ac2_proto::model::TraceOwner::Imported,
    });
    let e = c
        .call(Command::MeasCreate {
            config: binary(
                "x",
                MathDomain::Transfer,
                meas(1),
                MathOp::Add,
                Operand::Trace { trace: imp.id },
            ),
        })
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Invalid, "{e:?}");
    assert!(e.msg.contains("time base"), "{}", e.msg);
    // ÷ with it is fine, and says its phase is of own alignments.
    let own = c
        .measurement(Command::MeasCreate {
            config: binary(
                "Seat 1 ÷ flat",
                MathDomain::Transfer,
                meas(1),
                MathOp::Divide,
                Operand::Trace { trace: imp.id },
            ),
        })
        .id;
    c.ok(Command::MeasDelete {
        meas: own,
        traces: ac2_proto::model::OwnedTraces::Keep,
    });
    let e = c
        .call(Command::MeasCreate {
            config: binary("x", MathDomain::Transfer, meas(1), MathOp::Divide, meas(4)),
        })
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Invalid, "{e:?}");
    r.h.shutdown();
}

#[test]
fn spectrum_difference_on_the_spectrum_stream() {
    let mut r = rig("math-spec", &[b"d/6/spec"]);
    let c = &mut r.c;
    for input in [1u16, 2] {
        c.ok(Command::MeasCreate {
            config: MeasConfig {
                scope: ac2_proto::model::MeasScope::Session,
                name: format!("Spectrum {input}"),
                kind: MeasKind::Spectrum {
                    config: SpectrumConfig::on_input(input),
                },
                stimulus: None,
            },
        });
    }
    // Spectra take − and +, not ÷; spectrum math takes no transfer operand.
    let e = c
        .call(Command::MeasCreate {
            config: binary("x", MathDomain::Spectrum, meas(4), MathOp::Divide, meas(5)),
        })
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Invalid, "{e:?}");
    let e = c
        .call(Command::MeasCreate {
            config: binary(
                "x",
                MathDomain::Spectrum,
                meas(4),
                MathOp::Subtract,
                meas(1),
            ),
        })
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Invalid, "{e:?}");
    let id = c
        .measurement(Command::MeasCreate {
            config: binary(
                "Spectrum 1 − Spectrum 2",
                MathDomain::Spectrum,
                meas(4),
                MathOp::Subtract,
                meas(5),
            ),
        })
        .id;
    assert_eq!(id, MeasId(6));
    for m in [1, 4, 5, 6] {
        c.ok(Command::MeasStart { meas: MeasId(m) });
    }
    play(&mut r.d, c, r.tok, 4.0);
    let [f] = newest(&r.sub, &r.d, [6]);
    let FrameData::Spec(s) = &f.data else {
        panic!("{f:?}");
    };
    let m = s.meta.math.as_ref().expect("math metadata");
    assert_eq!(m.included(), 2);
    assert_eq!(m.phase, PhaseBasis::NoPhase);
    assert_eq!(m.quantity, MathQuantity::LevelDifference);
    // The display columns between 300 Hz and 5 kHz: the same noise 6 dB apart.
    let grid = ac2_proto::BinColumns::new(f64::from(FS), 65_536, 96);
    let mut diffs: Vec<f32> = grid
        .centres
        .iter()
        .zip(&s.level)
        .filter(|(f, v)| (300.0..=5000.0).contains(*f) && v.is_finite())
        .map(|(_, v)| *v)
        .collect();
    assert!(diffs.len() > 100, "{}", diffs.len());
    diffs.sort_by(f32::total_cmp);
    let median = diffs[diffs.len() / 2];
    assert!((median - 6.0).abs() < 0.5, "median {median} dB");
    // Its capture is a spectrum trace on every bin.
    let t = c.trace(Command::TraceCapture {
        meas: id,
        name: "diff".into(),
        slot: None,
    });
    assert!(matches!(t.kind, TraceKind::Spectrum { .. }), "{:?}", t.kind);
    // Its file says its levels are a difference, and so does the trace read back from it:
    // never dBFS. A captured spectrum's stays a level.
    let level = c.trace(Command::TraceCapture {
        meas: MeasId(4),
        name: "level".into(),
        slot: None,
    });
    for (t, kind, difference) in [
        (
            &t,
            "# kind: spectrum level difference dB (operands dBFS)\n",
            true,
        ),
        (&level, "# kind: spectrum dBFS\n", false),
    ] {
        let (file_name, content) = c.export(Command::TraceExport {
            trace: t.id,
            format: ac2_proto::model::ExportFormat::Ac2Csv,
        });
        assert!(String::from_utf8_lossy(&content.0).contains(kind), "{kind}");
        let back = c.import_trace(Import {
            file_name,
            format: ImportFormat::Auto,
            role: ImportRole::Trace,
            ir: None,
            content,
            owner: ac2_proto::model::TraceOwner::Imported,
        });
        assert_eq!(back.kind, t.kind);
        assert_eq!(t.level_difference(), difference);
        assert_eq!(back.level_difference(), difference);
    }
    // An operand keeps its FFT length while named.
    let e = c
        .update(
            MeasId(4),
            MeasConfig {
                scope: ac2_proto::model::MeasScope::Session,
                name: "Spectrum 1".into(),
                kind: MeasKind::Spectrum {
                    config: SpectrumConfig {
                        resolution: ac2_proto::model::SpecResolution::Fixed { fft_len: 8192 },
                        ..SpectrumConfig::on_input(1)
                    },
                },
                stimulus: None,
            },
        )
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    // Its window is no part of the grid: that changes freely.
    c.update_ok(
        MeasId(4),
        MeasConfig {
            scope: ac2_proto::model::MeasScope::Session,
            name: "Spectrum 1".into(),
            kind: MeasKind::Spectrum {
                config: SpectrumConfig {
                    window: ac2_proto::model::Window::FlatTop,
                    ..SpectrumConfig::on_input(1)
                },
            },
            stimulus: None,
        },
    );
    // A math trace is drawn in its measurement's colours: it has none of its own.
    let e = c
        .call(Command::MeasColour {
            meas: id,
            colour: Some(ac2_proto::model::ColourFamily::Neutral),
        })
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Invalid, "{e:?}");
    r.h.shutdown();
}

/// A density spectrum says so on its frames and its captures, and a difference of a tone
/// and a density spectrum leaves the second out as a mismatch, not converted.
#[test]
fn density_spectrum_frames_captures_and_level_mismatch() {
    use ac2_proto::model::SpecLevel;
    let mut r = rig(
        "math-spec-density",
        &[b"d/6/spec", b"d/4/spec", b"d/5/spec"],
    );
    let c = &mut r.c;
    for (input, level) in [(1u16, SpecLevel::Tone), (2, SpecLevel::Density)] {
        c.ok(Command::MeasCreate {
            config: MeasConfig {
                scope: ac2_proto::model::MeasScope::Session,
                name: format!("Spectrum {input}"),
                kind: MeasKind::Spectrum {
                    config: SpectrumConfig {
                        level,
                        ..SpectrumConfig::on_input(input)
                    },
                },
                stimulus: None,
            },
        });
    }
    let id = c
        .measurement(Command::MeasCreate {
            config: binary(
                "tone − density",
                MathDomain::Spectrum,
                meas(4),
                MathOp::Subtract,
                meas(5),
            ),
        })
        .id;
    for m in [4, 5, id.0] {
        c.ok(Command::MeasStart { meas: MeasId(m) });
    }
    play(&mut r.d, c, r.tok, 4.0);
    let [tone, density, diff] = newest(&r.sub, &r.d, [4, 5, id.0]);
    let level = |f: &Frame| match &f.data {
        FrameData::Spec(s) => s.meta.level,
        other => panic!("{other:?}"),
    };
    assert_eq!(level(&tone), SpecLevel::Tone);
    assert_eq!(level(&density), SpecLevel::Density);
    let FrameData::Spec(d) = &diff.data else {
        panic!("{diff:?}");
    };
    let m = d.meta.math.as_ref().expect("math metadata");
    let statuses: Vec<OperandStatus> = m.operands.iter().map(|o| o.status).collect();
    assert_eq!(
        statuses,
        [OperandStatus::Included, OperandStatus::Mismatch],
        "{m:?}"
    );
    let t = c.trace(Command::TraceCapture {
        meas: MeasId(5),
        name: "density".into(),
        slot: None,
    });
    assert_eq!(
        t.kind,
        TraceKind::Spectrum {
            scale: ac2_proto::model::LevelScale::Dbfs,
            level: SpecLevel::Density
        }
    );
    r.h.shutdown();
}

/// A mono float WAV of an impulse of `v` at sample `at`, `len` samples at the rig's rate.
fn impulse_wav(len: usize, at: usize, v: f32) -> Vec<u8> {
    let mut h = vec![0.0f32; len];
    h[at] = v;
    ac2_traces::raw::wav::to_bytes(1, FS, &h)
}

#[test]
fn an_imported_impulse_response_filters_live_measurements() {
    let mut r = rig("math-ir", &[b"d/1/tf", b"d/4/spec", b"d/5/spec", b"d/6/tf"]);
    let c = &mut r.c;
    c.ok(Command::MeasCreate {
        config: MeasConfig {
            scope: ac2_proto::model::MeasScope::Session,
            name: "Spectrum 1".into(),
            kind: MeasKind::Spectrum {
                config: SpectrumConfig::on_input(1),
            },
            stimulus: None,
        },
    });
    let wav = impulse_wav(4096, 100, 0.5);
    let ir = c.import_trace(Import {
        file_name: "speaker.wav".into(),
        format: ImportFormat::Auto,
        role: ImportRole::Trace,
        ir: None,
        content: Blob(wav.clone()),
        owner: ac2_proto::model::TraceOwner::Imported,
    });
    assert_eq!(ir.kind, TraceKind::Transfer);
    assert!((ir.delay.0 - 100.0 / f64::from(FS)).abs() < 1e-9);
    let TraceSource::Imported {
        format, ir_file, ..
    } = &ir.source
    else {
        panic!("{:?}", ir.source);
    };
    assert_eq!(*format, ImportFormat::IrWav);
    assert_eq!(ir_file.as_ref().expect("facts").frames, 4096);
    let h = Operand::Trace { trace: ir.id };
    // A level trace or a live measurement is no filter.
    let e = c
        .call(Command::MeasCreate {
            config: binary(
                "x",
                MathDomain::Spectrum,
                meas(4),
                MathOp::Multiply,
                meas(1),
            ),
        })
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Invalid, "{e:?}");
    let through = c
        .measurement(Command::MeasCreate {
            config: binary(
                "Spectrum 1 × speaker",
                MathDomain::Spectrum,
                meas(4),
                MathOp::Multiply,
                h,
            ),
        })
        .id;
    let cascade = c
        .measurement(Command::MeasCreate {
            config: binary(
                "Seat 1 × speaker",
                MathDomain::Transfer,
                meas(1),
                MathOp::Multiply,
                h,
            ),
        })
        .id;
    assert_eq!((through, cascade), (MeasId(5), MeasId(6)));
    for m in 4..=6 {
        c.ok(Command::MeasStart { meas: MeasId(m) });
    }
    play(&mut r.d, c, r.tok, 4.0);

    let [plain, filtered] = newest(&r.sub, &r.d, [4, 5]).map(|f| {
        let FrameData::Spec(s) = f.data else {
            panic!("{f:?}");
        };
        s
    });
    assert_eq!(
        filtered.meta.math.as_ref().expect("math").included(),
        2,
        "{:?}",
        filtered.meta.math
    );
    let grid = ac2_proto::BinColumns::new(f64::from(FS), 65_536, 96);
    let mut diffs: Vec<f32> = grid
        .centres
        .iter()
        .zip(plain.level.iter().zip(&filtered.level))
        .filter(|(f, (a, b))| (300.0..=5000.0).contains(*f) && a.is_finite() && b.is_finite())
        .map(|(_, (a, b))| b - a)
        .collect();
    assert!(diffs.len() > 100, "{}", diffs.len());
    diffs.sort_by(f32::total_cmp);
    let median = diffs[diffs.len() / 2];
    assert!((median + 6.02).abs() < 0.3, "median {median} dB");

    // The spectrum reads above passed the transfer frames by: fresh ones.
    play(&mut r.d, c, r.tok, 1.0);
    let [seat, both] = newest(&r.sub, &r.d, [1, 6]);
    let (a, b) = (tf(&seat), tf(&both));
    assert_eq!(
        b.meta.math.as_ref().expect("math").phase,
        PhaseBasis::OwnAlignments
    );
    let mut checked = 0;
    for i in band(a) {
        if !(b.mag[i].is_finite() && a.mag[i].is_finite()) {
            continue;
        }
        assert!(
            (b.mag[i] - a.mag[i] + 6.02).abs() < 0.3,
            "{} Hz",
            grid_freq(i)
        );
        let dp = (b.phase[i] - a.phase[i] + 540.0).rem_euclid(360.0) - 180.0;
        assert!(dp.abs() < 5.0, "{} Hz: {dp}°", grid_freq(i));
        checked += 1;
    }
    assert!(checked > 50, "{checked}");

    // Out as it came in.
    let (file_name, content) = c.export(Command::TraceExport {
        trace: ir.id,
        format: ac2_proto::model::ExportFormat::IrWav,
    });
    assert_eq!(file_name, "speaker.wav");
    assert_eq!(content.0, wav);
    r.h.shutdown();
}

/// An alignment of Seat 1 as captured with Seat 2 live: Seat 2 arrives `ACOUSTIC_DELAY`
/// later, so Seat 1 is the one to delay, by that much, polarity normal; aligned, the two
/// add fully (+3 dB and −3 dB in phase: 20·lg(1.413 + 0.708) = +6.53 dB).
#[test]
fn alignment_of_a_capture_and_a_live_seat() {
    use ac2_proto::model::{AlignBand, AlignOutcome, AlignSide};
    use ac2_proto::units::Hz;
    let mut r = rig("math-align", &[b"d/4/tf"]);
    let c = &mut r.c;
    play(&mut r.d, c, r.tok, 3.0);
    let seat1 = c.trace(Command::TraceCapture {
        meas: MeasId(1),
        name: "Seat 1 alone".into(),
        slot: Some(1),
    });
    let band = AlignBand {
        lo_hz: Hz(500.0),
        hi_hz: Hz(2000.0),
    };
    let align = |a, b, band, max_delay| {
        math(
            "Seat 1 ↔ Seat 2",
            MathDomain::Transfer,
            MathExpr::Align {
                a,
                b,
                band,
                max_delay,
            },
        )
    };
    let stored = Operand::Trace { trace: seat1.id };
    for (bad, why) in [
        (
            align(meas(2), meas(2), band, Seconds(0.05)),
            "the same operand",
        ),
        (
            align(
                stored,
                meas(2),
                AlignBand {
                    lo_hz: Hz(2000.0),
                    hi_hz: Hz(500.0),
                },
                Seconds(0.05),
            ),
            "0 < from < to",
        ),
        (
            align(stored, meas(2), band, Seconds(2.0)),
            "at most 1000 ms",
        ),
    ] {
        let e = c.call(Command::MeasCreate { config: bad }).unwrap_err();
        assert_eq!(e.code, ErrorCode::Invalid);
        assert!(e.msg.contains(why), "{}", e.msg);
    }
    let q = c
        .measurement(Command::MeasCreate {
            config: align(stored, meas(2), band, Seconds(0.05)),
        })
        .id;
    c.ok(Command::MeasStart { meas: q });
    play(&mut r.d, c, r.tok, 2.0);
    let [f] = newest(&r.sub, &r.d, [q.0]);
    let t = tf(&f);
    let state = t.meta.math.as_ref().unwrap();
    assert!(
        state
            .operands
            .iter()
            .all(|o| o.status == OperandStatus::Included)
    );
    let al = state.align.as_ref().expect("an alignment's state");
    let AlignOutcome::Fit { fit } = al.outcome else {
        panic!("{:?}", al.outcome)
    };
    let dt = f64::from(ACOUSTIC_DELAY) / f64::from(FS);
    assert_eq!(fit.best.delayed, AlignSide::A, "{fit:?}");
    assert!(!fit.best.inverted);
    assert!((fit.best.delay.0 - dt).abs() < dt * 0.01, "{fit:?}");
    assert!(fit.best.residual_deg < 5.0, "{fit:?}");
    assert!(fit.after.mean_db > -0.1 && fit.before.worst_db < fit.after.worst_db);
    let in_band: Vec<usize> = (0..t.mag.len())
        .filter(|&i| (500.0..=2000.0).contains(&grid_freq(i)))
        .collect();
    assert!(in_band.len() > 90);
    let curves = t.align.as_ref().expect("the alignment's curves");
    for &i in &in_band {
        assert!((t.mag[i] - 6.53).abs() < 0.3, "{} dB", t.mag[i]);
        let after = curves.phase_after[i];
        assert!(after.abs() < 5.0, "{after}°");
    }
    // The stored operand stays while the alignment names it.
    let e = c
        .call(Command::TraceDelete { trace: seat1.id })
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{}", e.msg);
}
