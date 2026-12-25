//! The stimulus: level, generator and sweep arm / fire / stop, and the sweep traces it leaves.

use super::*;
use crate::conn::GenRef;
use ac2_proto::model::SweepConfig;

impl AppState {
    pub(super) fn set_level_text(
        &mut self,
        text: &str,
        out: &mut Vec<Request>,
    ) -> Result<(), String> {
        let level = ac2_scene::stim_bar::parse_level(text, self.ceiling())?;
        self.choose_level(level, out);
        Ok(())
    }

    /// The generator's signal as it is or would be sent: the choice, a sine as typed with
    /// its lock (the daemon resolves the bin).
    pub fn generator_signal(&self) -> Signal {
        self.rig.stimulus.choice().signal()
    }

    /// Makes the stimulus' signal the generator's as chosen now. `true` when that changed
    /// it.
    pub(super) fn sync_generator_signal(&mut self) -> bool {
        let signal = self.generator_signal();
        let changed = self.rig.stimulus.signal != signal;
        self.rig.stimulus.signal = signal;
        changed
    }

    /// The operator's choice of signal, from the bar or the settings rows: kept, and sent
    /// at once while armed or playing with the generator (a sweep set up keeps its own
    /// signal; the choice is what the next Space on a live view arms). The bar shows it,
    /// so nothing else says it.
    pub(super) fn choose_signal(&mut self, choice: SignalChoice, out: &mut Vec<Request>) {
        self.rig.stimulus.generator = choice.kind();
        match choice {
            SignalChoice::Sine { freq, on_bin } => {
                self.rig.stimulus.sine = SineSetting { freq, on_bin };
            }
            SignalChoice::PeriodicPink { period } => self.rig.stimulus.period = period,
            SignalChoice::Pink | SignalChoice::White => {}
        }
        self.remember_stimulus();
        if !self.run_planned() {
            self.resend_stimulus(out);
        }
    }

    /// Sends the current settings when armed or firing (level / output change). Nothing
    /// while a fire is on its way: the generator's own change follows its answer
    /// ([`Self::send_change_made_meanwhile`]); a run's is locked until it starts or is
    /// refused, so its run never plays settings it was not fired with.
    pub(super) fn resend_stimulus(&mut self, out: &mut Vec<Request>) {
        if !matches!(
            self.rig.stimulus.phase,
            StimPhase::Armed | StimPhase::Firing
        ) {
            return;
        }
        // A run's generator plays the measurement as stored: a level or outputs changed
        // while armed are stored with the measurement when it fires. A measurement's own
        // generator plays its stored stimulus, which the edit stores: the daemon applies a
        // stored change to the generator armed or playing, so the level shown is the one
        // played.
        if self.run_planned() {
            return;
        }
        if self.rig.due.gens.shown != crate::conn::GenRef::Own {
            self.stim_bound_edit();
            return;
        }
        self.sync_generator_signal();
        let settings = self.rig.stimulus.settings();
        self.send_stim_set(settings, out);
    }

    pub(super) fn step_level(&mut self, db: f64, out: &mut Vec<Request>) {
        let l = self.rig.level_now();
        let ceiling = self.ceiling();
        let v = ac2_scene::stim_bar::stepped_level(l, db, ceiling).0;
        if v == l.0 {
            if db > 0.0 {
                self.toast(ac2_scene::stim_rows::at_max(ceiling.map_or(0.0, |c| c.0)));
            }
            return;
        }
        self.choose_level(Dbfs(v), out);
    }

    /// The sweep view (the sweep pane focused, maximised or not, or a sweep walk's pane):
    /// there the stimulus keys re-sweep; on every other view they drive the generator for
    /// live measuring.
    pub fn sweep_view(&self) -> bool {
        (self.layout.focus_kind() == PaneKind::Distortion && !self.steps_focused())
            || self.focused_sweep_walk().is_some()
    }

    /// What the stimulus keys start next, for the stimulus bar: armed, what Enter fires; idle,
    /// what Space arms on the focused view. `None` whenever neither starts anything: a
    /// request in flight, playing, a stimulus under this name from elsewhere, another
    /// client's.
    pub fn stimulus_next(&self) -> Option<(NextKey, NextStimulus)> {
        match self.own_stim() {
            OwnStim::Armed => {}
            OwnStim::Idle => {}
            _ => return None,
        }
        let key = match self.rig.stimulus.phase {
            StimPhase::Armed => NextKey::Enter,
            StimPhase::Idle => NextKey::Space,
            _ => return None,
        };
        let sweep = |c: &SweepConfig, level| {
            self.bar_meas().map(|m| NextStimulus::Sweep {
                meas: m.config.name.clone(),
                duration_s: c.sweep.duration.0,
                level,
            })
        };
        let next = match self.rig.armed_sweep() {
            Some((run, c)) => sweep(c, run.level),
            None => self.bar_sweep().and_then(|c| sweep(c, c.top_level())),
        };
        let asks = key == NextKey::Space && self.sweep_view();
        Some((
            key,
            next.unwrap_or_else(|| {
                if asks {
                    NextStimulus::SweepDialog
                } else {
                    self.generator_stimulus()
                }
            }),
        ))
    }

    /// The settings of the sweep measurement the bar shows, when it shows one.
    pub(super) fn bar_sweep(&self) -> Option<&SweepConfig> {
        match &self.bar_meas()?.config.kind {
            MeasKind::Sweep { config } => Some(config),
            _ => None,
        }
    }

    /// What this app's stimulus does for a `reference` input that carries nothing (NO
    /// REFERENCE): off or armed, the banner names the keys that start it on the focused
    /// view; playing, in flight or another client's, it plays on another output than the
    /// reference records, or the patch is the suspect.
    pub fn drive(&self, reference: Option<u16>) -> Drive {
        let key = |c: CommandId| {
            RESERVED
                .iter()
                .find(|(_, id)| *id == c)
                .map_or_else(String::new, |(k, _)| k.label())
        };
        // The keys the banner names are the ones Space and Enter act on now: only this
        // app's own stimulus, off or armed, has a key that starts it.
        // The generator the bar shows has the keys; another one playing on the loopback
        // output feeds the reference already, so the patch is the suspect.
        let armed = match self.own_stim() {
            OwnStim::Armed => true,
            OwnStim::Idle if self.reference_played(reference) => {
                return self.playing(reference);
            }
            OwnStim::Idle => false,
            OwnStim::Arming | OwnStim::Playing | OwnStim::Run | OwnStim::Stopping => {
                return self.playing(reference);
            }
        };
        // Armed with a sweep, Enter plays the sweep; Space on a live view re-arms the
        // generator, so there the off reminder is the one that holds.
        if armed && self.rig.armed_sweep().is_none() {
            Drive::Armed {
                fire: key(CommandId::StimulusFire),
            }
        } else if self.sweep_view() {
            Drive::SweepView
        } else {
            Drive::Idle {
                arm: key(CommandId::StimulusArm),
                fire: key(CommandId::StimulusFire),
            }
        }
    }

    /// The output `reference` records: itself one, or the loopback's for its input; `None`
    /// for any other input, whose feed only the patch knows.
    fn reference_output(&self, reference: u16) -> Option<u16> {
        ac2_proto::model::output_source(reference).or_else(|| {
            self.open_stream()
                .and_then(|o| o.config.loopback)
                .filter(|l| l.input == reference)
                .map(|l| l.output)
        })
    }

    /// The outputs the generators playing now play on.
    fn played_outputs(&self) -> Vec<u16> {
        let mut v: Vec<u16> = self
            .daemon()
            .into_iter()
            .flat_map(|d| &d.generator.generators)
            .filter(|g| g.firing)
            .flat_map(|g| g.outputs.iter().map(|r| r.output))
            .collect();
        v.sort_unstable();
        v.dedup();
        v
    }

    /// A generator plays on the output `reference` records, else on the open stream's
    /// loopback output (or a loopback detection's burst sounds).
    fn reference_played(&self, reference: Option<u16>) -> bool {
        let out = reference
            .and_then(|r| self.reference_output(r))
            .or_else(|| {
                self.open_stream()
                    .and_then(|o| o.config.loopback)
                    .map(|l| l.output)
            });
        self.daemon().is_some_and(|d| d.generator.detecting)
            || out.is_some_and(|o| self.played_outputs().contains(&o))
    }

    /// Something plays and `reference` is silent: why.
    fn playing(&self, reference: Option<u16>) -> Drive {
        let Some(r) = reference else {
            return Drive::Playing;
        };
        let outputs = self.played_outputs();
        if let Some(reference) = self.reference_output(r)
            && !outputs.is_empty()
            && !outputs.contains(&reference)
        {
            return Drive::Elsewhere { outputs, reference };
        }
        if r < ac2_proto::model::OUT_BASE {
            return Drive::Playing;
        }
        Drive::NoSignalOn {
            reference: self
                .input_own_name(r)
                .unwrap_or_else(|| ac2_proto::model::input_words(r)),
        }
    }

    /// The generator as the live views play it: the operator's choice, never a sweep; on a
    /// dynamics or level-steps pane the carrier its run arms, and with such a run armed its.
    pub(super) fn generator_stimulus(&self) -> NextStimulus {
        let rig = &self.rig;
        let (signal, level, outputs) = self.idle_run().map_or_else(
            || {
                let run = rig.armed_run.as_ref();
                let signal = run
                    .and_then(|r| armed_run::run_tone(&r.kind))
                    .map_or_else(|| self.generator_signal(), |(signal, ..)| signal);
                (signal, rig.level_now(), rig.outputs_now())
            },
            |(_, signal, level, outputs)| (signal, level, outputs),
        );
        NextStimulus::Generator {
            signal,
            level,
            outputs: outputs.to_vec(),
            labels: self.daemon().map(|s| s.outputs.clone()).unwrap_or_default(),
        }
    }

    /// Arms what the focused view plays (the sweep view a re-sweep, the others the
    /// generator): Space with nothing of this app's armed.
    pub(super) fn space(&mut self, keymap: &Keymap, out: &mut Vec<Request>) {
        if self.layout.focus_kind() == PaneKind::Dynamics {
            self.space_dynamics(keymap, out);
        } else if self.steps_focused() {
            self.space_steps(out);
        } else if self.sweep_view() {
            self.space_sweep(keymap, out);
        } else {
            self.space_generator(keymap, out);
        }
    }

    pub(super) fn space_sweep(&mut self, keymap: &Keymap, out: &mut Vec<Request>) {
        // Already set up with a sweep (arming, armed, playing, or queued behind a stop).
        if self.rig.sweep.run.is_some()
            || (self.rig.armed_sweep().is_some()
                && (self.rig.stimulus.phase != StimPhase::Idle || self.rig.sweep.arm_after_stop))
        {
            return;
        }
        let sweep = self.bar_sweep().and(self.bar_meas());
        let Some(run) = sweep.and_then(|m| ArmedRun::of(m, None)) else {
            self.open_sweep_dialog(keymap, out);
            return;
        };
        if !self.connected() {
            self.warn("not connected");
            return;
        }
        if self.daemon().is_some_and(|s| s.stream.open.is_none()) {
            self.warn(format!(
                "no audio I/O to sweep: {}",
                open_stream_hint(keymap)
            ));
            return;
        }
        // The level was typed for the measurement; the ceiling may have come down since.
        if self.refused_above_max(&run) {
            return;
        }
        let stopping = self.rig.stimulus.phase == StimPhase::Stopping;
        self.arm_sweep(run, None, out);
        if stopping {
            self.toast(ac2_scene::stim_bar::RESWEEP_AFTER_STOP);
        }
    }

    pub(super) fn space_generator(&mut self, keymap: &Keymap, out: &mut Vec<Request>) {
        if self.rig.sweep.run.is_some() {
            return;
        }
        if self.run_planned() {
            match self.rig.stimulus.phase {
                StimPhase::Armed => {
                    // The run's generator gives way to the one the bar comes to show.
                    self.stop_shown(out);
                    self.end_sweep_mode();
                }
                StimPhase::Stopping | StimPhase::Idle => {
                    self.rig.sweep.arm_after_stop = false;
                    self.end_sweep_mode();
                }
                _ => return,
            }
        }
        // What the bar shows is what arms: the measurement focused or selected now.
        self.follow_stim_meas(out);
        if self.rig.stimulus.phase == StimPhase::Idle && self.stored_misfit() {
            return;
        }
        self.arm(keymap, out);
    }

    /// The sweep measurement Space on the sweep view runs: the focused sweep walk's or sweep
    /// pane's (a pane key acts on what its pane shows), else the selected measurement when it is one, else
    /// the owner of the selected (or shown) run, else the sweep pane's.
    pub fn sweep_meas(&self) -> Option<&Measurement> {
        let is = |m: &&Measurement| matches!(m.config.kind, MeasKind::Sweep { .. });
        let owner_of = |t: &TraceMeta| t.edit.owner.meas().and_then(|id| self.meas(id));
        let f = self.layout.focus;
        let walk = self
            .focused_sweep_walk()
            .and_then(|w| w.mics.first())
            .and_then(|m| self.meas(m.meas));
        walk.or_else(|| {
            (self.layout.kind(f) == PaneKind::Distortion)
                .then(|| self.acted_meas())
                .flatten()
        })
        .filter(is)
        .or_else(|| self.selected_meas().filter(is))
        .or_else(|| self.selected_trace_meta().and_then(owner_of).filter(is))
        .or_else(|| {
            self.kind_sweep()
                .and_then(|(t, _)| owner_of(&t.meta))
                .filter(is)
        })
        .or_else(|| self.kind_meas(PaneKind::Distortion))
    }

    /// Arms the generator the bar shows: the measurement's (its stimulus stored first when
    /// it keeps none), else this client's own with the bar's settings.
    pub(super) fn arm(&mut self, keymap: &Keymap, out: &mut Vec<Request>) {
        if !self.connected() {
            self.warn("not connected");
            return;
        }
        if self.daemon().is_some_and(|s| s.stream.open.is_none()) {
            self.warn(format!(
                "no audio I/O to play into: {}",
                open_stream_hint(keymap)
            ));
            return;
        }
        if !matches!(self.rig.stimulus.phase, StimPhase::Idle) {
            return;
        }
        self.sync_generator_signal();
        match self.rig.due.gens.shown {
            crate::conn::GenRef::Key(ac2_proto::model::GenKey::Meas { meas }) => {
                let store = self.store_before_arm();
                self.send_arm_meas(meas, store, out);
            }
            _ => {
                let settings = self.rig.stimulus.settings();
                self.send_arm(settings, out);
            }
        }
    }

    /// The sweep dialog over the open stream's inputs and outputs, by name.
    pub(super) fn open_sweep_dialog(&mut self, keymap: &Keymap, out: &mut Vec<Request>) {
        let Some(o) = self.open_stream().cloned() else {
            self.warn(format!(
                "no audio I/O to sweep: {}",
                open_stream_hint(keymap)
            ));
            return;
        };
        if let Some(why) = self.two_input_refusal(true, keymap) {
            self.warn(why);
            return;
        }
        let inputs = self.stream_input_names();
        let outputs = self.stream_output_names();
        let mics: Vec<u16> = self
            .daemon()
            .map(|s| {
                s.inputs
                    .iter()
                    .filter(|i| i.mic().is_some())
                    .map(|i| i.channel)
                    .collect()
            })
            .unwrap_or_default();
        let sweeps = self.daemon().map_or(0, |s| {
            s.measurements
                .iter()
                .filter(|m| matches!(m.config.kind, MeasKind::Sweep { .. }))
                .count()
        });
        let f = Form::sweep(
            Some(&o),
            sweeps,
            &inputs,
            &outputs,
            &mics,
            // A sweep plays at full length through the system: its level is the operator's,
            // never the bar's default.
            self.rig.stimulus.level_set.then_some(self.rig.level_now()),
        )
        .play_on(self.rig.outputs_now());
        let f = self.as_last_used(f);
        self.overlay = Overlay::Form(Box::new(f));
        if self.rig.devices.is_none() {
            out.push(Request::Devices);
        }
    }

    /// The first mirror after the link came back, once it names this client: a run this
    /// client followed is still followed when the daemon lists it as this client's (its
    /// result is then shown as ever); one it does not list is gone. On every mirror, so is
    /// one a newer run took the place of, its end never seen.
    pub(super) fn confirm_runs(&mut self) {
        if self.run_replaced() {
            self.rig.sweep.run = None;
            self.rig.dynamics_run.run = None;
            self.rig.steps_run.run = None;
            self.end_sweep_mode();
        }
        if !self.rig.sweep.confirm_runs {
            return;
        }
        let Some(me) = self.my_client_id().cloned() else {
            return;
        };
        self.rig.sweep.confirm_runs = false;
        let (sweep, dynamics, steps) = self.daemon().map_or((None, None, None), |s| {
            (
                s.sweep.as_ref().filter(|r| r.owner == me).map(|r| r.id),
                s.dynamics.as_ref().filter(|r| r.owner == me).map(|r| r.id),
                s.level_steps
                    .as_ref()
                    .filter(|r| r.owner == me)
                    .map(|r| r.id),
            )
        });
        if self.rig.steps_run.run.is_some() && self.rig.steps_run.run != steps {
            self.rig.steps_run.run = None;
        }
        if self.rig.sweep.run.is_some() && self.rig.sweep.run != sweep {
            self.rig.sweep.run = None;
        }
        if self.rig.dynamics_run.run.is_some() && self.rig.dynamics_run.run != dynamics {
            self.rig.dynamics_run.run = None;
        }
    }

    /// The operator chose the level: the run's set up, else the generator's own.
    fn choose_level(&mut self, level: Dbfs, out: &mut Vec<Request>) {
        if let Some(run) = &mut self.rig.armed_run {
            run.level = level;
            run.lowered = false;
        } else {
            self.rig.stimulus.level = level;
            self.rig.stimulus.level_set = true;
        }
        self.remember_stimulus();
        self.resend_stimulus(out);
    }

    /// The rig's own outputs (the stream dialog's, a new output device's): they belong to
    /// the device. While the bar shows a measurement's stored stimulus, idle or live, the
    /// rig's own are set aside and take them there: the measurement's stay as stored and
    /// the generator is not touched. Otherwise the generator's; a run set up plays on its
    /// own. Says whether the generator's outputs changed.
    pub(super) fn set_generator_outputs(&mut self, outputs: Vec<u16>) -> bool {
        if self.rig.stimulus.meas_owned() && self.own_outputs_to(outputs.clone()) {
            return false;
        }
        self.rig.stimulus.outputs = outputs;
        true
    }

    /// Acts on the run this client started as the mirror reports it: stored → the pane
    /// shows it; failed → says why. The daemon disarms once the sweep has played, so the
    /// stimulus is off from then on; when the run ends its generator is stopped and sweep
    /// mode ends — the next sweep is armed from the dialog again.
    pub(super) fn follow_sweep(&mut self, out: &mut Vec<Request>) {
        let Some(id) = self.rig.sweep.run else {
            return;
        };
        let Some(r) = self.daemon().and_then(|s| s.sweep.clone()) else {
            return;
        };
        if r.id != id || self.rig.sweep.seen.as_ref() == Some(&r.status) {
            return;
        }
        self.rig.sweep.seen = Some(r.status.clone());
        if !matches!(r.status, SweepStatus::Playing { .. })
            && self.followed_run().is_some()
            && matches!(
                self.rig.stimulus.phase,
                StimPhase::Armed | StimPhase::Firing | StimPhase::FireRequested
            )
        {
            self.rig.stimulus_idle();
        }
        match r.status {
            SweepStatus::Playing { .. } => {}
            SweepStatus::Analysing => {
                self.toast(ac2_scene::stim_bar::SWEEP_ANALYSING);
            }
            SweepStatus::Done { traces } => {
                self.rig.sweep.run = None;
                // The last level's first input's trace is shown; the others are listed
                // beside it, and the run's other levels are drawn under it.
                let inputs = r.measurement_inputs.len().max(1);
                let Some(&trace) = traces.get(traces.len().saturating_sub(inputs)) else {
                    self.release_after_sweep(r.meas, out);
                    return;
                };
                // The new result is selected under its measurement: listed highlighted,
                // named in the captions, and what the trace keys change.
                let acted = self.result_stored(r.meas, trace);
                self.rig.sweep.shown = Some(trace);
                self.rig.sweep.fit = Some(trace);
                self.fit_new_sweep();
                self.release_after_sweep(r.meas, out);
                let of = self
                    .meas(r.meas)
                    .map_or_else(String::new, |m| format!(" of {}", m.config.name));
                let stored = ac2_scene::meas_list::sweep_stored(
                    &format!("{}{of}", r.name),
                    r.levels.len(),
                    traces.len(),
                );
                // A sweep pane on screen shows the result; the layout is otherwise the
                // operator's, and the toast says where the result is.
                let pane = self.pane_for_run(PaneKind::Distortion, r.meas);
                match pane.filter(|_| acted) {
                    Some(p) => {
                        self.layout.set_focus(p);
                        let ir = self
                            .keys
                            .label(CommandId::SweepIr, Scope::Distortion)
                            .map_or_else(String::new, |k| format!("{k} impulse response, "));
                        let again = Chord::key(eframe::egui::Key::Space).label();
                        self.toast(format!(
                            "{stored}: {ir}{again} runs it again; dB / % in Settings › Display"
                        ));
                    }
                    None => self.toast(format!(
                        "{stored}: {} to see it in the focused pane",
                        self.to_it()
                    )),
                }
                self.say_clocks_lost(&r.name, r.clocks_lost);
            }
            SweepStatus::Failed {
                reason,
                msg,
                traces,
            } if !traces.is_empty() => {
                self.rig.sweep.run = None;
                self.release_after_sweep(r.meas, out);
                let of = self
                    .meas(r.meas)
                    .map_or_else(String::new, |m| format!(" of {}", m.config.name));
                let inputs = r.measurement_inputs.len().max(1);
                let text = ac2_scene::meas_list::sweep_incomplete(
                    &format!("{}{of}", r.name),
                    traces.len() / inputs,
                    r.levels.len(),
                    &msg,
                );
                if reason == ac2_proto::model::SweepFailure::Stopped {
                    self.toast(text);
                    self.run_stopped(r.meas, own_stops::RunId::Sweep(id), &msg);
                } else {
                    self.run_failed(r.meas, &msg);
                    self.fault(text);
                }
                self.say_clocks_lost(&r.name, r.clocks_lost);
            }
            SweepStatus::Failed { reason, msg, .. } => {
                self.rig.sweep.run = None;
                self.release_after_sweep(r.meas, out);
                if reason == ac2_proto::model::SweepFailure::Stopped {
                    self.toast(ac2_scene::stim_bar::run_stopped("sweep", &msg));
                    self.run_stopped(r.meas, own_stops::RunId::Sweep(id), &msg);
                } else {
                    self.run_failed(r.meas, &msg);
                    self.fault(ac2_scene::stim_bar::sweep_failed(&msg));
                }
            }
        }
    }

    /// A run's stored result, listed under its measurement: selected, its row in view, when
    /// the keys act on that measurement. Says whether they do: a run's end moves nothing
    /// off what the operator went on to.
    pub(super) fn result_stored(&mut self, meas: MeasId, trace: TraceId) -> bool {
        self.unfold_to(ac2_proto::model::TraceOwner::Meas { meas });
        let acted = self.acts_on_run(meas);
        if acted {
            self.rig.selected = Some(meas);
            self.rig.choice.chosen = Some(meas);
            self.rig.selected_trace = Some(trace);
            self.scroll_to_selected_row();
        }
        acted
    }

    /// A stored run whose clocks across the rigs did not hold is said to be so: its trace
    /// looks like any other.
    pub(super) fn say_clocks_lost(&mut self, run: &str, rig: Option<RigId>) {
        let Some(rig) = rig else { return };
        let name = (self.daemon()).map_or_else(String::new, |s| {
            ac2_scene::between_rigs::name_of(&s.remote, rig)
        });
        self.fault(ac2_scene::cross_rig::clocks_lost_text(run, &name));
    }

    /// A dynamics or level-steps run stored: said as a sweep's is, with its measurement and
    /// the key that runs it again where it is shown, else the one to it.
    pub(super) fn say_stored(&mut self, run: &str, meas: MeasId, shown: bool) {
        let of = self
            .meas(meas)
            .map_or_else(String::new, |m| format!(" of {}", m.config.name));
        let stored = ac2_scene::meas_list::sweep_stored(&format!("{run}{of}"), 1, 1);
        let next = if shown {
            let again = Chord::key(eframe::egui::Key::Space).label();
            format!("{again} runs it again")
        } else {
            format!("{} to see it in the focused pane", self.to_it())
        };
        self.toast(format!("{stored}: {next}"));
    }

    /// The run of `meas` is over: sweep mode ends and the run's own generator stops, unless
    /// the operator has armed again meanwhile; every other generator plays on. Only under a
    /// lease this client holds: without one, whoever took the generator over keeps it.
    pub(super) fn release_after_sweep(&mut self, meas: MeasId, out: &mut Vec<Request>) {
        let run = GenRef::meas(meas);
        let shown = self.rig.due.gens.shown == run;
        if self.rig.stimulus.phase == StimPhase::Idle {
            self.end_sweep_mode();
        } else if shown {
            return;
        }
        let parked = self.rig.due.gens.parked.get(&run);
        let busy = parked.is_some_and(|k| k.arms_due > 0 || k.phase == StimPhase::Stopping);
        let mine = self
            .daemon()
            .is_some_and(|s| gen_mirror::own_lease(&s.generator, self.my_client_id()).is_some());
        if busy || !mine {
            return;
        }
        if shown {
            self.rig.stimulus.phase = StimPhase::Stopping;
            self.rig.stimulus.stop_transfers = false;
            self.rig.sweep.releasing = true;
            self.rig.stimulus.arms_due = 0;
            self.send_stop(Some(run), out);
        } else {
            self.stop_aside(run, out);
        }
    }

    /// Stopping (or deleting) `stopping` stops the stimulus too when it is the last transfer
    /// measurement running and this app holds the lease, armed or playing: the noise is there to excite
    /// transfer functions, and with none left measuring it only makes the room loud. SPL,
    /// spectrum and RTA read whatever plays and need no stimulus of their own, so they keep
    /// nothing playing; a sweep, dynamics or level-steps run, armed or playing, is its own
    /// measurement and is never cut by this. The stop is
    /// the one Esc sends (faded out, disarmed, the lease released); another client's stimulus
    /// is never stopped this way. Says whether it stopped.
    pub(super) fn stop_stimulus_with(
        &mut self,
        stopping: &Measurement,
        out: &mut Vec<Request>,
    ) -> bool {
        let transfer = |m: &Measurement| matches!(m.config.kind, MeasKind::Transfer { .. });
        if !transfer(stopping)
            || !stopping.running
            || self.run_planned()
            || self.rig.sweep.run.is_some()
            || self.rig.dynamics_run.run.is_some()
            || self.rig.steps_run.run.is_some()
        {
            return false;
        }
        let other_running = self
            .measurements()
            .iter()
            .any(|m| m.id != stopping.id && m.running && transfer(m));
        if other_running || !self.holds_stimulus() {
            return false;
        }
        self.rig.stimulus.phase = StimPhase::Stopping;
        self.rig.stimulus.stop_announced = true;
        // The transfer that asked for this stop is the last one running: nothing is left
        // for the stop to take with it, and it must not come back to stop transfers.
        self.rig.stimulus.stop_transfers = false;
        self.rig.stimulus.arms_due = 0;
        self.send_stop(None, out);
        true
    }

    /// This connection holds the stimulus lease, armed or playing: its own arm landed.
    pub(super) fn holds_stimulus(&self) -> bool {
        match self.rig.stimulus.phase {
            StimPhase::Armed | StimPhase::FireRequested | StimPhase::Firing => true,
            // No lease this connection holds: an arm not yet granted, a stop on its way, or
            // one the mirror shows under this name from an earlier connection.
            StimPhase::Stopping | StimPhase::Idle | StimPhase::Arming => false,
        }
    }
}
