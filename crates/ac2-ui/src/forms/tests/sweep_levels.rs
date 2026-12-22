//! The sweep dialog's Level field: one level or a comma-separated list, played in order.

use super::*;

fn form(o: &OpenStream) -> Form {
    let mut f = Form::sweep(Some(o), 0, &names(o), &outs(), &[], Some(Dbfs(-50.0)));
    // The loopback's output too, or the reference records nothing.
    f.set_sweep_outputs(&[0, 1]);
    f
}

#[test]
fn the_level_field_takes_a_list_in_the_order_typed() {
    let o = open(
        vec![0, 1],
        Some(LoopbackRoute {
            output: 1,
            input: 0,
        }),
    );
    let mut f = form(&o);
    assert_eq!(swept(&f, &o).expect("one").levels, [Dbfs(-50.0)]);
    f.set_text(FieldId::Level, "-40, -30dbfs -20");
    assert_eq!(
        swept(&f, &o).expect("list").levels,
        [Dbfs(-40.0), Dbfs(-30.0), Dbfs(-20.0)]
    );
    // Edited, the list reads back as typed.
    let c = swept(&f, &o).expect("list");
    let m = Measurement {
        id: MeasId(4),
        config: MeasConfig {
            scope: ac2_proto::model::MeasScope::Session,
            name: "Rack L".into(),
            kind: MeasKind::Sweep { config: c.clone() },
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
    assert_eq!(e.text(FieldId::Level), "-40.0, -30.0, -20.0");
    assert_eq!(swept(&e, &o).expect("same").levels, c.levels);
}

#[test]
fn a_bad_level_in_the_list_is_named() {
    let o = open(
        vec![0, 1],
        Some(LoopbackRoute {
            output: 1,
            input: 0,
        }),
    );
    let mut f = form(&o);
    f.set_text(FieldId::Level, "-40, loud");
    let e = swept(&f, &o).expect_err("not a level");
    assert!(e.contains("loud"), "{e}");
    f.set_text(FieldId::Level, "-40, 3");
    assert_eq!(
        swept(&f, &o).expect_err("above 0"),
        "\"3\": level must be within -150…0"
    );
    f.set_text(FieldId::Level, &["-40"; 17].join(","));
    assert_eq!(
        swept(&f, &o).expect_err("too many"),
        "17 levels: a sweep run plays at most 16"
    );
    f.set_text(FieldId::Level, " , ");
    assert_eq!(
        swept(&f, &o).expect_err("none"),
        "type the level (dBFS): a sweep has no default level"
    );
}
