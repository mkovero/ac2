//! A stopped measurement's frames, kept or dropped by their configuration rev against the
//! mirror's.

use super::*;

/// Main L's tf and stage-1 bins frames, at configuration revs `tf` and `bins`.
fn main_l_frames(tf: u64, bins: u64) -> ConnEvent {
    let mut latest = ac2_client::Latest::default();
    for (mut f, rev) in [
        (ac2_proto::samples::tf_frame(), tf),
        (ac2_proto::samples::bins_frame(), bins),
    ] {
        f.stamp.config_rev = Rev(rev);
        let f = ac2_client::TopicFrame {
            topic: f.data.topic(),
            frame: Arc::new(f),
            received: Instant::now(),
            since_new: std::time::Duration::ZERO,
            age: Some(0.0),
            stale: false,
            broken: false,
        };
        latest.frames.insert(f.topic.to_string().into(), f);
    }
    let mut grids = std::collections::BTreeMap::new();
    let g = ac2_proto::samples::log_grid();
    grids.insert(g.id(), Arc::new(g));
    ConnEvent::Data(Arc::new(crate::conn::DataSnapshot {
        latest,
        grids,
        drained: Instant::now(),
    }))
}

/// The configuration revs of Main L's frames the app holds: (tf, bins).
fn held_revs(t: &T) -> (Option<u64>, Option<u64>) {
    let frames = t.st.rig.data.as_ref().map(|d| d.latest.frames.values());
    let rev = |kind: fn(&ac2_proto::topic::Topic) -> bool| {
        frames
            .clone()
            .into_iter()
            .flatten()
            .find(|f| kind(&f.topic))
            .map(|f| f.frame.stamp.config_rev.0)
    };
    (
        rev(|t| matches!(t, ac2_proto::topic::Topic::Data { .. })),
        rev(|t| matches!(t, ac2_proto::topic::Topic::Bins { .. })),
    )
}

/// Main L stopped at configuration rev `rev`.
fn stopped_at(rev: u64) -> ConnEvent {
    let mut s = daemon_state();
    let m = s
        .measurements
        .iter_mut()
        .find(|m| m.id == MeasId(1))
        .expect("Main L");
    m.running = false;
    m.config_rev = Rev(rev);
    mirror(s)
}

/// A stopped measurement's frames are judged one by one against its rev in the mirror:
/// whichever arrives first, the result re-sent at the new rev stays and only a frame of an
/// older one goes.
#[test]
fn a_stopped_measurements_frames_go_by_their_own_rev() {
    // The mirror first: frames of the old rev go, those re-sent at the new one stay.
    let mut t = T::new();
    t.conn(stopped_at(7));
    t.conn(main_l_frames(5, 7));
    assert_eq!(held_revs(&t), (None, Some(7)));
    t.conn(main_l_frames(7, 7));
    assert_eq!(held_revs(&t), (Some(7), Some(7)));

    // The frames first: the mirror does not yet call them outdated, and once it moves to
    // their rev they still are not.
    let mut t = T::new();
    t.conn(stopped_at(5));
    t.conn(main_l_frames(7, 7));
    assert_eq!(held_revs(&t), (Some(7), Some(7)));
    t.conn(stopped_at(7));
    assert_eq!(held_revs(&t), (Some(7), Some(7)));
    // Reset while stopped: a newer rev and no result re-sent.
    t.conn(stopped_at(9));
    assert_eq!(held_revs(&t), (None, None));
}

/// A stopped transfer whose delay moved: its frames carry the newer of the configuration's
/// and the delay's rev, so the kept result's frames go once the delay's rev passes them.
#[test]
fn a_stopped_transfers_frames_go_when_its_delay_moves() {
    let moved = |delay_rev: u64| {
        let mut s = with_delays(daemon_state());
        let m = s
            .measurements
            .iter_mut()
            .find(|m| m.id == MeasId(1))
            .expect("Main L");
        m.running = false;
        m.config_rev = Rev(7);
        let d = s
            .delays
            .iter_mut()
            .find(|d| d.meas == MeasId(1))
            .expect("delay");
        d.rev = Rev(delay_rev);
        mirror(s)
    };
    let mut t = T::new();
    t.conn(moved(7));
    t.conn(main_l_frames(7, 7));
    assert_eq!(held_revs(&t), (Some(7), Some(7)));
    t.conn(moved(9));
    assert_eq!(held_revs(&t), (None, None));
}

/// A stop the daemon has answered tags the kept result stopped while the mirror still says
/// the measurement runs: the frame's freshness reads the measurement as the pane does.
#[test]
fn an_answered_stop_tags_the_result_before_the_mirror_says_so() {
    let mut t = T::new();
    let m = t.st.meas(MeasId(1)).expect("Main L").clone();
    assert!(m.running);
    t.conn(main_l_frames(m.config_rev.0, m.config_rev.0));
    t.put_ir();
    let r = t.key("S");
    let what = calls(&r)
        .into_iter()
        .find_map(|(c, w)| {
            matches!(c, Command::MeasStop { meas } if *meas == MeasId(1)).then(|| w.to_owned())
        })
        .expect("meas.stop");
    let stopped = Measurement {
        running: false,
        rev: Rev(m.rev.0 + 1),
        ..m
    };
    t.conn(ConnEvent::MeasEdited {
        meas: MeasId(1),
        link: 0,
        what,
        result: Ok(Some(Box::new(stopped))),
    });
    let mirrored = t.st.daemon().expect("mirror").measurements.iter();
    assert!(mirrored.clone().any(|m| m.id == MeasId(1) && m.running));
    let tf =
        crate::scenes::frame(&t.st, MeasId(1), ac2_proto::topic::Stream::Tf).expect("Main L's tf");
    assert!(crate::scenes::freshness(&t.st, tf).is_stopped());
}

/// The tree says of a measurement's curve what the pane drawing it says, in its words: the
/// header, the live curve's row and a math trace's row each follow the frame's freshness.
#[test]
fn the_tree_says_the_state_the_pane_says() {
    use ac2_proto::frame::{FrameData, MathQuantity, MathState, OperandState, OperandStatus};
    use ac2_proto::model::{AudioStopped, Recovery, StopCause};
    use ac2_scene::meas_list::TreeKey;
    /// Main L's and the math trace's newest frames, `age` old; the math's second operand is
    /// `b`.
    fn frames(age: f64, b: OperandStatus) -> ConnEvent {
        let ConnEvent::Data(d) = main_l_frames(1, 1) else {
            unreachable!()
        };
        let mut d = (*d).clone();
        let mut f = ac2_proto::samples::tf_frame();
        let FrameData::Tf(x) = &mut f.data else {
            unreachable!()
        };
        x.meas = MeasId(6);
        let of = |id, status| OperandState {
            operand: Operand::Trace { trace: TraceId(id) },
            status,
        };
        x.meta.math = Some(Box::new(MathState {
            operands: vec![of(3, OperandStatus::Included), of(4, b)],
            quantity: MathQuantity::Operands,
            phase: PhaseBasis::SharedTimeBase,
            align: None,
            range: None,
        }));
        let tf = d.latest.frames.values().next().expect("a frame").clone();
        let math = ac2_client::TopicFrame {
            topic: f.data.topic(),
            frame: Arc::new(f),
            ..tf
        };
        let key = math.topic.to_string().into();
        d.latest.frames.insert(key, math);
        for f in d.latest.frames.values_mut() {
            f.age = Some(age);
            f.since_new = std::time::Duration::from_secs_f64(age);
            f.stale = age > 1.0;
        }
        ConnEvent::Data(Arc::new(d))
    }
    let said = |t: &T| {
        let rows = t.st.tree_rows();
        let of = |k: TreeKey| {
            let r = rows.iter().find(|r| r.key == k).expect("a row");
            format!("{} | {} | {}", r.name, r.details[0], r.describe)
        };
        [TreeKey::Meas, TreeKey::Live]
            .map(|k| of(k(MeasId(1))))
            .to_vec()
    };
    let math = |t: &T| {
        let rows = t.st.tree_rows();
        let r = rows.iter().find(|r| r.key == TreeKey::Math(MeasId(6)));
        r.expect("the math row")
            .details
            .last()
            .expect("text")
            .clone()
    };
    let delay = "delay 12.50 ms";
    let state = |s: &str| {
        [
            format!("TF  Main L | {s} · {delay} | transfer function: {s} · {delay}"),
            format!("Main L | {s} | curve · {s}"),
        ]
    };
    let pane = |t: &T| {
        let tf = crate::scenes::frame(&t.st, MeasId(1), ac2_proto::topic::Stream::Tf);
        crate::scenes::freshness(&t.st, tf.expect("Main L's tf")).tag()
    };

    let mut t = T::new();
    t.conn(mirror(tree_state()));
    let live = "Main L (live) | live | live curve · live";
    assert!(said(&t)[0].starts_with("TF  Main L | running · "));
    assert_eq!(said(&t)[1], live, "no frame received: it runs");
    t.conn(frames(0.1, OperandStatus::Included));
    assert!(said(&t)[0].starts_with("TF  Main L | running · "));
    assert_eq!(said(&t)[1], live);
    assert_eq!(math(&t), "math (live)");

    t.conn(frames(0.1, OperandStatus::Stopped));
    assert_eq!(math(&t), "math · no result · 1 of 2 operands");

    t.conn(frames(4.8, OperandStatus::Included));
    assert_eq!(pane(&t).as_deref(), Some("STALE 4.8 s"));
    assert_eq!(said(&t), state("STALE 4.8 s"));
    assert_eq!(math(&t), "math · STALE 4.8 s");

    let mut s = tree_state();
    s.stream.stopped = Some(AudioStopped {
        since: WallNs(0),
        cause: StopCause::NotDelivering { after_ms: 1000 },
        recovery: Recovery::Waiting {
            attempt: 2,
            next_at: WallNs(9),
            error: "no server".into(),
        },
    });
    t.conn(mirror(s.clone()));
    assert_eq!(pane(&t).as_deref(), Some("audio stopped"));
    assert_eq!(said(&t), state("audio stopped"));
    assert_eq!(math(&t), "math · audio stopped");
    // A curve no pane draws sends no frames: the stream says it for them.
    let mut u = T::new();
    u.conn(mirror(s));
    assert_eq!(said(&u), state("audio stopped"));

    let mut s = tree_state();
    for m in &mut s.measurements {
        m.running = false;
    }
    t.conn(mirror(s));
    assert_eq!(pane(&t).as_deref(), Some("stopped"));
    assert_eq!(said(&t), state("stopped"));
    assert_eq!(math(&t), "math · stopped");
}
