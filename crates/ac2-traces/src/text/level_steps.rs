//! A level-steps trace in an ac2 CSV: the run's settings as one JSON header line
//! (`# level_steps_info: {…}`, [`LevelStepsInfo`]), each measured input's facts as another
//! (`# level_steps_inputs: [{…}]`), then one table announced by a header line with its row
//! count:
//!
//! ```text
//! # level_steps_rows: {"rows":20}
//! input,step,freq_hz,level_dbfs,reference_dbfs,measured_dbfs,gain_db,thd_db,thd_n_db,clipped
//! 5,1,999.755859375,-60,-60,-88.1,-28.1,<=-92.5,-31.2,false
//! ```
//!
//! Inputs and steps are 1-based. THD and THD+N read dB re the fundamental, `<=` and the
//! bound when no harmonic stood above its floor, or `cant_tell`. Numbers are written in
//! their shortest exact form, so the export re-imports as the trace it was.
//!
//! A level-steps trace has no frequency columns: it sits on the one log-grid column nearest
//! its first frequency, a gap, as a dynamics trace does.

use std::fmt::Write as _;

use ac2_proto::GridDef;
use ac2_proto::ImportProblem;
use ac2_proto::model::{
    LevelStepRow, LevelStepsData, LevelStepsInfo, LevelStepsInput, StepLevel, SweepInputKind,
};
use ac2_proto::units::{Db, Dbfs, Hz};
use serde::{Deserialize, Serialize};

use super::dynamics::{CANT_TELL, Rows, bad, cell_err, finite, flag, index, json, table};
use super::{ImportError, fail};
use crate::columns::Columns;

/// Most steps an import accepts: 8 frequencies × 32 levels.
pub const MAX_STEPS: usize = 256;
/// Most measured inputs.
pub const MAX_INPUTS: usize = 8;

const HEADER: &str =
    "input,step,freq_hz,level_dbfs,reference_dbfs,measured_dbfs,gain_db,thd_db,thd_n_db,clipped";
const BELOW: &str = "<=";

/// The grid of a level-steps trace: the one log-grid column nearest its first frequency.
pub fn grid(freq: Hz) -> GridDef {
    super::dynamics::grid(freq)
}

/// The columns of a level-steps trace: its one column, a gap.
pub fn columns() -> Columns {
    super::dynamics::columns()
}

/// A measured input's facts, as the `# level_steps_inputs:` line holds them.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct InputFacts {
    input: u16,
    name: String,
    kind: SweepInputKind,
    remote: bool,
}

fn level_text(l: StepLevel) -> String {
    match l {
        StepLevel::Db { value } => format!("{}", value.0),
        StepLevel::BelowFloor { bound } => format!("{BELOW}{}", bound.0),
        StepLevel::CantTell => CANT_TELL.into(),
    }
}

fn parse_level(no: usize, col: &str, v: &str) -> Result<StepLevel, ImportError> {
    Ok(if v == CANT_TELL {
        StepLevel::CantTell
    } else if let Some(b) = v.strip_prefix(BELOW) {
        StepLevel::BelowFloor {
            bound: Db(finite(no, col, b)?),
        }
    } else {
        StepLevel::Db {
            value: Db(finite(no, col, v)?),
        }
    })
}

/// The level-steps part of an export: header lines, then the table.
pub(super) fn write(out: &mut String, d: &LevelStepsData) {
    let facts: Vec<InputFacts> = d
        .inputs
        .iter()
        .map(|i| InputFacts {
            input: i.input,
            name: i.name.clone(),
            kind: i.kind,
            remote: i.remote,
        })
        .collect();
    let _ = writeln!(out, "# level_steps_info: {}", json(&d.info));
    let _ = writeln!(out, "# level_steps_inputs: {}", json(&facts));
    let rows: usize = d.inputs.iter().map(|i| i.rows.len()).sum();
    let _ = writeln!(out, "# level_steps_rows: {{\"rows\":{rows}}}");
    out.push_str(HEADER);
    out.push('\n');
    for i in &d.inputs {
        for (s, r) in i.rows.iter().enumerate() {
            let step = d.info.steps.get(s);
            let _ = writeln!(
                out,
                "{},{},{},{},{},{},{},{},{},{}",
                u32::from(i.input) + 1,
                s + 1,
                step.map_or(f64::NAN, |x| x.freq.0),
                step.map_or(f64::NAN, |x| x.level.0),
                r.reference.0,
                r.measured.0,
                r.gain.0,
                level_text(r.thd),
                level_text(r.thd_n),
                r.clipped,
            );
        }
    }
}

/// Reads the level-steps part of an export (module docs).
pub(super) fn read(lines: &[(usize, &str)]) -> Result<LevelStepsData, ImportError> {
    let mut info: Option<LevelStepsInfo> = None;
    let mut facts: Option<Vec<InputFacts>> = None;
    let mut rows_at = None;
    for (k, &(no, l)) in lines.iter().enumerate() {
        let l = l.trim();
        if let Some(v) = l.strip_prefix("# level_steps_info: ") {
            info = Some(serde_json::from_str(v).map_err(|e| bad(no, "level_steps_info", &e))?);
        } else if let Some(v) = l.strip_prefix("# level_steps_inputs: ") {
            facts = Some(serde_json::from_str(v).map_err(|e| bad(no, "level_steps_inputs", &e))?);
        } else if l.starts_with("# level_steps_rows: ") {
            rows_at = Some(k);
        }
    }
    let missing = |what: &str| fail(None, ImportProblem::BadHeader, format!("no {what} line"));
    let info = info.ok_or_else(|| missing("level_steps_info"))?;
    let facts = facts.ok_or_else(|| missing("level_steps_inputs"))?;
    let rows_at = rows_at.ok_or_else(|| missing("level_steps_rows"))?;
    let n_steps = info.steps.len();
    let mut inputs: Vec<LevelStepsInput> = facts
        .into_iter()
        .map(|f| LevelStepsInput {
            input: f.input,
            name: f.name,
            kind: f.kind,
            remote: f.remote,
            rows: Vec::with_capacity(n_steps),
        })
        .collect();
    crate::check::level_steps_shape(&info, inputs.len())
        .map_err(|e| fail(None, ImportProblem::BadHeader, e))?;
    let (rows, _): (Rows<'_>, usize) = table(lines, rows_at, HEADER, n_steps * inputs.len())?;
    let cols: Vec<&str> = HEADER.split(',').collect();
    for (no, c) in rows {
        let input_no = c[0]
            .parse::<u32>()
            .ok()
            .and_then(|x| x.checked_sub(1))
            .and_then(|x| u16::try_from(x).ok())
            .ok_or_else(|| cell_err(no, cols[0], c[0]))?;
        let Some(inp) = inputs.iter_mut().find(|i| i.input == input_no) else {
            return Err(cell_err(no, cols[0], c[0]));
        };
        let step = index(no, cols[1], c[1], n_steps)?;
        if step != inp.rows.len() {
            return Err(fail(
                Some(no),
                ImportProblem::BadNumber,
                format!("step {}: steps of an input run 1, 2 … in order", step + 1),
            ));
        }
        let f = |i: usize| finite(no, cols[i], c[i]);
        let played = &info.steps[step];
        if f(2)? != played.freq.0 || f(3)? != played.level.0 {
            return Err(fail(
                Some(no),
                ImportProblem::BadNumber,
                format!("step {}: not the step level_steps_info lists", step + 1),
            ));
        }
        inp.rows.push(LevelStepRow {
            reference: Dbfs(f(4)?),
            measured: Dbfs(f(5)?),
            gain: Db(f(6)?),
            thd: parse_level(no, cols[7], c[7])?,
            thd_n: parse_level(no, cols[8], c[8])?,
            clipped: flag(no, cols[9], c[9])?,
        });
    }
    let d = LevelStepsData { info, inputs };
    crate::check::level_steps(&d).map_err(|e| fail(None, ImportProblem::NoData, e))?;
    Ok(d)
}
