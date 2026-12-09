//! A live measurement's stimulus (`MeasConfig::stimulus`): checked when it is set, kept
//! and published, played by nothing, against the real daemon.

use crate::common;
use ac2_proto::GenCeilingArgs;

use std::time::Duration;

use ac2_proto::model::{
    BandLimit, FilterOrder, MeasConfig, MeasKind, MeasSignal, MeasStimulus, Measurement,
};
use ac2_proto::units::{Dbfs, Hz, Samples};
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

fn pink(level: f64) -> MeasStimulus {
    MeasStimulus {
        signal: MeasSignal::Pink,
        level: Dbfs(level),
        band: None,
        outputs: vec![0],
    }
}

fn with(mut c: MeasConfig, s: MeasStimulus) -> MeasConfig {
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
/// above half the rate, a band on a sine, a level above the max level or full scale, an
/// output twice, a period that is no power of two.
#[test]
fn a_stimulus_is_checked_when_set() {
    let (h, mut c) = start("meas-stim-checks");
    let bad = [
        (
            MeasStimulus {
                outputs: vec![5],
                ..pink(-30.0)
            },
            ErrorCode::Invalid,
            "not an output of the stream",
        ),
        (
            MeasStimulus {
                signal: MeasSignal::Sine {
                    freq: Hz(30_000.0),
                    on_bin: false,
                },
                ..pink(-30.0)
            },
            ErrorCode::Invalid,
            "Nyquist",
        ),
        (
            MeasStimulus {
                signal: MeasSignal::Sine {
                    freq: Hz(1000.0),
                    on_bin: false,
                },
                band: Some(BandLimit {
                    highpass: Some(Hz(100.0)),
                    lowpass: None,
                    order: FilterOrder::Second,
                }),
                ..pink(-30.0)
            },
            ErrorCode::Invalid,
            "noise only",
        ),
        (pink(-5.0), ErrorCode::Refused, "above the max level"),
        (pink(1.0), ErrorCode::Invalid, "≤ 0"),
        (
            MeasStimulus {
                outputs: vec![0, 0],
                ..pink(-30.0)
            },
            ErrorCode::Invalid,
            "listed twice",
        ),
        (
            MeasStimulus {
                signal: MeasSignal::PeriodicPink {
                    period: Samples(3000),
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
