//! A live measurement's own stimulus in the bar. While nothing is armed the bar shows (and
//! edits, by `meas.update`) the stored stimulus of the focused pane's measurement, else of
//! the selected one; the rig's own settings are set aside meanwhile and come back untouched.
//! A measurement that keeps none shows and edits the rig's own settings as if none were
//! focused: they are stored with it once an arm of them is taken. Armed or playing, the bar
//! stays with the measurement it was armed from: focus, selection, view and another
//! client's edit of it change neither the bar nor the generator, and a change the daemon
//! takes is stored with it.

use ac2_proto::model::{MeasStimulus, StimSignal};

use super::*;

/// The measurement whose stimulus the bar shows.
#[derive(Clone, Debug, PartialEq)]
pub struct StimSource {
    pub meas: MeasId,
    pub name: String,
    /// Its stimulus as this app last read or stored it; `None`: none yet, and the bar shows
    /// the rig's own settings.
    pub loaded: Option<MeasStimulus>,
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
    pub(super) fn lower_to(&mut self, top: f64) {
        if self.level.0 > top {
            self.level = Dbfs(top);
        }
    }
}

impl Stimulus {
    fn own_now(&self) -> OwnStimulus {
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

    /// `st` as the bar's settings. A sine keeps whether it goes onto a bin: that is how
    /// this app plays it, not what the measurement stores.
    fn load(&mut self, st: &MeasStimulus) {
        self.level = st.level;
        self.outputs.clone_from(&st.outputs);
        match st.signal {
            StimSignal::Pink => self.generator = SignalKind::Pink,
            StimSignal::White => self.generator = SignalKind::White,
            StimSignal::PeriodicPink { period } => {
                self.generator = SignalKind::PeriodicPink;
                if let Ok(p) = u32::try_from(period.0) {
                    self.period = p;
                }
            }
            StimSignal::Sine { freq } => {
                self.generator = SignalKind::Sine;
                self.sine.freq = freq;
            }
        }
        if st.signal.noise() {
            self.band = st.band;
        }
    }

    /// The bar's settings as a measurement stores them: a sine at its typed frequency.
    pub fn as_meas(&self) -> Option<MeasStimulus> {
        let signal = StimSignal::of(self.choice().played(None))?;
        Some(MeasStimulus {
            signal,
            level: self.level,
            band: self.band.filter(|_| signal.noise()),
            outputs: self.outputs.clone(),
        })
    }

    /// The bar's settings are a measurement's stored stimulus, the rig's own set aside:
    /// edits are the measurement's, and nothing lowers or refits them.
    pub(super) fn meas_owned(&self) -> bool {
        self.bound.is_some() && self.stash.is_some()
    }
}

impl AppState {
    /// The measurement the bar follows at idle: the focused pane's when it keeps a
    /// stimulus, else the selected one's.
    fn stim_target(&self) -> Option<&Measurement> {
        let takes = |m: &&Measurement| m.config.kind.takes_stimulus();
        self.pane_meas(self.layout.focus)
            .filter(takes)
            .or_else(|| self.selected_meas().filter(takes))
    }

    /// The bar follows the focused or selected measurement: nothing armed, on its way or
    /// stopping, no sweep or dynamics set up or running, neither of their views, and the
    /// rig's own settings read.
    fn stim_follows(&self) -> bool {
        let s = &self.rig.stimulus;
        s.phase == StimPhase::Idle
            && !s.stopped_unmirrored
            && s.own.is_none()
            && self.rig.sweep.plan.is_none()
            && self.rig.dynamics_run.plan.is_none()
            && self.rig.sweep.run.is_none()
            && self.rig.dynamics_run.run.is_none()
            && !self.sweep_view()
            && self.layout.focus_kind() != PaneKind::Dynamics
            && s.remembered_for == Some(self.rig.id)
    }

    /// Armed or playing from a measurement that is still there: what the daemon took to
    /// store with it, once it differs from what it holds. The arm's settings once it is
    /// taken, whatever change follows on its way; a change once nothing is on its way.
    fn live_store(&mut self) -> Option<MeasStimulus> {
        let s = &self.rig.stimulus;
        let live = matches!(s.phase, StimPhase::Armed | StimPhase::Firing)
            && s.arms_due == 0
            && s.own.is_none()
            && self.rig.sweep.plan.is_none()
            && self.rig.dynamics_run.plan.is_none();
        if !live {
            return None;
        }
        let loaded = s
            .bound
            .as_ref()
            .filter(|b| self.meas(b.meas).is_some())?
            .loaded
            .clone();
        let taken = match self.rig.stimulus.arm_store.take() {
            Some(a) => Some(a),
            None if self.rig.due.lease.sets_in_flight == 0 => self.rig.stimulus.as_meas(),
            None => None,
        }?;
        (Some(&taken) != loaded.as_ref()).then_some(taken)
    }

    /// `st` stored with the measurement the bar shows.
    fn store_with_meas(&mut self, st: MeasStimulus, out: &mut Vec<Request>) {
        let Some(b) = self.rig.stimulus.bound.as_ref() else {
            return;
        };
        if b.loaded.as_ref() == Some(&st) {
            return;
        }
        let (meas, name) = (b.meas, b.name.clone());
        let Some(cmd) = self.meas_stimulus_update(meas, st.clone()) else {
            return;
        };
        if let Some(b) = &mut self.rig.stimulus.bound {
            b.loaded = Some(st);
        }
        self.call(out, cmd, ac2_scene::stim_bar::stored_with(&name));
    }

    /// Space at idle: what it arms is stored with the measurement shown once the arm is
    /// taken.
    pub(super) fn store_on_arm(&mut self) {
        let s = &mut self.rig.stimulus;
        s.arm_store = s.bound.as_ref().and(s.as_meas());
    }

    /// After every message: an edit or an accepted arm stored with the measurement; at idle
    /// the bar moved to the measurement now focused or selected, or back to the rig's own.
    pub(super) fn follow_stim_meas(&mut self, out: &mut Vec<Request>) {
        if let Some(st) = self.live_store() {
            self.store_with_meas(st, out);
            return;
        }
        if !self.stim_follows() {
            return;
        }
        self.rig.stimulus.arm_store = None;
        // The edit chain reads what is stored only once this message's requests go: the
        // measurement is followed again from the next one.
        if std::mem::take(&mut self.rig.stimulus.write_due) {
            if let Some(st) = self.rig.stimulus.as_meas() {
                self.store_with_meas(st, out);
            }
            return;
        }
        // The measurement's settings as this app's own edits of them make them, while they
        // are shown; another's as the daemon holds them, so a store still on its way (or
        // refused) never moves the bar.
        let owned = self.rig.stimulus.meas_owned();
        let shown = self.rig.stimulus.bound.as_ref().map(|b| b.meas);
        let target = self.stim_target().map(|m| {
            let st = if owned && shown == Some(m.id) {
                m.config.stimulus.clone()
            } else {
                self.rig
                    .mirrored_meas(m.id)
                    .and_then(|x| x.config.stimulus.clone())
            };
            (m.id, m.config.name.clone(), st)
        });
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
            Some((meas, name, st)) => {
                if let Some(b) = &mut s.bound
                    && b.meas == meas
                    && b.loaded == st
                {
                    b.name.clone_from(&name);
                    if st.is_none() || s.stash.is_some() {
                        return;
                    }
                }
                match &st {
                    Some(x) => {
                        if s.stash.is_none() {
                            s.stash = Some(s.own_now());
                        }
                        s.load(x);
                    }
                    None => {
                        if let Some(o) = s.stash.take() {
                            s.put_own(&o);
                        }
                    }
                }
                s.bound = Some(StimSource {
                    meas,
                    name,
                    loaded: st,
                });
            }
        }
        self.sync_generator_signal();
    }

    /// Space on a measurement whose stored stimulus the rig cannot play as stored (its level
    /// above the max level in force, a sine or band past half the stream's rate): refused,
    /// never changed under the operator.
    pub(super) fn stored_misfit(&mut self) -> bool {
        let s = &self.rig.stimulus;
        let Some(b) = s.bound.as_ref().filter(|_| s.meas_owned()) else {
            return false;
        };
        let name = b.name.clone();
        if let Some(c) = self.ceiling()
            && s.level.0 > c.0
        {
            let why = ac2_scene::stim_bar::stored_above_max(&name, s.level, c);
            self.warn(why);
            return true;
        }
        let Some(r) = self.open_stream().map(|o| o.sample_rate_hz) else {
            return false;
        };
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

    /// An edit of the bar's settings while a measurement's are shown: stored with it at
    /// idle (once the message is handled), armed or playing once the daemon takes it; the
    /// rig's own remembered settings stay as they are.
    pub(super) fn stim_bound_edit(&mut self) -> bool {
        let s = &mut self.rig.stimulus;
        if !s.meas_owned() {
            return false;
        }
        if s.phase == StimPhase::Idle {
            s.write_due = true;
        }
        true
    }

    /// The source the bar names.
    pub(super) fn stim_source(&self) -> ac2_scene::stim_bar::BarSource<'_> {
        use ac2_scene::stim_bar::BarSource;
        let s = &self.rig.stimulus;
        let Some(b) = &s.bound else {
            return BarSource::Rig;
        };
        if self.meas(b.meas).is_none() {
            BarSource::Gone(&b.name)
        } else if !s.meas_owned() {
            BarSource::Unset(&b.name)
        } else {
            BarSource::Meas(&b.name)
        }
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
