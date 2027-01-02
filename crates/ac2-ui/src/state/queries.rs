//! Read-only views of the state for the scenes and the app (measurements, traces, captions, meters, hints), and the remembered pane layout.

mod captions;
pub(super) mod inputs;
pub(super) mod layout;
pub(super) mod select;

use super::*;

impl AppState {
    /// The active rig's mirrored daemon state ([`RigState::daemon`]).
    pub fn daemon(&self) -> Option<&State> {
        self.rig.daemon()
    }

    /// The active rig's measurements, by id.
    pub fn measurements(&self) -> Vec<&Measurement> {
        self.rig.measurements()
    }

    /// Measurement `id` as this app has it ([`RigState::meas`]).
    pub fn meas(&self, id: MeasId) -> Option<&Measurement> {
        self.rig.meas(id)
    }

    pub fn delay(&self, id: MeasId) -> Option<&ac2_proto::model::Delay> {
        self.rig.delay(id)
    }

    /// `meas.update` of `meas` to `config`, made on the measurement as this app has it
    /// (the daemon refuses it as stale when its configuration changed since). The
    /// measurement stays the session's or the rig's, as it is, and keeps its stimulus,
    /// which only the stimulus bar edits ([`Self::meas_stimulus_update`]).
    pub fn meas_update(&self, meas: MeasId, mut config: ac2_proto::model::MeasConfig) -> Command {
        let m = self.meas(meas);
        if let Some(m) = m {
            config.scope = m.config.scope;
            config.stimulus = m
                .config
                .stimulus
                .clone()
                .filter(|_| config.kind.takes_stimulus());
        }
        // No such measurement: the daemon answers `not_found` before it looks at the base.
        let base = m.map_or(ac2_proto::units::Rev(0), |m| m.edit_rev);
        Command::MeasUpdate { meas, base, config }
    }

    /// `meas.update` of `meas` with `stimulus` and the rest of its configuration as this
    /// app has it; `None` when there is no such measurement.
    pub fn meas_stimulus_update(
        &self,
        meas: MeasId,
        stimulus: ac2_proto::model::StimSpec,
    ) -> Option<Command> {
        let m = self.meas(meas)?;
        let mut config = m.config.clone();
        config.stimulus = Some(stimulus);
        Some(Command::MeasUpdate {
            meas,
            base: m.edit_rev,
            config,
        })
    }

    pub fn selected_meas(&self) -> Option<&Measurement> {
        self.meas(self.rig.selected?)
    }

    /// The measurement of the row marked in the list: the selected one, the owner of the
    /// selected trace or math trace; `None` for one that is filed under Imported.
    fn marked_meas(&self) -> Option<&Measurement> {
        let ms = self.measurements();
        match self.selected_trace_meta() {
            Some(t) => self.meas(ac2_scene::meas_list::group_of(t, &ms).meas()?),
            None => {
                let m = self.selected_meas()?;
                self.meas(ac2_scene::meas_list::meas_group(m, &ms).meas()?)
            }
        }
    }

    /// The measurement the bar shows and Space, S, R and X act on: the focused pane's, or the
    /// marked row's when that is one compared on the pane that the pane's keys can act on.
    pub(crate) fn acted_meas(&self) -> Option<&Measurement> {
        let f = self.layout.focus;
        self.marked_meas()
            .filter(|m| {
                self.others.visiting.is_none() && self.acts_on(f, m) && self.compares(f, m.id)
            })
            .or_else(|| self.pane_meas(f))
    }

    /// Whether the keys of pane `p` can act on `m`. A pane draws stored traces of
    /// measurements of other kinds too: Space, Enter and S there are its own kind's.
    fn acts_on(&self, p: PaneId, m: &Measurement) -> bool {
        let k = &m.config.kind;
        match self.layout.kind(p) {
            // A sweep's runs are drawn there; it plays from the sweep pane.
            PaneKind::Transfer => k.publishes_tf(),
            // One pane kind for two kinds of run: its keys are its own measurement's.
            PaneKind::Distortion => {
                let steps = matches!(k, MeasKind::LevelSteps { .. });
                PaneKind::Distortion.shows(k) && steps == self.pane_steps_meas(p).is_some()
            }
            pane => pane.shows(k),
        }
    }

    /// What the keys act on and whose generator the bar shows.
    pub(super) fn acted(&self) -> (Option<MeasId>, crate::conn::GenRef) {
        (self.acted_meas().map(|m| m.id), self.bar_gen())
    }

    /// `meas`, whose run has ended, is what the keys act on.
    pub(super) fn acts_on_run(&self, meas: MeasId) -> bool {
        let is = |m: &Measurement| m.id == meas;
        self.others.visiting.is_none()
            && (self.acted_meas().is_some_and(is)
                || (self.sweep_view() && self.sweep_meas().is_some_and(is)))
    }

    /// The pane of `kind` worked in last, unless another measurement than `meas` leads it.
    pub(super) fn pane_for_run(&self, kind: PaneKind, meas: MeasId) -> Option<PaneId> {
        self.lead(kind)
            .filter(|p| self.pane_meas(*p).is_none_or(|m| m.id == meas))
    }

    /// Pane `p` draws a curve of measurement `id`'s group compared behind its own.
    fn compares(&self, p: PaneId, id: MeasId) -> bool {
        self.compared_into(p).iter().any(|e| match e {
            EntryRef::Trace { trace } => self.trace_meta(*trace).is_ok_and(|t| {
                ac2_scene::meas_list::group_of(&t, &self.measurements()).meas() == Some(id)
            }),
            EntryRef::Live { meas } | EntryRef::Group { meas } => {
                self.group_of_shown(self.meas(*meas)) == Some(id)
            }
        })
    }

    /// After a row was chosen: when the focused pane neither shows its measurement nor draws
    /// it compared, the focus goes to a pane that does, so the bar and the keys are the
    /// marked row's.
    pub(super) fn focus_marked(&mut self) {
        let Some(id) = self.marked_meas().map(|m| m.id) else {
            return;
        };
        let shows = |p: &PaneId| self.group_of_shown(self.pane_meas(*p)) == Some(id);
        // A stored trace's row is where the trace is drawn; a measurement's own, where the
        // keys act on it.
        let trace = self.selected_trace_meta().is_some();
        let compares = |p: &PaneId| {
            self.compares(*p, id) && (trace || self.meas(id).is_some_and(|m| self.acts_on(*p, m)))
        };
        let f = self.layout.focus;
        if shows(&f) || compares(&f) {
            return;
        }
        let order = self.layout.root.reading_order();
        let to = order.iter().find(|p| shows(p));
        if let Some(p) = to.or_else(|| order.iter().find(|p| compares(p))).copied() {
            self.layout.set_focus(p);
        }
    }

    /// Whether `m`'s live curves are hidden: the measurement's own setting, kept by its
    /// daemon, so every app showing it hides the same.
    pub fn meas_hidden(&self, m: &Measurement) -> bool {
        !m.visible
    }

    /// The keys that act on "the selected curve" (Delete, A) act on the selected stored
    /// trace: it was selected after the measurement. Else on the selected measurement.
    pub fn keys_on_trace(&self) -> bool {
        self.selected_trace_meta().is_some()
    }

    /// The selection is the selected measurement's live-curve row, not its header (both
    /// act on the same curve; the list marks the one picked).
    pub fn live_row_selected(&self) -> bool {
        self.rig.selected_live.is_some()
            && self.rig.selected_live == self.rig.selected
            && !self.keys_on_trace()
    }

    /// The selected stored trace, when the focused pane draws it: a pane key acts on what
    /// its pane shows, and a click on a legend row is how the operator says which of the
    /// pane's curves. A trace selected in the list that the pane does not draw is not the
    /// key's business: the pane's own measurement is.
    pub fn focused_trace(&self) -> Option<&TraceMeta> {
        self.selected_trace_on(self.layout.focus)
    }

    /// The selected stored trace, when pane `f` draws it.
    pub fn selected_trace_on(&self, f: PaneId) -> Option<&TraceMeta> {
        if self.layout.kind(f) == PaneKind::Distortion {
            // The sweep pane draws runs: its own, and those compared behind it.
            let sel = self.rig.selected_trace?;
            return self
                .pane_sweep(f)
                .into_iter()
                .chain(self.compared_sweeps(f))
                .map(|(d, _)| &d.meta)
                .find(|t| t.id == sel);
        }
        self.caption_trace(f)
    }

    /// The run the focused sweep pane shows, when it is one: what a curve key acts on there
    /// with no trace selected, as a live curve is elsewhere.
    pub fn pane_run(&self) -> Option<&TraceMeta> {
        self.shown_run(self.layout.focus)
    }

    /// The run sweep pane `id` shows (none on another pane), as the mirror has it.
    pub fn shown_run(&self, id: PaneId) -> Option<&TraceMeta> {
        if self.layout.kind(id) != PaneKind::Distortion {
            return None;
        }
        let id = self.pane_sweep(id)?.0.meta.id;
        // The mirror's: fetched data keeps the smoothing it was served with.
        self.daemon()?.traces.iter().find(|t| t.id == id)
    }

    /// The live curve a pane key acts on: the selected measurement's when the focused pane
    /// draws it (its own, a math trace of its group, or one compared behind it), else the
    /// pane's own measurement. Never a measurement the pane does not show, whatever the
    /// list has selected.
    pub fn focused_live(&self) -> Option<&Measurement> {
        let f = self.layout.focus;
        let kind = self.layout.kind(f);
        let shown = self.pane_meas(f);
        self.layout.view(f).filter(|v| self.ours(v))?;
        self.selected_meas()
            .filter(|m| self.live_on_pane(kind, m, shown) || self.live_compared_on(kind, m, f))
            .or(shown)
    }

    /// What start/stop and reset act on ([`Self::acted_meas`]). Says what to create when there
    /// is none.
    pub(super) fn focused_pane_meas(&mut self) -> Option<Measurement> {
        let p = self.layout.focus_kind();
        let m = self.acted_meas().cloned();
        if m.is_none() {
            let make = match p {
                PaneKind::Transfer => format!(
                    "no transfer measurement: {}",
                    self.keys.reach(CommandId::NewTransfer)
                ),
                PaneKind::Spectrum => {
                    format!("no spectrum or RTA: {} makes one", self.new_meas_reach())
                }
                PaneKind::Spl => format!("no SPL meter: {}", self.keys.reach(CommandId::NewSpl)),
                PaneKind::Distortion => {
                    format!("no sweep: {}", self.keys.reach(CommandId::SweepNew))
                }
                PaneKind::Programme | PaneKind::Walk | PaneKind::Dynamics => format!(
                    "the {} pane shows no measurement to start, stop or reset",
                    p.title()
                ),
            };
            self.warn(make);
        }
        // A sweep is no job to start: it plays when the armed stimulus fires, from its pane.
        if let Some(s) = m.as_ref().filter(|m| !m.config.kind.is_job()) {
            let name = &s.config.name;
            self.warn(if p == PaneKind::Distortion {
                format!(
                    "{name} is a sweep: {} arms it, {} runs it",
                    self.keys.reach(CommandId::StimulusArm),
                    self.keys.reach(CommandId::StimulusFire)
                )
            } else {
                format!(
                    "{name} is a sweep: run it on the {} pane",
                    PaneKind::Distortion.title()
                )
            });
            return None;
        }
        m
    }

    /// Stored trace `id` as mirrored, or why not.
    pub fn trace_meta(&self, id: TraceId) -> Result<TraceMeta, String> {
        self.daemon()
            .and_then(|s| s.traces.iter().find(|t| t.id == id))
            .cloned()
            .ok_or_else(|| "that trace is gone (deleted meanwhile)".to_string())
    }

    /// The stored trace selected in the list, if it still exists.
    pub fn selected_trace_meta(&self) -> Option<&TraceMeta> {
        let id = self.rig.selected_trace?;
        self.daemon()?.traces.iter().find(|t| t.id == id)
    }

    /// What K / Shift+K change now: the selected stored trace when the focused pane draws
    /// it, else the focused pane's measurement. `None` on a pane that shows nothing to
    /// smooth.
    pub fn smooth_target(&self) -> Option<SmoothTarget> {
        if let Some(t) = self.focused_trace().or_else(|| self.pane_run()) {
            return Some(SmoothTarget::Trace(t.clone()));
        }
        let f = self.layout.focus;
        matches!(self.layout.kind(f), PaneKind::Transfer | PaneKind::Spectrum)
            .then(|| self.pane_meas(f))
            .flatten()
            .map(|m| SmoothTarget::Meas(m.clone()))
    }

    /// The display offset of measurement `id`'s live curves, dB: the daemon keeps it with
    /// the measurement, so it follows the curve into every pane it is drawn in.
    pub fn meas_offset(&self, id: MeasId) -> f64 {
        self.meas(id).map_or(0.0, |m| m.offset.0)
    }

    /// Stored trace metadata as mirrored (edits, slots and visibility are the daemon's).
    pub fn stored_traces(&self) -> Vec<&TraceMeta> {
        let mut v: Vec<&TraceMeta> = self
            .daemon()
            .map(|s| s.traces.iter().collect())
            .unwrap_or_default();
        v.sort_by_key(|t| (t.edit.order, t.id));
        v
    }

    /// Every stored trace in the tree's order (group by group; in a group slotted by slot,
    /// then the rest oldest first): the order V / Shift+V step through and legends follow.
    pub fn trace_list(&self) -> Vec<&TraceMeta> {
        let ms = self.measurements();
        ac2_scene::meas_list::trace_order(&ms, &self.stored_traces())
    }

    /// The colour every curve is drawn in (live, stored, math), in every pane, legend and
    /// tree dot: each measurement's colour family.
    pub fn curve_colours(
        &self,
        theme: &ac2_scene::theme::Theme,
    ) -> ac2_scene::families::CurveColours {
        ac2_scene::families::curve_colours(
            &self.families(theme),
            &self.measurements(),
            &self.stored_traces(),
        )
    }

    /// `theme`'s colour families: those kept, while they are still its.
    pub(crate) fn families(
        &self,
        theme: &ac2_scene::theme::Theme,
    ) -> Arc<ac2_scene::families::Families> {
        let mut kept = self
            .families
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match kept.as_ref().filter(|f| f.is_for(theme)) {
            Some(f) => f.clone(),
            None => {
                let f = Arc::new(ac2_scene::families::Families::of(theme));
                *kept = Some(f.clone());
                f
            }
        }
    }

    /// Stored traces as the tree and the trace list get them.
    pub(super) fn trace_items(
        &self,
        colours: &ac2_scene::families::CurveColours,
    ) -> Vec<ac2_scene::trace_list::TraceItem<'_>> {
        self.stored_traces()
            .into_iter()
            .map(|meta| ac2_scene::trace_list::TraceItem {
                meta,
                has_data: self.rig.traces.contains_key(&meta.id)
                    || self.rig.dynamics.tables.contains_key(&meta.id),
                color: colours.trace(meta.id),
                eq: match meta.source {
                    ac2_proto::model::TraceSource::Eq { meas, set, .. } => self
                        .meas(meas)
                        .and_then(|m| m.eq.iter().find(|s| s.id == set)),
                    _ => None,
                },
            })
            .collect()
    }

    /// The measurement tree beside the panes.
    pub fn tree_rows(&self) -> Vec<ac2_scene::meas_list::TreeRow> {
        let folded = self
            .measurements()
            .iter()
            .map(|m| TraceOwner::Meas { meas: m.id })
            .chain([TraceOwner::Imported])
            .filter(|g| !self.rig.unfolded.contains(g))
            .collect();
        self.tree_rows_folded(&folded)
    }

    /// Every measurement and math trace in the tree's order, folded groups included:
    /// folding hides a group's rows, not the measurements in it. The imported group's
    /// header is no measurement and is left out.
    pub fn tree_meas_order(&self) -> Vec<MeasId> {
        use ac2_scene::meas_list::TreeKey;
        self.tree_rows_folded(&std::collections::BTreeSet::new())
            .into_iter()
            .filter_map(|r| match r.key {
                TreeKey::Meas(id) | TreeKey::Math(id) => Some(id),
                _ => None,
            })
            .collect()
    }

    pub(super) fn tree_rows_folded(
        &self,
        collapsed: &std::collections::BTreeSet<ac2_proto::model::TraceOwner>,
    ) -> Vec<ac2_scene::meas_list::TreeRow> {
        #[cfg(test)]
        self.others
            .tree_builds
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let colours = self.curve_colours(&ac2_scene::theme::Theme::by_name(self.theme));
        ac2_scene::meas_list::tree_rows(&ac2_scene::meas_list::TreeInput {
            meas: self.meas_items(&colours),
            traces: self.trace_items(&colours),
            collapsed,
            selected: self.rig.selected,
            selected_trace: self.rig.selected_trace,
            keys_on_trace: self.keys_on_trace(),
            live_selected: self.live_row_selected(),
            sweep: self.daemon().and_then(|s| s.sweep.as_ref()),
            compared: self.compared_rows(),
            rig: self.daemon().map(|s| &s.rig),
        })
    }

    /// Every measurement with this app's display of it.
    pub(super) fn meas_items(
        &self,
        colours: &ac2_scene::families::CurveColours,
    ) -> Vec<ac2_scene::meas_list::MeasItem<'_>> {
        self.measurements()
            .into_iter()
            .map(|m| {
                let expression = match &m.config.kind {
                    MeasKind::Math { config } => {
                        Some(ac2_scene::math::expression(&config.expr, |o| {
                            self.operand_name(o)
                        }))
                    }
                    _ => None,
                };
                ac2_scene::meas_list::MeasItem {
                    meas: m,
                    delay: self.delay(m.id),
                    expression,
                    offset_db: m.offset.0,
                    inverted: m.polarity == ac2_proto::model::Polarity::Inverted,
                    hidden: self.meas_hidden(m),
                    color: colours.meas(m.id),
                    cue: self
                        .cross_rig(m.id)
                        .and_then(|(x, ..)| ac2_scene::cross_rig::list_cue(x)),
                    generator: self.meas_gen(m.id),
                    settle: self.tf_settle(m),
                    freshness: crate::scenes::meas_freshness(self, m),
                    math: crate::scenes::meas_math(self, m),
                }
            })
            .collect()
    }

    /// The group (measurement or imported) that owns what is selected: the selected trace's
    /// owner, a math trace's owner, else the selected measurement.
    pub fn selected_group(&self) -> Option<ac2_proto::model::TraceOwner> {
        use ac2_proto::model::TraceOwner;
        if let Some(t) = self.selected_trace_meta().filter(|_| self.keys_on_trace()) {
            let ms = self.measurements();
            return Some(ac2_scene::meas_list::group_of(t, &ms));
        }
        let m = self.selected_meas()?;
        Some(match &m.config.kind {
            MeasKind::Math { config } => config.owner,
            _ => TraceOwner::Meas { meas: m.id },
        })
    }

    /// The sidebar's rows of stored traces.
    pub fn trace_rows(&self) -> Vec<ac2_scene::trace_list::TraceRow> {
        let colours = self.curve_colours(&ac2_scene::theme::Theme::by_name(self.theme));
        ac2_scene::trace_list::trace_rows(&self.trace_items(&colours), self.rig.selected_trace)
    }

    /// The measurement list's rows, in list order: the selected one marked, as the one the
    /// keys act on unless a stored trace was selected after it.
    pub fn meas_rows(&self) -> Vec<ac2_scene::meas_list::MeasRow> {
        let active = !self.keys_on_trace();
        let colours = self.curve_colours(&ac2_scene::theme::Theme::by_name(self.theme));
        self.meas_items(&colours)
            .iter()
            .map(|item| ac2_scene::meas_list::meas_row(item, self.rig.selected, active))
            .collect()
    }

    /// Shown stored traces of transfer pane `pane`'s group, slotted first (by slot), then
    /// by order.
    pub(super) fn shown_transfer_traces(&self, pane: PaneId) -> Vec<&TraceMeta> {
        let shown = self.pane_meas(pane);
        let mut v: Vec<&TraceMeta> = self
            .stored_traces()
            .into_iter()
            .filter(|t| self.on_pane(PaneKind::Transfer, t, shown))
            .collect();
        v.sort_by_key(|t| (t.edit.slot.unwrap_or(u8::MAX), t.edit.order, t.id));
        v
    }

    /// This connection's identity. The mirror's is authoritative: it belongs to the daemon
    /// incarnation the shown state comes from, and a restarted daemon binds a new one (the
    /// id from the connect would make another client's lease look like ours, or ours like
    /// another's).
    pub fn my_client_id(&self) -> Option<&ClientId> {
        self.rig.client_id()
    }

    /// The daemon's open audio I/O.
    pub fn open_stream(&self) -> Option<&ac2_proto::model::OpenStream> {
        self.daemon().and_then(|s| s.stream.open.as_ref())
    }

    /// No audio I/O and nothing kept (no measurements, no stored curves): a fresh start,
    /// where the Sessions dialog begins one. With anything kept, a session lives on (an
    /// autosave restored, a file loaded) and only its audio is missing.
    pub fn nothing_kept(&self) -> bool {
        self.open_stream().is_none()
            && self.measurements().is_empty()
            && self.stored_traces().is_empty()
    }

    /// The top bar with no audio I/O: with nothing kept, the Sessions dialog starts
    /// one; with measurements kept, the audio is what is missing.
    pub fn no_audio_line(&self, keymap: &Keymap) -> String {
        if self.measurements().is_empty() {
            format!(
                "{} · {}, then New session",
                ac2_scene::rig_tree::NO_STREAM,
                keymap.reach(CommandId::Sessions)
            )
        } else {
            format!(
                "{} · {} opens it",
                ac2_scene::rig_tree::NO_AUDIO,
                keymap.reach(CommandId::OpenStream)
            )
        }
    }

    /// What pane `pane` says when there is nothing to draw yet. A transfer pane: no audio
    /// session, or a session without measurements. Any graph pane: with no stored curve of
    /// its group drawn, that shown traces of a kind it draws wait under Imported. `None` once
    /// there is something (or no daemon). Over drawn curves it moves to the pane's title
    /// strip, out of their way.
    pub fn empty_hint(&self, pane: PaneId, keymap: &Keymap) -> Option<EmptyHint> {
        if !self.connected() {
            return None;
        }
        let st = self.daemon()?;
        let kind = self.layout.kind(pane);
        let text =
            if kind == PaneKind::Transfer && st.stream.open.is_none() && st.measurements.is_empty()
            {
                // Nothing to keep: a new session is the way in.
                ac2_scene::sessions::no_session_hint(&keymap.reach(CommandId::Sessions))
            } else if kind == PaneKind::Transfer && st.stream.open.is_none() {
                format!("No audio I/O — {}", open_stream_hint(keymap))
            } else if kind == PaneKind::Transfer && st.measurements.is_empty() {
                let reach = [CommandId::NewMeasurement, CommandId::Palette]
                    .into_iter()
                    .find_map(|c| keymap.label(c, Scope::Global))
                    .unwrap_or_else(|| "Command palette".to_owned());
                ac2_scene::new_meas::no_measurements(&reach)
            } else if let Some(name) = self.rig.pending.deleted.get(&pane).filter(|_| {
                self.layout
                    .view(pane)
                    .is_some_and(|v| self.ours(v) && !v.has_content())
            }) {
                // Its name still waits, so one made again takes the pane back; until then the
                // pane says why it emptied.
                ac2_scene::pane_edit::deleted_here(name)
            } else if self.pane_unpicked(pane) {
                // An unpicked pane follows no selection: a row dropped on it is what it shows.
                ac2_scene::pane_edit::NOTHING_PICKED.to_owned()
            } else if let Some(what) = self.pane_waits(pane) {
                ac2_scene::pane_edit::waiting_for(&what, &self.rig_name(self.rig.id))
            } else if !self.pane_shows_stored(pane)
                && let n @ 1.. = self.imported_traces(kind)
            {
                // An imported file draws nowhere until it has a measurement: say where it went.
                let key = keymap
                    .chords(CommandId::MoveTrace, Scope::Global)
                    .first()
                    .map(|c| c.label());
                let text = ac2_scene::meas_list::imported_hint(n, key.as_deref());
                let place = if self.pane_shows_live(pane) {
                    HintPlace::Title
                } else {
                    HintPlace::Centre
                };
                return Some(EmptyHint { text, place });
            } else if self.hint_says_missing(pane)
                && !self.pane_shows_live(pane)
                && !self.pane_shows_stored(pane)
                && let Some(m) = self.pane_meas(pane)
            {
                // Its own measurement has nothing to draw: say why, never draw another's.
                use ac2_scene::missing::{Missing, missing_text};
                let (why, command, scope) = if self.meas_hidden(m) {
                    (Missing::Hidden, CommandId::ToggleSelected, Scope::Global)
                } else if !m.running {
                    (Missing::Stopped, CommandId::StartStop, kind.scope())
                } else if kind == PaneKind::Transfer && st.stream.stopped.is_some() {
                    // The AUDIO STOPPED banner says why none come.
                    return None;
                } else {
                    let what = Missing::NotYet {
                        what: "frames",
                        after: None,
                    };
                    (what, CommandId::StartStop, kind.scope())
                };
                let key = keymap
                    .first_chord(command, scope)
                    .map_or_else(|| "the palette".to_owned(), |c| c.label());
                missing_text(&m.config.name, why, &key)
            } else {
                return None;
            };
        let place = if self.pane_shows_stored(pane) {
            HintPlace::Title
        } else {
            HintPlace::Centre
        };
        Some(EmptyHint { text, place })
    }

    /// Whether pane `pane`'s hint is what says why its own measurement draws nothing: a
    /// spectrum or RTA curve's, and a transfer's magnitude, phase and coherence. The
    /// spectrograph says it under its history, the IR and alignment views in their plot; a
    /// sweep on a transfer pane has no live curve to miss.
    fn hint_says_missing(&self, pane: PaneId) -> bool {
        let modes = self.pane_modes(pane);
        match self.layout.kind(pane) {
            PaneKind::Spectrum => !modes.spectrum.spectrograph(),
            PaneKind::Transfer => {
                matches!(
                    modes.transfer,
                    TransferView::Magnitude | TransferView::Phase | TransferView::Coherence
                ) && self
                    .pane_meas(pane)
                    .is_some_and(|m| Self::live_drawn_in(m, PaneKind::Transfer))
            }
            _ => false,
        }
    }

    /// Why spectrum pane `pane` has no history for its spectrograph to draw, in the words
    /// every empty pane uses ([`ac2_scene::missing`]): no spectrum or RTA measurement and
    /// how to make one, or its own hidden or stopped before its first frame, with the key
    /// that brings it. `None`: it has one to draw (running, it says itself that no frame
    /// came yet).
    pub(crate) fn spectrograph_missing(&self, pane: PaneId) -> Option<String> {
        use ac2_scene::missing::{Missing, missing_text, none_text};
        let Some(m) = self
            .pane_meas(pane)
            .filter(|m| crate::state::spectrum_stream(m).is_some())
        else {
            return Some(none_text(
                "spectrum or RTA measurement",
                &self.new_meas_reach(),
            ));
        };
        let (why, command, scope) = if self.meas_hidden(m) {
            (Missing::Hidden, CommandId::ToggleSelected, Scope::Global)
        } else if !m.running
            && self
                .rig
                .folded
                .spectrographs
                .get(&m.id)
                .is_none_or(|h| h.is_empty())
        {
            (Missing::Stopped, CommandId::StartStop, Scope::Spectrum)
        } else {
            return None;
        };
        let key = self
            .keys
            .first_chord(command, scope)
            .map_or_else(|| "the palette".to_owned(), |c| c.label());
        Some(missing_text(&m.config.name, why, &key))
    }

    /// What pane `pane` of the rig in `rig` was given that the mirror does not list yet: the
    /// name it was kept by, else its lead's id. `None` when its lead is listed or it has none.
    pub fn pane_waits(&self, pane: PaneId) -> Option<String> {
        let v = self.layout.view(pane).filter(|v| self.ours(v))?;
        if let Some(n) = self.rig.pending.pane_meas.get(&pane) {
            return Some(n.clone());
        }
        let id = v.meas?;
        self.meas(id).is_none().then(|| format!("measurement {id}"))
    }

    /// A measurement pane (a graph or an SPL meter) of the rig in `rig` with nothing picked
    /// and no pick waiting for the mirror: it shows nothing until a row is dropped on it.
    pub fn pane_unpicked(&self, pane: PaneId) -> bool {
        self.layout.view(pane).is_some_and(|v| {
            self.ours(v)
                && matches!(
                    v.kind,
                    PaneKind::Transfer | PaneKind::Spectrum | PaneKind::Distortion | PaneKind::Spl
                )
                && !v.has_content()
        }) && !self.rig.pending.pane_meas.contains_key(&pane)
    }

    /// Whether pane `pane` draws any stored curve whose data has arrived: a shown capture,
    /// target or sweep of its group, or a compared one; on the sweep pane, a run.
    pub fn pane_shows_stored(&self, pane: PaneId) -> bool {
        let kind = self.layout.kind(pane);
        if kind == PaneKind::Distortion {
            return self.pane_sweep(pane).is_some();
        }
        let shown = self.pane_meas(pane);
        self.rig.traces.values().any(|(t, _)| {
            self.on_pane(kind, &t.meta, shown) || self.trace_compared_on(kind, &t.meta, pane)
        })
    }

    /// The measurement whose group a pane showing `shown` draws: `shown`, or the owner of
    /// the math trace it is. `None` with nothing shown (or a math trace under Imported).
    pub fn group_of_shown(&self, shown: Option<&Measurement>) -> Option<MeasId> {
        let m = shown?;
        ac2_scene::meas_list::meas_group(m, &self.measurements()).meas()
    }

    /// Whether a pane of kind `kind` showing `shown` draws stored trace `t` as its own: a
    /// shown curve of a kind the pane draws, of the pane's group. Every other group's waits
    /// until its measurement is the pane's (or is compared); Imported's until moved under a
    /// measurement, since a file without one belongs to no pane. The sweep pane draws one
    /// run of its group instead ([`Self::pane_sweep`]).
    pub fn on_pane(&self, kind: PaneKind, t: &TraceMeta, shown: Option<&Measurement>) -> bool {
        kind != PaneKind::Distortion
            && kind_shown(t, kind)
            && ac2_scene::meas_list::group_of(t, &self.measurements())
                .meas()
                .is_some_and(|g| Some(g) == self.group_of_shown(shown))
    }

    /// Whether measurement `m` publishes a live curve a pane of kind `kind` draws.
    pub fn live_drawn_in(m: &Measurement, kind: PaneKind) -> bool {
        match kind {
            PaneKind::Transfer => m.config.kind.publishes_tf(),
            PaneKind::Spectrum => spectrum_stream(m).is_some(),
            PaneKind::Spl
            | PaneKind::Distortion
            | PaneKind::Programme
            | PaneKind::Walk
            | PaneKind::Dynamics => false,
        }
    }

    /// Whether a pane of kind `kind` showing `shown` draws measurement `m`'s live curve as
    /// its own: it publishes one the pane draws, is not hidden, and is the pane's
    /// measurement or a math trace of the pane's group. Stopped, it keeps its last curve,
    /// tagged `stopped`: hiding it is the operator's call (A).
    pub fn live_on_pane(
        &self,
        kind: PaneKind,
        m: &Measurement,
        shown: Option<&Measurement>,
    ) -> bool {
        if !Self::live_drawn_in(m, kind) || self.meas_hidden(m) {
            return false;
        }
        if shown.map(|p| p.id) == Some(m.id) {
            return true;
        }
        ac2_scene::meas_list::meas_group(m, &self.measurements())
            .meas()
            .is_some_and(|g| Some(g) == self.group_of_shown(shown))
    }

    /// Whether pane `pane` (of kind `kind`) draws `m`'s live curve behind its lead: an
    /// entry brings it (the curve, or its group), it is not hidden, it is a curve the pane
    /// draws, and the lead's group does not draw it already (drawn there once, unmarked).
    pub fn live_compared_on(&self, kind: PaneKind, m: &Measurement, pane: PaneId) -> bool {
        let c = EntryRef::Live { meas: m.id };
        Self::live_drawn_in(m, kind)
            && !self.meas_hidden(m)
            && self
                .compared_into(pane)
                .iter()
                .any(|e| self.entry_brings(*e, c))
            && !self.live_on_pane(kind, m, self.pane_meas(pane))
    }

    /// Whether pane `pane` (of kind `kind`) draws stored trace `t` behind its lead: an
    /// entry brings it, it is shown, of a kind the pane draws, filed under a measurement,
    /// and not of the lead's group. An imported one is not drawn: it is no measurement's
    /// yet. The sweep pane's runs behind its own are [`Self::compared_sweeps`].
    pub fn trace_compared_on(&self, kind: PaneKind, t: &TraceMeta, pane: PaneId) -> bool {
        let c = EntryRef::Trace { trace: t.id };
        kind != PaneKind::Distortion
            && kind_shown(t, kind)
            && ac2_scene::meas_list::group_of(t, &self.measurements()) != TraceOwner::Imported
            && self
                .compared_into(pane)
                .iter()
                .any(|e| self.entry_brings(*e, c))
            && !self.on_pane(kind, t, self.pane_meas(pane))
    }

    /// The tree rows the focused pane draws behind its lead, for their mark: a ticked
    /// measurement's row, a live curve's, a trace's.
    pub(super) fn compared_rows(&self) -> Vec<ac2_scene::meas_list::TreeKey> {
        use ac2_scene::meas_list::TreeKey;
        self.compared_into(self.layout.focus)
            .iter()
            .filter_map(|c| match *c {
                EntryRef::Group { meas } => Some(TreeKey::Meas(meas)),
                EntryRef::Live { meas } => self.meas(meas).map(|m| match m.config.kind {
                    MeasKind::Math { .. } => TreeKey::Math(meas),
                    _ => TreeKey::Live(meas),
                }),
                EntryRef::Trace { trace } => Some(TreeKey::Trace(trace)),
            })
            .collect()
    }

    /// Stored traces under Imported of a kind a pane of kind `kind` draws (shown ones; any
    /// sweep run for the sweep pane, which picks runs whether shown or not): no pane draws
    /// them until they are moved under a measurement.
    fn imported_traces(&self, kind: PaneKind) -> usize {
        let ms = self.measurements();
        self.stored_traces()
            .into_iter()
            .filter(|t| {
                (if kind == PaneKind::Distortion {
                    drawn_in(t, kind)
                } else {
                    kind_shown(t, kind)
                }) && ac2_scene::meas_list::group_of(t, &ms) == TraceOwner::Imported
            })
            .count()
    }

    /// Whether pane `pane` draws a live curve now (one with a frame).
    fn pane_shows_live(&self, pane: PaneId) -> bool {
        let Some(d) = self.rig.data.as_ref() else {
            return false;
        };
        let kind = self.layout.kind(pane);
        let shown = self.pane_meas(pane);
        self.measurements().into_iter().any(|m| {
            let Some(stream) = m.config.kind.stream() else {
                return false;
            };
            (self.live_on_pane(kind, m, shown) || self.live_compared_on(kind, m, pane))
                && d.latest.get(&Topic::Data { meas: m.id, stream }).is_some()
        })
    }

    pub fn connected(&self) -> bool {
        matches!(self.rig.conn, ConnState::Connected { .. })
    }

    /// The focused pane's scope: where a key is looked up.
    pub fn scope(&self) -> Scope {
        self.pane_scope(self.layout.focus)
    }

    /// Pane `id`'s scope: a Sweep / distortion pane showing a level-steps measurement has
    /// its own keys (a level axis, curves or table), the view's otherwise.
    pub fn pane_scope(&self, id: PaneId) -> Scope {
        if self.pane_steps_meas(id).is_some() {
            return Scope::LevelSteps;
        }
        self.layout
            .view(id)
            .map_or(self.layout.kind(id).scope(), |v| v.scope(self.three_d()))
    }

    /// The scope laid over the pane's: a picked Inputs row takes its meters' keys and
    /// leaves every other key to the pane, which stays on screen and in use.
    pub fn overlay_scope(&self) -> Option<Scope> {
        self.rig.input_pick.map(|_| Scope::Inputs)
    }

    /// The command `chord` runs now.
    pub fn key_command(&self, keymap: &Keymap, chord: Chord) -> Option<CommandId> {
        keymap.lookup_over(self.overlay_scope(), self.scope(), chord)
    }

    /// This machine's GPU draws the 3D spectrograph; without it a layout's 3D view is the
    /// flat spectrograph and G skips it.
    pub fn three_d(&self) -> bool {
        self.auto_tier.is_some()
    }

    /// Navigation still moving: the UI keeps repainting until it settles.
    pub fn animating(&self) -> bool {
        !self.nav.settled() || self.pane_local.cam3d.is_some() || self.axes3d_wait() == Some(0.0)
    }

    /// Some Leq or band Leq bars still ease to their newest frame at `now`.
    pub fn bars_easing(&self, now: std::time::Instant) -> bool {
        self.prefs.bar_ease
            && self.rig.folded.bar_from.keys().any(|t| {
                self.rig
                    .data
                    .as_ref()
                    .and_then(|d| d.latest.get(t))
                    .is_some_and(|tf| {
                        ac2_scene::bar_ease::easing(
                            now.saturating_duration_since(tf.received).as_secs_f64(),
                        )
                    })
            })
    }

    /// Generator ceiling from the daemon.
    pub fn ceiling(&self) -> Option<Dbfs> {
        self.daemon().map(|s| s.generator.max_level)
    }

    /// Something may be emitting or armed: ours in flight, or the mirrored generator.
    /// A window drawn over the panes (behind a backdrop) is open: it owns the keyboard and
    /// the mouse. The delay candidates and a pane's measurement list stay out of the way.
    pub fn window_over_panes(&self) -> bool {
        !matches!(
            self.overlay,
            Overlay::None | Overlay::DelayPick(_) | Overlay::Bar(_)
        )
    }

    pub fn stimulus_live(&self) -> bool {
        self.rig.stimulus.phase != StimPhase::Idle
            || self
                .daemon()
                .is_some_and(|s| gen_mirror::active(&s.generator))
    }
}
