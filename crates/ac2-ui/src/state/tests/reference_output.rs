//! Reducer tests of a new measurement referenced to an own output: it starts on exactly that
//! output, the operator may change it, and no measurement that exists is touched.

use super::stim_live::{mirror_shown, stim};
use super::stim_meas::{keeps, pink, stored};
use super::*;
use crate::forms::{FieldId, Form};
use ac2_proto::model::{OUT_BASE, StimSpec};
use ac2_scene::new_meas::NewKind;

fn form(t: &mut T) -> &mut Form {
    match &mut t.st.overlay {
        Overlay::Form(f) => f,
        o => panic!("no dialog: {o:?}"),
    }
}

/// A stream of two inputs, four outputs and out 2 as a source; the bar on outs 3 and 4.
fn rig() -> T {
    let mut t = T::new();
    t.remirror(|s| {
        let c = &mut s.stream.open.as_mut().expect("open").config;
        c.input_channels = vec![0, 1, OUT_BASE + 1];
        c.output_channels = 4;
    });
    t.pink_at(-30.0);
    t.st.rig.stimulus.outputs = vec![2, 3];
    t
}

fn open(t: &mut T, kind: NewKind) {
    let i = NewKind::ALL.iter().position(|k| *k == kind).expect("kind");
    t.st.apply(Msg::Command(CommandId::NewMeasurement), &t.keys);
    t.st.apply(Msg::Choose(Some(i)), &t.keys);
}

/// The dialog's reference picked as its list picks it.
fn refer(t: &mut T, channel: u16) {
    let f = form(t);
    let at = f.fields.iter().position(|x| x.id == FieldId::Reference);
    f.set_channel_at(at.expect("reference"), Some(channel));
}

fn levels(t: &mut T, kind: NewKind) {
    let f = form(t);
    match kind {
        NewKind::Dynamics => {
            f.set_text(FieldId::Pilot, "-40");
            f.set_text(FieldId::Bursts, "-20");
        }
        NewKind::Transfer => {}
        _ => f.set_text(FieldId::Level, "-30, -20"),
    }
}

fn made(t: &mut T) -> MeasConfig {
    let r = t.key("Enter");
    match r.as_slice() {
        [Request::CreateMeas { config }] => {
            t.created(config);
            config.clone()
        }
        _ => panic!("{r:?}, {:?}", form(t).error),
    }
}

/// The outputs a run of `c` plays on; a transfer's, those stored with it.
fn outputs(c: &MeasConfig) -> Option<Vec<u16>> {
    match &c.kind {
        MeasKind::Sweep { config } => Some(config.outputs.clone()),
        MeasKind::Dynamics { config } => Some(config.outputs.clone()),
        MeasKind::LevelSteps { config } => Some(config.outputs.clone()),
        _ => c
            .stimulus
            .as_ref()
            .map(|s: &StimSpec| s.routes.iter().map(|r| r.output).collect()),
    }
}

/// A run's dialog follows the reference picked, and an output picked after it stands.
#[test]
fn a_run_dialogs_outputs_follow_the_reference_until_changed() {
    for kind in [NewKind::Sweep, NewKind::Dynamics, NewKind::LevelSteps] {
        let mut t = rig();
        open(&mut t, kind);
        form(&mut t).set_sweep_outputs(&[2, 3]);
        refer(&mut t, OUT_BASE + 1);
        levels(&mut t, kind);
        assert_eq!(outputs(&made(&mut t)), Some(vec![1]), "{kind:?}");

        // The next one opens on the last one's reference, and on its output.
        open(&mut t, kind);
        assert_eq!(form(&mut t).channel(FieldId::Reference), Some(OUT_BASE + 1));
        form(&mut t).set_sweep_outputs(&[1, 3]);
        levels(&mut t, kind);
        assert_eq!(outputs(&made(&mut t)), Some(vec![1, 3]), "{kind:?}");
        // Even so the one after starts on the reference's alone.
        open(&mut t, kind);
        levels(&mut t, kind);
        assert_eq!(outputs(&made(&mut t)), Some(vec![1]), "{kind:?}");

        // An input as the reference leaves the outputs picked.
        open(&mut t, kind);
        refer(&mut t, 0);
        form(&mut t).set_sweep_outputs(&[0, 2]);
        levels(&mut t, kind);
        assert_eq!(outputs(&made(&mut t)), Some(vec![0, 2]), "{kind:?}");
    }
}

/// A transfer referenced to an own output is made with the rig's own signal and level on
/// that output; one referenced to an input with none of its own, as before.
#[test]
fn a_transfer_starts_on_its_reference_output() {
    let mut t = rig();
    open(&mut t, NewKind::Transfer);
    refer(&mut t, OUT_BASE + 1);
    assert_eq!(made(&mut t).stimulus, Some(pink(-30.0, &[1])));
    assert_eq!(t.st.rig.stimulus.outputs, vec![2, 3], "the rig's own stay");
    open(&mut t, NewKind::Transfer);
    refer(&mut t, 0);
    assert_eq!(made(&mut t).stimulus, None);
}

/// The outputs of a transfer that exists are changed in the bar as before, also away from
/// its reference; editing its dialog sends the stimulus it has.
#[test]
fn a_transfer_that_exists_keeps_its_outputs() {
    let mut t = rig();
    t.remirror(|s| {
        let m = s.measurements.iter_mut().find(|m| m.id == MeasId(1));
        let MeasKind::Transfer { config } = &mut m.expect("transfer").config.kind else {
            panic!("not a transfer");
        };
        config.reference_input = OUT_BASE + 1;
    });
    let was = pink(-30.0, &[3]);
    let r = keeps(&mut t, 1, Some(was.clone()));
    assert!(stored(&r).is_empty(), "{r:?}");
    t.st.apply(Msg::SelectMeas(MeasId(1)), &t.keys.clone());
    t.st.apply(Msg::Command(CommandId::EditMeas), &t.keys.clone());
    form(&mut t);
    let r = t.key("Enter");
    assert_eq!(stored(&r), [(MeasId(1), Some(was))]);
}

/// A reference that is silent while the bar plays: another output than it records is named,
/// a cable only for an input.
#[test]
fn a_silent_reference_says_where_the_stimulus_plays() {
    use ac2_scene::stimulus::{Drive, no_reference_detail};
    let playing_on = |out: u16| {
        let mut t = rig();
        keeps(&mut t, 1, Some(pink(-30.0, &[out])));
        t.key("Space");
        stim(&mut t, StimEvent::Armed(armed_reply()));
        t.key("Enter");
        stim(&mut t, StimEvent::Fired(taken()));
        mirror_shown(&mut t, true);
        t
    };
    let t = playing_on(2);
    let said = |t: &T, r: u16| no_reference_detail(&t.st.drive(Some(r)));
    assert_eq!(
        said(&t, OUT_BASE + 1),
        "the stimulus plays on out 3, not out 2"
    );
    assert_eq!(t.st.drive(Some(1)), Drive::Playing, "only the patch knows");
    let t = playing_on(1);
    assert_eq!(
        said(&t, OUT_BASE + 1),
        "reference silent: no signal on out 2"
    );
}
