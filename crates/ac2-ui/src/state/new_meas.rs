//! The New measurement chooser (Ctrl+M): every kind of measurement in one list, each
//! opening the same settings form its own command does; the Programme meter's form opens a
//! new Programme pane.

use super::*;
use ac2_proto::units::DaemonIncarnation;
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
    fn open_made_screen(&mut self, made: Made, out: &mut Vec<Request>) {
        let Some((kind, view)) = made.open else {
            return;
        };
        self.flush_layout_drag(out);
        self.open_new(made.meas, kind, view, made.stack);
        self.rig.due.made_up = Some(made);
    }

    /// What this app made, opened in the order answered as far as the daemon's list allows:
    /// a measurement's screen of its own (and, made here by the operator, as if its row were
    /// chosen: its panes its own, the list scrolled to its row), a walk's pane. The screen of
    /// one made stays up until the mirror lists it and it is stored as its own panes (a
    /// transfer laid out in its stack first): the next waits for that, so each screen is
    /// stored on its own measurement, never on the one after. A rig in the background keeps
    /// them all: the screen up is another rig's. True when a measurement made took the
    /// screen.
    pub(super) fn open_made(&mut self, out: &mut Vec<Request>) -> bool {
        if self.others.visiting.is_some() {
            return false;
        }
        let mut made = false;
        loop {
            if let Some(m) = self.rig.due.made_up {
                if self.meas(m.meas).is_none() {
                    break;
                }
                self.rig.due.made_up = None;
                if m.stack {
                    self.stack_created(m.meas);
                }
                if self.rig.choice.own_panes == Some(m.meas) {
                    self.store_layout(m.meas, out);
                }
            }
            if self.rig.due.made.is_empty() {
                break;
            }
            match self.rig.due.made.remove(0) {
                Answered::Meas(m) => {
                    // The own panes are the new one's: a layout another client gave the ones
                    // before is not theirs to show.
                    self.rig.due.theirs_on_show = false;
                    self.open_made_screen(m, out);
                    self.tree_reveal = true;
                    self.rig.choice.own_panes = Some(m.meas);
                    made = true;
                }
                Answered::Walk { walk, .. } => self.open_walk_pane(walk),
            }
        }
        made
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
    /// background comes now, as it would have had it been shown ([`Self::open_made`]), and a
    /// window due. True when a measurement made took the screen.
    pub(super) fn open_made_away(&mut self, out: &mut Vec<Request>) -> bool {
        let made = self.open_made(out);
        self.open_sessions_when_empty(out);
        self.choose_first();
        made
    }

    /// A new mirror with the daemon's state: what this app made and still waits on that the
    /// daemon no longer has is dropped with what hangs on it, so no pane is opened on, or a
    /// layout stored for, an id that names nothing or something else. The same daemon (a
    /// lost link back, or none lost): what it listed before and lists no more (deleted by
    /// another client); what it has not listed yet may still come. Another daemon (restarted,
    /// swapped in) numbers afresh: what was answered under the one before goes, what this
    /// one answered stays.
    pub(super) fn drop_gone_made(&mut self) {
        let Some(s) = self.daemon() else {
            return;
        };
        let now = Seen {
            incarnation: self.rig.mirror.as_ref().and_then(|v| v.incarnation),
            meas: s.measurements.iter().map(|m| m.id).collect(),
            walks: s.walks.iter().map(|w| w.id).collect(),
        };
        let old = std::mem::replace(&mut self.rig.seen, now);
        let restarted = old.incarnation.is_some() && self.rig.seen.incarnation != old.incarnation;
        let seen = &self.rig.seen;
        let meas_gone = |id: MeasId, under: Option<DaemonIncarnation>| {
            if restarted {
                under.is_some()
            } else {
                old.meas.contains(&id) && !seen.meas.contains(&id)
            }
        };
        let kept = |a: &Answered| match *a {
            Answered::Meas(m) => !meas_gone(m.meas, m.under),
            Answered::Walk { walk, under } => {
                if restarted {
                    under.is_none()
                } else {
                    !old.walks.contains(&walk) || seen.walks.contains(&walk)
                }
            }
        };
        let made: Vec<Answered> = self.rig.due.made.iter().copied().filter(kept).collect();
        let made_up = self.rig.due.made_up.filter(|m| !meas_gone(m.meas, m.under));
        // Selected once listed: its id is one of a made measurement kept.
        let select = self.rig.pending.select.filter(|&id| {
            made_up.is_some_and(|m| m.meas == id)
                || made
                    .iter()
                    .any(|a| matches!(a, Answered::Meas(m) if m.meas == id))
                || !restarted && !meas_gone(id, None)
        });
        self.rig.due.made = made;
        self.rig.due.made_up = made_up;
        self.rig.pending.select = select;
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
