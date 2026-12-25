//! Stored traces outside the live DSP path: the column data a trace holds, capture from a
//! published frame, averaging, math traces' combinations, the text formats traces are imported from and
//! exported to, and the session directory format.
//!
//! The daemon owns the trace store and calls into this crate. Display edits (offset, polarity,
//! nudge, smoothing, a mic curve applied after capture) are never baked into stored
//! columns: columns stay as measured, and the display smoothing and mic curve are applied
//! only when a trace's data is served ([`smooth`], [`mic`]).
#![forbid(unsafe_code)]

pub mod band_levels;
pub mod band_log;
pub mod check;
pub mod columns;
pub mod dynamics;
pub mod eq;
pub mod ir_wav;
mod log_files;
pub mod log_mark;
pub mod math;
pub mod meta;
pub mod mic;
pub mod ops;
pub mod peaks;
pub mod raw;
pub mod readings;
pub mod rig_logs;
pub mod session;
pub mod shared;
pub mod smooth;
pub mod target;
pub mod text;
mod tones;

pub use columns::{Columns, StoredTrace, resample};
pub use ops::{OpError, average, capture_columns};
pub use session::SessionError;
pub use text::{ImportError, Imported, export_csv, import};

use ac2_proto::ctrl::ImportProblem;
use ac2_proto::model::{ImportFormat, ImportRole, IrImport};

/// Parses a file sent to `trace.import`: a WAV / RF64 impulse response ([`ir_wav`]) when
/// `format` says so or, for `auto`, when the file starts like one; text otherwise
/// ([`text::import`]). Impulse-response options with a text file, and an impulse response
/// as a target curve, are refused.
pub fn import_file(
    content: &[u8],
    format: ImportFormat,
    role: ImportRole,
    ir: Option<IrImport>,
) -> Result<Imported, ImportError> {
    let wav = match format {
        ImportFormat::IrWav => true,
        ImportFormat::Auto => ir_wav::is_wav(content),
        ImportFormat::Ac2Csv | ImportFormat::AnalyzerText => false,
    };
    if !wav {
        if ir.is_some() {
            return Err(text::fail(
                None,
                ImportProblem::BadOptions,
                "impulse-response options are for a WAV file; this one is text",
            ));
        }
        return import(content, format, role);
    }
    if role == ImportRole::Target {
        return Err(text::fail(
            None,
            ImportProblem::BadOptions,
            "an impulse response is a measured response, not a target curve: import it as a trace",
        ));
    }
    ir_wav::import(content, ir.unwrap_or_default())
}
