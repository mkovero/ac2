//! What a sweep, a dynamics run and a level-steps run have in common, once: what each
//! checks before it plays, how its job is attached and its source fired, what is under way,
//! and how it stops. A kind's own module holds what only it plays, reads and stores.

use std::sync::atomic::Ordering;
use std::time::Instant;

use ac2_proto::ProtoError;
use ac2_proto::model::{
    CalState, GenAction, GenKey, MeasKind, SweepFailure, SweepRun, SweepStatus, TraceKind,
    TraceMeta, TraceOwner, TraceSource,
};
use ac2_proto::units::{Dbfs, LeaseToken, MeasId, Rev, RigId, Seconds, TraceId, WallNs};
use ac2_traces::meta;

use super::gen_model::Plays;
use super::{Control, GridId, block_index, dbfs_to_rms};
use crate::jobs::take::Take;
use crate::jobs::{self, Analysis, JobHandle};
use crate::route::Peer;
use crate::stream::Runtime;
use crate::util::{check_outputs, internal, invalid, refused, wall_ns};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RunKind {
    Sweep,
    Dynamics,
    LevelSteps,
}

impl RunKind {
    /// The kind of measurement it is a run of.
    fn measurement(self) -> &'static str {
        match self {
            Self::Sweep => "sweep",
            Self::Dynamics => "dynamics",
            Self::LevelSteps => "level-steps",
        }
    }

    /// The run in a refusal.
    fn what(self) -> &'static str {
        match self {
            Self::Sweep => "sweep",
            Self::Dynamics => "dynamics run",
            Self::LevelSteps => "level-steps run",
        }
    }
}

/// A run as asked for: the settings its measurement holds, and what names its traces.
pub(super) struct Asked<C> {
    pub(super) lease: Rev,
    pub(super) config: C,
    pub(super) meas_name: String,
    pub(super) number: u32,
    pub(super) name: String,
}

/// A checked run about to play.
pub(super) struct Fire<'a> {
    pub(super) kind: RunKind,
    pub(super) id: u32,
    pub(super) meas: MeasId,
    pub(super) client: &'a Peer,
    pub(super) lease: Rev,
    pub(super) job: Box<dyn Analysis>,
    /// Whether the job reads the joined feed.
    pub(super) joined: bool,
    pub(super) source: Box<dyn ac2_audio::SignalSource>,
    pub(super) level: ac2_audio::SourceLevel,
    /// What the generator states while it plays: its loudest level, its outputs, its sine.
    pub(super) plays: Plays,
}

/// The run under way, as every rule about runs reads it. A run leaves its slot as it ends,
/// so one in a slot is under way.
pub(super) struct UnderWay {
    pub(super) kind: RunKind,
    pub(super) meas: MeasId,
    /// Its loudest level, dBFS.
    pub(super) loudest: f64,
    /// Recorded whole: only its analysis runs.
    pub(super) recorded: bool,
    /// The rigs its clocks were lost to already.
    pub(super) clocks_lost: Vec<RigId>,
    /// The inputs it takes; its reference is always this rig's own.
    pub(super) inputs: Vec<u16>,
}

impl UnderWay {
    pub(super) fn sweep(r: &SweepRun) -> Self {
        let inputs = [&r.measurement_inputs[..], &r.crosstalk_inputs].concat();
        Self {
            recorded: r.status == SweepStatus::Analysing,
            ..Self::new(RunKind::Sweep, r.meas, &r.levels, &r.clocks_lost, &inputs)
        }
    }

    fn new(
        kind: RunKind,
        meas: MeasId,
        levels: &[Dbfs],
        clocks_lost: &[RigId],
        inputs: &[u16],
    ) -> Self {
        Self {
            kind,
            meas,
            loudest: levels.iter().map(|l| l.0).fold(f64::NAN, f64::max),
            recorded: false,
            clocks_lost: clocks_lost.to_vec(),
            inputs: inputs.to_vec(),
        }
    }
}

impl Control {
    /// The run under way; there is one at a time ([`Self::check_run_free`]).
    pub(super) fn run_under_way(&self) -> Option<UnderWay> {
        let sweep = self.sweep.as_ref().map(|a| UnderWay::sweep(&a.run));
        let dynamics = self.dynamics.as_ref().map(|a| {
            let (r, kind) = (&a.run, RunKind::Dynamics);
            UnderWay::new(
                kind,
                r.meas,
                &r.bursts,
                &r.clocks_lost,
                &r.measurement_inputs,
            )
        });
        let steps = self.level_steps.as_ref().map(|a| {
            let (r, kind) = (&a.run, RunKind::LevelSteps);
            UnderWay::new(
                kind,
                r.meas,
                &r.levels,
                &r.clocks_lost,
                &r.measurement_inputs,
            )
        });
        sweep.or(dynamics).or(steps)
    }

    /// A run of `meas` asked for by `client` under its lease; `config` picks the settings of
    /// a measurement of `kind`.
    pub(super) fn run_asked<C: Clone>(
        &mut self,
        client: &Peer,
        token: LeaseToken,
        meas: MeasId,
        name: Option<String>,
        kind: RunKind,
        config: impl FnOnce(&MeasKind) -> Option<&C>,
    ) -> Result<Asked<C>, ProtoError> {
        self.check_lease(Instant::now());
        let lease = self.lease_check(client, token)?;
        let m = self.meas(meas)?;
        let meas_name = m.config.name.clone();
        let Some(config) = config(&m.config.kind).cloned() else {
            return Err(invalid(format!(
                "{meas_name} is not a {} measurement",
                kind.measurement()
            )));
        };
        let number = self.next_run_number(meas);
        let name = name.unwrap_or_else(|| format!("Run {number}"));
        meta::check_edit(&name, None).map_err(invalid)?;
        Ok(Asked {
            lease,
            config,
            meas_name,
            number,
            name,
        })
    }

    /// The run of measurement `meas` may fire: no detection's burst plays, its generator is
    /// armed for it and not playing, and no other run is under way: one plays at a time,
    /// while generators that play live keep playing beside it. Refused with `not_armed`
    /// when not armed, so a client arms the run first.
    pub(super) fn check_run_free(&self, meas: MeasId, kind: RunKind) -> Result<(), ProtoError> {
        let what = kind.what();
        if self.pending.detecting.is_some() {
            let again = if kind == RunKind::Sweep {
                "sweep"
            } else {
                "run"
            };
            return Err(refused(format!(
                "a loopback detection is playing its burst; {again} once it is done"
            )));
        }
        let key = GenKey::Meas { meas };
        let Some(v) = self.generator.voice(key).filter(|v| v.armed && v.is_run()) else {
            return Err(super::generator::run_not_armed(&format!(
                "arm the measurement first (gen.arm of it): the {what} plays its generator"
            )));
        };
        if v.firing {
            return Err(refused(format!("the {what} is playing already")));
        }
        match self.run_under_way() {
            Some(r) => Err(refused(format!(
                "a run is under way, the {} of {}: one run plays at a time; stop it \
                 (gen.stop) or let it finish",
                r.kind.what(),
                self.gen_name(GenKey::Meas { meas: r.meas })
            ))),
            None => Ok(()),
        }
    }

    /// Refused when `level` is above the max level in force; `named` precedes it in the text.
    pub(super) fn check_max_level(&self, named: &str, level: f64) -> Result<(), ProtoError> {
        if level > self.s.max_level_dbfs {
            return Err(refused(format!(
                "{named}{level:.1} dBFS is above the max level {:.1} dBFS",
                self.s.max_level_dbfs
            )));
        }
        Ok(())
    }

    /// Refused as `refusal` when the peak of a stimulus of `level` and `crest` factor would
    /// pass the output limit.
    pub(super) fn check_run_peak(
        &self,
        level: f64,
        crest: f64,
        refusal: &str,
    ) -> Result<(), ProtoError> {
        if self.s.peak_limit.admits_peak(dbfs_to_rms(level) * crest) {
            Ok(())
        } else {
            Err(refused(refusal))
        }
    }

    /// A run's outputs are of the open stream, listed once each, and its reference records
    /// one of them where it records an output.
    pub(super) fn check_run_outputs(
        &self,
        outputs: &[u16],
        reference: u16,
    ) -> Result<(), ProtoError> {
        check_outputs(outputs, self.stream.as_ref().map(|rt| rt.output_channels))?;
        self.check_reference_played(outputs, reference)
    }

    /// Where a run's job finds `reference` and each of `recorded`, which a refusal names by
    /// its `role`. A remote recorded input is read from the joined feed, whose columns start
    /// with this rig's own, so the reference keeps its local column.
    pub(super) fn run_inputs(
        &self,
        rt: &Runtime,
        reference: u16,
        recorded: &[u16],
        role: impl Fn(u16) -> &'static str,
    ) -> Result<Take, ProtoError> {
        let joined = self.job_map(rt, recorded, false)?;
        let map = joined.as_deref().unwrap_or(&rt.input_map);
        let idx = |map: &[u16], input: u16, what: &str| {
            block_index(map, input).ok_or_else(|| self.not_captured(what, input))
        };
        let reference = idx(&rt.input_map, reference, "reference")?;
        let columns = recorded
            .iter()
            .map(|&i| idx(map, i, role(i)))
            .collect::<Result<_, _>>()?;
        let remote = self
            .clock_placed(recorded)?
            .into_iter()
            .map(|(ch, name)| idx(map, ch, role(ch)).map(|i| (i, name)))
            .collect::<Result<_, _>>()?;
        Ok(Take {
            remote,
            joined: joined.is_some(),
            ..Take::new(reference, columns)
        })
    }

    /// Starts `take` where the capture stands now, before its source is handed to the
    /// output: the joined feed hands on audio held back by the link offset, older than any
    /// sample the run can reach. This rig's own feed starts there by itself.
    pub(super) fn take_from_now(take: &mut Take, rt: &Runtime) {
        if take.joined {
            take.from = rt.fanout.latest.load(Ordering::Acquire);
        }
    }

    /// Plays a checked run: its job hears the capture before the source is handed to the
    /// output, so it misses nothing of what plays; then its generator reads as firing.
    pub(super) fn fire_run(&mut self, f: Fire<'_>) -> Result<JobHandle, ProtoError> {
        let rt = self
            .stream
            .as_ref()
            .ok_or_else(|| refused("no open stream to play into"))?;
        let fid = self.ids.fanout();
        let (job, tx) = jobs::spawn(
            format!("ac2d-{}-{}", f.kind.measurement(), f.id),
            self.job_env(rt),
            fid,
            f.job,
        )
        .map_err(|e| {
            let part = if f.kind == RunKind::Sweep {
                "recorder"
            } else {
                "analysis"
            };
            internal(format!("cannot start the {part}: {e}"))
        })?;
        if f.joined {
            rt.fanout.attach_joined(fid, tx);
        } else {
            rt.fanout.attach(fid, tx);
        }
        let key = GenKey::Meas { meas: f.meas };
        let outputs: Vec<u16> = f.plays.routes().iter().map(|r| r.output).collect();
        if let Err(e) = self.play_run(key, f.lease, &outputs, f.source, f.level) {
            self.end_run_job(Some(job));
            return Err(e);
        }
        let mut g = self.generator.clone();
        if let Some(v) = g.voice_mut(key) {
            v.firing = true;
            v.fired_by = Some(f.lease);
            v.detached = None;
            v.plays = f.plays;
        }
        self.audit(&mut g, GenAction::Fire, Some(f.client), Some(key));
        self.commit_gen(g);
        Ok(job)
    }

    /// Detaches a run's job from the capture and stops it.
    pub(super) fn end_run_job(&self, job: Option<JobHandle>) {
        if let (Some(job), Some(rt)) = (job, &self.stream) {
            rt.fanout.detach(job.fanout_id);
        }
    }

    /// The run of `meas` plays no more: its job is detached, its output silenced and its
    /// generator disarmed (the lease stays with its holder). A run is one shot: staying
    /// armed would leave it one command away from playing again without the operator
    /// having armed it.
    pub(super) fn end_run_output(&mut self, meas: MeasId, job: Option<JobHandle>) {
        self.end_run_job(job);
        self.end_run_voice(GenKey::Meas { meas });
    }

    /// Ends the run under way, whatever its kind (a sweep keeps the levels recorded, a
    /// level-steps run its finished steps): its job stops, the audio of the part under way
    /// is discarded. The caller stops the output itself (it is stopping it anyway).
    pub(super) fn abort_runs(&mut self, reason: SweepFailure, msg: &str) {
        match self.run_under_way().map(|r| r.kind) {
            Some(RunKind::Sweep) => self.abort_sweep(reason, msg),
            Some(RunKind::Dynamics) => self.abort_dynamics(reason, msg),
            Some(RunKind::LevelSteps) => self.abort_level_steps(reason, msg),
            None => {}
        }
    }

    /// Ends measurement `meas`'s run, if one is under way, as [`Self::abort_runs`] does;
    /// another measurement's run goes on.
    pub(super) fn abort_run(&mut self, meas: MeasId, reason: SweepFailure, msg: &str) {
        if self.run_under_way().is_some_and(|r| r.meas == meas) {
            self.abort_runs(reason, msg);
        }
    }

    /// The meta of a new trace a run of `meas` stores. Its readings are ratios of two
    /// inputs: no calibration applies.
    pub(super) fn run_trace(
        id: TraceId,
        name: String,
        meas: MeasId,
        kind: TraceKind,
        source: TraceSource,
        grid_id: GridId,
    ) -> TraceMeta {
        TraceMeta {
            id,
            edit: meta::new_edit(id, name, None, TraceOwner::Meas { meas }),
            kind,
            source,
            grid_id,
            delay: Seconds(0.0),
            depth: None,
            lf_window: None,
            spectrum: None,
            cal: CalState::Uncalibrated,
            mic: None,
            mic_curve: None,
            created_at: WallNs(wall_ns()),
            eq_in: Vec::new(),
            position: None,
            captured_unsettled: false,
            stale: None,
            superseded: false,
            crosstalk_mic_rev: 0,
            clocks_lost: Vec::new(),
        }
    }
}
