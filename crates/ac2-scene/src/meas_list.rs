//! The measurement tree beside the panes (`docs/design/measurement-tree.md`): each
//! measurement with what it owns under it — its live curve, its stored traces, the math
//! traces made on it — then the imported group; whether the keys act on a row; and what
//! Delete asks (the confirmation, the three choices for a measurement that owns traces, or
//! the refusal).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use ac2_proto::model::{
    CueState, Delay, MeasKind, Measurement, Resolution, Rig, SpecAveraging, SpecResolution,
    SweepRun, TraceMeta, TraceOwner, TraceSource, TransferConfig, TransferResolution,
};
use ac2_proto::units::{Dbfs, MeasId, TraceId};

use crate::format;
use crate::math::MathStatus;
use crate::primitives::Color;
use crate::time::Freshness;
use crate::trace_list::{self, TraceItem};

/// The short tag a row starts with: `TF`, `FFT`, `RTA`, `SPL`, `MATH`, `SWEEP`, `DYN`,
/// `STEPS`.
pub fn kind_tag(k: &MeasKind) -> &'static str {
    match k {
        MeasKind::Transfer { .. } => "TF",
        MeasKind::Spectrum { .. } => "FFT",
        MeasKind::Rta { .. } => "RTA",
        MeasKind::Spl { .. } => "SPL",
        MeasKind::Math { .. } => "MATH",
        MeasKind::Sweep { .. } => "SWEEP",
        MeasKind::Dynamics { .. } => "DYN",
        MeasKind::LevelSteps { .. } => "STEPS",
    }
}

/// What a measurement is, in words: `transfer function`, `math trace` …
pub fn kind_name(k: &MeasKind) -> &'static str {
    match k {
        MeasKind::Transfer { .. } => "transfer function",
        MeasKind::Spectrum { .. } => "spectrum",
        MeasKind::Rta { .. } => "RTA",
        MeasKind::Spl { .. } => "SPL meter",
        MeasKind::Math { .. } => "math trace",
        MeasKind::Sweep { .. } => "sweep measurement",
        MeasKind::Dynamics { .. } => "dynamics measurement",
        MeasKind::LevelSteps { .. } => "level-steps measurement",
    }
}

/// Whether a measurement of kind `k` has a live curve of its own in the tree (an SPL meter
/// shows a reading, a sweep measurement only its runs).
pub fn has_live_curve(k: &MeasKind) -> bool {
    matches!(
        k,
        MeasKind::Transfer { .. } | MeasKind::Spectrum { .. } | MeasKind::Rta { .. }
    )
}

/// The state of measurement `m`, wherever it is said: `running`, or why it is not current.
pub fn state_text(m: &Measurement, freshness: Option<Freshness>) -> String {
    not_current(m, freshness).unwrap_or_else(|| "running".to_owned())
}

/// Why measurement `m` is not current, in the words its pane tags its curve with
/// ([`Freshness::tag`]): `stopped`, `audio stopped`, `STALE 3.2 s`. `None`: nothing.
pub fn not_current(m: &Measurement, freshness: Option<Freshness>) -> Option<String> {
    if !m.running {
        return Some("stopped".to_owned());
    }
    freshness.as_ref().and_then(Freshness::tag)
}

/// A math trace's state: `math (live)`, `math · stopped`, `math · no result · 1 of 2
/// operands`, `math (live) · average · 3 of 4 positions`.
fn math_state(item: &MeasItem<'_>) -> String {
    if let Some(tag) = not_current(item.meas, item.freshness) {
        return format!("math · {tag}");
    }
    match item.math.as_ref().and_then(MathStatus::incomplete) {
        Some((true, why)) => format!("math · {why}"),
        Some((false, why)) => format!("math (live) · {why}"),
        None => "math (live)".to_owned(),
    }
}

/// One measurement as the list gets it: the measurement and this app's display of it.
#[derive(Clone, Debug)]
pub struct MeasItem<'a> {
    pub meas: &'a Measurement,
    /// A transfer measurement's delay.
    pub delay: Option<&'a Delay>,
    /// A math trace's expression by its operands' names ([`crate::math::expression`]).
    pub expression: Option<String>,
    /// Display offset, dB (this app's).
    pub offset_db: f64,
    /// Its live curve drawn inverted (the measurement's polarity).
    pub inverted: bool,
    /// Its live curves are hidden in this app (it keeps measuring).
    pub hidden: bool,
    /// The colour its curve is drawn in, in every pane and legend: its row's dot has it.
    pub color: Color,
    /// A transfer function across two rigs: its short cue ([`crate::cross_rig::list_cue`]),
    /// so a stop by the clocks shows with its pane closed.
    pub cue: Option<String>,
    /// Its generator `(armed, firing)`: the row's background says it.
    pub generator: (bool, bool),
    /// A running transfer function's average as its newest frame says it: the row says
    /// whether it settled ([`crate::settle::Average::state`]).
    pub settle: Option<crate::settle::Average>,
    /// How current its newest frame is, as the pane drawing it tags it; `None` when no frame
    /// is received (no pane draws it) and nothing else says its curve stands.
    pub freshness: Option<Freshness>,
    /// What a math trace's newest frame combined.
    pub math: Option<MathStatus>,
}

/// What the list highlights on a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    None,
    /// The selected measurement, while a stored trace selected after it has the keys.
    Selected,
    /// The selected measurement, and the keys act on it.
    Active,
}

/// One row of the list.
#[derive(Clone, Debug, PartialEq)]
pub struct MeasRow {
    pub id: MeasId,
    /// `TF  Main L` over `running · delay 12.34 ms (+0.02 ms from arrival) · tracking`.
    pub text: String,
    pub hidden: bool,
    pub mark: Mark,
    /// The background its generator's state gives it: playing red, armed orange.
    pub gen_tone: Option<crate::top_bar::Tone>,
}

/// ` · avg FIFO 16 blocks`: a transfer's averaging, said as its resolution is, where it is
/// not the one a new transfer has.
pub fn tf_averaging_note(config: &TransferConfig) -> String {
    let default = TransferConfig::with_inputs(0, 0).averaging;
    if config.averaging == default {
        String::new()
    } else {
        format!(" · avg {}", format::tf_averaging(config.averaging))
    }
}

/// The row of `item`. `selected`: the selected measurement; `active`: the keys act on the
/// measurement (no stored trace was selected after it).
pub fn meas_row(item: &MeasItem<'_>, selected: Option<MeasId>, active: bool) -> MeasRow {
    let m = item.meas;
    let mut text = format!(
        "{}  {}\n     {}",
        kind_tag(&m.config.kind),
        m.config.name,
        state_text(m, item.freshness)
    );
    // Right after the state: a curve missing from the panes must not read as a fault.
    if item.hidden {
        text.push_str(" · hidden");
    }
    if let Some(st) = item.settle.and_then(crate::settle::Average::state) {
        text.push_str(&format!(" · {st}"));
    }
    if let Some(c) = &item.cue {
        text.push_str(&format!(" · {c}"));
    }
    if let Some(d) = item.delay {
        // One delay and how far it is from the measured arrival, as the legend and the
        // delay toasts say it. Distance stays in the transfer legend's reference line.
        text.push_str(&format!(" · {}", format::meas_delay_both(d)));
    }
    if let Some(d) = item.delay {
        if d.tracking && d.awaiting_pick {
            text.push_str(" · tracking paused");
        } else if d.tracking {
            text.push_str(" · tracking");
        }
    }
    // A resolution other than the default is said: it changes what the curve can show.
    let resolution = match &m.config.kind {
        MeasKind::Transfer { config } => (config.resolution != TransferResolution::default())
            .then(|| format::transfer_resolution(config.resolution)),
        MeasKind::Sweep { config } => (config.resolution != Resolution::default())
            .then(|| format::resolution(config.resolution)),
        _ => None,
    };
    if let Some(r) = resolution {
        text.push_str(&format!(" · resolution {r}"));
    }
    match &m.config.kind {
        MeasKind::Transfer { config } => {
            text.push_str(&tf_averaging_note(config));
            if config.smoothing.is_some() {
                text.push_str(&format!(" · {}", format::smoothing(config.smoothing)));
            }
        }
        MeasKind::Spectrum { config } => {
            // One FFT is the default and its size is in the dialog; multi-resolution
            // changes how each part of the curve behaves, so the row says it.
            if matches!(config.resolution, SpecResolution::Multi { .. }) {
                text.push_str(&format!(
                    " · {}",
                    format::spec_resolution(config.resolution)
                ));
            }
            if let Some(l) = format::spec_level_shown(config.resolution, config.level) {
                text.push_str(&format!(" · {l}"));
            }
            if config.averaging != SpecAveraging::Off {
                text.push_str(&format!(
                    " · avg {}",
                    format::spec_averaging(config.averaging)
                ));
            }
            if let Some(f) = config.smoothing {
                text.push_str(&format!(" · smoothed {}", format::octave_fraction(f)));
            }
        }
        MeasKind::Rta { config } if config.averaging != SpecAveraging::Off => {
            text.push_str(&format!(
                " · avg {}",
                format::spec_averaging(config.averaging)
            ));
        }
        _ => {}
    }
    if let Some(e) = item.expression.as_ref().filter(|e| **e != m.config.name) {
        text.push_str(&format!(" · {e}"));
    }
    if item.inverted {
        text.push_str(" · inv");
    }
    if item.offset_db != 0.0 {
        text.push_str(&format!(" · {}", format::db_readout(item.offset_db)));
    }
    // Last and quiet: selecting it brings its own panes, which the operator should
    // expect before the screen changes under them.
    if let Some(l) = &m.layout {
        text.push_str(&format!(" · {}", format::own_panes(l.panes().len())));
    }
    let mark = match (selected == Some(m.id), active) {
        (false, _) => Mark::None,
        (true, false) => Mark::Selected,
        (true, true) => Mark::Active,
    };
    MeasRow {
        id: m.id,
        text,
        hidden: item.hidden,
        mark,
        gen_tone: gen_tone::row_tone(item),
    }
}

/// What a finished sweep run stored, as its toast says it: `Run 3 stored`, with several
/// measurement inputs `Run 3 of Sweep 1 stored (2 traces, one per mic)`, with several
/// levels `Run 1 of Rack L stored (4 levels)`, with both `… stored (4 levels, 8 traces)`.
pub fn sweep_stored(run: &str, levels: usize, traces: usize) -> String {
    match (levels, traces) {
        (0 | 1, 0 | 1) => format!("{run} stored"),
        (0 | 1, n) => format!("{run} stored ({n} traces, one per mic)"),
        (l, n) if n <= l => format!("{run} stored ({l} levels)"),
        (l, n) => format!("{run} stored ({l} levels, {n} traces)"),
    }
}

/// A sweep run that ended before its last level, as its fault says it: the levels kept
/// and why it ended, `Run 1 of Rack L incomplete, 2 of 4 levels stored: the stimulus was
/// stopped`.
pub fn sweep_incomplete(run: &str, stored: usize, levels: usize, why: &str) -> String {
    format!("{run} incomplete, {stored} of {levels} levels stored: {why}")
}

/// The levels a run that ended early has no curves of, for the heading of its panes:
/// `Run 1: −30.0 dBFS, −20.0 dBFS not stored`.
pub fn levels_missing(run: &str, missing: &[Dbfs]) -> String {
    let levels: Vec<String> = missing.iter().map(|l| format::dbfs(l.0)).collect();
    format!("{run}: {} not stored", levels.join(", "))
}

/// A sweep measurement's state: `playing 1/2`, `analysing`, `2 runs`, `no runs yet`.
fn sweep_state(m: &Measurement, runs: usize, sweep: Option<&SweepRun>) -> String {
    match sweep.filter(|r| r.meas == m.id && r.active()) {
        Some(SweepRun {
            status: ac2_proto::model::SweepStatus::Playing { level, repeat },
            repeats,
            levels,
            ..
        }) => match levels.len() {
            0 | 1 => format!("playing {repeat}/{repeats}"),
            n => format!("playing level {level}/{n}, sweep {repeat}/{repeats}"),
        },
        Some(_) => "analysing".to_owned(),
        None => match runs {
            0 => "no runs yet".to_owned(),
            1 => "1 run".to_owned(),
            n => format!("{n} runs"),
        },
    }
}

/// What a tree row stands for (what a click on it selects).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TreeKey {
    /// A measurement's header: selects the measurement; its arrow folds the group.
    Meas(MeasId),
    /// A measurement's live curve: selects the measurement.
    Live(MeasId),
    /// A stored trace.
    Trace(TraceId),
    /// A math trace under the measurement it was made on: selects the math trace.
    Math(MeasId),
    /// The imported group's header.
    Imported,
    /// The rig group's header, over the meters the rig keeps across session loads: opens
    /// the Rig monitor settings.
    Rig,
    /// The header of the session's measurements, under the rig group.
    Session,
    /// The root over everything one rig holds, naming the rig: a click shows that rig, its
    /// arrow folds the rig's branch ([`crate::rig_tree`]).
    RigName(ac2_proto::units::RigId),
}

impl TreeKey {
    /// A header that stands for no measurement or curve: nothing to select, drag or show.
    pub fn is_heading(self) -> bool {
        matches!(
            self,
            TreeKey::Imported | TreeKey::Rig | TreeKey::Session | TreeKey::RigName(_)
        )
    }

    /// The measurement edited from the row: the row's own (its header, its live curve, a
    /// math trace). A stored trace is renamed instead, and a heading stands for no
    /// measurement.
    pub fn edits(self) -> Option<MeasId> {
        match self {
            TreeKey::Meas(m) | TreeKey::Live(m) | TreeKey::Math(m) => Some(m),
            TreeKey::Trace(_)
            | TreeKey::Imported
            | TreeKey::Rig
            | TreeKey::Session
            | TreeKey::RigName(_) => None,
        }
    }

    /// The row carries the edit button: the rows that stand for a measurement itself. A
    /// live-curve row is one curve of the header above it, which has the button.
    pub fn has_edit_button(self) -> bool {
        matches!(self, TreeKey::Meas(_) | TreeKey::Math(_))
    }
}

/// The edit button's tooltip, with the key that does the same on the selected row:
/// `Edit measurement… (F2)`.
pub fn edit_tip(key: Option<&str>) -> String {
    key.map_or_else(
        || "Edit measurement…".to_owned(),
        |k| format!("Edit measurement… ({k})"),
    )
}

/// What a measurement row's tooltip says about editing it: `F2 edits`, or the edit
/// button when no key is bound.
pub fn edit_hint(key: Option<&str>) -> String {
    key.map_or_else(|| "the pencil edits".to_owned(), |k| format!("{k} edits"))
}

/// A measurement row's tooltip line: what a click, the edit key and a drag do.
pub fn meas_row_tip(edit_key: Option<&str>) -> String {
    format!("Click shows · {} · drag to a pane", edit_hint(edit_key))
}

/// A stored trace row's tooltip line.
pub const TRACE_ROW_TIP: &str = "Click selects · double click renames";

/// One row of the tree.
#[derive(Clone, Debug, PartialEq)]
pub struct TreeRow {
    pub key: TreeKey,
    /// How far the row is indented: in [`tree_rows`] 0 for a group's header and 1 for a row
    /// under it; [`crate::rig_tree::rig_branch`] puts both a level under their rig's root.
    pub depth: u8,
    /// The last row of its group (`└`, else `├`).
    pub last: bool,
    /// A header: `TF  Main L`; under it: the curve's name (`Main L (live)`, `pre-EQ`).
    pub name: String,
    /// The line under the name, longest first: the view shows the first that fits.
    pub details: Vec<String>,
    /// A header: its group folded (its rows not listed). `None` for rows under a header.
    pub collapsed: Option<bool>,
    /// Drawn dimmed: the curve (or every curve of the group) is hidden in the panes.
    pub hidden: bool,
    pub mark: Mark,
    /// The colour of the curve the row stands for (its live curve, a stored trace or sweep
    /// run, a math trace's result), as the panes draw it, and whether it is shown: filled
    /// when shown, a ring when hidden, and a click on it toggles that. Headers have none:
    /// they stand for a group, not a curve. A curve no visible pane draws right now keeps
    /// its colour, so it reads the same when its pane comes back.
    pub dot: Option<(Color, bool)>,
    /// A meter's OSC cue state ([`crate::osc::meter_state`]), shown as a chip.
    pub chip: Option<CueState>,
    /// A measurement's header: its generator's colour as the row's background, armed or
    /// playing ([`MeasRow::gen_tone`]).
    pub gen_tone: Option<crate::top_bar::Tone>,
    /// What the row is, past its name: the tooltip's first line. The list shows the longest
    /// detail that fits, so the whole detail is here.
    pub describe: String,
}

/// What the tree is built from.
#[derive(Debug)]
pub struct TreeInput<'a> {
    /// Every measurement, math traces included.
    pub meas: Vec<MeasItem<'a>>,
    pub traces: Vec<TraceItem<'a>>,
    /// Folded groups.
    pub collapsed: &'a BTreeSet<TraceOwner>,
    pub selected: Option<MeasId>,
    pub selected_trace: Option<TraceId>,
    /// The keys act on the selected stored trace (it was selected after the measurement).
    pub keys_on_trace: bool,
    /// The keys act on the selected measurement through its live-curve row (Tab or a click
    /// picked that row, not the header): the row is marked, its header outlined.
    pub live_selected: bool,
    /// The latest sweep run (a sweep measurement's header says it plays).
    pub sweep: Option<&'a SweepRun>,
    /// Rows the focused pane draws behind its lead (measurements ticked in C, live curves,
    /// math traces, stored traces): marked
    /// [`crate::trace::COMPARED`], as the legend tags their curves.
    pub compared: Vec<TreeKey>,
    /// The rig entity: which meters' cues are in which state, where cues go.
    pub rig: Option<&'a Rig>,
}

/// The group a trace is listed in: its owner, or the imported group when its owner is gone.
pub fn group_of(t: &TraceMeta, meas: &[&Measurement]) -> TraceOwner {
    match t.edit.owner {
        TraceOwner::Meas { meas: id } if meas.iter().any(|m| m.id == id) => t.edit.owner,
        _ => TraceOwner::Imported,
    }
}

/// The group a math trace is listed in (`None`: not a math trace).
fn math_group(m: &Measurement, meas: &[&Measurement]) -> Option<TraceOwner> {
    let MeasKind::Math { config } = &m.config.kind else {
        return None;
    };
    Some(match config.owner {
        TraceOwner::Meas { meas: id }
            if meas
                .iter()
                .any(|x| x.id == id && !matches!(x.config.kind, MeasKind::Math { .. })) =>
        {
            config.owner
        }
        _ => TraceOwner::Imported,
    })
}

/// The group a measurement is listed in: its own for one with a live curve or runs, its
/// owner's for a math trace (Imported once that owner is gone).
pub fn meas_group(m: &Measurement, meas: &[&Measurement]) -> TraceOwner {
    math_group(m, meas).unwrap_or(TraceOwner::Meas { meas: m.id })
}

/// What a pane says while it draws no stored trace of its measurement's group but `n` shown
/// traces of a kind it draws wait under Imported: a pane draws only its measurement's group
/// (and what is compared from other measurements), so they show once moved under one. `move_key` is the chord of "Move to measurement…".
pub fn imported_hint(n: usize, move_key: Option<&str>) -> String {
    let what = if n == 1 {
        "1 trace under Imported is".to_owned()
    } else {
        format!("{n} traces under Imported are")
    };
    let how = move_key.map_or_else(
        || "Move to measurement…".to_owned(),
        |k| format!("Move to measurement… ({k})"),
    );
    format!("{what} not on this pane — select it, then {how}")
}

/// What a tick in C's list says: `TF 2 drawn in this pane (cmp)`, or that it is not any
/// more. A hidden curve is ticked but not drawn until shown.
pub fn tick_toast(name: &str, on: bool, shown: bool) -> String {
    let tag = crate::trace::COMPARED;
    match (on, shown) {
        (false, _) => format!("{name}: no longer drawn in this pane"),
        (true, true) => format!("{name} drawn in this pane ({tag})"),
        (true, false) => format!("{name} drawn in this pane ({tag}) \u{2014} hidden: A shows it"),
    }
}

/// A measurement row of C's list: its name, what its group brings (`live + 3 traces`),
/// whether the pane draws it and whether it is the pane's lead.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TickRow {
    pub name: String,
    pub brings: String,
    pub on: bool,
    pub lead: bool,
}

/// C's list over the focused graph pane: what can be drawn with its lead. A tick marks
/// what the pane draws; Enter ticks or unticks the highlighted row and the list stays open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TickList {
    pub title: String,
    pub lines: Vec<String>,
    /// One per row, in the order given (the lead first).
    pub choices: Vec<Choice>,
    pub hint: String,
}

/// Mark of a row the pane draws.
pub const TICK: &str = "\u{2713}";

/// What C's list says on the pane titled `pane`, over `rows`.
pub fn tick_list(pane: &str, rows: &[TickRow]) -> TickList {
    TickList {
        title: format!("Draw in {pane}"),
        lines: vec![
            "Each measurement ticked is drawn in this pane with what is filed under it; the lead, first, on top."
                .to_owned(),
        ],
        choices: rows
            .iter()
            .map(|r| Choice {
                label: format!(
                    "{} {}{}{}",
                    if r.on { TICK } else { " " },
                    r.name,
                    if r.brings.is_empty() {
                        String::new()
                    } else {
                        format!(" \u{b7} {}", r.brings)
                    },
                    if r.lead { " \u{b7} lead" } else { "" }
                ),
                blocked: None,
            })
            .collect(),
        hint: TICK_HINT.to_owned(),
    }
}

/// The hint bar under C's list.
pub const TICK_HINT: &str = "\u{2191}/\u{2193} \u{b7} wheel \u{b7} Enter ticks \u{b7} Esc closes";

/// What a measurement brings to a pane, in the tree's words: `live + 3 traces`, `1 trace`.
pub fn brings_words(live: bool, traces: usize) -> String {
    let t = match traces {
        0 => None,
        1 => Some("1 trace".to_owned()),
        n => Some(format!("{n} traces")),
    };
    match (live, t) {
        (true, Some(t)) => format!("live + {t}"),
        (true, None) => "live".to_owned(),
        (false, Some(t)) => t,
        (false, None) => String::new(),
    }
}

/// What C says when no measurement of the kind a pane draws exists (`what`: `spectrum or
/// RTA`, `transfer`, `sweep`).
pub fn tick_no_rows(what: &str) -> String {
    format!("no {what} measurement to draw here \u{2014} make one first")
}

/// What C says on an SPL, Programme or Walk pane: it shows one source.
pub const ONE_SOURCE: &str = "one source per pane: drag a row onto it";

/// What C says on a level-steps pane: it draws one run.
pub const ONE_STEPS_RUN: &str =
    "level steps: one run per pane \u{2014} put the other measurement on a pane beside it";

/// The groups in tree order: the measurements that are not math traces — the rig's
/// first, then the session's, each by id — then the imported group.
pub fn group_order(meas: &[&Measurement]) -> Vec<TraceOwner> {
    let mut ids: Vec<(bool, MeasId)> = meas
        .iter()
        .filter(|m| !matches!(m.config.kind, MeasKind::Math { .. }))
        .map(|m| (!crate::osc::on_rig(m), m.id))
        .collect();
    ids.sort();
    ids.into_iter()
        .map(|(_, id)| id)
        .map(|meas| TraceOwner::Meas { meas })
        .chain(std::iter::once(TraceOwner::Imported))
        .collect()
}

/// What each group lists, worked out in one pass over the traces and the measurements: a
/// session of hundreds of traces under tens of measurements is too many to search for each
/// group.
pub(crate) struct Members<'t> {
    traces: HashMap<TraceOwner, Vec<&'t TraceMeta>>,
    maths: HashMap<TraceOwner, Vec<MeasId>>,
}

impl<'t> Members<'t> {
    pub(crate) fn of(meas: &[&Measurement], traces: &[&'t TraceMeta]) -> Self {
        let is_math = |m: &Measurement| matches!(m.config.kind, MeasKind::Math { .. });
        let all: BTreeSet<MeasId> = meas.iter().map(|m| m.id).collect();
        let owners: BTreeSet<MeasId> = meas.iter().filter(|m| !is_math(m)).map(|m| m.id).collect();
        let mut v = Self {
            traces: HashMap::new(),
            maths: HashMap::new(),
        };
        for &t in traces {
            let g = listed_under(t.edit.owner, &all);
            v.traces.entry(g).or_default().push(t);
        }
        for of in v.traces.values_mut() {
            of.sort_by_key(|t| trace_list::sort_key(t));
        }
        for m in meas {
            if let MeasKind::Math { config } = &m.config.kind {
                let g = listed_under(config.owner, &owners);
                v.maths.entry(g).or_default().push(m.id);
            }
        }
        for of in v.maths.values_mut() {
            of.sort();
        }
        v
    }

    /// Group `g`'s stored traces, in [`trace_list::sort_key`] order.
    pub(crate) fn traces(&self, g: TraceOwner) -> &[&'t TraceMeta] {
        self.traces.get(&g).map_or(&[], |v| v)
    }

    /// Group `g`'s math traces, by id.
    pub(crate) fn maths(&self, g: TraceOwner) -> &[MeasId] {
        self.maths.get(&g).map_or(&[], |v| v)
    }
}

/// The group of what `owner` owns: the imported group when it is none of `there`.
fn listed_under(owner: TraceOwner, there: &BTreeSet<MeasId>) -> TraceOwner {
    match owner {
        TraceOwner::Meas { meas } if there.contains(&meas) => owner,
        _ => TraceOwner::Imported,
    }
}

/// Stored traces in tree order (group by group, each in [`trace_list::sort_key`] order): the
/// order V steps through and pane legends follow.
pub fn trace_order<'t>(meas: &[&Measurement], traces: &[&'t TraceMeta]) -> Vec<&'t TraceMeta> {
    let members = Members::of(meas, traces);
    group_order(meas)
        .into_iter()
        .flat_map(|g| members.traces(g).iter().copied())
        .collect()
}

/// The tree's rows, top to bottom.
pub fn tree_rows(input: &TreeInput<'_>) -> Vec<TreeRow> {
    let meas: Vec<&Measurement> = input.meas.iter().map(|i| i.meas).collect();
    let trace_rows = trace_list::trace_rows(
        &input.traces,
        input.selected_trace.filter(|_| input.keys_on_trace),
    );
    let live_selected = input.live_selected && !input.keys_on_trace;
    let mark = |id: MeasId| match (
        input.selected == Some(id),
        input.keys_on_trace || live_selected,
    ) {
        (false, _) => Mark::None,
        (true, true) => Mark::Selected,
        (true, false) => Mark::Active,
    };
    let metas: Vec<&TraceMeta> = input.traces.iter().map(|i| i.meta).collect();
    let members = Members::of(&meas, &metas);
    let trace_rows: BTreeMap<TraceId, &trace_list::TraceRow> =
        trace_rows.iter().map(|r| (r.id, r)).collect();
    let items: BTreeMap<MeasId, &MeasItem<'_>> =
        input.meas.iter().map(|i| (i.meas.id, i)).collect();
    let mut rows = Vec::new();
    let rig_meters = meas.iter().filter(|m| crate::osc::on_rig(m)).count();
    let (mut rig_said, mut session_said) = (false, false);
    for g in group_order(&meas) {
        let mut children: Vec<TreeRow> = Vec::new();
        let header_item = g.meas().and_then(|id| items.get(&id).copied());
        if let Some(item) = header_item.filter(|i| has_live_curve(&i.meas.config.kind)) {
            let m = item.meas;
            // Only a curve that moves is called live, in its name too.
            let tag = not_current(item.meas, item.freshness);
            let (name, curve) = match tag {
                None => (
                    crate::math::live_operand_label(&m.config.name),
                    "live curve",
                ),
                Some(_) => (m.config.name.clone(), "curve"),
            };
            let mut state = tag.unwrap_or_else(|| "live".to_owned());
            if item.hidden {
                state.push_str(" · hidden");
            }
            children.push(TreeRow {
                key: TreeKey::Live(m.id),
                depth: 1,
                last: false,
                name,
                describe: format!("{curve} · {state}"),
                details: vec![state],
                collapsed: None,
                hidden: item.hidden,
                mark: if live_selected && input.selected == Some(m.id) {
                    Mark::Active
                } else {
                    Mark::None
                },
                dot: Some((item.color, !item.hidden)),
                chip: None,
                gen_tone: None,
            });
        }
        let owned = members.traces(g);
        for t in owned {
            let Some(r) = trace_rows.get(&t.id) else {
                continue;
            };
            children.push(TreeRow {
                key: TreeKey::Trace(r.id),
                depth: 1,
                last: false,
                name: r.name.clone(),
                details: r.details.clone(),
                collapsed: None,
                // A superseded walk capture is out of the average: dimmed as a hidden one.
                hidden: !r.shown || r.superseded,
                mark: if r.selected { Mark::Active } else { Mark::None },
                dot: Some((r.color, r.shown)),
                chip: None,
                gen_tone: None,
                describe: r.describe.clone(),
            });
        }
        for item in members.maths(g).iter().filter_map(|id| items.get(id)) {
            let m = item.meas;
            let state = math_state(item);
            let mut long = state.clone();
            if item.hidden {
                long.push_str(" · hidden");
            }
            let mut details = Vec::new();
            if let Some(e) = item.expression.as_ref().filter(|e| **e != m.config.name) {
                details.push(format!("{long} · {e}"));
            }
            details.push(long.clone());
            if long != state {
                details.push(state);
            }
            children.push(TreeRow {
                key: TreeKey::Math(m.id),
                depth: 1,
                last: false,
                name: m.config.name.clone(),
                describe: details[0].clone(),
                details,
                collapsed: None,
                hidden: item.hidden,
                mark: mark(m.id),
                dot: Some((item.color, !item.hidden)),
                chip: None,
                gen_tone: None,
            });
        }
        for c in &mut children {
            if input.compared.contains(&c.key) {
                mark_compared(c);
            }
        }
        if let Some(c) = children.last_mut() {
            c.last = true;
        }
        let folded = input.collapsed.contains(&g);
        let n = children.len();
        let header = match header_item {
            Some(item) => {
                let m = item.meas;
                // A run of several mics stores a trace per mic: count the runs.
                let runs = owned
                    .iter()
                    .filter_map(|t| match &t.source {
                        TraceSource::Sweep { meas, number, .. } if *meas == m.id => Some(*number),
                        _ => None,
                    })
                    .collect::<std::collections::BTreeSet<_>>()
                    .len();
                let mut detail = match &m.config.kind {
                    MeasKind::Sweep { .. } => sweep_state(m, runs, input.sweep),
                    _ => meas_row(item, input.selected, !input.keys_on_trace)
                        .text
                        .split_once('\n')
                        .map_or_else(String::new, |(_, d)| d.trim().to_owned()),
                };
                if folded && n > 0 {
                    detail.push_str(&format!(" · {n} folded"));
                }
                let hidden = item.hidden
                    || (!has_live_curve(&m.config.kind)
                        && n > 0
                        && children.iter().all(|c| c.hidden));
                let chip = input.rig.and_then(|r| crate::osc::meter_state(r, m.id));
                let mut describe = kind_name(&m.config.kind).to_owned();
                if !detail.is_empty() {
                    describe.push_str(&format!(": {detail}"));
                }
                if let Some(c) = chip {
                    describe.push_str(&format!(" · OSC cue {}", crate::osc::state_word(c)));
                }
                TreeRow {
                    key: TreeKey::Meas(m.id),
                    depth: 0,
                    last: false,
                    name: format!("{}  {}", kind_tag(&m.config.kind), m.config.name),
                    describe,
                    details: vec![detail],
                    collapsed: Some(folded),
                    hidden,
                    mark: mark(m.id),
                    dot: None,
                    chip,
                    gen_tone: gen_tone::row_tone(item),
                }
            }
            None => {
                // The imported group is listed only when it holds something.
                if n == 0 {
                    continue;
                }
                let what = if n == 1 {
                    "1 trace".to_owned()
                } else {
                    format!("{n} traces")
                };
                let detail = if folded {
                    format!("{what} · folded")
                } else {
                    what
                };
                TreeRow {
                    key: TreeKey::Imported,
                    depth: 0,
                    last: false,
                    name: "Imported".to_owned(),
                    describe: "Traces under no measurement".to_owned(),
                    details: vec![detail],
                    collapsed: Some(folded),
                    hidden: false,
                    mark: Mark::None,
                    dot: None,
                    chip: None,
                    gen_tone: None,
                }
            }
        };
        let mut header = header;
        if input.compared.contains(&header.key) {
            mark_compared(&mut header);
        }
        let rig_group = header_item.is_some_and(|i| crate::osc::on_rig(i.meas));
        if rig_group && !rig_said {
            rig_said = true;
            rows.push(rig_header(rig_meters, input.rig));
        } else if !rig_group && rig_said && !session_said {
            session_said = true;
            rows.push(heading_row(
                TreeKey::Session,
                crate::osc::SESSION,
                vec!["saved and loaded with the session".into()],
                "The session's measurements".into(),
            ));
        }
        rows.push(header);
        if !folded {
            rows.extend(children);
        }
    }
    rows
}

/// The rig group's header: its meters and where their cues go.
fn rig_header(meters: usize, rig: Option<&Rig>) -> TreeRow {
    let rig = rig.cloned().unwrap_or_default();
    let details = crate::osc::rig_details(meters, &rig);
    let mut describe = "Meters kept across session loads".to_owned();
    if let Some(e) = &rig.osc.last_error {
        describe.push_str(&format!(" · OSC error: {e}"));
    }
    heading_row(TreeKey::Rig, crate::osc::RIG, details, describe)
}

/// A header that stands for no measurement: the rig's, the session's.
pub(crate) fn heading_row(
    key: TreeKey,
    name: &str,
    details: Vec<String>,
    describe: String,
) -> TreeRow {
    TreeRow {
        key,
        depth: 0,
        last: false,
        name: name.to_owned(),
        details,
        collapsed: None,
        hidden: false,
        mark: Mark::None,
        dot: None,
        chip: None,
        gen_tone: None,
        describe,
    }
}

/// A compared row says so the way the legend does: ` · cmp` after each detail line.
fn mark_compared(r: &mut TreeRow) {
    let tag = crate::trace::COMPARED;
    for d in &mut r.details {
        d.push_str(&format!(" · {tag}"));
    }
    if r.details.is_empty() {
        r.details.push(tag.to_owned());
    }
    r.describe.push_str(&format!(", compared ({tag})"));
}

mod asks;
mod gen_tone;
pub use asks::{
    CANCEL, Choice, DELETE, DeleteChoices, KEEP, MoveChoices, delete_choices, delete_confirm,
    delete_refused, move_choices, owned_words,
};

#[cfg(test)]
pub(crate) mod tests;
