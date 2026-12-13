//! A capture stores only a result the measurement is still renewing: once its reference
//! stops delivering, the averages it holds are refused with how old they are and why, a
//! stop and start leaves nothing from before to capture, and fresh audio makes it capture
//! again. The measurement's `State.results` entry says the same without a capture.

use super::*;

fn capture(c: &mut Client, name: &str) -> Result<ac2_proto::ReplyBody, ac2_proto::ProtoError> {
    c.call(Command::TraceCapture {
        require_settled: false,
        meas: MeasId(1),
        name: name.into(),
        slot: None,
    })
}

/// The reference input of `transfer("main")`.
const SILENT: NoResult = NoResult::ReferenceSilent { input: 0 };

/// Refused for a silent reference: either nothing taken in since the stimulus stopped, or
/// what was (the fade-out) aged past the job's cadence.
#[track_caller]
fn refused_silent(c: &mut Client, name: &str) -> ErrorDetail {
    let e = capture(c, name).unwrap_err();
    assert_eq!(e.code, ErrorCode::Invalid, "{e:?}");
    let detail = e.detail.clone().expect("typed");
    match &detail {
        ErrorDetail::NoResult { meas, why } => assert_eq!((*meas, *why), (MeasId(1), SILENT)),
        ErrorDetail::ResultOld { meas, age } => {
            assert_eq!(*meas, MeasId(1));
            assert_eq!(age.why, Some(SILENT), "{e:?}");
            assert!(age.age_s > 0.0, "{e:?}");
        }
        _ => panic!("{e:?}"),
    }
    detail
}

/// Measurement 1's `State.results` entry once it satisfies `want`, as the daemon publishes
/// it on its own schedule.
#[track_caller]
fn result_until(c: &mut Client, want: impl Fn(&ResultStatus) -> bool) -> ResultStatus {
    let mut last = None;
    for _ in 0..50 {
        last = c
            .state()
            .results
            .iter()
            .find(|r| r.meas == MeasId(1))
            .map(|r| r.status);
        if last.as_ref().is_some_and(&want) {
            return last.unwrap();
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("State.results of measurement 1: {last:?}");
}

/// What a silent reference reads as in the state: no result, or one held and old.
fn silent(s: &ResultStatus) -> bool {
    match s {
        ResultStatus::Nothing { why } => *why == SILENT,
        ResultStatus::Old { why, .. } => *why == Some(SILENT),
        ResultStatus::Current => false,
    }
}

#[test]
fn a_starved_transfer_is_not_captured() {
    let mut r = rig("stale");
    let gain_db = 20.0 * f32::log10(ACOUSTIC_GAIN);
    r.c.captured(Command::TraceCapture {
        require_settled: false,
        meas: MeasId(1),
        name: "live".into(),
        slot: None,
    });

    // The reference goes silent: the job holds its averages and stops renewing them.
    r.c.ok(Command::GenStop {
        which: ac2_proto::model::GenWhich::All,
    });
    run(&mut r.d, 15.0);
    refused_silent(&mut r.c, "stale");
    // The state says so before anyone captures.
    assert!(matches!(
        result_until(&mut r.c, silent),
        ResultStatus::Old { .. }
    ));
    // However often it is asked, at any later point.
    run(&mut r.d, 5.0);
    refused_silent(&mut r.c, "stale again");

    // Stopped, it keeps what it showed, which was already stale: still refused.
    r.c.ok(Command::MeasStop { meas: MeasId(1) });
    refused_silent(&mut r.c, "kept");

    // Started again, nothing from before is left; the reference is still silent.
    r.c.ok(Command::MeasStart { meas: MeasId(1) });
    let e = capture(&mut r.c, "restarted").unwrap_err();
    assert!(
        matches!(e.detail, Some(ErrorDetail::NoResult { .. })),
        "{e:?}"
    );
    run(&mut r.d, 3.0);
    assert_eq!(
        capture(&mut r.c, "restarted").unwrap_err().detail,
        Some(ErrorDetail::NoResult {
            meas: MeasId(1),
            why: SILENT
        })
    );
    assert_eq!(
        result_until(&mut r.c, |s| matches!(s, ResultStatus::Nothing { .. })),
        ResultStatus::Nothing { why: SILENT }
    );

    // The stimulus back: fresh results capture again, of what plays now.
    r.c.arm_fire(
        r.tok,
        GeneratorSettings {
            signal: Signal::Pink,
            level: Dbfs(-20.0),
            band: None,
            outputs: vec![0],
        },
    );
    settle(&mut r.d, &mut r.c, &r.sub, r.tok, 0);
    result_until(&mut r.c, |s| *s == ResultStatus::Current);
    let t = r.c.captured(Command::TraceCapture {
        require_settled: false,
        meas: MeasId(1),
        name: "fresh".into(),
        slot: None,
    });
    let d = data(&mut r.c, t.id);
    for i in band() {
        assert!((d.mag_db[i] - gain_db).abs() < 0.3, "{}", d.mag_db[i]);
    }
}

#[test]
fn the_state_says_why_a_measurement_has_no_result() {
    let mut r = rig("why");
    // Measuring: current, without a capture.
    result_until(&mut r.c, |s| *s == ResultStatus::Current);
    // Silent reference: the state names the reference input.
    r.c.ok(Command::GenStop {
        which: ac2_proto::model::GenWhich::All,
    });
    run(&mut r.d, 15.0);
    let s = result_until(&mut r.c, silent);
    assert!(silent(&s), "{s:?}");
    // Stimulus back: current again.
    r.c.arm_fire(
        r.tok,
        GeneratorSettings {
            signal: Signal::Pink,
            level: Dbfs(-20.0),
            band: None,
            outputs: vec![0],
        },
    );
    settle(&mut r.d, &mut r.c, &r.sub, r.tok, 0);
    result_until(&mut r.c, |s| *s == ResultStatus::Current);
}

#[test]
fn a_capture_that_asks_for_a_settled_average_waits_for_one() {
    let mut r = rig("settled");
    let ask = |c: &mut Client, name: &str| {
        c.call(Command::TraceCapture {
            require_settled: true,
            meas: MeasId(1),
            name: name.into(),
            slot: None,
        })
    };
    let traces = |c: &mut Client| c.state().traces.len();
    // The averages start over: what follows is a part-full average.
    r.c.ok(Command::MeasReset { meas: MeasId(1) });
    run(&mut r.d, 0.3);
    r.c.ok(Command::GenRefresh { lease_token: r.tok });
    let before = traces(&mut r.c);
    let e = ask(&mut r.c, "early").unwrap_err();
    match e.detail {
        Some(ErrorDetail::NotSettled {
            meas: MeasId(1),
            filled: Some(f),
        }) => assert!((0.0..1.0).contains(&f), "{f}"),
        _ => panic!("{e:?}"),
    }
    assert_eq!(traces(&mut r.c), before, "nothing stored");
    // Once the averages are full, the same request stores and says so.
    let mut got = None;
    for _ in 0..60 {
        run(&mut r.d, 0.5);
        r.c.ok(Command::GenRefresh { lease_token: r.tok });
        match ask(&mut r.c, "settled") {
            Ok(b) => {
                got = Some(b.capture_reply());
                break;
            }
            Err(e) => assert!(
                matches!(e.detail, Some(ErrorDetail::NotSettled { .. })),
                "{e:?}"
            ),
        }
    }
    let got = got.expect("settled within 30 s");
    assert!(got.settled);
    assert_eq!(got.filled, Some(1.0));
    assert!(!got.trace.captured_unsettled);
    assert_eq!(traces(&mut r.c), before + 1);
}
