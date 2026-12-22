//! A measurement's own panes keep what the operator set on them: picks, level ranges and
//! display switches travel with the layout, through a reconnect and to a fresh app.

use super::meas_layout::*;
use super::*;
use ac2_proto::model::layout as wire;

/// A layout's level ranges come on screen with its panes as the operator's; a zoom sends
/// the pane's new range with the layout, the other panes still carrying none.
#[test]
fn a_layout_brings_its_level_ranges() {
    let mut l = three_transfer(2);
    let saved = wire::LevelRange { lo: -30.0, hi: 6.0 };
    l.panes_mut()[0].levels.transfer = Some(saved);
    let mut s = rig();
    s.measurements[1].layout = Some(l.clone());
    let mut t = T::fresh();
    t.connect(s);
    select(&mut t, 2);
    assert_eq!(t.st.pane_layout(), l);
    let first = t.st.layout.root.reading_order()[0];
    assert_eq!(
        t.st.level_range(first),
        Some(ac2_scene::axis::Range::new(-30.0, 6.0))
    );
    assert_eq!(t.st.operator_levels(first).transfer, Some(saved));
    t.st.apply(Msg::FocusPane(first), &t.keys);
    let r = t.key("Ctrl+I");
    let calls = layout_calls(&r);
    assert_eq!(calls.len(), 1, "{r:?}");
    let (to, sent) = calls.into_iter().next().expect("a call");
    assert_eq!(to, MeasId(2));
    let mut sent = sent.expect("a layout");
    let panes = sent.panes_mut();
    let zoomed = panes[0].levels.transfer.expect("the zoomed range");
    assert!(zoomed.hi - zoomed.lo < saved.hi - saved.lo, "{zoomed:?}");
    assert!(panes[1..].iter().all(|p| p.levels.is_empty()));
}

/// A layout's pick of a measurement the mirror does not list waits: its pane shows nothing
/// meanwhile (nothing stands in for it) and the layout keeps the pick.
#[test]
fn a_pick_of_a_measurement_not_listed_waits_with_nothing_in_for_it() {
    let mut l = three_spectrum(4);
    l.panes_mut()[1].content = wire::PaneContent::group(MeasId(9));
    let mut s = rig();
    let mut m = meas(4, "Spectrum 2", spectrum());
    m.layout = Some(l.clone());
    s.measurements.push(m);
    let mut t = T::fresh();
    t.connect(s);
    select(&mut t, 4);
    assert_eq!(shown(&t), [Some(MeasId(4)), None, Some(MeasId(4))]);
    assert_eq!(t.st.pane_layout(), l, "the pane's pick still");
}

/// A pick and a level zoom in `Spectrum 2`'s panes travel with its layout: after a lost
/// link and a reconnect the panes keep them, and a fresh app choosing the row gets them
/// from the daemon's copy.
#[test]
fn picks_and_level_ranges_survive_a_reconnect_and_reach_a_fresh_app() {
    let mut t = desk_on_spectrum_2();
    let middle = t.st.layout.root.reading_order()[1];
    let (s1, s2) = (MeasId(3), MeasId(4));
    let r = t.drop_meas(middle, s1);
    answer_layout_calls(&mut t, &r);
    let r = t.key("Ctrl+I");
    assert_eq!(layout_targets(&r), [s2], "{r:?}");
    answer_layout_calls(&mut t, &r);
    let zoomed = t.st.level_range(middle);
    let stored = t.st.pane_layout();
    assert_eq!(stored.panes()[1].content, wire::PaneContent::group(s1));
    assert!(
        stored.panes()[1].levels.spectrum_dbfs.is_some(),
        "{stored:?}"
    );
    let daemon = || {
        let mut s = rig();
        let mut m = meas(4, "Spectrum 2", spectrum());
        m.layout = Some(stored.clone());
        s.measurements.push(m);
        s
    };
    t.conn(mirror(daemon()));
    t.conn(ConnEvent::Failed {
        down: ac2_scene::chrome::RigDown::Unreachable,
        target: "local daemon".into(),
        error: "lost".into(),
        retry_in: std::time::Duration::from_secs(1),
    });
    t.connect(daemon());
    // The chosen row stays chosen, and the bar and the keys are its.
    assert_eq!(t.st.rig.selected, Some(s2));
    assert_eq!(t.st.bar_gen(), crate::conn::GenRef::meas(s2));
    assert_eq!(t.st.pane_layout(), stored, "after a reconnect");
    assert_eq!(shown(&t), [Some(s2), Some(s1), Some(s2)]);
    let mut u = T::fresh();
    u.connect(daemon());
    select(&mut u, 4);
    assert_eq!(u.st.pane_layout(), stored, "a fresh app");
    assert_eq!(shown(&u), [Some(s2), Some(s1), Some(s2)]);
    let middle = u.st.layout.root.reading_order()[1];
    assert_eq!(u.st.level_range(middle), zoomed);
}

/// The display switches of a pane (the reference harmonics, the sweep's peaks, min/max) are part of its
/// layout as its views are: an edit sends them, and a fresh app choosing the row (as after
/// a session load) shows them.
#[test]
fn display_switches_travel_with_the_layout() {
    let mut l = three_transfer(2);
    l.panes_mut()[1].sweep_reference = false;
    l.panes_mut()[1].sweep_peaks = true;
    l.panes_mut()[2].min_max = true;
    let mut s = rig();
    s.measurements[1].layout = Some(l.clone());
    let mut t = T::fresh();
    t.connect(s);
    select(&mut t, 2);
    assert_eq!(t.st.pane_layout(), l);
    let order = t.st.layout.root.reading_order();
    let modes = |t: &T, i: usize| t.st.layout.views[&order[i]].modes;
    assert!(!modes(&t, 1).sweep_reference);
    assert!(modes(&t, 1).sweep_peaks);
    assert!(!modes(&t, 2).sweep_peaks);
    assert!(modes(&t, 2).min_max);
    assert!(!modes(&t, 0).min_max);
    t.st.apply(Msg::FocusPane(order[0]), &t.keys);
    let r = t.key("M");
    let calls = layout_calls(&r);
    assert_eq!(calls.len(), 1, "{r:?}");
    let sent = calls[0].1.clone().expect("a layout");
    let on: Vec<bool> = sent.panes().iter().map(|p| p.min_max).collect();
    assert_eq!(on, [true, false, true]);
}

/// One rule for every mode of a pane: the screen `ui.toml` brings back stands until a
/// measurement's row brings its layout, and then the layout's modes are the panes' — the
/// reference harmonics and min/max as the transfer view and the chrome next to them.
#[test]
fn a_chosen_measurements_layout_wins_over_the_remembered_screen_for_every_mode() {
    let mut t = T::fresh();
    let toml = "[layout]\nfocus = 1\n\n[layout.tree]\npane = 1\n\n\
                [[layout.panes]]\nid = 1\nkind = \"transfer\"\ntransfer_view = \"coherence\"\n\
                chrome = \"no_grid\"\nsweep_reference = false\nsweep_peaks = true\n\
                min_max = true\n";
    let prefs = crate::prefs::UiPrefs::from_toml(toml).expect("ui.toml");
    t.st.set_prefs(prefs);
    let remembered = t.st.layout.views[&PaneId(1)].modes;
    assert_eq!(remembered.transfer, TransferView::Coherence);
    assert_eq!(remembered.chrome, PlotChrome::NoGrid);
    assert!(!remembered.sweep_reference);
    assert!(remembered.sweep_peaks);
    assert!(remembered.min_max);
    let mut l = three_transfer(2);
    l.panes_mut()[0].sweep_reference = true;
    l.panes_mut()[0].min_max = false;
    let mut s = rig();
    s.measurements[1].layout = Some(l.clone());
    t.connect(s);
    assert_eq!(
        t.st.layout.views[&PaneId(1)].modes,
        remembered,
        "the remembered screen until a row is chosen"
    );
    select(&mut t, 2);
    assert_eq!(t.st.pane_layout(), l);
    let first = t.st.layout.root.reading_order()[0];
    let modes = t.st.layout.views[&first].modes;
    assert_eq!(modes.transfer, TransferView::Magnitude);
    assert_eq!(modes.chrome, PlotChrome::Bare);
    assert!(modes.sweep_reference, "the layout's, as its views");
    assert!(!modes.sweep_peaks, "the layout's, as its views");
    assert!(!modes.min_max, "the layout's, as its views");
}
