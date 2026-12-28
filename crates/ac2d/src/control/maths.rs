//! Math traces: their configuration checks, their operands' invariants, and the stored
//! operands' columns they start with (`docs/design/math-traces.md`).
//!
//! A math trace names its operands by id. That holds for as long as it exists: a live
//! operand cannot be deleted, turned into another kind or moved to another grid, and a
//! stored one cannot be deleted, while a math trace names it — it would silently
//! stop meaning what its name says. The operator edits the math trace first.

use std::sync::Arc;

use ac2_core::align::overlap::overlap;
use ac2_core::grid::LogGrid;
use ac2_proto::frame::{CodedFrame, Frame, FrameData};
use ac2_proto::grid::{BinColumns, GridDef};
use ac2_proto::model::{
    ALIGN_MAX_DELAY_LIMIT, AlignBand, AverageMethod, MathConfig, MathDomain, MathExpr, MathOp,
    MathReference, MeasKind, Measurement, Operand, TraceKind, TraceMeta,
};
use ac2_proto::units::{EqSetId, Hz, MeasId, StreamEpoch, TraceId};
use ac2_proto::{ProtoError, ReplyBody};
use ac2_traces::math::trace_on_grid;

use super::{Control, static_grid};
use crate::jobs::math::{Grids, Held, is_filter, needs_shared_time_base};
use crate::jobs::tf_smooth::resmooth;
use crate::util::{invalid, missing, refused};

/// A stored operand's columns, or `None` for a live one.
type StoredOperand = Option<Arc<Held>>;

const LEVEL_RATIO: &str = "spectra and RTA bands are levels: they take − (level difference) \
    and + (power sum) of two levels; × and ÷ put a level through a filter, B a stored transfer \
    function (an imported impulse response, a captured transfer function)";

/// Checks of a math trace's configuration that need no other entity.
/// A new average starts with two operands: one curve is not an average. An existing one may
/// shrink below that ([`validate`]).
pub(super) fn new_average_has_two(kind: &MeasKind) -> Result<(), ProtoError> {
    if let MeasKind::Math { config } = kind
        && let MathExpr::Average { of, .. } = &config.expr
        && of.len() < MathConfig::MIN_AVERAGE
    {
        return Err(invalid(format!(
            "a new average has at least {} operands",
            MathConfig::MIN_AVERAGE
        )));
    }
    Ok(())
}

pub(super) fn validate(c: &MathConfig) -> Result<(), ProtoError> {
    let operands = c.expr.operands();
    // An EQ set is a filter a curve goes through: only ever the B of a transfer ×.
    let eq_ok = match &c.expr {
        MathExpr::Binary { a, op, b } => {
            !matches!(a, Operand::Eq { .. })
                && (!matches!(b, Operand::Eq { .. })
                    || (*op == MathOp::Multiply && c.domain == MathDomain::Transfer))
        }
        MathExpr::Average { .. } | MathExpr::Align { .. } => {
            !operands.iter().any(|o| matches!(o, Operand::Eq { .. }))
        }
    };
    if !eq_ok {
        return Err(invalid(
            "an EQ set is a filter: it is only the B of a transfer function × (A × EQ)",
        ));
    }
    match &c.expr {
        MathExpr::Binary { a, op, b } => {
            if a == b {
                return Err(invalid("A and B are the same operand"));
            }
            // × and ÷ of levels take a stored transfer function as B (a filter); whether B
            // is one is checked against the state (`check_operands`).
            if c.domain != MathDomain::Transfer
                && matches!(op, MathOp::Divide | MathOp::Multiply)
                && !matches!(b, Operand::Trace { .. })
            {
                return Err(invalid(LEVEL_RATIO));
            }
        }
        MathExpr::Average { of, method } => {
            // Fewer than two are accepted here: an average once made keeps its math trace (and
            // the panes showing it) while a spatial walk's redos leave it fewer positions, and
            // the job shows FEW_OPERANDS. A new one needs two (`new_average_has_two`).
            if of.len() > MathConfig::MAX_AVERAGE {
                return Err(invalid(format!(
                    "an average has at most {} operands",
                    MathConfig::MAX_AVERAGE
                )));
            }
            for (i, o) in of.iter().enumerate() {
                if of[..i].contains(o) {
                    return Err(invalid(format!("{} is listed twice", operand_word(*o))));
                }
            }
            if c.domain != MathDomain::Transfer && *method != AverageMethod::Power {
                return Err(invalid("spectra and RTA bands average on power only"));
            }
        }
        MathExpr::Align {
            a,
            b,
            band,
            max_delay,
        } => {
            if a == b {
                return Err(invalid("A and B are the same operand"));
            }
            if c.domain != MathDomain::Transfer {
                return Err(invalid(
                    "an alignment compares the phase of two transfer functions; levels have none",
                ));
            }
            if !band.is_valid() {
                return Err(invalid(
                    "the overlap band needs 0 < from < to (Hz): where both systems play",
                ));
            }
            if !(max_delay.0 > 0.0 && max_delay.0 <= ALIGN_MAX_DELAY_LIMIT.0) {
                return Err(invalid(format!(
                    "the largest delay searched is above 0 and at most {} ms",
                    ALIGN_MAX_DELAY_LIMIT.0 * 1e3
                )));
            }
        }
    }
    match c.reference {
        MathReference::Operand { operand } if !operands.contains(&operand) => {
            return Err(invalid(format!(
                "the phase reference, {}, is not an operand",
                operand_word(operand)
            )));
        }
        MathReference::Fixed { delay } if !delay.0.is_finite() => {
            return Err(invalid("the reference delay must be finite"));
        }
        _ => {}
    }
    if c.smoothing.is_some() && c.domain == MathDomain::Rta {
        return Err(invalid(
            "RTA bands are fractional-octave already: no smoothing",
        ));
    }
    Ok(())
}

impl Control {
    /// `align.overlap`: where `a` and `b` overlap, as displayed.
    pub(super) fn align_overlap(&self, a: Operand, b: Operand) -> Result<ReplyBody, ProtoError> {
        let (a, b) = (self.magnitude(a)?, self.magnitude(b)?);
        let band = a.zip(b).and_then(|((ga, a), (gb, b))| {
            let freqs = ga.centres();
            // Two grids have no columns in common to compare.
            if freqs != gb.centres() {
                return None;
            }
            let (lo, hi) = overlap(&freqs, &a, &b)?;
            Some(AlignBand {
                lo_hz: Hz(lo),
                hi_hz: Hz(hi),
            })
        });
        Ok(ReplyBody::AlignOverlap { band })
    }

    /// Transfer curve `o`'s grid and magnitude, dB, as displayed; `None` for a measurement
    /// without a result.
    fn magnitude(&self, o: Operand) -> Result<Option<(GridDef, Vec<f32>)>, ProtoError> {
        let no_transfer = |name: &str| invalid(format!("{name} is no transfer function"));
        match o {
            Operand::Trace { trace } => {
                let t = self.stored(trace)?;
                if trace_domain(t.meta.kind) != Some(MathDomain::Transfer) {
                    return Err(no_transfer(&t.meta.edit.name));
                }
                let mag = t.display_columns().mag_db;
                Ok(Some((t.grid, mag)))
            }
            Operand::Meas { meas } => {
                let m = self.meas(meas)?;
                if !matches!(m.config.kind, MeasKind::Transfer { .. }) {
                    return Err(no_transfer(&m.config.name));
                }
                let result = match self.jobs.get(&meas) {
                    Some(j) => j.capture(),
                    None => self.kept.get(meas).map(|k| k.captured.clone()),
                };
                let Some(frame) = result.map(|c| c.frame) else {
                    return Ok(None);
                };
                let grid = frame.stamp.grid_id.and_then(|g| self.known.grids.get(g));
                let (FrameData::Tf(raw), Some(GridDef::Log { ppo, k_min, k_max })) =
                    (&frame.data, grid)
                else {
                    return Ok(None);
                };
                let shown = Frame {
                    data: FrameData::Tf(resmooth(raw, LogGrid { ppo, k_min, k_max })),
                    ..frame.clone()
                };
                // Of the values the app draws, which hold hundredths of a dB.
                let shown = CodedFrame::from_frame(&shown)
                    .ok()
                    .and_then(|c| c.to_frame().ok());
                Ok(match shown.map(|f| f.data) {
                    Some(FrameData::Tf(tf)) => Some((GridDef::Log { ppo, k_min, k_max }, tf.mag)),
                    _ => None,
                })
            }
            Operand::Eq { .. } => Err(no_transfer(&operand_word(o))),
        }
    }
}

/// `measurement 3`, `trace 7`.
fn operand_word(o: Operand) -> String {
    match o {
        Operand::Meas { meas } => format!("measurement {meas}"),
        Operand::Trace { trace } => format!("trace {trace}"),
        Operand::Eq { set, .. } => format!("EQ set {}", set.0),
    }
}

/// The domain a stored trace of `kind` belongs to, if any.
fn trace_domain(kind: TraceKind) -> Option<MathDomain> {
    match kind {
        TraceKind::Transfer | TraceKind::Sweep | TraceKind::Target => Some(MathDomain::Transfer),
        TraceKind::Spectrum { .. } => Some(MathDomain::Spectrum),
        TraceKind::Rta { .. } => Some(MathDomain::Rta),
        TraceKind::Dynamics | TraceKind::LevelSteps => None,
    }
}

fn domain_word(d: MathDomain) -> &'static str {
    match d {
        MathDomain::Transfer => "transfer functions",
        MathDomain::Spectrum => "spectra",
        MathDomain::Rta => "RTA bands",
    }
}

/// What the math trace's operands are, looked up in the state.
pub(super) struct Lookup<'a> {
    pub(super) meas: &'a dyn Fn(MeasId) -> Option<(&'a str, &'a MeasKind)>,
    pub(super) trace: &'a dyn Fn(TraceId) -> Option<(&'a TraceMeta, GridDef)>,
    /// Whether measurement `meas` holds EQ set `set`.
    pub(super) eq: &'a dyn Fn(MeasId, EqSetId) -> bool,
    /// The current stream epoch, the time base of every live operand; `None` skips the
    /// time-base checks (a session being loaded starts a new epoch: its math traces say
    /// per frame which operands share it).
    pub(super) epoch: Option<StreamEpoch>,
}

/// Checks math trace `own`'s operands (`None` while it is being created) against the
/// state and returns the grid its result has without a stream (a transfer result's), if
/// one is known yet.
pub(super) fn check_operands(
    own: Option<MeasId>,
    c: &MathConfig,
    l: &Lookup<'_>,
) -> Result<Option<GridDef>, ProtoError> {
    let mut live_grid: Option<(GridDef, String)> = None;
    let mut stored_grid: Option<GridDef> = None;
    let mut time_bases: Vec<(Option<StreamEpoch>, String)> = Vec::new();
    let want = domain_word(c.domain);
    let ratio = matches!(
        c.expr,
        MathExpr::Binary {
            op: MathOp::Divide | MathOp::Multiply,
            ..
        }
    );
    let filter = is_filter(c);
    for (k, o) in c.expr.operands().into_iter().enumerate() {
        match o {
            Operand::Meas { meas } => {
                if Some(meas) == own {
                    return Err(invalid("a math trace cannot be its own operand"));
                }
                let (name, kind) =
                    (l.meas)(meas).ok_or_else(|| missing(format!("no measurement {meas}")))?;
                let ok = matches!(
                    (kind, c.domain),
                    (MeasKind::Transfer { .. }, MathDomain::Transfer)
                        | (MeasKind::Spectrum { .. }, MathDomain::Spectrum)
                        | (MeasKind::Rta { .. }, MathDomain::Rta)
                );
                if let MeasKind::Math { .. } = kind {
                    return Err(invalid(format!(
                        "{name} is a math trace: capture it (Ctrl+1…9, `ac2 trace capture`) \
                         and use the stored trace"
                    )));
                }
                if !ok {
                    return Err(invalid(format!(
                        "{name} is not one of the {want} this math trace combines"
                    )));
                }
                if let Some(g) = static_grid(kind) {
                    match &live_grid {
                        None => live_grid = Some((g, name.to_owned())),
                        Some((first, first_name)) if *first != g => {
                            return Err(invalid(format!(
                                "{name} and {first_name} have different grids; live transfer \
                                 operands share one"
                            )));
                        }
                        Some(_) => {}
                    }
                }
                time_bases.push((l.epoch, name.to_owned()));
            }
            Operand::Trace { trace } => {
                let (t, g) =
                    (l.trace)(trace).ok_or_else(|| missing(format!("no trace {trace}")))?;
                let name = &t.edit.name;
                if filter && k == 1 {
                    // The filter: any stored transfer function, on its own grid.
                    if trace_domain(t.kind) != Some(MathDomain::Transfer) {
                        return Err(invalid(format!("{name}: {LEVEL_RATIO}")));
                    }
                    continue;
                }
                if trace_domain(t.kind) != Some(c.domain) {
                    return Err(invalid(format!(
                        "{name} is not one of the {want} this math trace combines"
                    )));
                }
                if t.kind == TraceKind::Target && !ratio {
                    return Err(invalid(format!(
                        "{name} is a target curve (magnitude only): compare with it by ÷"
                    )));
                }
                if c.domain != MathDomain::Transfer {
                    // Band powers and FFT bins do not interpolate.
                    match &stored_grid {
                        None => stored_grid = Some(g.clone()),
                        Some(first) if *first != g => {
                            return Err(invalid(format!(
                                "{name} is on another bin grid or band layout than the other \
                                 stored operands"
                            )));
                        }
                        Some(_) => {}
                    }
                } else if stored_grid.is_none() {
                    stored_grid = Some(g);
                }
                time_bases.push((t.source.shared_epoch(), name.clone()));
            }
            Operand::Eq { meas, set } => {
                if !(l.eq)(meas, set) {
                    return Err(missing(format!(
                        "measurement {meas} has no EQ set {}",
                        set.0
                    )));
                }
                if c.owner != (ac2_proto::model::TraceOwner::Meas { meas }) {
                    return Err(invalid(
                        "a prediction after an EQ set is listed under the set's measurement",
                    ));
                }
            }
        }
    }
    if needs_shared_time_base(c) && l.epoch.is_some() {
        let first = time_bases.first().and_then(|t| t.0);
        if let Some((_, name)) = time_bases.iter().find(|(t, _)| t.is_none() || *t != first) {
            return Err(invalid(format!(
                "{name} shares no time base with the other operands (an import, or a capture \
                 from an earlier audio I/O): their relative arrival is unknown, so they \
                 cannot be summed, differenced, aligned or averaged with phase; use ÷, ×, \
                 or a power average"
            )));
        }
    }
    Ok(match c.domain {
        MathDomain::Transfer => live_grid.map(|(g, _)| g).or(stored_grid),
        // A live spectrum's or RTA's grid depends on the stream's rate.
        MathDomain::Spectrum | MathDomain::Rta if !has_live(c) => stored_grid,
        MathDomain::Spectrum | MathDomain::Rta => None,
    })
}

fn has_live(c: &MathConfig) -> bool {
    c.expr
        .operands()
        .iter()
        .any(|o| matches!(o, Operand::Meas { .. }))
}

/// The display grid of a spectrum's every-bin grid, with each display column's first bin.
pub(super) fn spectrum_display(g: &GridDef) -> Option<(GridDef, Vec<u32>)> {
    let GridDef::Linear { fs, n } = g else {
        return None;
    };
    let ppo = crate::jobs::spectrum::DISPLAY_PPO;
    let cols = BinColumns::new(fs.0, *n, ppo);
    Some((
        GridDef::LogBins {
            fs: *fs,
            n: *n,
            ppo,
        },
        cols.first_bin,
    ))
}

impl Control {
    /// Name and kind of measurement `id`.
    pub(super) fn lookup(&self, id: MeasId) -> Option<(&str, &MeasKind)> {
        self.store
            .state()
            .measurements
            .iter()
            .find(|m| m.id == id)
            .map(|m| (m.config.name.as_str(), &m.config.kind))
    }

    /// Metadata and grid of stored trace `id`.
    fn trace_lookup(&self, id: TraceId) -> Option<(&TraceMeta, GridDef)> {
        let t = self.store.state().traces.iter().find(|t| t.id == id)?;
        let (g, _) = self.traces.get(id)?;
        Some((t, g.clone()))
    }

    /// The grid of `kind` for measurement `own` without a stream: a transfer's own, a
    /// transfer math trace's operands'.
    pub(super) fn grid_of(
        &self,
        own: Option<MeasId>,
        kind: &MeasKind,
    ) -> Result<Option<GridDef>, ProtoError> {
        match kind {
            MeasKind::Math { config } => {
                let meas = |m| self.lookup(m);
                let trace = |t| self.trace_lookup(t);
                let eq = |m, s| {
                    self.meas(m)
                        .is_ok_and(|m: &Measurement| m.eq.iter().any(|x| x.id == s))
                };
                check_operands(
                    own,
                    config,
                    &Lookup {
                        meas: &meas,
                        trace: &trace,
                        eq: &eq,
                        epoch: Some(self.epoch()),
                    },
                )
            }
            k => Ok(static_grid(k)),
        }
    }

    /// The grids of math trace `own` on the open stream at `fs`, and its stored
    /// operands' columns on them (`None` for a live operand), in expression order.
    pub(super) fn math_setup(
        &self,
        own: MeasId,
        c: &MathConfig,
        fs: u32,
    ) -> Result<(Grids, Vec<StoredOperand>), ProtoError> {
        let static_grid = self.grid_of(Some(own), &MeasKind::Math { config: c.clone() })?;
        let mut grid: Option<(GridDef, String)> = static_grid.map(|g| (g, String::new()));
        let operands = c.expr.operands();
        // Live spectra and RTA: their grids at this rate, all equal.
        for o in &operands {
            let Operand::Meas { meas } = o else {
                continue;
            };
            let Some((name, kind)) = self.lookup(*meas) else {
                continue;
            };
            let g = match kind {
                MeasKind::Spectrum { config } => crate::jobs::spectrum::capture_grid(config, fs),
                MeasKind::Rta { config } => {
                    let bank = crate::jobs::rta::bank(config, fs).map_err(invalid)?;
                    crate::jobs::rta::grid(config, &bank)
                }
                _ => continue,
            };
            match &grid {
                None => grid = Some((g, name.to_owned())),
                Some((first, first_name)) if *first != g => {
                    return Err(invalid(format!(
                        "{name} and {first_name} have different {}; level math needs one",
                        if c.domain == MathDomain::Rta {
                            "band layouts"
                        } else {
                            "FFT lengths"
                        }
                    )));
                }
                Some(_) => {}
            }
        }
        // An average left without operands (a walk's redos) keeps the grid it had.
        let grid = grid.or_else(|| {
            operands
                .is_empty()
                .then(|| self.meas(own).ok()?.grid_id)
                .flatten()
                .and_then(|g| self.known.grids.get(g))
                .map(|g| (g, String::new()))
        });
        let (grid, _) = grid.ok_or_else(|| invalid("a math trace needs operands"))?;
        let freqs = grid.centres();
        let mut stored = Vec::with_capacity(operands.len());
        for o in &operands {
            if let Operand::Eq { meas, set } = o {
                stored.push(Some(Arc::new(self.eq_held(*meas, *set, c, &grid)?)));
                continue;
            }
            let Operand::Trace { trace } = o else {
                stored.push(None);
                continue;
            };
            let t = self.stored(*trace)?;
            let stale: Vec<_> = t.meta.stale.iter().flat_map(|s| s.ranges()).collect();
            if is_filter(c) && operands.get(1) == Some(o) {
                // The filter's gain on the level's columns; it has no level scale.
                let mag_db = ac2_traces::math::filter_gain_on_grid(&t, &grid, &freqs);
                stored.push(Some(Arc::new(Held {
                    columns: ac2_traces::Columns {
                        mag_db,
                        phase_deg: None,
                        coherence: None,
                    },
                    delay: 0.0,
                    time_base: None,
                    scale: None,
                    level: None,
                    weighting: None,
                    level_difference: false,
                    mic_curve: false,
                    stale,
                })));
                continue;
            }
            if c.domain != MathDomain::Transfer && t.grid != grid {
                return Err(invalid(format!(
                    "{} is on another bin grid or band layout than the live operands (band \
                     powers and FFT bins do not interpolate)",
                    t.meta.edit.name
                )));
            }
            let (scale, level, weighting) = match t.meta.kind {
                TraceKind::Spectrum { scale, level } => (Some(scale), Some(level), None),
                TraceKind::Rta { scale, weighting } => (Some(scale), None, weighting),
                _ => (None, None, None),
            };
            let mic_curve = t.meta.mic_curve.is_some()
                || t.meta.mic.as_ref().is_some_and(|m| m.curve.is_some());
            stored.push(Some(Arc::new(Held {
                columns: trace_on_grid(&t, &grid, &freqs),
                delay: t.meta.delay.0,
                time_base: t.meta.source.shared_epoch(),
                scale,
                level,
                weighting,
                level_difference: t.meta.level_difference(),
                mic_curve,
                stale,
            })));
        }
        let display = match c.domain {
            MathDomain::Spectrum => spectrum_display(&grid),
            MathDomain::Transfer | MathDomain::Rta => None,
        };
        Ok((Grids { grid, display }, stored))
    }

    /// The math traces naming `o`.
    pub(super) fn maths_naming(&self, o: Operand) -> Vec<&Measurement> {
        self.store
            .state()
            .measurements
            .iter()
            .filter(|m| match &m.config.kind {
                MeasKind::Math { config } => config.expr.names(o),
                _ => false,
            })
            .collect()
    }

    /// Restarts the running math traces naming `o`, so they take its columns as they are
    /// now (a stored operand's mic curve changed). One that cannot start again is stopped
    /// and says why in the log.
    pub(super) fn restart_maths_naming(&mut self, o: Operand) {
        if self.stream.is_none() {
            return;
        }
        let running: Vec<Measurement> = self
            .maths_naming(o)
            .into_iter()
            .filter(|m| m.running)
            .cloned()
            .collect();
        for m in running {
            self.stop_job(m.id);
            if let Err(e) = self.start_job(&m) {
                tracing::warn!("math trace {} not restarted: {}", m.id, e.msg);
            }
        }
    }

    fn named_by(&self, o: Operand) -> Result<(), ProtoError> {
        match self.maths_naming(o).first() {
            None => Ok(()),
            Some(m) => Err(refused(format!(
                "{} is an operand of the math trace {}; edit it there first",
                operand_word(o),
                m.config.name
            ))),
        }
    }

    /// Refuses deleting trace `trace` while a math trace names it.
    pub(super) fn check_trace_operand_delete(&self, trace: TraceId) -> Result<(), ProtoError> {
        self.named_by(Operand::Trace { trace })
    }

    /// Refuses changing measurement `meas` into another kind or onto another grid (another
    /// FFT length, another band layout) while a math trace names it.
    pub(super) fn check_operand_update(
        &self,
        meas: MeasId,
        new: &MeasKind,
    ) -> Result<(), ProtoError> {
        let Some(a) = self
            .maths_naming(Operand::Meas { meas })
            .first()
            .map(|a| a.config.name.clone())
        else {
            return Ok(());
        };
        let same_shape = match (self.lookup(meas).map(|(_, k)| k), new) {
            (Some(old @ MeasKind::Transfer { .. }), MeasKind::Transfer { .. }) => {
                static_grid(old) == static_grid(new)
            }
            (Some(MeasKind::Spectrum { config: a }), MeasKind::Spectrum { config: b }) => {
                a.resolution == b.resolution
            }
            (Some(MeasKind::Rta { config: a }), MeasKind::Rta { config: b }) => {
                a.fraction == b.fraction && a.f_lo == b.f_lo && a.f_hi == b.f_hi
            }
            _ => false,
        };
        if same_shape {
            Ok(())
        } else {
            Err(refused(format!(
                "measurement {meas} is an operand of the math trace {a}: it keeps its \
                 kind and grid; edit the math trace first"
            )))
        }
    }
}
