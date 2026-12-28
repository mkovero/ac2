//! Which global commands a pane's right-click menu lists: those that can do something on
//! that pane now, each with the state it changes ([`crate::pane_menu`] places them).

use ac2_proto::model::{MeasKind, TraceKind};
use ac2_scene::format;

use super::panes::{Axis, PaneNode};
use super::{AppState, PaneId, PaneKind};
use crate::keys::CommandId;
use crate::pane_menu::Extra;

impl AppState {
    /// The global commands about pane `p` that can act on it now. The global keys act on the
    /// shown rig, so what is about a measurement or a trace is listed on that rig's panes
    /// alone.
    pub fn pane_extras(&self, p: PaneId) -> Vec<Extra> {
        use CommandId as C;
        let Some(v) = self.layout.view(p) else {
            return Vec::new();
        };
        let ours = self.ours(v);
        let several = self.layout.root.leaves().len() > 1;
        let mut out = Vec::new();
        let mut add = |command, state| out.push(Extra { command, state });

        let chrome = v.modes.chrome;
        let shown = match v.kind {
            PaneKind::Spl => chrome.spl_name(),
            PaneKind::Programme => chrome.programme_name(),
            _ => chrome.name(),
        };
        add(C::PlotChrome, Some(shown.to_owned()));
        if self.zooms(p) {
            add(C::ResetView, None);
        }
        if ours && self.draws_level_axis(p) {
            let range = self
                .level_range(p)
                .map(|r| format!("{} … {} dB", format::fixed(r.lo, 0), format::fixed(r.hi, 0)));
            add(C::LevelFit, range);
        }

        if ours && v.kind.draws_curves() && self.pane_steps_meas(p).is_none() {
            // A pane led by one curve keeps it: it is not what is compared.
            let behind = v.with.len() - usize::from(v.meas.is_none() && !v.with.is_empty());
            if !self.tick_rows(p).is_empty() {
                add(C::Compare, Some(behind.to_string()).filter(|_| behind > 0));
            }
            if behind > 0 {
                add(C::ClearCompare, None);
            }
        }

        // The IR view draws the shown trace, which need not be the one selected.
        if let Some(t) = self
            .selected_trace_on(p)
            .filter(|t| ours && self.rig.selected_trace == Some(t.id))
        {
            let slot = (t.edit.slot).map_or("no slot".to_owned(), |n| format!("slot {n}"));
            add(C::TraceSlot, Some(slot));
            // A target has no mic, and columns captured with a curve keep it.
            let in_columns = t.mic.as_ref().is_some_and(|m| m.curve.is_some());
            if t.kind != TraceKind::Target && !in_columns {
                let curve = (t.mic_curve.as_ref()).map_or("none".to_owned(), |m| {
                    ac2_scene::cal::curve_name(&m.mic, &m.curve.label)
                });
                add(C::TraceMicCurve, Some(curve));
            }
        }

        let alone = self.layout.maximized;
        let maximised = if alone {
            "this pane alone"
        } else {
            "all panes"
        };
        add(C::MaximisePane, several.then(|| maximised.to_owned()));
        let window = if self.fullscreen { "on" } else { "off" };
        add(C::Fullscreen, Some(window.to_owned()));
        add(C::PanesOnly, None);
        let stacks = match v.kind {
            PaneKind::Transfer if v.has_content() => self.pane_meas(p),
            _ if !v.has_content() => self.rig.selected.and_then(|id| self.meas(id)),
            _ => None,
        };
        if ours && stacks.is_some_and(|m| matches!(m.config.kind, MeasKind::Transfer { .. })) {
            add(C::TransferStack, None);
        }
        if let Some((path, _)) = self.layout.root.parent_of(p)
            && let Some(PaneNode::Split { axis, .. }) = self.layout.root.at(&path)
        {
            let lie = match axis {
                Axis::Row => "side by side",
                Axis::Column => "stacked",
            };
            add(C::TurnSplit, Some(lie.to_owned()));
        }
        if several {
            add(C::ClosePane, None);
        }
        out
    }

    /// Whether Home has a zoom, a camera or a time axis to reset on pane `p`.
    fn zooms(&self, p: PaneId) -> bool {
        match self.layout.kind(p) {
            PaneKind::Transfer | PaneKind::Spectrum | PaneKind::Distortion => true,
            PaneKind::Spl => self.leq_strip_on(p),
            PaneKind::Programme | PaneKind::Walk | PaneKind::Dynamics => false,
        }
    }
}
