//! A live measurement's stimulus (`MeasConfig::stimulus`): checked when it is set, kept
//! and published, played by nothing, against the real daemon.

use crate::common;
use ac2_proto::GenCeilingArgs;

use std::time::Duration;

use ac2_proto::model::{
    MeasConfig, MeasKind, Measurement, NoiseColour, Route, StimSignal, StimSpec,
};
use ac2_proto::units::{Db, Dbfs, Hz, Samples};
use ac2_proto::{Command, ErrorCode};
use ac2d::{Daemon, Handle};
use common::*;

const T: Duration = Duration::from_secs(10);

fn start(name: &str) -> (Handle, Client) {
    init_log();
    let h = Daemon::start(config(manual_rig(), inproc(name))).expect("daemon");
    let (mut c, sub) = connect(&h, &[b"ka"]);
    sub.subscribed(T);
    c.ok(Command::StreamOpen {
        config: stream(true),
    });
    (h, c)
}

fn pink(level: f64) -> StimSpec {
    StimSpec {
        signal: StimSignal::Noise {
            colour: NoiseColour::Pink,
            band: None,
            level: Dbfs(level),
        },
        routes: vec![Route::unity(0)],
    }
}

fn on(outputs: &[u16]) -> StimSpec {
    StimSpec {
        routes: outputs.iter().copied().map(Route::unity).collect(),
        ..pink(-30.0)
    }
}

fn sine(freq: f64) -> StimSpec {
    StimSpec {
        signal: StimSignal::Sine {
            freq: Hz(freq),
            on_bin: false,
            level: Dbfs(-30.0),
        },
        ..pink(-30.0)
    }
}

fn trimmed(trim: f64) -> StimSpec {
    StimSpec {
        routes: vec![Route {
            output: 0,
            trim: Db(trim),
        }],
        ..pink(-30.0)
    }
}

fn with(mut c: MeasConfig, s: StimSpec) -> MeasConfig {
    c.stimulus = Some(s);
    c
}

fn update(m: &Measurement, config: MeasConfig) -> Command {
    Command::MeasUpdate {
        meas: m.id,
        base: m.edit_rev,
        config,
    }
}

#[track_caller]
fn refused_as(r: Result<ac2_proto::ReplyBody, ac2_proto::ProtoError>, code: ErrorCode, says: &str) {
    let e = r.expect_err("refused");
    assert_eq!(e.code, code, "{e:?}");
    assert!(e.msg.contains(says), "{e:?}");
}

/// Kept as set and published; a change of the stimulus alone leaves the job's frames
/// valid (the config rev does not move) and plays nothing.
#[test]
fn a_stimulus_is_kept_and_changes_nothing_that_runs() {
    let (h, mut c) = start("meas-stim-kept");
    let m = c.measurement(Command::MeasCreate {
        config: with(transfer("main"), pink(-30.0)),
    });
    assert_eq!(m.config.stimulus, Some(pink(-30.0)));
    c.ok(Command::MeasStart { meas: m.id });
    let m = c.meas(m.id);
    let louder = c.measurement(update(&m, with(transfer("main"), pink(-20.0))));
    assert_eq!(louder.config.stimulus, Some(pink(-20.0)));
    assert_eq!(louder.config_rev, m.config_rev, "the job goes on");
    assert!(louder.edit_rev > m.edit_rev);
    let st = c.state();
    assert!(!st.generator.armed() && !st.generator.firing());
    let kept = st.measurements.iter().find(|x| x.id == m.id).expect("kept");
    assert_eq!(kept.config.stimulus, Some(pink(-20.0)));
    let cleared = c.measurement(update(&louder, transfer("main")));
    assert_eq!(cleared.config.stimulus, None);
    h.shutdown();
}

/// A kind that plays its own stimulus (sweep, dynamics) or none (math) keeps none.
#[test]
fn a_sweep_keeps_no_stimulus() {
    let (h, mut c) = start("meas-stim-kind");
    let sweep = MeasConfig {
        scope: ac2_proto::model::MeasScope::Session,
        name: "sweep".into(),
        kind: MeasKind::Sweep {
            config: crate::sweep::request(-30.0),
        },
        stimulus: Some(pink(-30.0)),
    };
    refused_as(
        c.call(Command::MeasCreate { config: sweep }),
        ErrorCode::Invalid,
        "keeps a stimulus",
    );
    h.shutdown();
}

/// What the generator would refuse is refused when set: an output the stream lacks, a sine
/// above half the rate, a level above the max level or full scale, an output twice, a
/// period that is no power of two, a trim above 0 dB or not finite, no output at all.
#[test]
fn a_stimulus_is_checked_when_set() {
    let (h, mut c) = start("meas-stim-checks");
    let bad = [
        (on(&[5]), ErrorCode::Invalid, "not an output of the stream"),
        (sine(30_000.0), ErrorCode::Invalid, "Nyquist"),
        (pink(-5.0), ErrorCode::Refused, "above the max level"),
        (pink(1.0), ErrorCode::Invalid, "≤ 0"),
        (on(&[0, 0]), ErrorCode::Invalid, "listed twice"),
        (on(&[]), ErrorCode::Invalid, "no output channels"),
        (trimmed(0.5), ErrorCode::Invalid, "trim"),
        (trimmed(f64::NAN), ErrorCode::Invalid, "trim"),
        (trimmed(f64::INFINITY), ErrorCode::Invalid, "trim"),
        (
            StimSpec {
                signal: StimSignal::Noise {
                    colour: NoiseColour::PeriodicPink {
                        period: Samples(3000),
                    },
                    band: None,
                    level: Dbfs(-30.0),
                },
                ..pink(-30.0)
            },
            ErrorCode::Invalid,
            "power of two",
        ),
    ];
    for (s, code, says) in bad {
        refused_as(
            c.call(Command::MeasCreate {
                config: with(transfer("bad"), s),
            }),
            code,
            says,
        );
    }
    let m = c.measurement(Command::MeasCreate {
        config: transfer("main"),
    });
    refused_as(
        c.call(update(&m, with(transfer("main"), pink(-5.0)))),
        ErrorCode::Refused,
        "above the max level",
    );
    assert_eq!(c.meas(m.id).config.stimulus, None, "a refusal keeps it");
    // A trim is checked at an update as at a create, and kept as set when it fits.
    let m = c.measurement(update(&m, with(transfer("main"), trimmed(-12.0))));
    assert_eq!(m.config.stimulus, Some(trimmed(-12.0)));
    refused_as(
        c.call(update(&m, with(transfer("main"), trimmed(3.0)))),
        ErrorCode::Invalid,
        "trim",
    );
    assert_eq!(c.meas(m.id).config.stimulus, Some(trimmed(-12.0)));
    h.shutdown();
}

/// A max level lowered under a stored stimulus does not stop the measurement being
/// renamed: only a stimulus set is held to the max in force (the arm refuses the other).
#[test]
fn a_kept_stimulus_is_not_held_to_a_max_lowered_since() {
    let (h, mut c) = start("meas-stim-lowered");
    let m = c.measurement(Command::MeasCreate {
        config: with(transfer("main"), pink(-20.0)),
    });
    c.ok(Command::GenCeiling(GenCeilingArgs {
        ceiling: Dbfs(-40.0),
        confirm_raise: false,
    }));
    let renamed = c.measurement(update(&m, with(transfer("renamed"), pink(-20.0))));
    assert_eq!(renamed.config.stimulus, Some(pink(-20.0)));
    refused_as(
        c.call(update(&renamed, with(transfer("renamed"), pink(-30.0)))),
        ErrorCode::Refused,
        "above the max level",
    );
    h.shutdown();
}
