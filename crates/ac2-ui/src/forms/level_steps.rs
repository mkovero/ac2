//! The level-steps dialog: a sine stepped through a list of levels at chosen frequencies.
//! Like a sweep it is made without playing; Space on its pane arms a run. The levels have
//! no default: what a device under test takes is the operator's to say.

use super::*;
use ac2_proto::model::LevelStepsConfig;
use ac2_scene::format::{MINUS, fixed};
use ac2_scene::unit_text::{Freq, LevelDbfs, in_field};

/// The dwell choices, seconds: each step is read this long.
const DWELLS: [f64; 4] = [1.0, 2.0, 4.0, 8.0];

fn dwell_labels() -> [String; 4] {
    DWELLS.map(|d| format!("{} s", fixed(d, 0)))
}

/// `-20.0` from −20 (the field is typed with an ASCII minus).
fn typed(v: f64) -> String {
    fixed(v, 1).replace(MINUS, "-")
}

impl Form {
    pub(crate) fn is_level_steps(&self) -> bool {
        matches!(self.kind, FormKind::LevelSteps | FormKind::LevelStepsEdit)
    }

    /// The dialog over the stream's captured `inputs` and its `outputs`, the reference and
    /// outputs picked as for a sweep (the loopback's, when the stream has one).
    pub fn level_steps(
        open: Option<&OpenStream>,
        made: usize,
        inputs: &[(u16, String)],
        outputs: &[(u16, String)],
    ) -> Self {
        let sweep = Self::sweep(open, 0, inputs, outputs, &[], None);
        let pick = |id: FieldId| sweep.channel(id);
        let labels = dwell_labels();
        let dwell = DWELLS
            .iter()
            .position(|d| *d == LevelStepsConfig::DEFAULT_DWELL)
            .unwrap_or(1);
        let fields = vec![
            Field::channel(
                FieldId::Reference,
                "Reference",
                inputs,
                pick(FieldId::Reference),
                "the loopback (what is played)",
            ),
            Field::channel(
                FieldId::Measurement,
                "Measurement",
                inputs,
                pick(FieldId::Measurement),
                "the device's output",
            ),
            Field::channel(
                FieldId::Output,
                "Output",
                outputs,
                pick(FieldId::Output),
                "what plays the sine: the device's input and the loopback",
            ),
            Field::text(FieldId::Frequencies, "Frequencies", "1000", "Hz, 1 … 8"),
            Field::text(
                FieldId::Level,
                "Levels",
                "",
                "dBFS, required, in play order (-40, -30, -20, -10)",
            ),
            Field::choice(
                FieldId::Dwell,
                "Dwell",
                &labels.each_ref().map(String::as_str),
                dwell,
            ),
            Field::text(
                FieldId::Name,
                "Name",
                format!("Level steps {}", made + 1),
                "",
            ),
        ];
        let mut f = Self::new(FormKind::LevelSteps, fields);
        let first: Vec<u16> = f.channel(FieldId::Measurement).into_iter().collect();
        f.set_sweep_inputs(&first);
        f.set_sweep_outputs(&sweep.sweep_outputs());
        f
    }

    /// The dialog editing level-steps measurement `m`: its settings as the fields.
    pub fn edit_level_steps(
        m: &Measurement,
        open: Option<&OpenStream>,
        inputs: &[(u16, String)],
        outputs: &[(u16, String)],
    ) -> Result<Self, String> {
        let MeasKind::LevelSteps { config: c } = &m.config.kind else {
            return Err(format!(
                "{} is not a level-steps measurement",
                m.config.name
            ));
        };
        let mut inputs = inputs.to_vec();
        for &i in std::iter::once(&c.reference_input).chain(&c.measurement_inputs) {
            if !inputs.iter().any(|(x, _)| *x == i) {
                inputs.push((i, ac2_scene::meter::not_captured_choice(i)));
            }
        }
        let outputs = super::build::with_outputs(outputs, &c.outputs);
        let mut f = Self::level_steps(open, 0, &inputs, &outputs);
        f.kind = FormKind::LevelStepsEdit;
        f.sweep_edit = Some(m.id);
        let freqs: Vec<String> = c.frequencies.iter().map(|h| fixed(h.0, 0)).collect();
        let levels: Vec<String> = c.levels.iter().map(|l| typed(l.0)).collect();
        for field in &mut f.fields {
            match (field.id, &mut field.value) {
                (
                    FieldId::Reference,
                    Value::Channel {
                        channels, index, ..
                    },
                ) => {
                    *index = channels.iter().position(|x| *x == c.reference_input);
                }
                (FieldId::Frequencies, Value::Text(t)) => *t = freqs.join(", "),
                (FieldId::Level, Value::Text(t)) => *t = levels.join(", "),
                (FieldId::Dwell, Value::Choice { index, .. }) => {
                    *index = DWELLS
                        .iter()
                        .position(|d| (d - c.dwell.0).abs() < 1e-9)
                        .unwrap_or(1);
                }
                (FieldId::Name, Value::Text(t)) => t.clone_from(&m.config.name),
                _ => {}
            }
        }
        f.set_sweep_inputs(&c.measurement_inputs);
        f.set_sweep_outputs(&c.outputs);
        Ok(f)
    }

    /// `meas.create` (or `meas.update`) of the dialog, checked as the daemon checks it.
    /// Levels above the maximum are kept: a run checks them when it plays.
    pub fn level_steps_meas(&self, open: Option<&OpenStream>) -> Result<MeasConfig, String> {
        let open = open.ok_or("no audio I/O: open one first")?;
        let reference = self
            .channel(FieldId::Reference)
            .ok_or(super::build::CHOOSE_REFERENCE)?;
        let frequencies = super::dynamics::list(self.text(FieldId::Frequencies), |t| {
            Ok(in_field::<Freq>(t, "hz")?.0)
        })?;
        if frequencies.is_empty() {
            return Err("type the frequencies (Hz), e.g. 1000 or 100, 1000, 10000".into());
        }
        let levels = super::dynamics::list(self.text(FieldId::Level), |t| {
            Ok(in_field::<LevelDbfs>(t, "dbfs")?.0)
        })?;
        if levels.is_empty() {
            return Err("type the levels (dBFS) in play order, e.g. -40, -30, -20, -10".into());
        }
        let dwell = DWELLS[self.choice_index(FieldId::Dwell).unwrap_or(1).min(3)];
        let mut c = LevelStepsConfig {
            reference_input: reference,
            measurement_inputs: self.sweep_inputs(),
            outputs: Vec::new(),
            frequencies,
            levels,
            dwell: Seconds(dwell),
        };
        c.check_inputs()?;
        c.check_steps()?;
        c.outputs = self.play_outputs(Some(open))?;
        let name = self.text(FieldId::Name).trim();
        if name.is_empty() {
            return Err("type a name".into());
        }
        Ok(MeasConfig {
            scope: ac2_proto::model::MeasScope::Session,
            name: name.to_owned(),
            kind: MeasKind::LevelSteps { config: c },
            stimulus: None,
        })
    }
}
