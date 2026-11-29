//! The reducer's side of the stimulus bar: its clicks, its typed fields and menus, and
//! the level and signal each rig remembers between runs.
//!
//! A field typed into or a menu open is [`Overlay::Bar`]: while it is, Enter, Esc and
//! Space are the bar's, so the keys that type a level never arm or stop by accident.

use ac2_scene::stim_bar::{
    BarField, BarInputs, BarLink, BarMenu, Locked, Plays, StimBar, StimKeys, StimState, Typing,
};
use ac2_scene::stimulus::{SignalChoice, SignalKind};

use super::*;
use crate::keys::STOP_ANYWHERE;
use crate::prefs::StimPrefs;

impl AppState {
    pub(super) fn bar_msg(&mut self, m: BarMsg, keymap: &Keymap, out: &mut Vec<Request>) {
        // A window over the panes has the mouse: the bar under it takes no click.
        if self.window_over_panes() {
            return;
        }
        match m {
            BarMsg::Badge => self.bar_badge(keymap, out),
            BarMsg::Type(f) => self.bar_type(f),
            BarMsg::Menu(menu) => {
                let open = matches!(self.overlay, Overlay::Bar(BarEdit::Menu { menu: m, .. }) if m == menu);
                if open {
                    self.overlay = Overlay::None;
                } else {
                    self.bar_menu(menu);
                }
            }
            BarMsg::Signal(kind) => {
                self.overlay = Overlay::None;
                self.bar_signal(kind, out);
            }
            BarMsg::Output(c) => self.toggle_stim_output(c, out),
            BarMsg::Level(db) => {
                if self.bar_locked(false).is_none() {
                    self.step_level(f64::from(db), out);
                }
            }
            BarMsg::Wheel(f, steps) => self.bar_wheel(f, steps, out),
            BarMsg::TakeOver => {
                self.overlay = Overlay::None;
                self.take_over(keymap, out);
            }
            BarMsg::Leave => {
                if matches!(self.overlay, Overlay::Bar(_)) {
                    self.overlay = Overlay::None;
                }
            }
        }
    }

    /// Why the bar's settings cannot change now; `None` when they can. `outputs`: the
    /// outputs menu, which needs a stream to list.
    pub fn bar_locked(&self, outputs: bool) -> Option<Locked> {
        let run = self.rig.sweep.run.is_some()
            || self.rig.dynamics_run.run.is_some()
            || self.daemon().is_some_and(|s| {
                s.sweep.as_ref().is_some_and(|r| r.active())
                    || s.dynamics.as_ref().is_some_and(|r| r.active())
            });
        if !self.connected() || self.daemon().is_none() {
            Some(Locked::NotConnected)
        } else if self.other_holds() {
            Some(Locked::Held)
        } else if run {
            Some(Locked::Run)
        } else if self.sweep_view() && self.rig.stimulus.phase == StimPhase::Idle {
            Some(Locked::Sweep)
        } else if outputs && self.open_stream().is_none() {
            Some(Locked::NoStream)
        } else {
            None
        }
    }

    /// The badge clicked: what Space or Enter would do now.
    fn bar_badge(&mut self, keymap: &Keymap, out: &mut Vec<Request>) {
        if matches!(self.overlay, Overlay::Bar(_)) {
            self.overlay = Overlay::None;
        }
        match self.stim_keys() {
            StimKeys::Off
            | StimKeys::Playing
            | StimKeys::ElsewhereArmed
            | StimKeys::ElsewherePlaying => self.space_key(keymap, out),
            StimKeys::Armed => self.enter_key(out),
            StimKeys::None | StimKeys::Run => {}
        }
    }

    /// `field` takes the keys, empty: what is typed replaces the value, Enter applies it.
    pub(super) fn bar_type(&mut self, field: BarField) {
        let kind = self.rig.stimulus.generator;
        let fits = match field {
            BarField::Level => true,
            BarField::Freq => kind == SignalKind::Sine,
            BarField::Period => kind == SignalKind::PeriodicPink,
            BarField::Band => matches!(kind, SignalKind::Pink | SignalKind::White),
        };
        let why = self.bar_locked(false).or((!fits
            || self.rig.sweep.plan.is_some() && field != BarField::Level)
            .then_some(Locked::Nothing));
        if let Some(why) = why {
            self.warn(why.text());
            return;
        }
        self.overlay = Overlay::Bar(BarEdit::Typing {
            field,
            text: String::new(),
            error: None,
        });
    }

    /// A menu of the bar opens, on what is chosen now.
    pub(super) fn bar_menu(&mut self, menu: BarMenu) {
        if let Some(why) = self.bar_locked(menu == BarMenu::Outputs) {
            self.warn(why.text());
            return;
        }
        if menu == BarMenu::Signal && self.rig.sweep.plan.is_some() {
            self.warn(Locked::Run.text());
            return;
        }
        let index = match menu {
            BarMenu::Signal => SignalKind::ALL
                .iter()
                .position(|k| *k == self.rig.stimulus.generator)
                .unwrap_or(0),
            BarMenu::Outputs => {
                let first = self.rig.stimulus.outputs.first().copied().unwrap_or(0);
                self.bar_outputs()
                    .iter()
                    .position(|c| *c == first)
                    .unwrap_or(0)
            }
        };
        self.overlay = Overlay::Bar(BarEdit::Menu { menu, index });
    }

    /// The outputs the outputs menu lists: every output of the open stream.
    pub fn bar_outputs(&self) -> Vec<u16> {
        self.open_stream()
            .map(|o| (0..o.config.output_channels).collect())
            .unwrap_or_default()
    }

    /// A signal picked from the menu: the sine, the period and the band as they were last
    /// set go with it.
    fn bar_signal(&mut self, kind: SignalKind, out: &mut Vec<Request>) {
        if self.bar_locked(false).is_some() || self.rig.sweep.plan.is_some() {
            return;
        }
        let s = &self.rig.stimulus;
        let choice = SignalChoice::of(kind, s.sine, s.period);
        self.choose_signal(choice, out);
    }

    /// An output ticked or unticked: the stimulus plays there from now on (at once while
    /// armed or playing), and the open output device remembers it.
    pub(super) fn toggle_stim_output(&mut self, c: u16, out: &mut Vec<Request>) {
        if let Some(why) = self.bar_locked(true) {
            self.warn(why.text());
            return;
        }
        let mut ticked = self.rig.stimulus.outputs.clone();
        match ticked.iter().position(|x| *x == c) {
            Some(_) if ticked.len() == 1 => {
                self.warn(ac2_scene::stim_bar::LAST_OUTPUT);
                return;
            }
            Some(i) => {
                ticked.remove(i);
            }
            None => {
                ticked.push(c);
                ticked.sort_unstable();
            }
        }
        self.rig.stimulus.outputs = ticked.clone();
        // A sweep armed plays its measurement's outputs, which its run then keeps; the
        // device remembers the generator's.
        let device = self.open_stream().map(|o| o.output_device.0.clone());
        if let Some(dev) = device
            && self.rig.sweep.plan.is_none()
            && self.rig.dynamics_run.plan.is_none()
        {
            self.prefs
                .outputs
                .insert((self.rig.id, dev.clone()), ticked);
            self.prefs_dirty = true;
            self.rig.stim_device = Some(dev);
        }
        self.resend_stimulus(out);
    }

    /// The wheel over a field: a sine a third octave per step, a period doubled or halved,
    /// the level a decibel.
    fn bar_wheel(&mut self, field: BarField, steps: i32, out: &mut Vec<Request>) {
        if steps == 0 || self.bar_locked(false).is_some() {
            return;
        }
        let s = &self.rig.stimulus;
        match field {
            BarField::Level => self.step_level(f64::from(steps), out),
            BarField::Freq if s.generator == SignalKind::Sine => {
                let hz = ac2_scene::stim_bar::step_third_octave(s.sine.freq.0, steps);
                let choice = SignalChoice::Sine {
                    freq: ac2_proto::units::Hz(hz),
                    on_bin: s.sine.on_bin,
                };
                self.choose_signal(choice, out);
            }
            BarField::Period if s.generator == SignalKind::PeriodicPink => {
                let (lo, hi) = ac2_scene::stimulus::PERIOD_RANGE;
                let p = if steps > 0 {
                    s.period.saturating_mul(1 << steps.min(14))
                } else {
                    s.period >> (-steps).min(14)
                };
                let choice = SignalChoice::PeriodicPink {
                    period: p.clamp(lo, hi),
                };
                self.choose_signal(choice, out);
            }
            _ => {}
        }
    }

    /// A key while the bar has the keys: Enter applies the field or picks the menu's row,
    /// ↑/↓ move in a menu, Space picks there too; a field types everything else. False:
    /// a key a menu has no use for, which runs its command as beside any open window.
    pub(super) fn bar_key(
        &mut self,
        chord: Chord,
        swallow: Option<char>,
        out: &mut Vec<Request>,
    ) -> bool {
        use eframe::egui::Key;
        let n_outputs = self.bar_outputs().len();
        let Overlay::Bar(edit) = &mut self.overlay else {
            return false;
        };
        match edit {
            BarEdit::Typing { .. } => {
                if chord.key == Key::Enter {
                    self.bar_apply(out);
                } else {
                    self.swallow_text = swallow;
                }
            }
            BarEdit::Menu { menu, index } => {
                let menu = *menu;
                let n = match menu {
                    BarMenu::Signal => SignalKind::ALL.len(),
                    BarMenu::Outputs => n_outputs,
                };
                match chord.key {
                    Key::ArrowDown if n > 0 => *index = (*index + 1).min(n - 1),
                    Key::ArrowUp => *index = index.saturating_sub(1),
                    Key::Enter | Key::Space => {
                        let i = *index;
                        match menu {
                            BarMenu::Signal => {
                                self.overlay = Overlay::None;
                                if let Some(k) = SignalKind::ALL.get(i) {
                                    self.bar_signal(*k, out);
                                }
                            }
                            // Ticks stay open for the next: Esc closes the menu.
                            BarMenu::Outputs => {
                                if let Some(c) = self.bar_outputs().get(i).copied() {
                                    self.toggle_stim_output(c, out);
                                }
                            }
                        }
                    }
                    _ => return false,
                }
            }
        }
        true
    }

    /// Typed text into the field that has the keys.
    pub(super) fn bar_text(&mut self, t: &str) {
        if let Overlay::Bar(BarEdit::Typing { text, error, .. }) = &mut self.overlay {
            text.push_str(t);
            *error = None;
        }
    }

    /// Backspace in the field that has the keys.
    pub(super) fn bar_backspace(&mut self) {
        if let Overlay::Bar(BarEdit::Typing { text, error, .. }) = &mut self.overlay {
            text.pop();
            *error = None;
        }
    }

    /// Enter in a field: the typed value applies (at once while armed or playing), or the
    /// field says why not and keeps the keys. Nothing typed leaves the value as it was.
    fn bar_apply(&mut self, out: &mut Vec<Request>) {
        let Overlay::Bar(BarEdit::Typing { field, text, .. }) = &self.overlay else {
            return;
        };
        let (field, text) = (*field, text.trim().to_owned());
        if text.is_empty() {
            self.overlay = Overlay::None;
            return;
        }
        let rate = self.open_stream().map(|o| o.sample_rate_hz);
        let on_bin = self.rig.stimulus.sine.on_bin;
        let r = match field {
            BarField::Level => self.set_level_text(&text, out),
            BarField::Freq => ac2_scene::stimulus::typed_sine_freq(&text, rate)
                .map(|freq| self.choose_signal(SignalChoice::Sine { freq, on_bin }, out)),
            BarField::Period => ac2_scene::stim_bar::parse_period(&text)
                .map(|period| self.choose_signal(SignalChoice::PeriodicPink { period }, out)),
            BarField::Band => ac2_scene::stim_bar::parse_band(&text).map(|band| {
                self.rig.stimulus.band = band;
                self.remember_stimulus();
                self.resend_stimulus(out);
            }),
        };
        match r {
            Ok(()) => self.overlay = Overlay::None,
            Err(e) => {
                if let Overlay::Bar(BarEdit::Typing { error, .. }) = &mut self.overlay {
                    *error = Some(e);
                }
            }
        }
    }

    /// The level and signal of the rig shown, kept for its next run. A sweep or dynamics
    /// run set up borrows the stimulus with its measurement's settings: those stay its own.
    pub(super) fn remember_stimulus(&mut self) {
        if self.rig.sweep.plan.is_some() || self.rig.dynamics_run.plan.is_some() {
            return;
        }
        let s = &self.rig.stimulus;
        let p = StimPrefs {
            level: s.level,
            signal: s.generator,
            sine: s.sine,
            period: s.period,
            band: s.band,
        };
        if self.prefs.stimulus.get(&self.rig.id) != Some(&p) {
            self.prefs.stimulus.insert(self.rig.id, p);
            self.prefs_dirty = true;
        }
    }

    /// Once the rig's id is known, its remembered level and signal; and a level above the
    /// rig's max level comes down to it, so a rig whose max is below the default starts at
    /// its max and the bar never offers a level the daemon would refuse.
    pub(super) fn follow_stimulus_prefs(&mut self) {
        if self.daemon().is_none() || self.rig.stimulus.phase != StimPhase::Idle {
            return;
        }
        if self.rig.stimulus.remembered_for != Some(self.rig.id) {
            self.rig.stimulus.remembered_for = Some(self.rig.id);
            if let Some(p) = self.prefs.stimulus.get(&self.rig.id).copied() {
                let s = &mut self.rig.stimulus;
                s.level = p.level;
                s.level_set = p.level != ac2_scene::stim_bar::DEFAULT_LEVEL;
                s.generator = p.signal;
                s.sine = p.sine;
                s.period = p.period;
                s.band = p.band;
                self.sync_generator_signal();
            }
        }
        if self.rig.sweep.plan.is_none()
            && let Some(c) = self.ceiling()
            && self.rig.stimulus.level.0 > c.0
        {
            self.rig.stimulus.level = Dbfs(c.0.min(0.0));
        }
    }

    /// The running time's start: when the stimulus of the rig shown began to sound.
    pub(super) fn follow_stim_clock(&mut self) {
        let sounding = self.stim_state() == Some(StimState::Firing);
        let since = &mut self.rig.stimulus.sounding_since;
        match (sounding, *since) {
            (true, None) => *since = Some(self.now_s),
            (false, Some(_)) => *since = None,
            _ => {}
        }
    }
}

impl AppState {
    /// The stimulus bar of the rig shown, as of now.
    pub fn stim_bar(&self) -> StimBar {
        let st = self;
        let d = st.daemon();
        let s = &st.rig.stimulus;
        let link = match d {
            None => BarLink::NotConnected,
            Some(_) if st.open_stream().is_none() => BarLink::NoStream,
            Some(_) => BarLink::Ready,
        };
        let state = st.stim_state().unwrap_or(StimState::Off);
        let g = d.map(|d| &d.generator);
        let mine = g
            .and_then(|g| g.owner.as_ref())
            .zip(st.my_client_id())
            .is_some_and(|(o, me)| o == me);
        let held_by = g
            .and_then(|g| {
                g.owner
                    .as_ref()
                    .filter(|_| !mine)
                    .map(|o| (o, g.owner_local))
            })
            .map(|(o, local)| ac2_scene::stimulus::holder(o, local, &st.rig_name(st.active())));
        // Armed or sounding: what the daemon plays, which is the truth once it has it.
        let mirrored = g
            .filter(|g| g.armed || g.firing)
            .and_then(|g| g.settings.as_ref());
        let sweep_meas = st.sweep_meas().and_then(|m| match &m.config.kind {
            ac2_proto::model::MeasKind::Sweep { config } => Some((m.config.name.as_str(), config)),
            _ => None,
        });
        let idle = s.phase == StimPhase::Idle && mirrored.is_none();
        let sweep_idle = st.sweep_view() && idle;
        let (plays, level, outputs) = if let Some(p) = &st.rig.sweep.plan {
            let plays = Plays::Sweep {
                name: &p.name,
                sweep: p.config.sweep,
                repeats: p.config.repeats,
            };
            (plays, p.config.level, p.config.outputs.clone())
        } else if let Some(m) = mirrored {
            let plays = Plays::Generator {
                signal: m.signal,
                band: m.band,
            };
            (plays, m.level, m.outputs.clone())
        } else if sweep_idle {
            match sweep_meas {
                Some((name, c)) => (
                    Plays::Sweep {
                        name,
                        sweep: c.sweep,
                        repeats: c.repeats,
                    },
                    c.level,
                    c.outputs.clone(),
                ),
                None => (Plays::NoSweep, s.level, s.outputs.clone()),
            }
        } else {
            let plays = Plays::Generator {
                signal: st.generator_signal(),
                band: s.band.filter(|_| s.generator.noise()),
            };
            (plays, s.level, s.outputs.clone())
        };
        let next = st
            .stimulus_next()
            .map(|(n, what)| ac2_scene::stimulus::hint(n, &what));
        let progress = st.operation();
        let typing = match &st.overlay {
            Overlay::Bar(BarEdit::Typing { field, text, error }) => Some(Typing {
                field: *field,
                text,
                error: error.as_deref(),
            }),
            _ => None,
        };
        let elsewhere = st.live_elsewhere();
        let rig = st.many_rigs().then(|| st.rig_name(st.active()));
        let stop_key = STOP_ANYWHERE.label();
        let labels = d.map(|d| d.outputs.as_slice()).unwrap_or_default();
        ac2_scene::stim_bar::bar(&BarInputs {
            link,
            state,
            rig: rig.as_deref(),
            plays,
            level,
            ceiling: st.ceiling(),
            outputs: &outputs,
            labels,
            rate_hz: st.open_stream().map(|o| o.sample_rate_hz),
            held_by: held_by.as_deref(),
            keys: st.stim_keys(),
            next: next.as_ref().map(|(l, s)| (l.as_str(), s.as_str())),
            running_s: s.sounding_since.map(|t| (st.now_s - t).max(0.0)),
            run: progress
                .as_ref()
                .map(|p| (p.step.as_str(), p.remaining.as_deref())),
            elsewhere: &elsewhere,
            stop_key: &stop_key,
            window: st.window_over_panes(),
            sweep_idle,
            typing,
            signal_key: &self.global_key(CommandId::StimulusSignal),
            level_key: &self.global_key(CommandId::StimulusLevel),
        })
    }

    /// The first key of a global command, as the bar shows it.
    fn global_key(&self, c: CommandId) -> String {
        self.keys
            .chords(c, crate::keys::Scope::Global)
            .first()
            .map_or_else(|| "—".into(), |k| k.label())
    }
}
