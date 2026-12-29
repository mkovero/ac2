//! Spatial walks on the fake rig: moving the mic restarts each walk measurement with
//! tracking on, captures carry their positions and whether they were settled, the average
//! follows captures, redos and skips, the owners checks hold, a stream keeps the walk
//! and its plan, and a loaded walk restarts its measurements on their first run.
#![allow(clippy::unwrap_used)]

use crate::common;
use ac2_proto::{
    DelayFindArgs, DelaySetArgs, DelayTrackArgs, WalkCaptureArgs, WalkDeleteArgs, WalkGotoArgs,
    WalkRedoArgs, WalkSkipArgs, WalkSwapArgs,
};

use std::time::Duration;

use ac2_audio::{FakeBackend, FakeDriver};
use ac2_proto::frame::{Frame, FrameData};
use ac2_proto::model::layout::*;
use ac2_proto::model::*;
use ac2_proto::units::*;
use ac2_proto::{Command, ErrorCode};
use ac2d::Daemon;
use common::*;

const T: Duration = Duration::from_secs(10);

struct Rig {
    h: ac2d::Handle,
    c: Client,
    sub: Sub,
    tok: LeaseToken,
    d: FakeDriver,
    backend: FakeBackend,
    dir: tempfile::TempDir,
}

/// A daemon with a plan library and a session directory, one running transfer measurement
/// that fills in half a second, pink noise playing, and the sample plan in the library.
fn rig(name: &str, backend: FakeBackend) -> Rig {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = steady_config(backend.clone(), inproc(name));
    cfg.session_dir = Some(dir.path().join("sessions"));
    cfg.plan_dir = Some(dir.path().join("plans"));
    let h = Daemon::start(cfg).unwrap();
    let (mut c, sub) = connect(&h, &[b"d/1/tf"]);
    // A third input for a second mic.
    let mut s = stream(true);
    s.input_channels = vec![0, 1, 2];
    c.ok(Command::StreamOpen { config: s });
    let mut m = transfer("main");
    if let MeasKind::Transfer { config } = &mut m.kind {
        config.depth = DepthPolicy::FastLf {
            max_settle_s: Seconds(0.5),
        };
    }
    c.ok(Command::MeasCreate { config: m });
    c.ok(Command::MeasStart { meas: MeasId(1) });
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
    c.ok(Command::PlanSave {
        plan: ac2_proto::samples::plan(),
    });
    let d = driver(&backend);
    Rig {
        h,
        c,
        sub,
        tok,
        d,
        backend,
        dir,
    }
}

impl Rig {
    /// The newest TF frame after `seconds` more audio, of config rev `min_rev` or later.
    fn frame(&mut self, seconds: f64, min_rev: u64) -> Frame {
        run(&mut self.d, seconds);
        self.c.ok(Command::GenRefresh {
            lease_token: self.tok,
        });
        let end = end_sample(&self.d);
        self.sub
            .frame(T, |f| {
                matches!(f.data, FrameData::Tf(_))
                    && f.stamp.audio_sample.0 + 1 >= end
                    && f.stamp.config_rev.0 >= min_rev
            })
            .expect("tf frame covering the audio")
    }

    /// Runs until the averages are full; the first reading.
    fn fill(&mut self) -> f32 {
        let rev = self.meas(MeasId(1)).config_rev.0;
        let first = filled(&self.frame(0.1, rev));
        for _ in 0..100 {
            if filled(&self.frame(0.1, rev)) == 1.0 {
                return first;
            }
        }
        panic!("never filled");
    }

    fn state(&mut self) -> State {
        self.c.state()
    }

    fn meas(&mut self, id: MeasId) -> Measurement {
        self.state()
            .measurements
            .into_iter()
            .find(|m| m.id == id)
            .unwrap()
    }

    /// Whether transfer measurement `id` tracks its delay now.
    fn tracking(&mut self, id: MeasId) -> bool {
        self.c.delay_now(id).tracking
    }

    fn trace(&mut self, id: TraceId) -> TraceMeta {
        self.state()
            .traces
            .into_iter()
            .find(|t| t.id == id)
            .unwrap()
    }

    fn walk(&mut self, cmd: Command) -> WalkState {
        self.c.walk(cmd)
    }

    fn new_walk(&mut self, labels: &[&str]) -> WalkState {
        self.walk(Command::WalkNew(ac2_proto::WalkNewArgs {
            name: "Mains".into(),
            plan: "Hall".into(),
            kind: WalkKind::LiveTransfer,
            meas: vec![MeasId(1)],
            points: points(labels),
        }))
    }

    /// Fills, captures; the walk after.
    fn capture(&mut self, walk: WalkId) -> WalkState {
        self.fill();
        self.walk(Command::WalkCapture(WalkCaptureArgs { walk }))
    }

    /// The operands of the walk's average.
    fn average_of(&mut self, w: &WalkState) -> Vec<TraceId> {
        let m = self.meas(w.average.expect("an average"));
        let MeasKind::Math { config } = m.config.kind else {
            panic!("{m:?}");
        };
        let MathExpr::Average { of, .. } = config.expr else {
            panic!("{config:?}");
        };
        of.into_iter()
            .map(|o| match o {
                Operand::Trace { trace } => trace,
                other => panic!("{other:?}"),
            })
            .collect()
    }

    fn shutdown(mut self) {
        self.c.ok(Command::GenStop {
            which: ac2_proto::model::GenWhich::All,
        });
        self.h.shutdown();
    }
}

fn points(labels: &[&str]) -> Vec<WalkPointSpec> {
    labels
        .iter()
        .enumerate()
        .map(|(i, l)| WalkPointSpec {
            label: (*l).into(),
            at: [4.0 + 2.0 * i as f64, 12.0, 1.2],
        })
        .collect()
}

fn filled(f: &Frame) -> f32 {
    match &f.data {
        FrameData::Tf(t) => t.meta.filled,
        other => panic!("{other:?}"),
    }
}

fn captured(w: &WalkState, i: usize) -> TraceId {
    match &w.points[i].state {
        PointState::Captured { trace, .. } => *trace,
        other => panic!("{other:?}"),
    }
}

#[test]
fn moving_to_a_point_resets_each_walk_measurement_and_turns_tracking_on() {
    let mut r = rig("walk-move", manual_rig());
    r.fill();
    assert!(!r.tracking(MeasId(1)));

    let w = r.new_walk(&["P1", "P2", "P3"]);
    assert_eq!(w.step, Some(0));
    assert!(r.tracking(MeasId(1)));
    let first = r.fill();
    assert!(first < 0.5, "walk.new restarts the averages: {first}");

    r.walk(Command::WalkGoto(WalkGotoArgs {
        walk: w.id,
        step: 2,
    }));
    let first = r.fill();
    assert!(first < 0.5, "walk.goto restarts the averages: {first}");

    // The capture's advance is a move too.
    let w = r.walk(Command::WalkCapture(WalkCaptureArgs { walk: w.id }));
    assert_eq!(w.step, Some(0), "on to the next pending point, wrapping");
    let first = r.fill();
    assert!(first < 0.5, "the advance restarts the averages: {first}");
    r.shutdown();
}

/// A delay typed before ac2 found any stands for the arrival: right or wrong, corrected or
/// stepped, it is replaced by the arrival the walk's tracking finds, not added to it. What
/// the operator adds from then on is an offset, and stays.
#[test]
fn a_typed_delay_gives_way_to_the_arrival_the_walk_finds() {
    let mut r = rig("walk-typed-delay", manual_rig());
    let arrival = f64::from(ACOUSTIC_DELAY);
    let samples = |s: f64| Seconds(s / f64::from(FS));
    let set = |r: &mut Rig, s: f64| {
        r.c.delay(Command::DelaySet(DelaySetArgs {
            meas: MeasId(1),
            delay: samples(s),
        }));
    };
    let step = |r: &mut Rig, s: f64| {
        r.c.delay(Command::DelayNudge(ac2_proto::DelayNudgeArgs {
            meas: MeasId(1),
            by: samples(s),
        }));
    };
    let at = |r: &mut Rig| {
        let d = r.c.delay_now(MeasId(1));
        (d.applied_samples, d.nudged_samples)
    };
    set(&mut r, arrival + 30.0);
    set(&mut r, arrival - 1.0);
    step(&mut r, 1.0);
    assert_eq!(at(&mut r).0, arrival);

    let w = r.new_walk(&["P1", "P2"]);
    r.fill();
    r.frame(2.0, 0);
    let (applied, nudged) = at(&mut r);
    assert!((applied - arrival).abs() < 0.1, "{applied}, not {arrival}");
    assert_eq!(nudged, 0.0);

    step(&mut r, 3.0);
    r.walk(Command::WalkGoto(WalkGotoArgs {
        walk: w.id,
        step: 1,
    }));
    r.frame(2.0, 0);
    let (applied, nudged) = at(&mut r);
    assert!((applied - arrival - 3.0).abs() < 0.1, "{applied}");
    assert_eq!(nudged, 3.0);
    r.shutdown();
}

#[test]
fn captures_carry_positions_and_a_delay_step_restarts_filled() {
    let mut r = rig("walk-capture", manual_rig());
    let w = r.new_walk(&["P1", "P2", "P3"]);
    r.fill();
    // A delay step mid-walk starts the stages over: a capture once every stage has
    // averaged again, but before they are full, is unsettled (before that there is
    // nothing to capture).
    let rev =
        r.c.delay(Command::DelaySet(DelaySetArgs {
            meas: MeasId(1),
            delay: Seconds(0.05),
        }))
        .rev
        .0;
    let mut f = filled(&r.frame(0.1, rev));
    while f == 0.0 {
        f = filled(&r.frame(0.1, rev));
    }
    assert!(f < 1.0, "{f}");
    let w = r.walk(Command::WalkCapture(WalkCaptureArgs { walk: w.id }));
    let t1 = r.trace(captured(&w, 0));
    assert!(t1.captured_unsettled);
    assert_eq!(t1.edit.name, "P1 · main");
    assert_eq!(
        t1.position,
        Some(TracePosition {
            label: "P1".into(),
            at: [4.0, 12.0, 1.2],
            plan: "Hall".into(),
            walk: w.id,
        })
    );
    assert!(!t1.superseded);
    // The point records what its trace records of the chain, and when.
    let PointState::Captured { context, .. } = &w.points[0].state else {
        panic!("{w:?}");
    };
    assert_eq!(context.at, t1.created_at);
    assert_eq!(context.mic, t1.mic);
    assert_eq!(context.eq_in.len(), t1.eq_in.len());
    assert_eq!(w.points[0].mic.meas, MeasId(1));
    assert_eq!(w.average, None, "one capture is no average");

    // Settled this time; the second capture makes the average, under the walk's
    // measurement.
    let w = r.capture(w.id);
    let t2 = r.trace(captured(&w, 1));
    assert!(!t2.captured_unsettled);
    assert_eq!(t2.position.as_ref().unwrap().label, "P2");
    assert_eq!(r.average_of(&w), vec![t1.id, t2.id]);
    let avg = r.meas(w.average.unwrap());
    let MeasKind::Math { config } = &avg.config.kind else {
        panic!("{avg:?}");
    };
    assert_eq!(config.owner, TraceOwner::Meas { meas: MeasId(1) });
    assert_eq!(config.domain, MathDomain::Transfer);
    assert_eq!(avg.config.name, "Mains · average");
    assert!(avg.running);

    // Capturing a captured point is refused; the walk is at P3.
    assert_eq!(w.step, Some(2));
    r.walk(Command::WalkGoto(WalkGotoArgs {
        walk: w.id,
        step: 0,
    }));
    let e =
        r.c.call(Command::WalkCapture(WalkCaptureArgs { walk: w.id }))
            .unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    r.shutdown();
}

/// A point's curve is of that point: while its reference is silent, and while part of the
/// average is from before the silence, a walk's capture is refused with the age, though a
/// plain capture would store it marked.
#[test]
fn a_walk_does_not_capture_a_stale_result() {
    let at = 20.0;
    let mut r = rig("walk-stale", pausing_rig(at as u64, 15));
    let w = r.new_walk(&["P1", "P2"]);
    r.fill();
    let ran_to = |r: &mut Rig, s: f64| {
        let ran = r.d.blocks() as f64 * f64::from(BLOCK) / f64::from(FS);
        run(&mut r.d, s - ran);
        r.c.ok(Command::GenRefresh { lease_token: r.tok });
        let rev = r.meas(MeasId(1)).config_rev.0;
        r.frame(0.05, rev);
    };
    let refused = |r: &mut Rig| {
        let e =
            r.c.call(Command::WalkCapture(WalkCaptureArgs { walk: w.id }))
                .unwrap_err();
        assert_eq!(e.code, ErrorCode::Invalid, "{e:?}");
        e.msg
    };
    ran_to(&mut r, at + 10.0);
    let silent = "main: reference silent, no current result to capture (the newest is ";
    let msg = refused(&mut r);
    assert!(msg.starts_with(silent), "{msg}");
    // Sounding again: the highs are new, the lows not yet.
    ran_to(&mut r, at + 15.0);
    let msg = (0..40)
        .map(|_| {
            let rev = r.meas(MeasId(1)).config_rev.0;
            r.frame(0.1, rev);
            refused(&mut r)
        })
        .find(|m| !m.starts_with(silent))
        .expect("sounding again");
    assert!(
        msg.starts_with("main: no current result to capture (part of it is ")
            && msg.ends_with(" s old)"),
        "{msg}"
    );
    ran_to(&mut r, at + 25.0);
    let w = r.walk(Command::WalkCapture(WalkCaptureArgs { walk: w.id }));
    let t = r.trace(captured(&w, 0));
    assert_eq!((t.stale, t.captured_unsettled), (None, false));
    r.shutdown();
}

#[test]
fn redo_and_skip_supersede_and_the_average_follows() {
    let mut r = rig("walk-redo", manual_rig());
    let w = r.new_walk(&["P1", "P2", "P3"]);
    r.capture(w.id);
    r.capture(w.id);
    let w = r.capture(w.id);
    assert_eq!(w.step, None, "every point captured");
    let (t1, t2, t3) = (captured(&w, 0), captured(&w, 1), captured(&w, 2));
    assert_eq!(r.average_of(&w), vec![t1, t2, t3]);

    let w = r.walk(Command::WalkRedo(WalkRedoArgs {
        walk: w.id,
        point: 0,
    }));
    assert_eq!(w.step, Some(0));
    assert_eq!(w.points[0].state, PointState::Pending);
    assert!(r.trace(t1).superseded, "kept, superseded");
    assert_eq!(r.average_of(&w), vec![t2, t3]);
    let first = r.fill();
    assert!(first < 0.5, "a redo is a move: {first}");

    let w = r.walk(Command::WalkCapture(WalkCaptureArgs { walk: w.id }));
    let t1b = captured(&w, 0);
    assert_ne!(t1b, t1);
    assert_eq!(r.average_of(&w), vec![t1b, t2, t3], "in point order");

    let w = r.walk(Command::WalkSkip(WalkSkipArgs {
        walk: w.id,
        point: 1,
    }));
    assert_eq!(w.points[1].state, PointState::Skipped);
    assert!(r.trace(t2).superseded);
    assert_eq!(r.average_of(&w), vec![t1b, t3]);

    // Fewer than two captures: the average stays, with what is left, and says NO AVERAGE.
    let avg = w.average;
    let w = r.walk(Command::WalkRedo(WalkRedoArgs {
        walk: w.id,
        point: 2,
    }));
    assert_eq!(w.average, avg, "the panes showing it keep it");
    assert_eq!(r.average_of(&w), vec![t1b]);
    let w = r.walk(Command::WalkRedo(WalkRedoArgs {
        walk: w.id,
        point: 0,
    }));
    assert_eq!(w.average, avg);
    assert!(r.average_of(&w).is_empty());
    // The next captures fill the same average again.
    r.walk(Command::WalkGoto(WalkGotoArgs {
        walk: w.id,
        step: 0,
    }));
    let w = r.capture(w.id);
    let w = r.capture(w.id);
    assert_eq!(w.average, avg);
    assert_eq!(r.average_of(&w).len(), 2);
    r.shutdown();
}

/// The second mic: a transfer on input 2, running.
fn second_mic(r: &mut Rig) -> MeasId {
    let mut m = transfer("second");
    if let MeasKind::Transfer { config } = &mut m.kind {
        config.measurement_input = 2;
    }
    let id = r.c.measurement(Command::MeasCreate { config: m }).id;
    r.c.ok(Command::MeasStart { meas: id });
    id
}

fn tracking(r: &mut Rig, meas: MeasId) -> bool {
    r.state().delay(meas).is_some_and(|d| d.tracking)
}

#[test]
fn two_mics_capture_a_step_at_a_time_and_swap_skip_redo_per_point() {
    let mut r = rig("walk-two-mics", manual_rig());
    let m2 = second_mic(&mut r);
    // P1 left and P2 right of the hall, then a row further back, then one more on the right.
    let at = [
        [2.0, 10.0],
        [18.0, 10.0],
        [16.0, 14.0],
        [4.0, 14.0],
        [17.0, 18.0],
    ];
    let points: Vec<WalkPointSpec> = at
        .iter()
        .enumerate()
        .map(|(i, a)| WalkPointSpec {
            label: format!("P{}", i + 1),
            at: [a[0], a[1], 1.2],
        })
        .collect();
    let w = r.walk(Command::WalkNew(ac2_proto::WalkNewArgs {
        name: "Mains".into(),
        plan: "Hall".into(),
        kind: WalkKind::LiveTransfer,
        meas: vec![MeasId(1), m2],
        points,
    }));
    // Each mic walks its own side: the cables cross nowhere.
    let plan: Vec<(u16, MeasId)> = w.points.iter().map(|p| (p.step, p.mic.meas)).collect();
    assert_eq!(
        plan,
        vec![(0, MeasId(1)), (0, m2), (1, m2), (1, MeasId(1)), (2, m2)]
    );
    assert_eq!(w.step, Some(0));
    assert_eq!(w.standing(), vec![0, 1]);
    assert!(tracking(&mut r, MeasId(1)) && tracking(&mut r, m2));

    // One capture, both mics: two traces at two points, and the average of them.
    r.c.ok(Command::DelayTrack(DelayTrackArgs {
        meas: m2,
        enabled: false,
    }));
    let w = r.capture(w.id);
    let (t1, t2) = (captured(&w, 0), captured(&w, 1));
    assert_eq!(r.trace(t1).edit.name, "P1 · main");
    assert_eq!(r.trace(t2).edit.name, "P2 · second");
    assert_eq!(r.trace(t2).position.unwrap().label, "P2");
    assert_eq!(r.average_of(&w), vec![t1, t2]);
    assert_eq!(w.step, Some(1));
    // The move to the next step restarts both measurements, tracking on.
    assert!(
        tracking(&mut r, m2),
        "the advance restarts every walk measurement"
    );
    let first = r.fill();
    assert!(first < 0.5, "the advance restarts the averages: {first}");

    // The mics trade places at P3 and P4; P5, planned from where the second mic stood at P3,
    // goes to the mic that stands there now.
    let w = r.walk(Command::WalkSwap(WalkSwapArgs {
        walk: w.id,
        points: vec![2, 3],
    }));
    assert_eq!(
        (w.points[2].mic.meas, w.points[3].mic.meas),
        (MeasId(1), m2)
    );
    assert_eq!(w.points[4].mic.meas, MeasId(1));
    let e =
        r.c.call(Command::WalkSwap(WalkSwapArgs {
            walk: w.id,
            points: vec![0, 2],
        }))
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "P1 is captured: {e:?}");

    // Skipping one point of a step leaves the other mic standing.
    let w = r.walk(Command::WalkSkip(WalkSkipArgs {
        walk: w.id,
        point: 3,
    }));
    assert_eq!(w.points[3].state, PointState::Skipped);
    assert_eq!(w.step, Some(1));
    assert_eq!(w.standing(), vec![2]);
    let w = r.capture(w.id);
    let t3 = captured(&w, 2);
    assert_eq!(r.trace(t3).edit.name, "P3 · main");
    assert_eq!(w.points[2].mic.meas, MeasId(1));
    assert_eq!(w.step, Some(2));
    assert_eq!(r.average_of(&w), vec![t1, t2, t3]);

    // Redoing one point goes back to its step with only its mic: the other's capture stays.
    let w = r.walk(Command::WalkRedo(WalkRedoArgs {
        walk: w.id,
        point: 0,
    }));
    assert_eq!(w.step, Some(0));
    assert_eq!(w.standing(), vec![0]);
    assert!(r.trace(t1).superseded);
    assert_eq!(r.average_of(&w), vec![t2, t3]);
    let w = r.capture(w.id);
    let t1b = captured(&w, 0);
    assert_eq!(w.step, Some(2), "on to the step still pending");
    let w = r.capture(w.id);
    assert_eq!(w.step, None);
    let t5 = captured(&w, 4);
    assert_eq!(r.trace(t5).edit.name, "P5 · main");
    assert_eq!(r.average_of(&w), vec![t1b, t2, t3, t5]);
    r.shutdown();
}

#[test]
fn what_a_walk_names_cannot_be_deleted_and_its_delete_keeps_them() {
    let mut r = rig("walk-owners", manual_rig());
    let w = r.new_walk(&["P1", "P2"]);
    let w1 = r.capture(w.id);
    let t1 = captured(&w1, 0);
    // Before the average, only the walk names the first capture.
    let e = r.c.call(Command::TraceDelete { trace: t1 }).unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    let w = r.capture(w.id);
    let avg = w.average.unwrap();
    for meas in [MeasId(1), avg] {
        for traces in [OwnedTraces::Keep, OwnedTraces::Delete] {
            let e = r.c.call(Command::MeasDelete { meas, traces }).unwrap_err();
            assert_eq!(e.code, ErrorCode::Refused, "{meas}: {e:?}");
        }
    }
    let base = r.meas(MeasId(1)).edit_rev;
    let e =
        r.c.call(Command::MeasUpdate {
            meas: MeasId(1),
            base,
            config: spl("main", 1),
        })
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    // A second walk cannot take the measurement.
    let e =
        r.c.call(Command::WalkNew(ac2_proto::WalkNewArgs {
            name: "Again".into(),
            plan: "Hall".into(),
            kind: WalkKind::LiveTransfer,
            meas: vec![MeasId(1)],
            points: points(&["A"]),
        }))
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");

    r.c.ok(Command::WalkDelete(WalkDeleteArgs { walk: w.id }));
    let st = r.state();
    assert!(st.walks.is_empty());
    assert!(st.walk_plans.is_empty(), "no walk walks the copy");
    assert_eq!(st.traces.len(), 2, "the captures stay");
    assert!(
        st.measurements.iter().any(|m| m.id == avg),
        "the average stays"
    );
    // Now an ordinary average of ordinary traces.
    r.c.ok(Command::MeasDelete {
        meas: avg,
        traces: OwnedTraces::Keep,
    });
    r.c.ok(Command::TraceDelete { trace: t1 });
    r.shutdown();
}

#[test]
fn walk_new_refuses_what_it_cannot_walk() {
    let mut r = rig("walk-refusals", manual_rig());
    r.c.ok(Command::MeasCreate {
        config: transfer("second"),
    });
    let new = |meas: Vec<MeasId>, plan: &str, labels: &[&str]| {
        Command::WalkNew(ac2_proto::WalkNewArgs {
            name: "Mains".into(),
            plan: plan.into(),
            kind: WalkKind::LiveTransfer,
            meas,
            points: points(labels),
        })
    };
    let cases = [
        (
            new(vec![MeasId(1), MeasId(2)], "Hall", &["P1"]),
            ErrorCode::Invalid,
        ),
        (
            new(vec![MeasId(1), MeasId(1)], "Hall", &["P1"]),
            ErrorCode::Invalid,
        ),
        (
            new(vec![MeasId(1)], "Nowhere", &["P1"]),
            ErrorCode::NotFound,
        ),
        (new(vec![], "Hall", &["P1"]), ErrorCode::Invalid),
        (
            new(vec![MeasId(1)], "Hall", &["P1", "P1"]),
            ErrorCode::Invalid,
        ),
        (new(vec![MeasId(1)], "Hall", &[]), ErrorCode::Invalid),
        (new(vec![MeasId(9)], "Hall", &["P1"]), ErrorCode::NotFound),
    ];
    for (cmd, code) in cases {
        let e = r.c.call(cmd).unwrap_err();
        assert_eq!(e.code, code, "{e:?}");
    }
    let e =
        r.c.call(new(vec![MeasId(1), MeasId(2)], "Hall", &["P1"]))
            .unwrap_err();
    assert!(e.msg.contains("its own input"), "{}", e.msg);
    assert!(r.state().walks.is_empty());
    r.shutdown();
}

#[test]
fn awaiting_pick_reaches_the_walk_pane_and_marks_the_capture_unsettled() {
    let mut r = rig("walk-pick", crate::transfer::two_arrival_rig());
    let w = r.new_walk(&["P1", "P2"]);
    // A walk pane under the walk's measurement, naming the walk.
    let pane = LayoutPane {
        kind: PaneKind::Walk,
        transfer_view: TransferView::Magnitude,
        spectrum_view: SpectrumView::Spectrograph,
        spectrum_camera: ac2_proto::model::layout::SpectrumCamera::DEFAULT,
        spl_view: SplView::MeterLeq,
        sweep_view: SweepView::Response,
        programme_view: ProgrammeView::Meters,
        sweep_reference: true,
        sweep_peaks: false,
        dynamics: ac2_proto::model::layout::DynamicsPane::default(),
        chrome: PlotChrome::Full,
        min_max: false,
        display: Default::default(),
        content: PaneContent::Walk {
            rig: RigRef::ThisRig,
            walk: w.id,
        },
        levels: LayoutLevels::default(),
        plates: LayoutPlates::default(),
    };
    r.c.ok(Command::MeasLayout {
        meas: MeasId(1),
        layout: Some(PaneLayout::Pane {
            pane: Box::new(pane),
        }),
        automatic: false,
    });
    for _ in 0..6 {
        r.frame(0.5, 0);
    }
    let f = r.c.delay_finding(Command::DelayFind(DelayFindArgs {
        meas: MeasId(1),
        band: FinderBand::Full,
        observation: None,
    }));
    assert!(matches!(f.outcome, DelayOutcome::Ambiguous { .. }), "{f:?}");
    // What the walk pane reads: its walk, at P1, with the measurement waiting for a pick.
    let st = r.state();
    let m = st.measurements.iter().find(|m| m.id == MeasId(1)).unwrap();
    assert!(st.delay(MeasId(1)).unwrap().awaiting_pick);
    let Some(PaneLayout::Pane { pane }) = &m.layout else {
        panic!("{:?}", m.layout);
    };
    assert_eq!(
        pane.content,
        PaneContent::Walk {
            rig: RigRef::ThisRig,
            walk: w.id
        }
    );
    assert_eq!(st.walks[0].step, Some(0));

    let w = r.capture(w.id);
    assert!(r.trace(captured(&w, 0)).captured_unsettled);
    r.shutdown();
}

#[test]
fn a_session_round_trip_keeps_the_walk_and_its_plan() {
    let mut r = rig("walk-stream", manual_rig());
    let w = r.new_walk(&["P1", "P2", "P3"]);
    r.capture(w.id);
    r.capture(w.id);
    let saved = r.state();
    r.c.ok(Command::FileSave {
        session: SessionRef::Name {
            name: "walked".into(),
        },
        overwrite: false,
    });
    // The library's plan goes; the stream holds its copy.
    r.c.ok(Command::PlanDelete {
        name: "Hall".into(),
    });
    r.c.ok(Command::FileLoad {
        session: SessionRef::Name {
            name: "walked".into(),
        },
        discard: true,
    });
    let back = r.state();
    assert_eq!(back.walks, saved.walks);
    assert_eq!(back.walk_plans, saved.walk_plans);
    assert_eq!(back.walk_plans[0], ac2_proto::samples::plan());
    assert!(back.plans.is_empty());
    let positions = |s: &State| {
        let mut p: Vec<_> = s
            .traces
            .iter()
            .map(|t| (t.id, t.position.clone(), t.captured_unsettled))
            .collect();
        p.sort_by_key(|x| x.0);
        p
    };
    assert_eq!(positions(&back), positions(&saved));
    // The loaded average still averages the loaded captures, and the walk goes on from
    // where it was.
    let w = back.walks[0].clone();
    assert_eq!(r.average_of(&w), vec![captured(&w, 0), captured(&w, 1)]);
    let w = r.walk(Command::WalkSkip(WalkSkipArgs {
        walk: w.id,
        point: w.standing()[0] as u16,
    }));
    assert_eq!(w.points[2].state, PointState::Skipped);
    r.h.shutdown();
}

#[test]
fn a_loaded_walk_restarts_its_measurements_on_their_first_run_only() {
    let mut r = rig("walk-resume", manual_rig());
    let w = r.new_walk(&["P1", "P2"]);
    r.capture(w.id);
    // Saved stopped and not tracking: the load alone must not restart anything.
    r.c.ok(Command::MeasStop { meas: MeasId(1) });
    r.c.ok(Command::DelayTrack(DelayTrackArgs {
        meas: MeasId(1),
        enabled: false,
    }));
    r.c.ok(Command::FileSave {
        session: SessionRef::Name {
            name: "resumed".into(),
        },
        overwrite: false,
    });
    r.c.ok(Command::FileLoad {
        session: SessionRef::Name {
            name: "resumed".into(),
        },
        discard: true,
    });
    let m = r.meas(MeasId(1));
    assert!(!m.running);
    assert!(!r.tracking(MeasId(1)));
    resume_audio(&mut r);

    // The first run is a move: tracking on, the average starts empty.
    r.c.ok(Command::MeasStart { meas: MeasId(1) });
    assert!(r.tracking(MeasId(1)));
    let first = r.fill();
    assert!(first < 0.5, "the first run restarts the averages: {first}");

    // Once: a second start neither resets the full average nor turns tracking back on.
    r.c.ok(Command::DelayTrack(DelayTrackArgs {
        meas: MeasId(1),
        enabled: false,
    }));
    let rev = r.meas(MeasId(1)).config_rev.0;
    r.c.ok(Command::MeasStart { meas: MeasId(1) });
    assert!(!r.tracking(MeasId(1)));
    let again = filled(&r.frame(0.1, rev));
    assert_eq!(again, 1.0, "a second start keeps the average");
    r.c.ok(Command::MeasStop { meas: MeasId(1) });
    r.c.ok(Command::MeasStart { meas: MeasId(1) });
    assert!(!r.tracking(MeasId(1)));

    // Saved running, the load is its first run.
    r.c.ok(Command::FileSave {
        session: SessionRef::Name {
            name: "resumed-running".into(),
        },
        overwrite: false,
    });
    r.c.ok(Command::FileLoad {
        session: SessionRef::Name {
            name: "resumed-running".into(),
        },
        discard: true,
    });
    let m = r.meas(MeasId(1));
    assert!(m.running);
    assert!(r.tracking(MeasId(1)));
    r.shutdown();
}

/// After a load: the reopened stream's driver, and pink noise playing again (a load
/// disarms the generator and ends the lease).
fn resume_audio(r: &mut Rig) {
    r.d = driver(&r.backend);
    r.tok = r.c.acquire();
    r.c.arm_fire(
        r.tok,
        GeneratorSettings {
            signal: Signal::Pink,
            level: Dbfs(-20.0),
            band: None,
            outputs: vec![0],
        },
    );
}

#[test]
fn the_plan_library_keeps_checked_plans_on_disk() {
    let mut r = rig("walk-plans", manual_rig());
    let dir = r.dir.path().join("plans");
    assert!(dir.join("Hall.json").is_file());
    let mut bad = ac2_proto::samples::plan();
    bad.name = "Crossed".into();
    bad.outline = vec![[0.0, 0.0], [10.0, 10.0], [10.0, 0.0], [0.0, 10.0]];
    let e = r.c.call(Command::PlanSave { plan: bad }).unwrap_err();
    assert_eq!(e.code, ErrorCode::Invalid, "{e:?}");
    let mut named = ac2_proto::samples::plan();
    named.name = "../escape".into();
    let e = r.c.call(Command::PlanSave { plan: named }).unwrap_err();
    assert_eq!(e.code, ErrorCode::Invalid, "{e:?}");
    let mut case = ac2_proto::samples::plan();
    case.name = "hall".into();
    let e = r.c.call(Command::PlanSave { plan: case }).unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    assert_eq!(
        r.c.plans(Command::PlanList),
        vec![ac2_proto::samples::plan()]
    );
    let plan_dir = dir.clone();
    // The file is versioned; one of no version (or another) is left out of the library.
    let file: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("Hall.json")).unwrap()).unwrap();
    assert_eq!(file["version"], 1);
    let mut old = file.clone();
    old.as_object_mut().unwrap().remove("version");
    old["name"] = "Old".into();
    std::fs::write(dir.join("Old.json"), old.to_string()).unwrap();
    let reads = u32::try_from(file["version"].as_u64().unwrap()).unwrap();
    let mut next = file.clone();
    next["version"] = (reads + 1).into();
    next["name"] = "Next".into();
    std::fs::write(dir.join("Next.json"), next.to_string()).unwrap();
    let tmp = std::mem::replace(&mut r.dir, tempfile::tempdir().unwrap());
    r.shutdown();

    // A restarted daemon lists the library from its files.
    let mut cfg = config(manual_rig(), inproc("walk-plans-2"));
    cfg.plan_dir = Some(plan_dir.clone());
    let h = Daemon::start(cfg).unwrap();
    let (mut c, _sub) = connect(&h, &[]);
    let p = c.plans(Command::PlanList);
    assert_eq!(p, vec![ac2_proto::samples::plan()]);
    // The plan left out is shown as such and stays on disk as it was.
    let mut d = c.state().rig.damaged_files;
    d.sort_by(|a, b| a.path.cmp(&b.path));
    assert_eq!(d.len(), 2, "{d:?}");
    assert!(
        d.iter()
            .all(|d| d.kind == StateFile::Plan && d.set_aside_as.is_none())
    );
    // No version: damaged. A version, only not this build's: whole, of another version.
    assert!(d[0].path.ends_with("Next.json"), "{d:?}");
    assert_eq!(
        d[0].cause,
        SetAsideCause::OtherVersion {
            found: reads + 1,
            reads
        }
    );
    assert_eq!(d[0].reason, "left on disk, not in the plan library");
    assert!(d[1].path.ends_with("Old.json"), "{d:?}");
    assert_eq!(d[1].cause, SetAsideCause::Damaged);
    assert_eq!(
        d[1].reason,
        "plan file without a version; left on disk, not in the plan library"
    );
    assert!(plan_dir.join("Old.json").is_file());
    assert!(plan_dir.join("Next.json").is_file());
    c.ok(Command::PlanDelete {
        name: "Hall".into(),
    });
    assert!(!plan_dir.join("Hall.json").exists());
    let e = c
        .call(Command::PlanDelete {
            name: "Hall".into(),
        })
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::NotFound, "{e:?}");
    h.shutdown();
    drop(tmp);
}
