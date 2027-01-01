//! The dialogs' constructors and the `meas.create` / sweep configs they build.

use super::rows::Rows;
use super::*;
use crate::prefs::Remembered;
use ac2_scene::unit_text::{Freq, Time, in_field};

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
            steps: Default::default(),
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

    /// The dialog editing transfer measurement, spectrum or RTA `m` over the stream's
    /// captured `inputs`: a transfer's inputs, name, smoothing, averaging, depth and resolution; a
    /// spectrum's or RTA's input, name, smoothing or bands, range and weighting (a spectrum's FFT size and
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
            MeasKind::Rta { config } => fields.extend(rta_fields(config)),
            _ => {}
        }
        fields.push(f.steps.averaging(averaging));
        f.fields = fields;
        Some(f)
    }

    fn transfer_of(c: &TransferConfig, name: &str, inputs: &[(u16, String)]) -> Self {
        // Inputs the stream no longer captures stay listed, as for a spectrum's.
        let inputs = with_inputs(inputs, &[c.reference_input, c.measurement_input]);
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
        ];
        let mut f = Self::new(FormKind::TransferEdit, fields);
        let settings = f.transfer_fields(c);
        f.fields.extend(settings);
        f
    }

    /// The rows of a transfer dialog under its name, showing `c`.
    fn transfer_fields(&mut self, c: &TransferConfig) -> [Field; 7] {
        let (depth, settle) = match c.depth {
            DepthPolicy::EqualConfidence => (0, Seconds(DepthPolicy::DEFAULT_FAST_LF_S)),
            DepthPolicy::FastLf { max_settle_s } => (1, max_settle_s),
        };
        [
            Field::choice(
                FieldId::Smoothing,
                "Smoothing",
                &SMOOTHING.map(|s| s.0),
                SMOOTHING
                    .iter()
                    .position(|s| s.1 == c.smoothing.map(|s| s.fraction))
                    .unwrap_or(0),
            ),
            smoothing_mode_field(
                c.smoothing
                    .map_or(SmoothingMode::MagnitudePhase, |s| s.mode),
            ),
            self.steps.tf_averaging(c.averaging),
            Field::choice(FieldId::Depth, "Depth", &DEPTH, depth),
            Field::text(
                FieldId::FastLf,
                "Fast LF settle",
                super::typed::time(settle),
                FAST_LF_HINT,
            ),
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
        ]
    }

    /// A transfer's depth as the dialog has it.
    fn depth(&self) -> Result<DepthPolicy, String> {
        if self.choice_index(FieldId::Depth) != Some(1) {
            return Ok(DepthPolicy::EqualConfidence);
        }
        let Time(max_settle_s) = in_field(self.text(FieldId::FastLf), "s")
            .map_err(|e| format!("fast LF settle: {e}"))?;
        if max_settle_s.0 <= 0.0 {
            return Err("fast LF settle: a time of more than 0 s".into());
        }
        Ok(DepthPolicy::FastLf { max_settle_s })
    }

    /// The frequencies an RTA's lowest and highest band hold.
    fn rta_range(&self, open: Option<&OpenStream>) -> Result<(Hz, Hz), String> {
        let Freq(lo) =
            in_field(self.text(FieldId::From), "hz").map_err(|e| format!("from: {e}"))?;
        let Freq(hi) = in_field(self.text(FieldId::To), "hz").map_err(|e| format!("to: {e}"))?;
        if lo.0 >= hi.0 {
            return Err("the lowest band (From) must be below the highest (To)".into());
        }
        // The bands above the rate's limit are left out, as the default 20 kHz is at a low
        // rate; from there up there are none.
        if let Some(limit) = open.map(|o| f64::from(o.sample_rate_hz) / 2.0)
            && lo.0 >= limit
        {
            return Err(format!(
                "the lowest band (From) must be below the rate's limit of {}",
                ac2_scene::format::freq_readout(limit)
            ));
        }
        Ok((lo, hi))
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
        self.steps.clone_from(&settings.steps);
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
            ],
            FormKind::Spectrum => vec![
                input_field,
                name("Spectrum"),
                Field::choice(FieldId::Smoothing, "Smoothing", &SMOOTHING.map(|s| s.0), 0),
            ],
            FormKind::Rta => vec![input_field, name("RTA")],
            FormKind::Spl => vec![
                input_field,
                name("SPL"),
                // Unweighted until the operator picks a weighting.
                weighting_field(Weighting::Z),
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
        if kind == FormKind::Transfer {
            let settings = f.transfer_fields(&TransferConfig::with_inputs(0, 0));
            f.fields.extend(settings);
        }
        if kind == FormKind::Spectrum {
            let d = SpectrumConfig::on_input(0);
            let fft = f.fft_fields(d.resolution, d.window, d.level);
            f.fields.extend(fft);
        }
        if kind == FormKind::Rta {
            let d = RtaConfig::on_input(0, BandFraction::Third);
            f.fields.extend(rta_fields(&d));
        }
        if matches!(kind, FormKind::Spectrum | FormKind::Rta) {
            let a = f.steps.averaging(SpecAveraging::Off);
            f.fields.push(a);
        }
        f
    }

    /// The Resolution field's choice (the default when the dialog has none).
    pub(crate) fn resolution(&self) -> Resolution {
        RESOLUTIONS[self
            .choice_index(FieldId::Resolution)
            .unwrap_or(DEFAULT_RESOLUTION)
            .min(RESOLUTIONS.len() - 1)]
        .1
    }

    /// The Weighting field's choice.
    fn weighting(&self) -> Weighting {
        self.choice_index(FieldId::Weighting)
            .and_then(|i| WEIGHTINGS.get(i))
            .map_or(Weighting::Z, |w| w.1)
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
        let averaging = self.spec_averaging();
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
                // An edit keeps what the dialog does not show (the peak hold).
                let mut config = match base {
                    Some(MeasKind::Transfer { config }) => TransferConfig {
                        reference_input: r,
                        measurement_input: m,
                        ..config.clone()
                    },
                    _ => TransferConfig::with_inputs(r, m),
                };
                config.smoothing = smoothing.map(|f| Smoothing {
                    mode: self.smoothing_mode().unwrap_or(Smoothing::of(f).mode),
                    ..Smoothing::of(f)
                });
                config.averaging = self.tf_averaging().unwrap_or(config.averaging);
                config.depth = self.depth()?;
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
                        // How it is drawn is set on its pane.
                        display: base.display,
                    },
                }
            }
            FormKind::Rta | FormKind::RtaEdit => {
                let input = input(FieldId::Input, "")?;
                let (f_lo, f_hi) = self.rta_range(open)?;
                let fraction = FRACTIONS[pick(FieldId::Fraction).min(FRACTIONS.len() - 1)].1;
                let base = match base {
                    Some(MeasKind::Rta { config }) => config.clone(),
                    _ => RtaConfig::on_input(input, fraction),
                };
                MeasKind::Rta {
                    config: RtaConfig {
                        input,
                        fraction,
                        f_lo,
                        f_hi,
                        weighting: self.weighting(),
                        averaging,
                        ..base
                    },
                }
            }
            FormKind::Spl => MeasKind::Spl {
                config: SplConfig::on_input(
                    input(FieldId::Input, "")?,
                    self.weighting(),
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

/// An RTA dialog's bands, range and weighting, showing `c`.
fn rta_fields(c: &RtaConfig) -> [Field; 4] {
    [
        Field::choice(
            FieldId::Fraction,
            "Bands",
            &FRACTIONS.map(|f| f.0),
            FRACTIONS
                .iter()
                .position(|f| f.1 == c.fraction)
                .unwrap_or(1),
        ),
        Field::text(
            FieldId::From,
            "From",
            super::typed::freq(c.f_lo),
            "the lowest band",
        ),
        Field::text(
            FieldId::To,
            "To",
            super::typed::freq(c.f_hi),
            "the highest band",
        ),
        weighting_field(c.weighting),
    ]
}

/// The frequency weighting choice of an RTA or SPL dialog.
fn weighting_field(w: Weighting) -> Field {
    Field::choice(
        FieldId::Weighting,
        "Weighting",
        &WEIGHTINGS.map(|w| w.0),
        WEIGHTINGS.iter().position(|x| x.1 == w).unwrap_or(0),
    )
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
