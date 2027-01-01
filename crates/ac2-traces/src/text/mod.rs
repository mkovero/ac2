//! Text formats: ac2 CSV (export and re-import) and analyzer text exports (import).
//!
//! # ac2 CSV
//!
//! ```text
//! # ac2 trace export v7
//! # name: Main L pre EQ
//! # kind: transfer
//! # source: captured from "main-l" (measurement 1), stream epoch 3, sample 480000
//! # delay_ms: 12.5
//! # …                      (every metadata field, one per line)
//! # grid: {"type":"log","ppo":48,"k_min":-240,"k_max":239}
//! freq_hz,mag_db,phase_deg,coherence
//! 19.99700,-3.25,45.5,0.98
//! ```
//!
//! Columns are as measured: offset, polarity, nudge, smoothing and a mic curve applied after
//! capture are display edits, listed in the header but not applied. `phase_deg` /
//! `coherence` are present only when the trace has them. A gap is `nan`. Values are written
//! in their shortest exact form, so an export re-imports bit-for-bit onto the grid named in
//! the header. A trace of a silent input is all gaps: a session reads it back as stored
//! ([`read_stored`]), an import refuses a file with fewer than two magnitudes. The import
//! keeps the name, kind and `delay_ms` (the delay the phase is referred to); the other
//! display edits start fresh.
//!
//! A sweep trace adds `h2_db,h2_floor_db,…,thd_db,thd_floor_db` after `phase_deg`: each
//! harmonic order's level and noise floor in dB re the fundamental at the row's (fundamental)
//! frequency, then the total, then the reference input's own orders
//! (`ref_h2_db,ref_h2_floor_db,…`, absent from an export written without them), then each
//! stated undriven input's crosstalk re the fundamental and its floor
//! (`xtalk1_db,xtalk1_floor_db,…`, in the order of the header line
//! `# sweep_crosstalk: [{"input":…,"name":…,"mic":…,"mic_curve":…}]`, both absent for a sweep
//! without crosstalk inputs; a reader of this version that meets a file without them reads
//! none). The crosstalk columns are as measured, as every column is: `mic_curve` names the
//! correction of the undriven input, said again for reading in one line `# crosstalk_mic: …`
//! per input, and an import comes back without it. Its analysis facts are one JSON header line
//! (`# sweep_info: {…}`, [`SweepInfo`]), its decimated impulse response a second table after
//! the frequency rows, announced by `# sweep_ir: {"t0":…,"dt":…,"points":n}`:
//!
//! ```text
//! t_s,linear,etc_db
//! -0.0021,0.0003,-71.5
//! ```
//!
//! (`t_s` = `t0 + i·dt` re the arrival, written for reading; the import uses `t0`/`dt`).
//! Its ISO 3382-1 room parameters are one JSON header line (`# room_metrics: {…}`,
//! [`RoomAcoustics`]) and, for reading, a table of comment lines after the impulse
//! response (`# band_hz,edt_s,…`; a refused value reads `refused:<why>`).
//! Where its columns are finer than its windows resolve is one JSON header line
//! (`# sweep_unresolved: {…}`, [`SweepUnresolved`]).
//! Such an export re-imports as the sweep trace it was.
//!
//! A transfer trace captured with an impulse response ([`TransferIr`]) writes it the same
//! way: `# transfer_ir: {"sample_rate_hz":…,"t0":…,"dt":…,"points":n}` and the same
//! `t_s,linear,etc_db` table after the frequency rows, `t_s` re the trace's `delay_ms` (the
//! inserted delay at capture). It re-imports with the trace.
//! A captured spectrum's analysis and its band levels at capture are one JSON header line
//! (`# spectrum: {…}`, [`SpectrumCapture`]), written again for reading as `# analysis: …` and
//! `# band_level: …`; the import reads the JSON line. A reader of this version that meets a
//! file without it (written before spectra kept their analysis) reads the trace without.
//!
//! A transfer trace captured while part of it was from before a pause of the signal says
//! which columns, and how old they and its impulse response were, in one JSON header line
//! (`# stale_at_capture: {…}`, [`StaleCapture`](ac2_proto::model::StaleCapture)); without
//! the line no part was.
//!
//! A trace recorded across rigs whose clocks did not hold through it names those rigs in one
//! JSON header line (`# clocks_lost: ["ketunkolo"]`), and so does what was made of it.
//!
//! A line beginning `# impulse response:` stands between the two tables in every export that
//! has both: they differ in column count, and that line is what a reader splits on.
//!
//! Only this version is read: a file of another version is refused with
//! [`ImportProblem::BadHeader`], naming its version and this one. A sweep without its
//! analysis facts, impulse response or distortion columns is refused too: its header
//! promises them, so a file without them is damaged.
//!
//! # Analyzer text
//!
//! Liberal in what it reads: columns separated by commas, semicolons (decimal commas
//! allowed), tabs or spaces; comment lines starting with `#`, `*`, `;`, `%`, `!` or `//`;
//! header lines before the first data row (mapped by name when they name the columns:
//! freq, mag/SPL/dB/level, phase/deg, coh); otherwise columns are positional
//! `freq mag [phase] [coherence]`. Coherence in percent (most values above 1) is scaled to 0…1.
//! Strict in what it accepts: frequencies positive and strictly ascending, every row with
//! the same column count, at least two finite magnitudes. Data off a known grid is
//! resampled onto a log grid (linear in dB over log frequency).
//!
//! [`SweepInfo`]: ac2_proto::model::SweepInfo
//! [`RoomAcoustics`]: ac2_proto::model::RoomAcoustics
//! [`SweepUnresolved`]: ac2_proto::model::SweepUnresolved
//! [`SpectrumCapture`]: ac2_proto::model::SpectrumCapture

mod ac2;
pub mod apo;
pub mod dynamics;
pub mod eq;
mod export;
pub mod level_steps;
mod table;

pub use ac2::header_kind;
pub use export::export_csv;

use ac2_proto::GridDef;
use ac2_proto::ImportProblem;
use ac2_proto::model::{
    ImportFormat, ImportNote, ImportRole, MicState, SweepData, TraceIr, TraceKind, TraceMicCurve,
    TransferIr,
};
use ac2_proto::units::{Hz, Seconds};
use serde::{Deserialize, Serialize};

use crate::columns::Columns;

use ac2::import_ac2;
use table::{Origin, on_import_grid, table, validate};

/// First line of an ac2 CSV file of this format version.
pub const AC2_CSV_MAGIC: &str = "# ac2 trace export v7";
const AC2_CSV_PREFIX: &str = "# ac2 trace export";
/// Column header of an export's impulse-response table.
const IR_HEADER: &str = "t_s,linear,etc_db";

/// One entry of the `# sweep_crosstalk:` header line: whose crosstalk the `xtalk<n>`
/// columns hold, with its mic and mic curve as the trace's own (absent from a file written
/// without them).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CrosstalkHeader {
    input: u16,
    name: String,
    mic: Option<MicState>,
    mic_curve: Option<Box<TraceMicCurve>>,
}

/// The `# sweep_ir:` header line: where the impulse response's points sit in time.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct IrHeader {
    t0: Seconds,
    dt: Seconds,
    points: u32,
}

impl IrHeader {
    fn of(ir: &TraceIr) -> Self {
        Self {
            t0: ir.t0,
            dt: ir.dt,
            points: u32::try_from(ir.linear.len().min(ir.etc_db.len())).unwrap_or(u32::MAX),
        }
    }
}

/// The `# transfer_ir:` header line: a transfer trace's impulse response, with the sample
/// rate it was measured at.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TransferIrHeader {
    sample_rate_hz: Hz,
    t0: Seconds,
    dt: Seconds,
    points: u32,
}

/// Which header line announced an impulse-response table.
#[derive(Debug, Clone, Copy, PartialEq)]
enum IrAnnounce {
    Sweep(IrHeader),
    Transfer(TransferIrHeader),
}

impl IrAnnounce {
    fn key(self) -> &'static str {
        match self {
            Self::Sweep(_) => "sweep_ir",
            Self::Transfer(_) => "transfer_ir",
        }
    }

    /// The announced table's length and timing, checked before the table is read (its
    /// vectors are sized from `points`), and a transfer IR's sample rate.
    fn check(self) -> Result<(), String> {
        let h = self.table();
        crate::check::ir_points(h.points)?;
        crate::check::ir_timing(h.t0.0, h.dt.0)?;
        if let Self::Transfer(t) = self
            && !(t.sample_rate_hz.0.is_finite() && t.sample_rate_hz.0 > 0.0)
        {
            return Err("impulse response sample rate must be finite and above 0".into());
        }
        Ok(())
    }

    fn table(self) -> IrHeader {
        match self {
            Self::Sweep(h) => h,
            Self::Transfer(h) => IrHeader {
                t0: h.t0,
                dt: h.dt,
                points: h.points,
            },
        }
    }
}

/// A refused import.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportError {
    /// 1-based line, when the problem has one.
    pub line: Option<u32>,
    /// Problem.
    pub problem: ImportProblem,
    /// Human-readable detail.
    pub msg: String,
}

impl std::fmt::Display for ImportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.line {
            Some(l) => write!(f, "line {l}: {}", self.msg),
            None => f.write_str(&self.msg),
        }
    }
}

impl std::error::Error for ImportError {}

pub(crate) fn fail(
    line: Option<usize>,
    problem: ImportProblem,
    msg: impl Into<String>,
) -> ImportError {
    ImportError {
        line: line.map(|l| u32::try_from(l).unwrap_or(u32::MAX)),
        problem,
        msg: msg.into(),
    }
}

/// A parsed file, on its grid.
#[derive(Debug, Clone, PartialEq)]
pub struct Imported {
    /// Name from an ac2 CSV header.
    pub name: Option<String>,
    /// Format actually parsed.
    pub format: ImportFormat,
    /// Kind (`target` for the target role; else from an ac2 header, else transfer).
    pub kind: TraceKind,
    /// Grid of `columns`.
    pub grid: GridDef,
    /// Data.
    pub columns: Columns,
    /// Data rows read.
    pub rows: usize,
    /// Delay the phase is referred to (an ac2 CSV's `delay_ms`); `None` for files that do
    /// not state one.
    pub delay: Option<Seconds>,
    /// A sweep export's distortion, impulse response and analysis facts (`kind` is then
    /// `sweep`).
    pub sweep: Option<SweepData>,
    /// A dynamics export's step table and envelopes (`kind` is then `dynamics`).
    pub dynamics: Option<Box<ac2_proto::model::DynamicsData>>,
    /// A level-steps export's table (`kind` is then `level steps`).
    pub level_steps: Option<Box<ac2_proto::model::LevelStepsData>>,
    /// A transfer export's impulse response (`kind` is then `transfer`).
    pub ir: Option<TransferIr>,
    /// A spectrum export's analysis and band levels at capture.
    pub spectrum: Option<Box<ac2_proto::model::SpectrumCapture>>,
    /// The part of an exported transfer trace averaged from before a pause of the signal.
    pub stale: Option<Box<ac2_proto::model::StaleCapture>>,
    /// The remote rigs whose clocks did not hold through the run that recorded an exported
    /// trace.
    pub clocks_lost: Vec<String>,
    /// What the file held that the import does not keep.
    pub notes: Vec<ImportNote>,
    /// An impulse-response file's facts ([`crate::ir_wav`]).
    pub ir_file: Option<Box<ac2_proto::model::IrFile>>,
    /// An ac2 CSV's header said its levels are one level less another, dB.
    pub level_difference: bool,
}

fn decode(content: &[u8]) -> Result<String, ImportError> {
    if content.contains(&0) {
        return Err(fail(None, ImportProblem::NotText, "not a text file"));
    }
    let s = match std::str::from_utf8(content) {
        Ok(s) => s.to_owned(),
        // Older analyzers write Windows-1252 / Latin-1 (`°` in headers); every byte maps.
        Err(_) => content.iter().map(|b| char::from(*b)).collect(),
    };
    Ok(s.trim_start_matches('\u{feff}').to_owned())
}

fn numbered(text: &str) -> Vec<(usize, &str)> {
    text.lines().enumerate().map(|(i, l)| (i + 1, l)).collect()
}

/// Reads back the ac2 CSV of a trace ac2 stored (a session's or the autosave's), whatever
/// it holds: a trace of a silent input has no magnitude in any row, where [`import`] asks
/// for two.
pub(crate) fn read_stored(content: &[u8]) -> Result<Imported, ImportError> {
    import_ac2(&numbered(&decode(content)?), Origin::Stored)
}

fn import_text(lines: &[(usize, &str)]) -> Result<Imported, ImportError> {
    let t = table(lines, None)?;
    let raw = validate(&t, Origin::Given)?;
    let rows = raw.freqs.len();
    let (grid, columns) = on_import_grid(raw, None)?;
    Ok(Imported {
        name: None,
        format: ImportFormat::AnalyzerText,
        kind: TraceKind::Transfer,
        grid,
        columns,
        rows,
        delay: None,
        sweep: None,
        dynamics: None,
        level_steps: None,
        ir: None,
        notes: Vec::new(),
        spectrum: None,
        stale: None,
        clocks_lost: Vec::new(),
        ir_file: None,
        level_difference: false,
    })
}

/// Parses an imported file. A target keeps the magnitude only; a sweep export with its
/// analysis facts and impulse response is a sweep again, without them its transfer
/// function ([`Imported::notes`] says why).
pub fn import(
    content: &[u8],
    format: ImportFormat,
    role: ImportRole,
) -> Result<Imported, ImportError> {
    let text = decode(content)?;
    let lines = numbered(&text);
    let ac2 = || {
        lines
            .iter()
            .find(|(_, l)| !l.trim().is_empty())
            .is_some_and(|(_, l)| l.trim().starts_with(AC2_CSV_PREFIX))
    };
    let mut imported = match format {
        ImportFormat::Ac2Csv => import_ac2(&lines, Origin::Given)?,
        ImportFormat::AnalyzerText => import_text(&lines)?,
        ImportFormat::Auto if ac2() => import_ac2(&lines, Origin::Given)?,
        ImportFormat::Auto => import_text(&lines)?,
        ImportFormat::IrWav => {
            return Err(fail(
                None,
                ImportProblem::NotText,
                "an impulse-response WAV file is not text (crate::import_file reads it)",
            ));
        }
    };
    if role == ImportRole::Target && imported.kind == TraceKind::Dynamics {
        return Err(fail(
            None,
            ImportProblem::NoData,
            "a dynamics export holds no magnitude to be a target",
        ));
    }
    if role == ImportRole::Target && imported.kind == TraceKind::LevelSteps {
        return Err(fail(
            None,
            ImportProblem::NoData,
            "a level-steps export holds no magnitude to be a target",
        ));
    }
    if role == ImportRole::Target {
        // A target is a specified magnitude: nothing measured comes with it.
        imported.kind = TraceKind::Target;
        imported.columns.phase_deg = None;
        imported.columns.coherence = None;
        imported.sweep = None;
        imported.dynamics = None;
        imported.level_steps = None;
        imported.ir = None;
        imported.delay = None;
        imported.notes.clear();
    } else if imported.kind == TraceKind::Target {
        // A target exported and re-imported as a trace is a magnitude-only transfer curve.
        imported.kind = TraceKind::Transfer;
    }
    Ok(imported)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::ac2::{kind_from_header, kind_header};
    use super::table::{Delim, Layout, detect, named};
    use super::*;
    use ac2_proto::model::{LevelScale, SpecLevel};

    #[test]
    fn delimiters() {
        assert_eq!(detect("20,-3.5,10"), Some(Delim::Comma));
        assert_eq!(detect("20;-3,5;10"), Some(Delim::Semicolon));
        assert_eq!(detect("20\t-3.5\t10"), Some(Delim::Tab));
        assert_eq!(detect("  20   -3.5 10 "), Some(Delim::Space));
        assert_eq!(detect("20 -3,5 10"), Some(Delim::Space));
        assert_eq!(detect("Freq(Hz) SPL(dB)"), None);
    }

    #[test]
    fn header_names() {
        let h = |s: &[&str]| s.iter().map(|x| (*x).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            named(&h(&[
                "Frequency (Hz)",
                "Coherence",
                "Magnitude (dB)",
                "Phase (deg)"
            ])),
            Some(Layout {
                freq: 0,
                mag: 2,
                phase: Some(3),
                coh: Some(1),
            })
        );
        assert_eq!(named(&h(&["a", "b"])), None);
    }

    #[test]
    fn spectrum_kinds_name_their_scale_and_level() {
        for scale in [LevelScale::Dbfs, LevelScale::DbSpl] {
            for level in [SpecLevel::Tone, SpecLevel::Density] {
                let k = TraceKind::Spectrum { scale, level };
                assert_eq!(kind_from_header(kind_header(k)), Some(k), "{k:?}");
            }
        }
        // Files of before the level choice read tone, what their spectra held.
        assert_eq!(
            kind_from_header("spectrum dB SPL"),
            Some(TraceKind::Spectrum {
                scale: LevelScale::DbSpl,
                level: SpecLevel::Tone
            })
        );
        assert_eq!(
            kind_header(TraceKind::Spectrum {
                scale: LevelScale::DbSpl,
                level: SpecLevel::Density
            }),
            "spectrum dB SPL/Hz"
        );
    }

    /// A level less another is in dB: its line never ends in the operands' unit, and reads
    /// back with them; a kind without a level scale is never a difference.
    #[test]
    fn a_level_difference_is_named_one() {
        use super::ac2::{kind_from_line, kind_line};
        for scale in [LevelScale::Dbfs, LevelScale::DbSpl] {
            for k in [
                TraceKind::Rta {
                    scale,
                    weighting: None,
                },
                TraceKind::Spectrum {
                    scale,
                    level: SpecLevel::Tone,
                },
                TraceKind::Spectrum {
                    scale,
                    level: SpecLevel::Density,
                },
            ] {
                for difference in [false, true] {
                    let line = kind_line(k, difference);
                    assert_eq!(line.contains("level difference dB"), difference, "{line}");
                    assert_eq!(kind_from_line(&line), Some((k, difference)), "{line}");
                }
            }
        }
        assert_eq!(
            kind_line(
                TraceKind::Rta {
                    scale: LevelScale::Dbfs,
                    weighting: None,
                },
                true
            ),
            "rta level difference dB (operands dBFS)"
        );
        assert_eq!(
            kind_from_line("level level difference dB (operands steps)"),
            None
        );
    }
}
