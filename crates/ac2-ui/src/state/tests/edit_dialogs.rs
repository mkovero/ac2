//! What the edit dialogs change beside a measurement's own settings: its colour, and where
//! a stored or math trace is listed.

use super::*;
use crate::forms::FieldId;
use ac2_proto::model::ColourFamily;

fn t() -> T {
    let mut t = T::new();
    t.conn(mirror(tree_state()));
    t
}

/// The open dialog's row `id` one option on.
fn step(t: &mut T, id: FieldId) -> Option<String> {
    let Overlay::Form(f) = &mut t.st.overlay else {
        panic!("a dialog");
    };
    let i = f.fields.iter().position(|x| x.id == id).expect("the row");
    f.focus_field(i);
    t.key("Right");
    form(t).field(id).map(|f| f.display())
}

fn colours(r: &[Request]) -> Vec<(MeasId, Option<ColourFamily>)> {
    calls(r)
        .into_iter()
        .filter_map(|(c, _)| match c {
            Command::MeasColour { meas, colour } => Some((*meas, *colour)),
            _ => None,
        })
        .collect()
}

/// The colour row offers what Shift+C steps to, and only a changed one is sent, without
/// the settings beside it: sent again they would start the average over.
#[test]
fn the_dialog_sets_the_measurements_colour() {
    for id in [MeasId(1), MeasId(2)] {
        let mut t = t();
        t.st.apply(Msg::SelectMeas(id), &t.keys);
        let next = ac2_scene::families::step_colour(&t.st.measurements(), id, true);
        t.st.apply(Msg::Command(CommandId::EditMeas), &t.keys);
        let r = t.key("Enter");
        assert!(calls(&r).is_empty(), "unchanged: {r:?}");

        t.st.apply(Msg::Command(CommandId::EditMeas), &t.keys);
        let shown = step(&mut t, FieldId::Colour);
        assert_eq!(shown, next.map(ac2_scene::format::colour_family));
        let r = t.key("Enter");
        assert_eq!(t.st.overlay, Overlay::None);
        assert_eq!(colours(&r), [(id, next)]);
        assert_eq!(calls(&r).len(), 1, "its settings are not sent again: {r:?}");

        // Changed with another row, both go.
        let mut t = self::t();
        t.st.apply(Msg::SelectMeas(id), &t.keys);
        t.st.apply(Msg::Command(CommandId::EditMeas), &t.keys);
        step(&mut t, FieldId::Colour);
        step(&mut t, FieldId::Smoothing);
        let r = t.key("Enter");
        assert!(
            calls(&r)
                .iter()
                .any(|(c, _)| matches!(c, Command::MeasUpdate { .. }))
        );
        assert_eq!(colours(&r), [(id, next)], "{r:?}");
    }
}

/// A math trace has its measurement's colours: its dialog has no colour row, and says where
/// it is listed instead, kept while other rows change.
#[test]
fn the_math_dialog_moves_the_trace() {
    let mut t = t();
    t.st.apply(Msg::SelectMath(MeasId(6)), &t.keys);
    let owner = |c: &MeasConfig| match &c.kind {
        MeasKind::Math { config } => config.owner,
        other => panic!("{other:?}"),
    };
    let was = owner(&t.st.meas(MeasId(6)).expect("the math trace").config);
    t.st.apply(Msg::Command(CommandId::EditMeas), &t.keys);
    assert!(form(&t).field(FieldId::Colour).is_none());
    assert_eq!(form(&t).listed_under(), Some(was));
    step(&mut t, FieldId::ListedUnder);
    let to = form(&t).listed_under().expect("the row");
    assert_ne!(to, was);
    step(&mut t, FieldId::Smoothing);
    assert_eq!(form(&t).listed_under(), Some(to), "kept");
    let r = t.key("Enter");
    let [
        Request::Call {
            cmd: Command::MeasUpdate { meas, config, .. },
            ..
        },
    ] = r.as_slice()
    else {
        panic!("{r:?}");
    };
    assert_eq!((*meas, owner(config)), (MeasId(6), to));
}

/// A stored trace's dialog moves it with the name, in one edit; Enter with nothing changed
/// sends nothing.
#[test]
fn the_trace_dialog_moves_the_trace() {
    let mut t = t();
    t.st.apply(Msg::SelectTrace(TraceId(3)), &t.keys);
    let was = t.st.trace_meta(TraceId(3)).expect("the trace").edit;
    t.key("F2");
    assert!(t.key("Enter").is_empty());
    assert_eq!(t.st.overlay, Overlay::None);
    t.key("F2");
    step(&mut t, FieldId::ListedUnder);
    let to = form(&t).listed_under().expect("the row");
    let r = t.key("Enter");
    let (id, edit, what) = trace_update(&r);
    assert_eq!(id, TraceId(3));
    let moved = TraceEdit {
        owner: to,
        ..was.clone()
    };
    assert_eq!(edit, moved);
    assert_ne!(to, was.owner);
    assert!(what.starts_with("pre-EQ moved to "), "{what}");
}
