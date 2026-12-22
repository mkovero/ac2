//! Selection steps: the selected trace, tree rows, and what each pane shows.

use crate::state::*;
use ac2_proto::DelayNudgeArgs;

impl AppState {
    /// The trace selection alone, every pane keeping what it shows: a sweep selected is
    /// also what the sweep pane shows.
    pub(in crate::state) fn set_selected_trace(&mut self, id: Option<TraceId>) {
        self.rig.selected_trace = id;
        if let Some(id) = id
            && self.daemon().is_some_and(|s| {
                s.traces
                    .iter()
                    .any(|t| t.id == id && t.kind == TraceKind::Sweep)
            })
        {
            self.rig.sweep.shown = Some(id);
        }
    }

    pub(in crate::state) fn set_finder(&mut self, f: FinderChoice) {
        self.rig.finder = f;
        self.toast(format!("delay finder: {} · X finds", f.describe()));
    }

    pub(in crate::state) fn set_observation(&mut self, text: &str) -> Result<(), String> {
        let observation = if text.trim().is_empty() {
            None
        } else {
            let v = ac2_scene::unit_text::in_field::<ac2_scene::unit_text::Time>(text, "s")?
                .0
                .0;
            if !(v > 0.0 && v <= MAX_OBSERVATION_S) {
                return Err(format!(
                    "observation must be above 0 and at most {MAX_OBSERVATION_S} s"
                ));
            }
            Some(Seconds(v))
        };
        let f = FinderChoice {
            observation,
            ..self.rig.finder
        };
        if let Some(o) = observation
            && f.sub_like()
            && !SUB_OBSERVATIONS_S.contains(&o.0)
        {
            return Err("the sub band observes 2, 4 or 8 s".into());
        }
        self.set_finder(f);
        Ok(())
    }

    /// The prompt text of a calibration to delete: the selected measurement's input and its
    /// mic name.
    pub(in crate::state) fn cal_delete_text(&self) -> String {
        self.selected_meas()
            .and_then(|m| meas_input(&m.config.kind))
            .map(|input| {
                let mic = self.input_setup(input).mic().unwrap_or_default().to_owned();
                format!("{}={mic}", u32::from(input) + 1)
            })
            .unwrap_or_default()
    }

    pub(in crate::state) fn cal_delete(
        &mut self,
        text: &str,
        out: &mut Vec<Request>,
    ) -> Result<(), String> {
        let (channel, mic) = match parse_mics(text)?.as_slice() {
            [(c, Some(m))] => (*c, m.clone()),
            [(c, None)] => {
                return Err(format!("type the mic name after {}=", u32::from(*c) + 1));
            }
            _ => return Err("one input=mic".into()),
        };
        let Some(device) = self
            .daemon()
            .and_then(|s| s.stream.open.as_ref())
            .map(|o| o.input_device.clone())
        else {
            return Err(
                "no audio I/O open: calibrations of other devices are deleted with `ac2 cal rm --device`"
                    .into(),
            );
        };
        out.push(Request::Call {
            what: format!(
                "sensitivity calibration of {mic} on input {} deleted",
                u32::from(channel) + 1
            ),
            cmd: Command::CalDelete {
                key: ac2_proto::model::CalRef::Spl(CalKey {
                    device,
                    channel,
                    mic,
                }),
            },
        });
        Ok(())
    }

    /// The stimulus outputs follow the open stream's output device: the ones last used on
    /// it, output 1 on a device never used (decision K4). Outputs never change under a held
    /// stimulus; a device change re-opens the stream, which disarms it anyway.
    pub(in crate::state) fn follow_output_device(&mut self) {
        let dev = self
            .daemon()
            .and_then(|s| s.stream.open.as_ref())
            .map(|o| o.output_device.0.clone());
        let Some(dev) = dev else {
            return;
        };
        if self.rig.stim_device.as_ref() == Some(&dev) || self.rig.stimulus.phase != StimPhase::Idle
        {
            return;
        }
        let outputs = self
            .prefs
            .outputs_for(self.rig.id, &dev)
            .map_or_else(|| vec![0], <[u16]>::to_vec);
        self.set_generator_outputs(outputs);
        self.rig.stim_device = Some(dev);
    }

    pub(in crate::state) fn need_meas(
        &mut self,
        want: &[fn(&MeasKind) -> bool],
        what: &str,
    ) -> Option<Measurement> {
        match self.selected_meas() {
            Some(m) if want.iter().any(|f| f(&m.config.kind)) => Some(m.clone()),
            _ => {
                let to_it = self.to_it();
                let new = self.new_meas_reach();
                self.warn(format!(
                    "select a {what} measurement first ({to_it}; {new} makes one)"
                ));
                None
            }
        }
    }

    /// The daemon's input setup row of `channel` (default: no mic name, no curve chosen).
    /// The daemon's pairs (`stream.inputs` carries the whole list, so a row change
    /// resends them).
    pub(in crate::state) fn pairs(&self) -> Vec<ac2_proto::model::Pair> {
        self.daemon().map(|s| s.pairs.clone()).unwrap_or_default()
    }

    /// `stream.inputs` upserting `inputs`, the pairs as they are.
    pub(in crate::state) fn inputs_cmd(&self, inputs: Vec<InputSetup>) -> Command {
        Command::StreamInputs {
            inputs,
            pairs: self.pairs(),
        }
    }

    /// The setup row of `channel` to edit and send back (`stream.inputs`). A remote input's
    /// is its own rig's (an undeclared one reads the default kind here, so show it through
    /// [`ac2_proto::cal::stream_input`], which claims no kind for it).
    pub(in crate::state) fn input_setup(&self, channel: u16) -> InputSetup {
        // A remote input's setup is its own rig's, never this rig's store.
        if let Some(s) = self.remote_setup(channel) {
            return s;
        }
        ac2_proto::cal::input_setup(
            self.daemon()
                .map(|s| s.inputs.as_slice())
                .unwrap_or_default(),
            channel,
        )
    }

    /// Moves the selected transfer measurement's one delay by `step` (`delay.nudge`): plain
    /// `,` / `.` by 0.1 ms, Ctrl / Alt by a sample or a tenth. The daemon keeps the averages
    /// where it can, so the curve moves at once.
    ///
    /// A step is something the operator sees: its live curve moves (a later delay leads the
    /// phase, e^{+jωΔ}), and no other curve moves. With no live curve on the pane (stopped,
    /// or hidden) the step would change nothing visible now and surprise later, so it is
    /// refused with the reason.
    pub(in crate::state) fn step_delay(&mut self, step: format::DelayStep, out: &mut Vec<Request>) {
        let Some(m) = self.need_tf() else {
            return;
        };
        if !m.running {
            self.toast(format!(
                "{} is stopped \u{2014} its delay applies to the live curve; S starts it",
                m.config.name
            ));
            return;
        }
        if self.meas_hidden(&m) {
            self.toast(format!(
                "{} is hidden \u{2014} its delay applies to the live curve; show it first",
                m.config.name
            ));
            return;
        }
        let Some(rate) = self.open_stream().map(|s| f64::from(s.sample_rate_hz)) else {
            self.warn(format!(
                "{}: no audio I/O (a delay is applied in samples of its rate)",
                m.config.name
            ));
            return;
        };
        let by = match step {
            format::DelayStep::Samples(n) => n / rate,
            format::DelayStep::Seconds(s) => s,
        };
        // The delay and its offset from the arrival after the step, as the row and the
        // legend will show them: the daemon moves both by the step.
        let (applied, offset) = self
            .delay(m.id)
            .map_or((by, by), |d| (d.applied.0 + by, d.nudged.0 + by));
        let what = format::delay_step_toast(&m.config.name, step, applied, offset);
        self.call(
            out,
            Command::DelayNudge(DelayNudgeArgs {
                meas: m.id,
                by: Seconds(by),
            }),
            what,
        );
    }

    /// The transfer measurement a delay or polarity key acts on: the one the focused
    /// transfer pane shows (in its IR view too). A pane that shows none says so: no key
    /// reaches past its pane to a measurement selected in the list.
    pub(in crate::state) fn need_tf(&mut self) -> Option<Measurement> {
        let f = self.layout.focus;
        if self.layout.kind(f) != PaneKind::Transfer {
            self.warn(self.focus_transfer_first());
            return None;
        }
        let m = self
            .pane_meas(f)
            .filter(|m| matches!(m.config.kind, MeasKind::Transfer { .. }))
            .cloned();
        if m.is_none() {
            let new = self.keys.reach(CommandId::NewTransfer);
            self.warn(format!(
                "this pane shows no transfer-function measurement ({}; {new} makes one)",
                self.to_it()
            ));
        }
        m
    }

    /// The measurements a capture key stores: every live curve the focused pane draws (its
    /// own, a math trace of its group, one compared behind it), running or stopped, the
    /// pane's own first, each when it can be stored as a trace. A hidden one is not drawn,
    /// so not stored.
    pub(in crate::state) fn capture_sources(&mut self) -> Vec<Measurement> {
        let f = self.layout.focus;
        let kind = self.layout.kind(f);
        let ours = self.layout.view(f).is_some_and(|v| self.ours(v));
        let shown = self.pane_meas(f);
        let own = shown.map(|m| m.id);
        let mut v: Vec<Measurement> = self
            .measurements()
            .into_iter()
            .filter(|m| ours && (m.config.kind.publishes_tf() || m.config.kind.publishes_levels()))
            .filter(|m| self.live_on_pane(kind, m, shown) || self.live_compared_on(kind, m, f))
            .cloned()
            .collect();
        v.sort_by_key(|m| Some(m.id) != own);
        if v.is_empty() {
            let to_it = self.to_it();
            let new = self.new_meas_reach();
            self.warn(ac2_scene::capture::nothing_to_capture(&to_it, &new));
        }
        v
    }

    /// Whether sweep pane `pane` may show a sweep measured through a mic (a walk's positions
    /// are mic positions), so its room parameters may mean something. They are withheld
    /// only when every measurement input is declared line or digital: without a sweep, the
    /// daemon's state, an input or a declared kind, nothing is withheld.
    fn sweep_through_mic(&self, pane: PaneId) -> bool {
        if self.pane_walk_room(pane).is_some() {
            return true;
        }
        let (Some(s), Some(m)) = (self.daemon(), self.pane_meas(pane)) else {
            return true;
        };
        let MeasKind::Sweep { config } = &m.config.kind else {
            return true;
        };
        use ac2_proto::model::InputKind;
        config.measurement_inputs.is_empty()
            || config.measurement_inputs.iter().any(|c| {
                !matches!(
                    ac2_proto::cal::stream_input(s, *c).kind(),
                    Some(InputKind::Line | InputKind::Digital)
                )
            })
    }

    /// G / Shift+G: the focused pane's next or previous view, in its kind's chain.
    pub(in crate::state) fn step_view(&mut self, forward: bool) {
        let kind = self.layout.focus_kind();
        let before = self.spectrograph_shown();
        let bands = crate::scenes::has_band_meter(self);
        let three_d = self.three_d();
        let aligned = crate::scenes::pane_alignment(self, self.layout.focus).is_some();
        let has_pair = self
            .layout
            .view(self.layout.focus)
            .and_then(|v| v.meters)
            .is_some_and(|m| m.pair().is_some());
        if kind == PaneKind::Walk {
            self.warn("Spatial walk: the pane has one view");
            return;
        }
        if kind == PaneKind::Programme && !has_pair {
            self.warn("Programme: the goniometer needs a pair");
            return;
        }
        let room = self.sweep_through_mic(self.layout.focus);
        let m = self.modes_mut();
        match (kind, forward) {
            (PaneKind::Transfer, true) => m.transfer = m.transfer.next(aligned),
            (PaneKind::Transfer, false) => m.transfer = m.transfer.prev(aligned),
            (PaneKind::Spectrum, true) => m.spectrum = m.spectrum.next(three_d),
            (PaneKind::Spectrum, false) => m.spectrum = m.spectrum.prev(three_d),
            (PaneKind::Spl, true) => m.spl = m.spl.next(bands),
            (PaneKind::Spl, false) => m.spl = m.spl.prev(bands),
            (PaneKind::Distortion, true) => m.sweep = m.sweep.next(room),
            (PaneKind::Distortion, false) => m.sweep = m.sweep.prev(room),
            (PaneKind::Programme, true) => m.programme = m.programme.next(has_pair),
            (PaneKind::Programme, false) => m.programme = m.programme.prev(has_pair),
            (PaneKind::Walk, _) => {}
            (PaneKind::Dynamics, forward) => {
                let all = ac2_scene::dynamics::DynamicsView::ALL;
                let n = all.len();
                let i = all.iter().position(|v| *v == m.dynamics.view).unwrap_or(0);
                m.dynamics.view = all[if forward {
                    (i + 1) % n
                } else {
                    (i + n - 1) % n
                }];
            }
        }
        // The history starts with the view and goes with the last pane showing it: nothing
        // is kept for a hidden spectrograph; from the flat view to the 3D one it stays.
        if kind == PaneKind::Spectrum {
            self.frame_spectrum_view(self.layout.focus);
            if !self.spectrograph_shown() {
                self.rig.folded.spectrographs.clear();
                self.view.spectrum.spectrograph.cursor_at_s = None;
            } else if !before && let Some(d) = self.rig.data.clone() {
                self.rig.fold_spectrographs(&d, self.prefs.spec_ease);
            }
        }
    }

    /// A click on a legend row of pane `p`: selects exactly the curve it names — a stored
    /// trace, else the measurement (or math trace) whose live curve it is, as its row in
    /// the list does — so the keys of the selection (A hides it) act on it. The pane keeps
    /// what it shows: the curve is on it already, and a compared curve of another
    /// measurement selected must not swap the pane's curves under the pointer.
    pub(in crate::state) fn legend_pick(&mut self, p: PaneId, key: ac2_scene::trace::TraceKey) {
        use ac2_scene::trace::TraceKey;
        self.layout.set_focus(p);
        match key {
            TraceKey::Stored(id) => {
                if self.trace_meta(id).is_ok() {
                    self.set_selected_trace(Some(id));
                }
            }
            TraceKey::Live(id) => {
                if let Some(m) = self.meas(id) {
                    // A math trace's curve is its own row; a measurement's is its live row.
                    let live = ac2_scene::meas_list::has_live_curve(&m.config.kind);
                    self.rig.selected = Some(id);
                    self.rig.selected_trace = None;
                    self.rig.selected_live = live.then_some(id);
                }
            }
        }
        // Another rig's part of the list marks no selection.
        if self.others.visiting.is_none() {
            self.show_selected_row();
        }
    }

    /// A measurement's row in the tree chosen (click, Enter, Tab): selected, and on screen
    /// ([`Self::sync_meas_layout`]) — its own panes when it has them, else the panes it is
    /// shown on already when they are no other measurement's, else the ones a measurement
    /// of its kind starts on.
    pub(in crate::state) fn select_meas_row(&mut self, id: MeasId) {
        let Some(m) = self.meas(id) else {
            return;
        };
        // A math trace is a row under its owner wherever its id comes from.
        if matches!(m.config.kind, MeasKind::Math { .. }) {
            self.select_math_row(id);
            return;
        }
        self.rig.selected = Some(id);
        self.rig.choice.chosen = Some(id);
        self.rig.selected_trace = None;
        self.rig.selected_live = None;
        self.rig.due.own_panes_due = true;
        self.rig.due.row_curve = None;
    }

    /// A child row of `owner` chosen: the screen is `owner`'s, as its own row brings it,
    /// and one of its panes draws `curve`. One rule for every row under a measurement: the
    /// operator who picks a curve in the list wants to see it where it belongs, not on
    /// whatever panes are open.
    fn bring_row(&mut self, owner: MeasId, curve: EntryRef) {
        self.rig.choice.chosen = Some(owner);
        self.rig.due.own_panes_due = true;
        self.rig.due.row_curve = Some(crate::state::follow::RowCurve { owner, curve });
    }

    /// A measurement's live-curve row chosen (click, Tab): selected so the keys act on the
    /// live curve, as a click on its legend row makes it, and its measurement's panes on
    /// screen ([`Self::bring_row`]).
    pub(in crate::state) fn select_live_row(&mut self, id: MeasId) {
        if self.meas(id).is_none() {
            return;
        }
        self.rig.selected = Some(id);
        self.rig.selected_trace = None;
        self.rig.selected_live = Some(id);
        self.bring_row(id, EntryRef::Live { meas: id });
    }

    /// A math trace's row chosen (click, Tab): a child row of its owner, selected so the
    /// keys act on the math trace, its owner's panes on screen ([`Self::bring_row`]). One
    /// under Imported is no measurement's: it is selected and no pane changes.
    pub(in crate::state) fn select_math_row(&mut self, id: MeasId) {
        let Some(m) = self.meas(id) else {
            return;
        };
        let owner = ac2_scene::meas_list::meas_group(m, &self.measurements()).meas();
        self.rig.selected = Some(id);
        self.rig.selected_trace = None;
        self.rig.selected_live = None;
        if let Some(owner) = owner.filter(|o| *o != id) {
            self.bring_row(owner, EntryRef::Live { meas: id });
        }
    }

    /// Stored trace `id` selected by a key or a command (V, a run stepped, the next one
    /// after a delete): the trace keys act on it, the list shows its row, and no pane
    /// changes — only a row chosen in the list brings a screen.
    pub(in crate::state) fn select_trace(&mut self, id: TraceId) {
        if self
            .daemon()
            .is_some_and(|s| s.traces.iter().any(|t| t.id == id))
        {
            self.set_selected_trace(Some(id));
            self.show_selected_row();
        }
    }

    /// A stored trace's row chosen (click, Tab): the trace selected so the trace keys act
    /// on it (a selected sweep is the run its measurement's sweep pane draws), and the
    /// measurement it is filed under selected with its panes on screen
    /// ([`Self::bring_row`]): the selection and the screen stay one measurement's. One
    /// under Imported is no measurement's: it is selected and nothing else changes.
    pub(in crate::state) fn select_trace_row(&mut self, id: TraceId) {
        let ms = self.measurements();
        let Some(owner) = self
            .daemon()
            .and_then(|s| s.traces.iter().find(|t| t.id == id))
            .map(|t| ac2_scene::meas_list::group_of(t, &ms).meas())
        else {
            return;
        };
        if let Some(owner) = owner {
            self.rig.selected = Some(owner);
            self.rig.selected_live = None;
            self.bring_row(owner, EntryRef::Trace { trace: id });
        }
        self.set_selected_trace(Some(id));
    }

    /// Tab / Shift+Tab: the next / previous row of the measurement list as it is shown
    /// (a folded group's rows skipped, hidden curves included: they are selectable),
    /// wrapping. A measurement's header and its live curve are two stops, as they are two
    /// rows: the live curve is selected as a click on its row (or legend row) selects it.
    /// Every row is chosen as a click on it is, so a step onto another measurement's rows
    /// brings that measurement's panes and a step among one measurement's rows changes no
    /// pane.
    pub(in crate::state) fn cycle_tree_row(&mut self, d: i32, out: &mut Vec<Request>) {
        use ac2_scene::meas_list::TreeKey;
        #[derive(Clone, Copy, PartialEq)]
        enum Stop {
            Meas(MeasId),
            Math(MeasId),
            Live(MeasId),
            Trace(TraceId),
        }
        let stop = |k: TreeKey| match k {
            TreeKey::Meas(id) => Some(Stop::Meas(id)),
            TreeKey::Math(id) => Some(Stop::Math(id)),
            TreeKey::Live(id) => Some(Stop::Live(id)),
            TreeKey::Trace(id) => Some(Stop::Trace(id)),
            TreeKey::Imported | TreeKey::Rig | TreeKey::Session | TreeKey::RigName(_) => None,
        };
        let stops = |rows: Vec<ac2_scene::meas_list::TreeRow>| {
            let mut v: Vec<Stop> = Vec::new();
            for s in rows.into_iter().filter_map(|r| stop(r.key)) {
                if v.last() != Some(&s) {
                    v.push(s);
                }
            }
            v
        };
        // Every row, folded ones too, places a selection inside a folded group; the step
        // lands on the next row the list shows.
        let all = stops(self.tree_rows_folded(&std::collections::BTreeSet::new()));
        // A folded rig lists none of its rows: the step goes on to the next rig that does.
        let shown = if self.rig_folded(self.rig.id) {
            Vec::new()
        } else {
            stops(self.tree_rows())
        };
        if shown.is_empty() {
            if let Some((r, key)) = self.other_rig_stop(d)
                && self.step_onto_rig(r, key, out)
            {
                return;
            }
            self.warn(if all.is_empty() {
                "no measurements to step through"
            } else {
                "the rig's list is folded: its arrow unfolds it"
            });
            return;
        }
        let at = match self.rig.selected_trace {
            Some(t) => Some(Stop::Trace(t)),
            None if self.live_row_selected() => self.rig.selected.map(Stop::Live),
            None => self.rig.selected.map(Stop::Meas),
        }
        .and_then(|s| {
            all.iter().position(|x| {
                *x == s || matches!((s, *x), (Stop::Meas(a), Stop::Math(b)) if a == b)
            })
        });
        let n = all.len() as i32;
        let (next, wraps) = match at {
            Some(i) => (1..=n)
                .map(|k| {
                    (
                        i as i32 + d * k,
                        all[(i as i32 + d * k).rem_euclid(n) as usize],
                    )
                })
                .find(|(_, s)| shown.contains(s))
                .map_or((None, false), |(j, s)| (Some(s), !(0..n).contains(&j))),
            None if d > 0 => (shown.first().copied(), false),
            None => (shown.last().copied(), false),
        };
        // Tab walks the whole list, every rig's rows in list order: stepping past the shown
        // rig's last row lands on the next rig's first, through a rig switch. With a window
        // open the switch is refused, so the step stays on this rig's rows.
        if wraps
            && let Some((r, key)) = self.other_rig_stop(d)
            && self.step_onto_rig(r, key, out)
        {
            return;
        }
        match next {
            Some(Stop::Meas(id)) => self.select_meas_row(id),
            Some(Stop::Math(id)) => self.select_math_row(id),
            Some(Stop::Live(id)) => self.select_live_row(id),
            Some(Stop::Trace(id)) => self.select_trace_row(id),
            None => {}
        }
        self.tree_reveal = true;
    }

    /// Tab stepped past the rig shown onto row `key` of rig `r`: that rig is shown and the
    /// row selected; false when the switch did not happen.
    fn step_onto_rig(
        &mut self,
        r: RigId,
        key: ac2_scene::meas_list::TreeKey,
        out: &mut Vec<Request>,
    ) -> bool {
        use ac2_scene::meas_list::TreeKey;
        self.switch_rig(r, out);
        if self.rig.id != r {
            return false;
        }
        match key {
            TreeKey::Meas(id) => self.select_meas_row(id),
            TreeKey::Math(id) => self.select_math_row(id),
            TreeKey::Live(id) => self.select_live_row(id),
            TreeKey::Trace(id) => self.select_trace_row(id),
            TreeKey::Imported | TreeKey::Rig | TreeKey::Session | TreeKey::RigName(_) => {}
        }
        self.tree_reveal = true;
        true
    }

    /// The first row (`d` > 0) or last row of the next rig the list shows that has a row to
    /// step to (a folded rig lists none), from its list as last read; None when no other rig
    /// has one or a switch could not happen now.
    fn other_rig_stop(&self, d: i32) -> Option<(RigId, ac2_scene::meas_list::TreeKey)> {
        if self.others.rig_lists.is_empty()
            || self.others.visiting.is_some()
            || !matches!(self.overlay, Overlay::None | Overlay::RigMenu(_))
        {
            return None;
        }
        // The list's own order: the rig shown, then the rigs paired with it. A rig the list
        // does not show is never stepped onto.
        let order: Vec<RigId> = std::iter::once(self.rig.id)
            .chain(self.paired_rigs().into_iter().map(|(r, _)| r))
            .collect();
        let at = order.iter().position(|r| *r == self.rig.id)? as i32;
        let n = order.len() as i32;
        (1..n).find_map(|k| {
            let r = order[(at + d * k).rem_euclid(n) as usize];
            if self.rig_folded(r) {
                return None;
            }
            let rows = &self.others.rig_lists.iter().find(|l| l.rig == r)?.rows;
            let mut keys = rows.iter().map(|row| row.key).filter(|k| !k.is_heading());
            let key = if d > 0 { keys.next() } else { keys.next_back() }?;
            Some((r, key))
        })
    }

    /// Pane `p` shows `id` (a row dropped on it) and gets the focus; nothing
    /// else changes: no other pane, and not the selection, which stays on the row the
    /// operator chose. A pane that cannot draw it turns into the kind of pane it belongs in;
    /// one that can keeps its kind (a sweep picked on the transfer pane has its runs drawn
    /// there, as the pane's own measurement).
    pub(in crate::state) fn pane_show(&mut self, p: PaneId, id: MeasId) {
        let Some(m) = self.meas(id) else {
            return;
        };
        if self.layout.view(p).is_none() {
            return;
        }
        if !self.layout.kind(p).shows(&m.config.kind) {
            let kind = PaneKind::for_kind(&m.config.kind);
            self.set_pane_kind(p, kind);
        }
        self.layout.set_focus(p);
        // The rig in `rig`'s measurement: the pane is set on that rig, whichever it showed.
        let here = self.here();
        if let Some(v) = self.layout.view_mut(p) {
            v.meas = Some(id);
            v.with.clear();
            v.rig = here;
        }
        self.rig.pending.deleted.remove(&p);
    }

    /// Selects `id` as what pane `p` shows, and as the measurement panes with no pick of
    /// their own show: its row chosen, or this app's own choice (a remembered pane's).
    pub(in crate::state) fn select_on(&mut self, p: PaneId, id: MeasId) {
        // A pane closed since (a stale menu or click) has nothing to show it on.
        if self.layout.view(p).is_none() {
            return;
        }
        self.rig.selected = Some(id);
        self.rig.choice.chosen = Some(id);
        self.rig.selected_trace = None;
        self.rig.selected_live = None;
        if let Some(v) = self.layout.view_mut(p) {
            v.meas = Some(id);
        }
    }
}
