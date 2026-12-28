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
    t.pink_on(-30.0, &[2, 3]);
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

/// A transfer referenced to an own output is made with the default signal and level on
/// that output; one referenced to an input with none of its own, as before.
#[test]
fn a_transfer_starts_on_its_reference_output() {
    let mut t = rig();
    open(&mut t, NewKind::Transfer);
    refer(&mut t, OUT_BASE + 1);
    assert_eq!(made(&mut t).stimulus, Some(pink(-30.0, &[1])));
    assert_eq!(t.st.rig.stimulus.outputs, vec![2, 3], "the defaults stay");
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
    let f = form(&mut t);
    let i = f.fields.iter().position(|x| x.id == FieldId::Smoothing);
    f.focus_field(i.expect("the row"));
    t.key("Right");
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

/// Four outputs, outs 2 and 3 open as sources, the bar on out 1; `looped`: out 1 returns on
/// in 1.
fn bench(looped: bool) -> T {
    let mut t = rig();
    t.remirror(|s| {
        let c = &mut s.stream.open.as_mut().expect("open").config;
        c.input_channels = vec![0, 1, OUT2, OUT3];
        c.loopback = looped.then_some(ac2_proto::model::LoopbackRoute {
            output: 0,
            input: 0,
        });
    });
    t.pink_on(-30.0, &[0]);
    t
}

const OUT2: u16 = OUT_BASE + 1;
const OUT3: u16 = OUT_BASE + 2;
const RUNS: [NewKind; 3] = [NewKind::Sweep, NewKind::LevelSteps, NewKind::Dynamics];

#[derive(Clone, Copy, Debug)]
enum Do {
    /// The reference picked in its list.
    Ref(u16),
    /// The reference stepped to with one ←/→.
    Step(&'static str, u16),
    /// An output picked in the list of the first or the second Output row.
    Out(u16),
    Out2(u16),
    /// Enter, refused by the daemon: the dialog is back.
    Refused,
    /// Enter, made; then the next dialog of the kind opened.
    Made,
}

/// `channel` picked in the list of field `id`, as a click picks it.
fn pick(t: &mut T, id: FieldId, channel: u16) {
    let at = form(t).fields.iter().position(|f| f.id == id);
    let at = at.unwrap_or_else(|| panic!("no {id:?}"));
    let keys = t.keys.clone();
    t.st.apply(Msg::Form(FormMsg::List(at)), &keys);
    let l = form(t).list.clone().expect("list");
    let row = l.rows.iter().position(|r| r.channel == Some(channel));
    t.st.apply(Msg::Form(FormMsg::ListPick(row.expect("listed"))), &keys);
}

/// The dialog's levels typed and a measured input that is not the reference.
fn complete(t: &mut T, kind: NewKind) {
    levels(t, kind);
    let f = form(t);
    let mic = u16::from(f.channel(FieldId::Reference) == Some(0));
    match kind {
        NewKind::Transfer => assert!(f.set_channel(FieldId::Measurement, mic)),
        _ => f.set_sweep_inputs(&[mic]),
    }
}

/// Enter sends a measurement playing on `want`; the daemon refuses it or makes it.
fn enter(t: &mut T, kind: NewKind, want: Option<&[u16]>, refuse: bool) {
    complete(t, kind);
    let r = t.key("Enter");
    let [Request::CreateMeas { config }] = r.as_slice() else {
        panic!("{kind:?}: {r:?}, {:?}", form(t).error);
    };
    assert_eq!(outputs(config).as_deref(), want, "{kind:?}: sent");
    if refuse {
        t.conn(ConnEvent::Reply {
            what: format!("new measurement {}", config.name),
            result: Err("invalid: no".into()),
        });
        assert_eq!(form(t).error.as_deref(), Some("no"));
    } else {
        t.created(config);
    }
}

fn act(t: &mut T, kind: NewKind, d: Do, before: Option<&[u16]>) {
    match d {
        Do::Ref(c) => pick(t, FieldId::Reference, c),
        Do::Step(key, c) => {
            let at = form(t)
                .fields
                .iter()
                .position(|f| f.id == FieldId::Reference);
            let keys = t.keys.clone();
            t.st.apply(Msg::Form(FormMsg::Focus(at.expect("reference"))), &keys);
            assert!(t.key(key).is_empty());
            assert_eq!(
                form(t).channel(FieldId::Reference),
                Some(c),
                "{kind:?} {d:?}"
            );
        }
        Do::Out(c) => pick(t, FieldId::Output, c),
        Do::Out2(c) => pick(t, FieldId::MoreOutput(2), c),
        Do::Refused => enter(t, kind, before, true),
        Do::Made => {
            enter(t, kind, before, false);
            open(t, kind);
        }
    }
}

/// What a new run's dialog plays on after each step, and what Enter then sends: the outputs
/// from before are back with an input as the reference, an own output is played on alone, and
/// outputs picked after it stay.
#[test]
fn a_new_runs_outputs_follow_its_reference_and_come_back() {
    use Do::*;
    let cases: &[&[(Do, &[u16])]] = &[
        // The default, by list and by keys, own output to own output and back.
        &[(Ref(0), &[0]), (Ref(OUT3), &[2]), (Ref(0), &[0])],
        &[(Ref(OUT3), &[2]), (Ref(OUT2), &[1]), (Ref(1), &[0])],
        &[
            (Ref(0), &[0]),
            (Step("Right", 1), &[0]),
            (Step("Right", OUT2), &[1]),
            (Step("Right", OUT3), &[2]),
            // The end of the list: nothing moves.
            (Step("Right", OUT3), &[2]),
            (Step("Left", OUT2), &[1]),
            (Step("Left", 1), &[0]),
            (Step("Left", 0), &[0]),
        ],
        // Picked by hand before.
        &[
            (Ref(1), &[0]),
            (Out(3), &[3]),
            (Out2(1), &[3, 1]),
            (Ref(OUT3), &[2]),
            (Ref(OUT2), &[1]),
            (Ref(1), &[3, 1]),
        ],
        // Picked by hand after: the operator's from then on.
        &[
            (Ref(OUT3), &[2]),
            (Out2(0), &[2, 0]),
            (Ref(OUT2), &[2, 0]),
            (Ref(1), &[2, 0]),
            // An own output chosen after them takes over again.
            (Step("Right", OUT2), &[1]),
            (Step("Left", 1), &[2, 0]),
        ],
        // The one shown picked by hand is a pick too.
        &[(Ref(OUT3), &[2]), (Out(2), &[2]), (Ref(1), &[2])],
        // Refused: the dialog back goes on as it was.
        &[
            (Ref(1), &[0]),
            (Out(3), &[3]),
            (Ref(OUT3), &[2]),
            (Refused, &[2]),
            (Ref(OUT2), &[1]),
            (Refused, &[1]),
            (Ref(1), &[3]),
            (Refused, &[3]),
        ],
        &[
            (Ref(OUT3), &[2]),
            (Out2(0), &[2, 0]),
            (Refused, &[2, 0]),
            (Ref(1), &[2, 0]),
        ],
        // Remembered: an own output's comes with it only, picked ones come back.
        &[(Ref(OUT3), &[2]), (Made, &[2]), (Ref(1), &[0])],
        &[
            (Ref(1), &[0]),
            (Out(3), &[3]),
            (Out2(1), &[3, 1]),
            (Made, &[3, 1]),
            (Ref(OUT3), &[2]),
            (Ref(1), &[3, 1]),
        ],
    ];
    for kind in RUNS {
        for looped in [false, true] {
            for case in cases {
                let mut t = bench(looped);
                open(&mut t, kind);
                let mut before = form(&mut t).sweep_outputs();
                assert_eq!(before, [0]);
                for (i, (d, want)) in case.iter().enumerate() {
                    act(&mut t, kind, *d, Some(&before));
                    before = form(&mut t).sweep_outputs();
                    assert_eq!(before, *want, "{kind:?}, {looped}: {:?}", &case[..=i]);
                }
                enter(&mut t, kind, Some(&before), false);
            }
        }
    }
}

/// A new transfer's stimulus follows its reference as sent, nothing of an own output passed
/// on the way left in it.
#[test]
fn a_new_transfers_output_is_the_reference_it_is_sent_with() {
    for looped in [false, true] {
        let mut t = bench(looped);
        open(&mut t, NewKind::Transfer);
        for (d, want) in [
            (Do::Ref(0), None),
            (Do::Ref(OUT3), Some([2])),
            (Do::Step("Left", OUT2), Some([1])),
            (Do::Step("Left", 1), None),
            (Do::Step("Right", OUT2), Some([1])),
            (Do::Ref(0), None),
        ] {
            act(&mut t, NewKind::Transfer, d, None);
            let want = want.as_ref().map(|w| w.as_slice());
            enter(&mut t, NewKind::Transfer, want, true);
        }
    }
}

/// The reference of a measurement that exists, edited by list and by keys, leaves its
/// outputs as they are.
#[test]
fn an_edited_reference_leaves_the_outputs() {
    for kind in RUNS {
        let mut t = bench(false);
        open(&mut t, kind);
        pick(&mut t, FieldId::Reference, 1);
        pick(&mut t, FieldId::Output, 3);
        complete(&mut t, kind);
        let made = made(&mut t);
        t.remirror(|s| s.measurements.push(meas(9, &made.name, made.kind.clone())));
        let r = t.st.apply(Msg::SelectMeas(MeasId(9)), &t.keys.clone());
        t.ack(&r);
        for (d, sent) in [
            (Do::Ref(OUT2), OUT2),
            (Do::Step("Right", OUT3), OUT3),
            (Do::Ref(1), 1),
        ] {
            let r =
                t.st.apply(Msg::Command(CommandId::EditMeas), &t.keys.clone());
            t.ack(&r);
            act(&mut t, kind, d, None);
            assert_eq!(form(&mut t).sweep_outputs(), [3], "{kind:?} {d:?}");
            assert_eq!(form(&mut t).channel(FieldId::Reference), Some(sent));
            let r = t.key("Enter");
            let sent_calls = calls(&r);
            let [(Command::MeasUpdate { config, .. }, _)] = sent_calls.as_slice() else {
                panic!("{kind:?} {d:?}: {r:?}, {:?}", form(&mut t).error);
            };
            assert_eq!(outputs(config), Some(vec![3]), "{kind:?} {d:?}");
            t.answer(&r);
        }
    }
}
