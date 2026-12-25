//! The trace store and the `trace.*` commands.
//!
//! Metadata lives in the mirrored state (so every client sees it through events); the
//! columns and grid of every trace live here and leave only by `trace.get`, `trace.export`
//! and `file.save`.

use std::collections::BTreeMap;

use ac2_core::mic_curve::Correction;
use ac2_proto::event::{Change, Patch};
use ac2_proto::frame::{Frame, MathQuantity, MathState, OperandStatus};
use ac2_proto::model::{
    AverageMethod, CalState, DelayReference, DynamicsData, ExportFormat, ImportFormat, ImportRole,
    IrImport, LevelStepsData, MathConfig, MathExpr, MeasKind, Measurement, MicCurveId, MicState,
    NamedOperand, Operand, Smoothing, SmoothingMode, SpectrumCapture, SweepData, TargetCurve,
    TraceData, TraceEdit, TraceIr, TraceKind, TraceMeta, TraceMicCurve, TraceOwner, TracePosition,
    TraceSource, TransferIr,
};
use ac2_proto::units::{Hz, MeasId, Seconds, TraceId, TransferId, WallNs};
use ac2_proto::{ErrorCode, ErrorDetail, FrameData, GridDef, ImportProblem, ProtoError, ReplyBody};
use ac2_traces::columns::{Columns, StoredTrace};
use ac2_traces::meta;
use ac2_traces::mic::{self, MicCurveError};
use ac2_traces::ops::{self, Derived, OpError};
use ac2_traces::text::{self, ImportError};

use super::Control;
use crate::jobs::fresh;
use crate::route::Peer;
use crate::util::{internal, invalid, missing, perr, perr_detail, refused, wall_ns};

/// Columns and grids of the stored traces, by id.
#[derive(Debug, Default)]
pub(crate) struct TraceStore {
    data: BTreeMap<TraceId, (GridDef, Columns)>,
    /// Distortion and IR of sweep traces.
    sweeps: BTreeMap<TraceId, SweepData>,
    /// The IR transfer traces were captured with.
    irs: BTreeMap<TraceId, TransferIr>,
    /// Mic curves applied after capture.
    mic_curves: BTreeMap<TraceId, Correction>,
    /// Step tables and envelopes of dynamics traces.
    dynamics: BTreeMap<TraceId, Box<DynamicsData>>,
    /// Tables of level-steps traces.
    level_steps: BTreeMap<TraceId, Box<LevelStepsData>>,
    next_id: u32,
}

impl TraceStore {
    pub(crate) fn alloc(&mut self) -> TraceId {
        self.next_id = self.next_id.max(1);
        let id = TraceId(self.next_id);
        self.next_id += 1;
        id
    }

    pub(crate) fn insert(
        &mut self,
        id: TraceId,
        grid: GridDef,
        columns: Columns,
        sweep: Option<SweepData>,
        ir: Option<TransferIr>,
        mic_curve: Option<Correction>,
    ) {
        self.next_id = self.next_id.max(id.0.saturating_add(1));
        self.data.insert(id, (grid, columns));
        match sweep {
            Some(s) => {
                self.sweeps.insert(id, s);
            }
            None => {
                self.sweeps.remove(&id);
            }
        }
        match ir {
            Some(i) => {
                self.irs.insert(id, i);
            }
            None => {
                self.irs.remove(&id);
            }
        }
        self.set_mic_curve(id, mic_curve);
    }

    pub(crate) fn set_mic_curve(&mut self, id: TraceId, c: Option<Correction>) {
        match c {
            Some(c) => {
                self.mic_curves.insert(id, c);
            }
            None => {
                self.mic_curves.remove(&id);
            }
        }
    }

    /// A dynamics trace's step table and envelopes, set after its columns.
    pub(crate) fn set_dynamics(&mut self, id: TraceId, d: Option<Box<DynamicsData>>) {
        match d {
            Some(d) => {
                self.dynamics.insert(id, d);
            }
            None => {
                self.dynamics.remove(&id);
            }
        }
    }

    /// A level-steps trace's table, set after its columns.
    pub(crate) fn set_level_steps(&mut self, id: TraceId, d: Option<Box<LevelStepsData>>) {
        match d {
            Some(d) => {
                self.level_steps.insert(id, d);
            }
            None => {
                self.level_steps.remove(&id);
            }
        }
    }

    pub(crate) fn remove(&mut self, id: TraceId) {
        self.data.remove(&id);
        self.dynamics.remove(&id);
        self.level_steps.remove(&id);
        self.sweeps.remove(&id);
        self.irs.remove(&id);
        self.mic_curves.remove(&id);
    }

    pub(crate) fn clear(&mut self) {
        self.data.clear();
        self.dynamics.clear();
        self.level_steps.clear();
        self.sweeps.clear();
        self.irs.clear();
        self.mic_curves.clear();
    }

    pub(crate) fn get(&self, id: TraceId) -> Option<&(GridDef, Columns)> {
        self.data.get(&id)
    }

    /// A level-steps trace's table.
    pub(crate) fn level_steps(&self, id: TraceId) -> Option<&LevelStepsData> {
        self.level_steps.get(&id).map(|d| &**d)
    }

    /// A dynamics trace's step table and envelopes.
    pub(crate) fn dynamics(&self, id: TraceId) -> Option<&DynamicsData> {
        self.dynamics.get(&id).map(|d| &**d)
    }

    /// A sweep trace's distortion, impulse response and room parameters.
    pub(crate) fn sweep(&self, id: TraceId) -> Option<&SweepData> {
        self.sweeps.get(&id)
    }
}

fn op_err(e: &OpError) -> ProtoError {
    invalid(e.to_string())
}

pub(crate) fn import_err(e: ImportError) -> ProtoError {
    perr_detail(
        ErrorCode::Invalid,
        e.to_string(),
        ErrorDetail::Import {
            line: e.line,
            problem: e.problem,
        },
    )
}

/// Smoothing a derived trace of `kind` shows: its inputs' common smoothing. The inputs are
/// combined unsmoothed either way.
fn common_smoothing(inputs: &[&StoredTrace], kind: TraceKind) -> Option<Smoothing> {
    let first = inputs.first()?.meta.edit.smoothing;
    (ac2_traces::smooth::smoothable(kind) && inputs.iter().all(|t| t.meta.edit.smoothing == first))
        .then_some(first)
        .flatten()
}

/// The IR pane's frame as a transfer trace keeps it: every sample the pane drew, time zero
/// at the inserted delay, which is the trace's `delay`. The span is the live IR's
/// ([`ac2_core::live_ir`]) and is kept whole: 48 KiB of samples per trace at 48 kHz, 96 KiB at
/// 96 kHz (about 280 and 560 kB as CSV rows in a session).
fn transfer_ir(f: ac2_proto::frame::IrFrame) -> Option<TransferIr> {
    let etc_db = f.etc?;
    (etc_db.len() == f.linear.len()).then_some(TransferIr {
        sample_rate_hz: f.meta.sample_rate_hz,
        ir: TraceIr {
            t0: f.meta.t0,
            dt: f.meta.dt,
            linear: f.linear,
            etc_db,
        },
    })
}

fn no_trace(id: TraceId) -> ProtoError {
    missing(format!("no trace {id}"))
}

impl Control {
    fn trace_meta(&self, id: TraceId) -> Result<&TraceMeta, ProtoError> {
        self.store
            .state()
            .traces
            .iter()
            .find(|t| t.id == id)
            .ok_or_else(|| no_trace(id))
    }

    /// Metadata, grid and columns of a stored trace.
    pub(super) fn stored(&self, id: TraceId) -> Result<StoredTrace, ProtoError> {
        let meta = self.trace_meta(id)?.clone();
        let (grid, columns) = self
            .traces
            .get(id)
            .cloned()
            .ok_or_else(|| internal(format!("trace {id} has no data")))?;
        Ok(StoredTrace {
            meta,
            grid,
            columns,
            sweep: self.traces.sweeps.get(&id).cloned(),
            dynamics: self.traces.dynamics.get(&id).cloned(),
            level_steps: self.traces.level_steps.get(&id).cloned(),
            ir: self.traces.irs.get(&id).cloned(),
            mic_curve: self.traces.mic_curves.get(&id).cloned(),
        })
    }

    /// Commits a new trace (taking its slot from any other trace) and stores its data;
    /// `mic_curve` is the correction of `meta.mic_curve`.
    pub(super) fn add_trace(
        &mut self,
        meta: TraceMeta,
        grid: GridDef,
        columns: Columns,
        sweep: Option<SweepData>,
        ir: Option<TransferIr>,
        mic_curve: Option<Correction>,
    ) -> ReplyBody {
        let gid = self.register_grid(grid.clone());
        debug_assert_eq!(gid, meta.grid_id);
        for other in meta::take_slot(
            &self.store.state().traces,
            meta.id,
            meta.slot_holder(),
            meta.edit.slot,
        ) {
            self.commit(Change::Trace(Patch::Set(other)));
        }
        debug_assert_eq!(mic_curve.is_some(), meta.mic_curve.is_some());
        self.traces
            .insert(meta.id, grid, columns, sweep, ir, mic_curve);
        self.commit(Change::Trace(Patch::Set(meta.clone())));
        ReplyBody::Trace(meta)
    }

    /// Calibration and mic of `input` at capture (`docs/design/q7-calibration.md` §3): the
    /// input setup's mic name with the curve applied to it, and this mic's sensitivity
    /// calibration on this input. A remote input's are its own rig's.
    pub(super) fn cal_and_mic(&self, input: u16) -> (CalState, Option<MicState>) {
        let Some(rt) = self.stream.as_ref() else {
            return (CalState::Uncalibrated, None);
        };
        let c = self.input_cal(rt, input);
        let cal = match c.spl_entry {
            Some(e) => CalState::Calibrated {
                key: e.key,
                sensitivity: e.spl.sensitivity,
                calibrated_at: e.spl.calibrated_at,
            },
            None => CalState::Uncalibrated,
        };
        let mic = self.mic_as_declared(input).map(|name| MicState {
            name,
            curve: c.curve,
        });
        (cal, mic)
    }

    /// The mic on `input`, as the rig it is on declares it.
    pub(super) fn mic_as_declared(&self, input: u16) -> Option<String> {
        let kind = if ac2_proto::model::remote_slot(input).is_some() {
            self.remote_input_kind(input)?
        } else {
            ac2_proto::cal::input_kind(&self.store.state().inputs, input)
        };
        kind.mic().map(str::to_owned)
    }

    /// The mic curve a capture of `input` puts on its trace after capture, for a trace
    /// whose columns are of the raw input (a sweep): the correction the live jobs on that
    /// input subtract, so the trace reads what a live transfer of the same input reads.
    /// `None` when the input has no curve in use.
    pub(super) fn input_after_capture(
        &self,
        input: u16,
    ) -> Option<(Box<TraceMicCurve>, Correction)> {
        let rt = self.stream.as_ref()?;
        let c = self.input_cal(rt, input);
        let applied = Box::new(TraceMicCurve {
            mic: self.mic_as_declared(input)?,
            curve: c.curve?,
            f_norm: Hz(crate::calstore::f_norm(c.spl_entry.as_ref())),
        });
        Some((applied, c.correction?.as_ref().clone()))
    }

    pub(super) fn trace_capture(
        &mut self,
        meas: MeasId,
        name: String,
        slot: Option<u8>,
        position: Option<TracePosition>,
    ) -> Result<ReplyBody, ProtoError> {
        meta::check_edit(&name, slot).map_err(invalid)?;
        let m = self.meas(meas)?.clone();
        if !m.config.kind.is_job() {
            return Err(invalid(format!(
                "{} is a sweep measurement: each run is stored as a trace already",
                m.config.name
            )));
        }
        let (captured, at_stop) = match self.jobs.get(&meas) {
            Some(j) => (
                j.capture()
                    .ok_or_else(|| invalid(fresh::no_result(&m.config.name)))?,
                None,
            ),
            None => {
                let k = self.kept.get(meas).cloned().ok_or_else(|| {
                    invalid(format!(
                        "{}: no result to capture (it has not measured with its current \
                         settings)",
                        m.config.name
                    ))
                })?;
                (k.captured, Some(k.at))
            }
        };
        // A kept result is judged as it was when its job stopped.
        if let Some(why) = captured
            .fresh
            .as_ref()
            .and_then(|f| fresh::refusal(&m.config.name, f))
        {
            return Err(invalid(why));
        }
        let super::Captured { frame, ir, .. } = captured;
        if frame.stamp.stream_epoch != self.epoch() {
            return Err(invalid("the newest result is from an earlier stream epoch"));
        }
        let (kind, columns) = ops::capture_columns(&frame.data).ok_or_else(|| {
            invalid("only transfer, spectrum and RTA measurements can be captured")
        })?;
        let grid = frame
            .stamp
            .grid_id
            .and_then(|g| self.known.grids.get(g))
            .ok_or_else(|| internal("the frame's grid is not registered"))?;
        if let MeasKind::Math { config } = &m.config.kind {
            return self.capture_math(
                &m,
                config,
                &frame,
                (kind, grid, columns),
                (name, slot),
                at_stop.as_ref(),
            );
        }
        let (delay, nudged, smoothing, depth, input): (
            Seconds,
            Seconds,
            Option<Smoothing>,
            _,
            u16,
        ) = match (&frame.data, &m.config.kind) {
            (FrameData::Tf(f), MeasKind::Transfer { config }) => (
                f.meta.delay,
                f.meta.nudged,
                f.meta.smoothing,
                Some(config.depth),
                config.measurement_input,
            ),
            (FrameData::Spec(f), MeasKind::Spectrum { config }) => (
                Seconds(0.0),
                Seconds(0.0),
                f.meta.smoothing.map(|fraction| Smoothing {
                    fraction,
                    mode: SmoothingMode::Magnitude,
                }),
                None,
                config.input,
            ),
            (_, MeasKind::Rta { config }) => (Seconds(0.0), Seconds(0.0), None, None, config.input),
            _ => {
                return Err(invalid(
                    "the measurement changed kind since its last result",
                ));
            }
        };
        let ready = settled(&m, self.delay_of(m.id), &frame);
        let (cal, mic) = match &at_stop {
            Some(a) => (a.cal.clone(), a.mic.clone()),
            None => self.cal_and_mic(input),
        };
        // A transfer function is a ratio of two inputs: no calibration applies to it.
        let cal = if kind == TraceKind::Transfer {
            CalState::Uncalibrated
        } else {
            cal
        };
        let id = self.traces.alloc();
        let mut edit = meta::new_edit(id, name, slot, TraceOwner::Meas { meas });
        // The capture holds the unsmoothed curve and shows it as the measurement did: with
        // its smoothing, and its phase where the live curve was drawn. The columns carry the
        // applied delay's compensation (`delay`, the time base); what the operator's nudges
        // added to the arrival becomes the trace's display nudge, which draws it exactly
        // there and stays visible and undoable on the trace.
        edit.smoothing = smoothing;
        edit.delay_nudge = nudged;
        let t = TraceMeta {
            id,
            edit,
            kind,
            source: TraceSource::Captured {
                meas,
                meas_name: m.config.name.clone(),
                epoch: frame.stamp.stream_epoch,
                at_sample: frame.stamp.audio_sample,
            },
            grid_id: grid.id(),
            delay,
            depth,
            lf_window: match &m.config.kind {
                MeasKind::Transfer { config } => Some(config.lf_window),
                _ => None,
            },
            spectrum: match (&frame.data, &m.config.kind) {
                (FrameData::Spec(f), MeasKind::Spectrum { config }) => {
                    Some(Box::new(SpectrumCapture {
                        window: config.window,
                        averaging: config.averaging,
                        fft: config.resolution,
                        noise: f.meta.noise.as_deref().copied(),
                        tones: crate::jobs::spectrum::captured_tones(&f.meta, config, &grid),
                    }))
                }
                _ => None,
            },
            cal,
            mic,
            mic_curve: None,
            created_at: at_stop.as_ref().map_or(WallNs(wall_ns()), |a| a.wall),
            eq_in: match &at_stop {
                Some(a) => a.eq_in.clone(),
                None => self.eq_in_live(meas),
            },
            // Only a transfer result says how full its averages are. A full average stays one
            // when a fault or a silence then holds it; a walk's point must be ready as well.
            captured_unsettled: match &frame.data {
                FrameData::Tf(f) => f.meta.filled < 1.0 || (position.is_some() && !ready),
                _ => false,
            },
            position,
            superseded: false,
        };
        let ir = ir
            .filter(|_| kind == TraceKind::Transfer)
            .and_then(transfer_ir);
        tracing::info!("trace {id} captured from measurement {meas}");
        Ok(self.add_trace(t, grid, columns, None, ir, None))
    }

    /// The name of math operand `o` as the state names it now.
    pub(super) fn operand_name(&self, o: Operand) -> String {
        match o {
            Operand::Meas { meas } => self
                .lookup(meas)
                .map_or_else(|| format!("measurement {meas}"), |(n, _)| n.to_owned()),
            Operand::Trace { trace } => self
                .store
                .state()
                .traces
                .iter()
                .find(|t| t.id == trace)
                .map_or_else(|| format!("trace {trace}"), |t| t.edit.name.clone()),
            Operand::Eq { meas, set } => self
                .meas(meas)
                .ok()
                .and_then(|m| m.eq.iter().find(|s| s.id == set))
                .map_or_else(|| format!("EQ {}", set.0), |s| s.body.name.clone()),
        }
    }

    /// `trace.capture` of a math trace: the trace names the expression and the operands
    /// that went into it (an average's operands left out at that moment are not named). A
    /// combination of several inputs, it names no single mic or calibration.
    #[allow(clippy::too_many_arguments)]
    fn capture_math(
        &mut self,
        m: &Measurement,
        config: &MathConfig,
        frame: &Frame,
        (kind, grid, columns): (TraceKind, GridDef, Columns),
        (name, slot): (String, Option<u8>),
        at_stop: Option<&super::kept::AtStop>,
    ) -> Result<ReplyBody, ProtoError> {
        let (state, delay, smoothing): (Option<&MathState>, Seconds, Option<Smoothing>) =
            match &frame.data {
                FrameData::Tf(f) => (f.meta.math.as_deref(), f.meta.delay, f.meta.smoothing),
                FrameData::Spec(f) => (
                    f.meta.math.as_deref(),
                    Seconds(0.0),
                    f.meta.smoothing.map(|fraction| Smoothing {
                        fraction,
                        mode: SmoothingMode::Magnitude,
                    }),
                ),
                FrameData::Rta(f) => (f.meta.math.as_deref(), Seconds(0.0), None),
                _ => (None, Seconds(0.0), None),
            };
        let state = state
            .ok_or_else(|| internal("the math trace's frame does not say what it combined"))?;
        let included: Vec<NamedOperand> = state
            .operands
            .iter()
            .filter(|s| s.status == OperandStatus::Included)
            .map(|s| NamedOperand {
                operand: s.operand,
                // A stopped math trace's operands as they were named when it stopped.
                name: at_stop
                    .and_then(|a| a.names.iter().find(|(o, _)| *o == s.operand))
                    .map_or_else(|| self.operand_name(s.operand), |(_, n)| n.clone()),
            })
            .collect();
        let enough = match &config.expr {
            MathExpr::Binary { .. } | MathExpr::Align { .. } => included.len() == 2,
            MathExpr::Average { .. } => included.len() >= MathConfig::MIN_AVERAGE,
        };
        if !enough || columns.mag_db.iter().all(|v| v.is_nan()) {
            return Err(refused(format!(
                "{}: its operands have no usable result together; nothing to capture",
                m.config.name
            )));
        }
        let id = self.traces.alloc();
        // Filed where the math trace is listed: under the measurement it was made on.
        let mut edit = meta::new_edit(id, name, slot, config.owner);
        edit.smoothing = smoothing;
        let t = TraceMeta {
            id,
            edit,
            kind,
            source: TraceSource::Math {
                meas: m.id,
                meas_name: m.config.name.clone(),
                epoch: frame.stamp.stream_epoch,
                at_sample: frame.stamp.audio_sample,
                expr: config.expr.clone(),
                operands: included,
                phase: state.phase,
                level_difference: state.quantity == MathQuantity::LevelDifference,
            },
            grid_id: grid.id(),
            delay,
            depth: None,
            lf_window: None,
            spectrum: None,
            cal: CalState::Uncalibrated,
            mic: None,
            mic_curve: None,
            created_at: at_stop.map_or(WallNs(wall_ns()), |a| a.wall),
            eq_in: match at_stop {
                Some(a) => a.eq_in.clone(),
                None => self.eq_in_math(config),
            },
            position: None,
            captured_unsettled: matches!(&frame.data, FrameData::Tf(f) if f.meta.filled < 1.0),
            superseded: false,
        };
        tracing::info!("trace {id} captured from math trace {}", m.id);
        Ok(self.add_trace(t, grid, columns, None, None, None))
    }

    /// `trace.get`: the trace as displayed, with its peaks under each coherence mask of
    /// `peaks`.
    pub(super) fn trace_get(
        &self,
        id: TraceId,
        peaks: &[Option<f32>],
    ) -> Result<ReplyBody, ProtoError> {
        let t = self.stored(id)?;
        if peaks.len() > TraceData::PEAK_MASKS {
            return Err(invalid(format!(
                "peaks under at most {} coherence masks at a time",
                TraceData::PEAK_MASKS
            )));
        }
        if peaks
            .iter()
            .flatten()
            .any(|b| !Measurement::coherence_mask_ok(f64::from(*b)))
        {
            return Err(invalid("a coherence mask lies between 0 and 1"));
        }
        if !peaks.is_empty() && !t.meta.kind.is_response() {
            return Err(invalid(format!(
                "trace {id} is no response: it has no peaks"
            )));
        }
        Ok(ReplyBody::TraceData(Box::new(t.data(peaks))))
    }

    pub(super) fn dynamics_table(&self, id: TraceId) -> Result<ReplyBody, ProtoError> {
        self.trace_meta(id)?;
        let d = self
            .traces
            .dynamics
            .get(&id)
            .ok_or_else(|| invalid(format!("trace {id} is not a dynamics trace")))?;
        Ok(ReplyBody::DynamicsTable(Box::new(d.table())))
    }

    pub(super) fn dynamics_envelope(
        &self,
        id: TraceId,
        input: u16,
        step: u32,
    ) -> Result<ReplyBody, ProtoError> {
        self.trace_meta(id)?;
        let d = self
            .traces
            .dynamics
            .get(&id)
            .ok_or_else(|| invalid(format!("trace {id} is not a dynamics trace")))?;
        let e = d.envelope(input, step).map_err(invalid)?;
        Ok(ReplyBody::DynamicsEnvelope(Box::new(e)))
    }

    pub(super) fn trace_update(
        &mut self,
        id: TraceId,
        edit: TraceEdit,
    ) -> Result<ReplyBody, ProtoError> {
        meta::check_values(&edit).map_err(invalid)?;
        let mut t = self.trace_meta(id)?.clone();
        if edit.owner != t.edit.owner {
            self.check_owner(edit.owner)?;
        }
        if edit.smoothing.is_some() && !ac2_traces::smooth::smoothable(t.kind) {
            return Err(invalid(
                "smoothing applies to transfer and spectrum traces only",
            ));
        }
        if !meta::lock_allows(&t.edit, &edit) {
            return Err(refused(format!(
                "trace {id} is locked; unlock it to change its curve"
            )));
        }
        t.edit = edit;
        for other in meta::take_slot(&self.store.state().traces, id, t.slot_holder(), t.edit.slot) {
            self.commit(Change::Trace(Patch::Set(other)));
        }
        self.commit(Change::Trace(Patch::Set(t.clone())));
        Ok(ReplyBody::Trace(t))
    }

    pub(super) fn trace_delete(&mut self, id: TraceId) -> Result<ReplyBody, ProtoError> {
        let t = self.trace_meta(id)?;
        if t.edit.locked {
            return Err(refused(format!("trace {id} is locked; unlock it first")));
        }
        self.check_trace_operand_delete(id)?;
        self.check_walk_trace_delete(id)?;
        self.check_eq_trace_delete(id)?;
        self.traces.remove(id);
        let rev = self.commit(Change::Trace(Patch::Deleted(id)));
        let rev = self.prune_layouts().unwrap_or(rev);
        Ok(ReplyBody::Ack { rev })
    }

    fn derived(
        &mut self,
        name: String,
        source: TraceSource,
        d: Derived,
        inputs: &[&StoredTrace],
        smoothing: Option<Smoothing>,
    ) -> Result<ReplyBody, ProtoError> {
        meta::check_edit(&name, None).map_err(invalid)?;
        let first = inputs.first().map(|t| &t.meta);
        let same = |f: &dyn Fn(&TraceMeta) -> bool| inputs.iter().all(|t| f(&t.meta));
        let cal = first.map_or(CalState::Uncalibrated, |m| m.cal.clone());
        let cal = if !ops::transfer_like(d.kind) && same(&|m| m.cal == cal) {
            cal
        } else {
            CalState::Uncalibrated
        };
        let mic = first.and_then(|m| m.mic.clone());
        let mic = if same(&|m| m.mic == mic) { mic } else { None };
        // Filed with its inputs when they share an owner, else in the imported group.
        let owner = first.map_or(TraceOwner::Imported, |m| m.edit.owner);
        let owner = if same(&|m| m.edit.owner == owner) {
            owner
        } else {
            TraceOwner::Imported
        };
        let id = self.traces.alloc();
        let mut edit = meta::new_edit(id, name, None, owner);
        edit.smoothing = smoothing;
        let t = TraceMeta {
            id,
            edit,
            kind: d.kind,
            source,
            grid_id: d.grid.id(),
            delay: d.delay,
            depth: None,
            lf_window: None,
            spectrum: None,
            cal,
            mic,
            mic_curve: None,
            created_at: WallNs(wall_ns()),
            eq_in: Vec::new(),
            position: None,
            captured_unsettled: false,
            superseded: false,
        };
        Ok(self.add_trace(t, d.grid, d.columns, None, None, None))
    }

    pub(super) fn trace_average(
        &mut self,
        ids: &[TraceId],
        method: AverageMethod,
        reference: DelayReference,
        name: String,
    ) -> Result<ReplyBody, ProtoError> {
        // Applied mic curves go into the inputs' columns (and their `mic`), so the result
        // says which curve its columns carry.
        let inputs = ids
            .iter()
            .map(|id| self.stored(*id).map(|t| mic::bake(&t)))
            .collect::<Result<Vec<_>, _>>()?;
        let refs: Vec<&StoredTrace> = inputs.iter().collect();
        let d = ops::average(&refs, method, reference).map_err(|e| op_err(&e))?;
        let source = TraceSource::Average {
            traces: ids.to_vec(),
            method,
            reference,
            level_difference: refs.iter().any(|t| t.meta.level_difference()),
        };
        let smoothing = common_smoothing(&refs, d.kind);
        self.derived(name, source, d, &refs, smoothing)
    }

    /// `trace.import` of a complete upload, used up whatever the outcome, except a refusal
    /// the client answers with other options (`pick_channel`, `bad_options`): it retries on
    /// the same upload, or ends it with `file.upload_abort`. The readers take the file
    /// whole, so it is read into memory here.
    pub(super) fn trace_import(
        &mut self,
        client: &Peer,
        transfer: TransferId,
        format: ImportFormat,
        role: ImportRole,
        ir: Option<IrImport>,
        owner: TraceOwner,
    ) -> Result<ReplyBody, ProtoError> {
        let (file, content) = self.transfers.upload_bytes(client, transfer)?;
        let file_name = super::transfer::client_file(&file);
        let r = self.import_trace_file(file_name, format, role, ir, &content, owner);
        let retry = matches!(
            &r,
            Err(ProtoError {
                detail: Some(ErrorDetail::Import {
                    problem: ImportProblem::PickChannel | ImportProblem::BadOptions,
                    ..
                }),
                ..
            })
        );
        if !retry {
            self.transfers.remove(transfer);
        }
        r
    }

    /// The file `file_name` read as a new trace.
    pub(super) fn import_trace_file(
        &mut self,
        file_name: String,
        format: ImportFormat,
        role: ImportRole,
        ir: Option<IrImport>,
        content: &[u8],
        owner: TraceOwner,
    ) -> Result<ReplyBody, ProtoError> {
        self.check_owner(owner)?;
        let imp = ac2_traces::import_file(content, format, role, ir).map_err(import_err)?;
        let name = imp.name.clone().unwrap_or_else(|| {
            std::path::Path::new(&file_name)
                .file_stem()
                .map_or_else(|| file_name.clone(), |s| s.to_string_lossy().into_owned())
        });
        // A name read from a file follows the rule of a name typed: one line, bounded.
        let name = ac2_proto::printable::printable(&name, meta::MAX_NAME);
        let name = if name.trim().is_empty() {
            "imported".to_owned()
        } else {
            name
        };
        let id = self.traces.alloc();
        let t = TraceMeta {
            id,
            edit: meta::new_edit(id, name, None, owner),
            kind: imp.kind,
            source: TraceSource::Imported {
                file_name,
                format: imp.format,
                notes: imp.notes,
                ir_file: imp.ir_file,
                level_difference: imp.level_difference,
            },
            grid_id: imp.grid.id(),
            delay: imp.delay.unwrap_or(Seconds(0.0)),
            depth: None,
            lf_window: None,
            spectrum: imp.spectrum,
            cal: CalState::Uncalibrated,
            mic: None,
            mic_curve: None,
            created_at: WallNs(wall_ns()),
            eq_in: Vec::new(),
            position: None,
            captured_unsettled: false,
            superseded: false,
        };
        tracing::info!("trace {id} imported ({} rows)", imp.rows);
        self.traces.set_dynamics(id, imp.dynamics);
        self.traces.set_level_steps(id, imp.level_steps);
        Ok(self.add_trace(t, imp.grid, imp.columns, imp.sweep, imp.ir, None))
    }

    /// `trace.target`: a target curve made from its parameters, filed under `owner` as an
    /// import is.
    pub(super) fn trace_target(
        &mut self,
        curve: TargetCurve,
        name: String,
        owner: TraceOwner,
    ) -> Result<ReplyBody, ProtoError> {
        meta::check_edit(&name, None).map_err(invalid)?;
        self.check_owner(owner)?;
        let (grid, columns) = ac2_traces::target::generate(&curve).map_err(invalid)?;
        let id = self.traces.alloc();
        let t = TraceMeta {
            id,
            edit: meta::new_edit(id, name, None, owner),
            kind: TraceKind::Target,
            source: TraceSource::Generated { curve },
            grid_id: grid.id(),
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
            superseded: false,
        };
        tracing::info!("trace {id}: target curve generated ({curve:?})");
        Ok(self.add_trace(t, grid, columns, None, None, None))
    }

    /// `trace.mic_curve`: puts the curve the calibration store holds for `mic` on the
    /// trace (a display edit), or takes the applied one off (`None`).
    pub(super) fn trace_mic_curve(
        &mut self,
        id: TraceId,
        curve: Option<MicCurveId>,
    ) -> Result<ReplyBody, ProtoError> {
        let mut t = self.trace_meta(id)?.clone();
        mic::check(&t).map_err(|e| {
            let code = match e {
                MicCurveError::Target => ErrorCode::Invalid,
                MicCurveError::InColumns { .. } | MicCurveError::Locked => ErrorCode::Refused,
            };
            perr(code, format!("trace {id}: {e}"))
        })?;
        let Some(m) = curve else {
            if t.mic_curve.is_none() {
                return Err(missing(format!(
                    "trace {id} has no mic curve applied after capture"
                )));
            }
            t.mic_curve = None;
            self.traces.set_mic_curve(id, None);
            self.commit(Change::Trace(Patch::Set(t.clone())));
            self.restart_maths_naming(Operand::Trace { trace: id });
            tracing::info!("trace {id}: mic curve removed");
            return Ok(ReplyBody::Trace(t));
        };
        let st = self.store.state();
        let curve_ref = ac2_proto::cal::curve(&st.mics, &m.mic, &m.label)
            .ok_or_else(|| {
                let stored = ac2_proto::cal::mic(&st.mics, &m.mic).map_or_else(
                    || "none".to_owned(),
                    |x| {
                        x.curves
                            .iter()
                            .map(|c| c.label.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    },
                );
                missing(format!(
                    "no mic curve {:?} for mic {:?} in the mic library (stored: {stored}; \
                     import one with `ac2 cal curve import`)",
                    m.label, m.mic
                ))
            })?
            .clone();
        let Some(points) = self.cal.curve(&m.mic, &m.label).cloned() else {
            return Err(internal(format!(
                "the mic curve {:?} of {:?} has no points",
                m.label, m.mic
            )));
        };
        // Normalised where the trace's level calibration was read (the calibrator tone was
        // read uncorrected, so 0 dB there counts nothing twice), else where the mic's newest
        // calibration was, else at 1 kHz — the live rule (Q7 §3).
        let trace_cal = match &t.cal {
            CalState::Calibrated { key, .. } => st.calibrations.iter().find(|e| e.key == *key),
            CalState::Uncalibrated => None,
        };
        let f_norm = crate::calstore::f_norm(trace_cal.or_else(|| {
            st.calibrations
                .iter()
                .filter(|e| e.key.mic == m.mic)
                .max_by_key(|e| e.spl.calibrated_at)
        }));
        t.mic_curve = Some(Box::new(TraceMicCurve {
            mic: m.mic.clone(),
            curve: curve_ref,
            f_norm: Hz(f_norm),
        }));
        self.traces
            .set_mic_curve(id, Some(points.normalised(f_norm)));
        self.commit(Change::Trace(Patch::Set(t.clone())));
        // The curve corrects the trace's columns as a math trace combines them.
        self.restart_maths_naming(Operand::Trace { trace: id });
        tracing::info!("trace {id}: mic curve of {m:?} applied (0 dB at {f_norm} Hz)");
        Ok(ReplyBody::Trace(t))
    }

    /// The file is offered as a download: a dynamics trace's envelopes alone outgrow one
    /// ctrl message.
    pub(super) fn trace_export(
        &mut self,
        client: &Peer,
        id: TraceId,
        format: ExportFormat,
    ) -> Result<ReplyBody, ProtoError> {
        let t = self.stored(id)?;
        let (file_name, data) = match format {
            ExportFormat::Ac2Csv => (
                meta::file_name(&t.meta.edit.name, "csv"),
                text::export_csv(&t).into_bytes(),
            ),
            ExportFormat::IrWav => (
                meta::file_name(&t.meta.edit.name, "wav"),
                ac2_traces::ir_wav::export(&t)
                    .map_err(|e| invalid(format!("{}: {e}", t.meta.edit.name)))?,
            ),
        };
        self.offer_download(client, file_name, &data)
    }
}

/// Whether `frame` of `m` (with its delay `d`) is a settled average: every stage full, no
/// fault refusing its blocks, computed under the current configuration and delay (a frame
/// of an older stamp was averaged at another arrival) and no ambiguous arrival waiting for
/// the operator's pick.
fn settled(m: &Measurement, d: Option<&ac2_proto::model::Delay>, frame: &Frame) -> bool {
    let FrameData::Tf(f) = &frame.data else {
        return false;
    };
    let current = d.map_or(m.config_rev, |d| d.rev.max(m.config_rev));
    f.meta.filled >= 1.0
        && frame.stamp.protection.0 & OperandStatus::REFUSING.0 == 0
        && frame.stamp.config_rev == current
        && !d.is_some_and(|d| d.awaiting_pick)
}
