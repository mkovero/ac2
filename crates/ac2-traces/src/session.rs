//! Session directories: measurements and traces saved by `file.save`, read by `file.load`.
//!
//! ```text
//! <dir>/session.json                 manifest (format, version, measurements, trace metadata)
//! <dir>/session.prev.json            the autosave's previous manifest ([`save_autosave`])
//! <dir>/traces/<id>-<hash>.csv       one ac2 CSV per trace (columns; header repeats metadata)
//! <dir>/spl/<name>.csv               one per-second log per SPL meter ([`ac2_proto::spl_log`])
//! <dir>/spl/<name>.bands.csv         its band meter's per-second log ([`crate::band_log`])
//! <dir>/spl/<name>.csv.mark          the SPL log's high-water mark ([`crate::log_mark`])
//! ```
//!
//! A sweep trace's CSV holds all of it: distortion curves as columns, analysis facts in its
//! header and the impulse response as a second table ([`crate::text`]); a transfer trace
//! captured with an impulse response keeps it the same way. A mic curve applied
//! to a trace after capture keeps its points in the manifest (`mic_curve_points`), so the
//! trace reads the same after the calibration store changed.
//!
//! The manifest names the files it belongs to. A trace file is named by a hash of its
//! content, so it never changes once written: a save writes only the trace files that are
//! not there yet, then replaces the manifest (write to a temporary file, then rename). A
//! reader therefore sees either the old session or the new one, never a mix, even if a save
//! is interrupted; files no manifest names are removed after the manifest is in place.
//!
//! The autosave keeps its SPL logs as files that grow a line at a time (the daemon appends
//! to them between saves); its manifest names them and a save leaves them alone. A log's
//! last line may therefore be cut short by a power cut, which a load reads past
//! ([`spl_log::import_csv`]).
//!
//! The manifest carries `format: "ac2-session"` and `version`. A file of another version is
//! refused with that version named — there is no migration and no best-effort read.
//!
//! What a session holds: measurement configurations (with their applied delay, tracking
//! and running flags), each SPL meter's per-second log (so its Leq windows carry on
//! after a load or a daemon restart) and stored traces with all metadata, display edits
//! and slots.
//! Trace columns are saved unsmoothed and uncorrected; a trace's display smoothing
//! (`edit.smoothing`) and applied mic curve (`mic_curve`) are applied again when the loaded
//! trace is served.
//! It never holds generator state: a loaded session is always disarmed with no owner.
//! Calibrations are the calibration store's, not the session's.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use ac2_proto::GridDef;
use ac2_proto::model::{
    ColourFamily, ImportFormat, ImportRole, MeasConfig, PaneLayout, PlanSpec, RemoteInput,
    SplLogRow, TraceKind, TraceMeta, WalkState,
};
use ac2_proto::units::{Db, MeasId, Seconds, WallNs};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::band_log::{self, BandLogRow};
use crate::columns::StoredTrace;
use crate::text::{export_csv, import};
use ac2_proto::spl_log::{self, SplLogInfo};

/// `format` of every manifest.
pub const FORMAT: &str = "ac2-session";
/// The one manifest version this build reads and writes.
pub const VERSION: u32 = 54;
/// Manifest file name.
pub const MANIFEST: &str = "session.json";
/// The autosave's previous manifest, beside [`MANIFEST`].
pub const PREV_MANIFEST: &str = "session.prev.json";
const TRACE_DIR: &str = "traces";
/// Subdirectory of the SPL logs.
pub const SPL_DIR: &str = "spl";

/// A measurement as saved.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedMeasurement {
    /// Id at save time.
    pub id: MeasId,
    /// Configuration.
    pub config: MeasConfig,
    /// Running when saved (restarted on load when a session is open).
    pub running: bool,
    /// Transfer measurements: the applied delay and whether tracking was on.
    pub delay: Option<SavedDelay>,
    /// Colour family the operator chose; `None`: the one the id gives.
    pub colour: Option<ColourFamily>,
    /// The panes clients show while it is selected; `None`: none of its own.
    pub layout: Option<PaneLayout>,
    /// Display offset of its live curves.
    pub offset: Db,
    /// Polarity of its live curve (a transfer measurement's).
    pub polarity: ac2_proto::model::Polarity,
    /// The coherence under which the panes it leads leave a transfer curve's columns out.
    pub coherence_mask: Option<f64>,
    /// The curve the panes it leads refer phase to.
    pub phase_reference: Option<ac2_proto::model::CurveRef>,
    /// Whether its live curves are drawn.
    pub visible: bool,
    /// EQ what-if sets (their filter curves are recomputed on load).
    pub eq: Vec<ac2_proto::model::EqSet>,
    /// The number its next sweep or dynamics run takes: past every run it has made, those
    /// whose traces were deleted since included, so a number never names two runs.
    pub next_run: u32,
}

/// Delay of a saved transfer measurement.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedDelay {
    /// Applied delay.
    pub applied: Seconds,
    /// What `delay.nudge` steps added to the arrival
    /// ([`ac2_proto::model::Delay::nudged`]).
    pub nudged: Seconds,
    /// Tracking on.
    pub tracking: bool,
}

/// A trace entry of the manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedTrace {
    /// Metadata.
    pub meta: TraceMeta,
    /// Grid of the data.
    pub grid: GridDef,
    /// Data file, relative to the session directory.
    pub file: String,
    /// Points (Hz, dB) of the mic curve applied after capture (`meta.mic_curve`).
    pub mic_curve_points: Option<Vec<[f64; 2]>>,
}

/// An SPL log entry of the manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedSplLogFile {
    /// SPL measurement.
    pub meas: MeasId,
    /// Log file, relative to the session directory.
    pub file: String,
    /// The band meter's per-second log beside it ([`crate::band_log`]), if one was kept.
    pub bands: Option<String>,
}

/// The manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// Always [`FORMAT`].
    pub format: String,
    /// Always [`VERSION`].
    pub version: u32,
    /// When saved.
    pub saved_at: WallNs,
    /// Measurements.
    pub measurements: Vec<SavedMeasurement>,
    /// Per-second logs of the SPL meters.
    pub spl_logs: Vec<SavedSplLogFile>,
    /// Traces.
    pub traces: Vec<SavedTrace>,
    /// Spatial walks.
    pub walks: Vec<WalkState>,
    /// The plans the walks walk (the session's copies).
    pub plans: Vec<PlanSpec>,
    /// The other rigs' inputs the session took, by slot: a measurement on session channel
    /// `REMOTE_BASE + slot` read that rig's channel.
    pub remote_inputs: Vec<RemoteInput>,
}

/// One SPL meter's log in memory.
#[derive(Debug, Clone, PartialEq)]
pub struct SavedSplLog {
    /// Measurement, name, input, mic (the file's header).
    pub info: SplLogInfo,
    /// Rows, oldest first.
    pub rows: Vec<SplLogRow>,
    /// The band meter's rows, oldest first (empty when it never ran).
    pub bands: Vec<BandLogRow>,
    /// Its high-water mark: written beside the log when set; read back from beside it.
    pub mark: Option<crate::log_mark::LogMark>,
}

/// Where a loaded SPL log came from, for appending to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplLogOnDisk {
    /// SPL measurement.
    pub meas: MeasId,
    /// Log file, relative to the session directory.
    pub file: String,
    /// Rows read.
    pub rows: u64,
    /// Bytes up to the end of the last whole line.
    pub complete_len: u64,
    /// Where its band log was read from.
    pub bands: Option<BandLogOnDisk>,
    /// Why its high-water mark could not be read (missing, unreadable); `None` when read.
    pub mark_fault: Option<String>,
}

/// Where a loaded band log came from, for appending to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BandLogOnDisk {
    /// Log file, relative to the session directory.
    pub file: String,
    /// Rows read.
    pub rows: u64,
    /// Bytes up to the end of the last whole line.
    pub complete_len: u64,
}

/// A whole session in memory.
#[derive(Debug, Clone, PartialEq)]
pub struct Session {
    /// When saved.
    pub saved_at: WallNs,
    /// Measurements.
    pub measurements: Vec<SavedMeasurement>,
    /// SPL logs (of measurements in `measurements`).
    pub spl_logs: Vec<SavedSplLog>,
    /// Traces with data.
    pub traces: Vec<StoredTrace>,
    /// Spatial walks.
    pub walks: Vec<WalkState>,
    /// The plans the walks walk (the session's copies).
    pub plans: Vec<PlanSpec>,
    /// The other rigs' inputs the session took, by slot: a measurement on session channel
    /// `REMOTE_BASE + slot` read that rig's channel.
    pub remote_inputs: Vec<RemoteInput>,
}

/// Session file failures.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SessionError {
    /// No session at that path.
    #[error("no session at {0}")]
    NotFound(PathBuf),
    /// The directory holds something else.
    #[error("{0} is not an ac2 session")]
    NotASession(PathBuf),
    /// Another format version.
    #[error("{path}: session format version {found}; this build reads version {VERSION} only")]
    Version {
        /// Directory.
        path: PathBuf,
        /// Version in the manifest; one beyond `u32` reads as `u32::MAX`.
        found: u32,
    },
    /// An unusable session name.
    #[error(
        "session name {0:?}: use letters, digits, space, '-', '_' or '.', not starting with '.'"
    )]
    BadName(String),
    /// File system error.
    #[error("{path}: {msg}")]
    Io {
        /// Path.
        path: PathBuf,
        /// Error.
        msg: String,
    },
    /// A log of another format version: not damaged, but not read by this build.
    #[error("{path}: {what} version {found}; this build reads version {reads} only")]
    LogVersion {
        /// Path.
        path: PathBuf,
        /// "SPL log" or "band log".
        what: &'static str,
        /// Version in its first line.
        found: u32,
        /// The version this build reads.
        reads: u32,
    },
    /// Present but unreadable.
    #[error("{path}: damaged session: {msg}")]
    Corrupt {
        /// Path.
        path: PathBuf,
        /// What is wrong.
        msg: String,
    },
}

fn io(path: &Path) -> impl FnOnce(std::io::Error) -> SessionError + '_ {
    move |e| SessionError::Io {
        path: path.to_owned(),
        msg: e.to_string(),
    }
}

/// Checks a session name (one directory level under the session directory): letters,
/// digits, ` `, `-`, `_`, `.`, not starting with `.` (so never `..` or hidden) and not
/// ending in `.` or a space. The same everywhere, so a session named on Linux moves to
/// Windows: Windows drops a trailing dot (`show.` would be `show`) and reserves its device
/// names (`CON`, `NUL`, `COM1`, … with any extension).
pub fn validate_name(name: &str) -> Result<(), SessionError> {
    let ok = !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('.')
        && !name.ends_with('.')
        && name.trim() == name
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.'))
        && !ac2_archive::windows_device(name);
    if ok {
        Ok(())
    } else {
        Err(SessionError::BadName(name.to_owned()))
    }
}

/// Writes `bytes` to `path` atomically: a temporary file in the same directory, synced,
/// renamed over the target, the directory synced, so that after a power cut the file is the
/// old one or the new one and a manifest written after it never names a file that is gone.
/// The temporary file goes on failure (on a full disk it would hold the space a retry needs).
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), SessionError> {
    let dir = match path.parent() {
        Some(d) if !d.as_os_str().is_empty() => d,
        _ => Path::new("."),
    };
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = dir.join(format!(".{name}.tmp-{}", std::process::id()));
    let written = fs::File::create(&tmp)
        .and_then(|mut f| f.write_all(bytes).and_then(|()| f.sync_all()))
        .map_err(io(&tmp))
        .and_then(|()| fs::rename(&tmp, path).map_err(io(path)));
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written?;
    sync_dir(dir).map_err(io(dir))
}

/// Syncs directory `dir` (a rename or new file in it survives a power cut); nothing on
/// Windows, where directories cannot be opened for sync.
fn sync_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    fs::File::open(dir)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

/// FNV-1a, 64 bits: names a trace file by its content. Only equal content must give equal
/// names (a collision among a session's few traces is out of reach at 64 bits), and the
/// algorithm is fixed so that names stay the same across builds.
fn content_hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// How [`save_into`] treats the SPL logs and the manifest it replaces.
enum Mode<'a> {
    /// Every log written out whole; the old manifest goes.
    Whole,
    /// The logs are `linked` files kept up by the caller; the old manifest becomes
    /// [`PREV_MANIFEST`] and its files stay, as do the files `keep` names.
    Autosave {
        linked: &'a [SavedSplLogFile],
        keep: &'a [String],
    },
}

/// Saves `s` into `dir` (created if missing). Returns the manifest written.
pub fn save(dir: &Path, s: &Session) -> Result<Manifest, SessionError> {
    if dir.exists() && !dir.is_dir() {
        return Err(SessionError::NotASession(dir.to_owned()));
    }
    // Refuse to scatter files into a directory that holds something other than a session.
    if dir.is_dir() && !dir.join(MANIFEST).exists() {
        let has_files = fs::read_dir(dir).map_err(io(dir))?.next().is_some();
        if has_files {
            return Err(SessionError::NotASession(dir.to_owned()));
        }
    }
    save_into(dir, s, &Mode::Whole)
}

/// Saves `s` into the autosave directory `dir` in place: the SPL logs are the `linked`
/// files the caller appends to (`s.spl_logs` are written whole as usual), the manifest
/// replaced becomes [`PREV_MANIFEST`], and only files neither manifest names are removed.
/// A save of what is already there writes the manifest and nothing else.
pub fn save_autosave(
    dir: &Path,
    s: &Session,
    linked: &[SavedSplLogFile],
    keep: &[String],
) -> Result<Manifest, SessionError> {
    if dir.exists() && !dir.is_dir() {
        return Err(SessionError::NotASession(dir.to_owned()));
    }
    save_into(dir, s, &Mode::Autosave { linked, keep })
}

fn save_into(dir: &Path, s: &Session, mode: &Mode<'_>) -> Result<Manifest, SessionError> {
    let traces_dir = dir.join(TRACE_DIR);
    fs::create_dir_all(&traces_dir).map_err(io(&traces_dir))?;
    let spl_dir = dir.join(SPL_DIR);
    fs::create_dir_all(&spl_dir).map_err(io(&spl_dir))?;
    let generation = s.saved_at.0;
    let mut logs = Vec::with_capacity(s.spl_logs.len());
    for l in &s.spl_logs {
        let file = format!("{SPL_DIR}/{generation}-{}.csv", l.info.meas.0);
        write_atomic(
            &dir.join(&file),
            spl_log::export_csv(&l.info, &l.rows).as_bytes(),
        )?;
        if let Some(m) = &l.mark {
            crate::log_mark::write(&dir.join(crate::log_mark::rel_of(&file)), m)?;
        }
        let bands = if l.bands.is_empty() {
            None
        } else {
            let file = format!("{SPL_DIR}/{generation}-{}.bands.csv", l.info.meas.0);
            write_atomic(
                &dir.join(&file),
                band_log::export_csv(&l.info, &l.bands).as_bytes(),
            )?;
            Some(file)
        };
        logs.push(SavedSplLogFile {
            meas: l.info.meas,
            file,
            bands,
        });
    }
    if let Mode::Autosave { linked, .. } = mode {
        logs.extend(linked.iter().cloned());
    }
    let mut saved = Vec::with_capacity(s.traces.len());
    for t in &s.traces {
        let csv = export_csv(t);
        let file = format!(
            "{TRACE_DIR}/{}-{:016x}.csv",
            t.meta.id.0,
            content_hash(csv.as_bytes())
        );
        let p = dir.join(&file);
        // A file of that name was renamed into place whole, with this content.
        if !p.is_file() {
            write_atomic(&p, csv.as_bytes())?;
        }
        saved.push(SavedTrace {
            meta: t.meta.clone(),
            grid: t.grid.clone(),
            file,
            mic_curve_points: t.mic_curve.as_ref().map(crate::mic::points),
        });
    }
    let m = Manifest {
        format: FORMAT.into(),
        version: VERSION,
        saved_at: s.saved_at,
        measurements: s.measurements.clone(),
        spl_logs: logs,
        traces: saved,
        walks: s.walks.clone(),
        plans: s.plans.clone(),
        remote_inputs: s.remote_inputs.clone(),
    };
    match mode {
        Mode::Whole => commit(dir, &m, None)?,
        Mode::Autosave { keep, .. } => commit(dir, &m, Some(keep))?,
    }
    Ok(m)
}

/// Writes `m` as the manifest of the autosave in `dir`, every file it names being in
/// place already: the current manifest becomes the previous one and files neither names
/// are removed (but those `keep` names), as [`save_autosave`] does. Writes no trace or log
/// file, so naming a log file that appeared since the last write costs the manifest alone.
pub fn rewrite_autosave(dir: &Path, m: &Manifest, keep: &[String]) -> Result<(), SessionError> {
    if !dir.is_dir() {
        return Err(SessionError::NotASession(dir.to_owned()));
    }
    commit(dir, m, Some(keep))
}

/// Puts the manifest `m` in place and removes the files no kept manifest names; with
/// `autosave` (the files the caller keeps besides) the current manifest becomes the
/// previous one, whose files stay.
fn commit(dir: &Path, m: &Manifest, autosave: Option<&[String]>) -> Result<(), SessionError> {
    let json = serde_json::to_vec_pretty(m).map_err(|e| SessionError::Corrupt {
        path: dir.join(MANIFEST),
        msg: e.to_string(),
    })?;
    let cur = dir.join(MANIFEST);
    let mut keep = files_of(m);
    if let Some(also) = autosave {
        keep.extend(also.iter().cloned());
        let prev = dir.join(PREV_MANIFEST);
        // A rename, not a copy: the previous manifest is not written again. Should the
        // write below not complete, the previous one is what a restore finds.
        if cur.is_file() {
            fs::rename(&cur, &prev).map_err(io(&prev))?;
        }
        if let Ok(pm) = read_manifest_named(dir, PREV_MANIFEST) {
            keep.extend(files_of(&pm));
        }
    }
    write_atomic(&cur, &json)?;
    for sub in [TRACE_DIR, SPL_DIR] {
        let d = dir.join(sub);
        if let Ok(rd) = fs::read_dir(&d) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                let rel = format!("{sub}/{name}");
                // A file set aside in place (one that could not be moved out) is the
                // operator's, as everything set aside is.
                if !keep.contains(&rel) && !ac2_paths::is_set_aside(&name) {
                    let _ = fs::remove_file(e.path());
                }
            }
        }
    }
    if let Ok(d) = fs::File::open(dir) {
        // Persists the manifest rename on Unix; directories cannot be opened on Windows.
        let _ = d.sync_all();
    }
    Ok(())
}

/// The files a manifest names.
fn files_of(m: &Manifest) -> Vec<String> {
    m.traces
        .iter()
        .map(|t| t.file.clone())
        .chain(m.spl_logs.iter().map(|l| l.file.clone()))
        .chain(m.spl_logs.iter().map(|l| crate::log_mark::rel_of(&l.file)))
        .chain(m.spl_logs.iter().filter_map(|l| l.bands.clone()))
        .collect()
}

/// What a manifest says about itself, whatever its version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Peek {
    /// Its format version.
    pub version: u32,
    /// When it was saved, if it says so readably.
    pub saved_at: Option<WallNs>,
}

/// The format version and save time of the session in `dir`, any version; `None` when it
/// holds no readable `ac2-session` manifest. For a refusal to name, and to recognise a
/// session before writing over it.
pub fn peek(dir: &Path) -> Option<Peek> {
    peek_named(dir, MANIFEST)
}

/// [`peek`] at the manifest named `name` in `dir` (the current or the previous one).
pub fn peek_named(dir: &Path, name: &str) -> Option<Peek> {
    #[derive(Deserialize)]
    struct Head {
        format: String,
        version: u32,
        saved_at: Option<WallNs>,
    }
    let b = fs::read(dir.join(name)).ok()?;
    let h: Head = serde_json::from_slice(&b).ok()?;
    (h.format == FORMAT).then_some(Peek {
        version: h.version,
        saved_at: h.saved_at,
    })
}

/// Reads only the manifest of `dir`, checking format and version first.
pub fn read_manifest(dir: &Path) -> Result<Manifest, SessionError> {
    read_manifest_named(dir, MANIFEST)
}

/// Reads the manifest `name` ([`MANIFEST`] or [`PREV_MANIFEST`]) of `dir`, checking format
/// and version first.
pub fn read_manifest_named(dir: &Path, name: &str) -> Result<Manifest, SessionError> {
    let p = dir.join(name);
    if !p.exists() {
        return Err(if dir.exists() {
            SessionError::NotASession(dir.to_owned())
        } else {
            SessionError::NotFound(dir.to_owned())
        });
    }
    let bytes = fs::read(&p).map_err(io(&p))?;
    let corrupt = |msg: String| SessionError::Corrupt {
        path: p.clone(),
        msg,
    };
    // Format and version are read loosely first, so a newer file gets "version N" rather
    // than a field-by-field decode error.
    let v: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|e| corrupt(e.to_string()))?;
    if v.get("format").and_then(|f| f.as_str()) != Some(FORMAT) {
        return Err(SessionError::NotASession(dir.to_owned()));
    }
    let found = v
        .get("version")
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| corrupt("no version".into()))?;
    if found != u64::from(VERSION) {
        return Err(SessionError::Version {
            path: dir.to_owned(),
            found: u32::try_from(found).unwrap_or(u32::MAX),
        });
    }
    serde_json::from_value(v).map_err(|e| corrupt(e.to_string()))
}

/// Loads the session in `dir`.
pub fn load(dir: &Path) -> Result<Session, SessionError> {
    load_named(dir, MANIFEST).map(|(s, _)| s)
}

/// Loads the session the manifest `name` of `dir` describes, with where each SPL log was
/// read from. Any damaged file fails the load.
pub fn load_named(dir: &Path, name: &str) -> Result<(Session, Vec<SplLogOnDisk>), SessionError> {
    load_inner(dir, name, None)
}

/// A file [`load_lenient`] left out, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dropped {
    /// What the file held.
    pub kind: DroppedKind,
    /// The file, relative to the session directory.
    pub file: String,
    /// What was wrong with it.
    pub reason: String,
    /// Damaged, or a log of another format version: that one is set aside under its
    /// version rather than as damaged.
    pub cause: ac2_proto::model::SetAsideCause,
    /// Files of the session that belong with it and were not read because it was not (an
    /// SPL log's band log and high-water mark), relative to the session directory.
    pub unread: Vec<String>,
}

/// What a [`Dropped`] file held.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DroppedKind {
    /// A trace's data.
    Trace,
    /// An SPL meter's log.
    SplLog,
    /// An SPL meter's band log.
    BandLog,
}

/// As [`load_named`], for what the daemon keeps itself (the autosave, the rig logs), where
/// one damaged file must not cost the rest: a trace file that cannot be read is left out,
/// an SPL log that cannot be read leaves its meter with an empty log, a band log the meter
/// without its band history. The manifest itself must read.
pub fn load_lenient(
    dir: &Path,
    name: &str,
) -> Result<(Session, Vec<SplLogOnDisk>, Vec<Dropped>), SessionError> {
    let mut dropped = Vec::new();
    let (s, on_disk) = load_inner(dir, name, Some(&mut dropped))?;
    Ok((s, on_disk, dropped))
}

/// `Err` passes up, or (lenient) is recorded under `file` and gives `None`.
fn keep<T>(
    r: Result<T, SessionError>,
    kind: DroppedKind,
    file: &str,
    dropped: &mut Option<&mut Vec<Dropped>>,
) -> Result<Option<T>, SessionError> {
    match (r, dropped) {
        (Ok(v), _) => Ok(Some(v)),
        (Err(e), Some(d)) => {
            d.push(Dropped {
                kind,
                file: file.to_owned(),
                reason: e.to_string(),
                cause: match e {
                    SessionError::LogVersion { found, reads, .. } => {
                        ac2_proto::model::SetAsideCause::OtherVersion { found, reads }
                    }
                    _ => ac2_proto::model::SetAsideCause::Damaged,
                },
                unread: Vec::new(),
            });
            Ok(None)
        }
        (Err(e), None) => Err(e),
    }
}

/// A log that did not read: of another version, or damaged.
fn log_error(path: &Path, what: &'static str, e: spl_log::SplLogError) -> SessionError {
    match e {
        spl_log::SplLogError::Version { found, reads } => SessionError::LogVersion {
            path: path.to_owned(),
            what,
            found,
            reads,
        },
        e => SessionError::Corrupt {
            path: path.to_owned(),
            msg: e.to_string(),
        },
    }
}

fn load_trace(dir: &Path, name: &str, t: &SavedTrace) -> Result<StoredTrace, SessionError> {
    let p = dir.join(&t.file);
    let bytes = fs::read(&p).map_err(io(&p))?;
    let corrupt = |msg: String| SessionError::Corrupt {
        path: p.clone(),
        msg,
    };
    let imp = import(&bytes, ImportFormat::Ac2Csv, ImportRole::Trace)
        .map_err(|e| corrupt(e.to_string()))?;
    if imp.grid != t.grid || t.grid.id() != t.meta.grid_id {
        return Err(corrupt("data is not on the trace's grid".into()));
    }
    if (t.meta.kind == TraceKind::Dynamics) != imp.dynamics.is_some() {
        return Err(corrupt(
            "a dynamics trace without its step table and envelopes".into(),
        ));
    }
    if (t.meta.kind == TraceKind::Sweep) != imp.sweep.is_some() {
        return Err(corrupt(
            "a sweep trace without its distortion, analysis facts or impulse response".into(),
        ));
    }
    let mic_curve = match (&t.meta.mic_curve, &t.mic_curve_points) {
        (Some(mc), Some(p)) => {
            crate::check::mic_f_norm(mc.f_norm.0).map_err(|e| SessionError::Corrupt {
                path: dir.join(name),
                msg: format!("trace {}: {e}", t.meta.id),
            })?;
            Some(
                crate::mic::correction(p, mc.f_norm.0).map_err(|e| SessionError::Corrupt {
                    path: dir.join(name),
                    msg: format!("trace {}: mic curve: {e}", t.meta.id),
                })?,
            )
        }
        (None, None) => None,
        _ => {
            return Err(SessionError::Corrupt {
                path: dir.join(name),
                msg: format!("trace {}: mic curve and its points disagree", t.meta.id),
            });
        }
    };
    let trace = StoredTrace {
        meta: t.meta.clone(),
        grid: t.grid.clone(),
        columns: imp.columns,
        sweep: imp.sweep,
        dynamics: imp.dynamics,
        ir: imp.ir,
        mic_curve,
    };
    crate::check::trace(&trace).map_err(|e| corrupt(format!("trace {}: {e}", t.meta.id)))?;
    Ok(trace)
}

fn load_inner(
    dir: &Path,
    name: &str,
    mut dropped: Option<&mut Vec<Dropped>>,
) -> Result<(Session, Vec<SplLogOnDisk>), SessionError> {
    let m = read_manifest_named(dir, name)?;
    let mut traces = Vec::with_capacity(m.traces.len());
    for t in &m.traces {
        let f = &t.file;
        if f.contains("..") || Path::new(f).is_absolute() {
            return Err(SessionError::Corrupt {
                path: dir.join(name),
                msg: format!("trace file {f:?} is outside the session"),
            });
        }
        if let Some(trace) = keep(
            load_trace(dir, name, t),
            DroppedKind::Trace,
            f,
            &mut dropped,
        )? {
            traces.push(trace);
        }
    }
    let mut spl_logs = Vec::with_capacity(m.spl_logs.len());
    let mut on_disk = Vec::with_capacity(m.spl_logs.len());
    for l in &m.spl_logs {
        let f = &l.file;
        if f.contains("..") || Path::new(f).is_absolute() {
            return Err(SessionError::Corrupt {
                path: dir.join(name),
                msg: format!("SPL log file {f:?} is outside the session"),
            });
        }
        if m.spl_logs.iter().filter(|o| o.meas == l.meas).count() > 1 {
            return Err(SessionError::Corrupt {
                path: dir.join(name),
                msg: format!("measurement {} has two SPL logs", l.meas),
            });
        }
        let Some(sm) = m.measurements.iter().find(|sm| sm.id == l.meas) else {
            return Err(SessionError::Corrupt {
                path: dir.join(name),
                msg: format!(
                    "SPL log of measurement {} which is not in the session",
                    l.meas
                ),
            });
        };
        let ac2_proto::model::MeasKind::Spl { config } = &sm.config.kind else {
            return Err(SessionError::Corrupt {
                path: dir.join(name),
                msg: format!(
                    "SPL log of measurement {}, which is not an SPL meter",
                    l.meas
                ),
            });
        };
        if let Some(bf) = &l.bands
            && (bf.contains("..") || Path::new(bf).is_absolute())
        {
            return Err(SessionError::Corrupt {
                path: dir.join(name),
                msg: format!("band log file {bf:?} is outside the session"),
            });
        }
        let p = dir.join(f);
        let read = fs::read(&p)
            .map_err(io(&p))
            .and_then(|bytes| spl_log::import_csv(&bytes).map_err(|e| log_error(&p, "SPL log", e)));
        // A meter whose log is lost keeps running with an empty one, which the daemon
        // writes to a new file.
        let Some(read) = keep(read, DroppedKind::SplLog, f, &mut dropped)? else {
            if let Some(d) = dropped.as_deref_mut().and_then(|d| d.last_mut()) {
                d.unread = l
                    .bands
                    .iter()
                    .cloned()
                    .chain([crate::log_mark::rel_of(f)])
                    .filter(|r| dir.join(r).is_file())
                    .collect();
            }
            continue;
        };
        let (bands, bands_on_disk) = match &l.bands {
            None => (Vec::new(), None),
            Some(bf) => {
                let bp = dir.join(bf);
                let read = fs::read(&bp).map_err(io(&bp)).and_then(|bytes| {
                    band_log::import_csv(&bytes).map_err(|e| log_error(&bp, "band log", e))
                });
                match keep(read, DroppedKind::BandLog, bf, &mut dropped)? {
                    Some(read) => {
                        let on = BandLogOnDisk {
                            file: bf.clone(),
                            rows: read.rows.len() as u64,
                            complete_len: read.complete_len as u64,
                        };
                        (read.rows, Some(on))
                    }
                    None => (Vec::new(), None),
                }
            }
        };
        let (mark, mark_fault) = match crate::log_mark::read(&crate::log_mark::path_of(&p)) {
            crate::log_mark::MarkRead::Read(m) => (Some(m), None),
            crate::log_mark::MarkRead::Missing => (None, Some("no high-water mark".to_owned())),
            crate::log_mark::MarkRead::Unreadable(e) => {
                (None, Some(format!("high-water mark unreadable: {e}")))
            }
        };
        on_disk.push(SplLogOnDisk {
            meas: l.meas,
            file: f.clone(),
            rows: read.rows.len() as u64,
            complete_len: read.complete_len as u64,
            bands: bands_on_disk,
            mark_fault,
        });
        spl_logs.push(SavedSplLog {
            info: SplLogInfo {
                meas: l.meas,
                name: sm.config.name.clone(),
                input: config.input,
                mic: None,
                zone: read.info.zone,
                started: read.info.started,
            },
            rows: read.rows,
            bands,
            mark,
        });
    }
    Ok((
        Session {
            saved_at: m.saved_at,
            measurements: m.measurements,
            spl_logs,
            traces,
            walks: m.walks,
            plans: m.plans,
            remote_inputs: m.remote_inputs,
        },
        on_disk,
    ))
}

/// Sessions directly under `root`, by name; directories without a readable manifest of
/// this version are skipped. A missing `root` lists nothing.
pub fn list(root: &Path) -> Result<Vec<(String, PathBuf, Manifest)>, SessionError> {
    let rd = match fs::read_dir(root) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(io(root)(e)),
    };
    let mut out = Vec::new();
    for e in rd.flatten() {
        let p = e.path();
        if !p.is_dir() {
            continue;
        }
        if let Ok(m) = read_manifest(&p) {
            out.push((e.file_name().to_string_lossy().into_owned(), p, m));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}
