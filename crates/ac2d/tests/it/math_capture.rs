//! A live average captured while its operands' averages still fill says so; captured once
//! they are full, it does not.
#![allow(clippy::unwrap_used)]

use ac2_proto::Command;
use ac2_proto::frame::OperandStatus;
use ac2_proto::units::MeasId;

use crate::math_traces::{average, newest, play, rig, tf};

#[test]
fn a_math_capture_says_whether_its_operands_had_settled() {
    let mut r = rig("math-early", &[b"d/4/tf"]);
    let c = &mut r.c;
    let m = c.measurement(Command::MeasCreate {
        config: average("Front", &[1, 2]),
    });
    assert_eq!(m.id, MeasId(4));
    c.ok(Command::MeasStart { meas: m.id });
    let capture = |name: &str| Command::TraceCapture {
        meas: MeasId(4),
        name: name.into(),
        slot: None,
    };
    let mut early = None;
    let mut filled = 0.0;
    for _ in 0..200 {
        play(&mut r.d, c, r.tok, 0.1);
        let [f] = newest(&r.sub, &r.d, [4]);
        let t = tf(&f);
        filled = t.meta.filled;
        if filled >= 1.0 {
            break;
        }
        if early.is_none() && t.mag.iter().any(|v| v.is_finite()) {
            early = Some(c.trace(capture("early")));
        }
    }
    assert!(filled >= 1.0, "{filled}");
    assert!(early.expect("captured while filling").captured_unsettled);
    assert!(!c.trace(capture("settled")).captured_unsettled);
    r.h.shutdown();
}

/// The usual order at a console: noise until the average is full, noise off, store. The
/// average is as full as it was, whatever the silence raises.
#[test]
fn a_full_average_stored_after_the_noise_stopped_is_settled() {
    let mut r = rig("tf-noise-off", &[b"d/1/tf"]);
    let c = &mut r.c;
    let mut filled = 0.0;
    for _ in 0..100 {
        play(&mut r.d, c, r.tok, 0.5);
        let [f] = newest(&r.sub, &r.d, [1]);
        filled = tf(&f).meta.filled;
        if filled >= 1.0 {
            break;
        }
    }
    assert!(filled >= 1.0, "{filled}");
    c.ok(Command::GenStop {
        which: ac2_proto::model::GenWhich::All,
    });
    let mut refused = false;
    for k in 0..4 {
        crate::common::run(&mut r.d, 0.5);
        let [f] = newest(&r.sub, &r.d, [1]);
        refused |= f.stamp.protection.0 & OperandStatus::REFUSING.0 != 0;
        assert!(tf(&f).meta.filled >= 1.0);
        let t = c.trace(Command::TraceCapture {
            meas: MeasId(1),
            name: format!("off {k}"),
            slot: None,
        });
        assert!(!t.captured_unsettled, "{k}");
    }
    assert!(
        refused,
        "the silence raised nothing: the case is not tested"
    );
    r.h.shutdown();
}
