//! The sweep dialog: a sweep measurement made, or its settings edited for its next run.

use super::build::{CHOOSE_REFERENCE, not_captured, with_inputs, with_outputs};
use super::*;
use ac2_scene::unit_text::{Freq, LevelDbfs, Time, in_field};

impl Form {
    /// The sweep dialog over the stream's captured `inputs` and its `outputs` (channel,
    /// name). The reference is the stream's loopback input; without one it is left for the
    /// operator to choose, because the analysis divides by it and an input picked by channel
    /// order would give a plausible but meaningless result. Mic and speaker output default
    /// as for a transfer measurement, the speaker's the only output picked;
    /// [`Form::play_on`] puts the app's stimulus output there instead. `level` is the operator's typed stimulus level, if any: there is
    /// no default.
    pub fn sweep(
        open: Option<&OpenStream>,
        sweeps: usize,
        inputs: &[(u16, String)],
        outputs: &[(u16, String)],
        mics: &[u16],
        level: Option<Dbfs>,
    ) -> Self {
        let base = Self::measurement(FormKind::Transfer, open, &[], inputs, mics);
        let reference = open
            .and_then(|o| o.config.loopback.map(|l| l.input))
            .filter(|r| inputs.iter().any(|(c, _)| c == r));
        let loopback_out = open.and_then(|o| o.config.loopback.map(|l| l.output));
        let speaker = outputs
            .iter()
            .map(|(c, _)| *c)
            .find(|c| Some(*c) != loopback_out)
            .or_else(|| outputs.first().map(|(c, _)| *c))
            .unwrap_or(0);
        let level_text = level.map_or_else(String::new, super::typed::level);
        let hint_out = match loopback_out {
            Some(l) => {
                let name = outputs
                    .iter()
                    .find(|(c, _)| *c == l)
                    .map_or_else(|| format!("output {}", l + 1), |(_, n)| n.clone());
                format!("what plays the sweep; {name} feeds the reference")
            }
            None => "what plays the sweep".to_owned(),
        };
        let mut steps = steps::Steps::default();
        let fields = vec![
            Field::channel(
                FieldId::Reference,
                "Reference",
                inputs,
                reference,
                "the loopback (stimulus copy)",
            ),
            Field::channel(
                FieldId::Measurement,
                "Measurement",
                inputs,
                base.channel(FieldId::Measurement),
                "the mic",
            ),
            Field::channel(
                FieldId::Crosstalk,
                "Crosstalk",
                inputs,
                None,
                super::rows::CROSSTALK_HINT,
            ),
            Field::channel(FieldId::Output, "Output", outputs, Some(speaker), &hint_out),
            Field::text(
                FieldId::Level,
                "Level",
                level_text,
                "dBFS; several, comma-separated: one run plays each",
            ),
            Field::text(FieldId::From, "From", "20 Hz", ""),
            Field::text(FieldId::To, "To", "20 kHz", ""),
            steps.duration(Seconds(EssSpec::DEFAULT_DURATION_S)),
            steps.repeats(1),
            steps.tail(Some(Seconds(TAILS[0].1))),
            Field::text(FieldId::Gate, "Gate", GATE_OFF, SWEEP_GATE_HINT),
            Field {
                hint: LF_HARMONICS_HINT.into(),
                ..Field::choice(
                    FieldId::LfHarmonics,
                    "LF harmonics",
                    &LF_HARMONICS.map(|l| l.0),
                    0,
                )
            },
            resolution_field(Resolution::default()),
            Field::text(FieldId::Name, "Name", format!("Sweep {}", sweeps + 1), ""),
        ];
        let mut f = Self::new(FormKind::Sweep, fields);
        f.steps = steps;
        let first: Vec<u16> = f.channel(FieldId::Measurement).into_iter().collect();
        f.set_sweep_inputs(&first);
        f.set_sweep_crosstalk(&[]);
        // One output alone: a second would play the same signal unseen, the loopback's too.
        f.set_sweep_outputs(&[speaker]);
        f
    }

    /// The dialog editing sweep measurement `m`: its settings as the fields. The name stays
    /// the measurement's.
    pub fn edit_sweep(
        m: &Measurement,
        open: Option<&OpenStream>,
        inputs: &[(u16, String)],
        outputs: &[(u16, String)],
    ) -> Result<Self, String> {
        let MeasKind::Sweep { config: c } = &m.config.kind else {
            return Err(format!("{} is not a sweep measurement", m.config.name));
        };
        let mut f = Self::sweep_of(c, &m.config.name, open, inputs, outputs);
        f.kind = FormKind::SweepEdit;
        f.sweep_edit = Some(m.id);
        f.meas_edit = Some(Box::new(m.clone()));
        Ok(f)
    }

    /// The sweep dialog showing `c`, named `name`.
    pub(super) fn sweep_of(
        c: &SweepConfig,
        name: &str,
        open: Option<&OpenStream>,
        inputs: &[(u16, String)],
        outputs: &[(u16, String)],
    ) -> Self {
        // Inputs the stream no longer captures stay listed, as for a transfer's.
        let used: Vec<u16> = std::iter::once(&c.reference_input)
            .chain(&c.measurement_inputs)
            .chain(&c.crosstalk_inputs)
            .copied()
            .collect();
        let inputs = with_inputs(inputs, &used);
        let outputs = with_outputs(outputs, &c.outputs);
        let mut f = Self::sweep(open, 0, &inputs, &outputs, &[], None);
        f.set_text(FieldId::Level, &super::typed::levels(&c.levels));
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
                (FieldId::From, Value::Text(t)) => *t = super::typed::freq(c.sweep.start),
                (FieldId::To, Value::Text(t)) => *t = super::typed::freq(c.sweep.end),
                (FieldId::Duration, _) => *field = f.steps.duration(c.sweep.duration),
                (FieldId::Repeats, _) => *field = f.steps.repeats(c.repeats),
                (FieldId::Tail, _) => *field = f.steps.tail(c.tail),
                (FieldId::Gate, Value::Text(t)) => {
                    *t = c
                        .gate
                        .map_or_else(|| GATE_OFF.to_owned(), super::typed::time);
                }
                (FieldId::LfHarmonics, Value::Choice { index, .. }) => {
                    *index = LF_HARMONICS
                        .iter()
                        .position(|l| l.1 == c.lf_harmonics)
                        .unwrap_or(0);
                }
                (FieldId::Resolution, Value::Choice { index, .. }) => {
                    *index = RESOLUTIONS
                        .iter()
                        .position(|r| r.1 == c.resolution)
                        .unwrap_or(DEFAULT_RESOLUTION);
                }
                (FieldId::Name, Value::Text(t)) => *t = name.to_owned(),
                _ => {}
            }
        }
        f.set_sweep_inputs(&c.measurement_inputs);
        f.set_sweep_crosstalk(&c.crosstalk_inputs);
        f.set_sweep_outputs(&c.outputs);
        f
    }

    /// The sweep measurement the dialog makes (or its new settings), checked against the
    /// stream and the max level.
    pub fn sweep_meas(
        &self,
        open: Option<&OpenStream>,
        ceiling: Option<Dbfs>,
    ) -> Result<MeasConfig, String> {
        let open = open.ok_or("audio I/O not open")?;
        let captured = &open.config.input_channels;
        let read = |role: &str, c: u16| -> Result<u16, String> {
            if captured.contains(&c) {
                Ok(c)
            } else {
                Err(not_captured(open, role, c))
            }
        };
        let input = |id: FieldId, role: &str| -> Result<u16, String> {
            let c = self
                .channel(id)
                .ok_or_else(|| format!("{role} input: the audio I/O captures no input"))?;
            read(role, c)
        };
        if self.channel(FieldId::Reference).is_none() {
            return Err(CHOOSE_REFERENCE.into());
        }
        let reference = input(FieldId::Reference, "reference")?;
        input(FieldId::Measurement, "measurement")?;
        let measurement = self.sweep_inputs();
        for &m in &measurement {
            read("measurement", m)?;
        }
        let crosstalk = self.sweep_crosstalk();
        for &x in &crosstalk {
            read("crosstalk", x)?;
        }
        if let Err(e) = ac2_proto::model::check_sweep_inputs(reference, &measurement, &crosstalk) {
            return Err(match e {
                ac2_proto::model::SweepInputsError::IsReference(_)
                    if crosstalk.contains(&reference) =>
                {
                    "the reference and a crosstalk input are the same input: a crosstalk \
                     input is one no output drives"
                        .into()
                }
                ac2_proto::model::SweepInputsError::IsReference(_) => {
                    "the reference and a measurement are the same input: pick the mic as the \
                     measurement"
                        .into()
                }
                ac2_proto::model::SweepInputsError::CrosstalkIsMeasurement(c) => format!(
                    "{} is a measurement input: a crosstalk input is one no output drives",
                    self.input_name(c)
                ),
                ac2_proto::model::SweepInputsError::CrosstalkNeedsOne(n) => {
                    format!("crosstalk is read re one measurement input: {n} are picked, keep one")
                }
                e => e.to_string(),
            });
        }
        let levels = super::dynamics::list(self.text(FieldId::Level), |t| {
            Ok(in_field::<LevelDbfs>(t, "dbfs")?.0)
        })?;
        if levels.is_empty() {
            return Err("type the level (dBFS): a sweep has no default level".into());
        }
        ac2_proto::model::check_sweep_levels(&levels).map_err(|e| e.to_string())?;
        if let Some(c) = ceiling
            && levels.iter().any(|l| l.0 > c.0)
        {
            return Err(ac2_scene::stim_rows::above_max(c));
        }
        // A sweep's edges in Hz: `20`, `20 Hz`, `20k`, `1.5 kHz`.
        let from = in_field::<Freq>(self.text(FieldId::From), "hz")?.0.0;
        let to = in_field::<Freq>(self.text(FieldId::To), "hz")?.0.0;
        let nyquist = f64::from(open.sample_rate_hz) / 2.0;
        if from >= to || to > nyquist {
            return Err(format!(
                "the sweep must run up, within the rate's limit of {}",
                ac2_scene::format::freq_readout(nyquist)
            ));
        }
        let outputs = self.play_outputs(Some(open))?;
        let mut sweep = EssSpec::with_fades(Hz(from), Hz(to), self.duration());
        // The dialog does not show the fades: of the same sweep they stay what they are.
        if let Some(MeasKind::Sweep { config: was }) =
            self.meas_edit.as_ref().map(|m| &m.config.kind)
            && (was.sweep.start, was.sweep.end, was.sweep.duration)
                == (sweep.start, sweep.end, sweep.duration)
        {
            sweep = was.sweep;
        }
        let gate = self.gate()?;
        let lf_harmonics = LF_HARMONICS[self.choice_index(FieldId::LfHarmonics).unwrap_or(0)].1;
        let resolution = self.resolution();
        let name = self.text(FieldId::Name).trim();
        if name.is_empty() {
            return Err("type a name".into());
        }
        Ok(MeasConfig {
            scope: ac2_proto::model::MeasScope::Session,
            name: name.to_owned(),
            kind: MeasKind::Sweep {
                config: SweepConfig {
                    reference_input: reference,
                    measurement_inputs: measurement,
                    crosstalk_inputs: crosstalk,
                    outputs,
                    levels,
                    sweep,
                    repeats: self.repeats(),
                    gate,
                    tail: self.tail(),
                    lf_harmonics,
                    resolution,
                },
            },
            stimulus: None,
        })
    }

    /// The sweep's gate; `None` when it is off.
    fn gate(&self) -> Result<Option<Seconds>, String> {
        let text = self.text(FieldId::Gate).trim();
        if text.is_empty() || text.eq_ignore_ascii_case(GATE_OFF) {
            return Ok(None);
        }
        let Time(gate) = in_field(text, "ms").map_err(|e| format!("gate: {e}"))?;
        if gate.0 <= 0.0 {
            return Err("gate: a length after the arrival, more than 0 ms (or off)".into());
        }
        Ok(Some(gate))
    }
}
