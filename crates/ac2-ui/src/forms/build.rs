//! The dialogs' constructors and the `meas.create` / sweep configs they build.

use super::rows::Rows;
use super::*;
use crate::prefs::Remembered;
use ac2_scene::unit_text::{Freq, LevelDbfs, in_field};

/// What Enter says in a dialog whose reference is not chosen.
pub(crate) const CHOOSE_REFERENCE: &str =
    "choose the reference: the input that records the loopback (a copy of the stimulus)";

/// Why the dialog's `role` cannot be stream channel `c`: `open` does not capture it.
pub(super) fn not_captured(open: &OpenStream, role: &str, c: u16) -> String {
    ac2_scene::remote_inputs::StreamInputNames::new(&open.config.remote_inputs, None).not_captured(
        role,
        c,
        "the audio I/O",
    )
}

impl Form {
    pub(crate) fn new(kind: FormKind, fields: Vec<Field>) -> Self {
        Self {
            kind,
            fields,
            focus: 0,
            error: None,
            selected: false,
            math: None,
            sweep_edit: None,
            meas_edit: None,
            colour: None,
            filing: None,
            trace_edit: None,
            ir_import: None,
            meter: None,
            list: None,
            headings: Vec::new(),
            averaging: AVERAGING.to_vec(),
            stream: None,
            name_proposal: None,
            outputs_by: Default::default(),
        }
    }

    /// The resolution (one FFT's size, or the multi-resolution bands) and window fields
    /// of a spectrum dialog showing `r` and `w`, with the resolution's hint stated at the
    /// stream's rate and period (set [`Form::stream`] first).
    pub(super) fn fft_fields(&self, r: SpecResolution, w: Window, level: SpecLevel) -> [Field; 3] {
        let all = spec_resolutions();
        let labels: Vec<String> = all
            .iter()
            .map(|r| ac2_scene::format::spec_resolution(*r))
            .collect();
        let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
        let index = all
            .iter()
            .position(|x| *x == r)
            .unwrap_or(FFT_LENS.len() - 1);
        let mut size = Field::choice(FieldId::FftSize, "FFT length", &labels, index);
        size.hint = self.fft_hint(all[index]);
        let names = WINDOWS.map(|w| {
            let l = ac2_scene::spectrum::window_label(w);
            l.strip_suffix(" window").unwrap_or(l)
        });
        let window = Field::choice(
            FieldId::Window,
            "Window",
            &names,
            WINDOWS.iter().position(|x| *x == w).unwrap_or(0),
        );
        let mut lv = Field::choice(
            FieldId::SpecLevel,
            "Level",
            &SPEC_LEVELS.map(|l| l.0),
            SPEC_LEVELS.iter().position(|l| l.1 == level).unwrap_or(0),
        );
        lv.hint = spec_level_hint(level).to_owned();
        [size, window, lv]
    }

    /// The level the spectrum dialog shows (tone when it has no level field).
    pub(super) fn spec_level(&self) -> SpecLevel {
        self.choice_index(FieldId::SpecLevel)
            .and_then(|i| SPEC_LEVELS.get(i))
            .map_or(SpecLevel::Tone, |l| l.1)
    }

    /// Bin width and update rate of an `n`-point spectrum at the stream's rate; what the
    /// multi-resolution bands trade.
    pub(super) fn fft_hint(&self, r: SpecResolution) -> String {
        match r {
            SpecResolution::Fixed { fft_len } => self
                .stream
                .map(|(fs, period)| ac2_scene::format::fft_resolution(fft_len, fs, period))
                .unwrap_or_default(),
            SpecResolution::Multi { .. } => ac2_scene::format::MULTIRES_HINT.to_owned(),
        }
    }

    /// The averaging field showing `current` (added to the options when it is none of them,
    /// so an edit never changes it silently).
    pub(super) fn averaging_field(&mut self, current: SpecAveraging) -> Field {
        if !self.averaging.contains(&current) {
            self.averaging.push(current);
        }
        let options: Vec<String> = self
            .averaging
            .iter()
            .map(|a| ac2_scene::format::spec_averaging(*a))
            .collect();
        let index = self
            .averaging
            .iter()
            .position(|a| *a == current)
            .unwrap_or(0);
        Field {
            id: FieldId::Averaging,
            label: "Averaging".into(),
            value: Value::Choice { options, index },
            hint: "on power".into(),
        }
    }

    /// The dialog editing transfer measurement, spectrum or RTA `m` over the stream's
    /// captured `inputs`: a transfer's inputs, name, smoothing, depth and resolution; a
    /// spectrum's or RTA's input, name, smoothing or bands (a spectrum's FFT size and
    /// window too, its bin width stated at `open`'s rate), and averaging.
    pub fn edit_spec(
        m: &Measurement,
        inputs: &[(u16, String)],
        open: Option<&OpenStream>,
    ) -> Result<Self, String> {
        let mut f = Self::spec_of(&m.config.kind, &m.config.name, inputs, open)
            .ok_or_else(|| format!("{} is not a spectrum or an RTA", m.config.name))?;
        f.meas_edit = Some(Box::new(m.clone()));
        Ok(f)
    }

    /// The fields of a transfer, spectrum or RTA dialog showing `of`, named `name`; `None`
    /// for a measurement of another kind.
    pub(super) fn spec_of(
        of: &MeasKind,
        name: &str,
        inputs: &[(u16, String)],
        open: Option<&OpenStream>,
    ) -> Option<Self> {
        let (kind, input, averaging) = match of {
            MeasKind::Transfer { config } => return Some(Self::transfer_of(config, name, inputs)),
            MeasKind::Spectrum { config } => {
                (FormKind::SpectrumEdit, config.input, config.averaging)
            }
            MeasKind::Rta { config } => (FormKind::RtaEdit, config.input, config.averaging),
            _ => return None,
        };
        let mut f = Self::new(kind, Vec::new());
        f.stream = open.map(|o| (o.sample_rate_hz, o.buffer_frames));
        // An input the stream no longer captures stays listed, so the edit does not move
        // the measurement to another input unasked (Enter then says to reopen the stream).
        let inputs = with_inputs(inputs, &[input]);
        let mut fields = vec![
            Field::channel(FieldId::Input, "Input", &inputs, Some(input), ""),
            Field::text(FieldId::Name, "Name", name, ""),
        ];
        match of {
            MeasKind::Spectrum { config } => {
                fields.push(Field::choice(
                    FieldId::Smoothing,
                    "Smoothing",
                    &SMOOTHING.map(|s| s.0),
                    SMOOTHING
                        .iter()
                        .position(|s| s.1 == config.smoothing)
                        .unwrap_or(0),
                ));
                fields.extend(f.fft_fields(config.resolution, config.window, config.level));
            }
            MeasKind::Rta { config } => fields.push(Field::choice(
                FieldId::Fraction,
                "Bands",
                &FRACTIONS.map(|f| f.0),
                FRACTIONS
                    .iter()
                    .position(|f| f.1 == config.fraction)
                    .unwrap_or(1),
            )),
            _ => {}
        }
        fields.push(f.averaging_field(averaging));
        f.fields = fields;
        Some(f)
    }

    fn transfer_of(c: &TransferConfig, name: &str, inputs: &[(u16, String)]) -> Self {
        // Inputs the stream no longer captures stay listed, as for a spectrum's.
        let inputs = with_inputs(inputs, &[c.reference_input, c.measurement_input]);
        let smoothing = SMOOTHING
            .iter()
            .position(|s| s.1 == c.smoothing.map(|s| s.fraction))
            .unwrap_or(0);
        let depth = usize::from(matches!(c.depth, DepthPolicy::FastLf { .. }));
        let fields = vec![
            Field::channel(
                FieldId::Reference,
                "Reference",
                &inputs,
                Some(c.reference_input),
                "the reference",
            ),
            Field::channel(
                FieldId::Measurement,
                "Measurement",
                &inputs,
                Some(c.measurement_input),
                "the measured input",
            ),
            Field::text(FieldId::Name, "Name", name, ""),
            Field::choice(
                FieldId::Smoothing,
                "Smoothing",
                &SMOOTHING.map(|s| s.0),
                smoothing,
            ),
            Field::choice(FieldId::Depth, "Depth", &DEPTH, depth),
            Field::choice(
                FieldId::LfWindow,
                "LF window",
                &LF_WINDOW.map(|w| w.0),
                LF_WINDOW
                    .iter()
                    .position(|w| w.1 == c.lf_window)
                    .unwrap_or(0),
            ),
            transfer_resolution_field(c.resolution),
        ];
        Self::new(FormKind::TransferEdit, fields)
    }

    /// This new dialog on what was `last` used for its kind, each value shown in its field.
    /// The name and the levels stay this dialog's own: a level belongs to the gain that was
    /// set when it was chosen. So do the inputs and the outputs when none were remembered on
    /// the device open now. One the stream does not have now stays picked, marked as
    /// missing: Enter then says so, and nothing else is put in its place unasked.
    pub fn last_used(
        mut self,
        last: Remembered<'_>,
        open: Option<&OpenStream>,
        inputs: &[(u16, String)],
        outputs: &[(u16, String)],
    ) -> Self {
        let fresh = self.clone();
        let shown = |k: &MeasKind| {
            (form_kind(k) == Some(fresh.kind))
                .then(|| fresh.clone().showing(k, open, inputs, outputs))
                .flatten()
        };
        let Some(settings) = shown(last.settings) else {
            return self;
        };
        self.averaging.clone_from(&settings.averaging);
        self.take_fields(&settings, |id| {
            !matches!(id, FieldId::Name | FieldId::Reference | FieldId::Input)
                && !id.is_level()
                && Rows::of(id).is_none()
        });
        if let MeasKind::Dynamics { config } = last.settings {
            self.drop_short_lengths(config, &fresh);
        }
        if let Some(f) = last.inputs.and_then(shown) {
            self.take_inputs(&f);
        }
        // Outputs that only followed an own-output reference are not the operator's choice:
        // they come with that reference, not without it.
        if let Some(f) = last.outputs.and_then(shown)
            && !f.plays_only_its_reference()
        {
            self.take_outputs(&f);
        }
        self
    }

    /// The fields `which` names as `from` shows them.
    pub(super) fn take_fields(&mut self, from: &Self, which: impl Fn(FieldId) -> bool) {
        for f in self.fields.iter_mut().filter(|f| which(f.id)) {
            if let Some(x) = from.field(f.id) {
                f.clone_from(x);
            }
        }
    }

    /// A dialog of this one's kind showing the whole of `k`.
    fn showing(
        self,
        k: &MeasKind,
        open: Option<&OpenStream>,
        inputs: &[(u16, String)],
        outputs: &[(u16, String)],
    ) -> Option<Self> {
        Some(match k {
            MeasKind::Transfer { .. } | MeasKind::Spectrum { .. } | MeasKind::Rta { .. } => {
                return Self::spec_of(k, "", inputs, open);
            }
            MeasKind::Spl { config } => self.spl_of(config, inputs),
            MeasKind::Sweep { config } => Self::sweep_of(config, "", open, inputs, outputs),
            MeasKind::Dynamics { config } => Self::dynamics_of(config, "", open, inputs, outputs),
            MeasKind::LevelSteps { config } => {
                Self::level_steps_of(config, "", open, inputs, outputs)
            }
            MeasKind::Math { .. } => return None,
        })
    }

    /// The SPL dialog showing what it sets of `c`.
    fn spl_of(mut self, c: &SplConfig, inputs: &[(u16, String)]) -> Self {
        let inputs = with_inputs(inputs, &[c.input]);
        for f in &mut self.fields {
            match (f.id, &mut f.value) {
                (FieldId::Input, _) => {
                    *f = Field::channel(FieldId::Input, "Input", &inputs, Some(c.input), "");
                }
                (FieldId::Weighting, Value::Choice { index, .. }) => {
                    let at = WEIGHTINGS.iter().position(|w| w.1 == c.weighting);
                    *index = at.unwrap_or(*index);
                }
                (FieldId::TimeWeighting, Value::Choice { index, .. }) => {
                    let at = TIME_WEIGHTINGS.iter().position(|w| w.1 == c.time_weighting);
                    *index = at.unwrap_or(*index);
                }
                _ => {}
            }
        }
        self
    }

    /// The measurement this dialog edits (a math trace, a spectrum or an RTA), if any.
    pub fn edits(&self) -> Option<MeasId> {
        self.math_edit().or(self.meas_edit.as_ref().map(|m| m.id))
    }

    /// A measurement dialog over the stream's captured `inputs` (channel, name). The
    /// reference is the stream's loopback input; without one it is left for the operator
    /// to choose, as in every dialog with a reference: an input picked by channel order
    /// would give a plausible but meaningless result. The measurement input defaults to
    /// the first mic (`mics`: the inputs of mic kind), else the first other captured input;
    /// never an output the stream captures, which only the operator picks.
    pub fn measurement(
        kind: FormKind,
        open: Option<&OpenStream>,
        existing: &[&Measurement],
        inputs: &[(u16, String)],
        mics: &[u16],
    ) -> Self {
        let captured: Vec<u16> = inputs
            .iter()
            .map(|(c, _)| *c)
            .filter(|c| ac2_proto::model::output_source(*c).is_none())
            .collect();
        let reference = open
            .and_then(|o| o.config.loopback.map(|l| l.input))
            .filter(|r| captured.contains(r));
        // With no reference yet, the first input is the likeliest one to become it.
        let kept = reference.or_else(|| captured.first().copied());
        let measurement = mics
            .iter()
            .copied()
            .find(|m| Some(*m) != kept && captured.contains(m))
            .or_else(|| captured.iter().copied().find(|c| Some(*c) != kept))
            .or(kept);
        let n = existing
            .iter()
            .filter(|m| form_kind(&m.config.kind) == Some(kind))
            .count()
            + 1;
        let name = |base: &str| Field::text(FieldId::Name, "Name", format!("{base} {n}"), "");
        let input_field = Field::channel(FieldId::Input, "Input", inputs, measurement, "");
        let fields = match kind {
            // Built by [`Form::sweep`], [`Form::math`], [`crate::ir_import_dialog::form`] and
            // [`crate::target_dialog`]; the programme meter's by [`crate::meter_dialog`].
            FormKind::Sweep
            | FormKind::SweepEdit
            | FormKind::Dynamics
            | FormKind::DynamicsEdit
            | FormKind::LevelSteps
            | FormKind::LevelStepsEdit
            | FormKind::Math
            | FormKind::MathEdit
            | FormKind::SpectrumEdit
            | FormKind::RtaEdit
            | FormKind::TransferEdit
            | FormKind::Trace
            | FormKind::IrImport
            | FormKind::TargetTilt
            | FormKind::TargetLoudness
            | FormKind::Programme => Vec::new(),
            FormKind::Transfer => vec![
                Field::channel(
                    FieldId::Reference,
                    "Reference",
                    inputs,
                    reference,
                    "the reference",
                ),
                Field::channel(
                    FieldId::Measurement,
                    "Measurement",
                    inputs,
                    measurement,
                    "the measured input",
                ),
                name("TF"),
                Field::choice(FieldId::Smoothing, "Smoothing", &SMOOTHING.map(|s| s.0), 0),
                Field::choice(FieldId::Depth, "Depth", &DEPTH, 0),
                Field::choice(FieldId::LfWindow, "LF window", &LF_WINDOW.map(|w| w.0), 0),
                transfer_resolution_field(TransferResolution::default()),
            ],
            FormKind::Spectrum => vec![
                input_field,
                name("Spectrum"),
                Field::choice(FieldId::Smoothing, "Smoothing", &SMOOTHING.map(|s| s.0), 0),
            ],
            FormKind::Rta => vec![
                input_field,
                name("RTA"),
                Field::choice(FieldId::Fraction, "Bands", &FRACTIONS.map(|f| f.0), 1),
            ],
            FormKind::Spl => vec![
                input_field,
                name("SPL"),
                // Unweighted until the operator picks a weighting.
                Field::choice(FieldId::Weighting, "Weighting", &WEIGHTINGS.map(|w| w.0), 0),
                Field::choice(
                    FieldId::TimeWeighting,
                    "Time weighting",
                    &TIME_WEIGHTINGS.map(|w| w.0),
                    0,
                ),
            ],
        };
        let mut f = Self::new(kind, fields);
        f.stream = open.map(|o| (o.sample_rate_hz, o.buffer_frames));
        if kind == FormKind::Spectrum {
            let d = SpectrumConfig::on_input(0);
            let fft = f.fft_fields(d.resolution, d.window, d.level);
            f.fields.extend(fft);
        }
        if matches!(kind, FormKind::Spectrum | FormKind::Rta) {
            let a = f.averaging_field(SpecAveraging::Off);
            f.fields.push(a);
        }
        f
    }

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
            Field::choice(
                FieldId::Duration,
                "Duration",
                &DURATIONS.map(|d| d.0),
                DEFAULT_DURATION,
            ),
            Field::choice(FieldId::Repeats, "Repeats", &REPEATS.map(|r| r.0), 0),
            Field::choice(FieldId::Tail, "Silence after", &TAILS.map(|t| t.0), 0),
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
        Ok(f)
    }

    /// The sweep dialog showing `c`, named `name`.
    fn sweep_of(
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
        let nearest = |v: f64, opts: &[f64]| {
            opts.iter()
                .enumerate()
                .min_by(|a, b| (a.1 - v).abs().total_cmp(&(b.1 - v).abs()))
                .map_or(0, |(i, _)| i)
        };
        let durations = DURATIONS.map(|d| d.1);
        let tails = TAILS.map(|t| t.1);
        let repeats = REPEATS.map(|r| f64::from(r.1));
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
                (FieldId::Duration, Value::Choice { index, .. }) => {
                    *index = nearest(c.sweep.duration.0, &durations);
                }
                (FieldId::Repeats, Value::Choice { index, .. }) => {
                    *index = nearest(f64::from(c.repeats), &repeats);
                }
                (FieldId::Tail, Value::Choice { index, .. }) => {
                    *index = nearest(c.tail.map_or(1.0, |t| t.0), &tails);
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
        let duration = DURATIONS[self
            .choice_index(FieldId::Duration)
            .unwrap_or(DEFAULT_DURATION)]
        .1;
        let repeats = REPEATS[self.choice_index(FieldId::Repeats).unwrap_or(0)].1;
        let tail = TAILS[self.choice_index(FieldId::Tail).unwrap_or(0)].1;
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
                    sweep: EssSpec::with_fades(Hz(from), Hz(to), Seconds(duration)),
                    repeats,
                    gate: None,
                    tail: Some(Seconds(tail)),
                    lf_harmonics,
                    resolution,
                },
            },
            stimulus: None,
        })
    }

    /// The Resolution field's choice (the default when the dialog has none).
    pub(crate) fn resolution(&self) -> Resolution {
        RESOLUTIONS[self
            .choice_index(FieldId::Resolution)
            .unwrap_or(DEFAULT_RESOLUTION)
            .min(RESOLUTIONS.len() - 1)]
        .1
    }

    /// The transfer dialog's resolution, a grid or the bins.
    fn transfer_resolution(&self) -> TransferResolution {
        TRANSFER_RESOLUTIONS[self
            .choice_index(FieldId::Resolution)
            .unwrap_or(DEFAULT_RESOLUTION)
            .min(TRANSFER_RESOLUTIONS.len() - 1)]
        .1
    }
}

impl Form {
    /// `meas.create` of the dialog. Inputs must be captured by the open stream.
    pub fn meas_config(&self, open: Option<&OpenStream>) -> Result<MeasConfig, String> {
        let captured = open.map(|o| o.config.input_channels.as_slice());
        let input = |id: FieldId, role: &str| -> Result<u16, String> {
            let c = self.channel(id).ok_or_else(|| {
                format!("{role} input: the audio I/O captures no input")
                    .trim_start()
                    .to_owned()
            })?;
            match open {
                Some(o) if !o.config.input_channels.contains(&c) => {
                    let mut e = not_captured(o, role, c);
                    if c < ac2_proto::model::OUT_BASE {
                        e.push_str(": reopen it with that input (Space on its row)");
                    }
                    Err(e)
                }
                _ => Ok(c),
            }
        };
        let pick = |id: FieldId| self.choice_index(id).unwrap_or(0);
        let smoothing = SMOOTHING[pick(FieldId::Smoothing).min(SMOOTHING.len() - 1)].1;
        let averaging = self
            .averaging
            .get(pick(FieldId::Averaging))
            .copied()
            .unwrap_or(SpecAveraging::Off);
        let base = self.meas_edit.as_ref().map(|m| &m.config.kind);
        let kind = match self.kind {
            FormKind::Sweep | FormKind::SweepEdit => return Err("a sweep dialog".into()),
            FormKind::Dynamics | FormKind::DynamicsEdit => return Err("a dynamics dialog".into()),
            FormKind::LevelSteps | FormKind::LevelStepsEdit => {
                return Err("a level-steps dialog".into());
            }
            FormKind::Trace => return Err("a trace dialog".into()),
            FormKind::IrImport => return Err("an import dialog".into()),
            FormKind::Programme => {
                return Err("a programme meter dialog".into());
            }
            FormKind::TargetTilt | FormKind::TargetLoudness => {
                return Err("a target curve dialog".into());
            }
            FormKind::Math | FormKind::MathEdit => return self.math_config(),
            FormKind::Transfer | FormKind::TransferEdit => {
                if captured.is_some_and(|c| !c.is_empty())
                    && self.channel(FieldId::Reference).is_none()
                {
                    return Err(CHOOSE_REFERENCE.into());
                }
                let r = input(FieldId::Reference, "reference")?;
                let m = input(FieldId::Measurement, "measurement")?;
                if r == m {
                    return Err(
                        "the reference and the measurement are the same input: pick the mic as \
                         the measurement"
                            .into(),
                    );
                }
                // An edit keeps what the dialog does not show (averaging, delay tracking).
                let mut config = match base {
                    Some(MeasKind::Transfer { config }) => TransferConfig {
                        reference_input: r,
                        measurement_input: m,
                        ..config.clone()
                    },
                    _ => TransferConfig::with_inputs(r, m),
                };
                config.smoothing = smoothing.map(|f| Smoothing {
                    fraction: f,
                    ..config.smoothing.unwrap_or(Smoothing::of(f))
                });
                config.depth = match (pick(FieldId::Depth), config.depth) {
                    (1, d @ DepthPolicy::FastLf { .. }) => d,
                    (1, _) => DepthPolicy::FastLf {
                        max_settle_s: Seconds(DepthPolicy::DEFAULT_FAST_LF_S),
                    },
                    _ => DepthPolicy::EqualConfidence,
                };
                config.lf_window = LF_WINDOW[pick(FieldId::LfWindow).min(LF_WINDOW.len() - 1)].1;
                config.resolution = self.transfer_resolution();
                MeasKind::Transfer { config }
            }
            FormKind::Spectrum | FormKind::SpectrumEdit => {
                let input = input(FieldId::Input, "")?;
                let base = match base {
                    Some(MeasKind::Spectrum { config }) => config.clone(),
                    _ => SpectrumConfig::on_input(input),
                };
                MeasKind::Spectrum {
                    config: SpectrumConfig {
                        input,
                        smoothing,
                        averaging,
                        resolution: self
                            .choice_index(FieldId::FftSize)
                            .and_then(|i| spec_resolutions().get(i).copied())
                            .unwrap_or(base.resolution),
                        window: self
                            .choice_index(FieldId::Window)
                            .map_or(base.window, |i| WINDOWS[i]),
                        level: self
                            .choice_index(FieldId::SpecLevel)
                            .and_then(|i| SPEC_LEVELS.get(i))
                            .map_or(base.level, |l| l.1),
                        display: Default::default(),
                    },
                }
            }
            FormKind::Rta | FormKind::RtaEdit => {
                let input = input(FieldId::Input, "")?;
                let fraction = FRACTIONS[pick(FieldId::Fraction).min(FRACTIONS.len() - 1)].1;
                let base = match base {
                    Some(MeasKind::Rta { config }) => config.clone(),
                    _ => RtaConfig::on_input(input, fraction),
                };
                MeasKind::Rta {
                    config: RtaConfig {
                        input,
                        fraction,
                        averaging,
                        ..base
                    },
                }
            }
            FormKind::Spl => MeasKind::Spl {
                config: SplConfig::on_input(
                    input(FieldId::Input, "")?,
                    WEIGHTINGS[pick(FieldId::Weighting).min(WEIGHTINGS.len() - 1)].1,
                    TIME_WEIGHTINGS[pick(FieldId::TimeWeighting).min(TIME_WEIGHTINGS.len() - 1)].1,
                ),
            },
        };
        let name = self.text(FieldId::Name).trim();
        if name.is_empty() {
            return Err("type a name".into());
        }
        Ok(MeasConfig {
            scope: ac2_proto::model::MeasScope::Session,
            name: name.to_owned(),
            kind,
            stimulus: None,
        })
    }
}

/// `inputs` with those of `used` the stream does not capture, named as missing.
pub(super) fn with_inputs(inputs: &[(u16, String)], used: &[u16]) -> Vec<(u16, String)> {
    let mut all = inputs.to_vec();
    for &i in used {
        if !all.iter().any(|(x, _)| *x == i) {
            all.push((i, ac2_scene::meter::not_captured_choice(i)));
        }
    }
    all
}

/// `outputs` with those of `used` the stream no longer has: a measurement's settings stay
/// what they are until the operator changes them.
pub(super) fn with_outputs(outputs: &[(u16, String)], used: &[u16]) -> Vec<(u16, String)> {
    let mut all = outputs.to_vec();
    for &o in used {
        if !all.iter().any(|(x, _)| *x == o) {
            all.push((o, format!("Out {} (not open)", o + 1)));
        }
    }
    all
}

/// The dialog that makes a measurement of kind `k`.
pub(crate) fn form_kind(k: &MeasKind) -> Option<FormKind> {
    Some(match k {
        MeasKind::Transfer { .. } => FormKind::Transfer,
        MeasKind::Spectrum { .. } => FormKind::Spectrum,
        MeasKind::Rta { .. } => FormKind::Rta,
        MeasKind::Spl { .. } => FormKind::Spl,
        MeasKind::Math { .. } => FormKind::Math,
        MeasKind::Sweep { .. } => FormKind::Sweep,
        MeasKind::Dynamics { .. } => FormKind::Dynamics,
        MeasKind::LevelSteps { .. } => FormKind::LevelSteps,
    })
}
