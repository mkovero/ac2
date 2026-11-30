//! The `[layout]` table: the pane tree and what each pane shows.

use super::file::*;
use super::rig_file::parse_rig_id;
use super::view_name::ViewName;
use super::*;
use ac2_proto::model::layout::SpectrumCamera;
use ac2_scene::view::FreqRange;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum AxisFile {
    Row,
    Column,
}

/// A node of the pane tree: a leaf names its pane, a split its two halves.
#[derive(Debug, Serialize, Deserialize)]
#[serde(untagged)]
enum NodeFile {
    Leaf {
        pane: u32,
    },
    Split {
        split: AxisFile,
        ratio: f32,
        a: Box<NodeFile>,
        b: Box<NodeFile>,
    },
}

impl NodeFile {
    fn of(n: &PaneNode) -> Self {
        match n {
            PaneNode::Leaf(id) => Self::Leaf { pane: id.0 },
            PaneNode::Split { axis, ratio, a, b } => Self::Split {
                split: match axis {
                    Axis::Row => AxisFile::Row,
                    Axis::Column => AxisFile::Column,
                },
                ratio: *ratio,
                a: Box::new(Self::of(a)),
                b: Box::new(Self::of(b)),
            },
        }
    }

    /// The tree; `None` when a ratio is not a number (NaN passes a clamp, and a split by
    /// it has no place for either side).
    fn node(&self) -> Option<PaneNode> {
        Some(match self {
            Self::Leaf { pane } => PaneNode::Leaf(PaneId(*pane)),
            Self::Split { split, ratio, a, b } => PaneNode::Split {
                axis: match split {
                    AxisFile::Row => Axis::Row,
                    AxisFile::Column => Axis::Column,
                },
                ratio: ratio.is_finite().then(|| ratio.clamp(0.0, 1.0))?,
                a: Box::new(a.node()?),
                b: Box::new(b.node()?),
            },
        })
    }
}

/// What a Programme pane meters, one-based as the operator numbers inputs.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum MetersFile {
    Inputs(Vec<u32>),
    Pair([u32; 2]),
}

impl MetersFile {
    fn of(m: &crate::state::Metered) -> Self {
        let one = |c: u16| u32::from(c) + 1;
        match m.pair() {
            Some((l, r)) => Self::Pair([one(l), one(r)]),
            None => Self::Inputs(m.inputs().into_iter().map(one).collect()),
        }
    }

    /// `None` for what no pane can meter (input 0, a repeat, more than eight): the pane
    /// then comes back empty rather than the file being refused.
    fn parse(&self) -> Option<crate::state::Metered> {
        let zero = |c: u32| c.checked_sub(1).and_then(|c| u16::try_from(c).ok());
        let content = match self {
            Self::Inputs(v) => ac2_proto::model::layout::PaneContent::Inputs {
                rig: ac2_proto::model::layout::RigRef::ThisRig,
                inputs: v.iter().map(|c| zero(*c)).collect::<Option<Vec<_>>>()?,
            },
            Self::Pair([l, r]) => ac2_proto::model::layout::PaneContent::Pair {
                rig: ac2_proto::model::layout::RigRef::ThisRig,
                left: zero(*l)?,
                right: zero(*r)?,
            },
        };
        crate::state::Metered::from_wire(&content)
    }
}

/// What an entry behind a graph pane's lead names.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum CurveKindFile {
    Group,
    Live,
    Trace,
}

/// An entry behind a graph pane's lead: its kind and id, the name it had, its rig when
/// another than the pane's.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CurveFile {
    kind: CurveKindFile,
    id: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rig: Option<PaneRigFile>,
}

impl CurveFile {
    fn of(c: &CurvePrefs) -> Self {
        use ac2_proto::model::layout::EntryRef;
        let (kind, id) = match c.what {
            EntryRef::Group { meas } => (CurveKindFile::Group, meas.0),
            EntryRef::Live { meas } => (CurveKindFile::Live, meas.0),
            EntryRef::Trace { trace } => (CurveKindFile::Trace, trace.0),
        };
        Self {
            kind,
            id,
            name: c.name.clone(),
            rig: c.rig.as_ref().map(|(id, name)| PaneRigFile {
                id: id.to_string(),
                name: name.clone(),
            }),
        }
    }

    /// `None` for an entry of a rig id no daemon has: it names nothing anyone can find.
    fn parse(&self) -> Option<CurvePrefs> {
        use ac2_proto::model::layout::EntryRef;
        use ac2_proto::units::{MeasId, TraceId};
        let rig = match &self.rig {
            Some(r) => Some((parse_rig_id(&r.id)?, r.name.clone())),
            None => None,
        };
        Some(CurvePrefs {
            what: match self.kind {
                CurveKindFile::Group => EntryRef::Group {
                    meas: MeasId(self.id),
                },
                CurveKindFile::Live => EntryRef::Live {
                    meas: MeasId(self.id),
                },
                CurveKindFile::Trace => EntryRef::Trace {
                    trace: TraceId(self.id),
                },
            },
            name: self.name.clone(),
            rig,
        })
    }
}

/// The rig a pane is pinned to: its id as 16 hex digits (as the remembered rigs keep it)
/// and its name when pinned.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PaneRigFile {
    id: String,
    name: String,
}

/// One pane: its kind, measurement and the modes of each kind it may show.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PaneEntryFile {
    id: u32,
    kind: PaneFile,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    measurement: Option<String>,
    /// What a graph pane draws behind its lead, nearest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    curves: Vec<CurveFile>,
    /// A Programme pane's one-based inputs, or its pair.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    meters: Option<MetersFile>,
    /// The rig the pane is pinned to; absent: the rig shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rig: Option<PaneRigFile>,
    #[serde(default)]
    transfer_view: ViewName<TransferViewFile>,
    #[serde(default = "spl_meter_leq")]
    spl_view: ViewName<SplViewFile>,
    #[serde(default)]
    spectrum_view: ViewName<SpectrumViewFile>,
    /// The 3D spectrograph's camera; absent: the default one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    spectrum_camera: Option<ac2_proto::model::layout::SpectrumCamera>,
    #[serde(default)]
    sweep_view: ViewName<SweepViewFile>,
    #[serde(default)]
    programme_view: ViewName<ProgrammeViewFile>,
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    sweep_reference: bool,
    /// The sweep pane's peaks and dips are marked (P).
    #[serde(default, skip_serializing_if = "is_false")]
    sweep_peaks: bool,
    #[serde(default, skip_serializing_if = "ChromeFile::is_full")]
    chrome: ChromeFile,
    /// The min / max band is on (its contents are never kept).
    #[serde(default, skip_serializing_if = "is_false")]
    min_max: bool,
    /// A Dynamics pane's view and picks; absent: the defaults.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dynamics: Option<DynamicsFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    levels: Option<PaneLevelsFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    plates: Option<PanePlatesFile>,
    /// How the pane draws; absent: the defaults.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    display: Option<ac2_proto::model::layout::PaneDisplay>,
}

impl PaneEntryFile {
    fn of(p: &PanePrefs) -> Self {
        let m = &p.modes;
        let display = crate::state::wire_display(m);
        Self {
            id: p.id.0,
            kind: PaneFile::of(p.kind),
            measurement: p.measurement.clone(),
            curves: p.curves.iter().map(CurveFile::of).collect(),
            meters: p.meters.as_ref().map(MetersFile::of),
            rig: p.rig.as_ref().map(|(id, name)| PaneRigFile {
                id: id.to_string(),
                name: name.clone(),
            }),
            transfer_view: ViewName::Known(match m.transfer {
                TransferView::Magnitude => TransferViewFile::Magnitude,
                TransferView::Phase => TransferViewFile::Phase,
                TransferView::Coherence => TransferViewFile::Coherence,
                TransferView::Alignment => TransferViewFile::Alignment,
                TransferView::Ir(IrMode::Linear) => TransferViewFile::IrLinear,
                TransferView::Ir(IrMode::Log) => TransferViewFile::IrLog,
                TransferView::Ir(IrMode::Etc) => TransferViewFile::Etc,
            }),
            spl_view: ViewName::Known(match m.spl {
                SplMode::Meter => SplViewFile::Meter,
                SplMode::Leq => SplViewFile::Leq,
                SplMode::MeterLeq => SplViewFile::MeterLeq,
                SplMode::Bands => SplViewFile::Bands,
            }),
            spectrum_view: ViewName::Known(match m.spectrum {
                SpectrumMode::Spectrum => SpectrumViewFile::Spectrum,
                SpectrumMode::Spectrograph => SpectrumViewFile::Spectrograph,
                SpectrumMode::Spectrograph3d => SpectrumViewFile::Spectrograph3d,
            }),
            spectrum_camera: (m.spectrum_camera != SpectrumCamera::DEFAULT)
                .then_some(m.spectrum_camera),
            sweep_view: ViewName::Known(match m.sweep {
                SweepMode::Response => SweepViewFile::Response,
                SweepMode::Ir(IrMode::Linear) => SweepViewFile::IrLinear,
                SweepMode::Ir(IrMode::Log) => SweepViewFile::IrLog,
                SweepMode::Ir(IrMode::Etc) => SweepViewFile::Etc,
                SweepMode::Room => SweepViewFile::Room,
            }),
            programme_view: ViewName::Known(match m.programme {
                ac2_scene::view::ProgrammeMode::Meters => ProgrammeViewFile::Meters,
                ac2_scene::view::ProgrammeMode::Goniometer => ProgrammeViewFile::Goniometer,
            }),
            sweep_reference: m.sweep_reference,
            sweep_peaks: m.sweep_peaks,
            chrome: ChromeFile::of(m.chrome),
            min_max: m.min_max,
            dynamics: DynamicsFile::of(&m.dynamics),
            levels: PaneLevelsFile::of(&p.levels),
            plates: PanePlatesFile::of(&p.plates),
            display: (display != Default::default()).then_some(display),
        }
    }

    /// The pane's display settings, when written and showable; ones edited out of range
    /// are the defaults (with a warning), as a camera is.
    fn display(&self) -> Option<ac2_proto::model::layout::PaneDisplay> {
        let d = self.display?;
        match d.check() {
            Ok(()) => Some(d),
            Err(e) => {
                tracing::warn!("ui.toml: pane {}: display settings dropped: {e}", self.id);
                None
            }
        }
    }

    fn parse(&self) -> PanePrefs {
        let mut p = PanePrefs {
            id: PaneId(self.id),
            kind: self.kind.pane(),
            measurement: self.measurement.clone(),
            curves: self.curves.iter().filter_map(CurveFile::parse).collect(),
            meters: self.meters.as_ref().and_then(MetersFile::parse),
            // A rig id no daemon has pins to nothing: the pane follows the rig shown.
            rig: self
                .rig
                .as_ref()
                .and_then(|r| Some((parse_rig_id(&r.id)?, r.name.clone()))),
            modes: PaneModes {
                transfer: match self.transfer_view.view(
                    TransferViewFile::default(),
                    self.id,
                    "transfer_view",
                ) {
                    TransferViewFile::Magnitude => TransferView::Magnitude,
                    TransferViewFile::Phase => TransferView::Phase,
                    TransferViewFile::Coherence => TransferView::Coherence,
                    TransferViewFile::Alignment => TransferView::Alignment,
                    TransferViewFile::IrLinear => TransferView::Ir(IrMode::Linear),
                    TransferViewFile::IrLog => TransferView::Ir(IrMode::Log),
                    TransferViewFile::Etc => TransferView::Ir(IrMode::Etc),
                },
                spl: match self
                    .spl_view
                    .view(SplViewFile::MeterLeq, self.id, "spl_view")
                {
                    SplViewFile::Meter => SplMode::Meter,
                    SplViewFile::Leq => SplMode::Leq,
                    SplViewFile::MeterLeq => SplMode::MeterLeq,
                    SplViewFile::Bands => SplMode::Bands,
                },
                spectrum: match self.spectrum_view.view(
                    SpectrumViewFile::default(),
                    self.id,
                    "spectrum_view",
                ) {
                    SpectrumViewFile::Spectrum => SpectrumMode::Spectrum,
                    SpectrumViewFile::Spectrograph => SpectrumMode::Spectrograph,
                    SpectrumViewFile::Spectrograph3d => SpectrumMode::Spectrograph3d,
                },
                // A camera edited out of range in the file frames the default view: the
                // file is this machine's own preference, not another client's request.
                spectrum_camera: self
                    .spectrum_camera
                    .filter(|c| c.check().is_ok())
                    .unwrap_or_default(),
                sweep: match self
                    .sweep_view
                    .view(SweepViewFile::default(), self.id, "sweep_view")
                {
                    SweepViewFile::Response => SweepMode::Response,
                    SweepViewFile::IrLinear => SweepMode::Ir(IrMode::Linear),
                    SweepViewFile::IrLog => SweepMode::Ir(IrMode::Log),
                    SweepViewFile::Etc => SweepMode::Ir(IrMode::Etc),
                    SweepViewFile::Room => SweepMode::Room,
                },
                programme: match self.programme_view.view(
                    ProgrammeViewFile::default(),
                    self.id,
                    "programme_view",
                ) {
                    ProgrammeViewFile::Meters => ac2_scene::view::ProgrammeMode::Meters,
                    ProgrammeViewFile::Goniometer => ac2_scene::view::ProgrammeMode::Goniometer,
                },
                sweep_reference: self.sweep_reference,
                sweep_peaks: self.sweep_peaks,
                dynamics: self
                    .dynamics
                    .as_ref()
                    .map(DynamicsFile::parse)
                    .unwrap_or_default(),
                chrome: self.chrome.chrome(),
                min_max: self.min_max,
                ..PaneModes::default()
            },
            levels: PaneLevelsFile::parse(self.levels.as_ref(), self.id),
            plates: PanePlatesFile::parse(self.plates.as_ref(), self.id),
        };
        if let Some(d) = self.display() {
            crate::state::set_display(&mut p.modes, &d);
        }
        p
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct LayoutFile {
    /// The focused pane's id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    focus: Option<u32>,
    #[serde(default, skip_serializing_if = "is_false")]
    maximized: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    fullscreen: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    panes_only: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    hidden: Vec<String>,
    /// The frequency axis, `[lo, hi]` Hz; absent: 20 Hz – 20 kHz.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    freq_hz: Option<[f64; 2]>,
    /// Last: tables.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tree: Option<NodeFile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    panes: Vec<PaneEntryFile>,
    /// Keys this version does not know: logged and left out of the next save, so one stale
    /// key costs only itself, never the pane tree.
    #[serde(flatten, skip_serializing)]
    unknown: BTreeMap<String, toml::Value>,
}

/// The frequency axis `[lo, hi]` as written, when the view can show it: inside the limits
/// a zoom keeps to and at least the narrowest span wide; else 20 Hz – 20 kHz, with a
/// warning.
fn freq_range([lo, hi]: [f64; 2]) -> FreqRange {
    use ac2_scene::view::{FREQ_LIMIT_HI, FREQ_LIMIT_LO, FREQ_MIN_RATIO};
    // The ratio's last bit: a narrowest zoom written out and read back.
    let narrowest = FREQ_MIN_RATIO * (1.0 - 1e-9);
    if lo >= FREQ_LIMIT_LO && hi <= FREQ_LIMIT_HI && hi / lo >= narrowest {
        FreqRange { lo, hi }
    } else {
        tracing::warn!(
            "ui.toml: frequency axis {lo} … {hi} Hz is not one the view shows \
             ({FREQ_LIMIT_LO} … {FREQ_LIMIT_HI} Hz, top at least {FREQ_MIN_RATIO}× the \
             bottom): 20 Hz – 20 kHz instead"
        );
        FreqRange::default()
    }
}

fn spl_meter_leq() -> ViewName<SplViewFile> {
    ViewName::Known(SplViewFile::MeterLeq)
}

fn yes() -> bool {
    true
}

fn is_true(b: &bool) -> bool {
    *b
}

/// The `[layout]` table if it parses, else none and a warning naming why.
pub(super) fn lenient_layout<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<LayoutFile>, D::Error> {
    let v = toml::Value::deserialize(d)?;
    match LayoutFile::deserialize(v) {
        Ok(l) => Ok(Some(l)),
        Err(e) => {
            tracing::warn!("ui.toml: [layout] dropped, one pane instead: {e}");
            Ok(None)
        }
    }
}

impl LayoutFile {
    pub(super) fn parse(self) -> LayoutPrefs {
        for key in self.unknown.keys() {
            tracing::warn!("ui.toml: unknown [layout] setting `{key}` ignored");
        }
        let panes = self.tree.as_ref().and_then(|t| {
            let Some(root) = t.node() else {
                tracing::warn!(
                    "ui.toml: pane tree dropped, one pane instead: a ratio is not a number"
                );
                return None;
            };
            let leaves = root.leaves();
            let mut seen = BTreeSet::new();
            // A pane twice in the tree has no place to be drawn, and two entries of one id
            // say two things of one pane: either way the tree is dropped.
            if !leaves.iter().all(|id| seen.insert(*id)) {
                tracing::warn!(
                    "ui.toml: pane tree dropped, one pane instead: a pane twice in the tree"
                );
                return None;
            }
            let mut seen = BTreeSet::new();
            if !self.panes.iter().all(|p| seen.insert(p.id)) {
                tracing::warn!(
                    "ui.toml: pane tree dropped, one pane instead: two [[layout.panes]] of one id"
                );
                return None;
            }
            let views: Vec<PanePrefs> = self
                .panes
                .iter()
                .map(PaneEntryFile::parse)
                .filter(|p| leaves.contains(&p.id))
                .collect();
            Some(PanesPrefs {
                focus: self.focus.map_or(leaves[0], PaneId),
                root,
                views,
            })
        });
        LayoutPrefs {
            panes,
            maximized: self.maximized,
            fullscreen: self.fullscreen,
            panes_only: self.panes_only,
            hidden: self.hidden.into_iter().collect(),
            freq: self.freq_hz.map_or_else(Default::default, freq_range),
        }
    }

    pub(super) fn from_prefs(l: &LayoutPrefs) -> Self {
        Self {
            focus: l.panes.as_ref().map(|p| p.focus.0),
            maximized: l.maximized,
            fullscreen: l.fullscreen,
            panes_only: l.panes_only,
            hidden: l.hidden.iter().cloned().collect(),
            freq_hz: (l.freq != FreqRange::default()).then_some([l.freq.lo, l.freq.hi]),
            tree: l.panes.as_ref().map(|p| NodeFile::of(&p.root)),
            panes: l
                .panes
                .as_ref()
                .map(|p| p.views.iter().map(PaneEntryFile::of).collect())
                .unwrap_or_default(),
            unknown: BTreeMap::new(),
        }
    }
}

/// A Dynamics pane's view, metric, toggles and picked step. Curves A and B are not kept:
/// they name trace ids of the session they were picked in, and the pane falls back to its
/// default pair, which every session has.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DynamicsFile {
    view: ac2_proto::model::layout::DynamicsView,
    metric: ac2_proto::model::layout::DynamicsMetric,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    step: Option<ac2_proto::model::layout::DynamicsStepPick>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    thd: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    all_levels: bool,
}

impl DynamicsFile {
    fn of(m: &ac2_scene::dynamics::DynamicsModes) -> Option<Self> {
        let d = ac2_scene::dynamics::DynamicsModes::default();
        let plain = m.view == d.view
            && m.metric == d.metric
            && m.step.is_none()
            && m.thd == d.thd
            && m.all_levels == d.all_levels;
        (!plain).then_some(Self {
            view: m.view,
            metric: m.metric,
            step: m.step,
            thd: m.thd,
            all_levels: m.all_levels,
        })
    }

    fn parse(&self) -> ac2_scene::dynamics::DynamicsModes {
        ac2_scene::dynamics::DynamicsModes {
            view: self.view,
            metric: self.metric,
            // A step edited to nonsense in the file picks the default step.
            step: self
                .step
                .filter(|s| s.level.0.is_finite() && s.burst.0.is_finite() && s.burst.0 > 0.0),
            thd: self.thd,
            all_levels: self.all_levels,
            ..Default::default()
        }
    }
}
