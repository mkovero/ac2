//! What stored trace data may hold: the checks a session or file read applies before its
//! data reaches the store, so a crafted file cannot make later math index past a column,
//! allocate without bound, divide by zero or carry a NaN the live path never produces.
//!
//! NaN in a column is the protocol's "no value" (a gap, a column whose validity mask was
//! set at capture) and passes; ±∞ never comes from a measurement and is refused, except
//! as the −∞ dB of an impulse response's all-zero stretch.

use ac2_proto::GridDef;
use ac2_proto::frame::MAX_N;
use ac2_proto::model::{
    DistortionCurve, DynamicsData, DynamicsInfo, LevelStepsData, LevelStepsInfo, SweepData,
    SweepInfo, TraceIr, TransferIr,
};

use crate::columns::{Columns, StoredTrace};

/// Largest magnitude a column may hold, ±dB. Within it every power (10^(L/10)) and
/// amplitude a trace's math forms stays finite in f64, summed over a whole grid of
/// [`MAX_N`] columns too (10^300 · 2^16 < f64::MAX); a level from f32 samples never comes
/// near it.
pub const MAX_ABS_DB: f64 = 3000.0;

/// Room-parameter bands a sweep keeps at most: octaves 63 Hz … 8 kHz are 8, thirds
/// 50 Hz … 10 kHz 24; twice that bounds a file without fixing the band plan.
const MAX_ROOM_BANDS: usize = 48;

/// Checks a grid before anything is formed on it: between 1 and [`MAX_N`] columns (the
/// most a frame or a trace table carries), counted without allocating, then centre
/// frequencies that are finite, ascending and positive (0 Hz only as the first, the DC bin
/// of an FFT grid).
pub fn grid(g: &GridDef) -> Result<(), String> {
    let max = u64::from(MAX_N);
    let fs_ok = |fs: f64| fs.is_finite() && fs > 0.0;
    let columns = match g {
        GridDef::Log { ppo, k_min, k_max } => {
            if *ppo == 0 {
                return Err("log grid with 0 points per octave".into());
            }
            u64::try_from(i64::from(*k_max) - i64::from(*k_min) + 1).unwrap_or(0)
        }
        GridDef::IecBands { centres, .. } => centres.len() as u64,
        GridDef::Linear { fs, n } | GridDef::LogBins { fs, n, .. } => {
            if !fs_ok(fs.0) || *n < 2 {
                return Err("FFT grid needs a positive finite sample rate and n ≥ 2".into());
            }
            if let GridDef::LogBins { ppo: 0, .. } = g {
                return Err("log-bins grid with 0 points per octave".into());
            }
            // Bins; a log-bins grid has at most one column per bin.
            u64::from(*n / 2 + 1)
        }
    };
    if !(1..=max).contains(&columns) {
        return Err(format!("grid of {columns} columns (1 … {max})"));
    }
    let f = g.centres();
    if f.is_empty() {
        return Err("grid without columns".into());
    }
    let mut prev: Option<f64> = None;
    for &x in &f {
        let ok = x.is_finite() && (x > 0.0 || (x == 0.0 && prev.is_none()));
        if !ok || prev.is_some_and(|p| x <= p) {
            return Err("grid frequencies are not positive, finite and ascending".into());
        }
        prev = Some(x);
    }
    Ok(())
}

/// Whether `v` is a magnitude a column may hold: NaN (no value) or finite within
/// ±[`MAX_ABS_DB`].
pub fn db_ok(v: f32) -> bool {
    v.is_nan() || (v.is_finite() && f64::from(v).abs() <= MAX_ABS_DB)
}

/// Checks columns against `len` grid columns: every array that long, magnitudes per
/// [`db_ok`], phases NaN or within ±180°, coherences NaN or within 0 … 1.
pub fn columns(c: &Columns, len: usize) -> Result<(), String> {
    if c.mag_db.len() != len || !c.consistent() {
        return Err(format!("columns are not {len} long, as the grid is"));
    }
    if !c.mag_db.iter().all(|v| db_ok(*v)) {
        return Err(format!(
            "a magnitude is infinite or beyond ±{MAX_ABS_DB} dB"
        ));
    }
    if let Some(p) = &c.phase_deg
        && !p.iter().all(|v| v.is_nan() || (-180.0..=180.0).contains(v))
    {
        return Err("a phase is outside ±180°".into());
    }
    if let Some(k) = &c.coherence
        && !k.iter().all(|v| v.is_nan() || (0.0..=1.0).contains(v))
    {
        return Err("a coherence is outside 0 … 1".into());
    }
    Ok(())
}

/// Checks a declared impulse-response length before anything is allocated for it.
pub fn ir_points(points: u32) -> Result<(), String> {
    if (1..=TraceIr::MAX_POINTS).contains(&points) {
        Ok(())
    } else {
        Err(format!(
            "impulse response of {points} points (1 … {})",
            TraceIr::MAX_POINTS
        ))
    }
}

/// Checks the timing of an impulse response: finite `t0`, finite positive `dt` (time and
/// sample index convert through it).
pub fn ir_timing(t0: f64, dt: f64) -> Result<(), String> {
    if t0.is_finite() && dt.is_finite() && dt > 0.0 {
        Ok(())
    } else {
        Err("impulse response t0 must be finite and dt finite and above 0".into())
    }
}

/// Whether `v` is an ETC value: finite, or −∞ for an all-zero stretch.
fn etc_ok(v: f32) -> bool {
    v.is_finite() || v == f32::NEG_INFINITY
}

/// Checks an impulse response: length, timing, as many ETC points as samples, finite
/// samples (the live IR zeroes non-finite bins before its inverse FFT) and ETC per
/// [`etc_ok`].
pub fn ir(ir: &TraceIr) -> Result<(), String> {
    ir_points(u32::try_from(ir.linear.len()).unwrap_or(u32::MAX))?;
    ir_timing(ir.t0.0, ir.dt.0)?;
    if ir.etc_db.len() != ir.linear.len() {
        return Err("impulse response ETC and samples differ in length".into());
    }
    if !ir.linear.iter().all(|v| v.is_finite()) {
        return Err("an impulse-response sample is not finite".into());
    }
    if !ir.etc_db.iter().all(|v| etc_ok(*v)) {
        return Err("an impulse-response ETC value is NaN or +∞".into());
    }
    Ok(())
}

/// Checks a transfer trace's impulse response and its sample rate.
pub fn transfer_ir(t: &TransferIr) -> Result<(), String> {
    if !(t.sample_rate_hz.0.is_finite() && t.sample_rate_hz.0 > 0.0) {
        return Err("impulse response sample rate must be finite and above 0".into());
    }
    ir(&t.ir)
}

fn curve(c: &DistortionCurve, len: usize) -> Result<(), String> {
    if c.level_db.len() != len || c.floor_db.len() != len {
        return Err(format!(
            "distortion curve is not {len} long, as the grid is"
        ));
    }
    if !c.level_db.iter().chain(&c.floor_db).all(|v| db_ok(*v)) {
        return Err(format!(
            "a distortion level is infinite or beyond ±{MAX_ABS_DB} dB"
        ));
    }
    Ok(())
}

/// Checks a sweep's analysis facts: what the analysis divides by or times from is finite
/// and positive, the rest finite.
pub fn sweep_info(i: &SweepInfo) -> Result<(), String> {
    let positive = [i.sample_rate_hz.0, i.rate.0, i.duration.0];
    let finite = [
        i.arrival.0,
        i.reference_level.0,
        i.window_pre.0,
        i.window_post.0,
        i.gate_pre.0,
        i.gate.0,
        i.floor_margin.0,
    ];
    if !positive.iter().all(|v| v.is_finite() && *v > 0.0) || i.repeats == 0 {
        return Err(
            "sweep sample rate, rate and duration must be finite and above 0, repeats at least 1"
                .into(),
        );
    }
    if !finite.iter().all(|v| v.is_finite()) {
        return Err("a sweep analysis fact is not finite".into());
    }
    Ok(())
}

/// Checks a sweep's data against `len` grid columns: distortion curves that long, orders
/// from 2 ascending, the impulse response, the analysis facts, and bounded room bands and
/// unresolved ranges.
pub fn sweep(s: &SweepData, len: usize) -> Result<(), String> {
    let mut prev = 1u8;
    for h in &s.harmonics {
        if h.order <= prev {
            return Err("harmonic orders must ascend from 2".into());
        }
        prev = h.order;
        curve(&h.curve, len)?;
    }
    curve(&s.thd, len)?;
    ir(&s.ir)?;
    sweep_info(&s.info)?;
    if let Some(r) = &s.room
        && (r.octave.len() > MAX_ROOM_BANDS || r.third.len() > MAX_ROOM_BANDS)
    {
        return Err("more room-parameter bands than a sweep has".into());
    }
    if let Some(u) = &s.unresolved {
        for x in [&u.response, &u.harmonics] {
            // Ranges are disjoint and each covers at least one column.
            if x.ranges.len() > len {
                return Err("more unresolved ranges than columns".into());
            }
            if !x
                .ranges
                .iter()
                .all(|r| r.lo_hz.0.is_finite() && r.hi_hz.0.is_finite() && r.lo_hz.0 <= r.hi_hz.0)
            {
                return Err("an unresolved range is not finite and ordered".into());
            }
        }
    }
    Ok(())
}

/// Checks a whole stored trace: its grid (and that it is the one its metadata names), its
/// columns, sweep and impulse response on it, a finite reference delay, a finite
/// calibration sensitivity and a mic curve's normalisation frequency.
pub fn trace(t: &StoredTrace) -> Result<(), String> {
    use ac2_proto::model::CalState;
    grid(&t.grid)?;
    if t.grid.id() != t.meta.grid_id {
        return Err("data is not on the trace's grid".into());
    }
    let len = t.grid.len();
    columns(&t.columns, len)?;
    if let Some(s) = &t.sweep {
        sweep(s, len)?;
    }
    if let Some(i) = &t.ir {
        transfer_ir(i)?;
    }
    if let Some(d) = &t.dynamics {
        dynamics(d)?;
    }
    if let Some(d) = &t.level_steps {
        level_steps(d)?;
    }
    if !t.meta.delay.0.is_finite() {
        return Err("delay is not finite".into());
    }
    if let CalState::Calibrated { sensitivity, .. } = &t.meta.cal
        && !sensitivity.0.is_finite()
    {
        return Err("calibration sensitivity is not finite".into());
    }
    if let Some(mc) = &t.meta.mic_curve {
        mic_f_norm(mc.f_norm.0)?;
    }
    for x in t.sweep.iter().flat_map(|s| &s.crosstalk) {
        if let Some(mc) = &x.mic_curve {
            mic_f_norm(mc.f_norm.0)?;
        }
    }
    if let Some(c) = &t.meta.spectrum {
        spectrum_capture(c)?;
    }
    Ok(())
}

/// Checks a captured spectrum's tones: each at a frequency above 0 Hz inside its lobe, at a
/// finite level if any.
pub fn spectrum_capture(c: &ac2_proto::model::SpectrumCapture) -> Result<(), String> {
    for t in &c.tones {
        let (lo, hi) = (t.lobe.lo_hz.0, t.lobe.hi_hz.0);
        let f = t.freq.0;
        if !(f > 0.0 && lo <= f && f <= hi && hi.is_finite()) {
            return Err(format!("tone {}: {f} Hz in a lobe {lo}–{hi} Hz", t.order));
        }
        if let Some(r) = t.louder
            && !(r.lo_hz.0 < r.hi_hz.0 && r.lo_hz.0.is_finite() && r.hi_hz.0.is_finite())
        {
            return Err(format!("tone {}: no range for what is louder", t.order));
        }
        if t.level.is_some_and(|l| !l.is_finite()) {
            return Err(format!("tone {}: its level is not finite", t.order));
        }
    }
    Ok(())
}

/// Checks the stale part of a captured transfer trace: ranges from low to high, ages finite
/// and not negative.
pub fn stale_capture(c: &ac2_proto::model::StaleCapture) -> Result<(), String> {
    let age = |s: f64| s.is_finite() && s >= 0.0;
    for r in &c.columns {
        let (lo, hi) = (r.lo_hz.0, r.hi_hz.0);
        if !(lo <= hi && lo.is_finite() && hi.is_finite()) {
            return Err(format!("a stale range {lo}–{hi} Hz"));
        }
        if !age(r.age.0) {
            return Err(format!("{lo}–{hi} Hz: an age of {} s", r.age.0));
        }
    }
    match c.ir {
        Some(s) if !age(s.0) => Err(format!("an impulse response {} s old", s.0)),
        _ => Ok(()),
    }
}

/// Checks a mic curve's normalisation frequency: the curve is evaluated there, so it is a
/// finite frequency above 0 Hz.
pub fn mic_f_norm(f: f64) -> Result<(), String> {
    if f.is_finite() && f > 0.0 {
        Ok(())
    } else {
        Err("mic curve normalisation frequency must be finite and above 0 Hz".into())
    }
}

/// Checks a level-steps run's settings against `inputs` measured inputs: a positive rate
/// and dwell, 1 … 8 inputs, 1 … [`crate::text::level_steps::MAX_STEPS`] steps read and no
/// more than planned, every step's frequency and level finite.
pub fn level_steps_shape(i: &LevelStepsInfo, inputs: usize) -> Result<(), String> {
    use crate::text::level_steps::{MAX_INPUTS, MAX_STEPS};
    if !(i.sample_rate_hz.0.is_finite() && i.sample_rate_hz.0 > 0.0 && i.dwell.0 > 0.0) {
        return Err("level steps: sample rate or dwell out of range".into());
    }
    if inputs == 0 || inputs > MAX_INPUTS {
        return Err(format!("level steps: {inputs} inputs (1 … {MAX_INPUTS})"));
    }
    let n = i.steps.len();
    if n == 0 || n > MAX_STEPS || n > i.planned as usize {
        return Err(format!(
            "level steps: {n} steps of {} planned (1 … {MAX_STEPS})",
            i.planned
        ));
    }
    if i.steps
        .iter()
        .any(|s| !(s.freq.0.is_finite() && s.freq.0 > 0.0 && s.level.0.is_finite()))
    {
        return Err("level steps: a step's frequency or level is not finite".into());
    }
    Ok(())
}

/// Checks a level-steps trace's data: its settings ([`level_steps_shape`]), one row per
/// step for every input, every value finite.
pub fn level_steps(d: &LevelStepsData) -> Result<(), String> {
    use ac2_proto::model::StepLevel;
    level_steps_shape(&d.info, d.inputs.len())?;
    let level = |l: StepLevel| match l {
        StepLevel::Db { value } | StepLevel::BelowFloor { bound: value } => value.0.is_finite(),
        StepLevel::CantTell => true,
    };
    for i in &d.inputs {
        if i.rows.len() != d.info.steps.len() {
            return Err("level steps: an input without one row per step".into());
        }
        if i.rows.iter().any(|r| {
            !(r.reference.0.is_finite()
                && r.measured.0.is_finite()
                && r.gain.0.is_finite()
                && level(r.thd)
                && level(r.thd_n))
        }) {
            return Err("level steps: a step value is not finite".into());
        }
    }
    Ok(())
}

/// Most measured inputs a dynamics trace holds.
pub const DYNAMICS_MAX_INPUTS: usize = 8;

/// Most steps a dynamics trace holds: 8 levels × 16 durations.
pub const DYNAMICS_MAX_STEPS: usize = 128;

/// Checks a dynamics run's settings: a carrier period of at least 12 samples at a positive
/// rate, finite levels and lengths, and at most [`DYNAMICS_MAX_STEPS`] steps.
pub fn dynamics_info(i: &DynamicsInfo) -> Result<(), String> {
    let finite = |v: f64| v.is_finite();
    if !(finite(i.sample_rate_hz.0) && i.sample_rate_hz.0 > 0.0) || i.period < 12 {
        return Err("dynamics: sample rate or carrier period out of range".into());
    }
    if !finite(i.carrier.0) || i.carrier.0 <= 0.0 {
        return Err("dynamics: carrier not a positive frequency".into());
    }
    if i.steps.is_empty() || i.steps.len() > DYNAMICS_MAX_STEPS {
        return Err(format!(
            "dynamics: {} steps (1 … {DYNAMICS_MAX_STEPS})",
            i.steps.len()
        ));
    }
    let values = [i.pilot.0, i.rest_max.0]
        .into_iter()
        .chain(i.bursts.iter().map(|b| b.0))
        .chain(i.durations.iter().map(|d| d.0))
        .chain(
            i.steps
                .iter()
                .flat_map(|s| [s.level.0, s.burst.0, s.rest.0]),
        );
    if values.into_iter().any(|v| !finite(v)) {
        return Err("dynamics: a level or length is not finite".into());
    }
    Ok(())
}

/// Checks a dynamics trace's data: its settings ([`dynamics_info`]), 1 …
/// [`DYNAMICS_MAX_INPUTS`] inputs, each with one row and one envelope per step, and finite
/// numbers where a measurement always has one (envelope harmonics may be NaN, a blind
/// stretch).
pub fn dynamics(d: &DynamicsData) -> Result<(), String> {
    use ac2_proto::model::{DynamicsLevel, DynamicsTime};
    dynamics_info(&d.info)?;
    if d.inputs.is_empty() || d.inputs.len() > DYNAMICS_MAX_INPUTS {
        return Err(format!(
            "dynamics: {} inputs (1 … {DYNAMICS_MAX_INPUTS})",
            d.inputs.len()
        ));
    }
    let n = d.info.steps.len();
    let time = |t: DynamicsTime| match t {
        DynamicsTime::Seconds { value } => value.0.is_finite(),
        _ => true,
    };
    let level = |l: DynamicsLevel| match l {
        DynamicsLevel::Db { value } => value.0.is_finite(),
        _ => true,
    };
    if d.envelopes.len() != d.inputs.len() {
        return Err("dynamics: not one set of envelopes per input".into());
    }
    for (i, envelopes) in d.inputs.iter().zip(&d.envelopes) {
        if i.rows.len() != n || envelopes.len() != n {
            return Err("dynamics: an input without one row and one envelope per step".into());
        }
        if i.delay.is_some_and(|d| !d.0.is_finite()) || i.g0.is_some_and(|g| !g.0.is_finite()) {
            return Err("dynamics: an input's delay or baseline gain is not finite".into());
        }
        for r in &i.rows {
            let w = &r.harmonics;
            let ok = [r.gr_end, r.drift]
                .iter()
                .flatten()
                .all(|g| g.0.is_finite())
                && r.gr_settled.is_none_or(|g| g.0.is_finite())
                && r.overshoot.is_none_or(|o| {
                    o.level.0.is_finite() && o.at.0.is_finite() && o.reference.0.is_finite()
                })
                && [
                    r.attack_tau,
                    r.attack_2db,
                    r.settle_0_5db,
                    r.release_tau,
                    r.recovery_2db,
                    r.recovery_0_5db,
                ]
                .into_iter()
                .all(time)
                && [w.attack, w.settled, w.release, w.rest]
                    .iter()
                    .flat_map(|h| h.h.iter().copied().chain(std::iter::once(h.thd)))
                    .chain([
                        r.thump_start.peak,
                        r.thump_start.rms,
                        r.thump_end.peak,
                        r.thump_end.rms,
                    ])
                    .all(level);
            if !ok {
                return Err("dynamics: a step value is not finite".into());
            }
        }
        let curves = || envelopes.iter().flat_map(|e| [&e.start, &e.end]);
        if curves().any(|c| c.points().is_none()) {
            return Err("dynamics: an envelope's arrays differ in length".into());
        }
        if curves().any(|c| {
            c.t.iter().any(|t| !t.is_finite())
                || c.gr_db.iter().any(|g| g.is_infinite())
                || c.h_db.iter().flatten().any(|h| h.is_infinite())
                || c.thd_db.iter().any(|h| h.is_infinite())
        }) {
            return Err("dynamics: an envelope point is not finite".into());
        }
    }
    Ok(())
}
