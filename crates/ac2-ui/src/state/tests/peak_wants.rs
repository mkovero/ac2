//! Which peaks and phase turns the link asks for: those of the curve a pane in view marks
//! or unwraps, live over its topic, stored with the trace, and none of any other.

use super::meas_display::{spectra_of, transfer_frame};
use super::*;
use ac2_proto::model::PeakMode;
use ac2_proto::topic::Topic;
use ac2_proto::units::DaemonIncarnation;
use ac2_scene::view::PhaseView;

fn peaks(t: &T) -> Vec<u32> {
    let mut v: Vec<u32> =
        t.st.wanted_topics()
            .into_iter()
            .filter_map(|w| match w {
                Topic::Peaks { meas } => Some(meas.0),
                _ => None,
            })
            .collect();
    v.sort_unstable();
    v
}

/// Puts the peak mode of measurement `id` on tracking.
fn track(t: &mut T, id: u32) {
    t.remirror(|s| {
        let m = s.measurements.iter_mut().find(|m| m.id == MeasId(id));
        match m.map(|m| &mut m.config.kind) {
            Some(MeasKind::Transfer { config }) => config.peak = PeakMode::Track,
            Some(k) => k.display_mut().expect("a display").peak = PeakMode::Track,
            None => panic!("no measurement {id}"),
        }
    });
}

#[test]
fn a_live_curves_peaks_are_asked_for_while_a_pane_marks_them() {
    let mut t = T::new();
    transfer_frame(&mut t, 1, 0.0, 1.0);
    assert!(peaks(&t).is_empty(), "P is off");
    track(&mut t, 1);
    assert_eq!(peaks(&t), [1]);
    spectra_of(&mut t, &[(2, vec![-60.0; 5])], 1, DaemonIncarnation(1));
    track(&mut t, 2);
    assert_eq!(
        peaks(&t),
        [2],
        "the transfer's frame is gone, the spectrum's is here"
    );
    // Behind a maximised pane nothing marks them.
    t.go(PaneKind::Spl);
    t.key("W");
    assert!(t.st.layout.maximized);
    assert!(peaks(&t).is_empty());
}

#[test]
fn a_selected_captures_peaks_come_with_the_trace_under_the_panes_mask() {
    let mut t = T::new();
    let tf = captured(13, Some(1), 2);
    t.conn(with_traces(vec![tf.clone()]));
    t.conn(super::cursor_jump::bumpy(&tf));
    track(&mut t, 1);
    transfer_frame(&mut t, 1, 0.0, 1.0);
    assert_eq!(peaks(&t), [1]);
    assert!(t.st.wanted_trace_peaks().is_empty());
    t.st.rig.selected_trace = Some(TraceId(13));
    assert!(peaks(&t).is_empty(), "one curve is marked");
    let mask = t.st.rig.blank_below(MeasId(1));
    let want = [(TraceId(13), vec![mask])].into_iter().collect();
    assert_eq!(t.st.wanted_trace_peaks(), want);
    // Told to the link once.
    let told = |r: &[(RigId, Request)]| {
        r.iter()
            .filter(|r| matches!(r.1, Request::TracePeaks(_)))
            .count()
    };
    assert_eq!(told(&t.st.sync_link()), 1);
    assert_eq!(told(&t.st.sync_link()), 0);
    // Another mask is another set of columns.
    t.set_mask(MeasId(1), Some(0.7));
    let want = [(TraceId(13), vec![Some(0.7)])].into_iter().collect();
    assert_eq!(t.st.wanted_trace_peaks(), want);
}

#[test]
fn a_sweeps_response_is_asked_for_its_peaks_while_p_marks_them() {
    let mut t = T::new();
    super::sweep::sweep_once(&mut t);
    let (d, g) = sweep_data(7);
    t.conn(ConnEvent::Trace(d, g));
    t.go(PaneKind::Distortion);
    assert!(t.st.wanted_trace_peaks().is_empty());
    t.key("P");
    let want = [(TraceId(7), vec![None])].into_iter().collect();
    assert_eq!(t.st.wanted_trace_peaks(), want);
}

#[test]
fn phase_turns_are_asked_for_in_the_unwrapped_view_only() {
    let mut t = T::new();
    t.go(PaneKind::Transfer);
    let turns = |t: &T| {
        t.st.wanted_topics()
            .contains(&Topic::PhaseTurns { meas: MeasId(1) })
    };
    assert!(!turns(&t));
    t.key("Shift+P");
    assert!(matches!(t.st.modes().phase, PhaseView::Unwrapped { .. }));
    assert!(turns(&t));
    t.key("Shift+P");
    assert!(!turns(&t));
}

#[test]
fn a_transfers_median_coherence_is_asked_for_while_its_advice_reads_it() {
    let mut t = T::new();
    t.go(PaneKind::Transfer);
    let asked = |t: &T| {
        t.st.wanted_topics()
            .contains(&Topic::MedianCoherence { meas: MeasId(1) })
    };
    assert!(t.st.prefs.advice.on);
    assert!(asked(&t));
    t.st.prefs.advice.on = false;
    assert!(!asked(&t));
    t.st.prefs.advice.on = true;
    // Of a stopped one no advice is given.
    t.remirror(|s| {
        for m in &mut s.measurements {
            m.running = false;
        }
    });
    assert!(!asked(&t));
}
