//! A measurement's own panes (`meas.layout`): choosing a measurement's row in the list
//! puts its panes on screen; one without keeps the panes there are when one of them shows
//! it (and are no other measurement's layout), else starts on the panes a new one of its
//! kind does. A child row (live curve, math trace, stored trace) brings the panes of the
//! measurement it is listed under the same way, and a curve none of them draws gets a pane
//! of its kind in that layout. The screen is then that measurement's alone, whichever rig
//! it is of: nothing is kept beside it. Nothing else moves the panes as a whole: a
//! click in a pane only focuses it, and a row dropped on a pane changes that pane alone.
//! Editing the panes (N, Q, a pane's kind or view, T, a split dragged, the transfer stack, a
//! drop, a level axis zoomed or panned) gives the measurement whose row was chosen that
//! layout, and every client that selects it shows the same. A measurement
//! picked into one of its panes is a guest there: the edit is still the chosen one's, never
//! the guest's own layout, and never any other measurement's: two measurements whose
//! layouts happen to be alike are still two layouts. The screen stays the chosen one's when
//! none of its panes shows it any more: its row brings back what was left. Only a screen
//! with no pane of its rig is not stored: a pane all of another rig is in no layout.
//!
//! A selection this app made by itself — the first one, the measurement a remembered pane
//! shows, or a stand-in for one the daemon lost (a restart, a session reopened or salvaged)
//! — never brings a measurement's panes, and an edit of the panes gives it none. Another
//! client's layout for the measurement goes on screen only while its own panes are there
//! because the operator chose its row here (or edited them with it chosen): the kiosk
//! showing a meter keeps its pane whoever lays out that meter elsewhere.
//!
//! The arrangement, what each pane draws, the measurement each pane was picked for and the
//! level ranges the operator set travel; the focus, W and F stay this app's. A layout
//! received is put on screen, never sent back: only what the operator does here is sent.
//!
//! One call per measurement is in flight at a time, the newest edit waiting behind it: edits
//! made faster than the daemon answers go as one, the newest, and never leave it holding an
//! older layout than the screen. A call is done when it is
//! answered and the daemon's copy has shown it: a reply can come before the state events
//! that carry the layouts sent before it, and those older layouts are this app's own.

use ac2_proto::model::PaneLayout;
use ac2_proto::model::layout as wire;

use crate::state::*;
// The pane parts' own conversions, reached from `convert` as `super::…`.
use super::{display_layout, dyn_layout, plates};

mod calls;
mod convert;
mod gesture;

pub(in crate::state) use convert::WireRigs;
use convert::{ui_view, wire_pane};
use gesture::{Gesture, Theirs};

/// The `meas.layout` calls in flight and the edits waiting behind them.
#[derive(Clone, Debug, Default)]
pub(crate) struct LayoutQueue {
    /// `meas.layout` calls not answered yet, oldest first.
    pub(in crate::state) calls: std::collections::VecDeque<LayoutCall>,
    /// Edits waiting for the `meas.layout` call in flight for their measurement: the newest.
    pub(in crate::state) queued: BTreeMap<MeasId, PaneLayout>,
    /// A split dragged: the measurement whose layout takes it, and when (`now_s`) the drag
    /// counts as done.
    pub(in crate::state) due: Option<(MeasId, f64)>,
    /// The gesture under way for the measurement `due` names: what it changed, and another
    /// client's layout that came meanwhile.
    pub(in crate::state) gesture: Option<Gesture>,
}

/// A `meas.layout` call not answered yet.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LayoutCall {
    meas: MeasId,
    /// The call's `what`: its reply is recognised by it.
    what: String,
    /// The measurement had no layout of its own: the reply says it has one now.
    first: bool,
    /// The layout sent.
    layout: PaneLayout,
    /// The reply came.
    answered: bool,
    /// The daemon's copy has shown this layout or a later one of this app's.
    applied: bool,
}

/// What the panes were before a message: whose own panes they were, that measurement's
/// layout as the daemon had it, and the panes.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PanesWatch {
    owner: Option<MeasId>,
    theirs: Option<PaneLayout>,
    panes: PaneLayout,
}

/// A split dragged, an axis wheeled or a zoom key held is sent once it rests this long (s):
/// a gesture is many steps, each of which would otherwise be a store to the daemon and an
/// echo to every client.
const DRAG_REST_S: f64 = 0.4;

impl AppState {
    /// The panes on screen as a layout: those of the rig in `rig`, as if the others' were
    /// not there (a pane all of another rig is never stored in this rig's measurement).
    pub fn pane_layout(&self) -> PaneLayout {
        let own = self.layout.root.pruned(&|p| self.pane_stored(p));
        self.layout_of(own.as_ref().unwrap_or(&self.layout.root))
    }

    /// Pane `p` goes in the layout of the rig in `rig`: it shows that rig, or another rig
    /// leads it and it also draws a curve of this one. The leading rig never stores this
    /// screen, which is not its own: a pane mixing rigs left out here would be in no layout.
    fn pane_stored(&self, p: PaneId) -> bool {
        self.pane_ours(p)
            || self
                .layout
                .view(p)
                .is_some_and(|v| v.with.as_slice().iter().any(|w| w.rig == Some(self.rig.id)))
    }

    fn layout_of(&self, n: &PaneNode) -> PaneLayout {
        match n {
            PaneNode::Leaf(id) => {
                let v = self
                    .layout
                    .view(*id)
                    .copied()
                    .unwrap_or(View::of(PaneKind::Transfer));
                let refs = WireRigs {
                    this: self.rig.id,
                    pane: self.pane_rig(&v),
                    names: &self.others.rig_names,
                };
                let mut pane = wire_pane(&v, self.operator_levels(*id), &refs);
                if super::freq_layout::on_freq_axis(pane.kind) {
                    pane.display.freq_hz = self.stored_freq();
                }
                PaneLayout::Pane {
                    pane: Box::new(pane),
                }
            }
            PaneNode::Split { axis, ratio, a, b } => PaneLayout::Split {
                axis: match axis {
                    Axis::Row => wire::SplitAxis::Row,
                    Axis::Column => wire::SplitAxis::Column,
                },
                ratio: f64::from(*ratio),
                a: Box::new(self.layout_of(a)),
                b: Box::new(self.layout_of(b)),
            },
        }
    }

    /// The layout of measurement `id`, as the daemon has it.
    fn meas_layout(&self, id: Option<MeasId>) -> Option<PaneLayout> {
        id.and_then(|id| self.meas(id))
            .and_then(|m| m.layout.clone())
    }

    /// The layout of measurement `id` as this app last has it: the edit waiting to be sent,
    /// else the last one sent that the daemon's copy has not shown yet, else that copy.
    pub(in crate::state) fn own_layout(&self, id: MeasId) -> Option<PaneLayout> {
        self.rig
            .layout_queue
            .queued
            .get(&id)
            .cloned()
            .or_else(|| {
                self.rig
                    .layout_queue
                    .calls
                    .iter()
                    .rev()
                    .find(|c| c.meas == id && !c.applied)
                    .map(|c| c.layout.clone())
            })
            .or_else(|| self.meas_layout(Some(id)))
    }

    /// The rig shown takes the layout another client gave its own panes while it was away:
    /// at the switch, before anything else of the message, so an operator's edit in the
    /// same message lands on top of it; else after the first message once nothing of this
    /// app's for those panes is resting, queued or unsettled (sent and not yet in the
    /// daemon's copy). Until then the daemon's copy is not its last word: what this app
    /// sent lands after it, and a store of this app's clears the flag ([`Self::store_given`]).
    /// True when the panes changed.
    pub(in crate::state) fn show_theirs_kept(&mut self) -> bool {
        if !self.rig.due.theirs_on_show || self.others.visiting.is_some() {
            return false;
        }
        let Some(owner) = self.rig.choice.own_panes else {
            self.rig.due.theirs_on_show = false;
            return false;
        };
        let q = &self.rig.layout_queue;
        if q.due.is_some_and(|(id, _)| id == owner)
            || q.queued.contains_key(&owner)
            || q.calls.iter().any(|c| c.meas == owner)
        {
            return false;
        }
        self.rig.due.theirs_on_show = false;
        match self.meas_layout(Some(owner)) {
            Some(l) if !self.on_screen(&l) => {
                self.show_layout(&l);
                true
            }
            _ => false,
        }
    }

    pub(in crate::state) fn panes_watch(&self) -> PanesWatch {
        PanesWatch {
            owner: self.rig.choice.own_panes,
            theirs: self.meas_layout(self.rig.choice.own_panes),
            panes: self.pane_layout(),
        }
    }

    /// A rig shown for the first time starts on its selected (else first) measurement, as
    /// that row brings it: now if it lists one, else when it does (a rig shown before it
    /// said hello). A pane the operator filled meanwhile is the screen: nothing is brought.
    fn first_screen_due(&mut self) {
        if !self.rig.due.first_screen || self.others.visiting.is_some() {
            return;
        }
        let untouched = self.layout.views.len() == 1
            && self.layout.views.values().all(|v| !v.has_content())
            && !self.rig.due.own_panes_due;
        if !untouched {
            self.rig.due.first_screen = false;
            return;
        }
        let listed = |id: &MeasId| self.meas(*id).is_some();
        let first = self
            .rig
            .selected
            .filter(listed)
            .or_else(|| self.tree_meas_order().into_iter().find(listed));
        if let Some(id) = first {
            self.rig.due.first_screen = false;
            self.select_meas_row(id);
        }
    }

    /// After a message: the chosen measurement's layout on screen when its row was chosen
    /// or another client changed it; the panes sent as its layout when the operator edited
    /// them (`conn`: the message came from the daemon, which edits nothing; `drag`: a split,
    /// a plate or an axis being dragged or wheeled, sent when it rests).
    pub(in crate::state) fn sync_meas_layout(
        &mut self,
        before: PanesWatch,
        conn: bool,
        drag: bool,
        out: &mut Vec<Request>,
    ) {
        self.settle_layout_calls();
        self.first_screen_due();
        // A layout of another client's held at the switch, free now: shown once a message
        // edits nothing (an edit would be lost under it), and that is no edit to store.
        if !self.rig.due.own_panes_due
            && (conn || self.pane_layout() == before.panes)
            && self.show_theirs_kept()
        {
            return;
        }
        // The panes of a rig in the background are not on screen: a row of its chosen
        // there brings nothing until the rig is shown, its due kept.
        if self.others.visiting.is_some() && self.rig.due.own_panes_due {
            return;
        }
        let row = self.rig.due.row_curve.take();
        if std::mem::take(&mut self.rig.due.own_panes_due) {
            // The row brings its measurement's latest layout itself.
            self.rig.due.theirs_on_show = false;
            let owner = row.map_or(self.rig.selected, |r| Some(r.owner));
            // Curves a pane on screen draws already, compared into another measurement's
            // pane: the row picks them where they are and the screen they are compared on
            // stays, the panes still that screen's own. A measurement a pane leads is on
            // screen as its own row puts it, below.
            let curve = row
                .map(|r| r.curve)
                .or(owner.map(|meas| EntryRef::Group { meas }));
            if let (Some(id), Some(curve)) = (owner, curve)
                && !self.panes_show(id)
                && self.screen_holds(curve)
            {
                return;
            }
            // Panes showing a measurement that has no layout become its own, unless they
            // are another measurement's layout: that one's panes are never taken over.
            let anothers = self.rig.choice.own_panes.is_some_and(|w| {
                Some(w) != owner && self.own_layout(w).is_some_and(|l| self.on_screen(&l))
            });
            self.rig.choice.own_panes = owner;
            self.rig.choice.lost_own_panes = None;
            let own = owner.and_then(|id| self.own_layout(id));
            // The row asks for all of its panes: one alone (W) would hide the rest until
            // something else lays the panes out again (N's split shows them all). The stage
            // view stays one, with every pane.
            if self.layout.maximized && own.as_ref().is_some_and(|l| l.panes().len() > 1) {
                self.layout.maximized = false;
                self.panes_only |= self.fullscreen;
            }
            let mut has_own = own.is_some();
            let mut store = false;
            // The first screen alone is no operator's change (`meas.layout` `automatic`).
            let mut automatic = false;
            match own {
                Some(l) if !self.on_screen(&l) => self.show_layout(&l),
                Some(_) => {}
                // A row always shows its measurement. One with no layout starts as one
                // just made does, and those panes are stored on it as a new one's are, so
                // every client's row brings the same.
                None => {
                    if let Some(id) = owner
                        && (anothers || !self.panes_show(id))
                        && self.show_first_screen(id)
                    {
                        has_own = true;
                        store = true;
                        automatic = true;
                    }
                }
            }
            if let (Some(id), Some(r)) = (owner, row)
                && !self.screen_holds(r.curve)
                && let Some(kind) = self.kind_drawing(r.curve)
            {
                // A pane is added to the measurement's own layout only: panes it is merely
                // shown on are whatever happened to be open, not its to grow.
                if !has_own && self.show_first_screen(id) {
                    store = true;
                    automatic = true;
                }
                if !self.screen_holds(r.curve) {
                    self.pane_for_curve(id, r.curve, kind);
                    store = true;
                    automatic = false;
                }
            }
            if let Some(id) = owner
                && store
            {
                self.store_layout_as(id, automatic, out);
            }
            return;
        }
        // The panes are the own panes of the measurement whose row was chosen here; with
        // none chosen (a stand-in, the measurement a remembered pane shows) they are
        // nobody's. An edit is stored on that one measurement alone.
        let Some(owner) = self.rig.choice.own_panes else {
            return;
        };
        if before.owner != Some(owner) {
            // A rig in the background whose own panes became another measurement's (one
            // back under a new id): that one's layout is shown with the rig.
            if self.others.visiting.is_some() {
                self.rig.due.theirs_on_show = true;
            }
            return;
        }
        if !conn && self.pane_layout() != before.panes {
            // Panes of a rig in the background edited on another rig's screen: no edit of
            // its own panes, which that screen does not hold.
            if self.others.visiting.is_some() || !self.any_pane_stored() {
                return;
            }
            if drag {
                self.history.stored.insert(owner);
                let ours = self.pane_layout();
                let q = &mut self.rig.layout_queue;
                if q.due.is_none_or(|(id, _)| id != owner) {
                    q.gesture = None;
                }
                q.gesture
                    .get_or_insert_with(|| Gesture {
                        base: before.panes.clone(),
                        ours: before.panes.clone(),
                        theirs: Theirs::Nothing,
                    })
                    .ours = ours;
                q.due = Some((owner, self.now_s + DRAG_REST_S));
            } else {
                self.store_layout(owner, out);
            }
            return;
        }
        let theirs = self.meas_layout(Some(owner));
        if theirs == before.theirs {
            return;
        }
        // This app's own, come back: on screen already, or older than the screen.
        if let Some(i) = self
            .rig
            .layout_queue
            .calls
            .iter()
            .position(|c| c.meas == owner && Some(&c.layout) == theirs.as_ref())
        {
            for c in self.rig.layout_queue.calls.iter_mut().take(i + 1) {
                if c.meas == owner {
                    c.applied = true;
                }
            }
            self.rig
                .layout_queue
                .calls
                .retain(|c| !(c.answered && c.applied));
            return;
        }
        // A drag or gesture under way keeps the panes still under the pointer: another
        // client's layout waits for it to rest, the latest kept, and is then shown with the
        // gesture on top ([`merge_gesture`]). Kept even while a call of this app's is
        // unanswered: the gesture's store is made with it, and would otherwise overwrite it.
        if self.rig.layout_queue.due.is_some_and(|(id, _)| id == owner) {
            if let Some(g) = self.rig.layout_queue.gesture.as_mut() {
                g.theirs = Theirs::arrived(theirs);
            }
            return;
        }
        // While a call of this app's is unanswered, the daemon's copy is older than the
        // screen: the last call made wins.
        if self.rig.layout_queue.queued.contains_key(&owner)
            || self
                .rig
                .layout_queue
                .calls
                .iter()
                .any(|c| c.meas == owner && !c.answered)
        {
            return;
        }
        // Another client's edit.
        self.rig.layout_queue.calls.retain(|c| c.meas != owner);
        // A rig in the background: the screen up is another rig's, and its axis too. Shown
        // over it, the edit would replace that screen; compared with it, the next store
        // would send that screen back as this rig's layout.
        if self.others.visiting.is_some() {
            self.rig.due.theirs_on_show = true;
            return;
        }
        if let Some(l) = theirs.filter(|l| !self.on_screen(l)) {
            self.show_layout(&l);
        }
    }

    /// Layout `l` is what the panes show (a frequency axis stored on this rate's home
    /// range reads as home, as the panes write it).
    fn on_screen(&self, l: &PaneLayout) -> bool {
        let mut l = l.clone();
        self.home_freq_as_none(&mut l);
        l == self.pane_layout()
    }

    /// Calls of measurements whose panes are not on screen whose layout the daemon's copy
    /// shows (or a later one of this app's) are done once answered; the own panes' are
    /// settled as its copy changes, above.
    fn settle_layout_calls(&mut self) {
        let own = self.rig.choice.own_panes;
        let shown: Vec<(MeasId, usize)> = self
            .rig
            .layout_queue
            .calls
            .iter()
            .enumerate()
            .filter(|(_, c)| Some(c.meas) != own && !c.applied)
            .filter(|(_, c)| self.meas_layout(Some(c.meas)).as_ref() == Some(&c.layout))
            .map(|(i, c)| (c.meas, i))
            .collect();
        if shown.is_empty() {
            return;
        }
        for (meas, i) in shown {
            for c in self.rig.layout_queue.calls.iter_mut().take(i + 1) {
                if c.meas == meas {
                    c.applied = true;
                }
            }
        }
        self.rig
            .layout_queue
            .calls
            .retain(|c| !(c.answered && c.applied));
    }

    /// The panes on screen sent as measurement `id`'s layout, unless it has them already;
    /// held until the call in flight for it is answered.
    /// Nothing is sent when the panes are not its own, or none of them is of its rig.
    pub(in crate::state) fn store_layout(&mut self, id: MeasId, out: &mut Vec<Request>) {
        self.store_layout_as(id, false, out);
    }

    /// [`Self::store_layout`], `automatic` when the panes are the first screen this app
    /// laid out for a measurement without a layout.
    fn store_layout_as(&mut self, id: MeasId, automatic: bool, out: &mut Vec<Request>) {
        // The panes on screen are another rig's while this one is in the background.
        if self.others.visiting.is_some() {
            return;
        }
        // Not listed yet: nothing to store on, and the panes' picks cannot be read as
        // drawing it; kept for the listing ([`Self::settle_made`]).
        if self.meas(id).is_none() {
            self.keep_unlisted_edit(id);
            return;
        }
        if !self.own_screen(id) || !self.any_pane_stored() {
            return;
        }
        let l = self.pane_layout();
        self.store_given_as(id, l, automatic, out);
    }

    /// Layout `l` sent as measurement `id`'s, held until the call in flight for it is
    /// answered.
    pub(in crate::state) fn store_given(
        &mut self,
        id: MeasId,
        l: PaneLayout,
        out: &mut Vec<Request>,
    ) {
        self.store_given_as(id, l, false, out);
    }

    /// [`Self::store_given`], `automatic` for this app's first screen of a measurement
    /// without a layout. One held behind a call in flight goes as any other write.
    fn store_given_as(
        &mut self,
        id: MeasId,
        l: PaneLayout,
        automatic: bool,
        out: &mut Vec<Request>,
    ) {
        // Whatever is due for a rig in the background waits until it is shown: what the
        // screen up holds is another rig's.
        if self.others.visiting.is_some() {
            return;
        }
        self.history.stored.insert(id);
        // This app's edit is newer than one another client made while the rig was away:
        // the daemon ends on this one, so that one is no longer to show.
        if self.rig.choice.own_panes == Some(id) {
            self.rig.due.theirs_on_show = false;
        }
        if self
            .rig
            .layout_queue
            .calls
            .iter()
            .any(|c| c.meas == id && !c.answered)
        {
            self.rig.layout_queue.queued.insert(id, l);
            return;
        }
        self.send_layout(id, l, automatic, out);
    }

    /// The screen is measurement `id`'s own, whether or not a pane of it shows `id`.
    fn own_screen(&self, id: MeasId) -> bool {
        self.rig.choice.own_panes == Some(id)
    }

    /// Some pane on screen goes in a layout of the rig in `rig` ([`Self::pane_stored`]).
    fn any_pane_stored(&self) -> bool {
        self.layout.panes().into_iter().any(|p| self.pane_stored(p))
    }

    /// Some pane on screen shows measurement `id`: one of a kind that draws it, showing it.
    fn panes_show(&self, id: MeasId) -> bool {
        self.layout
            .panes()
            .into_iter()
            .any(|p| self.pane_meas(p).is_some_and(|m| m.id == id))
    }

    /// Some pane on screen holds `curve`: one of a kind that draws it whose lead's group
    /// it is of, or with an entry that brings it. Whether it is hidden (A) is not asked: a
    /// hidden curve has its pane and stays hidden.
    fn screen_holds(&self, curve: EntryRef) -> bool {
        let ms = self.measurements();
        let (group, live) = match curve {
            EntryRef::Live { meas } | EntryRef::Group { meas } => {
                let Some(m) = self.meas(meas) else {
                    return true;
                };
                (ac2_scene::meas_list::meas_group(m, &ms).meas(), Some(m))
            }
            EntryRef::Trace { trace } => match self.trace_meta(trace) {
                Ok(t) => (ac2_scene::meas_list::group_of(&t, &ms).meas(), None),
                Err(_) => return true,
            },
        };
        self.layout.panes().into_iter().any(|p| {
            let kind = self.layout.kind(p);
            self.pane_ours(p)
                && self.draws(kind, curve)
                && (live.is_some_and(|m| self.pane_meas(p).is_some_and(|s| s.id == m.id))
                    || (group.is_some() && self.group_of_shown(self.pane_meas(p)) == group)
                    || self
                        .compared_into(p)
                        .iter()
                        .any(|e| self.entry_brings(*e, curve)))
        })
    }

    /// A pane of kind `kind` draws curves like `curve`.
    fn draws(&self, kind: PaneKind, curve: EntryRef) -> bool {
        match curve {
            EntryRef::Live { meas } | EntryRef::Group { meas } => self
                .meas(meas)
                .is_some_and(|m| Self::live_drawn_in(m, kind)),
            EntryRef::Trace { trace } => self
                .trace_meta(trace)
                .is_ok_and(|t| crate::state::text::drawn_in(&t, kind)),
        }
    }

    /// The kind of pane that draws `curve`; `None` for a row with no curve (an SPL meter's).
    fn kind_drawing(&self, curve: EntryRef) -> Option<PaneKind> {
        [PaneKind::Transfer, PaneKind::Spectrum, PaneKind::Distortion]
            .into_iter()
            .find(|k| self.draws(*k, curve))
    }

    /// A pane of `kind` for `curve` under the panes of `owner`, the measurement it is
    /// listed under, with the focus: led by `owner` when the kind shows it (its group
    /// brings the curve), else by the math trace the curve is, else holding the stored
    /// trace alone. It goes below the whole layout, as tall as one of the panes there
    /// were in an even stack (a quarter at least), so the arrangement the operator made
    /// keeps its shape.
    fn pane_for_curve(&mut self, owner: MeasId, curve: EntryRef, kind: PaneKind) {
        let leads = self.meas(owner).is_some_and(|m| kind.shows(&m.config.kind));
        let mut v = View::of(kind);
        v.rig = self.here();
        v.meas = match curve {
            _ if leads => Some(owner),
            EntryRef::Live { meas } | EntryRef::Group { meas } => Some(meas),
            EntryRef::Trace { .. } => {
                v.with.push(Pick::here(curve));
                None
            }
        };
        let p = self.layout.fresh_id();
        let n = self.layout.root.leaves().len() as f32;
        let above = std::mem::replace(&mut self.layout.root, PaneNode::Leaf(p));
        self.layout.root = PaneNode::Split {
            axis: Axis::Column,
            ratio: (n / (n + 1.0)).min(0.75),
            a: Box::new(above),
            b: Box::new(PaneNode::Leaf(p)),
        };
        self.layout.views.insert(p, v);
        // One pane alone (W) would hide either the new pane or the rest.
        if self.layout.maximized {
            self.layout.maximized = false;
            self.panes_only |= self.fullscreen;
        }
        self.focus_pane(p);
    }

    fn send_layout(&mut self, id: MeasId, l: PaneLayout, automatic: bool, out: &mut Vec<Request>) {
        let Some(m) = self.meas(id) else {
            return;
        };
        let last_sent = self
            .rig
            .layout_queue
            .calls
            .iter()
            .rev()
            .find(|c| c.meas == id);
        if last_sent.map_or(m.layout.as_ref(), |c| Some(&c.layout)) == Some(&l) {
            return;
        }
        let first = m.layout.is_none() && last_sent.is_none();
        let what = format!(
            "{}: {}",
            m.config.name,
            ac2_scene::format::own_panes(l.panes().len())
        );
        self.rig.layout_queue.calls.push_back(LayoutCall {
            meas: id,
            what: what.clone(),
            first,
            layout: l.clone(),
            answered: false,
            applied: false,
        });
        self.call(
            out,
            Command::MeasLayout {
                meas: id,
                layout: Some(l),
                automatic,
            },
            what,
        );
    }

    /// Layout `l` of the own panes' owner on screen, each pane on the measurement it was
    /// picked for (one of a kind the pane no longer draws leaves it with nothing; a pane with
    /// no pick is the owner's, as the layout is stored) and on the level ranges the operator
    /// set. The focus stays at its place when the pane there is of the same kind; else it
    /// goes to a pane showing the owner, else to the first pane.
    pub(in crate::state) fn show_layout(&mut self, l: &PaneLayout) {
        // The panes are the screen up, the shown rig's: a rig in the background shows its
        // layout once it is shown ([`Self::show_theirs_kept`]).
        if self.others.visiting.is_some() {
            return;
        }
        if l.check().is_err() {
            return;
        }
        let mut views = BTreeMap::new();
        let mut levels = Vec::new();
        let root = self.install_node(l, &mut views, &mut levels);
        let owner = self
            .rig
            .choice
            .own_panes
            .and_then(|id| self.meas(id))
            .cloned();
        // A pick of a kind the pane does not draw is no pick; one the mirror does not list
        // yet waits in the pane as its choice, so that the next edit stores it. Another
        // rig's pane names that rig's ids, which this rig's mirror cannot check.
        for v in views.values_mut().filter(|v| v.rig == PaneRig::Active) {
            if let Some(m) = v.meas.and_then(|id| self.meas(id))
                && !v.kind.shows(&m.config.kind)
            {
                v.meas = None;
            }
        }
        let order = root.reading_order();
        // The operator's eyes stay where they are: the pane at the focused one's place, when
        // it is of the same kind.
        let at = self
            .layout
            .root
            .reading_order()
            .iter()
            .position(|p| *p == self.layout.focus);
        let kept = at
            .and_then(|i| order.get(i))
            .filter(|p| views.get(*p).map(|v: &View| v.kind) == Some(self.layout.focus_kind()))
            .copied();
        let focus = kept
            .or_else(|| {
                let o = owner.as_ref()?.id;
                // Each daemon numbers its own measurements: another rig's pane can lead
                // one of the owner's id that is not the owner.
                order
                    .iter()
                    .find(|id| {
                        views
                            .get(*id)
                            .is_some_and(|v: &View| v.rig == PaneRig::Active && v.meas == Some(o))
                    })
                    .copied()
            })
            .unwrap_or(order[0]);
        self.install_own(root, views, focus);
        for (id, w) in levels {
            self.set_operator_levels(id, &w);
        }
        self.show_freq_of(l);
    }

    /// The panes a measurement of `id`'s kind starts on when made, on screen for one that
    /// has no layout of its own: one pane of its kind showing it, a transfer's laid out as
    /// the transfer stack ([`Self::stack_created`]), and nothing else. `false`, and no pane
    /// changes, for a math trace: made, it is a curve in its owner's panes, with no screen
    /// of its own to start on.
    fn show_first_screen(&mut self, id: MeasId) -> bool {
        let Some(kind) = self.meas(id).map(|m| m.config.kind.clone()) else {
            return false;
        };
        if matches!(kind, MeasKind::Math { .. }) {
            return false;
        }
        let transfer = matches!(kind, MeasKind::Transfer { .. });
        // The stack is laid out in the room its pane has among all panes.
        if transfer && self.layout.maximized {
            self.layout.maximized = false;
            self.panes_only |= self.fullscreen;
        }
        let pane = self.layout.fresh_id();
        let v = self.first_view(id, PaneKind::for_kind(&kind), TransferView::default());
        self.install_own(PaneNode::Leaf(pane), BTreeMap::from([(pane, v)]), pane);
        self.focus_pane(pane);
        if transfer {
            self.stack_created(id);
        }
        true
    }

    /// The screen replaced by `root` and its `views`, with nothing left waiting for the
    /// panes that went. Another rig's panes go too: a measurement's screen is its own panes
    /// alone, and rigs are compared by a row dragged onto a pane.
    fn install_own(&mut self, root: PaneNode, views: BTreeMap<PaneId, View>, focus: PaneId) {
        self.layout.install(root, views, focus);
        self.prune_levels();
        self.pane_auto = false;
        self.rig.pending.pane_meas.clear();
        self.rig.pending.deleted.clear();
        // The history goes with the last spectrograph shown.
        if !self.spectrograph_shown() {
            self.rig.folded.spectrographs.clear();
            self.view.spectrum.spectrograph.cursor_at_s = None;
        }
    }

    fn install_node(
        &mut self,
        l: &PaneLayout,
        views: &mut BTreeMap<PaneId, View>,
        levels: &mut Vec<(PaneId, wire::LayoutLevels)>,
    ) -> PaneNode {
        match l {
            PaneLayout::Pane { pane } => {
                let id = self.layout.fresh_id();
                for r in pane.content.rigs() {
                    if let wire::RigRef::Rig { id: r, name } = r {
                        self.others
                            .rig_names
                            .entry(*r)
                            .or_insert_with(|| name.clone());
                    }
                }
                views.insert(id, ui_view(pane, self.rig.id));
                levels.push((id, pane.levels));
                PaneNode::Leaf(id)
            }
            PaneLayout::Split { axis, ratio, a, b } => PaneNode::Split {
                axis: match axis {
                    wire::SplitAxis::Row => Axis::Row,
                    wire::SplitAxis::Column => Axis::Column,
                },
                ratio: *ratio as f32,
                a: Box::new(self.install_node(a, views, levels)),
                b: Box::new(self.install_node(b, views, levels)),
            },
        }
    }
}
