//! The New measurement chooser (Ctrl+M): every kind of measurement in one list, each
//! opening the same settings form its own command does; the Programme meter's form opens a
//! new Programme pane.

use super::*;
use ac2_scene::new_meas::{NewKind, new_choices};

impl AppState {
    /// Opens the chooser, the kind pane `p` shows highlighted. A kind that cannot be made
    /// now is listed with the reason its own command would give.
    pub(super) fn open_new_measurement(&mut self, p: PaneId, keymap: &Keymap) {
        let preselect = match self.layout.kind(p) {
            PaneKind::Transfer | PaneKind::Walk => NewKind::Transfer,
            PaneKind::Spectrum => match self.pane_meas(p).map(|m| &m.config.kind) {
                Some(MeasKind::Rta { .. }) => NewKind::Rta,
                _ => NewKind::Spectrum,
            },
            PaneKind::Spl => NewKind::Spl,
            PaneKind::Programme => NewKind::Programme,
            PaneKind::Distortion => NewKind::Sweep,
            PaneKind::Dynamics => NewKind::Dynamics,
        };
        // Each kind's own key, where bound: the direct route next time.
        let key = |k: NewKind| kind_command(k).and_then(|c| keymap.label(c, Scope::Global));
        let blocked = |k: NewKind| self.new_refusal(k, keymap);
        let q = new_choices(preselect, key, blocked);
        self.overlay = Overlay::Choose(Box::new(ChoicePrompt {
            purpose: ChoicePurpose::NewMeasurement,
            label: q.title.clone(),
            title: q.title,
            lines: q.lines,
            choices: q.choices,
            owners: Vec::new(),
            index: q.default,
            hint: q.hint,
        }));
    }

    /// After the stream dialog opened a stream, once the daemon's state shows it (the
    /// chooser says which kinds can be made from that state): a fresh stream's first step
    /// is choosing what to measure; one with measurements, or a window open, asks nothing.
    pub(super) fn choose_first(&mut self) {
        // A rig in the background asks when shown: a window acts on the rig shown.
        if !self.rig.due.choose_when_open
            || self.open_stream().is_none()
            || self.others.visiting.is_some()
        {
            return;
        }
        self.rig.due.choose_when_open = false;
        let none_yet = self.daemon().is_some_and(|s| s.measurements.is_empty());
        if none_yet && self.overlay == Overlay::None {
            let keymap = self.keys.clone();
            self.open_new_measurement(self.layout.focus, &keymap);
        }
    }

    /// The measurement list with nothing in it: how to make the first one.
    pub fn empty_list_text(&self) -> String {
        ac2_scene::new_meas::empty_list(&self.new_meas_reach())
    }

    /// How message text says to open the chooser: its key, else its palette entry.
    pub(super) fn new_meas_reach(&self) -> String {
        self.keys.reach(CommandId::NewMeasurement)
    }

    /// A row of the chooser taken: that kind's own command opens its form; the meter's form
    /// and the spatial average's prefilled math form have no command of their own.
    pub(super) fn new_measurement_pick(&mut self, i: usize, out: &mut Vec<Request>) {
        let Some(kind) = NewKind::ALL.get(i).copied() else {
            return;
        };
        match (kind, kind_command(kind)) {
            (_, Some(c)) => {
                let keymap = self.keys.clone();
                self.command(c, &keymap, out);
            }
            (NewKind::Dynamics, None) => {
                let keymap = self.keys.clone();
                self.open_dynamics_dialog(&keymap, out);
            }
            (NewKind::SpatialAverage, None) => match self.spatial_average_form() {
                Ok(f) => self.overlay = Overlay::Form(Box::new(f)),
                Err(why) => self.warn(why),
            },
            (_, None) => self.open_meter_form(out),
        }
    }

    /// Why kind `k` cannot be made now, in the words its own command warns with; `None`
    /// when its form would open.
    pub(super) fn new_refusal(&self, k: NewKind, keymap: &Keymap) -> Option<String> {
        match k {
            NewKind::Math => self.math_form().err(),
            NewKind::Alignment => self.alignment_form().err(),
            NewKind::SpatialAverage => self.spatial_average_form().err(),
            NewKind::Programme if self.open_stream().is_none() => Some(format!(
                "no audio I/O to meter: {}",
                open_stream_hint(keymap)
            )),
            NewKind::Programme => self.meter_form().err(),
            NewKind::Transfer | NewKind::Sweep | NewKind::Dynamics
                if self.open_stream().is_some() =>
            {
                self.two_input_refusal(k != NewKind::Transfer, keymap)
            }
            _ if self.open_stream().is_some() => None,
            NewKind::Sweep | NewKind::Dynamics => Some(format!(
                "no audio I/O to play on: {}",
                open_stream_hint(keymap)
            )),
            _ => Some(format!(
                "no audio I/O to measure: {}",
                open_stream_hint(keymap)
            )),
        }
    }

    /// Why a transfer (or, `sweep`, a sweep) cannot be made on the open stream: both
    /// divide a measured input by a reference input, so one input alone gives nothing to
    /// divide by, and a sweep is played, so it needs an output. A stream may open without
    /// either (a lone mic meters SPL and spectra), so this is where the need is said.
    pub(super) fn two_input_refusal(&self, sweep: bool, keymap: &Keymap) -> Option<String> {
        let o = self.open_stream()?;
        let what = if sweep { "a sweep" } else { "a transfer" };
        if o.config.input_channels.len() < 2 {
            return Some(format!(
                "{what} compares the measured input with a reference input, and the audio \
                 I/O captures one input: add the reference (R on its row) — {}",
                open_stream_hint(keymap)
            ));
        }
        if sweep && o.config.output_channels == 0 {
            return Some(format!(
                "a sweep is played on an output, and the audio I/O has none: add the \
                 stimulus output (S on its row) — {}",
                open_stream_hint(keymap)
            ));
        }
        None
    }

    /// The math trace form as Shift+M opens it, or why it cannot open.
    pub(super) fn math_form(&self) -> Result<Form, String> {
        // The math trace lives under the measurement selected now (a selected stored trace's
        // or math trace's owner): its live curve and stored traces are offered first.
        let owner = self
            .selected_group()
            .unwrap_or(ac2_proto::model::TraceOwner::Imported);
        // A starts as what the focused pane shows: its measurement, or the selected trace.
        let first = self
            .selected_trace_meta()
            .map(|t| Operand::Trace { trace: t.id })
            .or_else(|| {
                let p = match self.layout.focus_kind() {
                    PaneKind::Spectrum => PaneKind::Spectrum,
                    _ => PaneKind::Transfer,
                };
                // A sweep has no live curve to be an operand: its runs are traces.
                self.kind_meas(p)
                    .filter(|m| m.config.kind.is_job())
                    .map(|m| Operand::Meas { meas: m.id })
            });
        Form::math(self.math_candidates(Some(owner)), first, owner).ok_or_else(|| {
            format!(
                "a math trace needs two transfer functions, spectra or RTAs of one kind, \
                 live or stored: make a measurement or capture one ({}) first",
                self.capture_keys()
            )
        })
    }

    /// The math trace form with its operator on align (Alt+M), A a transfer curve, the
    /// band prefilled from the curves drawn now; or why it cannot open.
    pub(super) fn alignment_form(&self) -> Result<Form, String> {
        let owner = self
            .selected_group()
            .unwrap_or(ac2_proto::model::TraceOwner::Imported);
        let candidates = self.math_candidates(Some(owner));
        let transfer = |o: &Operand| {
            candidates
                .iter()
                .any(|c| c.operand == *o && c.domain == ac2_proto::model::MathDomain::Transfer)
        };
        let first = self
            .selected_trace_meta()
            .map(|t| Operand::Trace { trace: t.id })
            .or_else(|| {
                self.kind_meas(PaneKind::Transfer)
                    .filter(|m| m.config.kind.is_job())
                    .map(|m| Operand::Meas { meas: m.id })
            })
            .filter(transfer)
            .or_else(|| {
                candidates
                    .iter()
                    .find(|c| c.domain == ac2_proto::model::MathDomain::Transfer)
                    .map(|c| c.operand)
            });
        let mut f = first
            .and_then(|_| Form::math(candidates.clone(), first, owner))
            .filter(|_| candidates.iter().filter(|c| transfer(&c.operand)).count() >= 2)
            .ok_or_else(|| {
                format!(
                    "an alignment needs two transfer curves, live or stored: make a transfer \
                     measurement or capture one ({}) first",
                    self.capture_keys()
                )
            })?;
        f.set_levels(self.transfer_levels());
        f.choose_align();
        Ok(f)
    }

    /// The math trace form on the average of several, power method, over every transfer
    /// measurement of the session (running or stopped: the daemon leaves a stopped one out
    /// until it starts), named `Spatial average` (numbered past the names taken); or why it
    /// cannot open.
    pub(super) fn spatial_average_form(&self) -> Result<Form, String> {
        let owner = self
            .selected_group()
            .unwrap_or(ac2_proto::model::TraceOwner::Imported);
        let candidates = self.math_candidates(Some(owner));
        // In the rows' (candidate) order, as many as an average takes.
        let of: Vec<Operand> = candidates
            .iter()
            .filter(|c| {
                c.domain == ac2_proto::model::MathDomain::Transfer
                    && matches!(c.operand, Operand::Meas { .. })
            })
            .map(|c| c.operand)
            .take(ac2_proto::model::MathConfig::MAX_AVERAGE)
            .collect();
        let refused = || ac2_scene::new_meas::SPATIAL_AVERAGE_NEEDS.to_owned();
        if of.len() < 2 {
            return Err(refused());
        }
        let ms = self.measurements();
        let taken: Vec<&str> = ms.iter().map(|m| m.config.name.as_str()).collect();
        let name = ac2_scene::new_meas::spatial_average_name(&taken);
        let mut f = Form::math(candidates, of.first().copied(), owner).ok_or_else(refused)?;
        f.choose_spatial_average(&of, &name);
        Ok(f)
    }

    /// Every transfer curve's magnitude as drawn now, live and stored: what an alignment's
    /// band is prefilled from.
    pub(super) fn transfer_levels(&self) -> Vec<crate::math_dialog::Level> {
        use ac2_scene::grid::columns;
        let mut v = Vec::new();
        if let Some(d) = self.rig.data.as_ref() {
            for m in self.measurements() {
                let Some(tf) = d.latest.get(&Topic::Data {
                    meas: m.id,
                    stream: Stream::Tf,
                }) else {
                    continue;
                };
                let (ac2_proto::FrameData::Tf(f), Some(g)) = (
                    &tf.frame.data,
                    tf.frame.stamp.grid_id.and_then(|g| d.grids.get(&g)),
                ) else {
                    continue;
                };
                v.push(crate::math_dialog::Level {
                    operand: Operand::Meas { meas: m.id },
                    cols: columns(g),
                    db: f.mag.clone(),
                });
            }
        }
        for (t, g) in self.rig.traces.values() {
            v.push(crate::math_dialog::Level {
                operand: Operand::Trace { trace: t.meta.id },
                cols: columns(g),
                db: t.mag_db.clone(),
            });
        }
        v
    }

    /// A measurement this app made, its rig shown: the screen of its own it opens on
    /// ([`Self::open_new`]), stored as its own panes once listed. The panes up stay the
    /// layout of the one they belong to (a split still being dragged is stored there first).
    pub(super) fn open_made_screen(&mut self, made: Made, out: &mut Vec<Request>) {
        let Some((kind, view)) = made.open else {
            return;
        };
        self.flush_layout_drag(out);
        self.open_new(made.meas, kind, view, made.stack);
        self.rig.pending.own_layout = Some(made.meas);
    }

    /// Made here, by the operator: as if its row were chosen, the screen it opened on is its
    /// own, and the list scrolls to its row.
    pub(super) fn own_made(&mut self, made: Made) {
        self.tree_reveal = true;
        self.rig.choice.own_panes = Some(made.meas);
        if made.stack {
            self.rig.pending.stack = Some(made.meas);
        }
    }

    /// A measurement this app made, once listed: a transfer laid out in its stack, and the
    /// screen it opened on stored as its own panes. Both are of the panes up, so a rig in
    /// the background keeps them until it is shown.
    pub(super) fn made_listed(&mut self, out: &mut Vec<Request>) {
        if self.others.visiting.is_some() {
            return;
        }
        let listed = |st: &Self, p: Option<MeasId>| p.filter(|id| st.meas(*id).is_some());
        if let Some(p) = listed(self, self.rig.pending.stack) {
            self.rig.pending.stack = None;
            self.stack_created(p);
        }
        if let Some(p) = listed(self, self.rig.pending.own_layout) {
            self.rig.pending.own_layout = None;
            if self.rig.choice.own_panes == Some(p) {
                self.store_layout(p, out);
            }
        }
    }

    /// The Sessions dialog, due once the daemon's state shows no audio I/O, opened on the
    /// rig shown: a window acts on the rig shown, so a rig in the background waits.
    pub(super) fn open_sessions_when_empty(&mut self, out: &mut Vec<Request>) {
        if !self.rig.due.open_session_when_empty
            || self.others.visiting.is_some()
            || !self.connected()
            || self.daemon().is_none()
        {
            return;
        }
        self.rig.due.open_session_when_empty = false;
        // A session kept from before (autosave, a loaded file) is no fresh start: its hint
        // names the audio page, nothing opens over it.
        if self.nothing_kept() && self.overlay == Overlay::None {
            self.open_sessions(crate::sessions::Page::Main, out);
        }
    }

    /// The rig just shown, its screen up: what its own replies opened while it was in the
    /// background comes now, as it would have had it been shown — a measurement made on its
    /// screen of its own (and its panes its own), a walk in its pane, a window. True when a
    /// measurement made took the screen.
    pub(super) fn open_made_away(&mut self, out: &mut Vec<Request>) -> bool {
        let mut made = false;
        for a in std::mem::take(&mut self.rig.due.away) {
            match a {
                Away::Made(m) => {
                    // The own panes are the new one's: a layout held for the ones before is
                    // not theirs to show.
                    self.rig.due.theirs_on_show = false;
                    self.open_made_screen(m, out);
                    self.own_made(m);
                    made = true;
                }
                Away::Walk(w) => self.open_walk_pane(w),
            }
            // Listed by now: stored before the next one takes the screen, as the panes of
            // each were its own while they were up.
            self.made_listed(out);
        }
        self.made_listed(out);
        self.open_sessions_when_empty(out);
        self.choose_first();
        made
    }

    /// A new mirror (`before`: the measurements and walks the last one listed; `reborn`:
    /// another daemon, numbering afresh): what this app made and still waits on that the
    /// daemon no longer has (deleted by another client, gone with a restart) is dropped
    /// with what hangs on it, so no pane is opened on, or a layout stored for, an id that
    /// names nothing or something else.
    pub(super) fn drop_gone_made(
        &mut self,
        before: &BTreeSet<MeasId>,
        walks_before: &BTreeSet<ac2_proto::units::WalkId>,
        reborn: bool,
    ) {
        let gone =
            |st: &Self, id: MeasId| reborn || (before.contains(&id) && st.meas(id).is_none());
        let walk_gone =
            |st: &Self, id| reborn || (walks_before.contains(&id) && st.walk(id).is_none());
        let away = std::mem::take(&mut self.rig.due.away);
        self.rig.due.away = away
            .into_iter()
            .filter(|a| match *a {
                Away::Made(m) => !gone(self, m.meas),
                Away::Walk(w) => !walk_gone(self, w),
            })
            .collect();
        for p in [
            self.rig.pending.select,
            self.rig.pending.stack,
            self.rig.pending.own_layout,
        ] {
            if p.is_some_and(|id| gone(self, id)) {
                let pending = &mut self.rig.pending;
                for q in [
                    &mut pending.select,
                    &mut pending.stack,
                    &mut pending.own_layout,
                ] {
                    if *q == p {
                        *q = None;
                    }
                }
            }
        }
    }
}

/// The command that opens kind `k`'s form; `None` for the meter, whose own key (P) needs
/// a picked Inputs row the chooser has not got, for the spatial average, a math form
/// filled in that only the chooser opens, and for dynamics, a bench measurement that has
/// no key of its own: their forms open from the chooser alone.
fn kind_command(k: NewKind) -> Option<CommandId> {
    Some(match k {
        NewKind::Transfer => CommandId::NewTransfer,
        NewKind::Spectrum => CommandId::NewSpectrum,
        NewKind::Rta => CommandId::NewRta,
        NewKind::Spl => CommandId::NewSpl,
        NewKind::Sweep => CommandId::SweepNew,
        NewKind::Math => CommandId::NewMath,
        NewKind::Alignment => CommandId::NewAlignment,
        NewKind::SpatialAverage | NewKind::Programme | NewKind::Dynamics => return None,
    })
}
