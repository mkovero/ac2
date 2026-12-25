//! The one rule of the stimulus bar under random sequences: what it names is what Space,
//! Enter and the stops act on, at the level, on the outputs and with the signal it shows.
//! The simulated daemon answers late, loses its link, restarts with new ids, and has another
//! client that arms, plays and stops too. Every sequence comes from a fixed seed; a failure
//! prints the steps that led to it.

use std::collections::VecDeque;

use super::*;
use crate::conn::GenRef;
use ac2_proto::model::{
    DynamicsPhase, DynamicsStatus, GenKey, GenKind, GenState, LeaseInfo, LevelStepsStatus, Route,
};

const SEEDS: u64 = 150;
const STEPS: usize = 120;

/// xorshift64*: the same sequence on every host.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        let v = self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33;
        (v % n as u64) as usize
    }

    fn of<X: Copy>(&mut self, list: &[X]) -> Option<X> {
        (!list.is_empty()).then(|| list[self.below(list.len())])
    }
}

/// What a generator plays, as the bar is to show it.
#[derive(Debug, PartialEq)]
struct Shown {
    signal: String,
    level: String,
    outputs: Vec<u16>,
}

struct Sim {
    s: State,
    incarnation: u64,
    linked: bool,
    /// Answers and mirrors on their way to the app, in the link's order.
    due: VecDeque<ConnEvent>,
    lease: Option<Rev>,
    next_trace: u32,
}

impl Sim {
    fn meas(&self, id: MeasId) -> Option<&Measurement> {
        self.s.measurements.iter().find(|m| m.id == id)
    }

    fn mirror(&self) -> ConnEvent {
        mirror_of(self.s.clone(), self.incarnation, Some("c1"))
    }

    /// The daemon committed a change of its generators.
    fn commit(&mut self) {
        self.s.generator.rev = gen_rev();
    }

    fn reply(&self) -> Box<Generator> {
        Box::new(self.s.generator.clone())
    }

    fn key(&mut self, r: GenRef) -> Option<GenKey> {
        match r {
            GenRef::Key(k) => Some(k),
            GenRef::Own => self.lease.map(|lease| GenKey::Adhoc { lease }),
        }
    }

    /// The link holds a lease from its first arm or fire on.
    fn hold(&mut self) -> Rev {
        if self.lease.is_none() {
            let lease = gen_rev();
            self.lease = Some(lease);
            self.s.generator.leases = vec![LeaseInfo {
                lease,
                client: ClientId("c1".into()),
                local: true,
            }];
        }
        self.lease.expect("held")
    }

    fn release(&mut self) {
        self.lease = None;
        self.s.generator.leases.clear();
        let g = &mut self.s.generator.generators;
        g.retain(|g| !matches!(g.key, GenKey::Adhoc { .. }));
    }

    fn put(&mut self, g: GenState) {
        let all = &mut self.s.generator.generators;
        all.retain(|x| x.key != g.key);
        all.push(g);
        self.commit();
    }

    /// Measurement `id`'s generator as its arm makes it; `None`: refused.
    fn armed(&self, id: MeasId) -> Option<GenState> {
        let m = self.meas(id)?;
        let (kind, outputs) = match &m.config.kind {
            MeasKind::Sweep { config: c } => (Some(c.top_level()), c.outputs.clone()),
            MeasKind::Dynamics { config: c } => (
                c.bursts.iter().copied().max_by(|a, b| a.0.total_cmp(&b.0)),
                c.outputs.clone(),
            ),
            MeasKind::LevelSteps { config: c } => (c.highest(), c.outputs.clone()),
            _ => {
                let st = m.config.stimulus.as_ref()?;
                (None, st.routes.iter().map(|r| r.output).collect())
            }
        };
        Some(GenState {
            key: GenKey::Meas { meas: id },
            kind: kind.map_or(GenKind::Live { spec: None }, |level| GenKind::Run { level }),
            outputs: outputs.into_iter().map(Route::unity).collect(),
            played: None,
            armed: true,
            firing: false,
            detached: None,
        })
    }

    /// A run of `meas` started by `owner`, its status playing.
    fn run(&mut self, meas: MeasId, owner: &str) -> Option<StimEvent> {
        let mut g = self.armed(meas)?;
        g.firing = true;
        let kind = self.meas(meas)?.config.kind.clone();
        let id = gen_rev().0 as u32;
        let owner = ClientId(owner.into());
        let e = match kind {
            MeasKind::Sweep { config } => {
                let mut r = sweep_run(SweepStatus::Playing {
                    level: 1,
                    repeat: 1,
                });
                (r.id, r.meas, r.owner) = (SweepId(id), meas, owner);
                r.levels = config.levels;
                self.s.sweep = Some(r.clone());
                StimEvent::SweepStarted(Box::new(r))
            }
            MeasKind::Dynamics { .. } => {
                let mut r = super::dynamics::run(DynamicsStatus::Playing {
                    step: 1,
                    steps: 4,
                    phase: DynamicsPhase::Burst,
                });
                r.id = ac2_proto::units::DynamicsId(id);
                (r.meas, r.owner) = (meas, owner);
                self.s.dynamics = Some(r.clone());
                StimEvent::DynamicsStarted(Box::new(r))
            }
            MeasKind::LevelSteps { .. } => {
                let mut r =
                    super::level_steps::run(LevelStepsStatus::Playing { step: 1, steps: 3 });
                r.id = ac2_proto::units::LevelStepsId(id);
                (r.meas, r.owner) = (meas, owner);
                self.s.level_steps = Some(r.clone());
                StimEvent::LevelStepsStarted(Box::new(r))
            }
            _ => return None,
        };
        self.put(g);
        Some(e)
    }

    /// Every run whose generator no longer plays ends: played out, with its trace, or
    /// stopped.
    fn end_runs(&mut self, done: bool) {
        let plays = |s: &State, meas: MeasId| {
            let g = s.generator.gen_of(GenKey::Meas { meas });
            g.is_some_and(|g| g.firing)
        };
        let id = self.next_trace;
        let stopped = || "stopped".to_owned();
        let mut made = None;
        if let Some(r) = self.s.sweep.clone()
            && r.active()
            && !plays(&self.s, r.meas)
        {
            made = Some((r.meas, sweep_meta(id)));
            self.s.sweep.as_mut().expect("run").status = if done {
                SweepStatus::Done {
                    traces: vec![TraceId(id)],
                }
            } else {
                SweepStatus::Failed {
                    reason: ac2_proto::model::SweepFailure::Stopped,
                    msg: stopped(),
                    traces: Vec::new(),
                }
            };
        }
        if let Some(r) = self.s.dynamics.clone()
            && r.active()
            && !plays(&self.s, r.meas)
        {
            made = Some((r.meas, super::dynamics::run_meta(id, id)));
            self.s.dynamics.as_mut().expect("run").status = if done {
                DynamicsStatus::Done { trace: TraceId(id) }
            } else {
                DynamicsStatus::Failed {
                    reason: ac2_proto::model::DynamicsFailure::Stopped,
                    msg: stopped(),
                }
            };
        }
        if let Some(r) = self.s.level_steps.clone()
            && r.active()
            && !plays(&self.s, r.meas)
        {
            made = Some((r.meas, super::level_steps::run_meta(id, id)));
            self.s.level_steps.as_mut().expect("run").status = if done {
                LevelStepsStatus::Done { trace: TraceId(id) }
            } else {
                LevelStepsStatus::Failed {
                    reason: ac2_proto::model::LevelStepsFailure::Stopped,
                    msg: stopped(),
                    trace: None,
                }
            };
        }
        if let Some((meas, mut t)) = made.filter(|_| done) {
            t.edit.owner = TraceOwner::Meas { meas };
            self.s.traces.push(t);
            self.next_trace += 1;
        }
    }

    fn stop(&mut self, key: Option<GenKey>, done: bool) {
        let g = &mut self.s.generator.generators;
        g.retain(|g| key.is_some_and(|k| g.key != k));
        self.end_runs(done);
        self.commit();
    }

    fn update(&mut self, meas: MeasId, config: MeasConfig) -> Option<Rev> {
        let rev = gen_rev();
        let m = self.s.measurements.iter_mut().find(|m| m.id == meas)?;
        m.config = config;
        m.edit_rev = rev;
        // The generator armed or playing follows its stored stimulus.
        let live = self.s.generator.gen_of(GenKey::Meas { meas }).cloned();
        if let (Some(old), Some(new)) = (live, self.armed(meas)) {
            self.put(GenState {
                firing: old.firing,
                ..new
            });
        }
        Some(rev)
    }

    fn say(&mut self, r: GenRef, ev: StimEvent) {
        self.due.push_back(ConnEvent::StimFor { r#gen: r, ev });
    }

    /// The daemon takes `r` and answers; the answer and its new state are on their way.
    fn take(&mut self, r: Request, link: u64) {
        let refused = |call| StimEvent::Failed {
            call,
            why: StimRefusal::Other,
            msg: "refused".into(),
        };
        match r {
            Request::StimArm {
                settings,
                meas,
                store,
            } => {
                if let Some(cmd) = store
                    && let Command::MeasUpdate { meas, config, .. } = *cmd
                {
                    self.update(meas, config);
                }
                let lease = self.hold();
                let (r, g) = match meas {
                    Some(id) => (GenRef::meas(id), self.armed(id)),
                    None => (
                        GenRef::Own,
                        Some(GenState {
                            key: GenKey::Adhoc { lease },
                            outputs: settings.outputs.iter().copied().map(Route::unity).collect(),
                            kind: GenKind::Live {
                                spec: Some(StimSpec::of(&settings)),
                            },
                            played: None,
                            armed: true,
                            firing: false,
                            detached: None,
                        }),
                    ),
                };
                match g {
                    Some(g) => {
                        self.put(g);
                        self.say(r, StimEvent::Armed(self.reply()));
                    }
                    None => self.say(r, refused(StimCall::Arm)),
                }
            }
            Request::StimSettings(settings) => {
                let key = self.key(GenRef::Own);
                let all = &mut self.s.generator.generators;
                match all.iter_mut().find(|g| Some(g.key) == key) {
                    Some(g) => {
                        g.outputs = settings.outputs.iter().copied().map(Route::unity).collect();
                        g.kind = GenKind::Live {
                            spec: Some(StimSpec::of(&settings)),
                        };
                        self.commit();
                        self.say(GenRef::Own, StimEvent::Set(self.reply()));
                    }
                    None => self.say(GenRef::Own, refused(StimCall::Set)),
                }
            }
            Request::StimFire(r) => {
                self.hold();
                let key = self.key(r);
                let all = &mut self.s.generator.generators;
                // A run plays by its own command alone.
                match all
                    .iter_mut()
                    .find(|g| Some(g.key) == key && matches!(g.kind, GenKind::Live { .. }))
                {
                    Some(g) => {
                        g.firing = true;
                        self.commit();
                        self.say(r, StimEvent::Fired(self.reply()));
                    }
                    None => self.say(r, refused(StimCall::Fire)),
                }
            }
            Request::StimStop => {
                self.release();
                self.stop(None, false);
                let e = StimEvent::Stopped(Some(self.reply()));
                self.due.push_back(ConnEvent::Stimulus(e));
            }
            Request::StimStopGen(r) => {
                if let Some(k) = self.key(r) {
                    self.stop(Some(k), false);
                }
                self.say(r, StimEvent::Stopped(Some(self.reply())));
            }
            Request::Sweep { meas, update, .. } => {
                if let Some(u) = update
                    && let Some(edit_rev) = self.update(meas, *u)
                {
                    self.say(
                        GenRef::meas(meas),
                        StimEvent::SweepStored { meas, edit_rev },
                    );
                }
                let e = self.run(meas, "c1");
                self.say(
                    GenRef::meas(meas),
                    e.unwrap_or_else(|| refused(StimCall::SweepRun)),
                );
            }
            Request::DynamicsRun { meas, .. } => {
                let e = self.run(meas, "c1");
                self.say(
                    GenRef::meas(meas),
                    e.unwrap_or_else(|| refused(StimCall::DynamicsRun)),
                );
            }
            Request::LevelStepsRun { meas } => {
                let e = self.run(meas, "c1");
                self.say(
                    GenRef::meas(meas),
                    e.unwrap_or_else(|| refused(StimCall::LevelStepsRun)),
                );
            }
            Request::Call { cmd, what } => {
                let edited = crate::conn::meas_edit_target(&cmd);
                match cmd {
                    Command::MeasUpdate { meas, config, .. } => {
                        self.update(meas, config);
                    }
                    Command::MeasLayout { meas, layout, .. } => {
                        if let Some(m) = self.s.measurements.iter_mut().find(|m| m.id == meas) {
                            m.layout = layout;
                        }
                    }
                    Command::MeasStart { meas } | Command::MeasStop { meas } => {
                        if let Some(m) = self.s.measurements.iter_mut().find(|m| m.id == meas) {
                            m.running = !m.running;
                        }
                    }
                    _ => {}
                }
                self.due.push_back(match edited {
                    Some(meas) => ConnEvent::MeasEdited {
                        meas,
                        what,
                        link,
                        result: Ok(self.meas(meas).cloned().map(Box::new)),
                    },
                    None => ConnEvent::Reply {
                        what,
                        result: Ok(()),
                    },
                });
            }
            _ => return,
        }
        self.due.push_back(self.mirror());
    }

    /// A daemon started again: every measurement and trace of before, numbered afresh.
    fn restart(&mut self) {
        self.incarnation += 1;
        self.release();
        self.s.generator.generators.clear();
        self.commit();
        (self.s.sweep, self.s.dynamics, self.s.level_steps) = (None, None, None);
        let ids: Vec<MeasId> = self.s.measurements.iter().map(|m| m.id).collect();
        // The ids of before, handed round: an id kept across the restart names another.
        let to = |id: MeasId| {
            let i = ids.iter().position(|x| *x == id).expect("listed");
            ids[(i + 1) % ids.len()]
        };
        for m in &mut self.s.measurements {
            m.id = to(m.id);
            m.layout = None;
        }
        self.s.measurements.sort_by_key(|m| m.id);
        for t in &mut self.s.traces {
            if let TraceOwner::Meas { meas } = t.edit.owner {
                t.edit.owner = TraceOwner::Meas { meas: to(meas) };
            }
        }
        self.s.delays.clear();
    }

    /// What generator `k` plays now.
    fn plays(&self, k: GenKey) -> Option<Shown> {
        use ac2_scene::stim_bar::{level_text, levels_text};
        let g = self.s.generator.gen_of(k)?;
        let meas = match k {
            GenKey::Meas { meas } => self.meas(meas),
            GenKey::Adhoc { .. } => None,
        };
        let (signal, level) = match (&g.kind, meas.map(|m| &m.config.kind)) {
            (GenKind::Live { spec }, _) => {
                let spec = spec
                    .as_ref()
                    .or_else(|| meas?.config.stimulus.as_ref())?
                    .settings();
                let kind = SignalKind::of_signal(&spec.signal);
                (kind.menu_name().to_owned(), level_text(spec.level))
            }
            (GenKind::Run { level }, Some(MeasKind::Sweep { .. })) => {
                ("Sweep".to_owned(), level_text(*level))
            }
            (GenKind::Run { .. }, Some(MeasKind::LevelSteps { config })) => (
                SignalKind::Sine.menu_name().to_owned(),
                levels_text(&config.levels),
            ),
            (GenKind::Run { level }, _) => {
                (SignalKind::Sine.menu_name().to_owned(), level_text(*level))
            }
        };
        Some(Shown {
            signal,
            level,
            outputs: g.outputs.iter().map(|r| r.output).collect(),
        })
    }
}

fn outputs_text(outputs: &[u16]) -> String {
    ac2_scene::rig::stimulus_outputs(outputs, &[])
}

struct Run {
    t: T,
    sim: Sim,
    rng: Rng,
    said: Vec<String>,
    /// Commands compared with the bar: arms, fires, runs, stops; and those whose settings
    /// were too.
    seen: [usize; 5],
}

impl Run {
    fn new(seed: u64) -> Self {
        let mut s = four();
        s.measurements.retain(|m| m.id != MeasId(4));
        s.measurements.push(sweep_measurement());
        s.measurements.push(super::dynamics::measurement());
        s.measurements.push(super::level_steps::measurement());
        s.measurements.sort_by_key(|m| m.id);
        // Main L and Delay tower keep a stimulus, Sub keeps none.
        for (id, db, out) in [(1, -30.0, 0), (3, -25.0, 1)] {
            let m = s.measurements.iter_mut().find(|m| m.id == MeasId(id));
            m.expect("listed").config.stimulus = Some(super::stim_meas::pink(db, &[out]));
        }
        s.generator.max_level = Dbfs(-6.0);
        s.traces = vec![
            sweep_meta(20),
            super::dynamics::run_meta(21, 1),
            super::level_steps::run_meta(22, 1),
        ];
        let mut t = T::new();
        t.fill = false;
        t.st.rig.stimulus.outputs = vec![0];
        let panes = [
            (PaneKind::Transfer, 1),
            (PaneKind::Dynamics, 12),
            (PaneKind::Transfer, 3),
            (
                PaneKind::Distortion,
                if seed.is_multiple_of(2) { 5 } else { 13 },
            ),
        ];
        for (i, (kind, id)) in panes.into_iter().enumerate() {
            let v = t.st.layout.view_mut(PaneId(i as u32 + 1)).expect("a pane");
            v.kind = kind;
            v.meas = Some(MeasId(id));
        }
        let sim = Sim {
            s,
            incarnation: 1,
            linked: true,
            due: VecDeque::new(),
            lease: None,
            next_trace: 100,
        };
        t.conn(sim.mirror());
        Self {
            t,
            sim,
            rng: Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1),
            said: Vec::new(),
            seen: [0; 5],
        }
    }

    fn fail(&self, seed: u64, why: &str) -> ! {
        panic!("seed {seed}: {why}\n{}", self.said.join("\n"));
    }

    /// The name of what generator `r` is of; `None`: this client's own.
    fn name(&self, r: GenRef) -> Option<String> {
        match r {
            GenRef::Key(GenKey::Meas { meas }) => Some(
                self.t
                    .st
                    .meas(meas)
                    .map_or_else(|| format!("{meas:?}"), |m| m.config.name.clone()),
            ),
            _ => None,
        }
    }

    fn sent(&mut self, r: Vec<Request>) {
        if self.sim.linked {
            let link = self.t.st.rig.meas_edits.link();
            for r in r {
                self.sim.take(r, link);
            }
        }
    }

    fn event(&mut self, e: ConnEvent) {
        let r = self.t.conn(e);
        self.sent(r);
    }

    /// Everything on its way delivered, and what the app sends on it.
    fn deliver(&mut self) {
        while let Some(e) = self.sim.due.pop_front() {
            self.event(e);
        }
    }

    fn msg(&mut self, m: Msg) {
        let keys = self.t.keys.clone();
        let r = self.t.st.apply(m, &keys);
        self.sent(r);
    }

    /// A key that starts or stops: what it sends is of what the bar named, and as the bar
    /// showed it.
    fn act(&mut self, key: &str) -> Result<(), String> {
        let bar = self.t.st.stim_bar();
        // An open question names its own measurement, and its Enter is that one's, whatever
        // the focus did behind it; the bar shows it from then on.
        let asked = match &self.t.st.overlay {
            Overlay::Choose(c) => match &c.purpose {
                ChoicePurpose::DynamicsRests { meas, .. } => self.name(GenRef::meas(*meas)),
                _ => None,
            },
            _ => None,
        };
        let shown_too = asked.is_none() || asked == bar_name(&bar);
        let named = asked.or_else(|| bar_name(&bar));
        let settled = shown_too && self.sim.linked && self.sim.due.is_empty();
        // A sweep's level changed while armed is its measurement's only once Enter plays it.
        let armed_sweep = self.t.st.rig.armed_sweep().is_some();
        let r = self.t.key(key);
        let acts: Vec<(GenRef, bool)> = r
            .iter()
            .filter_map(|r| match r {
                Request::StimArm { meas, .. } => {
                    Some((meas.map_or(GenRef::Own, GenRef::meas), true))
                }
                Request::StimFire(g) => Some((*g, true)),
                Request::StimStopGen(g) => Some((*g, false)),
                Request::Sweep { meas, .. }
                | Request::DynamicsRun { meas, .. }
                | Request::LevelStepsRun { meas } => Some((GenRef::meas(*meas), true)),
                _ => None,
            })
            .collect();
        for (g, _) in &acts {
            let of = self.name(*g);
            if of != named {
                return Err(format!(
                    "{key} acts on {of:?}, the bar names {named:?}: {r:?}"
                ));
            }
        }
        for r in &r {
            let i = match r {
                Request::StimArm { .. } => 0,
                Request::StimFire(_) => 1,
                Request::Sweep { .. }
                | Request::DynamicsRun { .. }
                | Request::LevelStepsRun { .. } => 2,
                Request::StimStopGen(_) => 3,
                _ => continue,
            };
            self.seen[i] += 1;
        }
        // A stop is compared with what plays before it, the others with what they make.
        let stop = acts.first().filter(|(_, starts)| !starts && !armed_sweep);
        let mut plays = stop.and_then(|(g, _)| self.sim.key(*g));
        let mut shown = plays.and_then(|k| self.sim.plays(k));
        self.sent(r);
        if let Some((g, true)) = acts.first() {
            plays = self.sim.key(*g);
            shown = plays.and_then(|k| self.sim.plays(k));
        }
        if let Some(p) = shown.filter(|_| settled) {
            self.seen[4] += 1;
            let b = (
                bar.signal.text.as_str(),
                bar.level.text.as_str(),
                bar.outputs.text.as_str(),
            );
            let o = outputs_text(&p.outputs);
            if b != (p.signal.as_str(), p.level.as_str(), o.as_str()) {
                return Err(format!(
                    "{key} acts on {named:?} at {p:?}, the bar shows {b:?}"
                ));
            }
        }
        Ok(())
    }

    /// Another client's step: it arms, plays or stops, or a run plays out.
    fn other(&mut self) -> String {
        let ids: Vec<MeasId> = self.sim.s.measurements.iter().map(|m| m.id).collect();
        let id = self.rng.of(&ids).expect("measurements");
        let what = self.rng.below(4);
        let said = match what {
            0 | 1 => {
                let busy = self
                    .sim
                    .s
                    .generator
                    .gen_of(GenKey::Meas { meas: id })
                    .is_some();
                match self.sim.armed(id).filter(|_| !busy) {
                    None => "nothing".into(),
                    Some(g) if what == 0 => {
                        self.sim.put(g);
                        format!("arms {id:?}")
                    }
                    Some(mut g) => {
                        if self.sim.run(id, "c2").is_none() {
                            g.firing = true;
                            self.sim.put(g);
                        }
                        format!("plays {id:?}")
                    }
                }
            }
            2 => {
                self.sim.stop(Some(GenKey::Meas { meas: id }), false);
                format!("stops {id:?}")
            }
            _ => {
                let runs: Vec<GenKey> = self
                    .sim
                    .s
                    .generator
                    .generators
                    .iter()
                    .filter(|g| g.firing && matches!(g.kind, GenKind::Run { .. }))
                    .map(|g| g.key)
                    .collect();
                if let Some(k) = self.rng.of(&runs) {
                    self.sim.stop(Some(k), true);
                }
                format!("the run ends: {runs:?}")
            }
        };
        if self.sim.linked {
            let m = self.sim.mirror();
            self.sim.due.push_back(m);
        }
        said
    }

    fn step(&mut self) -> Result<(), String> {
        let panes = self.t.st.layout.panes();
        let ids: Vec<MeasId> = self.t.st.measurements().iter().map(|m| m.id).collect();
        let step = self.rng.below(24);
        // A question has the keys and the mouse: Enter answers it, anything else is closed
        // off first.
        if self.t.st.overlay != Overlay::None && !matches!(step, 4..=7 | 17..=20 | 22..) {
            self.said.push("Escape (the question)".into());
            let r = self.t.key("Escape");
            self.sent(r);
        }
        match step {
            0..=3 => {
                self.said.push("Space".into());
                self.act("Space")?;
            }
            4..=7 => {
                self.said.push("Enter".into());
                self.act("Enter")?;
            }
            8 | 9 => {
                let p = self.rng.of(&panes).expect("panes");
                self.said.push(format!("focus {p:?}"));
                self.msg(Msg::FocusPane(p));
            }
            10 | 11 => {
                if let Some(id) = self.rng.of(&ids) {
                    self.said.push(format!("row {id:?}"));
                    self.msg(Msg::SelectMeas(id));
                }
            }
            12 => {
                let traces: Vec<TraceId> = self.sim.s.traces.iter().map(|t| t.id).collect();
                let id = self.rng.of(&traces).expect("traces");
                self.said.push(format!("trace {id:?}"));
                self.msg(Msg::SelectTrace(id));
            }
            13 | 14 => {
                let p = self.rng.of(&panes).expect("panes");
                if let Some(id) = self.rng.of(&ids) {
                    self.said.push(format!("{id:?} compared on {p:?}"));
                    self.compare(p, EntryRef::Group { meas: id });
                }
            }
            15 => {
                let key = ["Up", "Down", "Shift+Up"][self.rng.below(3)];
                self.said.push(key.into());
                let r = self.t.key(key);
                self.sent(r);
            }
            16 => {
                let key = ["Escape", "Shift+Escape", "S"][self.rng.below(3)];
                self.said.push(key.into());
                let r = self.t.key(key);
                self.sent(r);
            }
            17..=20 => {
                let said = self.other();
                self.said.push(format!("another client: {said}"));
            }
            21 => {
                let id = 20 + self.rng.below(3) as u32;
                let p = self.rng.of(&panes).expect("panes");
                self.said.push(format!("trace {id} compared on {p:?}"));
                self.compare(p, EntryRef::Trace { trace: TraceId(id) });
            }
            22 => {
                if self.sim.linked {
                    self.said.push("the link is lost".into());
                    self.sim.due.clear();
                    self.sim.linked = false;
                    self.sim.release();
                    self.sim.commit();
                    self.t.conn(ConnEvent::Failed {
                        target: "local daemon".into(),
                        error: "gone".into(),
                        down: ac2_scene::chrome::RigDown::Unreachable,
                        retry_in: std::time::Duration::from_secs(1),
                    });
                }
            }
            _ => {
                self.said.push("the daemon restarts".into());
                self.sim.due.clear();
                self.sim.restart();
                if self.sim.linked {
                    let m = self.sim.mirror();
                    self.sim.due.push_back(m);
                }
            }
        }
        if !self.sim.linked && self.rng.below(3) == 0 {
            self.said.push("the link is back".into());
            self.sim.linked = true;
            self.event(ConnEvent::Connected {
                target: "local daemon".into(),
                server: "ac2d test".into(),
                client_id: ClientId("c1".into()),
                rig_id: RIG,
                name: "test rig".into(),
            });
            let m = self.sim.mirror();
            self.sim.due.push_back(m);
        }
        if self.rng.below(4) > 0 {
            self.deliver();
            self.said.push("  (answered)".into());
        }
        Ok(())
    }

    /// `e` compared behind pane `p`'s lead, and its row there marked.
    fn compare(&mut self, p: PaneId, e: EntryRef) {
        if let Some(v) = self.t.st.layout.view_mut(p) {
            v.with = With::of(&[Pick::here(e)]);
        }
        let key = match e {
            EntryRef::Trace { trace } => ac2_scene::trace::TraceKey::Stored(trace),
            EntryRef::Group { meas } | EntryRef::Live { meas } => {
                ac2_scene::trace::TraceKey::Live(meas)
            }
        };
        self.t.st.legend_pick(p, key);
        self.t.tick(self.t.st.now_s);
    }

    /// The bar names the generator its keys act on.
    fn check(&self) -> Result<(), String> {
        let shown = self.t.st.rig.due.gens.shown;
        let (of, named) = (self.name(shown), bar_name(&self.t.st.stim_bar()));
        if shown != self.t.st.bar_gen() || of != named {
            return Err(format!("the keys act on {of:?}, the bar names {named:?}"));
        }
        Ok(())
    }
}

/// The measurement the bar names.
fn bar_name(b: &ac2_scene::stim_bar::StimBar) -> Option<String> {
    b.source_short.clone()
}

#[test]
fn the_bar_names_what_the_keys_act_on() {
    let mut seen = [0; 5];
    for seed in 0..SEEDS {
        let mut r = Run::new(seed);
        for _ in 0..STEPS {
            if let Err(e) = r.step().and_then(|()| r.check()) {
                r.fail(seed, &e);
            }
        }
        for (all, n) in seen.iter_mut().zip(r.seen) {
            *all += n;
        }
    }
    // Sequences that send nothing would prove nothing.
    assert!(seen.iter().all(|n| *n >= 100), "{seen:?}");
}
