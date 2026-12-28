//! Every dialog's rows in every state its choices lead to. A row that is there in all of them
//! keeps its place in all of them, and the rows that come and go are below it: the hand and
//! the eye find a row where they left it.

use std::collections::BTreeSet;

use super::*;
use crate::forms::{FieldId, Value};
use crate::math_dialog::Candidate;

/// The rows a set of states breaks the rule with, one line each; `states` are the rows of
/// one dialog by name, the state it opens in first.
fn faults(dialog: &str, states: &[Vec<String>]) -> Vec<String> {
    let mut out = Vec::new();
    let constant: Vec<&String> = states[0]
        .iter()
        .filter(|r| states.iter().all(|s| s.contains(r)))
        .collect();
    for r in &constant {
        let at: BTreeSet<usize> = states
            .iter()
            .filter_map(|s| s.iter().position(|x| x == *r))
            .collect();
        if at.len() > 1 {
            out.push(format!("{dialog}: {r} is always there, on rows {at:?}"));
        }
    }
    let above: BTreeSet<&String> = states
        .iter()
        .flat_map(|s| {
            let last = s.iter().rposition(|r| constant.contains(&r)).unwrap_or(0);
            s[..last].iter().filter(|r| !constant.contains(r))
        })
        .collect();
    for r in above {
        out.push(format!(
            "{dialog}: {r} comes and goes above a row that is always there"
        ));
    }
    out
}

/// Every state one change of one field leads to: each value of each choice, each channel of
/// each channel field.
fn changed(f: &Form) -> Vec<Form> {
    let mut out = Vec::new();
    for i in 0..f.fields.len() {
        match &f.fields[i].value {
            Value::Text(_) => {}
            Value::Choice { options, .. } => {
                for d in [1, -1] {
                    let mut g = f.clone();
                    g.focus_field(i);
                    let id = g.fields[i].id;
                    for _ in 0..options.len() {
                        g.cycle(d);
                        out.push(g.clone());
                        // The field itself may have moved: it is the one stepped.
                        if let Some(at) = g.fields.iter().position(|x| x.id == id) {
                            g.focus_field(at);
                        }
                    }
                }
            }
            Value::Channel { .. } => {
                for (c, _) in f.channel_options(i).unwrap_or_default() {
                    let mut g = f.clone();
                    g.set_channel_at(i, c);
                    out.push(g);
                }
            }
        }
    }
    out
}

fn names(f: &Form) -> Vec<String> {
    f.fields.iter().map(|x| format!("{:?}", x.id)).collect()
}

/// The rows of `f` as it opens, after every change of one field, and after every change of
/// another on top of that.
fn states(f: &Form) -> Vec<Vec<String>> {
    let mut seen = BTreeSet::new();
    let mut out = vec![names(f)];
    let values = |f: &Form| {
        let v: Vec<String> = f
            .fields
            .iter()
            .map(|x| format!("{:?}={}", x.id, x.display()))
            .collect();
        v.join("|")
    };
    for one in changed(f) {
        if !seen.insert(values(&one)) {
            continue;
        }
        out.push(names(&one));
        out.extend(changed(&one).iter().map(names));
    }
    out.dedup();
    out
}

const ROUTE: LoopbackRoute = LoopbackRoute {
    output: 0,
    input: 0,
};

/// A stream of `n` inputs and as many outputs.
fn stream(n: u16, loopback: Option<LoopbackRoute>) -> OpenStream {
    let mut o = daemon_state().stream.open.expect("a stream");
    o.config.input_channels = (0..n).collect();
    o.config.output_channels = n;
    o.config.loopback = loopback;
    o
}

fn channels(n: u16, what: &str) -> Vec<(u16, String)> {
    (0..n).map(|c| (c, format!("{what} {}", c + 1))).collect()
}

/// The dialog that makes a measurement of the stream, filled in so it can be created, and
/// the one that edits it.
fn made_and_edited(kind: FormKind, o: &OpenStream) -> Vec<Form> {
    let n = o.config.output_channels;
    let (ins, outs) = (channels(n, "In"), channels(n, "Out"));
    let mut f = match kind {
        FormKind::Sweep => Form::sweep(Some(o), 0, &ins, &outs, &[1], Some(Dbfs(-50.0))),
        FormKind::Dynamics => Form::dynamics(Some(o), 0, &ins, &outs),
        FormKind::LevelSteps => Form::level_steps(Some(o), 0, &ins, &outs),
        _ => Form::measurement(kind, Some(o), &[], &ins, &[1]),
    };
    let new = f.clone();
    f.set_text(FieldId::Level, "-50, -40");
    f.set_text(FieldId::Pilot, "-40");
    f.set_text(FieldId::Bursts, "-20");
    f.set_channel(FieldId::Reference, 0);
    if n > 1 {
        f.set_sweep_outputs(&[0, 1]);
    }
    let config = match kind {
        FormKind::Sweep => f.sweep_meas(Some(o), None),
        FormKind::Dynamics => f.dynamics_meas(Some(o)),
        FormKind::LevelSteps => f.level_steps_meas(Some(o)),
        _ => f.meas_config(Some(o)),
    }
    .expect("a measurement");
    let m = meas(7, "M", config.kind);
    let edit = match kind {
        FormKind::Sweep => Form::edit_sweep(&m, Some(o), &ins, &outs),
        FormKind::Dynamics => Form::edit_dynamics(&m, Some(o), &ins, &outs),
        FormKind::LevelSteps => Form::edit_level_steps(&m, Some(o), &ins, &outs),
        // An SPL meter is edited on the SPL / Leq page.
        FormKind::Spl => return vec![new],
        _ => Form::edit_spec(&m, &ins, Some(o)),
    };
    vec![new, edit.expect("an edit")]
}

/// Math over several of each kind, starting on each.
fn maths() -> Vec<Form> {
    let ms = [
        meas(1, "Main L", transfer()),
        meas(2, "Main R", transfer()),
        meas(3, "Sub", transfer()),
        meas(4, "Spec 1", spectrum()),
        meas(5, "Spec 2", spectrum()),
        meas(6, "RTA 1", rta()),
        meas(7, "RTA 2", rta()),
    ];
    let refs: Vec<&Measurement> = ms.iter().collect();
    let new: Vec<Form> = [1, 4, 6]
        .into_iter()
        .map(|id| {
            let first = Operand::Meas { meas: MeasId(id) };
            Form::math(Candidate::all(&refs, &[], None), Some(first), OWNER).expect("two of a kind")
        })
        .collect();
    let edits: Vec<Form> = new
        .iter()
        .map(|f| {
            let m = meas(9, "Math", f.math_config().expect("math").kind);
            Form::edit_math(&m, Candidate::all(&refs, &[], None)).expect("an edit")
        })
        .collect();
    new.into_iter().chain(edits).collect()
}

const OWNER: TraceOwner = TraceOwner::Imported;

fn rta() -> MeasKind {
    MeasKind::Rta {
        config: ac2_proto::model::RtaConfig::on_input(1, ac2_proto::model::BandFraction::Third),
    }
}

/// The dialogs of `kind`: new and edit, on streams narrow and wide, with a loopback and
/// without. No wildcard: a new kind of dialog says here what its rows are.
pub(super) fn dialogs(kind: FormKind) -> Vec<Form> {
    match kind {
        FormKind::Transfer
        | FormKind::Spectrum
        | FormKind::Rta
        | FormKind::Spl
        | FormKind::Sweep
        | FormKind::Dynamics
        | FormKind::LevelSteps => [
            stream(2, None),
            stream(2, Some(ROUTE)),
            stream(4, None),
            stream(4, Some(ROUTE)),
        ]
        .iter()
        .flat_map(|o| made_and_edited(kind, o))
        .collect(),
        FormKind::Math => maths(),
        // Made with their new dialogs, above.
        FormKind::TransferEdit
        | FormKind::SpectrumEdit
        | FormKind::RtaEdit
        | FormKind::SweepEdit
        | FormKind::DynamicsEdit
        | FormKind::LevelStepsEdit
        | FormKind::MathEdit => Vec::new(),
        FormKind::Trace => vec![Form::trace(&stored(10, None, 2), &[])],
        FormKind::IrImport => vec![crate::ir_import_dialog::form(
            crate::ir_import_dialog::IrTarget {
                path: "ir.wav".into(),
                role: ac2_proto::model::ImportRole::Trace,
                header: crate::ir_import_dialog::WavHeader {
                    channels: 3,
                    sample_rate: 48_000,
                    frames: 48_000,
                },
                owner: TraceOwner::Imported,
            },
        )],
        FormKind::TargetTilt => vec![crate::target_dialog::tilt_form()],
        FormKind::TargetLoudness => vec![crate::target_dialog::loudness_form()],
        FormKind::Programme => vec![crate::meter_dialog::form(
            vec![((2, 3), "Main".into())],
            channels(4, "In"),
            None,
            LevelsSettings::default(),
            ac2_scene::gonio::Cooling::default(),
        )],
    }
}

/// The walk setup: every row stepped through its values, one after another and in pairs.
fn walk_faults() -> Vec<String> {
    use crate::walk_setup::WalkSetup;
    let mics = [(MeasId(1), 1), (MeasId(2), 2), (MeasId(3), 3)];
    let step = |s: &WalkSetup| -> Vec<WalkSetup> {
        s.fields()
            .into_iter()
            .flat_map(|row| {
                (1..=4).map(move |n| {
                    let mut s = s.clone();
                    s.focus = row;
                    for _ in 0..n {
                        s.change(1, &["Hall".into()], &mics, &[MeasId(9)]);
                    }
                    s
                })
            })
            .collect()
    };
    let names =
        |s: &WalkSetup| -> Vec<String> { s.fields().iter().map(|r| format!("{r:?}")).collect() };
    let s = WalkSetup::new("Walk 1".into(), &[], &mics, &[MeasId(9)]);
    let mut all = vec![names(&s)];
    for one in step(&s) {
        all.push(names(&one));
        all.extend(step(&one).iter().map(names));
    }
    faults("Walk setup", &all)
}

/// The SPL / Leq page, but for its limit rows: the windows and the band windows, each added
/// and removed by the operator in the middle of the page, under the heading it is added at.
fn leq_faults() -> Vec<String> {
    use crate::leq_dialog::{BandFocus, Focus, LeqDialog};
    let limit_row = |f: &Focus| {
        matches!(
            f,
            Focus::Window { .. } | Focus::Band(BandFocus::Window { .. } | BandFocus::Range(_))
        )
    };
    let walked = |d: &LeqDialog| -> Vec<Focus> {
        let mut d = d.clone();
        d.focus = Focus::Preset;
        let mut v = vec![d.focus];
        loop {
            d.move_row(1);
            if d.focus == Focus::Preset {
                return v;
            }
            v.push(d.focus);
        }
    };
    let step = |d: &LeqDialog| -> Vec<LeqDialog> {
        let mut out = Vec::new();
        for f in walked(d) {
            for dir in [1, -1] {
                let mut d = d.clone();
                d.focus = f;
                for _ in 0..4 {
                    d.cycle(dir);
                    out.push(d.clone());
                }
            }
        }
        out
    };
    let names = |d: &LeqDialog| -> Vec<String> {
        walked(d)
            .iter()
            .filter(|f| !limit_row(f))
            .map(|f| format!("{f:?}"))
            .collect()
    };
    let m = meas(
        4,
        "SPL",
        MeasKind::Spl {
            config: SplConfig::on_input(1, Weighting::Z, TimeWeighting::Fast),
        },
    );
    let d = LeqDialog::new(&m, true, false).expect("a meter");
    let mut all = vec![names(&d)];
    for one in step(&d) {
        all.push(names(&one));
        all.extend(step(&one).iter().map(names));
    }
    faults("SPL / Leq", &all)
}

/// The Audio I/O page's stimulus rows for each signal, and its device rows for each device.
fn audio_io_faults() -> Vec<String> {
    use crate::settings::StimFocus;
    use ac2_scene::stimulus::{DEFAULT_PERIOD, DEFAULT_SINE};
    let mut out = Vec::new();
    // The keys walk the stimulus rows the page draws for the signal.
    for kind in ac2_scene::stimulus::SignalKind::ALL {
        let drawn: Vec<StimFocus> =
            ac2_scene::stimulus::signal_rows(kind, DEFAULT_SINE, None, DEFAULT_PERIOD, None)
                .iter()
                .map(|r| StimFocus::Signal(r.row))
                .collect();
        if !StimFocus::rows(kind).starts_with(&drawn) {
            out.push(format!("Audio I/O, {kind:?}: {drawn:?}"));
        }
    }

    let mut list = backends(false);
    let small = list[0].devices[0].clone();
    let mut big = small.clone();
    big.id = DeviceId("fake:big".into());
    if let (Some(i), Some(o)) = (&mut big.input, &mut big.output) {
        i.max_channels = 8;
        i.spare_channels = 4;
        o.max_channels = 6;
    }
    list[0].devices.push(big);
    let mut t = T::new();
    t.type_key("Shift+O", "O");
    t.conn(ConnEvent::Devices(Ok(list)));
    let rows = |t: &T| -> Vec<String> {
        let d = &t.st.overlay.settings().expect("the page").stream;
        d.rows()
            .iter()
            // The outputs follow the inputs: another device's list of those is as long as
            // that device has them.
            .filter(|r| !matches!(r, Row::Output(_)))
            .map(|r| format!("{r:?}"))
            .collect()
    };
    let mut all = vec![rows(&t)];
    for row in [Row::Device, Row::OutputDevice, Row::Spares, Row::Device] {
        for d in [1, 1, -1] {
            t.st.apply(Msg::Stream(StreamMsg::Cycle(row, d)), &t.keys.clone());
            all.push(rows(&t));
        }
    }
    out.extend(faults("Audio I/O, device", &all));
    out
}

#[test]
fn a_row_always_in_a_dialog_never_moves() {
    use FormKind as K;
    let kinds = [
        K::Transfer,
        K::TransferEdit,
        K::Spectrum,
        K::SpectrumEdit,
        K::Rta,
        K::RtaEdit,
        K::Spl,
        K::Sweep,
        K::SweepEdit,
        K::Dynamics,
        K::DynamicsEdit,
        K::LevelSteps,
        K::LevelStepsEdit,
        K::Math,
        K::MathEdit,
        K::IrImport,
        K::TargetTilt,
        K::TargetLoudness,
        K::Programme,
    ];
    let mut found: Vec<String> = Vec::new();
    for f in kinds.into_iter().flat_map(dialogs) {
        let size = f
            .fields
            .iter()
            .find_map(|x| match &x.value {
                Value::Channel { channels, .. } => Some(format!(" of {}", channels.len())),
                _ => None,
            })
            .unwrap_or_default();
        let states = states(&f);
        found.extend(faults(&format!("{:?}{size}", f.kind), &states));
        // Rows every operator of a math trace has: its smoothing is one, off where the
        // result is not smoothed, so no operator puts a row in above it.
        if f.math.is_some() {
            let first = ["Operator", "Name", "Smoothing"];
            if let Some(s) = states
                .iter()
                .find(|s| !s.starts_with(&first.map(String::from)))
            {
                found.push(format!("{:?}: opens with {first:?}, not {s:?}", f.kind));
            }
        }
    }
    found.extend(walk_faults());
    found.extend(leq_faults());
    found.extend(audio_io_faults());
    let unique: BTreeSet<String> = found.into_iter().collect();
    let list: Vec<&str> = unique.iter().map(String::as_str).collect();
    assert!(
        list.is_empty(),
        "{} rows move:\n{}",
        list.len(),
        list.join("\n")
    );
}
