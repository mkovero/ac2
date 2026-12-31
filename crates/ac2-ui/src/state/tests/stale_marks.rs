//! What the spectrum pane says of curves a stale response went into.

use super::*;

/// The first spectrum frame of the wire samples as measurement `meas`'s, its math `ops`.
fn spec_of(meas: u32, ops: Vec<ac2_proto::frame::OperandState>) -> ConnEvent {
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
