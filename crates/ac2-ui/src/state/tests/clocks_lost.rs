//! A stored run whose clocks between the rigs did not hold says so wherever its trace is
//! shown, and so does what is made of it: the toast said it once.

use super::*;
use ac2_scene::dynamics::DynamicsView;
use ac2_scene::primitives::{Scene, Viewport};
use ac2_scene::theme::Theme;
use ac2_scene::view::{IrMode, SweepMode};

const SIZE: Viewport = Viewport::new(1400.0, 700.0);
const SAYS: &str = "clocks with rig-b did not hold";

fn lost() -> Vec<String> {
    vec!["rig-b".into()]
}

fn now() -> crate::scenes::Now {
    crate::scenes::Now {
        instant: Instant::now(),
        wall: WallNs(0),
    }
}

fn says(s: &Scene) -> bool {
    let mut labels = s.layers.iter().flat_map(|l| &l.labels);
    labels.any(|l| l.text.contains(SAYS))
}

/// The rows of the tree that say it, by name.
fn rows(t: &T) -> Vec<String> {
    let rows = t.st.tree_rows().into_iter();
    rows.filter(|r| r.details.iter().any(|d| d.contains(SAYS)))
        .map(|r| r.name)
        .collect()
}

/// Every mode of the sweep pane; the mark may come after the trace's data.
#[test]
fn a_sweeps_views_say_its_clocks_did_not_hold() {
    let mut t = T::new();
    t.conn(with_sweeps(vec![sweep_meta(7)]));
    let (mut d, g) = sweep_data(7);
    Arc::make_mut(&mut d).ir_peak = Some(ac2_proto::model::IrPeak {
        amplitude: Some(1.0),
        etc: Some(ac2_proto::units::Db(0.0)),
    });
    t.conn(ConnEvent::Trace(d, g));
    t.go(PaneKind::Distortion);
    let p = t.st.layout.focus;
    let modes = [
        SweepMode::Response,
        SweepMode::Ir(IrMode::Linear),
        SweepMode::Room,
    ];
    let said = |t: &mut T| -> Vec<bool> {
        let mut said = Vec::new();
        for m in modes {
            t.st.layout.view_mut(p).expect("pane").modes.sweep = m;
            let s = crate::scenes::sweep(&t.st, p, &Theme::dark(), SIZE, now());
            said.push(says(&s.scene()));
        }
        said
    };
    assert_eq!(said(&mut t), [false; 3]);
    assert_eq!(rows(&t), Vec::<String>::new());
    let marked = TraceMeta {
        clocks_lost: lost(),
        ..sweep_meta(7)
    };
    let name = marked.edit.name.clone();
    t.conn(with_sweeps(vec![marked]));
    assert_eq!(said(&mut t), [true; 3]);
    assert_eq!(rows(&t), [name]);
}

#[test]
fn a_dynamics_runs_views_say_its_clocks_did_not_hold() {
    let (mut t, p) = dynamics::pane_with_run();
    for marked in [false, true] {
        let mut s = dynamics::with_runs(&[(14, 1)]);
        if marked {
            s.traces[0].clocks_lost = lost();
        }
        t.conn(mirror(s));
        for v in [
            DynamicsView::Steps,
            DynamicsView::Table,
            DynamicsView::Envelopes,
            DynamicsView::Release,
        ] {
            t.st.layout.view_mut(p).expect("pane").modes.dynamics.view = v;
            let s = crate::scenes::dynamics(&t.st, p, &t.keys, &Theme::dark(), SIZE, now());
            assert_eq!(s.caption.contains(SAYS), marked, "{v:?}: {}", s.caption);
            let all = s.legend.iter().all(|e| e.name.contains(SAYS) == marked);
            assert!(all, "{v:?}: {:?}", s.legend);
        }
    }
}

#[test]
fn a_level_steps_runs_views_say_its_clocks_did_not_hold() {
    let mut t = T::new();
    let (d, g) = level_steps::run_data(14, 1);
    t.conn(mirror(level_steps::with_runs(&[(14, 1)])));
    t.conn(ConnEvent::Trace(d, g));
    let p = level_steps::pane(&mut t);
    for marked in [false, true] {
        let mut s = level_steps::with_runs(&[(14, 1)]);
        if marked {
            s.traces[0].clocks_lost = lost();
        }
        t.conn(mirror(s));
        for look in ["curves", "table"] {
            let s = crate::scenes::sweep(&t.st, p, &Theme::dark(), SIZE, now());
            assert_eq!(says(&s.scene()), marked, "{look}");
            t.key("G");
        }
    }
}

/// A marked trace drawn on the transfer pane, alone and in a live math trace, its impulse
/// response, and the pane's title while it is selected.
#[test]
fn the_transfer_views_say_it_of_a_trace_and_of_what_is_made_of_it() {
    let (meta, data) = ir_nav_tests::stored_tf(3, "pre-EQ", Some(ir_nav_tests::impulse()));
    let mut t = T::new();
    let grid = Arc::new(GridDef::Log {
        ppo: 48,
        k_min: -240,
        k_max: 239,
    });
    for marked in [false, true] {
        let mut s = tree_state();
        s.traces[0] = meta.clone();
        if marked {
            s.traces[0].clocks_lost = lost();
        }
        t.conn(mirror(s));
        t.conn(ConnEvent::Trace(data.clone(), grid.clone()));
        t.st.rig.selected_trace = Some(TraceId(3));
        let p = t.pane(PaneKind::Transfer);
        let s = crate::scenes::transfer(&t.st, p, &Theme::dark(), SIZE, now());
        let row = s.legend.iter().find(|e| e.name == "pre-EQ").expect("drawn");
        assert_eq!(row.text.contains(SAYS), marked, "{}", row.text);
        let title = t.st.pane_caption_variants(p).join("|");
        assert_eq!(title.contains(SAYS), marked, "{title}");
        let s = crate::scenes::ir(&t.st, p, &t.keys, &Theme::dark(), SIZE, now());
        assert_eq!(says(&s.scene), marked);
    }
}

/// A level through a marked response: said while the response is in the result.
#[test]
fn a_level_through_a_marked_response_says_so() {
    use ac2_proto::frame::{OperandState, OperandStatus};
    let (live, response) = (
        Operand::Meas { meas: MeasId(2) },
        Operand::Trace { trace: TraceId(3) },
    );
    let mut s = tree_state();
    s.traces[0].clocks_lost = lost();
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
    for (status, said) in [
        (OperandStatus::Included, true),
        (OperandStatus::Settling, false),
    ] {
        let of = |operand, status| OperandState { operand, status };
        let ops = vec![of(live, OperandStatus::Included), of(response, status)];
        t.conn(stale_marks::spec_of(7, ops));
        let p = t.pane(PaneKind::Spectrum);
        let s = crate::scenes::spectrum(&t.st, p, &Theme::dark(), SIZE, now());
        let row = s.legend.iter().find(|e| e.name == "Sub through pre-EQ");
        let text = &row.expect("drawn").text;
        assert_eq!(text.contains(SAYS), said, "{text}");
    }
}
