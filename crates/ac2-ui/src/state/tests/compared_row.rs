//! A row whose curves a pane on screen draws already, as its lead or compared into it,
//! changes no pane.

use super::*;

/// Limiter L (2) and Limiter R (9), two spectra; each row chosen once, so each has its own
/// panes, then L's on screen with R ticked into its pane (C).
pub(super) fn l_with_r_compared() -> T {
    let mut s = daemon_state();
    s.measurements = vec![
        meas(2, "Limiter L", spectrum()),
        meas(9, "Limiter R", spectrum()),
    ];
    let mut t = T::new();
    t.conn(mirror(s));
    // Each step answered, as the daemon would, so the next edit goes at once.
    for m in [9, 2] {
        let r = t.st.apply(Msg::SelectMeas(MeasId(m)), &t.keys);
        t.ack(&r);
    }
    let p = t.pane(PaneKind::Spectrum);
    assert_eq!(t.st.layout.view(p).and_then(|v| v.meas), Some(MeasId(2)));
    t.st.layout.set_focus(p);
    for k in ["C", "Down", "Enter", "Escape"] {
        let r = t.key(k);
        t.ack(&r);
    }
    assert_eq!(t.st.compared_into(p), [EntryRef::Group { meas: MeasId(9) }]);
    t
}

#[test]
fn a_compared_curves_row_keeps_the_pane_it_is_compared_on() {
    let mut t = l_with_r_compared();
    let before = t.st.layout.clone();
    t.st.apply(Msg::SelectLive(MeasId(9)), &t.keys);
    assert_eq!(t.st.layout, before, "L's pane stays");
    assert_eq!(t.st.rig.selected, Some(MeasId(9)), "R is selected");
    assert!(t.st.live_row_selected());
    // R's header too.
    t.st.apply(Msg::SelectMeas(MeasId(9)), &t.keys);
    assert_eq!(t.st.layout, before);
    assert_eq!(t.st.rig.selected, Some(MeasId(9)));
    // The lead's own rows change nothing either.
    t.st.apply(Msg::SelectLive(MeasId(2)), &t.keys);
    assert_eq!(t.st.layout, before);
}

/// R no longer compared: its row brings its own panes, as before.
#[test]
fn a_row_no_pane_draws_brings_its_panes() {
    let mut t = l_with_r_compared();
    let p = t.pane(PaneKind::Spectrum);
    t.st.layout.view_mut(p).expect("pane").with = With::default();
    t.st.apply(Msg::SelectLive(MeasId(9)), &t.keys);
    let p = t.pane(PaneKind::Spectrum);
    assert_eq!(t.st.layout.view(p).and_then(|v| v.meas), Some(MeasId(9)));
}

/// The bar and S are the row's marked in the list, though the pane its curves are on is
/// led by another measurement: compared behind the lead, or its own layout's pane led by
/// the one compared.
#[test]
fn the_bar_and_s_are_the_marked_rows() {
    let acted = |t: &mut T, id: u32| {
        assert_eq!(t.st.rig.selected, Some(MeasId(id)));
        let bound = t.st.rig.stimulus.bound.as_ref().map(|b| b.meas);
        assert_eq!(bound, Some(MeasId(id)), "the bar");
        let r = t.key("S");
        assert!(
            r.iter().any(|q| matches!(
                q,
                Request::Call {
                    cmd: Command::MeasStart { meas } | Command::MeasStop { meas },
                    ..
                } if *meas == MeasId(id)
            )),
            "S on {id}: {r:?}"
        );
        t.ack(&r);
    };
    let mut t = l_with_r_compared();
    acted(&mut t, 2);
    t.st.apply(Msg::SelectMeas(MeasId(9)), &t.keys);
    acted(&mut t, 9);
    // R leads L's pane, L compared behind it.
    let p = t.pane(PaneKind::Spectrum);
    let v = t.st.layout.view_mut(p).expect("pane");
    v.meas = Some(MeasId(9));
    v.with = With::default();
    v.with.push(Pick {
        rig: None,
        what: EntryRef::Group { meas: MeasId(2) },
    });
    t.st.apply(Msg::SelectMeas(MeasId(2)), &t.keys);
    assert_eq!(t.st.pane_meas(p).map(|m| m.id), Some(MeasId(9)));
    acted(&mut t, 2);
    t.st.apply(Msg::SelectMeas(MeasId(9)), &t.keys);
    acted(&mut t, 9);
}
