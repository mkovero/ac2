//! A live measurement's own stimulus in the bar. The bar shows (and edits, by `meas.update`,
//! which the daemon applies to the measurement's generator armed or playing) the stored
//! stimulus of the measurement marked in the list (the focused pane's), whatever plays;
//! the rig's own settings are set aside meanwhile and come back untouched. A measurement
//! that keeps none shows the defaults for new measurements ([`super::stim_defaults`]): its
//! first edit, or its arm, stores them with it, and the defaults stay as they are.

use ac2_proto::model::{GeneratorSettings, NoiseColour, StimSignal, StimSpec};

use super::*;

/// The measurement whose stimulus the bar shows.
#[derive(Clone, Debug, PartialEq)]
pub struct StimSource {
    pub meas: MeasId,
    /// Its stimulus as this app last read or stored it; `None`: none yet, and the bar shows
    /// the defaults.
    pub loaded: Option<StimSpec>,
}

/// The rig's own settings (its `ui.toml`), set aside while a measurement's are shown.
#[derive(Clone, Debug, PartialEq)]
pub struct OwnStimulus {
    level: Dbfs,
    generator: SignalKind,
    sine: SineSetting,
    period: u32,
    band: Option<ac2_proto::model::BandLimit>,
    outputs: Vec<u16>,
}

impl OwnStimulus {
    /// `p` on `outputs`.
    pub(super) fn of(p: crate::prefs::StimPrefs, outputs: Vec<u16>) -> Self {
        Self {
            level: p.level,
            generator: p.signal,
            sine: p.sine,
            period: p.period,
            band: p.band,
            outputs,
        }
    }

    /// The level brought down to `top`: says whether it was above.
    pub(super) fn lower_to(&mut self, top: f64) -> bool {
        let above = self.level.0 > top;
        if above {
            self.level = Dbfs(top);
        }
        above
    }

    /// As the rig remembers them.
    pub(super) fn prefs(&self) -> crate::prefs::StimPrefs {
        crate::prefs::StimPrefs {
            level: self.level,
            signal: self.generator,
            sine: self.sine,
            period: self.period,
            band: self.band,
        }
    }
}

impl Stimulus {
    pub(super) fn own_now(&self) -> OwnStimulus {
        OwnStimulus {
            level: self.level,
            generator: self.generator,
            sine: self.sine,
            period: self.period,
            band: self.band,
            outputs: self.outputs.clone(),
        }
    }

    fn put_own(&mut self, o: &OwnStimulus) {
        self.level = o.level;
        self.generator = o.generator;
        self.sine = o.sine;
        self.period = o.period;
        self.band = o.band;
        self.outputs.clone_from(&o.outputs);
    }

    /// `st` as the bar's settings. The bar has no trims: they stay with the measurement
    /// ([`StimSource::loaded`]) and go back with every store of the bar's settings.
    fn load(&mut self, st: &StimSpec) {
        self.level = st.signal.level();
        self.outputs = st.outputs();
        match st.signal {
            StimSignal::Noise { colour, band, .. } => {
                match colour {
                    NoiseColour::Pink => self.generator = SignalKind::Pink,
                    NoiseColour::White => self.generator = SignalKind::White,
                    NoiseColour::PeriodicPink { period } => {
                        self.generator = SignalKind::PeriodicPink;
                        if let Ok(p) = u32::try_from(period.0) {
                            self.period = p;
                        }
                    }
                }
                self.band = band;
            }
            StimSignal::Sine { freq, on_bin, .. } => {
                self.generator = SignalKind::Sine;
                self.sine = SineSetting { freq, on_bin };
            }
        }
    }

    /// `st` as the bar's fields hold it once loaded ([`Self::load`]), as a measurement
    /// stores it: a period the field cannot take left as it is.
    fn as_loaded(&self, st: &StimSpec) -> StimSpec {
        let mut st = st.clone();
        if let StimSignal::Noise {
            colour: NoiseColour::PeriodicPink { period },
            ..
        } = &mut st.signal
            && u32::try_from(period.0).is_err()
        {
            *period = ac2_proto::units::Samples(i64::from(self.period));
        }
        st
    }

    /// The bar's settings as a measurement stores them: a sine at its typed frequency, with
    /// its bin lock; each output at the trim the measurement shown keeps for it (0 dB for
    /// one it does not play on).
    pub fn as_meas(&self) -> Option<StimSpec> {
        let mut spec = StimSpec::of(&GeneratorSettings {
            signal: self.choice().signal(),
            level: self.level,
            band: self.band,
            outputs: self.outputs.clone(),
        });
        let kept = self.bound.as_ref().and_then(|b| b.loaded.as_ref());
        for r in &mut spec.routes {
            if let Some(k) = kept.and_then(|k| k.routes.iter().find(|k| k.output == r.output)) {
                r.trim = k.trim;
            }
        }
        Some(spec)
    }

    /// The bar's settings are a measurement's (its stored stimulus, or the defaults it starts
    /// from), the rig's own set aside: edits are the measurement's, and nothing lowers or
    /// refits them.
    pub(super) fn meas_owned(&self) -> bool {
        self.bound.is_some() && self.stash.is_some()
    }
}

impl AppState {
    /// The measurement a live view's bar shows ([`Self::acted_meas`]), when it keeps a
    /// stimulus.
    pub(super) fn stim_target(&self) -> Option<&Measurement> {
        let takes = |m: &&Measurement| m.config.kind.takes_stimulus();
        self.acted_meas()
            .filter(takes)
            .or_else(|| self.selected_meas().filter(takes))
    }

    /// `st` stored with the measurement the bar shows.
    fn store_with_meas(&mut self, st: StimSpec, out: &mut Vec<Request>) {
        let Some(b) = self.rig.stimulus.bound.as_ref() else {
            return;
        };
        if b.loaded.as_ref() == Some(&st) {
            return;
        }
        let meas = b.meas;
        let Some(name) = self.meas(meas).map(|m| m.config.name.clone()) else {
            return;
        };
        let Some(cmd) = self.meas_stimulus_update(meas, st.clone()) else {
            return;
        };
        if let Some(b) = &mut self.rig.stimulus.bound {
            b.loaded = Some(st);
        }
        let what = ac2_scene::stim_bar::stored_with(&name);
        self.rig.stimulus.stores_sent.push(what.clone());
        self.call(out, cmd, what);
    }

    /// `what` answered: `true` when it was a store of the bar's settings (no longer due).
    pub(super) fn stim_store_answered(&mut self, what: &str) -> bool {
        let sent = &mut self.rig.stimulus.stores_sent;
        let at = sent.iter().position(|w| w == what);
        at.map(|i| sent.remove(i)).is_some()
    }

    /// After every message: an edit stored with the measurement; the bar moved to the
    /// measurement now focused or selected, or back to the rig's own; the keys to the
    /// generator it shows.
    pub(super) fn follow_stim_meas(&mut self, out: &mut Vec<Request>) {
        self.follow_bar_meas(out);
        self.follow_shown_gen();
        self.follow_daemon(out);
        self.arm_after_store(out);
    }

    /// `meas` keeps no stimulus at the daemon yet, and the first edit of the bar, stored
    /// with it, is not answered.
    pub(super) fn first_store_due(&self, meas: MeasId) -> bool {
        !self.rig.stimulus.stores_sent.is_empty()
            && (self.rig.mirrored_meas(meas)).is_some_and(|m| m.config.stimulus.is_none())
    }

    /// The arm that waited for the measurement's first store: sent once that is answered,
    /// dropped when it was refused or the bar has moved on.
    fn arm_after_store(&mut self, out: &mut Vec<Request>) {
        let Some(meas) = self.rig.stimulus.arm_waits else {
            return;
        };
        if self.first_store_due(meas) {
            return;
        }
        self.rig.stimulus.arm_waits = None;
        let s = &self.rig.stimulus;
        let kept = (s.bound.as_ref()).is_some_and(|b| b.meas == meas && b.loaded.is_some());
        if kept
            && self.connected()
            && s.phase == StimPhase::Idle
            && self.rig.due.gens.shown == crate::conn::GenRef::meas(meas)
            && !self.stored_misfit()
        {
            self.send_arm_meas(meas, None, out);
        }
    }

    fn follow_bar_meas(&mut self, out: &mut Vec<Request>) {
        let s = &self.rig.stimulus;
        // A run set up has the bar until it ends, and until the rig's own
        // are read there is nothing to set aside.
        if self.run_planned() || s.remembered_for != Some(self.rig.id) {
            return;
        }
        // The measurement's settings as this app's own edits of them make them while any
        // are on their way, whether it is shown now or was a moment ago: a key then steps
        // from what this app last stored, never from the mirror's older value. With none on
        // their way it is the mirror's, so a refused store never moves the bar.
        let target = self
            .bar_meas()
            .filter(|m| m.config.kind.takes_stimulus())
            .map(|m| (m.id, m.config.stimulus.clone()));
        // The edit chain reads what is stored only once this message's requests go: the
        // measurement is followed again from the next one.
        if std::mem::take(&mut self.rig.stimulus.write_due) {
            if let Some(st) = self.rig.stimulus.as_meas() {
                self.store_with_meas(st, out);
            }
            let b = self.rig.stimulus.bound.as_ref();
            if b.map(|b| b.meas) == target.as_ref().map(|t| t.0) {
                return;
            }
        }
        let fresh = self.default_stimulus();
        let s = &mut self.rig.stimulus;
        match target {
            None => {
                if s.bound.take().is_none() {
                    return;
                }
                if let Some(o) = s.stash.take() {
                    s.put_own(&o);
                }
            }
            Some((meas, st)) => {
                // The bar as the measurement holds it: a change the daemon answered only
                // once a stop was on its way was neither stored nor taken back, and must not
                // show under the measurement's name. Compared as the bar's fields carry it,
                // so a stored stimulus they cannot hold as stored (a sine's band, a period
                // no field takes) settles once loaded.
                let shows = s.stash.is_some()
                    && match &st {
                        Some(x) => s.as_meas().as_ref() == Some(&s.as_loaded(x)),
                        None => s.own_now() == fresh,
                    };
                if let Some(b) = &mut s.bound
                    && b.meas == meas
                    && b.loaded == st
                    && shows
                {
                    return;
                }
                if s.stash.is_none() {
                    s.stash = Some(s.own_now());
                }
                match &st {
                    Some(x) => s.load(x),
                    None => s.put_own(&fresh),
                }
                s.bound = Some(StimSource { meas, loaded: st });
            }
        }
        self.sync_generator_signal();
    }

    /// Space on a measurement whose stored stimulus the rig cannot play as stored (its level
    /// above the max level in force, an output the open stream does not have, a sine or band
    /// past half the stream's rate): refused, never changed under the operator.
    pub(super) fn stored_misfit(&mut self) -> bool {
        let s = &self.rig.stimulus;
        let Some(name) = self
            .bar_meas()
            .filter(|_| s.meas_owned())
            .map(|m| m.config.name.clone())
        else {
            return false;
        };
        if let Some(c) = self.ceiling()
            && s.level.0 > c.0
        {
            let why = ac2_scene::stim_bar::stored_above_max(&name, s.level, c);
            self.warn(why);
            return true;
        }
        let Some((r, n)) = self
            .open_stream()
            .map(|o| (o.sample_rate_hz, o.config.output_channels))
        else {
            return false;
        };
        let s = &self.rig.stimulus;
        if s.outputs.iter().any(|c| *c >= n) {
            self.warn(ac2_scene::stim_bar::stored_outputs_missing(&name, n));
            return true;
        }
        let s = &self.rig.stimulus;
        let sine = s.generator == SignalKind::Sine && s.sine.freq.0 >= f64::from(r) / 2.0;
        let band = s.generator.noise()
            && s.band.is_some_and(|b| {
                [b.highpass, b.lowpass]
                    .into_iter()
                    .flatten()
                    .any(|c| !ac2_scene::stim_bar::band_fits(c, r))
            });
        if sine || band {
            self.warn(ac2_scene::stim_bar::stored_misfits(&name, r));
            return true;
        }
        false
    }

    /// An edit of the bar's settings while a measurement's are shown: stored with it once
    /// the message is handled (the daemon applies it to its generator armed or playing);
    /// the rig's own remembered settings stay as they are.
    pub(super) fn stim_bound_edit(&mut self) -> bool {
        let s = &mut self.rig.stimulus;
        if !s.meas_owned() {
            return false;
        }
        s.write_due = true;
        true
    }

    /// Space on a measurement that keeps no stimulus: the bar's settings, the defaults, as
    /// its stimulus, stored before its generator arms; from then on its own.
    pub(super) fn store_before_arm(&mut self) -> Option<Command> {
        let b = self.rig.stimulus.bound.as_ref()?;
        if b.loaded.is_some() {
            return None;
        }
        let meas = b.meas;
        let st = self.rig.stimulus.as_meas()?;
        let cmd = self.meas_stimulus_update(meas, st.clone())?;
        if let Some(b) = &mut self.rig.stimulus.bound {
            b.loaded = Some(st);
        }
        Some(cmd)
    }

    /// The stimulus a new transfer measurement starts with when its reference is an own
    /// output: the defaults, on exactly that output, so its reference records what is
    /// played. `None` for any other: only the patch knows its output.
    pub(super) fn reference_stimulus(&self, kind: &MeasKind) -> Option<StimSpec> {
        let MeasKind::Transfer { config } = kind else {
            return None;
        };
        let n = ac2_proto::model::output_source(config.reference_input)?;
        let mut s = self.rig.stimulus.clone();
        s.put_own(&self.default_stimulus());
        // The trims are the measurement's the bar shows, not this one's.
        s.bound = None;
        s.outputs = vec![n];
        s.as_meas()
    }

    /// A new output device's remembered outputs while a measurement's stimulus is shown:
    /// the rig's own, set aside, take them; the measurement's stay as stored.
    pub(super) fn own_outputs_to(&mut self, outputs: Vec<u16>) -> bool {
        let s = &mut self.rig.stimulus;
        let Some(own) = &mut s.stash else {
            return false;
        };
        own.outputs = outputs;
        true
    }
}
