//! ac2 CSV import: the header lines, the data table and the impulse-response table.

use ac2_proto::GridDef;
use ac2_proto::ImportProblem;
use ac2_proto::model::{
    CrosstalkCurve, DistortionCurve, HarmonicCurve, ImportFormat, ImportNote, RoomAcoustics,
    SweepData, SweepInfo, SweepUnresolved, TraceIr, TraceKind, TransferIr, Weighting,
};
use ac2_proto::units::Seconds;

use super::table::{
    Delim, Layout, Origin, is_comment, number, number32, on_import_grid, positional, split, table,
    validate,
};
use super::{
    AC2_CSV_MAGIC, AC2_CSV_PREFIX, CrosstalkHeader, IR_HEADER, ImportError, Imported, IrAnnounce,
    fail,
};

pub(super) fn kind_from_header(v: &str) -> Option<TraceKind> {
    use ac2_proto::model::{LevelScale, SpecLevel};
    let spectrum = |scale, level| TraceKind::Spectrum { scale, level };
    Some(match v.trim() {
        "transfer" => TraceKind::Transfer,
        "target" => TraceKind::Target,
        "spectrum dBFS" => spectrum(LevelScale::Dbfs, SpecLevel::Tone),
        "spectrum dB SPL" => spectrum(LevelScale::DbSpl, SpecLevel::Tone),
        "spectrum dBFS/Hz" => spectrum(LevelScale::Dbfs, SpecLevel::Density),
        "spectrum dB SPL/Hz" => spectrum(LevelScale::DbSpl, SpecLevel::Density),
        "rta dBFS" => TraceKind::Rta {
            scale: LevelScale::Dbfs,
            weighting: None,
        },
        "rta dB SPL" => TraceKind::Rta {
            scale: LevelScale::DbSpl,
            weighting: None,
        },
        "sweep" => TraceKind::Sweep,
        "dynamics" => TraceKind::Dynamics,
        "level steps" => TraceKind::LevelSteps,
        _ => return None,
    })
}

fn header_kind_of(lines: &[(usize, &str)]) -> Option<TraceKind> {
    lines
        .iter()
        .map(|(_, l)| l.trim())
        .take_while(|l| l.is_empty() || l.starts_with('#'))
        .find_map(|l| l.strip_prefix("# kind: "))
        .and_then(kind_from_line)
        .map(|(k, _)| k)
}

/// Between the domain and the operands' unit in a level difference's `kind`.
const DIFFERENCE: &str = " level difference dB (operands ";

/// The `kind` line of a trace: `spectrum dBFS`, or for a level difference
/// `spectrum level difference dB (operands dBFS)`, as its values are in neither unit.
pub(super) fn kind_line(k: TraceKind, difference: bool) -> String {
    let h = kind_header(k);
    match h.split_once(' ') {
        Some((domain, unit)) if difference => format!("{domain}{DIFFERENCE}{unit})"),
        _ => h.to_owned(),
    }
}

/// The `weighting` line of an RTA: a file without the line, as they were written before it,
/// reads as one whose weighting was not recorded.
pub(super) fn weighting_text(w: Option<Weighting>) -> &'static str {
    match w {
        Some(Weighting::A) => "A",
        Some(Weighting::C) => "C",
        Some(Weighting::Z) => "Z",
        None => "not recorded",
    }
}

fn weighting_from_line(v: &str) -> Option<Option<Weighting>> {
    [
        Some(Weighting::A),
        Some(Weighting::C),
        Some(Weighting::Z),
        None,
    ]
    .into_iter()
    .find(|w| weighting_text(*w) == v.trim())
}

/// What a `kind` line names, and whether its levels are a level difference.
pub(super) fn kind_from_line(v: &str) -> Option<(TraceKind, bool)> {
    match v.split_once(DIFFERENCE) {
        Some((domain, unit)) => {
            let k = kind_from_header(&format!("{domain} {}", unit.strip_suffix(')')?))?;
            matches!(k, TraceKind::Spectrum { .. } | TraceKind::Rta { .. }).then_some((k, true))
        }
        None => kind_from_header(v).map(|k| (k, false)),
    }
}

/// Most rigs the `clocks_lost` line of a file may name, and characters of each name.
const MAX_LOST: (usize, usize) = (16, 64);

/// The rigs the header's `clocks_lost` line names; none without the line.
fn clocks_lost(lines: &[(usize, &str)]) -> Result<Vec<String>, ImportError> {
    let head = lines.iter().map(|&(no, l)| (no, l.trim()));
    let mut head = head.take_while(|(_, l)| l.is_empty() || l.starts_with('#'));
    let Some((no, v)) = head.find_map(|(no, l)| l.strip_prefix("# clocks_lost: ").map(|v| (no, v)))
    else {
        return Ok(Vec::new());
    };
    let bad = |e: String| {
        fail(
            Some(no),
            ImportProblem::BadHeader,
            format!("clocks_lost: {e}"),
        )
    };
    let rigs: Vec<String> = serde_json::from_str(v).map_err(|e| bad(e.to_string()))?;
    if rigs.len() > MAX_LOST.0 {
        return Err(bad(format!("{} rigs", rigs.len())));
    }
    Ok(rigs
        .iter()
        .map(|r| ac2_proto::printable::printable(r, MAX_LOST.1))
        .collect())
}

/// A dynamics export: its name, `delay_ms` and the dynamics part
/// ([`super::dynamics`]); it has no frequency rows.
fn import_dynamics(lines: &[(usize, &str)]) -> Result<Imported, ImportError> {
    let mut name = None;
    let mut delay = None;
    for &(no, l) in lines {
        let l = l.trim();
        if !l.starts_with('#') && !l.is_empty() {
            break;
        }
        if let Some(v) = l.strip_prefix("# name: ") {
            name = Some(v.to_owned());
        } else if let Some(v) = l.strip_prefix("# delay_ms: ") {
            let ms = number(v).filter(|d| d.is_finite()).ok_or_else(|| {
                fail(
                    Some(no),
                    ImportProblem::BadHeader,
                    format!("delay_ms: {v:?} is not a number"),
                )
            })?;
            delay = Some(Seconds(ms / 1000.0));
        }
    }
    let d = super::dynamics::read(lines)?;
    let rows = d.inputs.iter().map(|i| i.rows.len()).sum();
    Ok(Imported {
        name,
        format: ImportFormat::Ac2Csv,
        kind: TraceKind::Dynamics,
        grid: super::dynamics::grid(d.info.carrier),
        columns: super::dynamics::columns(),
        rows,
        delay,
        sweep: None,
        dynamics: Some(Box::new(d)),
        level_steps: None,
        ir: None,
        spectrum: None,
        stale: None,
        clocks_lost: clocks_lost(lines)?,
        notes: Vec::new(),
        ir_file: None,
        level_difference: false,
    })
}

/// A level-steps export: its name and the level-steps part ([`super::level_steps`]); it has
/// no frequency rows.
fn import_level_steps(lines: &[(usize, &str)]) -> Result<Imported, ImportError> {
    let name = lines
        .iter()
        .map(|(_, l)| l.trim())
        .take_while(|l| l.is_empty() || l.starts_with('#'))
        .find_map(|l| l.strip_prefix("# name: "))
        .map(str::to_owned);
    let d = super::level_steps::read(lines)?;
    let rows = d.inputs.iter().map(|i| i.rows.len()).sum();
    Ok(Imported {
        name,
        format: ImportFormat::Ac2Csv,
        kind: TraceKind::LevelSteps,
        grid: super::level_steps::grid(d.info.steps[0].freq),
        columns: super::level_steps::columns(),
        rows,
        delay: None,
        sweep: None,
        dynamics: None,
        level_steps: Some(Box::new(d)),
        ir: None,
        spectrum: None,
        stale: None,
        clocks_lost: clocks_lost(lines)?,
        notes: Vec::new(),
        ir_file: None,
        level_difference: false,
    })
}

/// The kind an ac2 CSV's header names (`# kind: target`), if it names one it reads: how a
/// salvage tells a target file from a measured one before importing it.
pub fn header_kind(content: &[u8]) -> Option<TraceKind> {
    let text = std::str::from_utf8(content).ok()?;
    text.lines()
        .map(str::trim)
        .take_while(|l| l.is_empty() || l.starts_with('#'))
        .find_map(|l| l.strip_prefix("# kind: "))
        .and_then(kind_from_header)
}

pub(super) fn kind_header(k: TraceKind) -> &'static str {
    use ac2_proto::model::{LevelScale, SpecLevel};
    match k {
        TraceKind::Transfer => "transfer",
        TraceKind::Target => "target",
        TraceKind::Spectrum { scale, level } => match (scale, level) {
            (LevelScale::Dbfs, SpecLevel::Tone) => "spectrum dBFS",
            (LevelScale::DbSpl, SpecLevel::Tone) => "spectrum dB SPL",
            (LevelScale::Dbfs, SpecLevel::Density) => "spectrum dBFS/Hz",
            (LevelScale::DbSpl, SpecLevel::Density) => "spectrum dB SPL/Hz",
        },
        TraceKind::Rta {
            scale: LevelScale::Dbfs,
            ..
        } => "rta dBFS",
        TraceKind::Rta {
            scale: LevelScale::DbSpl,
            ..
        } => "rta dB SPL",
        TraceKind::Sweep => "sweep",
        TraceKind::Dynamics => "dynamics",
        TraceKind::LevelSteps => "level steps",
    }
}

pub(super) fn import_ac2(lines: &[(usize, &str)], origin: Origin) -> Result<Imported, ImportError> {
    let first = lines
        .iter()
        .find(|(_, l)| !l.trim().is_empty())
        .ok_or_else(|| fail(None, ImportProblem::NoData, "empty file"))?;
    let magic = first.1.trim();
    if magic != AC2_CSV_MAGIC {
        let msg = match magic.strip_prefix(AC2_CSV_PREFIX) {
            Some(found) => format!(
                "ac2 trace export version {}; this build reads version {} only",
                version(found),
                version(&AC2_CSV_MAGIC[AC2_CSV_PREFIX.len()..]),
            ),
            None => format!("not an ac2 CSV file (expected {AC2_CSV_MAGIC:?})"),
        };
        return Err(fail(Some(first.0), ImportProblem::BadHeader, msg));
    }
    import_current(lines, origin)
}

/// The version an ac2 CSV first line names after its prefix (` v7` → `7`).
fn version(after_prefix: &str) -> &str {
    let t = after_prefix.trim();
    t.strip_prefix('v').unwrap_or(t)
}

fn import_current(lines: &[(usize, &str)], origin: Origin) -> Result<Imported, ImportError> {
    if header_kind_of(lines) == Some(TraceKind::Dynamics) {
        return import_dynamics(lines);
    }
    if header_kind_of(lines) == Some(TraceKind::LevelSteps) {
        return import_level_steps(lines);
    }
    let mut name = None;
    let mut grid = None;
    let mut kind = TraceKind::Transfer;
    let mut level_difference = false;
    let mut weighting = None;
    let mut delay = None;
    let mut info: Option<SweepInfo> = None;
    let mut room: Option<RoomAcoustics> = None;
    let mut unresolved: Option<SweepUnresolved> = None;
    let mut crosstalk_head: Vec<CrosstalkHeader> = Vec::new();
    let mut ir_head: Option<(usize, IrAnnounce)> = None;
    let mut mic_curve = false;
    let mut spectrum = None;
    let mut stale = None;
    let mut header = None;
    let bad = |no: usize, what: &str, e: &dyn std::fmt::Display| {
        fail(Some(no), ImportProblem::BadHeader, format!("{what}: {e}"))
    };
    for &(no, l) in lines {
        let l = l.trim();
        if let Some(m) = l.strip_prefix("# ") {
            if let Some(v) = m.strip_prefix("name: ") {
                name = Some(v.to_owned());
            } else if let Some(v) = m.strip_prefix("grid: ") {
                let g = serde_json::from_str::<GridDef>(v).map_err(|e| bad(no, "grid", &e))?;
                // Before anything is formed on it: a crafted grid may hold no columns,
                // billions of them, or none at a finite frequency.
                crate::check::grid(&g).map_err(|e| bad(no, "grid", &e))?;
                grid = Some(g);
            } else if let Some(v) = m.strip_prefix("kind: ") {
                (kind, level_difference) = kind_from_line(v).ok_or_else(|| {
                    fail(Some(no), ImportProblem::BadHeader, format!("kind {v:?}"))
                })?;
            } else if let Some(v) = m.strip_prefix("weighting: ") {
                weighting = weighting_from_line(v).ok_or_else(|| {
                    fail(
                        Some(no),
                        ImportProblem::BadHeader,
                        format!("weighting {v:?}"),
                    )
                })?;
            } else if let Some(v) = m.strip_prefix("delay_ms: ") {
                let ms = number(v)
                    .filter(|d| d.is_finite())
                    .ok_or_else(|| bad(no, "delay_ms", &format!("{v:?} is not a number")))?;
                delay = Some(Seconds(ms / 1000.0));
            } else if let Some(v) = m.strip_prefix("sweep_info: ") {
                let i = serde_json::from_str(v).map_err(|e| bad(no, "sweep_info", &e))?;
                crate::check::sweep_info(&i).map_err(|e| bad(no, "sweep_info", &e))?;
                info = Some(i);
            } else if let Some(v) = m.strip_prefix("sweep_unresolved: ") {
                unresolved =
                    Some(serde_json::from_str(v).map_err(|e| bad(no, "sweep_unresolved", &e))?);
            } else if let Some(v) = m.strip_prefix("sweep_crosstalk: ") {
                crosstalk_head =
                    serde_json::from_str(v).map_err(|e| bad(no, "sweep_crosstalk", &e))?;
            } else if let Some(v) = m.strip_prefix("room_metrics: ") {
                room = Some(serde_json::from_str(v).map_err(|e| bad(no, "room_metrics", &e))?);
            } else if let Some(v) = m.strip_prefix("sweep_ir: ") {
                let h = serde_json::from_str(v).map_err(|e| bad(no, "sweep_ir", &e))?;
                let a = IrAnnounce::Sweep(h);
                a.check().map_err(|e| bad(no, "sweep_ir", &e))?;
                ir_head = Some((no, a));
            } else if let Some(v) = m.strip_prefix("transfer_ir: ") {
                let h = serde_json::from_str(v).map_err(|e| bad(no, "transfer_ir", &e))?;
                let a = IrAnnounce::Transfer(h);
                a.check().map_err(|e| bad(no, "transfer_ir", &e))?;
                ir_head = Some((no, a));
            } else if let Some(v) = m.strip_prefix("spectrum: ") {
                let mut v: serde_json::Value =
                    serde_json::from_str(v).map_err(|e| bad(no, "spectrum", &e))?;
                // A session's trace files are read where they lie, those of its older
                // formats included.
                crate::session::upgrade::capture_of_60(&mut v);
                let c = serde_json::from_value(v).map_err(|e| bad(no, "spectrum", &e))?;
                crate::check::spectrum_capture(&c).map_err(|e| bad(no, "spectrum", &e))?;
                spectrum = Some(Box::new(c));
            } else if let Some(v) = m.strip_prefix("stale_at_capture: ") {
                let c = serde_json::from_str(v).map_err(|e| bad(no, "stale_at_capture", &e))?;
                crate::check::stale_capture(&c).map_err(|e| bad(no, "stale_at_capture", &e))?;
                stale = Some(Box::new(c));
            } else if m.starts_with("mic_curve: ") {
                mic_curve = true;
            }
        } else if !l.is_empty() && header.is_none() {
            header = Some((no, split(l, Delim::Comma)));
            break;
        }
    }
    let (hno, header) =
        header.ok_or_else(|| fail(None, ImportProblem::NoData, "no column header"))?;
    let all: Vec<&str> = header.iter().map(String::as_str).collect();
    let base = all
        .iter()
        .position(|n| n.starts_with('h') || n.starts_with("thd"))
        .unwrap_or(all.len());
    let (names, extra) = all.split_at(base);
    let orders = distortion_columns(extra).ok_or_else(|| {
        fail(
            Some(hno),
            ImportProblem::BadHeader,
            format!("unknown columns {header:?}"),
        )
    })?;
    let layout = match names {
        ["freq_hz", "mag_db"] => positional(2),
        ["freq_hz", "mag_db", "phase_deg"] => positional(3),
        ["freq_hz", "mag_db", "phase_deg", "coherence"] => positional(4),
        ["freq_hz", "mag_db", "coherence"] => Layout {
            freq: 0,
            mag: 1,
            phase: None,
            coh: Some(2),
        },
        _ => {
            return Err(fail(
                Some(hno),
                ImportProblem::BadHeader,
                format!("unknown columns {header:?}"),
            ));
        }
    };
    // The impulse-response table, when there is one, follows the frequency rows.
    let ir_at = lines
        .iter()
        .find(|(n, l)| *n > hno && l.trim() == IR_HEADER)
        .map(|(n, _)| *n);
    let body: Vec<(usize, &str)> = lines
        .iter()
        .copied()
        .filter(|(n, _)| *n > hno && ir_at.is_none_or(|i| *n < i))
        .collect();
    let mut t = table(&body, Some(Delim::Comma))?;
    if t.rows[0].1.len() != all.len() {
        return Err(fail(
            Some(t.rows[0].0),
            ImportProblem::ColumnCount,
            "data rows do not match the column header",
        ));
    }
    t.layout = layout;
    let raw = validate(&t, origin)?;
    let rows = raw.freqs.len();
    let column = |i: usize| -> Vec<f32> { t.rows.iter().map(|(_, r)| number32(&r[i])).collect() };
    let curve = |i: usize| DistortionCurve {
        level_db: column(i),
        floor_db: column(i + 1),
    };
    // Distortion levels share the frequency rows (`table` refused ±∞ text); a finite level
    // beyond what any math keeps finite is refused here.
    if let Some((no, _)) = t
        .rows
        .iter()
        .find(|(_, r)| r[base..].iter().any(|v| !crate::check::db_ok(number32(v))))
    {
        return Err(fail(
            Some(*no),
            ImportProblem::OutOfRange,
            "distortion level out of range",
        ));
    }
    let (orders, ref_orders, xtalks) = orders;
    if xtalks != crosstalk_head.len() {
        return Err(fail(
            Some(hno),
            ImportProblem::BadHeader,
            format!(
                "{xtalks} crosstalk column pairs, sweep_crosstalk names {}",
                crosstalk_head.len()
            ),
        ));
    }
    let curves = |at: usize, orders: &[u8]| -> Vec<HarmonicCurve> {
        orders
            .iter()
            .enumerate()
            .map(|(j, &order)| HarmonicCurve {
                order,
                curve: curve(at + 2 * j),
            })
            .collect()
    };
    let distortion = (!orders.is_empty()).then(|| {
        let thd_at = base + 2 * orders.len();
        let xt_at = thd_at + 2 + 2 * ref_orders.len();
        (
            curves(base, &orders),
            curve(thd_at),
            (!ref_orders.is_empty()).then(|| curves(thd_at + 2, &ref_orders)),
            crosstalk_head
                .into_iter()
                .enumerate()
                .map(|(j, h)| CrosstalkCurve {
                    input: h.input,
                    name: h.name,
                    mic: h.mic,
                    mic_curve: h.mic_curve,
                    curve: curve(xt_at + 2 * j),
                })
                .collect::<Vec<_>>(),
        )
    });
    let ir = match (ir_head, ir_at) {
        (Some((no, h)), Some(at)) => {
            let fits = match h {
                IrAnnounce::Sweep(_) => kind == TraceKind::Sweep,
                IrAnnounce::Transfer(_) => kind == TraceKind::Transfer,
            };
            if !fits {
                return Err(fail(
                    Some(no),
                    ImportProblem::BadHeader,
                    format!("{} on a {} trace", h.key(), kind_header(kind)),
                ));
            }
            Some((h, ir_table(lines, at, h)?))
        }
        (Some((no, h)), None) => {
            return Err(fail(
                Some(no),
                ImportProblem::NoData,
                format!("{} announced but no {IR_HEADER:?} table follows", h.key()),
            ));
        }
        (None, Some(at)) => {
            return Err(fail(
                Some(at),
                ImportProblem::BadHeader,
                "an impulse-response table without its sweep_ir or transfer_ir line",
            ));
        }
        (None, None) => None,
    };
    let (sweep_ir, transfer_ir) = match ir {
        Some((IrAnnounce::Sweep(_), ir)) => (Some(ir), None),
        Some((IrAnnounce::Transfer(h), ir)) => (
            None,
            Some(TransferIr {
                sample_rate_hz: h.sample_rate_hz,
                ir,
            }),
        ),
        None => (None, None),
    };
    let known = grid.clone();
    let (grid, columns) = on_import_grid(raw, grid)?;
    let mut notes = Vec::new();
    if mic_curve {
        notes.push(ImportNote::MicCurveNotApplied);
    }
    let sweep = if kind == TraceKind::Sweep {
        match (distortion, info, sweep_ir) {
            // Distortion is kept only on the grid it was written on (it is not resampled).
            _ if known.as_ref() != Some(&grid) => {
                notes.push(ImportNote::SweepOffGrid);
                None
            }
            (Some((harmonics, thd, reference_harmonics, mut crosstalk)), Some(info), Some(ir)) => {
                // The file has the curve's name, not its points. A session keeps those.
                if origin == Origin::Given {
                    let named = crosstalk.iter_mut().filter_map(|x| x.mic_curve.take());
                    if named.count() > 0 {
                        notes.push(ImportNote::CrosstalkMicCurveNotApplied);
                    }
                }
                Some(SweepData {
                    harmonics,
                    thd,
                    reference_harmonics,
                    crosstalk,
                    ir,
                    info,
                    room,
                    unresolved,
                })
            }
            // The header names a sweep, so its analysis is promised: without it the
            // file is damaged, not a transfer function.
            _ => {
                return Err(fail(
                    None,
                    ImportProblem::BadHeader,
                    "a sweep without its sweep_info, sweep_ir, impulse response or \
                     distortion columns",
                ));
            }
        }
    } else {
        None
    };
    if kind == TraceKind::Sweep && sweep.is_none() {
        kind = TraceKind::Transfer;
    }
    if let TraceKind::Rta { weighting: w, .. } = &mut kind {
        *w = weighting;
    }
    Ok(Imported {
        name,
        format: ImportFormat::Ac2Csv,
        kind,
        grid,
        columns,
        rows,
        delay,
        sweep,
        dynamics: None,
        level_steps: None,
        ir: transfer_ir,
        spectrum: spectrum.filter(|_| matches!(kind, TraceKind::Spectrum { .. })),
        stale,
        clocks_lost: clocks_lost(lines)?,
        notes,
        ir_file: None,
        level_difference,
    })
}

/// The impulse-response table whose column header is line `at` (`t_s,linear,etc_db`).
/// Exactly `h.points` rows (the announcement was checked before: the vectors are sized
/// from it); finite samples, and an ETC finite or `-inf` (the dB of an all-zero stretch).
fn ir_table(lines: &[(usize, &str)], at: usize, a: IrAnnounce) -> Result<TraceIr, ImportError> {
    let h = a.table();
    a.check()
        .map_err(|e| fail(Some(at), ImportProblem::BadHeader, e))?;
    let mut linear = Vec::with_capacity(h.points as usize);
    let mut etc_db = Vec::with_capacity(h.points as usize);
    for &(no, l) in lines.iter().filter(|(n, _)| *n > at) {
        let l = l.trim();
        if l.is_empty() || is_comment(l) {
            continue;
        }
        let f: Vec<&str> = l.split(',').map(str::trim).collect();
        if f.len() != 3 {
            return Err(fail(
                Some(no),
                ImportProblem::ColumnCount,
                format!("{} columns, the impulse response has 3", f.len()),
            ));
        }
        let v = |s: &str| {
            s.parse::<f32>().map_err(|_| {
                fail(
                    Some(no),
                    ImportProblem::BadNumber,
                    format!("{s:?} is not a number"),
                )
            })
        };
        let (l, e) = (v(f[1])?, v(f[2])?);
        if !l.is_finite() || !(e.is_finite() || e == f32::NEG_INFINITY) {
            return Err(fail(
                Some(no),
                ImportProblem::OutOfRange,
                "impulse-response sample not finite or ETC NaN / +inf",
            ));
        }
        linear.push(l);
        etc_db.push(e);
        if linear.len() > TraceIr::MAX_POINTS as usize {
            return Err(fail(
                Some(no),
                ImportProblem::TooManyRows,
                format!("more than {} impulse-response rows", TraceIr::MAX_POINTS),
            ));
        }
    }
    if linear.len() != h.points as usize {
        return Err(fail(
            Some(at),
            ImportProblem::NoData,
            format!(
                "{} impulse-response rows, {} announces {}",
                linear.len(),
                a.key(),
                h.points
            ),
        ));
    }
    Ok(TraceIr {
        t0: h.t0,
        dt: h.dt,
        linear,
        etc_db,
    })
}

/// Orders of the distortion columns `h<k>_db,h<k>_floor_db,…,thd_db,thd_floor_db`, then of
/// the reference's own `ref_h<k>_db,ref_h<k>_floor_db,…`, then the count of crosstalk pairs
/// `xtalk1_db,xtalk1_floor_db,…` (none when `extra` is empty); `None` when they are anything
/// else.
fn distortion_columns(extra: &[&str]) -> Option<(Vec<u8>, Vec<u8>, usize)> {
    if extra.is_empty() {
        return Some((Vec::new(), Vec::new(), 0));
    }
    let thd = extra.iter().position(|n| *n == "thd_db")?;
    let (pairs, rest) = extra.split_at(thd);
    let rest = rest.strip_prefix(&["thd_db", "thd_floor_db"][..])?;
    let xt = rest
        .iter()
        .position(|n| n.starts_with("xtalk"))
        .unwrap_or(rest.len());
    let (refs, xtalks) = rest.split_at(xt);
    if !xtalks.len().is_multiple_of(2) {
        return None;
    }
    let numbered = xtalks.chunks(2).enumerate().all(|(j, p)| {
        p[0] == format!("xtalk{}_db", j + 1) && p[1] == format!("xtalk{}_floor_db", j + 1)
    });
    numbered.then_some(())?;
    Some((
        order_pairs(pairs, "h")?,
        order_pairs(refs, "ref_h")?,
        xtalks.len() / 2,
    ))
}

/// Orders of `<prefix><k>_db,<prefix><k>_floor_db` pairs.
fn order_pairs(pairs: &[&str], prefix: &str) -> Option<Vec<u8>> {
    if !pairs.len().is_multiple_of(2) {
        return None;
    }
    pairs
        .chunks(2)
        .map(|p| {
            let k: u8 = p[0]
                .strip_prefix(prefix)?
                .strip_suffix("_db")?
                .parse()
                .ok()?;
            (p[1] == format!("{prefix}{k}_floor_db") && k >= 2).then_some(k)
        })
        .collect()
}
