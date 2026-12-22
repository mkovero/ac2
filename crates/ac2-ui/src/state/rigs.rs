//! Many rigs: which rig a message is for, handling one for a rig in the background, the
//! rig shown and switching it, closing a rig, and whose panes are whose.
//!
//! Each rig's daemon numbers its measurements, traces and inputs on its own, so one rig's
//! ids name nothing (or something else) on another. A pane says whose content it shows
//! ([`PaneRig`]), and everything that resolves a pane's ids does it against that rig alone:
//! a message for a rig in the background swaps that rig in as `rig` for its handling
//! ([`AppState::visit`]), and the pane queries take only the panes of the rig in `rig`
//! ([`AppState::ours`]).

use super::*;

/// A rig in the background swapped in as `rig` while one message is handled for it.
pub(crate) struct Visit {
    /// Where the shown rig waits meanwhile, in `background`.
    index: usize,
    /// The shown rig's window: a window acts on the shown rig only.
    overlay: Overlay,
    window_rig: Option<RigId>,
}

/// The shown rig while a rig in the background is in `rig`: taken as the visit begins, so
/// what follows the shown rig never reads the visited one's in its place.
#[derive(Clone, Copy, Debug)]
pub(super) struct Visiting {
    pub(super) shown: RigId,
    /// The sample rate of the shown rig's session: the frequency axis is the screen's.
    pub(super) rate: Option<u32>,
}

/// The rigs this app holds besides the shown one, and what holding several takes: whose
/// turn a message is, the links to close, the names and panes of rigs not held now.
#[derive(Debug)]
pub(crate) struct OtherRigs {
    /// The rigs this app holds besides the active one, each with its own link.
    pub(super) background: Vec<RigState>,
    /// While a message for a rig in the background is handled, that rig is swapped in as
    /// `rig` and this is what of the shown rig the screen still answers to
    /// ([`AppState::visit`]).
    pub(super) visiting: Option<Visiting>,
    /// Requests for another rig than the one a message is handled for (pairing two rigs
    /// asks both): [`AppState::update`] sends them on that rig's link.
    pub(super) elsewhere: Vec<(RigId, Request)>,
    /// Set by a switch during [`AppState::update`]: how many of the requests made so far
    /// were the rig shown before. Those after it are the newly shown rig's, for its link.
    pub(super) switched_at: Option<usize>,
    /// Set by a switch during [`AppState::update`]: the panes of the rig now shown as the
    /// switch left them. What the rest of the message does to them is compared with these,
    /// not with the screen left: a switch alone is no edit to store.
    pub(super) switch_watch: Option<super::panes::meas_layout::PanesWatch>,
    /// The slot the next rig added takes.
    next_slot: u32,
    /// Rigs closed, whose links the app closes (stopping the stimulus they hold first).
    pub(crate) closing: Vec<RigState>,
    /// The names of rigs closed in this run: their panes stay, saying which rig they were.
    pub(super) rig_names: BTreeMap<RigId, String>,
    /// Pane measurements by name waiting for a rig this app does not hold (a pane pinned to
    /// it in the layout prefs, or a rig closed): the rig takes them once it is held again
    /// under that id, wherever it is reached.
    pub(super) rig_pending: BTreeMap<RigId, BTreeMap<PaneId, String>>,
    /// The rows of the rigs paired with the rig shown, as read since the last message.
    pub(super) rig_lists: cross_rig::RigLists,
    /// How many times a rig's tree was built.
    #[cfg(test)]
    pub(super) tree_builds: std::sync::atomic::AtomicUsize,
    /// The screen of each rig held and not shown, as the app last had it. Kept for this
    /// run only.
    pub(super) screens: BTreeMap<RigId, Screen>,
    /// The rig is being shown for a row of its list chosen: that row brings the screen, so
    /// a rig shown for the first time starts on it, not on its first measurement.
    row_follows: bool,
    /// A tree row picked in the palette: sent once the key is done, as a row of another rig
    /// shows that rig first.
    pub(super) row_due: Option<Msg>,
    /// The row being chosen was found by name, not clicked in the list: what hides it there
    /// unfolds, and the list scrolls to it.
    pub(super) row_found: bool,
}

/// A rig's screen while another rig is shown: the panes, the focus and what each pane
/// shows, and the undo steps made on it. Its own panes that show something are pinned to
/// it (`PaneRig::Rig`), as they would read from any other rig.
#[derive(Clone, Debug)]
pub(super) struct Screen {
    pub(super) layout: Layout,
    steps: undo::Steps,
    /// The frequency range the operator chose there, `None` on the rig's home range (as a
    /// layout stores it): the axis is one for the screen up, and comes back with this one.
    pub(super) freq: Option<ac2_proto::model::layout::AxisSpan>,
}

impl Default for OtherRigs {
    fn default() -> Self {
        Self {
            background: Vec::new(),
            visiting: None,
            elsewhere: Vec::new(),
            switched_at: None,
            switch_watch: None,
            // The shown rig is in slot 0.
            next_slot: 1,
            closing: Vec::new(),
            rig_names: BTreeMap::new(),
            rig_pending: BTreeMap::new(),
            rig_lists: cross_rig::RigLists::default(),
            #[cfg(test)]
            tree_builds: Default::default(),
            screens: BTreeMap::new(),
            row_follows: false,
            row_due: None,
            row_found: false,
        }
    }
}

impl AppState {
    /// The rig shown (the drop-down's): the one keys and windows act on.
    pub fn active(&self) -> RigId {
        self.others.visiting.map_or(self.rig.id, |v| v.shown)
    }

    /// Every rig this app holds, the shown one first.
    pub fn rigs(&self) -> impl Iterator<Item = &RigState> {
        std::iter::once(&self.rig).chain(&self.others.background)
    }

    /// The rigs in the order they were added (the drop-down's).
    pub fn rigs_in_order(&self) -> Vec<&RigState> {
        let mut v: Vec<&RigState> = self.rigs().collect();
        v.sort_by_key(|r| r.slot);
        v
    }

    /// The rig with id `id`, shown or in the background.
    pub fn find_rig(&self, id: RigId) -> Option<&RigState> {
        self.rigs().find(|r| r.id == id)
    }

    /// The rig in slot `slot`.
    pub fn rig_in_slot(&self, slot: u32) -> Option<&RigState> {
        self.rigs().find(|r| r.slot == slot)
    }

    /// The rig in slot `slot`, to change.
    pub fn rig_in_slot_mut(&mut self, slot: u32) -> Option<&mut RigState> {
        std::iter::once(&mut self.rig)
            .chain(&mut self.others.background)
            .find(|r| r.slot == slot)
    }

    /// What rig `r` is called, everywhere it is named ([`label_of`]).
    pub fn rig_label(&self, r: &RigState) -> String {
        label_of(r, &self.local_host)
    }

    /// The name rig `id` goes by: its daemon's, else where it is reached, else the name it
    /// had when closed.
    pub fn rig_name(&self, id: RigId) -> String {
        match self.find_rig(id) {
            Some(r) => self.rig_label(r),
            None => self.others.rig_names.get(&id).cloned().unwrap_or_default(),
        }
    }

    /// The rigs not shown whose stimulus is armed or playing (by their mirror, or on its
    /// way by this app's request), each with its level and who holds it.
    pub fn live_elsewhere(&self) -> Vec<ac2_scene::stimulus::Elsewhere> {
        let shown = self.active();
        self.rigs_in_order()
            .into_iter()
            .filter(|r| r.id != shown)
            .filter_map(|r| {
                let g = r.daemon().map(|s| &s.generator);
                let live = r.stimulus.phase != StimPhase::Idle || g.is_some_and(gen_mirror::active);
                live.then(|| ac2_scene::stimulus::Elsewhere {
                    rig: self.rig_label(r),
                    // The mirrored generator is the truth; without one, this app's phase.
                    firing: g.map_or(r.stimulus.phase == StimPhase::Firing, gen_mirror::sounding),
                    // The rig's generator is the truth once armed; before, the level this
                    // app is arming with.
                    level: g
                        .and_then(gen_mirror::live)
                        .and_then(|s| gen_mirror::Mirrored::of(s, r.daemon()))
                        .map_or(r.stimulus.level, |m| m.level),
                })
            })
            .collect()
    }

    /// The Connection page's *Clocks*: every connected rig's line (fine, or the one reason),
    /// the facts behind it folded under it.
    pub fn this_rig_clocks(&self) -> Vec<ClockFold> {
        self.rigs_in_order()
            .into_iter()
            .filter_map(|r| r.daemon().map(|s| (r, &s.clocks)))
            .map(|(r, c)| {
                let mut details = ac2_scene::clock::this_rig_details(c);
                details.push(ac2_scene::clock::power_cut_line(c));
                ClockFold {
                    fold: crate::settings::ConnLine::ClockDetails(r.id),
                    line: format!(
                        "{}: {}",
                        self.rig_label(r),
                        ac2_scene::clock::this_rig_line(c)
                    ),
                    tip: Some(ac2_scene::clock::TRUST_TIP),
                    details,
                }
            })
            .collect()
    }

    /// More than one rig: the stimulus and the top bar name the rig.
    pub fn many_rigs(&self) -> bool {
        !self.others.background.is_empty()
    }

    /// Adds a rig reached through `target` (its link the app's to make): its slot. A rig
    /// remembered from the last run comes with its id and name, so its panes and the
    /// drop-down name it before it answers.
    pub fn add_rig(
        &mut self,
        target: String,
        known: Option<(RigId, String)>,
        addr: Option<crate::prefs::RigAddr>,
    ) -> u32 {
        let slot = self.others.next_slot;
        self.others.next_slot += 1;
        let mut r = RigState::in_slot(slot, target);
        if let Some((id, name)) = known.filter(|(id, _)| self.find_rig(*id).is_none()) {
            r.id = id;
            r.name = name;
        }
        r.addr = addr;
        self.others.background.push(r);
        slot
    }

    /// The rig held at `addr`, linked (even while it retries): one daemon is one rig.
    pub fn rig_at(&self, addr: &crate::prefs::RigAddr) -> Option<RigId> {
        self.rigs()
            .find(|r| r.link.is_some() && r.addr.as_ref().is_some_and(|b| b.same_place(addr)))
            .map(|r| r.id)
    }

    /// Drops the rig in slot `slot` that never got a link (its connect failed).
    pub fn forget_rig(&mut self, slot: u32) {
        self.others
            .background
            .retain(|r| r.slot != slot || r.link.is_some());
    }

    /// The rig a pane shows: the shown rig's, or the one it was set on.
    pub fn pane_rig(&self, v: &View) -> RigId {
        match v.rig {
            PaneRig::Active => self.active(),
            PaneRig::Rig(r) => r,
        }
    }

    /// Pane view `v` shows the rig in `rig`: its ids are that rig's.
    pub fn ours(&self, v: &View) -> bool {
        self.pane_rig(v) == self.rig.id
    }

    /// Pane `p` shows the rig in `rig`.
    pub fn pane_ours(&self, p: PaneId) -> bool {
        self.layout.view(p).is_some_and(|v| self.ours(v))
    }

    /// What a pane given content now is set on: the shown rig, or the one in `rig` while a
    /// message for it is handled.
    pub(super) fn here(&self) -> PaneRig {
        match self.others.visiting {
            Some(_) => PaneRig::Rig(self.rig.id),
            None => PaneRig::Active,
        }
    }

    /// [`Layout::lead`] among the panes of the rig in `rig`.
    pub fn lead(&self, kind: PaneKind) -> Option<PaneId> {
        self.layout.lead_of(kind, |v| self.ours(v))
    }

    /// Panes drawn now that show the rig in `rig`, in reading order.
    pub fn own_visible_panes(&self) -> Vec<PaneId> {
        self.visible_panes()
            .into_iter()
            .filter(|p| self.pane_ours(*p))
            .collect()
    }

    /// Runs `f` with rig `id` in `rig`: the shown one as is, one in the background swapped
    /// in for it (`None`: no such rig).
    pub fn visit<R>(&mut self, id: RigId, f: impl FnOnce(&mut Self) -> R) -> Option<R> {
        if id == self.rig.id {
            return Some(f(self));
        }
        let v = self.enter(id)?;
        let r = f(self);
        self.leave(v);
        Some(r)
    }

    pub(crate) fn enter(&mut self, id: RigId) -> Option<Visit> {
        if self.others.visiting.is_some() {
            return None;
        }
        let index = self.others.background.iter().position(|r| r.id == id)?;
        let shown = Visiting {
            shown: self.rig.id,
            rate: self.open_stream().map(|o| o.sample_rate_hz),
        };
        std::mem::swap(&mut self.rig, &mut self.others.background[index]);
        self.others.visiting = Some(shown);
        Some(Visit {
            index,
            overlay: std::mem::take(&mut self.overlay),
            window_rig: self.window_rig.take(),
        })
    }

    /// Back from a visit. A window the visit opened is closed: windows act on the shown rig.
    /// Returns whether it did.
    pub(crate) fn leave(&mut self, v: Visit) -> bool {
        let opened = !matches!(self.overlay, Overlay::None);
        self.overlay = v.overlay;
        self.window_rig = v.window_rig;
        std::mem::swap(&mut self.rig, &mut self.others.background[v.index]);
        self.others.visiting = None;
        opened
    }

    /// The prefix of a notification about the rig in `rig` while another is shown.
    pub(super) fn notice_prefix(&self) -> Option<String> {
        self.others
            .visiting
            .map(|_| format!("{}: ", self.rig_label(&self.rig)))
    }

    /// The rig message `msg` is for: a link's own, a pane's for what is about that pane, the
    /// focused pane's for a key of its kind; anything else the shown rig's.
    fn msg_rig(&self, msg: &Msg, keymap: &Keymap) -> RigId {
        let pane = |p: PaneId| {
            self.layout
                .view(p)
                .map_or(self.rig.id, |v| self.pane_rig(v))
        };
        let focused = pane(self.layout.focus);
        let free = matches!(self.overlay, Overlay::None) && self.rig.input_pick.is_none();
        // The colour keys step a spectrograph's colour map, the focused pane's measurement's.
        let spectrograph = self.layout.focused().shows_spectrograph();
        let pane_command = |c: CommandId| {
            let s = c.scopes();
            (!s.contains(&Scope::Global) && !s.contains(&Scope::Inputs))
                || (spectrograph && matches!(c, CommandId::NextColour | CommandId::PrevColour))
        };
        match msg {
            Msg::Conn(r, _) | Msg::OnRig(r, _) => *r,
            Msg::LegendPick(p, _) | Msg::LeqStrip(p, _) | Msg::Cam3d(p, _) => pane(*p),
            Msg::DynamicsCell { pane: p, .. } => pane(*p),
            Msg::LevelZoom { pane: p, .. } | Msg::LevelPan { pane: p, .. } => pane(*p),
            Msg::IrNav(p, _) => pane(*p),
            Msg::SpectrographCursor { .. } if free => focused,
            Msg::Command(c) if free && pane_command(*c) => focused,
            Msg::Key(chord) if free => {
                let scope = self.scope();
                match keymap.lookup(scope, *chord) {
                    Some(c) if pane_command(c) => focused,
                    _ => self.rig.id,
                }
            }
            _ => self.rig.id,
        }
    }

    /// One message in; the requests it makes out, each for the rig whose link sends it.
    pub fn update(&mut self, msg: Msg, keymap: &Keymap) -> Vec<(RigId, Request)> {
        // A row of another rig's part of the list: that rig shown first, as the drop-down
        // shows it (refused with a window open), then the row as a click there. Folding
        // another rig's group is that rig's alone: it shows no other rig.
        let msg = match msg {
            Msg::FindRow { rig, key } => {
                let Some(m) = self.row_click(rig, key) else {
                    return Vec::new();
                };
                self.others.row_found = true;
                let out = self.update(m, keymap);
                self.others.row_found = false;
                return out;
            }
            Msg::OnRig(r, m) if r == self.rig.id => *m,
            // A row of a rig the list no longer shows (the pairing went as it was clicked).
            Msg::OnRig(r, _) if !self.rig_in_reach(r) => return Vec::new(),
            Msg::OnRig(r, m) if !matches!(*m, Msg::ToggleGroup(_)) => {
                self.others.row_follows = matches!(
                    *m,
                    Msg::SelectMeas(_)
                        | Msg::SelectLive(_)
                        | Msg::SelectMath(_)
                        | Msg::SelectTrace(_)
                );
                let mut out = self.update(Msg::ShowRig(r), keymap);
                self.others.row_follows = false;
                if self.rig.id == r {
                    out.extend(self.update(*m, keymap));
                }
                return out;
            }
            m => m,
        };
        let tick = matches!(msg, Msg::Tick { .. });
        let stop_all = match &msg {
            Msg::Key(c) => *c == STOP_ANYWHERE,
            Msg::Command(c) => *c == CommandId::StopAnywhere,
            _ => false,
        };
        let conn = matches!(msg, Msg::Conn(..));
        // Before it as well as after: what the message reads is the rigs as they are now.
        if !tick {
            self.others.rig_lists.outdated();
        }
        self.settle_pins();
        let ids: Vec<(u32, RigId)> = self.rigs().map(|r| (r.slot, r.id)).collect();
        let to = self.msg_rig(&msg, keymap);
        let Some(slot) = self.find_rig(to).map(|r| r.slot) else {
            // A closed rig's link, drained after it closed.
            return Vec::new();
        };
        // A pane left on a rig out of reach draws nothing of it: its keys change nothing
        // there either. That rig's own link is still heard.
        if to != self.rig.id && !conn && !self.rig_in_reach(to) {
            return Vec::new();
        }
        let mut out: Vec<(u32, Request)> = Vec::new();
        if to == self.rig.id {
            self.others.switched_at = None;
            let reqs = self.update_active(msg, keymap);
            // A switch midway: what follows it (the meters, the device list, the layout
            // of the rig now shown) is the new rig's, not the one the message was for.
            let (at, shown) = match self.others.switched_at.take() {
                Some(at) => (at, self.rig.slot),
                None => (reqs.len(), slot),
            };
            out.extend(
                reqs.into_iter()
                    .enumerate()
                    .map(|(i, q)| (if i < at { slot } else { shown }, q)),
            );
        } else if let Some(v) = self.enter(to) {
            out.extend(
                self.update_active(msg, keymap)
                    .into_iter()
                    .map(|q| (slot, q)),
            );
            let name = self.rig_label(&self.rig);
            if self.leave(v) && !conn {
                self.warn(ac2_scene::chrome::rig_window_elsewhere(&name));
            }
        }
        if stop_all {
            let others: Vec<(u32, RigId)> = self
                .rigs()
                .filter(|r| r.slot != slot)
                .map(|r| (r.slot, r.id))
                .collect();
            for (s, id) in others {
                if let Some(qs) = self.visit(id, |st| {
                    let mut q = Vec::new();
                    st.stop_stimulus_here(&mut q);
                    q
                }) {
                    out.extend(qs.into_iter().map(|q| (s, q)));
                }
            }
        }
        self.follow_rig_ids(&ids);
        let was_shown = self.rig.slot;
        let shown = self.close_duplicates();
        let slot = self.rig.slot;
        if slot != was_shown && self.rig_in_slot(was_shown).is_none() {
            // The rig shown closed as the same daemon as the rig now shown: what the message
            // asked of it (a window's last act) is asked of this one.
            // A layout stored is the exception: its call's reply is matched by the rig that
            // sent it, so the rig now shown has taken it over to store itself, once.
            let layout = |q: &Request| {
                matches!(
                    q,
                    Request::Call {
                        cmd: Command::MeasLayout { .. },
                        ..
                    }
                )
            };
            out.retain(|(s, q)| *s != was_shown || !layout(q));
            for (s, _) in &mut out {
                if *s == was_shown {
                    *s = slot;
                }
            }
        }
        out.extend(shown.into_iter().map(|q| (slot, q)));
        self.settle_pins();
        // The stage view draws no bar: whatever led into it (W, F, undo, a layout
        // restored), a field or menu of the bar left open there would take the keys unseen.
        if self.stage_view() && matches!(self.overlay, super::Overlay::Bar(_)) {
            self.overlay = super::Overlay::None;
        }
        if !tick {
            self.others.rig_lists.outdated();
        }
        let mut out: Vec<(RigId, Request)> = out
            .into_iter()
            .filter_map(|(s, q)| self.rig_in_slot(s).map(|r| (r.id, q)))
            .collect();
        if let Some(m) = self.others.row_due.take() {
            out.extend(self.update(m, keymap));
        }
        out.extend(
            std::mem::take(&mut self.others.elsewhere)
                .into_iter()
                .filter(|(r, _)| self.find_rig(*r).is_some()),
        );
        out
    }

    /// A rig whose hello named another id than it had (the first hello, or another daemon
    /// at its address): its panes and window follow it.
    fn follow_rig_ids(&mut self, before: &[(u32, RigId)]) {
        for &(slot, old) in before {
            let Some(new) = self.rig_in_slot(slot).map(|r| r.id) else {
                continue;
            };
            if new == old {
                continue;
            }
            let repin = |l: &mut Layout| {
                for v in l.views.values_mut() {
                    if v.rig == PaneRig::Rig(old) {
                        v.rig = PaneRig::Rig(new);
                    }
                }
            };
            repin(&mut self.layout);
            self.history.layouts_mut(repin);
            for s in self.others.screens.values_mut() {
                repin(&mut s.layout);
                s.steps.layouts_mut(repin);
            }
            if let Some(s) = self.others.screens.remove(&old) {
                self.others.screens.insert(new, s);
            }
            if self.window_rig == Some(old) {
                self.window_rig = Some(new);
            }
        }
    }

    /// Closes each rig that said hello as one already held: the same daemon reached twice.
    /// Returns the requests of the rig now shown, if the held one took its place.
    fn close_duplicates(&mut self) -> Vec<Request> {
        let mut shown = Vec::new();
        self.show_held_for_duplicate(&mut shown);
        // Made after the message's own requests were finished: finished here.
        self.finish_requests(&mut shown, 0);
        // The message's panes were compared already; the next one starts from these.
        self.others.switch_watch = None;
        let dups: Vec<u32> = self
            .rigs()
            .filter(|r| r.duplicate.is_some())
            .map(|r| r.slot)
            .collect();
        for slot in dups {
            let Some(i) = self.others.background.iter().position(|r| r.slot == slot) else {
                continue;
            };
            let r = self.others.background.remove(i);
            self.warn(ac2_scene::chrome::rig_already_connected(
                &self.rig_label(&r),
            ));
            self.others.closing.push(r);
        }
        shown
    }

    /// The rig shown said hello as one held in the background (the same daemon, reached at
    /// another address too): the held rig takes its place on the screen shown, and the shown
    /// link goes the way of any other duplicate. Left shown, its hello is never taken and it
    /// says "connecting" for good while its link runs. Waits while a window is open: the
    /// window acts on the rig it opened on.
    fn show_held_for_duplicate(&mut self, out: &mut Vec<Request>) {
        let Some(held) = self.rig.duplicate else {
            return;
        };
        if self.others.visiting.is_some()
            || !matches!(self.overlay, Overlay::None | Overlay::RigMenu(_))
        {
            return;
        }
        let Some(i) = self
            .others
            .background
            .iter()
            .position(|r| r.id == held && r.duplicate.is_none())
        else {
            return;
        };
        std::mem::swap(&mut self.rig, &mut self.others.background[i]);
        // A screen of the held rig's own made and not listed yet is on the screen kept for
        // it, which the screen up supersedes: set aside from there first.
        // Its `up` is set only while it is shown, and it leaves the screen only by a switch,
        // which keeps its screen: with `up`, a kept screen is there.
        let kept = self.others.screens.remove(&held);
        if let Some(mut s) = kept
            && self.rig.due.made.up.is_some()
        {
            std::mem::swap(&mut self.layout, &mut s.layout);
            self.set_aside_made_up();
            std::mem::swap(&mut self.layout, &mut s.layout);
        }
        // The same daemon: what the link closing waits on is this link's to wait on, its
        // replies heard here — the measurements it made (their screens and stores), the
        // forms whose creation is on its way, the layouts not yet stored.
        let dup = &mut self.others.background[i];
        let made = std::mem::take(&mut dup.due.made);
        let unstored = dup.layout_queue.take_unstored();
        let due = &mut self.rig.due;
        let gone = &mut dup.due;
        due.pane_on_create = due.pane_on_create.take().or(gone.pane_on_create.take());
        due.split_on_create = due.split_on_create.take().or(gone.split_on_create.take());
        due.stack_on_create = due.stack_on_create.take().or(gone.stack_on_create.take());
        // The screen up stays the duplicate's, and so do the panes it holds as one
        // measurement's own (none: no measurement's).
        self.rig.choice.own_panes = dup.choice.own_panes;
        self.rig.due.made.adopt(made, &self.rig.answers);
        self.store_over_this_link(unstored, out);
        self.now_shown(false, out);
    }

    /// Shows rig `to`: its windows and keys are the operator's, and its screen is the one
    /// on screen — each rig keeps its own panes, focus and picks, so the screen left comes
    /// back exactly when its rig is shown again. A rig shown for the first time starts on
    /// its selected (else first) measurement, as that row brings it; with no measurement,
    /// on one empty pane. A pane showing another rig's curve (a row dragged there) is part
    /// of the screen it is on. Refused while a window is open: the window acts on the rig
    /// it opened on.
    pub(super) fn switch_rig(&mut self, to: RigId, out: &mut Vec<Request>) {
        if self.others.visiting.is_some() || to == self.rig.id {
            return;
        }
        if !matches!(self.overlay, Overlay::None | Overlay::RigMenu(_)) {
            self.warn(ac2_scene::chrome::RIG_SWITCH_WINDOW_OPEN);
            return;
        }
        let Some(i) = self.others.background.iter().position(|r| r.id == to) else {
            return;
        };
        self.overlay = Overlay::None;
        self.flush_layout_drag(out);
        let from = self.rig.id;
        // Every pane of the screen left is its rig's, an empty one too: what waits for a
        // pane (a measurement by name) finds it there and not on the rig shown.
        let pin = |l: &mut Layout| {
            for v in l.views.values_mut() {
                if v.rig == PaneRig::Active {
                    v.rig = PaneRig::Rig(from);
                }
            }
        };
        pin(&mut self.layout);
        self.history.layouts_mut(pin);
        // Whose own panes these are stays with the rig and its screen: the next rig's
        // edits are of its own screen, and never land in this one's measurement's layout.
        self.rig.due.own_panes_due = false;
        self.rig.due.row_curve = None;
        self.rig.input_pick = None;
        // What was asked so far is the rig left's: its edits wait in its own chains.
        self.finish_requests(out, 0);
        // Read on the rig left's home range, before its session is swapped out.
        let left_freq = self.stored_freq();
        std::mem::swap(&mut self.rig, &mut self.others.background[i]);
        self.others.switched_at = Some(out.len());
        let left = Screen {
            layout: self.layout.clone(),
            steps: self.history.take_steps(),
            freq: left_freq,
        };
        let mut freq = None;
        let first_time = match self.others.screens.remove(&to) {
            Some(screen) => {
                self.layout.restore(&screen.layout);
                self.history.put_steps(screen.steps);
                freq = screen.freq;
                false
            }
            None => {
                // Pane ids go on from the screen left: what is kept by a pane's id (a
                // level range) never follows a pane of another screen.
                let id = self.layout.fresh_id();
                let views = BTreeMap::from([(id, View::of(PaneKind::Transfer))]);
                self.layout.install(PaneNode::Leaf(id), views, id);
                self.layout.maximized = false;
                true
            }
        };
        self.others.screens.insert(from, left);
        self.show_screen_freq(freq);
        self.now_shown(first_time, out);
    }

    /// The rig in `rig` has just become the one shown, its screen up (`first_time`: a
    /// screen of one empty pane, it had none): every way a rig comes on screen ends here.
    /// Its panes on that screen follow the rig shown; what its own answers opened while it
    /// was in the background comes now ([`Self::open_made_away`]), else a first screen is
    /// due; a layout another client gave its own panes meanwhile goes up; and what the rest
    /// of the message does to the panes is compared with them as they are now.
    fn now_shown(&mut self, first_time: bool, out: &mut Vec<Request>) {
        let id = self.rig.id;
        let unpin = |l: &mut Layout| {
            for v in l.views.values_mut() {
                if v.rig == PaneRig::Rig(id) {
                    v.rig = PaneRig::Active;
                }
            }
        };
        unpin(&mut self.layout);
        self.history.layouts_mut(unpin);
        self.pane_local.plate_hover = None;
        self.pane_local.pointer3d = None;
        // A measurement made while the rig was away brings the screen it opens on.
        let made = self.open_made_away(out);
        self.rig.due.first_screen |= first_time && !self.others.row_follows && !made;
        self.show_theirs_kept();
        self.others.switch_watch = Some(self.panes_watch());
    }

    /// Pane `p`'s view, on the screen up or on one kept for a rig not shown (pane ids are
    /// never shared between screens).
    pub(super) fn held_view(&self, p: PaneId) -> Option<&View> {
        self.layout.view(p).or_else(|| {
            self.others
                .screens
                .values()
                .find_map(|s| s.layout.views.get(&p))
        })
    }

    /// [`Self::held_view`], to edit.
    pub(super) fn held_view_mut(&mut self, p: PaneId) -> Option<&mut View> {
        if self.layout.views.contains_key(&p) {
            return self.layout.view_mut(p);
        }
        self.others
            .screens
            .values_mut()
            .find_map(|s| s.layout.views.get_mut(&p))
    }

    /// Closes rig `id`: its link stops the stimulus it holds and gives up its lease before
    /// it goes ([`crate::conn::Conn::close`]); its screen goes with it, and a pane of
    /// another rig's screen showing its curve stays, saying it is not connected.
    /// The last rig is never closed: the app always shows one.
    pub(super) fn close_rig(&mut self, id: RigId, out: &mut Vec<Request>) {
        if !self.many_rigs() || self.others.visiting.is_some() {
            return;
        }
        if id == self.rig.id {
            let Some(next) = self.rigs_in_order().into_iter().find(|r| r.id != id) else {
                return;
            };
            let next = next.id;
            self.switch_rig(next, out);
            if self.rig.id == id {
                return;
            }
        }
        let Some(i) = self.others.background.iter().position(|r| r.id == id) else {
            return;
        };
        let r = self.others.background.remove(i);
        self.others.screens.remove(&id);
        self.park_closed_rig(&r);
        let name = self.rig_label(&r);
        self.others.rig_names.insert(id, name.clone());
        let before = self.prefs.rigs.len();
        self.prefs.rigs.retain(|p| p.id != id);
        self.prefs_dirty |= self.prefs.rigs.len() != before;
        self.toast(ac2_scene::chrome::rig_closed(&name));
        self.others.closing.push(r);
    }

    /// The rows of the rigs drop-down: every rig in the order added, Connect…, and closing
    /// the rig shown when there is another to show.
    pub fn rig_menu_rows(&self) -> Vec<RigRow> {
        let mut rows: Vec<RigRow> = self
            .rigs_in_order()
            .into_iter()
            .map(|r| RigRow::Rig(r.id))
            .collect();
        rows.push(RigRow::Connect);
        if self.many_rigs() {
            rows.push(RigRow::Close(self.active()));
        }
        rows
    }

    /// The rigs drop-down opens, on the rig shown. Not while a window is open: switching
    /// would leave the window on another rig.
    pub(super) fn open_rig_menu(&mut self) {
        if matches!(self.overlay, Overlay::RigMenu(_)) {
            self.overlay = Overlay::None;
            return;
        }
        if !matches!(self.overlay, Overlay::None) {
            return;
        }
        let rows = self.rig_menu_rows();
        let index = rows
            .iter()
            .position(|r| *r == RigRow::Rig(self.active()))
            .unwrap_or(0);
        self.overlay = Overlay::RigMenu(RigMenu { index });
    }

    /// A row of the rigs drop-down taken.
    pub(super) fn rig_pick(&mut self, row: RigRow, out: &mut Vec<Request>) {
        if matches!(self.overlay, Overlay::RigMenu(_)) {
            self.overlay = Overlay::None;
        } else if !matches!(self.overlay, Overlay::None) {
            return;
        }
        match row {
            RigRow::Rig(id) => self.switch_rig(id, out),
            RigRow::Connect => self.want_connect_dialog = true,
            RigRow::Close(id) => self.close_rig(id, out),
        }
    }

    /// Up/Down/Home/End/Enter in the rigs drop-down.
    pub(super) fn rig_menu_key(&mut self, mut menu: RigMenu, chord: Chord, out: &mut Vec<Request>) {
        use eframe::egui::Key;
        let rows = self.rig_menu_rows();
        let n = rows.len();
        match chord.key {
            Key::ArrowDown => menu.index = (menu.index + 1) % n,
            Key::ArrowUp => menu.index = (menu.index + n - 1) % n,
            Key::Home | Key::PageUp => menu.index = 0,
            Key::End | Key::PageDown => menu.index = n - 1,
            Key::Enter => {
                if let Some(r) = rows.get(menu.index) {
                    self.rig_pick(*r, out);
                }
                return;
            }
            _ => return,
        }
        self.overlay = Overlay::RigMenu(menu);
    }

    /// The wheel over the rigs drop-down.
    pub(super) fn rig_menu_wheel(&mut self, mut menu: RigMenu, rows: i32) {
        let n = self.rig_menu_rows().len() as i64;
        menu.index = (menu.index as i64 + i64::from(rows)).clamp(0, n - 1) as usize;
        self.overlay = Overlay::RigMenu(menu);
    }

    /// The rig in `rig` said hello with `id`: a rig already held is not taken twice.
    pub(super) fn is_duplicate(&self, id: RigId) -> bool {
        self.rigs()
            .chain(self.others.closing.iter())
            .any(|r| r.slot != self.rig.slot && r.id == id && r.duplicate.is_none())
    }

    /// The rig in `rig` connected: remembered (where it was reached, its id and name) for
    /// the next start.
    pub(super) fn remember_rig(&mut self) {
        let Some(addr) = self.rig.addr.clone() else {
            return;
        };
        let entry = crate::prefs::RememberedRig {
            id: self.rig.id,
            name: self.rig.name.clone(),
            addr,
        };
        let at = self
            .prefs
            .rigs
            .iter()
            .position(|p| p.id == entry.id || p.addr == entry.addr);
        match at {
            Some(i) if self.prefs.rigs[i] == entry => {}
            Some(i) => {
                self.prefs.rigs[i] = entry;
                self.prefs.rigs.dedup_by(|a, b| a.id == b.id);
                self.prefs_dirty = true;
            }
            None => {
                self.prefs.rigs.push(entry);
                self.prefs_dirty = true;
            }
        }
    }

    /// Before a message: each pane's content, so the panes given content by it are set on
    /// the rig that gave it.
    pub(super) fn pane_contents(&self) -> BTreeMap<PaneId, View> {
        self.layout.views.clone()
    }

    /// After a message: panes given content (or new) are set on the rig it was for.
    pub(super) fn set_pane_rigs(&mut self, before: &BTreeMap<PaneId, View>) {
        let here = self.here();
        for (id, v) in &mut self.layout.views {
            match before.get(id) {
                // Set on a rig by the message itself (a pick of another rig's row).
                Some(b) if b.rig != v.rig => {}
                Some(b) if b.meas == v.meas && b.meters == v.meters => {}
                Some(_) => v.rig = here,
                None if v.rig == PaneRig::Active => v.rig = here,
                None => {}
            }
        }
    }
}

/// What a rig is called. This computer's `ac2d` is named by the host (`kettu`): one runs per
/// user, and its own name cannot tell a default from one given. Any other rig: its daemon's
/// name, else the host it is reached at, by name where its advert gave one.
fn label_of(r: &RigState, host: &str) -> String {
    if !host.is_empty() && matches!(r.addr, Some(crate::prefs::RigAddr::Local)) {
        return host.to_owned();
    }
    if !r.name.is_empty() {
        return r.name.clone();
    }
    if let (
        ConnState::Connecting { .. } | ConnState::Failed { .. },
        Some(crate::prefs::RigAddr::Network {
            host, mdns_host, ..
        }),
    ) = (&r.conn, &r.addr)
    {
        return ac2_scene::top_bar::host_name(host, mdns_host.as_deref());
    }
    match &r.conn {
        ConnState::Connecting { target } | ConnState::Failed { target, .. } => target.clone(),
        ConnState::Connected { name, target, .. } => {
            if name.is_empty() {
                target.clone()
            } else {
                name.clone()
            }
        }
    }
}

/// A rig's line on the Connection page's *Clocks* or *Between rigs*, with the facts behind
/// it under the fold `fold`.
#[derive(Clone, Debug, PartialEq)]
pub struct ClockFold {
    pub fold: crate::settings::ConnLine,
    pub line: String,
    /// The line's hover, where it has one.
    pub tip: Option<&'static str>,
    pub details: Vec<String>,
}
