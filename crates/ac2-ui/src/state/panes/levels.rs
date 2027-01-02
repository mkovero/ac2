//! The level (vertical) axis of each pane: its own range, zoomed, panned, reset and fitted
//! by the keys and the wheel on that pane alone, so two panes of one kind (two transfer
//! measurements side by side) keep scales of their own. The frequency axis stays shared:
//! panes read against each other at the same frequencies.
//!
//! A range the operator set (zoom, pan, reset, fit) is kept with the panes: in the layout of
//! the measurement whose row brought them (`meas.layout`) and in `ui.toml`. A range framed
//! automatically is not: wherever the panes come back, a pane frames its first curve.

use std::collections::{BTreeMap, BTreeSet};

use ac2_proto::model::layout::{LayoutLevels, LevelRange};
use ac2_proto::model::{LevelScale, Measurement};
use ac2_proto::topic::{Stream, Topic};
use ac2_proto::units::{MeasId, TraceId};
use ac2_scene::axis::Range;
use ac2_scene::format;
use ac2_scene::view::{IrMode, IrPane, SweepMode, ViewState, level};

use super::follow::LevelFollow;
use crate::state::ir_nav::IrFit;
use crate::state::{AppState, PaneId, PaneKind, TransferView};

/// The panes' level axes as the app holds them: each pane's ranges, which of them the
/// operator set, and the spectrum panes' framing and following of what they show.
#[derive(Debug, Default)]
pub(in crate::state) struct LevelAxes {
    /// Each pane's level axis ranges, by pane: a pane not here draws on the defaults.
    pub(in crate::state) pane_levels: BTreeMap<PaneId, PaneLevels>,
    /// Spectrum panes whose level axis is framed for what they show, or set by the operator:
    /// a pane not here frames its next frame.
    pub(in crate::state) spectrum_hold: BTreeMap<PaneId, SpectrumHold>,
    /// The spectrum panes' level axes following their content.
    pub(in crate::state) level_follow: LevelFollow,
    /// The level ranges the operator set, by pane: each is stored with the panes and kept
    /// (never framed again automatically) until the pane shows another measurement.
    pub(in crate::state) level_set: BTreeSet<(PaneId, LevelSlot)>,
    /// The transfer and sweep panes' pictures as they were last framed ([`Framed`]): a
    /// pane whose picture differs from it frames its data, once it has some.
    pub(in crate::state) framed: BTreeMap<PaneId, Framed>,
    /// A frame came in with this message: only new data (a frame, or the stored curves of
    /// `Due::frame_traces`) can move the level off an automatically framed range, so only
    /// then is the curve scanned.
    pub(in crate::state) data_in: bool,
    /// Transfer panes whose live curve lies squeezed on an automatically framed range
    /// ([`level::squeezed`]), and since when (the app's clock).
    pub(in crate::state) squeezed: BTreeMap<PaneId, f64>,
    /// How many times a pane's curves were scanned for their levels.
    #[cfg(test)]
    pub(in crate::state) scans: std::sync::atomic::AtomicUsize,
}

/// Zoom factor of one level-zoom key press.
pub const LEVEL_ZOOM_FACTOR: f64 = 1.5;

/// The level axis ranges of one pane, dB: one per kind it may show (a pane keeps the
/// others while it shows another kind), the spectrum's one per scale.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaneLevels {
    pub transfer: Range,
    pub spectrum_dbfs: Range,
    pub spectrum_spl: Range,
    pub distortion: Range,
}

impl PaneLevels {
    /// The ranges `view` holds.
    pub fn of(view: &ViewState) -> Self {
        Self {
            transfer: view.tf.magnitude_db,
            spectrum_dbfs: view.spectrum.level,
            spectrum_spl: view.spectrum.level_spl,
            distortion: view.distortion.range_db,
        }
    }

    /// Puts the ranges on `view`, the one a pane is drawn with.
    pub fn apply(&self, view: &mut ViewState) {
        view.tf.magnitude_db = self.transfer;
        view.spectrum.level = self.spectrum_dbfs;
        view.spectrum.level_spl = self.spectrum_spl;
        view.distortion.range_db = self.distortion;
    }

    /// The range a pane of `kind` draws on; the spectrum's is the one for `scale`, the scale
    /// its curves are shown in ([`crate::scenes::spectrum_scale`]). The SPL pane has none.
    pub fn range(&self, kind: PaneKind, scale: LevelScale) -> Option<Range> {
        match kind {
            PaneKind::Transfer => Some(self.transfer),
            PaneKind::Spectrum => Some(match scale {
                LevelScale::Dbfs => self.spectrum_dbfs,
                LevelScale::DbSpl => self.spectrum_spl,
            }),
            PaneKind::Distortion => Some(self.distortion),
            PaneKind::Spl | PaneKind::Programme | PaneKind::Walk | PaneKind::Dynamics => None,
        }
    }

    fn range_mut(&mut self, kind: PaneKind, scale: LevelScale) -> Option<&mut Range> {
        match kind {
            PaneKind::Transfer => Some(&mut self.transfer),
            PaneKind::Spectrum => Some(match scale {
                LevelScale::Dbfs => &mut self.spectrum_dbfs,
                LevelScale::DbSpl => &mut self.spectrum_spl,
            }),
            PaneKind::Distortion => Some(&mut self.distortion),
            PaneKind::Spl | PaneKind::Programme | PaneKind::Walk | PaneKind::Dynamics => None,
        }
    }
}

impl Default for PaneLevels {
    fn default() -> Self {
        Self::of(&ViewState::default())
    }
}

/// One of a pane's level ranges ([`PaneLevels`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum LevelSlot {
    Transfer,
    SpectrumDbfs,
    SpectrumSpl,
    Distortion,
}

impl LevelSlot {
    const ALL: [LevelSlot; 4] = [
        LevelSlot::Transfer,
        LevelSlot::SpectrumDbfs,
        LevelSlot::SpectrumSpl,
        LevelSlot::Distortion,
    ];

    /// The range a pane of `kind` draws on in `scale`; the SPL pane has none.
    pub(in crate::state) fn of(kind: PaneKind, scale: LevelScale) -> Option<Self> {
        match kind {
            PaneKind::Transfer => Some(Self::Transfer),
            PaneKind::Spectrum => Some(match scale {
                LevelScale::Dbfs => Self::SpectrumDbfs,
                LevelScale::DbSpl => Self::SpectrumSpl,
            }),
            PaneKind::Distortion => Some(Self::Distortion),
            PaneKind::Spl | PaneKind::Programme | PaneKind::Walk | PaneKind::Dynamics => None,
        }
    }

    pub(in crate::state) fn get(self, l: &PaneLevels) -> Range {
        match self {
            Self::Transfer => l.transfer,
            Self::SpectrumDbfs => l.spectrum_dbfs,
            Self::SpectrumSpl => l.spectrum_spl,
            Self::Distortion => l.distortion,
        }
    }

    pub(in crate::state) fn set(self, l: &mut PaneLevels, r: Range) {
        match self {
            Self::Transfer => l.transfer = r,
            Self::SpectrumDbfs => l.spectrum_dbfs = r,
            Self::SpectrumSpl => l.spectrum_spl = r,
            Self::Distortion => l.distortion = r,
        }
    }

    fn wire(self, l: &mut LayoutLevels) -> &mut Option<LevelRange> {
        match self {
            Self::Transfer => &mut l.transfer,
            Self::SpectrumDbfs => &mut l.spectrum_dbfs,
            Self::SpectrumSpl => &mut l.spectrum_spl,
            Self::Distortion => &mut l.distortion,
        }
    }
}

/// A spectrum pane's level axis was framed, or set by the operator, while the pane showed
/// `shown`: it is left as it is until the pane shows something else. Whether the operator
/// set it is its slot's alone to say (`level_set`): one flag, so a layout received without a
/// range makes the pane's range automatic for a restarted run and the follower alike.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::state) struct SpectrumHold {
    shown: SpectrumShown,
}

/// What a spectrum pane's level axis is framed for: the measurement it shows, by name (the
/// identity a pane keeps across daemons, so a reconnect or a restarted daemon is no new
/// measurement), and the scale its curves are in (each scale has a range of its own).
pub(in crate::state) type SpectrumShown = (Option<String>, LevelScale);

/// A picture of a transfer or sweep pane as framed: the axis its view draws its data on,
/// and the data. Another view (G) or other data (a new measurement, a new sweep result)
/// is another picture, framed afresh: a range framed for one rarely suits the other.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::state) struct Framed {
    axis: FramedAxis,
    shown: Option<FramedData>,
}

/// The axis a pane's view frames its data on.
#[derive(Clone, Copy, Debug, PartialEq)]
enum FramedAxis {
    /// The level axis, in its slot of the pane's ranges.
    Level(LevelSlot),
    /// An impulse-response picture, drawn as `IrMode`.
    Ir(IrPane, IrMode),
}

/// What a pane's picture draws: the measurement by name (the identity a pane keeps across
/// daemons), or the sweep result.
#[derive(Clone, Debug, PartialEq)]
enum FramedData {
    Meas(String),
    Sweep(TraceId),
}

impl AppState {
    /// Pane `pane`'s level ranges (a pane never zoomed: the defaults).
    pub fn pane_levels(&self, pane: PaneId) -> PaneLevels {
        self.level_axes
            .pane_levels
            .get(&pane)
            .copied()
            .unwrap_or_default()
    }

    /// The level range pane `pane` draws on now, if its kind has a level axis.
    pub fn level_range(&self, pane: PaneId) -> Option<Range> {
        let scale = crate::scenes::spectrum_scale(self, pane);
        self.pane_levels(pane).range(self.layout.kind(pane), scale)
    }

    /// Sets the range pane `pane` draws on now to what `f` makes of it.
    pub(in crate::state) fn change_level(&mut self, pane: PaneId, f: impl FnOnce(Range) -> Range) {
        let kind = self.layout.kind(pane);
        let scale = crate::scenes::spectrum_scale(self, pane);
        let levels = self.level_axes.pane_levels.entry(pane).or_default();
        if let Some(r) = levels.range_mut(kind, scale) {
            *r = f(*r);
        }
    }

    /// A pane split off `from` starts on its ranges: both halves show what it did.
    pub(in crate::state) fn copy_levels(&mut self, from: PaneId, to: PaneId) {
        if let Some(l) = self.level_axes.pane_levels.get(&from).copied() {
            self.level_axes.pane_levels.insert(to, l);
        }
        if let Some(h) = self.level_axes.spectrum_hold.get(&from).cloned() {
            self.level_axes.spectrum_hold.insert(to, h);
        }
        for s in LevelSlot::ALL {
            if self.level_axes.level_set.contains(&(from, s)) {
                self.level_axes.level_set.insert((to, s));
            }
        }
        // The copy shows the picture already framed: it keeps the axes it took along.
        if let Some(f) = self.level_axes.framed.get(&from).cloned() {
            self.level_axes.framed.insert(to, f);
        }
    }

    /// Ranges of panes no longer in the layout go; those of a rig's screen kept while
    /// another rig is shown stay, so that screen comes back as it was left.
    pub(in crate::state) fn prune_levels(&mut self) {
        let views = &self.layout.views;
        let screens = &self.others.screens;
        let kept = |id: &PaneId| {
            views.contains_key(id) || screens.values().any(|s| s.layout.views.contains_key(id))
        };
        self.level_axes.pane_levels.retain(|id, _| kept(id));
        self.level_axes.spectrum_hold.retain(|id, _| kept(id));
        self.level_axes.level_set.retain(|(id, _)| kept(id));
        self.level_axes.framed.retain(|id, _| kept(id));
        self.level_axes.squeezed.retain(|id, _| kept(id));
    }

    /// The ranges the operator set on pane `pane`, as the panes are kept.
    pub fn operator_levels(&self, pane: PaneId) -> LayoutLevels {
        let l = self.pane_levels(pane);
        let mut w = LayoutLevels::default();
        for s in LevelSlot::ALL {
            if self.level_axes.level_set.contains(&(pane, s)) {
                let r = s.get(&l);
                *s.wire(&mut w) = Some(LevelRange { lo: r.lo, hi: r.hi });
            }
        }
        w
    }

    /// Pane `pane` (just on screen) takes the ranges the operator set on it when its panes
    /// were kept; the others are framed when it first shows a curve.
    pub(in crate::state) fn set_operator_levels(&mut self, pane: PaneId, w: &LayoutLevels) {
        // Just on screen: its first picture is drawn on the ranges set here.
        self.level_axes.framed.remove(&pane);
        let mut w = *w;
        let mut l = self.pane_levels(pane);
        for s in LevelSlot::ALL {
            if let Some(r) = *s.wire(&mut w) {
                s.set(&mut l, Range::new(r.lo, r.hi));
                self.level_axes.level_set.insert((pane, s));
            } else {
                self.level_axes.level_set.remove(&(pane, s));
            }
        }
        if l == PaneLevels::default() {
            self.level_axes.pane_levels.remove(&pane);
        } else {
            self.level_axes.pane_levels.insert(pane, l);
        }
    }

    /// What spectrum pane `pane`'s level axis frames now.
    fn spectrum_shown(&self, pane: PaneId) -> SpectrumShown {
        (
            self.pane_meas(pane).map(|m| m.config.name.clone()),
            crate::scenes::spectrum_scale(self, pane),
        )
    }

    /// The operator set pane `pane`'s level axis: it is kept with the panes, and a spectrum
    /// pane keeps it until it shows another measurement.
    fn hold_level(&mut self, pane: PaneId) {
        self.hold_level_as(pane, true);
    }

    /// Pane `pane`'s level axis is framed for what it shows now and kept so until it shows
    /// something else; `operator`: as a range the operator set (kept with the panes, never
    /// followed), else automatic.
    fn hold_level_as(&mut self, pane: PaneId, operator: bool) {
        // A 3D view's heights are this range: its scale shows while it changes.
        self.poke_axes3d(pane);
        let scale = crate::scenes::spectrum_scale(self, pane);
        if let Some(s) = LevelSlot::of(self.layout.kind(pane), scale) {
            if operator {
                self.level_axes.level_set.insert((pane, s));
            } else {
                self.level_axes.level_set.remove(&(pane, s));
            }
        }
        if self.layout.kind(pane) != PaneKind::Spectrum {
            return;
        }
        let shown = self.spectrum_shown(pane);
        self.level_axes
            .spectrum_hold
            .insert(pane, SpectrumHold { shown });
    }

    /// Pane `pane`'s level axis frames `fit`, as Shift+Home does. A spectrum
    /// pane whose axis follows its content stays automatic: a fit means "frame what is
    /// shown", which following keeps doing, and a stored snapshot of it would freeze the
    /// very thing asked to track; its group frames again with it. Otherwise the fit is the
    /// operator's range.
    pub(in crate::state) fn fit_level(&mut self, pane: PaneId, fit: Range) {
        let follows = self.prefs.level_follow && self.layout.kind(pane) == PaneKind::Spectrum;
        self.hold_level_as(pane, !follows);
        self.change_level(pane, |_| fit);
        if follows {
            self.follow_refit(pane, super::follow::Refit::Fit);
        }
    }

    /// Every pane's level axis is back at its default by the operator's hand: kept so.
    pub(in crate::state) fn hold_all_levels(&mut self) {
        for pane in self.layout.root.leaves() {
            self.hold_level(pane);
        }
    }

    // ----- reducer -----------------------------------------------------------------------

    /// Pane `pane` draws a level axis now. The level axis is the magnitude's: the transfer
    /// pane's phase, coherence, alignment and IR views do not draw it (the alignment's
    /// summation axis is fixed).
    pub fn draws_level_axis(&self, pane: PaneId) -> bool {
        let Some(v) = self.layout.view(pane) else {
            return false;
        };
        match v.kind {
            PaneKind::Distortion => v.modes.sweep == ac2_scene::view::SweepMode::Response,
            PaneKind::Transfer => v.modes.transfer == crate::state::TransferView::Magnitude,
            PaneKind::Spectrum => true,
            PaneKind::Spl | PaneKind::Programme | PaneKind::Walk | PaneKind::Dynamics => false,
        }
    }

    /// The pane the level keys act on (the focused one), or why not.
    fn level_target(&mut self) -> Option<PaneId> {
        if !self.draws_level_axis(self.layout.focus) {
            let f = self.layout.focused();
            let what = match f.kind {
                PaneKind::Transfer => format!("{} ({})", f.title(), f.modes.transfer.label()),
                _ => f.title().to_owned(),
            };
            self.warn(format!("{what} has no level axis to zoom"));
            return None;
        }
        Some(self.layout.focus)
    }

    /// Zoom pane `pane`'s level axis by `factor` (> 1 in) about `about` (dB; `None`: the
    /// middle).
    pub(in crate::state) fn level_zoom(&mut self, pane: PaneId, about: Option<f64>, factor: f64) {
        // A range that is not on screen is not changed behind the operator's back.
        if !self.draws_level_axis(pane) {
            return;
        }
        self.hold_level(pane);
        self.change_level(pane, |r| {
            level::zoom(r, about.unwrap_or((r.lo + r.hi) / 2.0), factor)
        });
    }

    /// Pan pane `pane`'s level axis by `db`.
    pub(in crate::state) fn level_pan(&mut self, pane: PaneId, db: f64) {
        if !self.draws_level_axis(pane) {
            return;
        }
        self.hold_level(pane);
        self.change_level(pane, |r| level::pan(r, db));
    }

    pub(in crate::state) fn level_key(&mut self, c: crate::keys::CommandId) {
        use crate::keys::CommandId as C;
        let Some(p) = self.level_target() else {
            return;
        };
        let Some(r) = self.level_range(p) else {
            return;
        };
        let kind = self.layout.kind(p);
        match c {
            C::LevelZoomIn => self.level_zoom(p, None, LEVEL_ZOOM_FACTOR),
            C::LevelZoomOut => self.level_zoom(p, None, 1.0 / LEVEL_ZOOM_FACTOR),
            C::LevelPanUp => self.level_pan(p, level::pan_step(r)),
            C::LevelPanDown => self.level_pan(p, -level::pan_step(r)),
            C::LevelReset => {
                let scale = crate::scenes::spectrum_scale(self, p);
                if let Some(d) = PaneLevels::default().range(kind, scale) {
                    self.hold_level(p);
                    self.change_level(p, |_| d);
                }
            }
            C::LevelFit => match self.level_fit(p) {
                Some(fit) => {
                    self.fit_level(p, fit);
                    self.toast(format!(
                        "{}: level {} … {} dB",
                        kind.title(),
                        format::fixed(fit.lo, 0),
                        format::fixed(fit.hi, 0)
                    ));
                }
                None => self.warn(format!("{}: no curve shown to fit", kind.title())),
            },
            _ => {}
        }
    }

    /// Every pane of `kind` frames what it shows on its level axis, as Shift+Home does.
    fn fit_panes(&mut self, kind: PaneKind) {
        for pane in self.layout.root.leaves() {
            if self.layout.kind(pane) != kind {
                continue;
            }
            self.frame_level(pane);
        }
    }

    /// Pane `pane`'s level axis frames what it shows, as Shift+Home does, as an automatic
    /// range (no longer one the operator set); `false` when it shows nothing to frame.
    fn frame_level(&mut self, pane: PaneId) -> bool {
        let Some(fit) = self.level_fit(pane) else {
            return false;
        };
        let scale = crate::scenes::spectrum_scale(self, pane);
        if let Some(s) = LevelSlot::of(self.layout.kind(pane), scale) {
            self.level_axes.level_set.remove(&(pane, s));
        }
        self.change_level(pane, |_| fit);
        true
    }

    /// G took focused spectrum pane `pane` to another view: its level axis frames what it
    /// shows, as Shift+Home does (now, or with its next frame when nothing is in yet); a
    /// range the operator set stays.
    pub(in crate::state) fn frame_spectrum_view(&mut self, pane: PaneId) {
        let scale = crate::scenes::spectrum_scale(self, pane);
        let set = LevelSlot::of(PaneKind::Spectrum, scale)
            .is_some_and(|s| self.level_axes.level_set.contains(&(pane, s)));
        if set {
            return;
        }
        self.level_axes.spectrum_hold.remove(&pane);
        self.fit_first_shows();
    }

    /// The picture transfer or sweep pane `pane` draws now, if its view has an axis that
    /// Shift+Home frames (the magnitude, a sweep's response, an impulse response); the
    /// phase, coherence, alignment and room views are on fixed scales.
    fn framing(&self, pane: PaneId) -> Option<Framed> {
        let v = self.layout.view(pane)?;
        let (axis, shown) = match v.kind {
            PaneKind::Transfer => {
                let axis = match v.modes.transfer {
                    TransferView::Magnitude => FramedAxis::Level(LevelSlot::Transfer),
                    TransferView::Ir(m) => FramedAxis::Ir(IrPane::Live, m),
                    _ => return None,
                };
                let shown = self
                    .pane_meas(pane)
                    .map(|m| FramedData::Meas(m.config.name.clone()));
                (axis, shown)
            }
            PaneKind::Distortion => {
                let run = self.pane_sweep(pane).map(|(t, _)| t);
                let axis = match v.modes.sweep {
                    SweepMode::Response => FramedAxis::Level(LevelSlot::Distortion),
                    // Without an IR the pane draws the response's view, on its keys.
                    SweepMode::Ir(m) if run.is_some_and(|t| t.sweep.is_some()) => {
                        FramedAxis::Ir(IrPane::Sweep, m)
                    }
                    _ => return None,
                };
                (axis, run.map(|t| FramedData::Sweep(t.meta.id)))
            }
            PaneKind::Spectrum
            | PaneKind::Spl
            | PaneKind::Programme
            | PaneKind::Walk
            | PaneKind::Dynamics => return None,
        };
        Some(Framed { axis, shown })
    }

    /// The stored curves that came in from the rig in `slot` with this pass are all in: its
    /// panes are framed for them, once.
    pub fn frame_arrived_traces(&mut self, slot: u32) {
        let Some(rig) = self.rig_in_slot(slot).filter(|r| r.due.frame_traces) else {
            return;
        };
        let id = rig.id;
        self.visit(id, Self::frame_new_pictures);
    }

    /// After each message but a stored curve's ([`Self::frame_arrived_traces`]): each
    /// transfer and sweep pane whose picture is new — another view (G), another measurement
    /// or sweep result, or just on screen — frames it as Shift+Home does, once its data is in. A level range the operator set in that view
    /// stays until the pane shows other data; an impulse response's axes, each pane's own
    /// and never told apart from a default, frame on every entry, on the focused pane (the
    /// one whose picture changes: a key or the mouse acts on it).
    pub(in crate::state) fn frame_new_pictures(&mut self) {
        let frame = std::mem::take(&mut self.level_axes.data_in);
        let data_in = std::mem::take(&mut self.rig.due.frame_traces) || frame;
        for pane in self.layout.root.leaves() {
            // A pane is framed with the messages of the rig it shows, that rig's data in
            // `rig`: with another rig there it reads as showing nothing, and would be framed
            // afresh, Shift+Home over the operator's range, on every return.
            if self.layout.view(pane).is_some_and(|v| !self.ours(v)) {
                continue;
            }
            let Some(now) = self.framing(pane) else {
                self.level_axes.framed.remove(&pane);
                continue;
            };
            let was = self.level_axes.framed.get(&pane);
            if was == Some(&now) {
                // The same picture, framed automatically: once the level moved off the range
                // ([`level::left`]: the peak well above the top, or the whole curve below
                // the bottom) or lies squeezed at its bottom for a while
                // ([`level::squeezed`]), it frames again, as Shift+Home would. A range the
                // operator set stays held.
                let automatic = matches!(now.axis, FramedAxis::Level(slot)
                    if !self.level_axes.level_set.contains(&(pane, slot)));
                if !automatic {
                    self.level_axes.squeezed.remove(&pane);
                } else if data_in && let Some(r) = self.level_range(pane) {
                    let values = self.level_values(pane);
                    if level::left(r, values.iter().copied())
                        || self.squeezed_long(pane, r, &values)
                    {
                        self.level_axes.squeezed.remove(&pane);
                        self.frame_level(pane);
                    }
                }
                continue;
            }
            self.level_axes.squeezed.remove(&pane);
            let framed = match now.axis {
                FramedAxis::Level(slot) => {
                    let set = self.level_axes.level_set.contains(&(pane, slot));
                    let other_data = now.shown.is_some()
                        && was.is_some_and(|w| w.axis == now.axis && w.shown.is_some());
                    if set && !other_data {
                        // Kept as set; data still to come is framed on it too.
                        now.shown.is_some()
                    } else {
                        // Set for other data: no longer the operator's for this.
                        self.level_axes.level_set.remove(&(pane, slot));
                        self.frame_level(pane)
                    }
                }
                FramedAxis::Ir(p, _) if pane == self.layout.focus => match self.ir_fit_of(p) {
                    IrFit::Framed(fit) => {
                        self.frame_ir(fit);
                        true
                    }
                    IrFit::NoFrame | IrFit::NoCurve => false,
                },
                // The IR axes are the focused pane's: another pane's picture leaves them.
                FramedAxis::Ir(..) => true,
            };
            // Not framed yet (no data): the picture is new until it is.
            if framed {
                self.level_axes.framed.insert(pane, now);
            } else {
                self.level_axes.framed.remove(&pane);
            }
        }
    }

    /// Whether transfer pane `pane`, drawing `values` on `r`, has lain squeezed for
    /// [`level::SQUEEZED_HOLD_S`]. Only while its measurement takes in new sound: a curve
    /// stopped, late or held over a pause says nothing new of where the level is. A sweep
    /// pane's curves are results, each framed as it comes.
    fn squeezed_long(&mut self, pane: PaneId, r: Range, values: &[f64]) -> bool {
        let measured = self
            .pane_meas(pane)
            .filter(|m| m.running)
            .and_then(|m| crate::scenes::frame(self, m.id, Stream::Tf))
            .is_some_and(|f| {
                let new = |tf: &ac2_proto::frame::TfFrame| tf.meta.stale.is_empty();
                !f.stale && matches!(&f.frame.data, ac2_proto::FrameData::Tf(tf) if new(tf))
            });
        if !measured || !level::squeezed(r, values.iter().copied()) {
            self.level_axes.squeezed.remove(&pane);
            return false;
        }
        let now = self.now_s;
        let since = *self.level_axes.squeezed.entry(pane).or_insert(now);
        now - since >= level::SQUEEZED_HOLD_S
    }

    /// A frame is in: each spectrum pane showing something it has not framed yet frames it
    /// on its level axis, as Shift+Home does (frequency left as it is: the axis is shared,
    /// and another pane's measurement would lose its zoom). A level range kept from another
    /// measurement or the defaults rarely suits this one, so each first show begins framed;
    /// a range the operator set stays until the pane shows another measurement.
    pub(in crate::state) fn fit_first_shows(&mut self) {
        self.rearm_started_spectra();
        for pane in self.layout.root.leaves() {
            // Another rig's pane reads as showing nothing here: noted so, the operator's
            // range on it would be taken for one set for other data and framed over.
            if self.layout.view(pane).is_some_and(|v| !self.ours(v)) {
                continue;
            }
            // A pane waiting for its remembered measurement has nothing to frame yet.
            if self.layout.kind(pane) != PaneKind::Spectrum
                || self.rig.pending.pane_meas.contains_key(&pane)
            {
                continue;
            }
            let shown = self.spectrum_shown(pane);
            let hold = self.level_axes.spectrum_hold.get(&pane);
            if hold.is_some_and(|h| h.shown == shown) {
                continue;
            }
            let slot = LevelSlot::of(PaneKind::Spectrum, shown.1);
            let set = slot.is_some_and(|s| self.level_axes.level_set.contains(&(pane, s)));
            // A pane just put on screen with a range the operator set (the panes kept with a
            // measurement, or in ui.toml) shows its first curve on it: that range is the
            // operator's, framed for this curve already.
            if hold.is_none() && set {
                self.level_axes
                    .spectrum_hold
                    .insert(pane, SpectrumHold { shown });
                continue;
            }
            let Some(fit) = self.level_fit(pane) else {
                continue;
            };
            if let Some(s) = slot {
                self.level_axes.level_set.remove(&(pane, s));
            }
            self.change_level(pane, |_| fit);
            self.level_axes
                .spectrum_hold
                .insert(pane, SpectrumHold { shown });
            // Another measurement, or a new run of it: a new signal history.
            self.follow_refit(pane, super::follow::Refit::NewSignal);
        }
    }

    /// A started spectrum / RTA measurement's first new frame is in: panes framed
    /// automatically on its last run frame it again, unless their range follows the content
    /// (that follows the new run from the range held over the stop). A new run is often a
    /// new signal (another source, another gain); a range the operator set stays.
    fn rearm_started_spectra(&mut self) {
        let started = arrived(&self.rig, &self.rig.folded.spectrum_fit);
        for id in started {
            self.rig.folded.spectrum_fit.remove(&id);
            // A following range resumes from where the stop held it: the run's first frames
            // (an average filling up) are no level to frame, and following moves it once
            // the content says so.
            if !self.prefs.level_follow {
                self.rearm_panes_of(id, false);
            }
        }
        // A generator started or stopped: the content changed by tens of dB, which no
        // gentle follow move puts right soon (the way down takes minutes). Firing is no
        // input on the plot, so it frames at once, following or not; a pane the operator
        // works on keeps its range for the hands-off time, and the follower takes it after.
        let edged = arrived(&self.rig, &self.rig.folded.gen_refit);
        for id in edged {
            self.rig.folded.gen_refit.remove(&id);
            self.rearm_panes_of(id, true);
        }
    }

    /// The automatic panes showing measurement `id` frame it again on their next look
    /// (`fit_first_shows`); with `hands_off`, not a pane the operator works on now.
    fn rearm_panes_of(&mut self, id: MeasId, hands_off: bool) {
        let Some(name) = self.meas(id).map(|m| m.config.name.clone()) else {
            return;
        };
        let set = &self.level_axes.level_set;
        let rearmed: Vec<PaneId> = self
            .level_axes
            .spectrum_hold
            .iter()
            .filter(|(p, h)| {
                h.shown.0.as_ref() == Some(&name)
                    && LevelSlot::of(PaneKind::Spectrum, h.shown.1)
                        .is_none_or(|s| !set.contains(&(**p, s)))
            })
            .map(|(p, _)| *p)
            .filter(|p| !(hands_off && self.hands_on(*p)))
            .collect();
        for p in rearmed {
            self.level_axes.spectrum_hold.remove(&p);
        }
    }

    /// A finished sweep's data is in: the sweep panes' level axes frame its harmonics and
    /// THD, as Shift+Home does (frequency left as it is). Distortion levels differ by tens
    /// of dB from one device or drive level to the next, so a range kept from the last
    /// result often shows the new one off the plot. Only once per result: a zoom after it
    /// stays until the next sweep.
    pub(in crate::state) fn fit_new_sweep(&mut self) {
        let Some(id) = self.rig.sweep.fit else {
            return;
        };
        if !self.rig.traces.contains_key(&id) {
            return;
        }
        self.rig.sweep.fit = None;
        let shown = self.layout.root.leaves().into_iter().any(|p| {
            self.layout.kind(p) == PaneKind::Distortion
                && self.pane_sweep(p).map(|(t, _)| t.meta.id) == Some(id)
        });
        if !shown {
            return;
        }
        self.fit_panes(PaneKind::Distortion);
    }

    /// What a fit frames pane `pane`'s level axis to (Shift+Home, a first show): a
    /// spectrum pane's with the room above its content a follow move leaves
    /// ([`ac2_scene::view::follow::fit`]), so its axis does not move up at once.
    pub(in crate::state) fn level_fit(&self, pane: PaneId) -> Option<Range> {
        let values = self.level_values(pane);
        if self.layout.kind(pane) == PaneKind::Spectrum {
            ac2_scene::view::follow::fit(values)
        } else {
            level::fit(values)
        }
    }

    /// Every level pane `pane` draws in the shown frequency range, as drawn (offsets
    /// included).
    pub(in crate::state) fn level_values(&self, pane: PaneId) -> Vec<f64> {
        #[cfg(test)]
        (self.level_axes.scans).fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let (lo, hi) = (self.view.freq.lo, self.view.freq.hi);
        let mut v = Vec::new();
        let mut add = |freqs: &[f64], vals: &[f32], offset: f64| {
            v.extend(
                freqs
                    .iter()
                    .zip(vals)
                    .filter(|(f, _)| **f >= lo && **f <= hi)
                    .map(|(_, x)| f64::from(*x) + offset),
            );
        };
        let live = |stream: Stream, m: &Measurement| {
            let d = self.rig.data.as_ref()?;
            let f = d.latest.get(&Topic::Data { meas: m.id, stream })?;
            let g = d.grids.get(&f.frame.stamp.grid_id?)?;
            Some((f.frame.clone(), g.centres()))
        };
        let shown = self.pane_meas(pane);
        match self.layout.kind(pane) {
            kind @ (PaneKind::Transfer | PaneKind::Spectrum) => {
                for m in self.measurements().into_iter().filter(|m| {
                    self.live_on_pane(kind, m, shown) || self.live_compared_on(kind, m, pane)
                }) {
                    let Some(stream) = m.config.kind.stream() else {
                        continue;
                    };
                    if let Some((f, freqs)) = live(stream, m) {
                        let level = match &f.data {
                            ac2_proto::FrameData::Tf(tf) => &tf.mag,
                            ac2_proto::FrameData::Spec(s) => &s.level,
                            ac2_proto::FrameData::Rta(r) => &r.level,
                            _ => continue,
                        };
                        add(&freqs, level, self.meas_offset(m.id));
                    }
                }
                for (t, g) in self.rig.traces.values() {
                    if self.on_pane(kind, &t.meta, shown)
                        || self.trace_compared_on(kind, &t.meta, pane)
                    {
                        add(&g.centres(), &t.mag_db, t.meta.edit.offset.0);
                    }
                }
            }
            PaneKind::Distortion => {
                let runs = self
                    .pane_sweep(pane)
                    .into_iter()
                    .chain(self.compared_sweeps(pane));
                for (t, g) in runs {
                    let Some(s) = &t.sweep else {
                        continue;
                    };
                    let freqs = g.centres();
                    for c in s.harmonics.iter().map(|h| &h.curve).chain([&s.thd]) {
                        add(&freqs, &c.level_db, 0.0);
                        add(&freqs, &c.floor_db, 0.0);
                    }
                }
            }
            PaneKind::Spl | PaneKind::Programme | PaneKind::Walk | PaneKind::Dynamics => {}
        }
        v
    }
}

impl AppState {
    /// The frequency range Home goes to: the audio band, up to the Nyquist frequency of the
    /// shown rig's session when it samples above 48 kHz ([`FreqRange::home`]).
    pub(in crate::state) fn freq_home(&self) -> ac2_scene::view::FreqRange {
        ac2_scene::view::FreqRange::home(self.shown_rate())
    }

    /// After each message: a session opened at another rate has another home range, and a
    /// view still on the old one goes to the new. A range the operator zoomed or panned to
    /// stays, cut at the new rate's Nyquist frequency when it reaches above (a range kept
    /// from a 96 kHz session, or from the last run, shows nothing up there on a 48 kHz one).
    pub(in crate::state) fn follow_freq_home(&mut self) {
        // The axis is the screen's: a rig in the background, in `rig` for its message, has
        // no say in it, and its own range comes on screen when it is shown.
        if self.others.visiting.is_some() {
            return;
        }
        // Any navigation off the cut makes the shown range the operator's: the wider one is
        // forgotten here, after the message that moved, so a later return to exactly the
        // cut's range is that new choice and does not bring the old wide range back.
        if self
            .freq_uncut
            .is_some_and(|(cut, _)| cut != self.nav.target)
        {
            self.freq_uncut = None;
        }
        let home = self.freq_home();
        if home != self.freq_home {
            if self.nav.target == self.freq_home {
                self.nav.set_target(home);
            }
            self.freq_home = home;
        }
        let rate = self.shown_rate();
        if rate.is_some() && rate != self.freq_rate {
            self.freq_rate = rate;
            // The operator's range, not the cut a slower rig made of it.
            let chosen = self.chosen_freq();
            let cut = self.freq_shown(chosen);
            self.freq_uncut = (cut != chosen).then_some((cut, chosen));
            if cut != self.nav.target {
                self.nav = crate::anim::FreqNav::new(cut);
                self.view.freq = cut;
            }
        }
    }

    /// The frequency range the operator chose: the one shown, unless it is a rig's cut of
    /// a wider one ([`AppState::freq_uncut`], dropped once the view leaves the cut), which is
    /// what was chosen.
    pub(in crate::state) fn chosen_freq(&self) -> ac2_scene::view::FreqRange {
        match self.freq_uncut {
            Some((cut, chosen)) if cut == self.nav.target => chosen,
            _ => self.nav.target,
        }
    }
}

/// The measurements in `waiting` (each with the frame shown when it was noted) whose newest
/// frame is another one by now.
fn arrived(
    rig: &crate::state::RigState,
    waiting: &BTreeMap<MeasId, Option<std::sync::Arc<ac2_proto::Frame>>>,
) -> Vec<MeasId> {
    waiting
        .iter()
        .filter(|(id, shown)| {
            rig.spectrum_frame(**id).is_some_and(|f| {
                shown
                    .as_ref()
                    .is_none_or(|old| !std::sync::Arc::ptr_eq(old, &f.frame))
            })
        })
        .map(|(id, _)| *id)
        .collect()
}
