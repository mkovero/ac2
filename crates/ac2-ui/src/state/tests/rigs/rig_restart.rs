//! The app started again on rigs that kept running: every pane shows what it showed at quit,
//! the curves compared into it included. A link's first mirrors hold no state yet, as the
//! link sends them: what a daemon has not listed yet is not deleted.

use super::*;
use crate::prefs::{PanePrefs, UiPrefs};

const LEFT: PaneId = PaneId(110);
const RIGHT: PaneId = PaneId(111);

/// The mirror of a link that has heard keepalives and no snapshot yet.
fn no_state() -> ConnEvent {
    let ConnEvent::Mirror(v) = mirror(daemon_state()) else {
        unreachable!("a mirror");
    };
    let mut v = (*v).clone();
    v.state = None;
    ConnEvent::Mirror(Arc::new(v))
}

fn group(id: u32) -> Pick {
    Pick::here(EntryRef::Group { meas: MeasId(id) })
}

/// Three spectra, two of them of one name, and two imported traces of one name.
fn rig_state() -> State {
    let mut s = paired(with_spl());
    s.measurements.push(meas(23, "Spectrum 10", spectrum()));
    s.measurements.push(meas(25, "Spectrum 10", spectrum()));
    s.measurements.push(meas(26, "Spectrum 11", spectrum()));
    s.traces = vec![stored(4, None, 2), stored(5, None, 2)];
    s.traces[0].edit.name = "t5".into();
    s
}

/// A pane of `kind` led by `lead`, drawing `with` behind it.
fn view(kind: PaneKind, rig: PaneRig, lead: u32, with: &[Pick]) -> View {
    View {
        rig,
        meas: Some(MeasId(lead)),
        with: With::of(with),
        ..View::of(kind)
    }
}

/// The preferences file as left by an app showing `left` beside `right` at quit.
fn quit_showing(left: View, right: View) -> String {
    let mut t = two_rigs();
    t.fill = false;
    t.conn(mirror(rig_state()));
    to(&mut t, PUPU, mirror(rig_state()));
    let root = PaneNode::Split {
        axis: Axis::Row,
        ratio: 0.5,
        a: Box::new(PaneNode::Leaf(LEFT)),
        b: Box::new(PaneNode::Leaf(RIGHT)),
    };
    t.st.layout = Layout::of(root, [(LEFT, left), (RIGHT, right)].into(), LEFT);
    t.conn(mirror(rig_state()));
    t.st.prefs.to_toml()
}

/// The app started on `toml` with the remembered rigs: pupu, in the background, answers
/// before the rig shown, whose daemon lists `state`.
fn started(toml: &str, state: &State) -> T {
    let mut t = T::fresh();
    t.st.set_prefs(UiPrefs::from_toml(toml).expect("parse"));
    t.st.add_rig("pupu".into(), Some((PUPU, "pupu".into())), None);
    let hello = |rig_id, name: &str| ConnEvent::Connected {
        target: name.into(),
        server: "ac2d test".into(),
        client_id: ClientId("c1".into()),
        rig_id,
        name: name.into(),
    };
    to(&mut t, PUPU, hello(PUPU, "pupu"));
    to(&mut t, PUPU, no_state());
    to(&mut t, PUPU, mirror(rig_state()));
    t.conn(hello(RIG, "test rig"));
    t.conn(no_state());
    t.conn(mirror(state.clone()));
    t.conn(mirror(state.clone()));
    t
}

/// The panes `toml` keeps.
fn panes(toml: &str) -> Vec<PanePrefs> {
    let p = UiPrefs::from_toml(toml).expect("parse").layout.panes;
    p.expect("a layout").views
}

fn with(t: &T, p: PaneId) -> Vec<Pick> {
    t.st.layout.view(p).expect("pane").with.as_slice().to_vec()
}

/// A measurement and another rig's compared into a spectrum pane, and a measurement and a
/// stored trace into a transfer pane: all there after the restart, and the file unchanged.
#[test]
fn compared_curves_come_back_after_a_restart() {
    let other = Pick {
        rig: Some(PUPU),
        what: EntryRef::Group { meas: MeasId(23) },
    };
    let trace = Pick::here(EntryRef::Trace { trace: TraceId(5) });
    let left = view(PaneKind::Spectrum, PaneRig::Active, 26, &[group(23), other]);
    let right = view(PaneKind::Transfer, PaneRig::Active, 1, &[group(26), trace]);
    let toml = quit_showing(left, right);
    let t = started(&toml, &rig_state());
    assert_eq!(with(&t, LEFT), [group(23), other]);
    assert_eq!(with(&t, RIGHT), [group(26), trace]);
    assert_eq!(t.st.pane_meas(LEFT).map(|m| m.id), Some(MeasId(26)));
    assert_eq!(panes(&t.st.prefs.to_toml()), panes(&toml));
}

/// The same for a pane of the rig in the background.
#[test]
fn curves_of_another_rigs_pane_come_back_after_a_restart() {
    let left = view(PaneKind::Spectrum, PaneRig::Active, 26, &[]);
    let right = view(PaneKind::Spectrum, PaneRig::Rig(PUPU), 26, &[group(23)]);
    let toml = quit_showing(left, right);
    let t = started(&toml, &rig_state());
    assert_eq!(with(&t, RIGHT), [group(23)]);
    assert_eq!(panes(&t.st.prefs.to_toml()), panes(&toml));
}

/// Of two measurements of one name, the compared one is that of the stored id.
#[test]
fn a_compared_curve_keeps_its_id_among_equal_names() {
    let left = view(PaneKind::Spectrum, PaneRig::Active, 26, &[group(25)]);
    let right = view(PaneKind::Spectrum, PaneRig::Active, 26, &[]);
    let t = started(&quit_showing(left, right), &rig_state());
    assert_eq!(with(&t, LEFT), [group(25)]);
}

/// The daemon restarted too and numbers afresh: the curve is found by its name.
#[test]
fn a_compared_curve_is_found_by_name_under_a_new_id() {
    let left = view(PaneKind::Spectrum, PaneRig::Active, 26, &[group(23)]);
    let right = view(PaneKind::Spectrum, PaneRig::Active, 26, &[]);
    let mut s = rig_state();
    s.measurements.retain(|m| m.id.0 != 23 && m.id.0 != 25);
    s.measurements.push(meas(40, "Spectrum 10", spectrum()));
    let t = started(&quit_showing(left, right), &s);
    assert_eq!(with(&t, LEFT), [group(40)]);
}

/// A compared measurement deleted while the app was away leaves the pane.
#[test]
fn a_compared_curve_deleted_meanwhile_leaves_the_pane() {
    let left = view(PaneKind::Spectrum, PaneRig::Active, 26, &[group(23)]);
    let right = view(PaneKind::Spectrum, PaneRig::Active, 26, &[]);
    let mut s = rig_state();
    s.measurements.retain(|m| m.id.0 != 23 && m.id.0 != 25);
    let t = started(&quit_showing(left, right), &s);
    assert_eq!(with(&t, LEFT), []);
}
