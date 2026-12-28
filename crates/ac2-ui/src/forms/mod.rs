//! The new-measurement dialogs: a few fields that build a `meas.create` (a sweep
//! measurement's too: its settings, run later with `sweep.run`), and the dialogs that edit
//! a math trace, a transfer or sweep measurement, a spectrum or an RTA. Inputs and outputs
//! are picked by name from the stream's channels (inputs with their meters in the view), never typed as numbers. Pure
//! data; the reducer routes keys here and the view draws them. Every default is the CLI's
//! (`ac2 meas new`, `ac2 ir capture`), taken from the shared constructors in `ac2-proto`.
//!
//! The audio I/O dialog is [`crate::stream_dialog`]; the rate and buffer parsers it
//! shares live here.

use ac2_proto::model::{
    BandFraction, DepthPolicy, EssSpec, LfHarmonics, LfWindow, MeasConfig, MeasKind, Measurement,
    OpenStream, Operand, Resolution, RtaConfig, Smoothing, SmoothingFraction, SmoothingMode,
    SpecAveraging, SpecLevel, SpecResolution, SpectrumConfig, SplConfig, SweepConfig,
    TimeWeighting, TransferConfig, TransferResolution, Weighting, Window,
};
use ac2_proto::units::{Dbfs, Hz, MeasId, Seconds, TraceId};

mod build;
mod typed;
pub(crate) use build::form_kind;
pub(crate) mod colour;
mod dynamics;
pub(crate) mod filing;
mod level_steps;
mod list;
mod options;
mod rows;
mod steps;
mod sweep;

use options::*;

pub use list::{ChannelList, ListRow, OPEN_KEYS};
pub use options::{
    FAST_LF_HINT, LF_HARMONICS_HINT, RESOLUTION_HINT, SMOOTHING_MODE_HINT, SWEEP_GATE_HINT,
    TF_AVERAGING_HINT, TRANSFER_RESOLUTION_HINT, parse_buffer, parse_rate,
};
pub(crate) use options::{resolution_field, smoothing_mode_field};

/// Which dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormKind {
    Transfer,
    Spectrum,
    Rta,
    Spl,
    /// Sweep measurement (harmonic distortion): created, run later.
    Sweep,
    /// A sweep measurement's settings edited (for its next run).
    SweepEdit,
    /// Dynamics measurement (attack and release with tone bursts): created, run later.
    Dynamics,
    /// A dynamics measurement's settings edited (for its next run).
    DynamicsEdit,
    /// Level-steps measurement (a sine stepped through levels): created, run later.
    LevelSteps,
    /// A level-steps measurement's settings edited (for its next run).
    LevelStepsEdit,
    /// A new math trace ([`crate::math_dialog`]).
    Math,
    /// A math trace edited.
    MathEdit,
    /// A spectrum's settings edited.
    SpectrumEdit,
    /// An RTA's settings edited.
    RtaEdit,
    /// A transfer measurement's settings edited (its averaging restarts).
    TransferEdit,
    /// A stored trace's name and where it is listed ([`filing`]).
    Trace,
    /// A WAV / RF64 file imported as an impulse response ([`crate::ir_import_dialog`]).
    IrImport,
    /// A house tilt target curve ([`crate::target_dialog`]).
    TargetTilt,
    /// A loudness shift target curve ([`crate::target_dialog`]).
    TargetLoudness,
    /// A new Programme pane ([`crate::meter_dialog`]).
    Programme,
}

impl FormKind {
    pub fn title(self) -> &'static str {
        match self {
            FormKind::Transfer => "New transfer measurement",
            FormKind::Spectrum => "New spectrum",
            FormKind::Rta => "New RTA",
            FormKind::Spl => "New SPL meter",
            FormKind::Math => "New math trace (A ÷ × + − ↔ B, or the average of several)",
            FormKind::MathEdit => "Edit math trace",
            FormKind::Sweep => "New sweep measurement (response and harmonic distortion)",
            FormKind::SweepEdit => "Edit sweep measurement (its next run)",
            FormKind::Dynamics => "New dynamics measurement (attack and release with tone bursts)",
            FormKind::DynamicsEdit => "Edit dynamics measurement (its next run)",
            FormKind::LevelSteps => {
                "New level-steps measurement (gain, THD and THD+N against level)"
            }
            FormKind::LevelStepsEdit => "Edit level-steps measurement (its next run)",
            FormKind::SpectrumEdit => "Edit spectrum",
            FormKind::RtaEdit => "Edit RTA",
            FormKind::TransferEdit => "Edit transfer measurement (averaging restarts)",
            FormKind::Trace => "Edit trace",
            FormKind::IrImport => "Import impulse response",
            FormKind::TargetTilt => ac2_scene::target_curve::tilt::TITLE,
            FormKind::TargetLoudness => ac2_scene::target_curve::loudness::TITLE,
            FormKind::Programme => ac2_scene::programme::form::NEW_TITLE,
        }
    }

    /// What Enter does.
    pub fn submit(self) -> &'static str {
        match self {
            FormKind::Sweep => {
                "Enter creates it; nothing plays · Space on its Sweep / distortion pane arms a run, Enter plays it"
            }
            FormKind::Dynamics => {
                "Enter creates it; nothing plays · Space on its Dynamics pane arms a run, Enter plays it"
            }
            FormKind::LevelSteps => {
                "Enter creates it; nothing plays · Space on its Sweep / distortion pane arms a run, Enter plays it"
            }
            FormKind::IrImport => "Enter imports it as a transfer trace",
            FormKind::TargetTilt | FormKind::TargetLoudness => ac2_scene::target_curve::SUBMIT,
            FormKind::Programme => ac2_scene::programme::form::NEW_SUBMIT,
            FormKind::MathEdit
            | FormKind::SweepEdit
            | FormKind::DynamicsEdit
            | FormKind::LevelStepsEdit
            | FormKind::SpectrumEdit
            | FormKind::RtaEdit
            | FormKind::TransferEdit
            | FormKind::Trace => "Enter applies",
            _ => "Enter creates and starts",
        }
    }

    /// What closing the dialog does to the stimulus, for a dialog that arms one (none
    /// does: a sweep measurement is created without arming).
    pub fn close_note(self) -> Option<String> {
        None
    }

    /// The button that does it.
    pub fn verb(self) -> &'static str {
        match self {
            FormKind::Sweep | FormKind::Dynamics | FormKind::LevelSteps => "Create",
            FormKind::IrImport => "Import",
            FormKind::TargetTilt | FormKind::TargetLoudness => "Add",
            FormKind::Programme => "Open",
            FormKind::MathEdit
            | FormKind::SweepEdit
            | FormKind::DynamicsEdit
            | FormKind::LevelStepsEdit
            | FormKind::SpectrumEdit
            | FormKind::RtaEdit
            | FormKind::TransferEdit
            | FormKind::Trace => "Apply",
            _ => "Create and start",
        }
    }
}

/// A field of a dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldId {
    Name,
    Reference,
    Measurement,
    Input,
    Smoothing,
    /// Whether a transfer's smoothing takes the phase too.
    SmoothingMode,
    /// Transfer averaging; spectrum / RTA averaging (on power).
    Averaging,
    Depth,
    /// The longest span a transfer's low stages average over, with fast LF.
    FastLf,
    /// Longest window of a transfer measurement.
    LfWindow,
    Fraction,
    Weighting,
    TimeWeighting,
    /// The output the sweep plays on (the speaker's).
    Output,
    Level,
    From,
    To,
    Duration,
    Repeats,
    /// Silence recorded after each sweep: the room's decay and its noise.
    Tail,
    /// Harmonic windows at a sweep's lowest columns.
    LfHarmonics,
    /// A dynamics programme's carrier frequency.
    Carrier,
    /// Where a dynamics burst starts in the carrier's cycle.
    Onset,
    /// A dynamics programme's rest level.
    Pilot,
    /// A dynamics programme's burst levels.
    Bursts,
    /// A dynamics programme's burst lengths.
    Durations,
    /// A dynamics programme's longest rest.
    RestMax,
    /// A level-steps run's frequencies.
    Frequencies,
    /// How long a level step is read.
    Dwell,
    /// Frequency points per octave of a transfer or sweep curve.
    Resolution,
    /// A spectrum's resolution: one FFT's length, or the multi-resolution bands.
    FftSize,
    /// A spectrum's FFT window.
    Window,
    /// A spectrum's level: tone or density.
    SpecLevel,
    /// Whether this operand is in a math trace's average.
    Member(Operand),
    /// How a math trace's average combines its operands.
    Method,
    /// A math trace's first operand.
    OperandA,
    /// A math trace's operator.
    Operator,
    /// A math trace's second operand.
    OperandB,
    /// The operand whose delay a math trace's sum or average is referred to.
    PhaseRef,
    /// An alignment's overlap band, lower and upper edge.
    AlignFrom,
    AlignTo,
    /// The longest delay an alignment looks at.
    MaxDelay,
    /// The channel of a multi-channel impulse-response file.
    IrChannel,
    /// An imported impulse response's time zero: its peak or the file's start.
    TimeZero,
    /// An imported impulse response's gate after the peak, or a sweep's after the arrival
    /// (`off`: the whole of it).
    Gate,
    /// An imported impulse response's gate before the peak.
    GatePre,
    /// A target tilt's slope in dB per octave.
    Slope,
    /// Where a target tilt is 0 dB.
    Pivot,
    /// A target tilt's LF shelf gain (`off`: none).
    ShelfGain,
    /// Where a target tilt's LF shelf has half its gain.
    ShelfCorner,
    /// A loudness shift's levels: judged at, played at.
    PhonFrom,
    PhonTo,
    /// What a Programme pane meters: one of the stream's pairs, or inputs.
    Metered,
    /// A Programme pane's input row `n` (zero-based) when it meters inputs.
    Bar(u8),
    /// A sweep's measurement input `n` (one-based) after the first, [`FieldId::Measurement`]:
    /// one play records every one into its own trace.
    MoreMeasurement(u8),
    /// A sweep's output `n` (one-based) after the first, [`FieldId::Output`]: one play
    /// drives every one.
    MoreOutput(u8),
    /// A sweep's first crosstalk input: one the operator states no output drives, read re
    /// the measurement input; empty when there is none.
    Crosstalk,
    /// A sweep's crosstalk input `n` (one-based) after the first, [`FieldId::Crosstalk`].
    MoreCrosstalk(u8),
    /// The rig's programme-meter settings ([`ac2_proto::model::LevelsSettings`]).
    Ballistic,
    LoudnessTarget,
    CorrelationWindow,
    OverThreshold,
    CorrelationGate,
    /// A measurement's colour ([`colour`]).
    Colour,
    /// What a trace is listed under ([`filing`]).
    ListedUnder,
    /// The goniometer's fade: this app's (Settings › Display), not the rig's.
    EmberDecay,
    /// How bright a goniometer point lands: this app's too.
    EmberGlow,
}

impl FieldId {
    /// A level something plays at: no dialog remembers one.
    pub(crate) fn is_level(self) -> bool {
        matches!(self, Self::Level | Self::Pilot | Self::Bursts)
    }
}

/// A field's value: typed text, one of a few options (←/→ pick), or an input of the stream
/// by name (←/→ pick; the view shows its meter). ←/→ step through the options in order and
/// stop at the ends.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Text(String),
    Choice {
        options: Vec<String>,
        index: usize,
    },
    /// `channels[index]` is the zero-based device input; `options` their names. `None`:
    /// nothing chosen yet, where guessing could pick the wrong input.
    Channel {
        channels: Vec<u16>,
        options: Vec<String>,
        index: Option<usize>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub id: FieldId,
    pub label: String,
    pub value: Value,
    /// Shown dimmed after the value.
    pub hint: String,
}

impl Field {
    pub(crate) fn text(
        id: FieldId,
        label: &'static str,
        text: impl Into<String>,
        hint: &str,
    ) -> Self {
        Self {
            id,
            label: label.into(),
            value: Value::Text(text.into()),
            hint: hint.into(),
        }
    }

    pub(crate) fn choice(
        id: FieldId,
        label: impl Into<String>,
        options: &[&str],
        index: usize,
    ) -> Self {
        Self {
            id,
            label: label.into(),
            value: Value::Choice {
                options: options.iter().map(|s| (*s).to_owned()).collect(),
                index,
            },
            hint: String::new(),
        }
    }

    pub(crate) fn channel(
        id: FieldId,
        label: &'static str,
        inputs: &[(u16, String)],
        pick: Option<u16>,
        hint: &str,
    ) -> Self {
        let index = pick.map(|p| inputs.iter().position(|(c, _)| *c == p).unwrap_or(0));
        Self {
            id,
            label: label.into(),
            value: Value::Channel {
                channels: inputs.iter().map(|(c, _)| *c).collect(),
                options: inputs.iter().map(|(_, n)| n.clone()).collect(),
                index,
            },
            hint: hint.into(),
        }
    }

    /// The value as shown.
    pub fn display(&self) -> String {
        match &self.value {
            Value::Text(t) => t.clone(),
            Value::Choice { options, index } => options.get(*index).cloned().unwrap_or_default(),
            Value::Channel {
                options,
                index: Some(i),
                ..
            } => options.get(*i).cloned().unwrap_or_default(),
            Value::Channel { index: None, .. } => match self.id {
                FieldId::Bar(n) if n > 0 => ac2_scene::programme::form::NO_BAR.to_owned(),
                FieldId::MoreMeasurement(_)
                | FieldId::MoreOutput(_)
                | FieldId::Crosstalk
                | FieldId::MoreCrosstalk(_) => rows::NONE.to_owned(),
                _ => format!("choose the {}", self.label.to_lowercase()),
            },
        }
    }

    /// The input a channel field has picked.
    pub fn channel_value(&self) -> Option<u16> {
        match &self.value {
            Value::Channel {
                channels,
                index: Some(i),
                ..
            } => channels.get(*i).copied(),
            _ => None,
        }
    }
}

/// An open dialog.
#[derive(Clone, Debug, PartialEq)]
pub struct Form {
    pub kind: FormKind,
    pub fields: Vec<Field>,
    pub focus: usize,
    /// Why the last Enter was refused.
    pub error: Option<String>,
    /// The focused text field's whole text is selected: typing replaces it, Backspace
    /// clears it. A text field is selected when it gets the focus, and by Ctrl+A.
    pub selected: bool,
    /// The math trace dialog's own state ([`crate::math_dialog`]).
    pub math: Option<Box<crate::math_dialog::MathForm>>,
    /// The sweep measurement this dialog edits.
    pub sweep_edit: Option<MeasId>,
    /// The transfer, spectrum, RTA or sweep this dialog edits: what the fields don't show stays its own.
    pub meas_edit: Option<Box<Measurement>>,
    /// The colour row's choices.
    pub(crate) colour: Option<colour::ColourRow>,
    /// The listed-under row's choices.
    pub(crate) filing: Option<filing::Filing>,
    /// The stored trace this dialog edits.
    trace_edit: Option<TraceId>,
    /// The file the impulse-response import dialog reads.
    pub ir_import: Option<Box<crate::ir_import_dialog::IrTarget>>,
    /// The programme meter dialog's own state ([`crate::meter_dialog`]).
    pub meter: Option<Box<crate::meter_dialog::MeterForm>>,
    /// The open list of the focused channel field ([`list`]).
    pub list: Option<list::ChannelList>,
    /// A heading drawn above the field it names.
    pub headings: Vec<(FieldId, String)>,
    /// The stepped fields' values, one per option.
    steps: steps::Steps,
    /// The open stream's sample rate and device period: what the FFT size field's hint is
    /// stated at.
    stream: Option<(u32, u32)>,
    /// A new transfer's proposed name, made again from its measurement input at each pick
    /// until the operator types in the Name field.
    name_proposal: Option<Box<NameProposal>>,
    /// Whose the outputs of a new measurement are ([`Form::play_reference`]).
    outputs_by: rows::OutputsBy,
}

/// What a new transfer's name is proposed from: the stream's inputs by name, the names
/// already taken, and its number among the transfers.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct NameProposal {
    pub labels: Vec<(u16, String)>,
    pub taken: Vec<String>,
    pub n: usize,
}

impl Form {
    pub(crate) fn field(&self, id: FieldId) -> Option<&Field> {
        self.fields.iter().find(|f| f.id == id)
    }

    fn field_mut(&mut self, id: FieldId) -> Option<&mut Field> {
        self.fields.iter_mut().find(|f| f.id == id)
    }

    /// The text of field `id` ("" when it is not a text field).
    pub fn text(&self, id: FieldId) -> &str {
        match self.field(id).map(|f| &f.value) {
            Some(Value::Text(t)) => t,
            _ => "",
        }
    }

    /// The input a channel field has picked.
    pub fn channel(&self, id: FieldId) -> Option<u16> {
        self.field(id).and_then(Field::channel_value)
    }

    /// The Smoothing mode field's choice; `None` when the dialog has none.
    pub(crate) fn smoothing_mode(&self) -> Option<SmoothingMode> {
        self.choice_index(FieldId::SmoothingMode)
            .and_then(|i| SMOOTHING_MODES.get(i))
            .map(|m| m.1)
    }

    pub(crate) fn choice_index(&self, id: FieldId) -> Option<usize> {
        match self.field(id).map(|f| &f.value) {
            Some(Value::Choice { options, index }) if *index < options.len() => Some(*index),
            _ => None,
        }
    }

    /// Replaces the text of field `id` (tests, prefills).
    pub fn set_text(&mut self, id: FieldId, text: &str) {
        if let Some(Value::Text(t)) = self.field_mut(id).map(|f| &mut f.value) {
            *t = text.to_owned();
        }
    }

    /// Picks input `channel` in channel field `id`; false when the field does not list it.
    pub fn set_channel(&mut self, id: FieldId, channel: u16) -> bool {
        if let Some(Value::Channel {
            channels, index, ..
        }) = self.field_mut(id).map(|f| &mut f.value)
            && let Some(i) = channels.iter().position(|c| *c == channel)
        {
            *index = Some(i);
            return true;
        }
        false
    }

    /// Moves the focus by `d` fields, wrapping.
    pub fn move_focus(&mut self, d: i32) {
        let n = self.fields.len() as i32;
        if n > 0 {
            self.focus_field((self.focus as i32 + d).rem_euclid(n) as usize);
        }
    }

    /// Focuses field `i`; a text field arrives with its text selected, so typing replaces a
    /// default instead of appending to it.
    pub fn focus_field(&mut self, i: usize) {
        if i < self.fields.len() && i != self.focus {
            self.list = None;
            self.focus = i;
            self.select_all();
        }
    }

    /// The footer's key cue: only the keys that do something in this form, so a dialog of
    /// plain values never promises ←→ or an input list it does not have.
    pub fn keys_hint(&self) -> String {
        if self.list.is_some() {
            return list::OPEN_KEYS.to_owned();
        }
        let mut parts = vec![self.kind.submit().to_string()];
        if self.fields.len() > 1 {
            parts.push("↑↓ field".into());
        }
        let channel = self
            .fields
            .iter()
            .any(|f| matches!(f.value, Value::Channel { .. }));
        let choice = self
            .fields
            .iter()
            .any(|f| matches!(f.value, Value::Choice { .. }));
        if channel {
            parts.push("←→ choose".into());
            // Space lists only on a channel field: elsewhere the cue would promise nothing.
            if self
                .channel_options(self.focus)
                .is_some_and(|o| !o.is_empty())
            {
                parts.push(list::KEYS.into());
            }
        } else if choice {
            parts.push("←→ choose".into());
        }
        parts.push("Esc closes".into());
        parts.join(" · ")
    }

    /// The inputs whose meters are drawn beside field `i`: a channel field's input (an
    /// output has none), both sides of a pair the programme meter picks.
    pub fn field_meters(&self, i: usize) -> Vec<u16> {
        let Some(f) = self.fields.get(i) else {
            return Vec::new();
        };
        if let Some(m) = self.meter.as_ref().filter(|_| f.id == FieldId::Metered) {
            return m.pair_of(f).map_or_else(Vec::new, |(l, r)| vec![l, r]);
        }
        f.channel_value()
            .filter(|_| !matches!(f.id, FieldId::Output | FieldId::MoreOutput(_)))
            .into_iter()
            .collect()
    }

    /// The heading drawn above field `id`, if any.
    pub fn heading(&self, id: FieldId) -> Option<&str> {
        self.headings
            .iter()
            .find(|(f, _)| *f == id)
            .map(|(_, h)| h.as_str())
    }

    /// Ctrl+A: selects the focused text field's text.
    pub fn select_all(&mut self) {
        self.selected = matches!(
            self.fields.get(self.focus).map(|f| &f.value),
            Some(Value::Text(_))
        );
    }

    /// What follows a new pick on the focused choice or channel field: the parts of the
    /// dialog that depend on it are laid out again.
    pub(super) fn picked(&mut self) {
        self.error = None;
        if self.math.is_some() {
            self.math_changed();
        }
        self.reference_moved();
        crate::ir_import_dialog::rehint(self, self.focus);
        self.name_again();
    }

    /// Proposes a new transfer's name from `p`, and again at each pick until the Name
    /// field is typed in.
    pub(crate) fn propose_transfer_name(&mut self, p: NameProposal) {
        self.name_proposal = Some(Box::new(p));
        self.name_again();
    }

    fn name_again(&mut self) {
        let Some(p) = &self.name_proposal else {
            return;
        };
        let mic = self.channel(FieldId::Measurement).and_then(|c| {
            p.labels
                .iter()
                .find(|(ch, _)| *ch == c)
                .map(|(_, l)| l.as_str())
        });
        let taken: Vec<&str> = p.taken.iter().map(String::as_str).collect();
        let name = ac2_scene::new_meas::transfer_name(mic, &taken, p.n);
        self.set_text(FieldId::Name, &name);
    }

    /// The operator's own text in the focused field: a proposed name stops following.
    fn typed_in(&mut self) {
        if self.fields.get(self.focus).map(|f| f.id) == Some(FieldId::Name) {
            self.name_proposal = None;
        }
    }

    /// ←/→ on the focused choice or channel: the next or previous option, stopping at the
    /// ends. An unchosen channel takes the first option on →, the last on ←.
    pub fn cycle(&mut self, d: i32) {
        self.cycle_in(d, None);
    }

    /// [`Form::cycle`], with an output field stepping only over `playable` outputs (those
    /// the stream connected to the device at open, `None`: every output). An output that
    /// reaches nothing would play unheard, so a step never lands there; the list still
    /// offers it.
    pub fn cycle_in(&mut self, d: i32, playable: Option<&[u16]>) {
        self.list = None;
        if crate::meter_dialog::cycle(self, d) || self.cycle_row(d, playable) {
            return;
        }
        let Some(f) = self.fields.get_mut(self.focus) else {
            return;
        };
        let step = |i: usize, n: usize| (i as i64 + i64::from(d)).clamp(0, n as i64 - 1) as usize;
        let output = list::is_output(f.id);
        match &mut f.value {
            Value::Text(_) => return,
            Value::Choice { options, index } => {
                if options.is_empty() {
                    return;
                }
                *index = step(*index, options.len());
            }
            Value::Channel {
                options,
                channels,
                index,
            } => {
                let at: Vec<usize> = (0..options.len())
                    .filter(|&i| {
                        Some(i) == *index
                            || !output
                            || playable
                                .is_none_or(|p| channels.get(i).is_some_and(|c| p.contains(c)))
                    })
                    .collect();
                let n = at.len();
                if n == 0 {
                    return;
                }
                let to = match index.and_then(|i| at.iter().position(|x| *x == i)) {
                    None if d < 0 => n - 1,
                    None => 0,
                    Some(i) => step(i, n),
                };
                *index = Some(at[to]);
            }
        }
        self.picked();
        if let Some((i, r)) = self
            .choice_index(FieldId::FftSize)
            .and_then(|i| spec_resolutions().get(i).map(|r| (i, *r)))
            && self.fields[self.focus].id == FieldId::FftSize
        {
            // The option before this step (← / → move one option).
            let before = usize::try_from(i as i64 - i64::from(d))
                .ok()
                .and_then(|j| spec_resolutions().get(j).copied());
            self.fields[self.focus].hint = self.fft_hint(r);
            // Between one FFT and the multi-resolution bands the level follows the new
            // resolution's default (`SpecLevel::default_for`), as `ac2 meas set` does;
            // the operator can still pick the other one after.
            let level = SpecLevel::default_for(r);
            if let Some(f) = self.fields.iter_mut().find(|f| f.id == FieldId::SpecLevel)
                && let Value::Choice { index, .. } = &mut f.value
            {
                let was = SPEC_LEVELS.get(*index).map(|l| l.1);
                let kind_changed = matches!(
                    (before, r),
                    (
                        Some(SpecResolution::Fixed { .. }),
                        SpecResolution::Multi { .. }
                    ) | (
                        Some(SpecResolution::Multi { .. }),
                        SpecResolution::Fixed { .. }
                    )
                );
                if kind_changed && was != Some(level) {
                    *index = SPEC_LEVELS.iter().position(|l| l.1 == level).unwrap_or(0);
                    f.hint = spec_level_hint(level).to_owned();
                }
            }
        }
        if self.fields[self.focus].id == FieldId::SpecLevel {
            let level = self.spec_level();
            self.fields[self.focus].hint = spec_level_hint(level).to_owned();
        }
    }

    /// Typed text into the focused text field; replaces a selected text.
    pub fn type_text(&mut self, s: &str) {
        let selected = std::mem::take(&mut self.selected);
        if let Some(Field {
            value: Value::Text(t),
            ..
        }) = self.fields.get_mut(self.focus)
        {
            if selected {
                t.clear();
            }
            t.push_str(s);
            self.error = None;
            self.typed_in();
        }
    }

    /// Deletes the last character, or the selected text.
    pub fn backspace(&mut self) {
        let selected = std::mem::take(&mut self.selected);
        if let Some(Field {
            value: Value::Text(t),
            ..
        }) = self.fields.get_mut(self.focus)
        {
            if selected {
                t.clear();
            } else {
                t.pop();
            }
            self.error = None;
            self.typed_in();
        }
    }
}

#[cfg(test)]
mod tests;
