//! One sweep measurement, a list of levels: one run plays each level in the order typed
//! and stores a trace per level; a list with a level the output would refuse plays none of
//! it; a run stopped part-way keeps the levels it finished and reads as incomplete.
#![allow(clippy::unwrap_used)]

use crate::common;
use crate::sweep::{arm, create, request, run_until, setup, start};

use ac2_proto::model::{SweepConfig, SweepFailure, SweepInputKind, SweepStatus, TraceSource};
use ac2_proto::units::Dbfs;
use ac2_proto::{Command, ErrorCode};
use common::*;

fn levels(ls: &[f64]) -> SweepConfig {
    SweepConfig {
        levels: ls.iter().map(|&l| Dbfs(l)).collect(),
        ..request(ls[0])
    }
}

#[test]
fn slow_a_run_of_three_levels_stores_a_trace_per_level() {
    let (_h, _b, mut c, sub, ka, mut d, token) = setup();
    let meas = create(&mut c, "Rack L", levels(&[-40.0, -30.0, -20.0]));
    arm(&mut c, token, meas);
    let r = start(&mut c, token, meas);
    assert_eq!(
        r.status,
        SweepStatus::Playing {
            level: 1,
            repeat: 1
        }
    );
    let second = run_until(&mut d, &mut c, &sub, &ka, token, |x| {
        x.id == r.id && !matches!(x.status, SweepStatus::Playing { level: 1, .. })
    });
    assert_eq!(
        second.status,
        SweepStatus::Playing {
            level: 2,
            repeat: 1
        }
    );
    let done = run_until(&mut d, &mut c, &sub, &ka, token, |x| {
        x.id == r.id && !x.active()
    });
    let SweepStatus::Done { traces } = done.status else {
        panic!("sweep failed: {:?}", done.status);
    };
    assert_eq!(traces.len(), 3);
    let data: Vec<_> = traces
        .iter()
        .map(|&trace| {
            c.trace_data(Command::TraceGet {
                trace,
                peaks: Vec::new(),
            })
        })
        .collect();
    for (t, (name, level)) in data.iter().zip([
        ("Run 1 \u{b7} \u{2212}40.0 dBFS", -40.0),
        ("Run 1 \u{b7} \u{2212}30.0 dBFS", -30.0),
        ("Run 1 \u{b7} \u{2212}20.0 dBFS", -20.0),
    ]) {
        assert_eq!(t.meta.edit.name, name);
        let TraceSource::Sweep {
            level: l,
            number,
            input_kind,
            input_name,
            ..
        } = &t.meta.source
        else {
            panic!("{:?}", t.meta.source);
        };
        assert_eq!((*l, *number), (Dbfs(level), 1));
        assert_eq!(
            *input_kind,
            SweepInputKind::Mic,
            "an undeclared input is a mic"
        );
        assert!(!input_name.is_empty());
    }
    // The fake path is linear at the fundamental: every level reads the same response.
    let n = data[0].mag_db.len();
    for t in &data[1..] {
        for i in n / 4..3 * n / 4 {
            let (a, b) = (data[0].mag_db[i], t.mag_db[i]);
            assert!((a - b).abs() < 0.1, "column {i}: {a} vs {b}");
        }
    }
    // The run's generator is disarmed after its last level, as after one.
    let st = c.state();
    assert!(!st.generator.armed() && !st.generator.firing());
}

/// Each level is admitted before anything plays: one level above the maximum refuses the
/// whole list.
#[test]
fn a_list_with_a_level_above_the_maximum_plays_none_of_it() {
    let (_h, _b, mut c, _sub, _ka, _d, token) = setup();
    let meas = create(&mut c, "too loud", levels(&[-40.0, -5.0, -30.0]));
    let e = c.call(arm_meas_cmd(token, meas)).unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused);
    assert!(e.msg.contains("max level"), "{}", e.msg);
    let st = c.state();
    assert!(!st.generator.armed() && !st.generator.firing() && st.sweep.is_none());
    // Seventeen levels are no list.
    let e = c
        .call(Command::MeasCreate {
            config: ac2_proto::model::MeasConfig {
                scope: ac2_proto::model::MeasScope::Session,
                name: "long".into(),
                kind: ac2_proto::model::MeasKind::Sweep {
                    config: levels(&[-40.0; 17]),
                },
                stimulus: None,
            },
        })
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Invalid, "{}", e.msg);
}

/// A stop during level 2 keeps level 1's trace: the run ends incomplete, naming why.
#[test]
fn slow_a_stop_during_level_two_keeps_level_one() {
    let (_h, _b, mut c, sub, ka, mut d, token) = setup();
    let meas = create(&mut c, "Rack L", levels(&[-40.0, -30.0, -20.0]));
    arm(&mut c, token, meas);
    let r = start(&mut c, token, meas);
    run_until(&mut d, &mut c, &sub, &ka, token, |x| {
        x.id == r.id && matches!(x.status, SweepStatus::Playing { level: 2, .. })
    });
    // Level 1's analysis may still run: the stop waits for it.
    c.ok(Command::GenStop {
        which: ac2_proto::model::GenWhich::All,
    });
    let ended = run_until(&mut d, &mut c, &sub, &ka, token, |x| {
        x.id == r.id && !x.active()
    });
    let SweepStatus::Failed {
        reason,
        msg,
        traces,
        missing,
    } = ended.status
    else {
        panic!("{:?}", ended.status);
    };
    assert_eq!(reason, SweepFailure::Stopped, "{msg}");
    assert_eq!(traces.len(), 1, "level 1 kept");
    assert_eq!(missing, [Dbfs(-30.0), Dbfs(-20.0)]);
    let t = c.trace_data(Command::TraceGet {
        trace: traces[0],
        peaks: Vec::new(),
    });
    assert_eq!(t.meta.edit.name, "Run 1 \u{b7} \u{2212}40.0 dBFS");
    let st = c.state();
    assert_eq!(st.traces.len(), 1);
    assert!(!st.generator.firing());
}

/// Input 3 is captured but carries no sweep (it hears only noise): the first level is not
/// measured, the run ends there and stores nothing.
#[test]
fn slow_a_level_whose_input_carries_no_sweep_ends_the_run_not_measured() {
    let (_h, b, mut c, sub, ka, _first, token) = setup();
    c.ok(Command::StreamOpen {
        config: ac2_proto::model::StreamConfig {
            input_channels: vec![0, 1, 2],
            ..stream(true)
        },
    });
    // The reopened stream runs on a driver of its own.
    let mut d = driver(&b);
    let meas = create(
        &mut c,
        "Rack L",
        SweepConfig {
            measurement_inputs: vec![2],
            ..levels(&[-40.0, -30.0])
        },
    );
    arm(&mut c, token, meas);
    let r = start(&mut c, token, meas);
    let ended = run_until(&mut d, &mut c, &sub, &ka, token, |x| {
        x.id == r.id && !x.active()
    });
    let SweepStatus::Failed {
        reason,
        msg,
        traces,
        missing,
    } = ended.status
    else {
        panic!("{:?}", ended.status);
    };
    assert_eq!(reason, SweepFailure::NoStimulus, "{msg}");
    assert_eq!(
        msg,
        "level 1 (\u{2212}40.0 dBFS): in Input 3 carries no sweep above its noise; not measured"
    );
    assert!(traces.is_empty());
    assert_eq!(missing, [Dbfs(-40.0), Dbfs(-30.0)]);
    let st = c.state();
    assert!(st.traces.is_empty());
    assert!(!st.generator.firing());
}

/// One measured input carries the sweep and the other only noise: the level is measured,
/// and both inputs are stored as read.
#[test]
fn slow_an_input_without_the_sweep_beside_one_with_it_is_stored_as_read() {
    let (_h, b, mut c, sub, ka, _first, token) = setup();
    c.ok(Command::StreamOpen {
        config: ac2_proto::model::StreamConfig {
            input_channels: vec![0, 1, 2],
            ..stream(true)
        },
    });
    // The reopened stream runs on a driver of its own.
    let mut d = driver(&b);
    let meas = create(
        &mut c,
        "Rack L",
        SweepConfig {
            measurement_inputs: vec![1, 2],
            ..levels(&[-30.0])
        },
    );
    arm(&mut c, token, meas);
    let r = start(&mut c, token, meas);
    let done = run_until(&mut d, &mut c, &sub, &ka, token, |x| {
        x.id == r.id && !x.active()
    });
    let SweepStatus::Done { traces } = done.status else {
        panic!("{:?}", done.status);
    };
    assert_eq!(traces.len(), 2);
}
