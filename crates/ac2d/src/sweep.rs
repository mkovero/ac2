//! Sweep measurement (`ir.capture`, `docs/design/sweep-distortion.md`): what a run needs
//! between the control thread, the recorder job and the analysis thread, and the conversion
//! of the core analysis into a stored trace.

use ac2_core::grid::LogGrid;
use ac2_core::room::{BandMetrics, Metric, Refusal};
use ac2_core::sweep::{
    CrosstalkAnalysis, DEFAULT_MAX_ORDER, FLOOR_MARGIN_DB, SweepAnalysis, SweepError, SweepSpec,
    SweepTiming,
};
use ac2_proto::model::{
    CrosstalkCurve, DistortionCurve, EssSpec, FreqRange, HarmonicCurve, LfHarmonics, Resolution,
    RoomAcoustics, RoomBand, RoomRefusal, RoomValue, SweepData, SweepFailure, SweepInfo,
    SweepUnresolved, TraceIr, Unresolved,
};
use ac2_proto::units::{Db, Hz, Seconds};
use ac2_proto::{GridDef, ProtoError};
use ac2_traces::columns::Columns;

use crate::conv;
use crate::util::invalid;

/// Recorded before the first sweep can have arrived: the output → input latency allowance,
/// seconds. A longer latency cuts the last sweep's silence and the analysis says so.
pub(crate) const LEAD_S: f64 = 1.0;

/// Every input of one run, sample-aligned: the reference, each measurement input in the
/// run's order, then each crosstalk input in the run's order.
#[derive(Debug)]
pub(crate) struct Recording {
    pub(crate) reference: Vec<f32>,
    pub(crate) measurements: Vec<Vec<f32>>,
}

/// The analysis setup of a request at `fs`.
pub(crate) fn spec(
    sweep: EssSpec,
    level_dbfs: f64,
    gate: Option<Seconds>,
    tail: Option<Seconds>,
    lf_harmonics: LfHarmonics,
    resolution: Resolution,
    fs: f64,
) -> Result<(SweepSpec, SweepTiming), ProtoError> {
    let ess = conv::ess(sweep);
    if !(ess.start_hz.is_finite() && ess.end_hz.is_finite() && ess.start_hz > 0.0)
        || ess.end_hz <= ess.start_hz
    {
        return Err(invalid(
            "the sweep must run up from a positive start frequency",
        ));
    }
    let spec = SweepSpec {
        ess,
        level_dbfs,
        sample_rate: fs,
        max_order: DEFAULT_MAX_ORDER,
        gate_s: gate.map(|g| g.0),
        tail_s: tail.map(|t| t.0),
        grid: LogGrid::covering(resolution.ppo(), ess.start_hz, ess.end_hz),
        lf_harmonics: conv::lf_harmonics(lf_harmonics),
    };
    let timing = SweepTiming::new(&spec).map_err(|e| invalid(e.to_string()))?;
    Ok((spec, timing))
}

/// The grid of a sweep trace analysed with `spec`.
pub(crate) fn grid(spec: &SweepSpec) -> GridDef {
    GridDef::Log {
        ppo: spec.grid.ppo,
        k_min: spec.grid.k_min,
        k_max: spec.grid.k_max,
    }
}

/// Why an analysis failed, as a run's failure.
pub(crate) fn failure(e: &SweepError) -> SweepFailure {
    match e {
        SweepError::NoReference { .. } => SweepFailure::NoReference,
        SweepError::NoSignal | SweepError::NoArrival { .. } => SweepFailure::NoStimulus,
        _ => SweepFailure::Analysis,
    }
}

fn f32s(v: &[f64]) -> Vec<f32> {
    v.iter().map(|x| *x as f32).collect()
}

/// A finite value for the session's JSON sidecar (an IR value is never NaN; a defensive
/// floor keeps one from making the session unreadable).
fn finite(v: &[f64], floor: f32) -> Vec<f32> {
    v.iter()
        .map(|x| if x.is_finite() { *x as f32 } else { floor })
        .collect()
}

/// A crosstalk input's reading as the trace carries it, named as at the run.
pub(crate) fn crosstalk_curve(input: u16, name: String, x: &CrosstalkAnalysis) -> CrosstalkCurve {
    CrosstalkCurve {
        input,
        name,
        curve: DistortionCurve {
            level_db: f32s(&x.level_db),
            floor_db: f32s(&x.floor_db),
        },
    }
}

/// The trace columns and sweep data of an analysis, with its crosstalk inputs' readings;
/// `clipped` is the driven input's or any crosstalk input's.
pub(crate) fn trace_data(
    a: &SweepAnalysis,
    resolution: Resolution,
    crosstalk: Vec<CrosstalkCurve>,
    crosstalk_clipped: bool,
) -> (Columns, SweepData) {
    let columns = Columns {
        mag_db: f32s(&a.magnitude_db),
        phase_deg: Some(f32s(&a.phase_deg)),
        coherence: None,
    };
    let curve = |level: &[f64], floor: &[f64]| DistortionCurve {
        level_db: f32s(level),
        floor_db: f32s(floor),
    };
    let curves = |hs: &[ac2_core::sweep::HarmonicCurve]| -> Vec<HarmonicCurve> {
        hs.iter()
            .map(|h| HarmonicCurve {
                order: h.order,
                curve: curve(&h.level_db, &h.floor_db),
            })
            .collect()
    };
    let data = SweepData {
        harmonics: curves(&a.harmonics),
        thd: curve(&a.thd_db, &a.thd_floor_db),
        reference_harmonics: Some(curves(&a.reference_harmonics)),
        crosstalk,
        ir: TraceIr {
            t0: Seconds(a.ir_t0_s),
            dt: Seconds(a.ir_dt_s),
            linear: finite(&a.ir, 0.0),
            etc_db: finite(&a.ir_etc_db, ac2_core::ir_view::FLOOR_DB as f32),
        },
        info: SweepInfo {
            sample_rate_hz: Hz(a.sample_rate),
            rate: Seconds(a.rate_s),
            duration: Seconds(a.duration_s),
            repeats: u8::try_from(a.repeats).unwrap_or(u8::MAX),
            arrival: Seconds(a.arrival_s),
            reference_level: Db(a.reference_db),
            window_pre: Seconds(a.harmonic_window_s.0),
            window_post: Seconds(a.harmonic_window_s.1),
            gate_pre: Seconds(a.linear_window_s.0),
            gate: Seconds(a.linear_window_s.1),
            floor_margin: Db(FLOOR_MARGIN_DB),
            clipped: a.clipped || crosstalk_clipped,
        },
        room: Some(room(a)),
        unresolved: Some(SweepUnresolved {
            response: unresolved(resolution, &a.unresolved_response),
            harmonics: unresolved(resolution, &a.unresolved_harmonics),
        }),
    };
    (columns, data)
}

/// A finite number for the wire and the session's JSON (a value is never infinite; a
/// defensive refusal keeps one from making a session unreadable).
/// Core ranges (Hz) as the wire's.
pub(crate) fn unresolved(resolution: Resolution, ranges: &[(f64, f64)]) -> Unresolved {
    Unresolved {
        resolution,
        ranges: ranges
            .iter()
            .map(|&(lo, hi)| FreqRange {
                lo_hz: Hz(lo),
                hi_hz: Hz(hi),
            })
            .collect(),
    }
}

fn room_value(m: Metric) -> RoomValue {
    match m {
        Ok(value) if value.is_finite() => RoomValue::Value { value },
        Ok(_) => RoomValue::Refused {
            reason: RoomRefusal::NoDecay,
        },
        Err(Refusal::NoDecay) => RoomValue::Refused {
            reason: RoomRefusal::NoDecay,
        },
        Err(Refusal::InsufficientRange {
            range_db,
            needed_db,
        }) => RoomValue::Refused {
            reason: RoomRefusal::InsufficientRange {
                range: Db(range_db.clamp(-999.0, 999.0)),
                needed: Db(needed_db),
            },
        },
        Err(Refusal::FilterLimited { bandwidth_decay }) => RoomValue::Refused {
            reason: RoomRefusal::FilterLimited {
                bandwidth_decay: if bandwidth_decay.is_finite() {
                    bandwidth_decay
                } else {
                    0.0
                },
            },
        },
    }
}

pub(crate) fn room_band(b: &BandMetrics) -> RoomBand {
    RoomBand {
        centre: b.centre_hz.map(Hz),
        onset: Seconds(b.onset_s),
        truncation: Seconds(b.truncation_s),
        decay_range: b
            .decay_range_db
            .filter(|r| r.is_finite())
            .map(|r| Db(r.clamp(-999.0, 999.0))),
        edt: room_value(b.edt_s),
        t20: room_value(b.t20_s),
        t30: room_value(b.t30_s),
        c50: room_value(b.c50_db),
        c80: room_value(b.c80_db),
        d50: room_value(b.d50),
        curvature: b.curvature_pct.filter(|c| c.is_finite()),
    }
}

/// The room parameters of an analysis.
pub(crate) fn room(a: &SweepAnalysis) -> RoomAcoustics {
    RoomAcoustics {
        broadband: room_band(&a.room.broadband),
        octave: a.room.octave.iter().map(room_band).collect(),
        third: a.room.third.iter().map(room_band).collect(),
        span_end: Seconds(a.room_end_s),
    }
}

/// One level's analyses: each measurement input's, in the run's order, and each crosstalk
/// input's re the one measurement input (none when that input's analysis was refused).
#[derive(Debug)]
pub(crate) struct Analysed {
    pub(crate) driven: Vec<Result<SweepAnalysis, SweepError>>,
    pub(crate) crosstalk: Vec<Result<CrosstalkAnalysis, SweepError>>,
}

/// Runs the analysis of each measurement input of `rec` against the shared reference, in
/// the recording's order; its last `crosstalk` columns are undriven inputs, read through the
/// measurement input's linear window and never searched for an arrival of their own.
pub(crate) fn analyse(
    spec: &SweepSpec,
    rec: &Recording,
    repeats: u8,
    crosstalk: usize,
) -> Analysed {
    let f64s = |v: &[f32]| -> Vec<f64> { v.iter().map(|v| f64::from(*v)).collect() };
    let r = f64s(&rec.reference);
    let repeats = usize::from(repeats);
    let split = rec.measurements.len().saturating_sub(crosstalk);
    let (driven_cols, xt_cols) = rec.measurements.split_at(split);
    let driven_rec: Vec<Vec<f64>> = driven_cols.iter().map(|m| f64s(m)).collect();
    let driven: Vec<_> = driven_rec
        .iter()
        .map(|m| ac2_core::sweep::analyse_recording(spec, &r, m, repeats))
        .collect();
    let crosstalk = match (driven_rec.as_slice(), driven.as_slice()) {
        ([m], [Ok(a)]) => xt_cols
            .iter()
            .map(|x| ac2_core::sweep::analyse_crosstalk(spec, &r, m, &f64s(x), repeats, a))
            .collect(),
        _ => Vec::new(),
    };
    Analysed { driven, crosstalk }
}
