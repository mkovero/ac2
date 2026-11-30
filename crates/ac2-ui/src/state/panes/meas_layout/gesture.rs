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
    pub(super) theirs: Option<PaneLayout>,
}

/// Every pane of `l`, to change in place.
fn each_pane_mut(l: &mut PaneLayout, f: &mut impl FnMut(&mut wire::LayoutPane)) {
    match l {
        PaneLayout::Pane { pane } => f(pane),
        PaneLayout::Split { a, b, .. } => {
            each_pane_mut(a, f);
            each_pane_mut(b, f);
        }
    }
}

/// The split ratios `ours` moved away from `base` carried onto `theirs`, where all three
/// still split the same way.
fn merge_ratios(base: &PaneLayout, ours: &PaneLayout, theirs: &mut PaneLayout) {
    if let (
        PaneLayout::Split {
            axis: ab,
            ratio: rb,
            a: ba,
            b: bb,
        },
        PaneLayout::Split {
            axis: ao,
            ratio: ro,
            a: oa,
            b: ob,
        },
        PaneLayout::Split {
            axis: at,
            ratio: rt,
            a: ta,
            b: tb,
        },
    ) = (base, ours, theirs)
        && ab == ao
        && ab == at
    {
        if rb != ro {
            *rt = *ro;
        }
        merge_ratios(ba, oa, ta);
        merge_ratios(bb, ob, tb);
    }
}

/// Panes `a` and `b` alike in all a gesture leaves alone: their view, content and chrome.
fn same_pane(a: &wire::LayoutPane, b: &wire::LayoutPane) -> bool {
    let bare = |p: &wire::LayoutPane| {
        let mut p = p.clone();
        p.display.ir_axes = Default::default();
        p.levels = Default::default();
        p.plates = Default::default();
        p
    };
    bare(a) == bare(b)
}

/// Another client's layout `theirs` with this app's gesture (`base` → `ours`) on top. A
/// gesture moves a pane's IR axes, level axes and plates or a split's ratio and nothing else, so only
/// those fields it changed are carried over: onto the pane of `theirs` that shows what the
/// gesture's pane showed (the same in all a gesture leaves alone; where several are, the first in reading order), and
/// onto a split both still have. The rest is theirs: their splits, panes and settings stand.
pub(super) fn merge_gesture(
    base: &PaneLayout,
    ours: &PaneLayout,
    theirs: &PaneLayout,
) -> PaneLayout {
    let mut out = theirs.clone();
    merge_ratios(base, ours, &mut out);
    let (base, ours) = (base.panes(), ours.panes());
    if base.len() != ours.len() {
        return out;
    }
    let mut used = vec![false; base.len()];
    each_pane_mut(&mut out, &mut |p| {
        let Some(i) = (0..base.len()).find(|&i| !used[i] && same_pane(base[i], p)) else {
            return;
        };
        used[i] = true;
        let (b, o) = (base[i], ours[i]);
        if b.display.ir_axes != o.display.ir_axes {
            p.display.ir_axes = o.display.ir_axes;
        }
        if b.levels != o.levels {
            p.levels = o.levels;
        }
        if b.plates != o.plates {
            p.plates = o.plates;
        }
    });
    out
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
    /// stored; panes that no longer show the measurement (replaced meanwhile) still store
    /// the gesture's last layout, so its edit is not lost.
    pub(in crate::state) fn flush_layout_drag(&mut self, out: &mut Vec<Request>) {
        let Some((id, _)) = self.rig.layout_queue.due.take() else {
            return;
        };
        let g = self.rig.layout_queue.gesture.take();
        match g {
            Some(Gesture {
                base,
                ours,
                theirs: Some(theirs),
            }) => {
                let merged = merge_gesture(&base, &ours, &theirs);
                self.rig.layout_queue.calls.retain(|c| c.meas != id);
                if self.panes_show(id) {
                    if !self.on_screen(&merged) {
                        self.show_layout(&merged);
                    }
                    // What the panes show, as the daemon will send it back.
                    self.store_layout(id, out);
                } else {
                    self.store_given(id, merged, out);
                }
            }
            Some(g) if !self.panes_show(id) => self.store_given(id, g.ours, out),
            _ => self.store_layout(id, out),
        }
    }
}
