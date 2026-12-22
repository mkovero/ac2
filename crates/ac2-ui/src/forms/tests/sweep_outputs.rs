//! The outputs a sweep plays on, beside the stimulus outputs and the loopback.

use super::*;

pub(super) fn four_outs() -> Vec<(u16, String)> {
    (0..4).map(|c| (c, format!("Out {}", c + 1))).collect()
}

pub(super) fn wide(loopback: Option<LoopbackRoute>) -> OpenStream {
    let mut o = open((0..12).collect(), loopback);
    o.config.output_channels = 4;
    o
}

/// A new sweep plays on the first stimulus output of the I/O settings alone, Output 2 empty;
/// further outputs, the loopback's too, are rows the operator adds or drops.
#[test]
fn sweep_outputs_follow_the_stimulus_outputs() {
    let o = wide(Some(LoopbackRoute {
        output: 0,
        input: 0,
    }));
    let new = || {
        Form::sweep(
            Some(&o),
            0,
            &names(&o),
            &four_outs(),
            &[1],
            Some(Dbfs(-50.0)),
        )
    };
    // Without stimulus outputs: the first other than the loopback's.
    assert_eq!(new().sweep_outputs(), [1]);
    // Two stimulus outputs, neither the loopback's: the first alone.
    let f = new().play_on(&[2, 3]);
    assert_eq!(f.sweep_outputs(), [2]);
    let second = f.field(FieldId::MoreOutput(2)).expect("Output 2 is there");
    assert_eq!(second.display(), "none");
    // Enter does not play it on the reference's own output unasked: it says what is missing.
    let e = swept(&f, &o).expect_err("silent reference");
    assert!(e.contains("add Out 1 to the outputs"), "{e}");
    // The loopback's output among the stimulus outputs: the first all the same.
    assert_eq!(new().play_on(&[0, 3]).sweep_outputs(), [0]);
    let mut f = new().play_on(&[2, 3]);
    f.set_sweep_outputs(&[0, 2, 3]);
    assert_eq!(swept(&f, &o).expect("sweep").outputs, [0, 2, 3]);
    // One empty row after the last pick, while an output is left.
    let rows: Vec<String> = f
        .fields
        .iter()
        .filter(|x| matches!(x.id, FieldId::Output | FieldId::MoreOutput(_)))
        .map(|x| format!("{}: {}", x.label, x.display()))
        .collect();
    assert_eq!(
        rows,
        [
            "Output: Out 1",
            "Output 2: Out 3",
            "Output 3: Out 4",
            "Output 4: none"
        ]
    );
    // ← on a further row to `none` drops it; the rows close up.
    focus(&mut f, FieldId::MoreOutput(2));
    f.cycle(-1);
    f.cycle(-1);
    assert_eq!(f.sweep_outputs(), [0, 3]);
    // Stimulus outputs the session lacks change nothing.
    assert_eq!(new().play_on(&[9]).sweep_outputs(), [1]);
}

/// The loopback's output dropped while its input is the reference: refused, in words. With
/// another reference the outputs are the operator's business.
#[test]
fn sweep_without_the_loopback_output_is_refused() {
    let o = wide(Some(LoopbackRoute {
        output: 0,
        input: 0,
    }));
    let mut f = Form::sweep(
        Some(&o),
        0,
        &names(&o),
        &four_outs(),
        &[1],
        Some(Dbfs(-50.0)),
    );
    f.set_sweep_outputs(&[2]);
    let e = swept(&f, &o).expect_err("silent reference");
    assert_eq!(
        e,
        "the reference, In 1, records Out 1: add Out 1 to the outputs (the empty Output row), \
         or pick another reference"
    );
    assert!(f.set_channel(FieldId::Reference, 5));
    assert_eq!(swept(&f, &o).expect("sweep").outputs, [2]);
}

/// Editing a sweep shows every output it plays on, also one the session no longer has.
#[test]
fn sweep_edit_shows_its_outputs() {
    let o = wide(None);
    let mut f = Form::sweep(
        Some(&o),
        0,
        &names(&o),
        &four_outs(),
        &[1],
        Some(Dbfs(-50.0)),
    );
    assert!(f.set_channel(FieldId::Reference, 0));
    f.set_sweep_outputs(&[1, 3]);
    let config = swept(&f, &o).expect("sweep");
    let m = Measurement {
        id: MeasId(3),
        config: MeasConfig {
            scope: ac2_proto::model::MeasScope::Session,
            name: "S".into(),
            kind: MeasKind::Sweep { config },
            stimulus: None,
        },
        config_rev: ac2_proto::units::Rev(1),
        edit_rev: ac2_proto::units::Rev(1),
        rev: ac2_proto::units::Rev(1),
        running: false,
        grid_id: None,
        colour: None,
        layout: None,
        offset: ac2_proto::units::Db(0.0),
        polarity: ac2_proto::model::Polarity::Normal,
        coherence_mask: None,
        phase_reference: None,
        visible: true,
        eq: Vec::new(),
    };
    let e = Form::edit_sweep(&m, Some(&o), &names(&o), &outs()).expect("edit");
    assert_eq!(e.sweep_outputs(), [1, 3]);
    let i = e
        .fields
        .iter()
        .position(|x| x.id == FieldId::MoreOutput(2))
        .expect("row");
    assert_eq!(e.fields[i].display(), "Out 4 (not open)");
}

/// Every output of the stream is listed on every output row: one another row plays on is
/// there too, and picking it moves it, the other row taking this one's output.
#[test]
fn every_output_row_lists_every_output() {
    let mut o = open((0..12).collect(), None);
    o.config.output_channels = 6;
    let outs: Vec<(u16, String)> = (0..6).map(|c| (c, format!("Out {}", c + 1))).collect();
    let mut f = Form::sweep(Some(&o), 0, &names(&o), &outs, &[1], Some(Dbfs(-50.0)));
    f.set_sweep_outputs(&[4, 5]);
    let listed = |f: &Form, id: FieldId| -> Vec<Option<u16>> {
        let i = f.fields.iter().position(|x| x.id == id).expect("row");
        f.channel_options(i)
            .expect("a channel row")
            .into_iter()
            .map(|(c, _)| c)
            .collect()
    };
    let all: Vec<Option<u16>> = (0..6).map(Some).collect();
    assert_eq!(listed(&f, FieldId::Output), all);
    assert_eq!(listed(&f, FieldId::MoreOutput(2))[1..], all[..]);
    // Out 6 picked on the first row: the rows swap.
    let i = f
        .fields
        .iter()
        .position(|x| x.id == FieldId::Output)
        .expect("row");
    f.set_channel_at(i, Some(5));
    assert_eq!(f.sweep_outputs(), [5, 4]);
    // Picked on the empty row: it moves there, its old row closes up.
    let i = f
        .fields
        .iter()
        .position(|x| x.id == FieldId::MoreOutput(3))
        .expect("the empty row");
    f.set_channel_at(i, Some(5));
    assert_eq!(f.sweep_outputs(), [4, 5]);
}

/// Picks on the rows of any set add and drop rows after the dialog's constant ones, set by
/// set, so none of those shifts.
#[test]
fn a_pick_shifts_no_constant_row() {
    let o = wide(None);
    let ids = |f: &Form| f.fields.iter().map(|x| x.id).collect::<Vec<_>>();
    let dialogs = [
        Form::sweep(Some(&o), 0, &names(&o), &four_outs(), &[1], None),
        Form::dynamics(Some(&o), 0, &names(&o), &four_outs()),
        Form::level_steps(Some(&o), 0, &names(&o), &four_outs()),
    ];
    for mut f in dialogs {
        let more = |id: &FieldId| {
            matches!(
                id,
                FieldId::MoreMeasurement(_) | FieldId::MoreCrosstalk(_) | FieldId::MoreOutput(_)
            )
        };
        let at = ids(&f).iter().position(more).expect("an empty row");
        let constant = ids(&f)[..at].to_vec();
        assert!(constant.contains(&FieldId::Name));
        // One output and one mic more than at first, the outputs first: the sets keep their
        // order.
        f.set_sweep_outputs(&[1, 2]);
        f.set_sweep_inputs(&[1, 2]);
        assert_eq!(ids(&f)[..at], constant);
        // The second rows are there in any case.
        assert_eq!(
            ids(&f)[at..],
            [
                FieldId::MoreMeasurement(2),
                FieldId::MoreOutput(2),
                FieldId::MoreMeasurement(3),
                FieldId::MoreOutput(3),
            ]
        );
        f.set_sweep_outputs(&[1]);
        f.set_sweep_inputs(&[1]);
        assert_eq!(ids(&f)[..at], constant);
        assert_eq!(
            ids(&f)[at..],
            [FieldId::MoreMeasurement(2), FieldId::MoreOutput(2)]
        );
    }
}

/// A reference the audio I/O does not capture is named as the operator names it: an output
/// with the edit that captures it, another rig's by that rig.
#[test]
fn an_uncaptured_reference_is_named_with_its_fix() {
    use ac2_proto::model::{OUT_BASE, REMOTE_BASE, RemoteInput};
    let mut o = wide(None);
    o.config.remote_inputs = vec![RemoteInput {
        slot: 0,
        rig: ac2_proto::units::RigId(7),
        rig_name: "pupu".into(),
        channel: OUT_BASE + 4,
    }];
    let mut inputs = names(&o);
    inputs.push((OUT_BASE + 4, "out 5 (not captured)".into()));
    inputs.push((REMOTE_BASE, "pupu out 5 (not captured)".into()));
    let mut f = Form::sweep(Some(&o), 0, &inputs, &four_outs(), &[1], Some(Dbfs(-50.0)));
    assert!(f.set_channel(FieldId::Reference, OUT_BASE + 4));
    assert_eq!(
        swept(&f, &o).expect_err("out 5 is not captured"),
        "reference out 5 is not captured by the audio I/O: \
         `ac2 stream edit --add-out-source 5` adds it"
    );
    assert!(f.set_channel(FieldId::Reference, REMOTE_BASE));
    assert_eq!(
        swept(&f, &o).expect_err("pupu out 5 is not captured"),
        "reference pupu out 5 is not captured by the audio I/O"
    );
}
