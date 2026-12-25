//! A drag or wheel gesture on the panes and another client's layout that came while it
//! went on: the two merged once it rests.

use ac2_proto::model::PaneLayout;
use ac2_proto::model::layout as wire;

use crate::state::*;

/// A drag or wheel gesture on the panes, sent once it rests ([`super::DRAG_REST_S`]).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Gesture {
    /// The panes before its first step.
    pub(super) base: PaneLayout,
    /// The panes after its latest step.
    pub(super) ours: PaneLayout,
    /// Another client's layout of the measurement that came while it went on: the latest.
    pub(super) theirs: Theirs,
}

/// What another client did to the measurement's layout while a gesture went on. A cleared
/// layout is an arrival like any other: kept apart from "nothing came", so the gesture's
/// store never lands on a copy the other client cleared.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Theirs {
    /// Nothing came: the gesture's layout is stored as it is.
    Nothing,
    /// Their layout, the latest that came.
    Layout(PaneLayout),
    /// They cleared the measurement's layout, latest.
    Cleared,
}

impl Theirs {
    /// What came, from the measurement's layout as the daemon now has it.
    pub(super) fn arrived(l: Option<PaneLayout>) -> Self {
        l.map_or(Self::Cleared, Self::Layout)
    }
}

/// What a pane is, whatever it shows it with: its kind and what it shows.
fn same_pane(a: &wire::LayoutPane, b: &wire::LayoutPane) -> bool {
    a.kind == b.kind && a.content == b.content
}

/// `a` and `b` split the same way, with the same panes in the same places (ratios and
/// pane settings aside).
fn same_structure(a: &PaneLayout, b: &PaneLayout) -> bool {
    match (a, b) {
        (PaneLayout::Pane { pane: a }, PaneLayout::Pane { pane: b }) => same_pane(a, b),
        (
            PaneLayout::Split {
                axis: xa,
                a: aa,
                b: ab,
                ..
            },
            PaneLayout::Split {
                axis: xb,
                a: ba,
                b: bb,
                ..
            },
        ) => xa == xb && same_structure(aa, ba) && same_structure(ab, bb),
        _ => false,
    }
}

/// What the gesture (`base` → `ours`) changed carried onto `out`, place by place: a split's
/// ratio, a pane's IR axes, frequency axis, level axes and plates (all a gesture moves). The
/// three have the same structure.
fn carry(base: &PaneLayout, ours: &PaneLayout, out: &mut PaneLayout) {
    match (base, ours, out) {
        (
            PaneLayout::Pane { pane: b },
            PaneLayout::Pane { pane: o },
            PaneLayout::Pane { pane: t },
        ) => {
            if b.display.ir_axes != o.display.ir_axes {
                t.display.ir_axes = o.display.ir_axes;
            }
            if b.display.freq_hz != o.display.freq_hz {
                t.display.freq_hz = o.display.freq_hz;
            }
            if b.levels != o.levels {
                t.levels = o.levels;
            }
            if b.plates != o.plates {
                t.plates = o.plates;
            }
        }
        (
            PaneLayout::Split {
                ratio: rb,
                a: ba,
                b: bb,
                ..
            },
            PaneLayout::Split {
                ratio: ro,
                a: oa,
                b: ob,
                ..
            },
            PaneLayout::Split {
                ratio: rt,
                a: ta,
                b: tb,
                ..
            },
        ) => {
            if rb != ro {
                *rt = *ro;
            }
            carry(ba, oa, ta);
            carry(bb, ob, tb);
        }
        _ => {}
    }
}

/// Another client's layout `theirs` with this app's gesture (`base` → `ours`) on top, when
/// `theirs` has the same panes in the same places as `base`: then each change of the
/// gesture lands on the pane or split it was made on, and the rest is theirs. Laid out
/// otherwise (a pane added, removed, moved or showing something else) there is no telling
/// which of their panes the gesture's was, and `None`: theirs stands whole. An axis zoom
/// lost is redone in a moment; one put on another pane misleads.
pub(super) fn merge_gesture(
    base: &PaneLayout,
    ours: &PaneLayout,
    theirs: &PaneLayout,
) -> Option<PaneLayout> {
    if !(same_structure(base, theirs) && same_structure(base, ours)) {
        return None;
    }
    let mut out = theirs.clone();
    carry(base, ours, &mut out);
    Some(out)
}

impl AppState {
    /// A dragged split resting long enough: sent.
    pub(in crate::state) fn layout_drag_due(&mut self, out: &mut Vec<Request>) {
        if self
            .rig
            .layout_queue
            .due
            .as_ref()
            .is_some_and(|(_, at)| self.now_s >= *at)
        {
            self.flush_layout_drag(out);
        }
    }

    /// A dragged split sent now (before anything else changes the panes). Another
    /// client's layout that came meanwhile is shown with the gesture on top and that is
    /// stored, or shown alone where the two cannot be merged ([`merge_gesture`]); panes that
    /// are no longer the measurement's own (another row chosen meanwhile) still store the
    /// gesture's last layout, so its edit is not lost. A measurement deleted meanwhile has no layout to
    /// store.
    pub(in crate::state) fn flush_layout_drag(&mut self, out: &mut Vec<Request>) {
        // A rig in the background: its gesture waits, due, until the rig is shown; the
        // screen up is another rig's.
        if self.others.visiting.is_some() {
            return;
        }
        let Some((id, _)) = self.rig.layout_queue.due.take() else {
            return;
        };
        let g = self.rig.layout_queue.gesture.take();
        if self.meas(id).is_none() {
            return;
        }
        match g {
            Some(Gesture {
                theirs: Theirs::Cleared,
                ..
            }) => {
                // The daemon holds no layout: nothing stored over it. The panes stay as they
                // are, as a cleared layout leaves them outside a gesture.
                self.rig.layout_queue.calls.retain(|c| c.meas != id);
                self.rig.layout_queue.queued.remove(&id);
            }
            Some(Gesture {
                base,
                ours,
                theirs: Theirs::Layout(theirs),
            }) => {
                self.rig.layout_queue.calls.retain(|c| c.meas != id);
                self.rig.layout_queue.queued.remove(&id);
                match merge_gesture(&base, &ours, &theirs) {
                    Some(merged) if self.own_screen(id) => {
                        if !self.on_screen(&merged) {
                            self.show_layout(&merged);
                        }
                        // What the panes show, as the daemon will send it back.
                        self.store_layout(id, out);
                    }
                    Some(merged) => self.store_given(id, merged, out),
                    // Theirs is what the daemon holds: shown, nothing stored over it.
                    None => {
                        if self.own_screen(id) && !self.on_screen(&theirs) {
                            self.show_layout(&theirs);
                        }
                    }
                }
            }
            Some(g) if !self.panes_show(id) => self.store_given(id, g.ours, out),
            _ => self.store_layout(id, out),
        }
    }
}
