//! What the spectrum pane says of curves a stale response went into.

use super::*;

/// The first spectrum frame of the wire samples as measurement `meas`'s, its math `ops`.
pub(super) fn spec_of(meas: u32, ops: Vec<ac2_proto::frame::OperandState>) -> ConnEvent {
    use ac2_proto::frame::{FrameData, MathQuantity, MathState};
    let grid = GridDef::Linear {
        fs: Hz(48_000.0),
        n: 480,
    };
    let mut f = ac2_proto::samples::frames()
        .into_iter()
        .find(|f| matches!(f.data, FrameData::Spec(_)))
        .expect("a sample spectrum");
    f.stamp.grid_id = Some(grid.id());
    let FrameData::Spec(s) = &mut f.data else {
        unreachable!()
    };
    s.meas = MeasId(meas);
    // No level at 0 Hz, under where the response starts.
    s.level = vec![-60.0; 241];
    s.level[0] = f32::NAN;
    s.meta.bands = None;
    s.meta.harmonics = None;
    s.meta.peaks = None;
    s.meta.math = Some(Box::new(MathState {
        operands: ops,
        quantity: MathQuantity::Operands,
        phase: PhaseBasis::NoPhase,
        align: None,
        range: None,
    }));
    let f = ac2_client::TopicFrame {
        topic: f.data.topic(),
        frame: Arc::new(f),
        received: Instant::now(),
        since_new: std::time::Duration::ZERO,
        age: Some(0.0),
        stale: false,
        broken: false,
    };
    let mut latest = ac2_client::Latest::default();
    latest.frames.insert(f.topic.to_string().into(), f);
    ConnEvent::Data(Arc::new(crate::conn::DataSnapshot {
        latest,
        grids: [(grid.id(), Arc::new(grid))].into(),
        drained: Instant::now(),
    }))
}

/// A live spectrum through a stored response whose lows are from before a pause: its row
/// says so in the words its capture's does, only while the response is in the result.
#[test]
fn a_level_through_a_stale_response_says_so_live() {
    use ac2_proto::frame::{OperandState, OperandStatus};
    use ac2_proto::model::{AgedRange, StaleCapture};
    let mut s = tree_state();
    let response = Operand::Trace { trace: TraceId(3) };
    let live = Operand::Meas { meas: MeasId(2) };
    let t = s.traces.iter_mut().find(|t| t.id == TraceId(3));
    t.expect("pre-EQ").stale = Some(Box::new(StaleCapture {
        columns: vec![AgedRange {
            lo_hz: Hz(7.8),
            hi_hz: Hz(350.0),
            age: Seconds(12.0),
        }],
        ir: None,
    }));
    s.measurements.push(meas(
        7,
        "Sub through pre-EQ",
        MeasKind::Math {
            config: MathConfig::of(
                TraceOwner::Meas { meas: MeasId(2) },
                MathDomain::Spectrum,
                MathExpr::Binary {
                    a: live,
                    op: MathOp::Multiply,
                    b: response,
                },
            ),
        },
    ));
    let mut t = T::new();
    t.conn(mirror(s));
    let mut row = |status| {
        t.conn(spec_of(
            7,
            vec![
                OperandState {
                    operand: live,
                    status: OperandStatus::Included,
                },
                OperandState {
                    operand: response,
                    status,
                },
            ],
        ));
        let pane = t.pane(PaneKind::Spectrum);
        let theme = ac2_scene::theme::Theme::by_name(t.st.theme);
        let size = ac2_scene::primitives::Viewport::new(1000.0, 450.0);
        let s = crate::scenes::spectrum(&t.st, pane, &theme, size, crate::view::now());
        let row = s.legend.iter().find(|e| e.name == "Sub through pre-EQ");
        row.expect("drawn").text.clone()
    };
    let said = row(OperandStatus::Included);
    assert!(
        said.contains(" · stale 12 s at capture below 350 Hz"),
        "{said}"
    );
    let without = row(OperandStatus::Settling);
    assert!(!without.contains("stale"), "{without}");
}

/// The last detail of the row `key`.
fn detail(t: &T, key: ac2_scene::meas_list::TreeKey) -> String {
    let rows = t.st.tree_rows();
    let r = rows.iter().find(|r| r.key == key).expect("a row");
    r.details.last().expect("text").clone()
}

/// A math trace's operands are stated by its frames alone: its result comes while the
/// measurement list shows its row, whatever the panes draw, at no pane's pace.
#[test]
fn a_listed_math_trace_is_received_undrawn() {
    use ac2_proto::topic::{Stream, Topic};
    let mut s = tree_state();
    s.measurements.push(meas(5, "SPL", spl_meter()));
    let mut t = T::new();
    t.conn(mirror(s));
    t.go(PaneKind::Spl);
    t.key("W");
    let tf = |m| Topic::Data {
        meas: MeasId(m),
        stream: Stream::Tf,
    };
    let wanted = t.st.wanted_topics();
    assert!(wanted.contains(&tf(6)), "{wanted:?}");
    assert!(!wanted.contains(&tf(1)), "{wanted:?}");
    assert_eq!(t.st.display_period(), crate::link_wants::SPL_ONLY_PERIOD);
    // Its pane alone on the whole screen: no row to say it on.
    t.st.fullscreen = true;
    assert!(t.st.stage_view());
    assert!(!t.st.wanted_topics().contains(&tf(6)));
    t.st.fullscreen = false;
    t.remirror(|s| {
        let m = s.measurements.iter_mut().find(|m| m.id == MeasId(6));
        m.expect("the math trace").running = false;
    });
    assert!(!t.st.wanted_topics().contains(&tf(6)));
}

/// No frame of a curve no pane draws is received: once the daemon's keepalives stop, its row
/// says how long nothing has been known of it, as a drawn curve's does.
#[test]
fn an_undrawn_curves_row_says_when_the_daemon_fell_silent() {
    use ac2_scene::meas_list::TreeKey;
    let mut t = T::new();
    t.conn(mirror(tree_state()));
    let silent = |t: &mut T, s: f64| {
        let ka = t.st.rig.mirror.as_ref().and_then(|m| m.last_ka);
        t.conn(ConnEvent::Data(Arc::new(crate::conn::DataSnapshot {
            latest: ac2_client::Latest::default(),
            grids: std::collections::BTreeMap::new(),
            drained: ka.expect("a keepalive") + std::time::Duration::from_secs_f64(s),
        })));
    };
    silent(&mut t, 1.0);
    assert_eq!(detail(&t, TreeKey::Live(MeasId(1))), "live");
    silent(&mut t, 3.2);
    assert_eq!(detail(&t, TreeKey::Live(MeasId(1))), "STALE 3.2 s");
    assert_eq!(detail(&t, TreeKey::Math(MeasId(6))), "math · STALE 3.2 s");
}
