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

/// The wheel raises the level by at most a decibel per this many seconds: 10 dB a second at
/// most, slow enough to stop before a sounding signal is loud, however long a fling runs.
const WHEEL_RAISE_S: f64 = 0.1;

impl AppState {
    pub(super) fn bar_msg(&mut self, m: BarMsg, keymap: &Keymap, out: &mut Vec<Request>) {
        // A window over the panes has the mouse: the bar under it takes no click. The stage
        // view draws no bar: nothing of it is clicked there.
        if self.window_over_panes() || self.stage_view() {
            return;
        }
        match m {
            BarMsg::Badge => self.bar_badge(keymap, out),
            BarMsg::Fire => {
                if matches!(self.overlay, Overlay::Bar(_)) {
                    self.overlay = Overlay::None;
                }
                if self.stim_keys() == StimKeys::Armed {
                    self.enter_key(out);
                }
            }
            BarMsg::Type(f) => self.bar_type(f),
            BarMsg::Lock => {
                if matches!(self.overlay, Overlay::Bar(_)) {
                    self.overlay = Overlay::None;
                }
                self.toggle_sine_lock(out);
            }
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
            BarMsg::MenuHover(i) => {
                if let Overlay::Bar(BarEdit::Menu { index, .. }) = &mut self.overlay {
                    *index = i;
                }
            }
            BarMsg::Level(db) => self.step_level_unlocked(f64::from(db), out),
            BarMsg::Wheel(f, steps) => self.bar_wheel(f, steps, out),
            BarMsg::Leave => {
                if matches!(self.overlay, Overlay::Bar(_)) {
                    self.overlay = Overlay::None;
                }
            }
            BarMsg::Chip(key) => {
                if matches!(self.overlay, Overlay::Bar(_)) {
                    self.overlay = Overlay::None;
                }
                self.chip_clicked(key);
            }
            BarMsg::ChipStop(key) => self.chip_stop(key, out),
        }
    }

    /// The outputs menu's rows: an output another generator plays on is greyed, its
    /// owner named.
    pub fn bar_output_rows(&self) -> Vec<ac2_scene::stim_bar::OutputRow> {
        let labels = self
            .daemon()
            .map(|d| d.outputs.as_slice())
            .unwrap_or_default();
        let owned = self.owned_outputs();
        let owned: Vec<(u16, Option<&str>)> =
            owned.iter().map(|(o, n)| (*o, n.as_deref())).collect();
        ac2_scene::stim_bar::output_rows(
            &self.bar_outputs(),
            labels,
            &self.rig.stimulus.outputs,
            self.bar_connected(),
            &owned,
        )
    }

    /// The levels of the run the bar shows when it plays a list of them: a level-steps run
    /// set up, or a sweep of several levels set up or on its view.
    pub(super) fn bar_levels(&self) -> Option<Vec<Dbfs>> {
        if let Some(p) = &self.rig.steps_run.plan {
            return Some(p.config.levels.clone());
        }
        if let Some((m, ..)) = self.idle_run()
            && let MeasKind::LevelSteps { config } = &m.config.kind
        {
            return Some(config.levels.clone());
        }
        let c = match &self.rig.sweep.plan {
            Some(p) => &p.config,
            None => match &self
                .sweep_view()
                .then(|| self.sweep_meas())
                .flatten()?
                .config
                .kind
            {
                MeasKind::Sweep { config } => config,
                _ => return None,
            },
        };
        (c.levels.len() > 1).then(|| c.levels.clone())
    }

    /// Why the bar's settings cannot change now; `None` when they can. `outputs`: the
    /// outputs menu, which needs a stream to list.
    pub fn bar_locked(&self, outputs: bool) -> Option<Locked> {
        let run = self.rig.sweep.run.is_some()
            || self.rig.dynamics_run.run.is_some()
            || self.rig.steps_run.run.is_some()
            || self.daemon().is_some_and(|s| {
                s.sweep.as_ref().is_some_and(|r| r.active())
                    || s.dynamics.as_ref().is_some_and(|r| r.active())
                    || s.level_steps.as_ref().is_some_and(|r| r.active())
            });
        if !self.connected() || self.daemon().is_none() {
            Some(Locked::NotConnected)
        } else if run
            // Enter sent the sweep's run: it plays what it was fired with, never a change
            // made before the daemon has answered.
            || (self.rig.sweep.plan.is_some()
                && matches!(
                    self.rig.stimulus.phase,
                    StimPhase::FireRequested | StimPhase::Firing
                ))
        {
            Some(Locked::Run)
        } else if self.rig.dynamics_run.plan.is_some() {
            // The run plays its bursts at their levels on its outputs, whatever the bar says.
            Some(Locked::Bursts)
        } else if !outputs && self.bar_levels().is_some() {
            // The run plays its list of levels: one level typed here would change nothing.
            Some(Locked::Levels)
        } else if self.idle_run().is_some()
            || (self.sweep_view() && self.rig.stimulus.phase == StimPhase::Idle)
        {
            Some(Locked::Sweep)
        } else if outputs && self.open_stream().is_none() {
            Some(Locked::NoStream)
        } else {
            None
        }
    }

    /// Why a signal, its frequency, band or period cannot change now: the bar's locks, or a
    /// sweep or dynamics run set up, which plays its own signal until the set-up ends.
    pub(super) fn signal_locked(&self) -> Option<Locked> {
        self.bar_locked(false)
            .or(self.run_planned().then_some(Locked::Plan))
    }

    /// A level step from a key, a button or the wheel: refused, in words, whenever the bar
    /// shows a level that is not the generator's to change (the sweep measurement's,
    /// another client's, a run's) or the max level is not known.
    pub(super) fn step_level_unlocked(&mut self, db: f64, out: &mut Vec<Request>) {
        if let Some(why) = self.bar_locked(false) {
            self.warn(why.text());
            return;
        }
        self.step_level(db, out);
    }

    /// The badge clicked: what Space does now (arm, disarm, stop). It never fires, so a
    /// double click cannot arm and play; [`BarMsg::Fire`] does that.
    fn bar_badge(&mut self, keymap: &Keymap, out: &mut Vec<Request>) {
        if matches!(self.overlay, Overlay::Bar(_)) {
            self.overlay = Overlay::None;
        }
        match self.stim_keys() {
            StimKeys::Off | StimKeys::Armed | StimKeys::Playing => self.space_key(keymap, out),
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
        let why = if field == BarField::Level {
            self.bar_locked(false)
        } else {
            self.signal_locked()
        }
        .or((!fits).then_some(Locked::Nothing));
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
        let why = match menu {
            BarMenu::Outputs => self.bar_locked(true),
            BarMenu::Signal => self.signal_locked(),
        };
        if let Some(why) = why {
            self.warn(why.text());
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

    /// What the open stream connected at open, on a backend whose outputs are graph ports
    /// (JACK): the outputs menu notes each output by it. `None` elsewhere: every output is
    /// a device channel.
    pub fn bar_connected(&self) -> Option<ac2_scene::stim_bar::Connected<'_>> {
        let o = self.open_stream()?;
        (o.backend == ac2_proto::model::BackendKind::Jack).then(|| ac2_scene::stim_bar::Connected {
            stimulus: &o.config.stimulus_outputs,
            loopback: o.config.loopback.as_ref().map(|l| l.output),
        })
    }

    /// A signal picked from the menu: the sine, the period and the band as they were last
    /// set go with it.
    fn bar_signal(&mut self, kind: SignalKind, out: &mut Vec<Request>) {
        if let Some(why) = self.signal_locked() {
            self.warn(why.text());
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
        // Outputs are owned, never summed: another generator's row is greyed and does
        // nothing.
        if !self.rig.stimulus.outputs.contains(&c)
            && self.owned_outputs().iter().any(|(o, _)| *o == c)
        {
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
        self.rig.stimulus.outputs = ticked;
        // A sweep armed plays its measurement's outputs, which its run then keeps; the
        // device remembers the generator's, once the daemon has them when it is armed.
        if !self.stimulus_sent() {
            self.remember_outputs();
        }
        self.resend_stimulus(out);
    }

    /// The wheel over a field: a sine a third octave per step, a period doubled or halved,
    /// the level a decibel.
    fn bar_wheel(&mut self, field: BarField, steps: i32, out: &mut Vec<Request>) {
        if steps == 0 {
            return;
        }
        if field == BarField::Level {
            // A trackpad fling sends many rows over many frames: up, the level rises at most
            // a decibel per WHEEL_RAISE_S, so a sounding signal never runs away; down is
            // always safe.
            if steps < 0 {
                self.step_level_unlocked(f64::from(steps), out);
                return;
            }
            let now = self.now_s;
            if self
                .rig
                .stimulus
                .wheel_raised_at
                .is_some_and(|t| now - t < WHEEL_RAISE_S)
            {
                return;
            }
            self.rig.stimulus.wheel_raised_at = Some(now);
            self.step_level_unlocked(1.0, out);
            return;
        }
        if let Some(why) = self.signal_locked() {
            self.warn(why.text());
            return;
        }
        let rate = self.open_stream().map(|o| o.sample_rate_hz);
        let s = &self.rig.stimulus;
        match field {
            BarField::Level => {}
            BarField::Freq if s.generator == SignalKind::Sine => {
                let hz = ac2_scene::stim_bar::step_third_octave(s.sine.freq.0, steps, rate);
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
        // A lock that came while the field was open (another client's stimulus, a lease
        // from elsewhere, a run): what was typed is for settings no longer this field's.
        let locked = if field == BarField::Level {
            self.bar_locked(false)
        } else {
            self.signal_locked()
        };
        if let Some(why) = locked {
            self.overlay = Overlay::None;
            self.warn(why.text());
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
            BarField::Band => ac2_scene::stim_bar::parse_band(&text, rate).map(|band| {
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

    /// The level and signal of the rig shown, kept for its next run: at once while nothing
    /// is armed; while armed or playing once the daemon's state shows the change taken
    /// ([`Self::follow_mirror_settings`]), so a refused one is never kept.
    pub(super) fn remember_stimulus(&mut self) {
        if !self.stimulus_sent() {
            self.store_stimulus_prefs();
        }
    }

    /// The level and signal kept as they are now. A sweep or dynamics run set up borrows
    /// the stimulus with its measurement's settings: those stay its own.
    pub(super) fn store_stimulus_prefs(&mut self) {
        if self.run_planned() {
            return;
        }
        // Showing a measurement's stored stimulus, the settings are its: an edit at idle is
        // stored with it, never in the rig's own.
        if self.stim_bound_edit() {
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
        if self.daemon().is_none() {
            return;
        }
        // Only an idle stimulus takes a rig's remembered settings: an armed one plays what
        // it was armed with.
        if self.rig.stimulus.phase == StimPhase::Idle
            && self.rig.stimulus.remembered_for != Some(self.rig.id)
        {
            self.rig.stimulus.remembered_for = Some(self.rig.id);
            // A rig with nothing remembered starts from the defaults, never from what the
            // rig shown before had.
            let stored = self.prefs.stimulus.get(&self.rig.id).copied();
            let p = stored.unwrap_or_default();
            let s = &mut self.rig.stimulus;
            // A run set up keeps its level; the generator's own waits for it to end.
            match &mut s.own {
                Some((l, _)) => *l = p.level,
                None => s.level = p.level,
            }
            s.level_set = stored.is_some() && p.level != ac2_scene::stim_bar::DEFAULT_LEVEL;
            s.generator = p.signal;
            s.sine = p.sine;
            s.period = p.period;
            s.band = p.band;
            s.checked_rate = None;
            s.rate_warned = None;
            self.sync_generator_signal();
        }
        self.clamp_stim_level();
        self.follow_stim_rate();
    }

    /// The level brought down to the rig's max level, in any phase: a max lowered while
    /// armed, playing or borrowed by a run never leaves a level above it for the next arm.
    pub(super) fn clamp_stim_level(&mut self) {
        let Some(c) = self.ceiling() else {
            return;
        };
        let top = c.0.min(0.0);
        // A sweep's level the max lowered, the max raised again over it: the sweep's own
        // level is back and Enter plays it.
        if self.rig.stimulus.clamped
            && let Some(p) = &self.rig.sweep.plan
            && p.config.top_level().0 <= top
        {
            self.rig.stimulus.level = p.config.top_level();
            self.rig.stimulus.clamped = false;
        }
        // The rig's own, set aside while a measurement's are shown, comes down and is
        // remembered so: a max raised later never brings back a level above it.
        let s = &mut self.rig.stimulus;
        if let Some(o) = &mut s.stash
            && o.lower_to(top)
        {
            let p = o.prefs();
            if self.prefs.stimulus.get(&self.rig.id) != Some(&p) {
                self.prefs.stimulus.insert(self.rig.id, p);
                self.prefs_dirty = true;
            }
        }
        let s = &mut self.rig.stimulus;
        // A measurement's stored level is never lowered under the operator: the arm refuses
        // it ([`Self::stored_misfit`]). A sweep or dynamics run set up meanwhile plays its own
        // level, which comes down as on any rig; the measurement's waits aside, as stored.
        let meas = s.meas_owned();
        if meas && s.own.is_none() {
            return;
        }
        let lowered = s.level.0 > top;
        if lowered {
            s.level = Dbfs(top);
            // A run's level lowered by the max, not by the operator: its run is refused
            // rather than stored at a level nobody chose.
            s.clamped = s.own.is_some();
        }
        if !meas
            && let Some((l, _)) = &mut s.own
            && l.0 > top
        {
            *l = Dbfs(top);
        }
        // The generator's own level as the bar now shows it is what the rig remembers, so
        // a max raised later never brings back a level above what was last seen.
        if lowered && s.own.is_none() && s.phase == StimPhase::Idle {
            self.remember_stimulus();
        }
    }

    /// Once a stream is open, the sine and the band checked against its rate: a value set
    /// with no stream open, or remembered from another rate, that the rate cannot carry
    /// falls back (the sine to 1 kHz, the band to full) and says so once.
    fn follow_stim_rate(&mut self) {
        // A measurement's stored stimulus is never refitted: the arm refuses a misfit. The
        // rig's own are checked once they are shown again.
        if self.rig.stimulus.meas_owned() {
            return;
        }
        let rate = self.open_stream().map(|o| o.sample_rate_hz);
        if self.rig.stimulus.checked_rate == rate {
            return;
        }
        let Some(r) = rate else {
            self.rig.stimulus.checked_rate = None;
            return;
        };
        let half = f64::from(r) / 2.0;
        let s = &self.rig.stimulus;
        let band_misfits = s.band.is_some_and(|b| {
            [b.highpass, b.lowpass]
                .into_iter()
                .flatten()
                .any(|c| !ac2_scene::stim_bar::band_fits(c, r))
        });
        if s.sine.freq.0 < half && !band_misfits {
            self.rig.stimulus.checked_rate = rate;
            return;
        }
        // Armed or playing, the generator is never changed under the operator: said once,
        // applied once it is idle (the check runs again then).
        if s.phase != StimPhase::Idle {
            if s.rate_warned != Some(r) {
                self.rig.stimulus.rate_warned = Some(r);
                self.warn(ac2_scene::stim_bar::refit_later(r));
            }
            return;
        }
        self.rig.stimulus.checked_rate = rate;
        self.rig.stimulus.rate_warned = None;
        let s = &mut self.rig.stimulus;
        let mut said = Vec::new();
        if s.sine.freq.0 >= half {
            let was = s.sine.freq;
            s.sine.freq = ac2_scene::stimulus::DEFAULT_SINE.freq;
            said.push(ac2_scene::stim_bar::sine_refit(was, s.sine.freq, r));
        }
        if band_misfits {
            s.band = None;
            said.push(ac2_scene::stim_bar::band_refit(r));
        }
        if !said.is_empty() {
            self.sync_generator_signal();
            self.remember_stimulus();
            for w in said {
                self.warn(w);
            }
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
        // The shown generator armed or sounding: what the daemon plays, which is the truth
        // once it has it. This client's own: the daemon's newest state known, by revision,
        // since a reply may be newer than the mirror. A measurement's live generator plays
        // its stored stimulus, which the bar shows as stored (and stores as edited).
        let shown = st.rig.due.gens.shown;
        let mirrored = st.shown_gen_state().and_then(|m| {
            let key = m.key;
            let newest = st
                .rig
                .due
                .lease
                .newest
                .as_ref()
                .filter(|n| shown == crate::conn::GenRef::Own && n.rev > g.map_or(n.rev, |g| g.rev))
                .and_then(|n| n.gen_of(key));
            let m = newest.unwrap_or(m);
            let own = shown == crate::conn::GenRef::Own;
            (own || matches!(m.kind, ac2_proto::model::GenKind::Run { .. }))
                .then(|| gen_mirror::Mirrored::of(m, d))
                .flatten()
        });
        let sweep_meas = st.sweep_meas().and_then(|m| match &m.config.kind {
            ac2_proto::model::MeasKind::Sweep { config } => Some((m.config.name.as_str(), config)),
            _ => None,
        });
        let idle = s.phase == StimPhase::Idle && mirrored.is_none();
        let sweep_idle = st.sweep_view() && idle;
        let run_idle = st.idle_run().filter(|_| idle);
        // Another client's stimulus in the mirror (a take-over on its way) is never shown
        // under this app's sweep: the held state shows it instead.
        let sweep_plan = st.rig.sweep.plan.as_ref();
        let (plays, level, outputs) = if g.is_some_and(gen_mirror::detection_only) {
            // The burst plays at the detection's level on its output, which the generator
            // state does not carry: the bar names it and shows no settings.
            (Plays::Detection, s.level, Vec::new())
        } else if let Some(p) = sweep_plan {
            let plays = Plays::Sweep {
                name: &p.name,
                sweep: p.config.sweep,
                repeats: p.config.repeats,
            };
            // What will play: this app's own, which a level or outputs changed while armed
            // have become, stored with the measurement when the run fires.
            (plays, s.level, s.outputs.clone())
        } else if let Some(m) = &mirrored {
            // A run's sweep is known only from the sweep run playing it; without one the
            // bar names no measurement, since this app's own may not be the one playing.
            let playing = d
                .and_then(|d| d.sweep.as_ref())
                .filter(|r| matches!(r.status, ac2_proto::model::SweepStatus::Playing { .. }));
            let plays = match (m.signal, playing) {
                (Some((signal, band)), _) => Plays::Generator { signal, band },
                (None, Some(r)) => Plays::Sweep {
                    name: st
                        .meas(r.meas)
                        .map_or(r.name.as_str(), |m| m.config.name.as_str()),
                    sweep: r.sweep,
                    repeats: r.repeats,
                },
                (None, None) => Plays::Run,
            };
            (plays, m.level, m.outputs.clone())
        } else if st.rig.dynamics_run.plan.is_some() || st.rig.steps_run.plan.is_some() {
            // Arming a dynamics or level-steps run, before the daemon says what it plays: the run's carrier
            // at its loudest burst, as set up, not the operator's generator.
            let plays = Plays::Generator {
                signal: s.signal,
                band: None,
            };
            (plays, s.level, s.outputs.clone())
        } else if sweep_idle {
            match sweep_meas {
                Some((name, c)) => (
                    Plays::Sweep {
                        name,
                        sweep: c.sweep,
                        repeats: c.repeats,
                    },
                    c.top_level(),
                    c.outputs.clone(),
                ),
                None => (Plays::NoSweep, s.level, s.outputs.clone()),
            }
        } else if let Some((_, signal, level, outputs)) = run_idle {
            let band = None;
            (Plays::Generator { signal, band }, level, outputs.to_vec())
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
        let others = st.other_gens();
        // A sine the generator plays or would: its lock, read from the daemon. A dynamics
        // run's carrier is played as typed, its own.
        let lock = match plays {
            Plays::Generator {
                signal: Signal::Sine { freq, on_bin },
                ..
            } if st.rig.dynamics_run.plan.is_none()
                && st.rig.steps_run.plan.is_none()
                && run_idle.is_none() =>
            {
                Some(st.sine_lock(freq, on_bin))
            }
            _ => None,
        };
        let rig = st.many_rigs().then(|| st.rig_name(st.active()));
        let levels = st
            .bar_levels()
            .map(|l| ac2_scene::stim_bar::levels_text(&l));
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
            keys: st.stim_keys(),
            next: next.as_ref().map(|(l, s)| (l.as_str(), s.as_str())),
            running_s: s.sounding_since.map(|t| (st.now_s - t).max(0.0)),
            run: progress
                .as_ref()
                .map(|p| (p.step.as_str(), p.remaining.as_deref())),
            run_stop: st.run_stop(),
            elsewhere: &elsewhere,
            others: &others,
            stop_key: &stop_key,
            window: st.window_over_panes(),
            meas_idle: sweep_idle || run_idle.is_some(),
            plan: st.run_planned() || run_idle.is_some(),
            run_levels: st.rig.dynamics_run.plan.is_some(),
            levels: levels.as_deref(),
            lock: lock.as_ref(),
            typing,
            signal_key: &self.global_key(CommandId::StimulusSignal),
            level_key: &self.global_key(CommandId::StimulusLevel),
            // A run set up or the sweep view's measurement: the bar shows none of a live
            // measurement's settings.
            source: if let Some((m, ..)) = run_idle {
                ac2_scene::stim_bar::BarSource::Meas(&m.config.name)
            } else if sweep_plan.is_some()
                || st.rig.dynamics_run.plan.is_some()
                || st.rig.steps_run.plan.is_some()
                || sweep_idle
            {
                ac2_scene::stim_bar::BarSource::Rig
            } else {
                st.stim_source()
            },
        })
    }

    /// The first key of a global command, as the bar shows it.
    fn global_key(&self, c: CommandId) -> String {
        self.keys
            .chords(c, crate::keys::Scope::Global)
            .first()
            .map_or_else(|| ac2_scene::stim_bar::NO_KEY.into(), |k| k.label())
    }
}
