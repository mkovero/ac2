//! A pane mixing rigs (curves of the rig shown and of another rig in one pane) is stored
//! whole in the layout of the measurement whose own panes it is among, whichever rig leads
//! it: the other rig's references go as opaque ids, and the pane comes back with the row.

use super::super::meas_layout::layout_calls;
use super::*;
use ac2_proto::model::PaneLayout;
use ac2_proto::model::layout as wire;

fn entry(rig: wire::RigRef, meas: u32) -> wire::PaneEntry {
    wire::PaneEntry {
        rig,
        what: wire::EntryRef::Group { meas: MeasId(meas) },
    }
}

fn pupu_ref() -> wire::RigRef {
    wire::RigRef::Rig {
        id: PUPU,
        name: "pupu".into(),
    }
}

/// A transfer pane drawing `entries`, the first its lead.
fn transfer(entries: Vec<wire::PaneEntry>) -> PaneLayout {
    PaneLayout::Pane {
        pane: Box::new(wire::LayoutPane {
            kind: wire::PaneKind::Transfer,
            transfer_view: wire::TransferView::Magnitude,
            spectrum_view: wire::SpectrumView::Spectrum,
            spectrum_camera: wire::SpectrumCamera::DEFAULT,
            spl_view: wire::SplView::MeterLeq,
            sweep_view: wire::SweepView::Response,
            programme_view: wire::ProgrammeView::Meters,
            sweep_reference: true,
            sweep_peaks: false,
            dynamics: wire::DynamicsPane::default(),
            chrome: wire::PlotChrome::Full,
            min_max: false,
            display: Default::default(),
            content: wire::PaneContent::Curves { entries },
            levels: wire::LayoutLevels::default(),
            plates: wire::LayoutPlates::default(),
        }),
    }
}

/// Main L's own pane over `mixed`, a pane mixing the two rigs.
fn over(mixed: PaneLayout) -> PaneLayout {
    PaneLayout::Split {
        axis: wire::SplitAxis::Column,
        ratio: 0.5,
        a: Box::new(transfer(vec![entry(wire::RigRef::ThisRig, 1)])),
        b: Box::new(mixed),
    }
}

/// The contents of the panes of `l`, in order.
fn contents(l: &PaneLayout) -> Vec<wire::PaneContent> {
    l.panes().iter().map(|p| p.content.clone()).collect()
}

/// Main L (measurement 1) of the rig shown laid out as `l` by another client, its row
/// chosen, then a split (N) of the first pane stored: what is stored for it.
fn stored_after_split(t: &mut T, l: &PaneLayout) -> PaneLayout {
    t.remirror(|s| {
        for m in &mut s.measurements {
            if m.id == MeasId(1) {
                m.layout = Some(l.clone());
            }
        }
    });
    t.st.apply(Msg::SelectMeas(MeasId(1)), &t.keys);
    assert_eq!(t.st.layout.panes().len(), 2, "both panes up");
    let first = t.st.layout.root.reading_order()[0];
    t.st.layout.set_focus(first);
    let r = t.key("N");
    let calls = layout_calls(&r);
    assert_eq!(calls.len(), 1, "{r:?}");
    assert_eq!(calls[0].0, MeasId(1));
    calls[0].1.clone().expect("a layout")
}

/// The layout `stored` mirrored back, another row chosen and Main L's again: the contents
/// of the panes that row brings.
fn brought_back(t: &mut T, stored: &PaneLayout) -> Vec<wire::PaneContent> {
    t.conn(ConnEvent::Reply {
        what: "Main L: 3 own panes".into(),
        result: Ok(()),
    });
    t.remirror(|s| {
        for m in &mut s.measurements {
            if m.id == MeasId(1) {
                m.layout = Some(stored.clone());
            }
        }
    });
    t.st.apply(Msg::SelectMeas(MeasId(2)), &t.keys);
    t.st.apply(Msg::SelectMeas(MeasId(1)), &t.keys);
    contents(&t.st.pane_layout())
}

/// A pane led by pupu's Main L that also draws this rig's: stored with this rig's
/// measurement whole, and back with its row.
#[test]
fn a_pane_led_by_another_rig_with_this_rigs_curve_is_stored_whole() {
    let mut t = two_mirrored();
    let mixed = vec![entry(pupu_ref(), 1), entry(wire::RigRef::ThisRig, 1)];
    let stored = stored_after_split(&mut t, &over(transfer(mixed.clone())));
    let mixed = wire::PaneContent::Curves { entries: mixed };
    assert!(
        contents(&stored).contains(&mixed),
        "stored: {:?}",
        contents(&stored)
    );
    assert_eq!(contents(&stored).len(), 3);
    assert!(brought_back(&mut t, &stored).contains(&mixed));
}

/// A pane led by this rig's Main L that also draws pupu's: stored whole, and back with
/// its row.
#[test]
fn a_pane_led_by_this_rig_with_another_rigs_curve_is_stored_whole() {
    let mut t = two_mirrored();
    let mixed = vec![entry(wire::RigRef::ThisRig, 1), entry(pupu_ref(), 1)];
    let stored = stored_after_split(&mut t, &over(transfer(mixed.clone())));
    let mixed = wire::PaneContent::Curves { entries: mixed };
    assert!(
        contents(&stored).contains(&mixed),
        "stored: {:?}",
        contents(&stored)
    );
    assert_eq!(contents(&stored).len(), 3);
    assert!(brought_back(&mut t, &stored).contains(&mixed));
}

/// A pane all of pupu's on this rig's screen stays out of this rig's measurement's
/// layout: it is kept by the preferences alone.
#[test]
fn a_pane_all_of_another_rig_stays_out_of_the_layout() {
    let mut t = two_mirrored();
    let theirs = transfer(vec![entry(pupu_ref(), 1), entry(pupu_ref(), 2)]);
    let stored = stored_after_split(&mut t, &over(theirs));
    assert_eq!(
        contents(&stored).len(),
        2,
        "stored: {:?}",
        contents(&stored)
    );
    let prefs = t.st.layout_prefs().panes.expect("panes kept");
    assert!(
        prefs
            .views
            .iter()
            .any(|v| v.rig.as_ref().map(|r| r.0) == Some(PUPU)),
        "{prefs:?}"
    );
}
