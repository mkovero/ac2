//! The remembered pane layout, the preferences, the stream watch and the key hints.

use crate::state::*;

impl AppState {
    // ----- reducer -----------------------------------------------------------------------

    /// Once the daemon's state is known, each pane shows the measurement it showed when the
    /// app last ran (or before the daemon lost it), once one of that name (and kind) exists:
    /// meanwhile nothing; a name the daemon never listed is dropped. With no layout
    /// remembered, the one pane is given the rig's first measurement once, as a pick of its
    /// own (an empty daemon leaves it empty, for the first measurement made to take).
    pub(in crate::state) fn restore_pane_meas(&mut self) {
        // A layout the operator changed is theirs from then on.
        let fresh = Layout::default();
        if self.layout.root != fresh.root || self.layout.views != fresh.views {
            self.pane_auto = false;
        }
        if self.daemon().is_none() {
            return;
        }
        // The first pane shows what the daemon measures: its first measurement, picked.
        // Not while a measurement made here is on its way: that one takes the pane.
        let making = self.rig.due.pane_on_create.is_some()
            || self.rig.due.split_on_create.is_some()
            || self.rig.due.made.making();
        if self.pane_auto
            && !making
            && self.pane_ours(self.layout.focus)
            && let Some((id, kind)) = self
                .measurements()
                .first()
                .map(|m| (m.id, PaneKind::for_kind(&m.config.kind)))
        {
            self.pane_auto = false;
            let f = self.layout.focus;
            self.set_pane_kind(f, kind);
            if let Some(v) = self.layout.view_mut(f) {
                v.meas = Some(id);
            }
        }
        self.restore_with_names();
        if self.rig.pending.pane_meas.is_empty() {
            return;
        }
        let pending = std::mem::take(&mut self.rig.pending.pane_meas);
        for (pane, name) in pending {
            // Given another measurement meanwhile: the pane's choice now.
            // A pane of a screen kept for a rig not shown waits there as on screen.
            let Some(kind) = self
                .held_view(pane)
                .filter(|v| v.meas.is_none() && self.ours(v))
                .map(|v| v.kind)
            else {
                continue;
            };
            let id = self
                .measurements()
                .iter()
                .find(|m| m.config.name == name && kind.shows(&m.config.kind))
                .map(|m| m.id);
            let Some(id) = id else {
                // Gone for now (a stream reopening, salvaged, a daemon restarting makes it
                // again), or none made yet: it comes back. One the daemon never listed is
                // not coming: the pane's usual choice is it, and nothing is saved for it.
                if self.rig.choice.meas_seen.contains(&name) || self.measurements().is_empty() {
                    self.rig.pending.pane_meas.insert(pane, name);
                }
                continue;
            };
            if let Some(v) = self.held_view_mut(pane) {
                v.meas = Some(id);
            }
            self.rig.pending.deleted.remove(&pane);
            // The focused pane's measurement is the selection, unless the operator chose
            // another since.
            if self.layout.focus == pane
                && (self.rig.selected.is_none() || self.selection_is_standin())
            {
                self.select_on(pane, id);
                // Still this app's pick: a viewer nobody touches neither takes this
                // measurement's own panes nor gives it its own.
                self.rig.choice.standin = Some(id);
            }
        }
    }

    /// The measurement listed now under the name of one that went.
    pub(in crate::state) fn back_again(&self, name: &Option<String>) -> Option<MeasId> {
        let name = name.as_ref()?;
        let listed = self.measurements();
        let m = listed.iter().find(|m| m.config.name == *name)?;
        Some(m.id)
    }

    /// After a restore (the app started, the daemon restarted, the stream reopened) the
    /// highlight is on what the bar and the keys act on: the row the operator had chosen
    /// stays chosen and a pane showing it takes the focus; with that one gone, or none
    /// chosen, the focused pane's measurement is selected, once it has one. A row chosen
    /// since is left alone.
    pub(in crate::state) fn select_restored(&mut self) {
        // The panes of a rig in the background are not on screen.
        if self.others.visiting.is_some() || self.rig.choice.restored.is_none() {
            return;
        }
        let f = self.layout.focus;
        let theirs = !self.selection_is_standin() || self.rig.selected_trace.is_some();
        if !theirs && self.pane_meas(f).is_none() && self.rig.pending.pane_meas.contains_key(&f) {
            return;
        }
        let was = self.rig.choice.restored.take();
        if self.rig.selected != was || self.rig.due.own_panes_due {
            return;
        }
        if theirs {
            self.focus_marked();
            return;
        }
        if self.group_of_shown(self.acted_meas()) == self.group_of_shown(self.selected_meas()) {
            return;
        }
        let Some(id) = self.pane_meas(f).map(|m| m.id) else {
            return;
        };
        self.rig.choice.standin = Some(id);
        self.rig.selected = Some(id);
        self.rig.selected_live = None;
        self.scroll_to_selected_row();
    }

    /// Entries behind the leads read from `ui.toml` (the daemon's state is known): each
    /// keeps the id it was stored with while that still has its name (names may repeat),
    /// else takes the id of what has its name now, else keeps its id.
    fn restore_with_names(&mut self) {
        let named = std::mem::take(&mut self.rig.pending.with_names);
        for (pane, list) in named {
            let Some(v) = self.layout.view(pane).copied().filter(|v| self.ours(v)) else {
                continue;
            };
            let now = |p: Pick, name: &str| -> Pick {
                let what = match p.what {
                    EntryRef::Group { meas } | EntryRef::Live { meas } => self
                        .measurements()
                        .iter()
                        .filter(|m| m.config.name == name)
                        .min_by_key(|m| m.id != meas)
                        .map(|m| match p.what {
                            EntryRef::Live { .. } => EntryRef::Live { meas: m.id },
                            _ => EntryRef::Group { meas: m.id },
                        }),
                    EntryRef::Trace { trace } => self
                        .stored_traces()
                        .into_iter()
                        .filter(|t| t.edit.name == name)
                        .min_by_key(|t| t.id != trace)
                        .map(|t| EntryRef::Trace { trace: t.id }),
                };
                Pick {
                    what: what.unwrap_or(p.what),
                    ..p
                }
            };
            let picks: Vec<Pick> = v
                .with
                .as_slice()
                .iter()
                .map(|p| match list.iter().find(|(q, _)| q == p) {
                    Some((_, name)) => now(*p, name),
                    None => *p,
                })
                .collect();
            if let Some(v) = self.layout.view_mut(pane) {
                v.with = With::of(&picks);
            }
        }
    }

    /// The layout as it is now, as the preferences keep it.
    pub fn layout_prefs(&self) -> crate::prefs::LayoutPrefs {
        // Unknown until the daemon's state is (and while a remembered one waits for it):
        // keep what the preferences say. No layout of the operator's yet: none is kept, and
        // neither are its panes' level axes (an automatic fit or a zoom there is no layout
        // choice: kept, the panes would stop taking the first measurement's kind).
        let panes = (!self.pane_auto).then(|| crate::prefs::PanesPrefs {
            root: self.layout.root.clone(),
            focus: self.layout.focus,
            views: self
                .layout
                .root
                .leaves()
                .into_iter()
                .filter_map(|id| {
                    let v = self.layout.view(id)?;
                    Some(crate::prefs::PanePrefs {
                        id,
                        kind: v.kind,
                        measurement: self.pane_pref_meas(id, v),
                        curves: self.pane_pref_curves(id, v),
                        meters: v.meters,
                        rig: self.pane_pref_rig(v),
                        modes: v.modes,
                        levels: self.operator_levels(id),
                        plates: v.plates,
                    })
                })
                .collect(),
        });
        crate::prefs::LayoutPrefs {
            panes,
            maximized: self.layout.maximized,
            fullscreen: self.fullscreen,
            panes_only: self.panes_only,
        }
    }

    /// Unfolded measurements remembered by name (in the prefs, or ones the daemon took away)
    /// become ids once the daemon lists a measurement of that name; after that, a rename
    /// keeps the fold on the measurement and a new one of an old name starts folded.
    ///
    /// A name several measurements share unfolds each of them: it cannot say which was
    /// meant, and one too many unfolded hides nothing. A name no measurement has waits as
    /// a pane's remembered measurement does: while the daemon lists none, or once listed
    /// (it comes back with a stream reopening).
    pub(in crate::state) fn restore_meas_choices(&mut self) {
        if self.daemon().is_none() {
            return;
        }
        if self.rig.folds_of != Some(self.rig.id) {
            let saved = self.prefs.unfolded.get(&self.rig.id);
            self.rig.pending.unfolded =
                saved.map_or_else(BTreeSet::new, |u| u.measurements.clone());
            if saved.is_some_and(|u| u.imported) {
                self.rig.unfolded.insert(TraceOwner::Imported);
            } else {
                self.rig.unfolded.remove(&TraceOwner::Imported);
            }
            self.rig.folds_of = Some(self.rig.id);
        }
        if self.rig.pending.unfolded.is_empty() {
            return;
        }
        let ms: Vec<(MeasId, String)> = self
            .measurements()
            .iter()
            .map(|m| (m.id, m.config.name.clone()))
            .collect();
        let seen = &self.rig.choice.meas_seen;
        let resolve = |pending: &mut BTreeSet<String>, ids: &mut BTreeSet<MeasId>| {
            pending.retain(|name| {
                let before = ids.len();
                ids.extend(ms.iter().filter(|(_, n)| n == name).map(|(id, _)| *id));
                ids.len() == before && (ms.is_empty() || seen.contains(name))
            });
        };
        let mut unfolded = BTreeSet::new();
        resolve(&mut self.rig.pending.unfolded, &mut unfolded);
        self.rig
            .unfolded
            .extend(unfolded.into_iter().map(|meas| TraceOwner::Meas { meas }));
    }

    /// Saves which groups of the rig in `rig` are unfolded with the preferences when it
    /// changed; its own branch's fold is kept there as it changes.
    pub(in crate::state) fn remember_folds(&mut self) {
        // Until its daemon's state is known, what the preferences say of it stands.
        if self.daemon().is_none() || self.rig.folds_of != Some(self.rig.id) {
            return;
        }
        let open = &self.rig.unfolded;
        let measurements = self
            .measurements()
            .iter()
            .filter(|m| open.contains(&TraceOwner::Meas { meas: m.id }))
            .map(|m| m.config.name.clone())
            .chain(self.rig.pending.unfolded.iter().cloned())
            .collect();
        let now = crate::prefs::Unfolded {
            rig: !self.rig_folded(self.rig.id),
            imported: open.contains(&TraceOwner::Imported),
            measurements,
        };
        let saved = self.prefs.unfolded.get(&self.rig.id);
        if saved.cloned().unwrap_or_default() != now {
            self.prefs.unfolded.insert(self.rig.id, now);
            self.prefs_dirty = true;
        }
    }

    /// Saves the layout (with each pane's level axes and display settings) with the
    /// preferences when it changed.
    pub(in crate::state) fn remember_layout(&mut self) {
        self.prune_levels();
        let now = self.layout_prefs();
        if now != self.prefs.layout {
            self.prefs.layout = now;
            self.prefs_dirty = true;
        }
    }

    /// What needs metering: the stream's input meters while a stream is open (the
    /// sidebar shows them all the time) or a dialog meters inputs, and a device preview (the
    /// stream dialog on a device the stream does not capture).
    pub(in crate::state) fn meter_wants(
        &self,
    ) -> (
        bool,
        Option<(ac2_proto::model::BackendKind, ac2_proto::model::DeviceId)>,
    ) {
        let stream = self.open_stream().is_some();
        match &self.overlay {
            _ if self.overlay.stream().is_some() => {
                (true, self.overlay.stream().and_then(|d| d.preview_target()))
            }
            Overlay::Form(_) => (true, None),
            _ => (stream, None),
        }
    }

    /// Follows what the always-on parts of the window need from the mirror: the device
    /// list once per stream (the inputs' channel names), and when the running sweep's
    /// step began.
    pub(in crate::state) fn sync_stream_watch(&mut self, out: &mut Vec<Request>) {
        let epoch = self
            .daemon()
            .filter(|s| s.stream.open.is_some())
            .map(|s| s.stream.epoch);
        if let Some(e) = epoch
            && self.rig.devices.is_none()
            && self.rig.asked.devices_for != Some(e)
            && self.connected()
        {
            self.rig.asked.devices_for = Some(e);
            if !matches!(self.overlay, Overlay::Settings(_) | Overlay::Form(_)) {
                out.push(Request::Devices);
            }
        }
        let run = self
            .daemon()
            .and_then(|s| s.sweep.as_ref())
            .filter(|r| r.active())
            .map(|r| (r.id, r.status.clone()));
        match run {
            None => self.rig.sweep.step_seen = None,
            Some((id, status)) => {
                let same = self
                    .rig
                    .sweep
                    .step_seen
                    .as_ref()
                    .is_some_and(|(i, s, _)| *i == id && *s == status);
                if !same {
                    self.rig.sweep.step_seen = Some((id, status, self.now_s));
                }
            }
        }
    }

    /// Takes the preferences read at startup, and the view choices they hold: the layout as
    /// last left (the measurements each pane showed come back once the daemon's state is
    /// known). Nothing here arms or plays anything.
    pub fn set_prefs(&mut self, prefs: UiPrefs) {
        let l = &prefs.layout;
        self.rig.pending.pane_meas.clear();
        self.others.rig_pending.clear();
        self.level_axes.pane_levels.clear();
        self.level_axes.level_set.clear();
        self.level_axes.spectrum_hold.clear();
        self.level_axes.framed.clear();
        match &l.panes {
            Some(p) => {
                let views = p
                    .views
                    .iter()
                    .map(|v| {
                        (
                            v.id,
                            View {
                                kind: v.kind,
                                meas: None,
                                with: With::of(
                                    &v.curves
                                        .iter()
                                        .map(|c| Pick {
                                            rig: c.rig.as_ref().map(|(r, _)| *r),
                                            what: c.what,
                                        })
                                        .collect::<Vec<_>>(),
                                ),
                                walk: None,
                                meters: v.meters,
                                modes: v.modes,
                                plates: v.plates,
                                rig: v
                                    .rig
                                    .as_ref()
                                    .map_or(PaneRig::Active, |(r, _)| PaneRig::Rig(*r)),
                            },
                        )
                    })
                    .collect();
                self.layout = Layout::of(p.root.clone(), views, p.focus);
                for v in &p.views {
                    self.set_operator_levels(v.id, &v.levels);
                    for (r, name) in v
                        .rig
                        .iter()
                        .chain(v.curves.iter().filter_map(|c| c.rig.as_ref()))
                    {
                        self.others
                            .rig_names
                            .entry(*r)
                            .or_insert_with(|| name.clone());
                    }
                    let named: Vec<(Pick, String)> = v
                        .curves
                        .iter()
                        .filter(|c| c.rig.is_none())
                        .filter_map(|c| Some((Pick::here(c.what), c.name.clone()?)))
                        .collect();
                    if !named.is_empty() && v.rig.is_none() {
                        self.rig.pending.with_names.insert(v.id, named);
                    }
                    if let Some(n) = &v.measurement
                        && self.layout.views.contains_key(&v.id)
                    {
                        // A pinned pane's measurement waits for its rig, held now or not.
                        match &v.rig {
                            Some((r, _)) => {
                                self.others
                                    .rig_pending
                                    .entry(*r)
                                    .or_default()
                                    .insert(v.id, n.clone());
                            }
                            None => {
                                self.rig.pending.pane_meas.insert(v.id, n.clone());
                            }
                        }
                    }
                }
                self.pane_auto = false;
            }
            None => {
                self.layout = Layout::default();
                self.pane_auto = true;
            }
        }
        // The frequency axis is the measurement's, kept with its panes: home until a
        // measurement's layout brings its range (`show_freq_of`), checked against the rig's
        // rate once a session says it (`follow_freq_home`).
        let home = self.freq_home();
        self.nav = crate::anim::FreqNav::new(home);
        self.view.freq = home;
        self.freq_rate = None;
        self.freq_uncut = None;
        self.layout.maximized = l.maximized;
        self.fullscreen = l.fullscreen;
        self.panes_only = l.fullscreen && l.panes_only;
        self.view.unresolved = prefs.resolution_marker;
        self.view.range_band = prefs.range_band;
        self.view.sim_hints = prefs.sim_hints;
        self.view.jump_prominence_db = prefs.jump_prominence_db;
        self.prefs = prefs;
        self.rig.folds_of = None;
        self.restore_meas_choices();
    }

    /// W: the split layout → the focused pane alone → the focused pane full screen (the
    /// window too) → the split layout again. In F's panes-only full screen, W steps between
    /// all the panes and the focused one alone, staying full screen: leaving full screen is
    /// F's.
    pub(in crate::state) fn cycle_layout(&mut self) {
        if self.panes_only {
            self.layout.maximized = !self.layout.maximized;
        } else if !self.layout.maximized {
            self.layout.maximized = true;
        } else if !self.fullscreen {
            self.fullscreen = true;
        } else {
            self.layout.maximized = false;
            self.fullscreen = false;
        }
    }

    /// F: windowed → the window full screen → the panes alone full screen (every pane of
    /// the layout, no top bar or lists) → windowed. With one pane alone (W) the window full
    /// screen already shows the pane alone, so F leaves full screen from there.
    pub(in crate::state) fn cycle_fullscreen(&mut self) {
        if !self.fullscreen {
            self.fullscreen = true;
            self.panes_only = false;
        } else if !self.panes_only && !self.layout.maximized {
            self.panes_only = true;
        } else {
            self.fullscreen = false;
            self.panes_only = false;
        }
    }

    /// Straight to F's last step, every pane of the layout alone full screen; F leaves it.
    pub(in crate::state) fn show_panes_only(&mut self) {
        self.fullscreen = true;
        self.panes_only = true;
        self.layout.maximized = false;
    }

    /// The stage view: the focused pane alone with the window full screen, so the screen
    /// holds only the pane's picture (no top bar, list or pane frame; a plot keeps one slim
    /// line naming it, the SPL meter and its Leq windows read across a room). At traces
    /// only (T) the measured data is alone and fills the screen: no line, legend, caption,
    /// banner or anything the app paints over a pane ([`ac2_scene::view::PlotChrome::naked`]).
    /// Full screen is the operator's explicit choice to see only the pane: the stimulus
    /// arming, playing or stopping and a sweep running change nothing on it (no top bar,
    /// strip or badge comes back, no pane resizes), and Esc and Shift+Esc stop as
    /// everywhere. Outside full screen the top bar shows the stimulus.
    pub fn stage_view(&self) -> bool {
        self.fullscreen && (self.layout.maximized || self.panes_only)
    }

    /// Whether `pane` is drawn naked: the stage view at traces only, its measured data
    /// alone with nothing painted over it.
    pub fn pane_naked(&self, pane: PaneId) -> bool {
        self.pane_modes(pane).chrome.naked(self.stage_view())
    }

    /// Whether the stage shows the focused pane naked: then nothing ambient (a toast) is
    /// painted over the screen, which is the data alone.
    pub fn naked_stage(&self) -> bool {
        self.pane_naked(self.layout.focus)
    }

    /// Whether the panes show key hints now: on in the preferences, and never in the stage
    /// view (the audience sees the windows alone).
    pub fn key_hints_shown(&self) -> bool {
        self.prefs.key_hints && !self.stage_view()
    }

    /// The hint line of `pane`: its most used keys as bound in `keymap`, written in `style`,
    /// then the help key. Only the focused pane has one, and only while hints are shown.
    pub fn key_hint_line(
        &self,
        keymap: &Keymap,
        pane: PaneId,
        style: crate::keys::LabelStyle,
    ) -> Option<Vec<crate::hints::KeyHint>> {
        if !self.key_hints_shown() || self.layout.focus != pane {
            return None;
        }
        Some(self.pane_hints(keymap, pane, style))
    }

    /// Every hint of `pane` (the title's tooltip lists them whether or not the line shows).
    /// With an Inputs row picked the focused pane's line opens with that row's keys: they
    /// are laid over the pane's, which follow.
    pub fn pane_hints(
        &self,
        keymap: &Keymap,
        id: PaneId,
        style: crate::keys::LabelStyle,
    ) -> Vec<crate::hints::KeyHint> {
        let scope = self.pane_scope(id);
        let over = self.overlay_scope().filter(|_| self.layout.focus == id);
        crate::hints::line_over(keymap, over, scope, style)
    }
}
