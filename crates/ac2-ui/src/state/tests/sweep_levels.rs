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

/// Run 1 of −50 and −40 dBFS, ended by `reason` with the first stored.
fn incomplete(reason: SweepFailure) -> SweepRun {
    let mut run = sweep_run(SweepStatus::Failed {
        reason,
        msg: "stopped".into(),
        traces: vec![TraceId(7)],
        missing: vec![Dbfs(-40.0)],
    });
    run.levels = vec![Dbfs(-50.0), Dbfs(-40.0)];
    run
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
    s.sweep = Some(incomplete(SweepFailure::Stopped));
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
    // The toast passes; the pane's heading keeps saying which level there is no curve of,
    // in an app started later as well, until the run's curves are gone or another run is made.
    let pane = t.st.layout.focus;
    let heading = |t: &T| t.st.pane_heading(pane, Instant::now());
    let mut s = sweep_state();
    s.traces = vec![level_meta(7, -50.0)];
    let run = incomplete(SweepFailure::Stopped);
    let says = format!("{}: −40.0 dBFS not stored", run.name);
    s.sweep = Some(run);
    assert!(heading(&t).ends_with(&says), "{}", heading(&t));
    let mut later = T::new();
    later.conn(mirror(s.clone()));
    later.go(PaneKind::Distortion);
    let p = later.st.layout.focus;
    let said = later.st.pane_heading(p, Instant::now());
    assert!(said.ends_with(&says), "{said}");
    let mut deleted = s.clone();
    deleted.traces.clear();
    t.conn(mirror(deleted));
    assert!(!heading(&t).contains("not stored"), "{}", heading(&t));
    t.conn(mirror(s.clone()));
    s.sweep = Some(sweep_run(SweepStatus::Playing {
        level: 1,
        repeat: 1,
    }));
    t.conn(mirror(s));
    assert!(!heading(&t).contains("not stored"), "{}", heading(&t));
}

/// A run that failed part-way says why and which levels it has no curves of.
#[test]
fn a_run_that_failed_part_way_says_which_levels_are_missing() {
    let mut t = T::new();
    played(&mut t);
    let mut s = sweep_state();
    s.traces = vec![level_meta(7, -50.0)];
    s.sweep = Some(incomplete(SweepFailure::Dropout));
    t.conn(mirror(s));
    t.conn(ConnEvent::Stimulus(StimEvent::Stopped(None)));
    let heading = t.st.pane_heading(t.st.layout.focus, Instant::now());
    assert!(
        heading.contains("run failed: stopped") && heading.ends_with(": −40.0 dBFS not stored"),
        "{heading}"
    );
}
