//! A sweep's crosstalk inputs: inputs the operator states no output drives, picked row by
//! row after the measurement rows.

use super::*;

fn inputs() -> Vec<(u16, String)> {
    vec![
        (0, "Loop".into()),
        (1, "MM1 left".into()),
        (2, "MM1 right".into()),
        (3, "Spare".into()),
    ]
}

fn crosstalk_rows(f: &Form) -> Vec<(String, String)> {
    f.fields
        .iter()
        .filter(|x| matches!(x.id, FieldId::Crosstalk | FieldId::MoreCrosstalk(_)))
        .map(|x| (x.label.clone(), x.display()))
        .collect()
}

/// A new sweep has one empty crosstalk row, right after the measurement row; a pick adds
/// the next empty row, a further row never offers the reference, a measurement input or
/// another row's input, and ← to none drops the row again.
#[test]
fn crosstalk_rows_are_added_and_dropped_row_by_row() {
    let o = open(
        vec![0, 1, 2, 3],
        Some(LoopbackRoute {
            output: 1,
            input: 0,
        }),
    );
    let mut f = Form::sweep(Some(&o), 0, &inputs(), &outs(), &[1], Some(Dbfs(-50.0)));
    // The loopback's output too, or the reference records nothing.
    f.set_sweep_outputs(&[0, 1]);
    let labels: Vec<&str> = f.fields.iter().map(|x| x.label.as_str()).collect();
    let at = labels.iter().position(|l| *l == "Crosstalk").expect("row");
    assert_eq!(labels[at - 1], "Measurement");
    assert_eq!(labels[at + 1], "Output");
    assert_eq!(crosstalk_rows(&f), [("Crosstalk".into(), "none".into())]);
    assert_eq!(
        f.field(FieldId::Crosstalk).map(|x| x.hint.as_str()),
        Some("an undriven input, read re the measurement")
    );
    assert!(swept(&f, &o).expect("none").crosstalk_inputs.is_empty());

    // → on the empty row: the first input that is neither the reference nor the mic.
    focus(&mut f, FieldId::Crosstalk);
    f.cycle(1);
    assert_eq!(
        crosstalk_rows(&f),
        [
            ("Crosstalk".into(), "MM1 right".into()),
            ("Crosstalk 2".into(), "none".into())
        ]
    );
    focus(&mut f, FieldId::MoreCrosstalk(2));
    f.cycle(1);
    assert_eq!(f.channel(FieldId::MoreCrosstalk(2)), Some(3));
    // Nothing is left to add: no further empty row.
    assert_eq!(crosstalk_rows(&f).len(), 2);
    for _ in 0..3 {
        f.cycle(1);
        assert_eq!(f.channel(FieldId::MoreCrosstalk(2)), Some(3));
    }
    assert_eq!(swept(&f, &o).expect("two").crosstalk_inputs, [2, 3]);
    // The list offers none and the inputs no other role or row names.
    let i = f
        .fields
        .iter()
        .position(|x| x.id == FieldId::MoreCrosstalk(2))
        .expect("row");
    let offered: Vec<Option<u16>> = f
        .channel_options(i)
        .expect("a channel row")
        .into_iter()
        .map(|(c, _)| c)
        .collect();
    assert_eq!(offered, [None, Some(3)]);

    // ← to none on the first row drops it; the second moves up.
    focus(&mut f, FieldId::Crosstalk);
    f.cycle(-1);
    assert_eq!(
        crosstalk_rows(&f),
        [
            ("Crosstalk".into(), "Spare".into()),
            ("Crosstalk 2".into(), "none".into())
        ]
    );
    assert_eq!(swept(&f, &o).expect("one").crosstalk_inputs, [3]);

    // Editing the sweep shows its crosstalk input on the row.
    let m = Measurement {
        config: MeasConfig {
            scope: ac2_proto::model::MeasScope::Session,
            name: "Sweep 1".into(),
            kind: MeasKind::Sweep {
                config: swept(&f, &o).expect("plan"),
            },
            stimulus: None,
        },
        id: MeasId(4),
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
    let e = Form::edit_sweep(&m, Some(&o), &inputs(), &outs()).expect("edit");
    assert_eq!(e.sweep_crosstalk(), [3]);
}

/// The crosstalk is read re one measurement input, and a crosstalk input is neither the
/// reference nor a mic: each is refused at Enter in words.
#[test]
fn crosstalk_inputs_in_another_role_are_refused_in_words() {
    let o = open(
        vec![0, 1, 2, 3],
        Some(LoopbackRoute {
            output: 1,
            input: 0,
        }),
    );
    let mut f = Form::sweep(Some(&o), 0, &inputs(), &outs(), &[1], Some(Dbfs(-50.0)));
    focus(&mut f, FieldId::Crosstalk);
    f.cycle(1);
    assert_eq!(f.sweep_crosstalk(), [2]);
    // A second mic: crosstalk needs one.
    focus(&mut f, FieldId::MoreMeasurement(2));
    f.cycle(1);
    f.cycle(1);
    assert_eq!(f.sweep_inputs(), [1, 3]);
    let e = swept(&f, &o).expect_err("two mics");
    assert_eq!(
        e,
        "crosstalk is read re one measurement input: 2 are picked, keep one"
    );
    // The crosstalk input made a mic.
    f.set_sweep_inputs(&[2]);
    let e = swept(&f, &o).expect_err("a mic");
    assert_eq!(
        e,
        "MM1 right is a measurement input: a crosstalk input is one no output drives"
    );
    // The crosstalk input made the reference.
    f.set_sweep_inputs(&[1]);
    assert!(f.set_channel(FieldId::Reference, 2));
    let e = swept(&f, &o).expect_err("the reference");
    assert_eq!(
        e,
        "the reference and a crosstalk input are the same input: a crosstalk input is one \
         no output drives"
    );
}
