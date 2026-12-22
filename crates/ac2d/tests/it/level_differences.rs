//! Averages of captured level differences, stored and live: a level difference in dB on the
//! wire, in the capture and in the exported file, never dBFS. An average of levels stays a
//! level.
#![allow(clippy::unwrap_used)]

use std::time::Duration;

use crate::common::*;
use ac2_audio::fake::FakeDrive;
use ac2_proto::Command;
use ac2_proto::frame::{Frame, FrameData, MathQuantity};
use ac2_proto::model::{
    AverageMethod, BandFraction, DelayReference, ExportFormat, GeneratorSettings, MathConfig,
    MathDomain, MathExpr, MathOp, MeasConfig, MeasKind, MeasScope, Operand, RtaConfig, Signal,
    SpectrumConfig, TraceMeta, TraceOwner,
};
use ac2_proto::units::{Dbfs, MeasId, Seconds, TraceId};
use ac2d::Daemon;

fn session(name: &str, kind: MeasKind) -> MeasConfig {
    MeasConfig {
        scope: MeasScope::Session,
        name: name.into(),
        kind,
        stimulus: None,
    }
}

fn start(c: &mut Client, name: &str, kind: MeasKind) -> MeasId {
    let config = session(name, kind);
    let meas = c.measurement(Command::MeasCreate { config }).id;
    c.ok(Command::MeasStart { meas });
    meas
}

fn math(domain: MathDomain, expr: MathExpr) -> MeasKind {
    MeasKind::Math {
        config: MathConfig::of(TraceOwner::Imported, domain, expr),
    }
}

fn capture(c: &mut Client, meas: MeasId, name: &str) -> TraceMeta {
    c.trace(Command::TraceCapture {
        meas,
        name: name.into(),
        slot: None,
    })
}

fn kind_line(c: &mut Client, trace: TraceId) -> String {
    let (_, content) = c.export(Command::TraceExport {
        trace,
        format: ExportFormat::Ac2Csv,
    });
    let text = String::from_utf8_lossy(&content.0).into_owned();
    let line = text.lines().find(|l| l.starts_with("# kind: "));
    line.unwrap().to_owned()
}

/// Two inputs hear the same noise 6 dB apart; their difference is captured twice and
/// averaged, by `trace.average` and by a math trace.
fn averages_of_differences(name: &str, domain: MathDomain, on_input: fn(u16) -> MeasKind) {
    init_log();
    let backend = rig(FakeDrive::Manual);
    let h = Daemon::start(config(backend.clone(), inproc(name))).unwrap();
    // Measurement 4 is the live average.
    let (mut client, sub) = connect(&h, &[b"d/4/"]);
    let c = &mut client;
    let mut s = stream(false);
    s.input_channels = vec![0, 1];
    c.ok(Command::StreamOpen { config: s });
    let mut d = driver(&backend);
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
    let a = start(c, "A", on_input(1));
    let b = start(c, "B", on_input(0));
    let expr = MathExpr::Binary {
        a: Operand::Meas { meas: a },
        op: MathOp::Subtract,
        b: Operand::Meas { meas: b },
    };
    let diff = start(c, "A − B", math(domain, expr));
    let mut play = |c: &mut Client| {
        for _ in 0..4 {
            run(&mut d, 0.5);
            c.ok(Command::GenRefresh { lease_token: tok });
        }
    };
    play(c);
    let level = capture(c, a, "level");
    let first = capture(c, diff, "first");
    play(c);
    let level2 = capture(c, a, "level 2");
    let second = capture(c, diff, "second");
    assert!(first.level_difference() && second.level_difference());

    let average = |c: &mut Client, of: [TraceId; 2]| {
        c.trace(Command::TraceAverage {
            traces: of.to_vec(),
            method: AverageMethod::Power,
            reference: DelayReference::Fixed {
                delay: Seconds(0.0),
            },
            name: "average".into(),
        })
    };
    let stored = average(c, [first.id, second.id]);
    // An average of averages has the difference in it still.
    let again = average(c, [stored.id, first.id]);
    let expr = MathExpr::Average {
        of: [first.id, second.id]
            .map(|trace| Operand::Trace { trace })
            .to_vec(),
        method: AverageMethod::Power,
    };
    let live = start(c, "average", math(domain, expr));
    play(c);
    assert_eq!(live, MeasId(4));
    let quantity = |f: &Frame| {
        let math = match &f.data {
            FrameData::Spec(s) => s.meta.math.as_ref(),
            FrameData::Rta(s) => s.meta.math.as_ref(),
            _ => None,
        };
        math.map(|m| m.quantity)
    };
    let frame = sub
        .frame(Duration::from_secs(10), |f| quantity(f).is_some())
        .expect("a frame of the live average");
    assert_eq!(quantity(&frame), Some(MathQuantity::LevelDifference));
    let captured = capture(c, live, "captured average");
    for t in [&stored, &again, &captured] {
        assert!(t.level_difference(), "{:?}", t.source);
        let kind = kind_line(c, t.id);
        assert!(kind.contains("level difference dB"), "{kind}");
    }
    let levels = average(c, [level.id, level2.id]);
    assert!(!levels.level_difference());
    let kind = kind_line(c, levels.id);
    assert!(!kind.contains("difference"), "{kind}");
    h.shutdown();
}

#[test]
fn an_average_of_spectrum_differences_is_a_level_difference() {
    averages_of_differences("diff-avg-spec", MathDomain::Spectrum, |input| {
        MeasKind::Spectrum {
            config: SpectrumConfig::on_input(input),
        }
    });
}

#[test]
fn an_average_of_rta_differences_is_a_level_difference() {
    averages_of_differences("diff-avg-rta", MathDomain::Rta, |input| MeasKind::Rta {
        config: RtaConfig::on_input(input, BandFraction::Third),
    });
}
