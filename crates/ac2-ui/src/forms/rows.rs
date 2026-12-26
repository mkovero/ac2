//! The rows of a sweep or dynamics dialog that pick several channels: its measurement inputs
//! (the first on [`FieldId::Measurement`], each further one on a [`FieldId::MoreMeasurement`]
//! row), a sweep's crosstalk inputs ([`FieldId::Crosstalk`], [`FieldId::MoreCrosstalk`]) and
//! the outputs it plays on ([`FieldId::Output`], [`FieldId::MoreOutput`]). After the last
//! pick of each comes one empty row, to add the next in. The second input and the second
//! output are always there, empty or not; the rows after them come and go with the picks,
//! so they sit below every row that is always there, set by set: a pick shifts none of
//! those. One play drives every output and
//! records every input, each measurement input into its own trace and each crosstalk input
//! as a curve on the measurement input's.

use ac2_proto::model::{DynamicsConfig, LevelStepsConfig, OpenStream, SweepConfig};

use super::{Field, FieldId, Form, FormKind, Value};

/// An extra row that names no channel.
pub(crate) const NONE: &str = "none";

/// What a crosstalk row is for.
pub(crate) const CROSSTALK_HINT: &str = "an undriven input, read re the measurement";

/// One set of rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Rows {
    Measurement,
    Crosstalk,
    Output,
}

impl Rows {
    /// The set field `id` is a row of.
    pub(super) fn of(id: FieldId) -> Option<Self> {
        match id {
            FieldId::Measurement | FieldId::MoreMeasurement(_) => Some(Self::Measurement),
            FieldId::Crosstalk | FieldId::MoreCrosstalk(_) => Some(Self::Crosstalk),
            FieldId::Output | FieldId::MoreOutput(_) => Some(Self::Output),
            _ => None,
        }
    }

    fn first(self) -> FieldId {
        match self {
            Self::Measurement => FieldId::Measurement,
            Self::Crosstalk => FieldId::Crosstalk,
            Self::Output => FieldId::Output,
        }
    }

    fn more(self, n: u8) -> FieldId {
        match self {
            Self::Measurement => FieldId::MoreMeasurement(n),
            Self::Crosstalk => FieldId::MoreCrosstalk(n),
            Self::Output => FieldId::MoreOutput(n),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Measurement => "Measurement",
            Self::Crosstalk => "Crosstalk",
            Self::Output => "Output",
        }
    }

    fn more_hint(self) -> &'static str {
        match self {
            Self::Measurement => {
                "another mic the same play records (its own trace); none: not used"
            }
            Self::Crosstalk => CROSSTALK_HINT,
            Self::Output => "another output the same play drives; none: not used",
        }
    }

    /// A set whose first row may name nothing: a sweep needs no crosstalk input.
    fn optional(self) -> bool {
        self == Self::Crosstalk
    }

    /// The second row is always there, empty or not, on a stream of `channels`: whenever it
    /// could be used. A second input needs a third channel, as the reference takes one.
    fn second(self, channels: usize) -> bool {
        match self {
            Self::Measurement => channels > 2,
            Self::Crosstalk => false,
            Self::Output => channels > 1,
        }
    }

    /// Where a further row sits: 0 above, the rows always there; then the ones that come and
    /// go, set by set.
    fn place(id: FieldId) -> (u8, Option<Self>) {
        match id {
            FieldId::MoreMeasurement(2) | FieldId::MoreOutput(2) => (1, Self::of(id)),
            FieldId::MoreMeasurement(_) | FieldId::MoreCrosstalk(_) | FieldId::MoreOutput(_) => {
                (2, Self::of(id))
            }
            _ => (0, None),
        }
    }

    /// Most rows: a sweep takes no more measurement inputs than this; the outputs are
    /// bounded by the session's own.
    fn max(self) -> usize {
        match self {
            Self::Measurement | Self::Crosstalk => SweepConfig::MAX_INPUTS,
            Self::Output => usize::MAX,
        }
    }
}

/// Whose the outputs of a new measurement's dialog are.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) enum OutputsBy {
    /// The dialog's own: its default, the last used, or picked by the operator before an own
    /// output became the reference.
    #[default]
    Dialog,
    /// The reference's: exactly the own output it records. `before` are those it replaced.
    Reference { before: Vec<u16> },
    /// The operator's, picked while an own output is the reference.
    Operator,
}

/// The outputs a new measurement plays on once its reference records the own output `own`
/// (`None`: an input), from those it has `now` and whose they are. On another output than
/// its own the reference would record silence, so it plays on exactly that one, and on the
/// outputs from before when the reference is an input again. What the operator picks after
/// the reference stands, whatever the reference is changed to.
fn outputs_for(own: Option<u16>, now: Vec<u16>, by: OutputsBy) -> (Vec<u16>, OutputsBy) {
    match (own, by) {
        (Some(n), OutputsBy::Dialog) => (vec![n], OutputsBy::Reference { before: now }),
        (Some(n), by @ OutputsBy::Reference { .. }) => (vec![n], by),
        (Some(_), OutputsBy::Operator) => (now, OutputsBy::Operator),
        (None, OutputsBy::Reference { before }) => (before, OutputsBy::Dialog),
        (None, OutputsBy::Dialog | OutputsBy::Operator) => (now, OutputsBy::Dialog),
    }
}

impl Form {
    /// The dialogs with rows; a transfer measurement's Measurement field is a single pick.
    fn has_rows(&self) -> bool {
        matches!(
            self.kind,
            FormKind::Sweep
                | FormKind::SweepEdit
                | FormKind::Dynamics
                | FormKind::DynamicsEdit
                | FormKind::LevelSteps
                | FormKind::LevelStepsEdit
        )
    }

    /// What each row of `set` names, in row order.
    fn rows(&self, set: Rows) -> Vec<Option<u16>> {
        self.fields
            .iter()
            .filter(|f| Rows::of(f.id) == Some(set))
            .map(Field::channel_value)
            .collect()
    }

    /// Every measurement input the dialog has picked, in row order.
    pub fn sweep_inputs(&self) -> Vec<u16> {
        self.rows(Rows::Measurement).into_iter().flatten().collect()
    }

    /// Every crosstalk input the dialog has picked, in row order.
    pub fn sweep_crosstalk(&self) -> Vec<u16> {
        self.rows(Rows::Crosstalk).into_iter().flatten().collect()
    }

    /// Every output the dialog plays on, in row order.
    pub fn sweep_outputs(&self) -> Vec<u16> {
        self.rows(Rows::Output).into_iter().flatten().collect()
    }

    /// Lays the measurement rows out for `picks` (the first on the Measurement row).
    pub(crate) fn set_sweep_inputs(&mut self, picks: &[u16]) {
        self.set_rows(Rows::Measurement, picks);
    }

    /// Lays the crosstalk rows out for `picks` (the first on the Crosstalk row, empty when
    /// there are none).
    pub(crate) fn set_sweep_crosstalk(&mut self, picks: &[u16]) {
        self.set_rows(Rows::Crosstalk, picks);
    }

    /// Lays the output rows out for `picks` (the first on the Output row).
    pub(crate) fn set_sweep_outputs(&mut self, picks: &[u16]) {
        self.set_rows(Rows::Output, picks);
    }

    /// The inputs as `from` picks them, one that is missing now among them.
    pub(super) fn take_inputs(&mut self, from: &Self) {
        self.take_fields(from, |id| {
            matches!(id, FieldId::Reference | FieldId::Input)
                || matches!(Rows::of(id), Some(Rows::Measurement | Rows::Crosstalk))
        });
        if self.has_rows() {
            self.set_sweep_inputs(&from.sweep_inputs());
            self.set_sweep_crosstalk(&from.sweep_crosstalk());
        }
    }

    /// The outputs as `from` picks them, one that is missing now among them.
    pub(super) fn take_outputs(&mut self, from: &Self) {
        if self.has_rows() {
            self.take_fields(from, |id| Rows::of(id) == Some(Rows::Output));
            self.set_sweep_outputs(&from.sweep_outputs());
        }
    }

    /// Input `c` as the dialog names it (`In 3`, `out 5` when the dialog does not list it).
    pub(super) fn input_name(&self, c: u16) -> String {
        match self.field(FieldId::Reference).map(|f| &f.value) {
            Some(Value::Channel {
                channels, options, ..
            }) => channels
                .iter()
                .position(|x| *x == c)
                .and_then(|at| options.get(at).cloned()),
            _ => None,
        }
        .unwrap_or_else(|| ac2_scene::meter::unlisted_name(c))
    }

    /// The inputs no row of `set` may name: a sweep divides each measurement by its
    /// reference, and a crosstalk input is neither of those.
    fn barred(&self, set: Rows) -> Vec<u16> {
        let reference = self.channel(FieldId::Reference);
        match set {
            Rows::Measurement => reference.into_iter().collect(),
            Rows::Crosstalk => reference.into_iter().chain(self.sweep_inputs()).collect(),
            Rows::Output => Vec::new(),
        }
    }

    /// Lays the rows of `set` out for `picks`: the first on the set's own field, one row per
    /// further pick, then one empty row while another channel could still be added (the
    /// second row stays without one), these where [`Rows::place`] says. The focus stays on
    /// the field it was on.
    fn set_rows(&mut self, set: Rows, picks: &[u16]) {
        let Some(at) = self.fields.iter().position(|f| f.id == set.first()) else {
            return;
        };
        let focused = self.fields.get(self.focus).map(|f| f.id);
        let (channels, options) = match &mut self.fields[at].value {
            Value::Channel {
                channels,
                options,
                index,
            } => {
                let first = picks
                    .first()
                    .and_then(|p| channels.iter().position(|c| c == p));
                *index = if set.optional() {
                    first
                } else {
                    first.or(*index)
                };
                (channels.clone(), options.clone())
            }
            _ => return,
        };
        let all: Vec<(u16, String)> = channels.into_iter().zip(options).collect();
        self.fields
            .retain(|f| f.id == set.first() || Rows::of(f.id) != Some(set));
        let mut rows: Vec<Option<u16>> = picks.iter().skip(1).copied().map(Some).collect();
        // An empty row only while a channel is left to add.
        let barred = self.barred(set);
        let left = all
            .iter()
            .any(|(c, _)| !picks.contains(c) && !barred.contains(c));
        let more = !picks.is_empty() && picks.len() < set.max() && left;
        let empty = match rows.is_empty() && !set.optional() {
            true => set.second(all.len()),
            false => more,
        };
        if empty {
            rows.push(None);
        }
        for (i, r) in rows.into_iter().enumerate() {
            let n = u8::try_from(i + 2).unwrap_or(u8::MAX);
            let mut f = Field::channel(set.more(n), "", &all, r, set.more_hint());
            f.label = format!("{} {n}", set.label());
            self.fields.push(f);
        }
        self.fields.sort_by_key(|f| Rows::place(f.id));
        if let Some(id) = focused {
            self.focus = self
                .fields
                .iter()
                .position(|f| f.id == id)
                .unwrap_or(at.min(self.fields.len().saturating_sub(1)));
        }
    }

    /// The output row becomes the first of the default outputs (`stimulus`: the S
    /// marks of Inputs & outputs) the session has, so a new measurement plays where the I/O
    /// settings say. Only that one: a further output would play the same signal unseen, so
    /// further outputs are the operator's picks, the loopback's among them (without it
    /// [`Form::play_outputs`] says what to add). With no stimulus output the session has,
    /// the rows stay as they are.
    pub fn play_on(mut self, stimulus: &[u16]) -> Self {
        let offered: Vec<u16> = match self.field(FieldId::Output).map(|f| &f.value) {
            Some(Value::Channel { channels, .. }) => channels.clone(),
            _ => return self,
        };
        let Some(first) = stimulus.iter().find(|o| offered.contains(o)) else {
            return self;
        };
        self.set_sweep_outputs(&[*first]);
        self
    }

    /// The measured inputs become the default ones (`marked`, ascending: the I marks of
    /// Settings › Audio I/O): the lowest in a dialog that measures one, else all of them up
    /// to the most a run of the kind records. The dialog's reference is never among them;
    /// with no other marked the inputs stay as they are.
    pub(crate) fn measure_on(&mut self, marked: &[u16]) {
        let reference = self.channel(FieldId::Reference);
        let mut picks: Vec<u16> = (marked.iter().copied())
            .filter(|c| Some(*c) != reference)
            .collect();
        let Some(&first) = picks.first() else {
            return;
        };
        if !self.has_rows() {
            self.set_channel(FieldId::Measurement, first);
            self.set_channel(FieldId::Input, first);
            return;
        }
        picks.truncate(match self.kind {
            FormKind::Dynamics => DynamicsConfig::MAX_INPUTS,
            FormKind::LevelSteps => LevelStepsConfig::MAX_INPUTS,
            _ => Rows::Measurement.max(),
        });
        self.set_sweep_inputs(&picks);
        // Crosstalk is read against exactly one measured input, and is none itself.
        if self.kind == FormKind::Sweep {
            let mut crosstalk = self.sweep_crosstalk();
            crosstalk.retain(|c| picks == [first] && *c != first);
            self.set_sweep_crosstalk(&crosstalk);
        }
    }

    /// The reference is an own output, and the only one played on.
    pub(super) fn plays_only_its_reference(&self) -> bool {
        self.channel(FieldId::Reference)
            .and_then(ac2_proto::model::output_source)
            .is_some_and(|n| self.sweep_outputs() == [n])
    }

    /// A new measurement's outputs follow its reference ([`outputs_for`]); one that exists
    /// keeps its own.
    pub fn play_reference(&mut self) {
        if !self.has_rows() || self.sweep_edit.is_some() {
            return;
        }
        let own = self
            .channel(FieldId::Reference)
            .and_then(ac2_proto::model::output_source)
            .filter(|n| {
                matches!(self.field(FieldId::Output).map(|f| &f.value),
                    Some(Value::Channel { channels, .. }) if channels.contains(n))
            });
        let now = self.sweep_outputs();
        let (outputs, picked) = outputs_for(own, now.clone(), std::mem::take(&mut self.outputs_by));
        self.outputs_by = picked;
        if outputs != now {
            self.set_sweep_outputs(&outputs);
        }
    }

    /// The outputs the dialog's measurement plays on, or why it cannot play: none picked,
    /// or the reference is the loopback's input and the loopback's output is not one of
    /// them (the division by a silent reference gives nothing).
    pub(super) fn play_outputs(&self, open: Option<&OpenStream>) -> Result<Vec<u16>, String> {
        let outputs = self.sweep_outputs();
        if outputs.is_empty() {
            return Err("no output to play on".into());
        }
        // An edited measurement may keep an output the stream does not have now.
        if self.sweep_edit.is_none()
            && let Some(o) = open
            && let Some(c) = outputs.iter().find(|c| **c >= o.config.output_channels)
        {
            return Err(format!(
                "out {} is not open: pick another output, or reopen the audio I/O with it",
                c + 1
            ));
        }
        if let Some(l) = open.and_then(|o| o.config.loopback)
            && self.channel(FieldId::Reference) == Some(l.input)
            && !outputs.contains(&l.output)
        {
            let name = |id: FieldId, c: u16| {
                self.channel_options(self.fields.iter().position(|f| f.id == id)?)?
                    .into_iter()
                    .find(|(x, _)| *x == Some(c))
                    .map(|(_, n)| n)
            };
            let reference = self
                .field(FieldId::Reference)
                .map(Field::display)
                .unwrap_or_default();
            let output = name(FieldId::Output, l.output)
                .unwrap_or_else(|| format!("output {}", l.output + 1));
            return Err(format!(
                "the reference, {reference}, records {output}: add {output} to the outputs \
                 (the empty Output row), or pick another reference"
            ));
        }
        Ok(outputs)
    }

    /// Whether the stream captures every input a new dialog names, or which it does not. An
    /// edited measurement may keep one that is missing now.
    pub(super) fn new_inputs_captured(&self, open: &OpenStream) -> Result<(), String> {
        if self.sweep_edit.is_some() {
            return Ok(());
        }
        let reference = self.channel(FieldId::Reference).map(|c| ("reference", c));
        let measured = self.sweep_inputs().into_iter().map(|c| ("measurement", c));
        match reference
            .into_iter()
            .chain(measured)
            .find(|(_, c)| !open.config.input_channels.contains(c))
        {
            Some((role, c)) => Err(super::build::not_captured(open, role, c)),
            None => Ok(()),
        }
    }

    /// The reference changed: the measurement rows offer one more or one fewer input.
    pub(super) fn reference_moved(&mut self) {
        if self.has_rows() && self.fields.get(self.focus).map(|f| f.id) == Some(FieldId::Reference)
        {
            let picks = self.sweep_inputs();
            self.set_sweep_inputs(&picks);
            let crosstalk = self.sweep_crosstalk();
            self.set_sweep_crosstalk(&crosstalk);
            self.play_reference();
        }
    }

    /// What row field `i` can name, in order: the first row of a set every channel, a
    /// further row (and a crosstalk row) `None` (not used) and every channel, each without
    /// the channels another row of the set names and without those the set bars. `None`
    /// when field `i` is not a row.
    pub(super) fn row_options(&self, i: usize) -> Option<Vec<Option<u16>>> {
        if !self.has_rows() {
            return None;
        }
        let f = self.fields.get(i)?;
        let set = Rows::of(f.id)?;
        let Value::Channel { channels, .. } = &f.value else {
            return None;
        };
        let row = self.row_of(i, set)?;
        // Every output stays listed on every row: one picked on another row moves here
        // ([`Form::set_row`]), so no output of the stream is out of reach.
        let taken: Vec<u16> = self
            .rows(set)
            .iter()
            .enumerate()
            .filter(|(r, _)| *r != row && set != Rows::Output)
            .filter_map(|(_, c)| *c)
            .chain(self.barred(set))
            .collect();
        Some(
            (row > 0 || set.optional())
                .then_some(None)
                .into_iter()
                .chain(
                    channels
                        .iter()
                        .filter(|c| !taken.contains(c))
                        .map(|c| Some(*c)),
                )
                .collect(),
        )
    }

    /// The output row other than field `i` that plays on output `c`, by its label; `None`
    /// when none does or field `i` is no output row.
    pub(super) fn other_output_row(&self, i: usize, c: u16) -> Option<&str> {
        self.row_of(i, Rows::Output).filter(|_| self.has_rows())?;
        self.fields
            .iter()
            .enumerate()
            .filter(|(k, f)| *k != i && Rows::of(f.id) == Some(Rows::Output))
            .find(|(_, f)| f.channel_value() == Some(c))
            .map(|(_, f)| f.label.as_str())
    }

    /// Output `c` picked on field `i` as [`Form::set_channel_at`] does, and what moved for
    /// it when another row played on it: `Out 6 moved from Output 2 to Output; Out 5 is on
    /// Output 2 now`; on an empty row the output may stay where it was: `Out 6 is already on
    /// Output`. `None` when no other row plays on it.
    pub(super) fn move_output(&mut self, i: usize, c: u16) -> Option<String> {
        let from = self.other_output_row(i, c)?.to_owned();
        let given = self.fields.get(i)?.channel_value();
        self.set_channel_at(i, Some(c));
        let at = |c: u16| {
            self.fields
                .iter()
                .find(|f| Rows::of(f.id) == Some(Rows::Output) && f.channel_value() == Some(c))
        };
        let to = at(c)?;
        if to.label == from {
            return Some(format!("{} is already on {from}", to.display()));
        }
        let mut s = format!("{} moved from {from} to {}", to.display(), to.label);
        if let Some(g) = given.and_then(at) {
            s.push_str(&format!("; {} is on {} now", g.display(), g.label));
        }
        Some(s)
    }

    /// Which row of `set` field `i` is.
    fn row_of(&self, i: usize, set: Rows) -> Option<usize> {
        let id = self.fields.get(i)?.id;
        self.fields
            .iter()
            .filter(|f| Rows::of(f.id) == Some(set))
            .position(|f| f.id == id)
    }

    /// Row field `i` names `to`; the set's rows are then laid out again. False when field
    /// `i` is not a row.
    pub(super) fn set_row(&mut self, i: usize, to: Option<u16>) -> bool {
        let Some(set) = self
            .fields
            .get(i)
            .and_then(|f| Rows::of(f.id))
            .filter(|_| self.has_rows())
        else {
            return false;
        };
        let Some(row) = self.row_of(i, set) else {
            return false;
        };
        if set == Rows::Output && matches!(self.outputs_by, OutputsBy::Reference { .. }) {
            self.outputs_by = OutputsBy::Operator;
        }
        let mut picks = self.rows(set);
        // An output picked that another row plays on moves here: that row takes this one's
        // output, or drops out.
        if set == Rows::Output
            && let Some(c) = to
            && let Some(other) = (0..picks.len()).find(|r| *r != row && picks[*r] == Some(c))
        {
            picks[other] = picks[row];
            picks[row] = to;
            let picks: Vec<u16> = picks.into_iter().flatten().collect();
            self.set_rows(set, &picks);
            self.error = None;
            return true;
        }
        picks[row] = to;
        // The rows close up: a pick on a further row while the first names nothing is the
        // first.
        let picks: Vec<u16> = picks.into_iter().flatten().collect();
        self.set_rows(set, &picks);
        if set == Rows::Measurement {
            // The crosstalk rows offer one input fewer or more.
            let crosstalk = self.sweep_crosstalk();
            self.set_sweep_crosstalk(&crosstalk);
        }
        self.error = None;
        true
    }

    /// ←/→ on a row: the next or previous of what it can name, stopping at the ends; an
    /// output row steps only over `playable` outputs ([`Form::cycle_in`]). False for any
    /// other field.
    pub(super) fn cycle_row(&mut self, d: i32, playable: Option<&[u16]>) -> bool {
        let i = self.focus;
        let Some(mut opts) = self.row_options(i) else {
            return false;
        };
        let cur = self.fields[i].channel_value();
        // A step lands on no output another row plays on: the list offers those, to move.
        if let (Some(set @ Rows::Output), Some(row)) =
            (Rows::of(self.fields[i].id), self.row_of(i, Rows::Output))
        {
            let others: Vec<u16> = self
                .rows(set)
                .iter()
                .enumerate()
                .filter(|(r, _)| *r != row)
                .filter_map(|(_, c)| *c)
                .collect();
            opts.retain(|o| *o == cur || o.is_none_or(|c| !others.contains(&c)));
        }
        if let Some(p) = playable.filter(|_| super::list::is_output(self.fields[i].id)) {
            opts.retain(|o| *o == cur || o.is_none_or(|c| p.contains(&c)));
        }
        if opts.is_empty() {
            return true;
        }
        let to = match opts.iter().position(|o| *o == cur) {
            Some(at) => (at as i64 + i64::from(d.signum())).clamp(0, opts.len() as i64 - 1),
            None if d < 0 => opts.len() as i64 - 1,
            None => 0,
        } as usize;
        // At an end of the list nothing is picked.
        if opts[to] == cur {
            self.error = None;
            return true;
        }
        self.set_row(i, opts[to])
    }
}
