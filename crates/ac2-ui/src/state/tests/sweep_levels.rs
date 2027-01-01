//! A sweep run of several levels: the newest level shown, the run's other levels drawn
//! under it; a run stopped part-way says it is incomplete.

use super::sweep::{sweep_armed, sweep_state};
use super::*;
use crate::conn::GenRef;

/// A level's trace of run 1 at `dbfs`.
fn level_meta(id: u32, dbfs: f64) -> TraceMeta {
    let mut m = sweep_meta(id);
    if let TraceSource::Sweep { level, .. } = &mut m.source {
        *level = Dbfs(dbfs);
    }
    m
}

fn played(t: &mut T) {
    sweep_armed(t);
    t.key("Enter");
    t.conn(ConnEvent::Stimulus(StimEvent::SweepStarted(Box::new(
        sweep_run(SweepStatus::Playing {
            level: 1,
            repeat: 1,
        }),
    ))));
}

#[test]
fn a_run_of_two_levels_shows_the_newest_over_the_other() {
    let mut t = T::new();
    played(&mut t);
    let mut s = sweep_state();
    s.traces = vec![level_meta(7, -50.0), level_meta(8, -40.0)];
    let mut run = sweep_run(SweepStatus::Done {
        traces: vec![TraceId(7), TraceId(8)],
    });
    run.levels = vec![Dbfs(-50.0), Dbfs(-40.0)];
    s.sweep = Some(run);
    t.conn(mirror(s));
    t.conn(ConnEvent::Stimulus(StimEvent::Stopped(None)));
    for id in [7, 8] {
        let (d, g) = sweep_data(id);
        t.conn(ConnEvent::Trace(d, g));
    }
    assert!(t.last_toast().contains("(2 levels)"), "{}", t.last_toast());
    let pane = t.st.layout.focus;
    assert_eq!(t.focus_kind(), PaneKind::Distortion);
    assert_eq!(
        t.st.pane_sweep(pane).map(|(d, _)| d.meta.id),
        Some(TraceId(8))
    );
    let under: Vec<TraceId> =
        t.st.compared_sweeps(pane)
            .iter()
            .map(|(d, _)| d.meta.id)
            .collect();
    assert_eq!(under, [TraceId(7)]);
}

#[test]
fn a_run_stopped_after_one_level_of_two_says_it_is_incomplete() {
    let mut t = T::new();
    played(&mut t);
    let mut s = sweep_state();
    s.traces = vec![level_meta(7, -50.0)];
    let mut run = sweep_run(SweepStatus::Failed {
        reason: SweepFailure::Stopped,
        msg: "stopped".into(),
        traces: vec![TraceId(7)],
        missing: vec![Dbfs(-40.0)],
    });
    run.levels = vec![Dbfs(-50.0), Dbfs(-40.0)];
    s.sweep = Some(run);
    let r = t.conn(mirror(s));
    assert!(
        matches!(r.as_slice(), [Request::StimStopGen(g)] if *g == GenRef::meas(MeasId(5))),
        "{r:?}"
    );
    t.conn(ConnEvent::Stimulus(StimEvent::Stopped(None)));
    assert!(
        t.last_toast()
            .contains("incomplete, 1 of 2 levels stored: stopped"),
        "{}",
        t.last_toast()
    );
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Idle);
}
