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
//! The manifest carries `format: "ac2-session"` and `version`. A manifest from [`FLOOR`] up to
//! the version before this build's is upgraded as it is read ([`upgrade`]); one of any other
//! version is refused with that version named.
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
    ColourFamily, MeasConfig, PaneLayout, PlanSpec, RemoteInput, SplLogRow, TraceKind, TraceMeta,
    TraceMicCurve, WalkState,
};
use ac2_proto::units::{Db, MeasId, Seconds, WallNs};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::band_log::{self, BandLogRow};
use crate::columns::StoredTrace;
use crate::log_files;
use crate::text::{export_csv, read_stored};
use ac2_proto::spl_log::{self, SplLogInfo};

mod trace_names;
pub mod upgrade;

pub use trace_names::TraceNames;

/// `format` of every manifest.
pub const FORMAT: &str = "ac2-session";
/// The manifest version this build writes.
pub const VERSION: u32 = 65;
/// The oldest manifest version this build reads, upgrading it ([`upgrade::STEPS`]): the
/// version the hosts last ran. Not `VERSION - 1`: deploys skip versions, so a host meets
/// the version it last ran, however many bumps ago. Raised to the deployed version at each
/// all-host deploy, the steps below it deleted with it. [`upgrade::Steps::new`] fails the
/// build when a version from here up has no step; raising `VERSION` and `FLOOR` together,
/// with no step, is caught by nothing: the hosts' autosaves would then be set aside.
pub const FLOOR: u32 = 54;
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
    /// The points of each crosstalk input's mic curve (`mic_curve` of the crosstalk in the
    /// data file), in the sweep's order; empty when none has one.
    pub crosstalk_mic_points: Vec<Option<Vec<[f64; 2]>>>,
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
    #[error("{path}: session format version {found}; this build reads {}", reads())]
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
    /// Of a version read by upgrading, but what had to be done with its bytes first (the
    /// daemon keeps them beside it) failed: not read.
    #[error(
        "{path}: session format version {found} is read upgraded only with its original kept \
         beside it, and it cannot be: {msg}"
    )]
    Unkept {
        /// The manifest.
        path: PathBuf,
        /// Its version.
        found: u32,
        /// Why.
        msg: String,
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
pub(crate) fn sync_dir(dir: &Path) -> std::io::Result<()> {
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
        /// How the previous manifest is read, for the files it names.
        reads: &'a upgrade::Steps,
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
    save_into(dir, s, &Mode::Whole, &mut TraceNames::default())
}

/// Saves `s` into the autosave directory `dir` in place: the SPL logs are the `linked`
/// files the caller appends to (`s.spl_logs` are written whole as usual), the manifest
/// replaced becomes [`PREV_MANIFEST`], and only files neither manifest names are removed;
/// the previous manifest is read with `reads`, and when it does not read nothing is removed.
/// A save of what is already there writes the manifest and nothing else. `names` is what the
/// caller's earlier saves into `dir` named (empty at first): only changed traces and those
/// whose file is gone are turned into text.
pub fn save_autosave(
    dir: &Path,
    s: &Session,
    linked: &[SavedSplLogFile],
    keep: &[String],
    reads: &upgrade::Steps,
    names: &mut TraceNames,
) -> Result<Manifest, SessionError> {
    if dir.exists() && !dir.is_dir() {
        return Err(SessionError::NotASession(dir.to_owned()));
    }
    save_into(
        dir,
        s,
        &Mode::Autosave {
            linked,
            keep,
            reads,
        },
        names,
    )
}

fn save_into(
    dir: &Path,
    s: &Session,
    mode: &Mode<'_>,
    names: &mut TraceNames,
) -> Result<Manifest, SessionError> {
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
        // A file of that name was renamed into place whole, with this content.
        let there = |file: &str| dir.join(file).is_file();
        let file = match names.of(t).filter(|f| there(f)) {
            Some(f) => f.to_owned(),
            None => {
                let csv = export_csv(t);
                let file = format!(
                    "{TRACE_DIR}/{}-{:016x}.csv",
                    t.meta.id.0,
                    content_hash(csv.as_bytes())
                );
                if !there(&file) {
                    write_atomic(&dir.join(&file), csv.as_bytes())?;
                }
                names.put(t, &file);
                file
            }
        };
        saved.push(SavedTrace {
            meta: t.meta.clone(),
            grid: t.grid.clone(),
            file,
            mic_curve_points: t.mic_curve.as_ref().map(crate::mic::points),
            crosstalk_mic_points: t
                .crosstalk_mics
                .iter()
                .map(|k| k.as_ref().map(crate::mic::points))
                .collect(),
        });
    }
    names.keep_only(&s.traces);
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
        Mode::Autosave { keep, reads, .. } => commit(dir, &m, Some((keep, reads)))?,
    }
    Ok(m)
}

/// Writes `m` as the manifest of the autosave in `dir`, every file it names being in
/// place already: the current manifest becomes the previous one and files neither names
/// are removed (but those `keep` names), as [`save_autosave`] does. Writes no trace or log
/// file, so naming a log file that appeared since the last write costs the manifest alone.
pub fn rewrite_autosave(
    dir: &Path,
    m: &Manifest,
    keep: &[String],
    reads: &upgrade::Steps,
) -> Result<(), SessionError> {
    if !dir.is_dir() {
        return Err(SessionError::NotASession(dir.to_owned()));
    }
    commit(dir, m, Some((keep, reads)))
}

/// Puts the manifest `m` in place and removes the files no kept manifest names; with
/// `autosave` (the files the caller keeps besides) the current manifest becomes the
/// previous one, whose files stay.
fn commit(
    dir: &Path,
    m: &Manifest,
    autosave: Option<(&[String], &upgrade::Steps)>,
) -> Result<(), SessionError> {
    let json = serde_json::to_vec_pretty(m).map_err(|e| SessionError::Corrupt {
        path: dir.join(MANIFEST),
        msg: e.to_string(),
    })?;
    let mut keep = files_of(m);
    let steps = autosave.map_or(&upgrade::THIS_VERSION, |(_, s)| s);
    // A previous manifest that does not read leaves its files in doubt: none is removed.
    let prev_files = |dir: &Path| {
        if !dir.join(PREV_MANIFEST).exists() {
            return Some(Vec::new());
        }
        read_manifest_with(dir, PREV_MANIFEST, upgrade::Reader::new(steps))
            .ok()
            .map(|pm| files_of(&pm))
    };
    let replaced = match autosave {
        Some((also, _)) => {
            keep.extend(also.iter().cloned());
            log_files::Replaced::Kept {
                name: PREV_MANIFEST,
                files_of: &prev_files,
            }
        }
        None => log_files::Replaced::Gone,
    };
    log_files::put_in_place(dir, MANIFEST, &json, keep, &replaced, &[TRACE_DIR, SPL_DIR])
}

/// The files a manifest names.
fn files_of(m: &Manifest) -> Vec<String> {
    m.traces
        .iter()
        .map(|t| t.file.clone())
        .chain(log_files::files_of(&m.spl_logs))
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
    peek_bytes(&fs::read(dir.join(name)).ok()?)
}

/// [`peek`] at a manifest's bytes, as read.
pub fn peek_bytes(b: &[u8]) -> Option<Peek> {
    #[derive(Deserialize)]
    struct Head {
        format: String,
        version: u32,
        saved_at: Option<WallNs>,
    }
    let h: Head = serde_json::from_slice(b).ok()?;
    (h.format == FORMAT).then_some(Peek {
        version: h.version,
        saved_at: h.saved_at,
    })
}

/// Reads only the manifest of `dir`, of this build's version only (a file this build
/// wrote); [`read_manifest_with`] reads earlier ones.
pub fn read_manifest(dir: &Path) -> Result<Manifest, SessionError> {
    read_manifest_named(dir, MANIFEST)
}

/// [`read_manifest`] of the manifest `name` ([`MANIFEST`] or [`PREV_MANIFEST`]).
pub fn read_manifest_named(dir: &Path, name: &str) -> Result<Manifest, SessionError> {
    read_manifest_with(dir, name, upgrade::Reader::this_version())
}

/// Reads the manifest `name` ([`MANIFEST`] or [`PREV_MANIFEST`]) of `dir`, checking format
/// and version first. One of an earlier version that `r`'s steps upgrade is upgraded, its
/// bytes as read given to `r.before_upgrade` first; the file is read once.
pub fn read_manifest_with(
    dir: &Path,
    name: &str,
    r: upgrade::Reader<'_>,
) -> Result<Manifest, SessionError> {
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
    let version = |found: u32| SessionError::Version {
        path: dir.to_owned(),
        found,
    };
    let found = u32::try_from(found).map_err(|_| version(u32::MAX))?;
    if found == VERSION {
        return serde_json::from_value(v).map_err(|e| corrupt(e.to_string()));
    }
    if !r.steps.upgrades(found) {
        return Err(version(found));
    }
    if let Some(before) = r.before_upgrade {
        before(&p, found, &bytes).map_err(|e| SessionError::Unkept {
            path: p.clone(),
            found,
            msg: e.to_string(),
        })?;
    }
    r.steps.upgrade(found, v).map_err(|e| match e {
        upgrade::UpgradeError::Older { .. } | upgrade::UpgradeError::Newer { .. } => version(found),
        e @ (upgrade::UpgradeError::Step { .. } | upgrade::UpgradeError::Unreadable(_)) => {
            corrupt(format!("upgraded from version {found}: {e}"))
        }
    })
}

/// The versions this build reads, as an error names them.
fn reads() -> String {
    if FLOOR == VERSION {
        format!("version {VERSION} only")
    } else {
        format!("versions {FLOOR} to {VERSION} only")
    }
}

/// Loads the session in `dir`, of this build's version only ([`load_with`] reads earlier
/// ones).
pub fn load(dir: &Path) -> Result<Session, SessionError> {
    load_named(dir, MANIFEST).map(|(s, _)| s)
}

/// Loads the session the manifest `name` of `dir` describes, of this build's version only,
/// with where each SPL log was read from. Any damaged file fails the load.
pub fn load_named(dir: &Path, name: &str) -> Result<(Session, Vec<SplLogOnDisk>), SessionError> {
    load_inner(dir, name, upgrade::Reader::this_version(), None).map(|(_, s, l)| (s, l))
}

/// [`load`] read by `r`, with the manifest it was loaded by (upgraded).
pub fn load_with(dir: &Path, r: upgrade::Reader<'_>) -> Result<(Manifest, Session), SessionError> {
    load_inner(dir, MANIFEST, r, None).map(|(m, s, _)| (m, s))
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
    load_lenient_with(dir, name, upgrade::Reader::this_version())
}

/// [`load_lenient`] read by `r`.
pub fn load_lenient_with(
    dir: &Path,
    name: &str,
    r: upgrade::Reader<'_>,
) -> Result<(Session, Vec<SplLogOnDisk>, Vec<Dropped>), SessionError> {
    let mut dropped = Vec::new();
    let (_, s, on_disk) = load_inner(dir, name, r, Some(&mut dropped))?;
    Ok((s, on_disk, dropped))
}

fn load_trace(dir: &Path, name: &str, t: &SavedTrace) -> Result<StoredTrace, SessionError> {
    let p = dir.join(&t.file);
    let bytes = fs::read(&p).map_err(io(&p))?;
    let corrupt = |msg: String| SessionError::Corrupt {
        path: p.clone(),
        msg,
    };
    let imp = read_stored(&bytes).map_err(|e| corrupt(e.to_string()))?;
    if imp.grid != t.grid || t.grid.id() != t.meta.grid_id {
        return Err(corrupt("data is not on the trace's grid".into()));
    }
    if (t.meta.kind == TraceKind::Dynamics) != imp.dynamics.is_some() {
        return Err(corrupt(
            "a dynamics trace without its step table and envelopes".into(),
        ));
    }
    if (t.meta.kind == TraceKind::LevelSteps) != imp.level_steps.is_some() {
        return Err(corrupt("a level-steps trace without its table".into()));
    }
    if (t.meta.kind == TraceKind::Sweep) != imp.sweep.is_some() {
        return Err(corrupt(
            "a sweep trace without its distortion, analysis facts or impulse response".into(),
        ));
    }
    let damaged = |msg: String| SessionError::Corrupt {
        path: dir.join(name),
        msg: format!("trace {}: {msg}", t.meta.id),
    };
    let with_points =
        |mc: Option<&TraceMicCurve>, points: Option<&Vec<[f64; 2]>>| match (mc, points) {
            (Some(mc), Some(p)) => crate::check::mic_f_norm(mc.f_norm.0)
                .and_then(|()| {
                    crate::mic::correction(p, mc.f_norm.0).map_err(|e| format!("mic curve: {e}"))
                })
                .map(Some),
            (None, None) => Ok(None),
            _ => Err("mic curve and its points disagree".to_owned()),
        };
    let mic_curve =
        with_points(t.meta.mic_curve.as_deref(), t.mic_curve_points.as_ref()).map_err(damaged)?;
    let undriven = imp.sweep.as_ref().map_or(&[][..], |s| &s.crosstalk);
    let points = &t.crosstalk_mic_points;
    if !points.is_empty() && points.len() != undriven.len() {
        return Err(damaged(format!(
            "mic curve points of {} crosstalk inputs, the trace has {}",
            points.len(),
            undriven.len()
        )));
    }
    let mut crosstalk_mics = undriven
        .iter()
        .enumerate()
        .map(|(i, x)| {
            with_points(
                x.mic_curve.as_deref(),
                points.get(i).and_then(Option::as_ref),
            )
            .map_err(|e| damaged(format!("crosstalk {}: {e}", x.name)))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if points.is_empty() {
        crosstalk_mics.clear();
    }
    let trace = StoredTrace {
        meta: t.meta.clone(),
        grid: t.grid.clone(),
        columns: imp.columns.into(),
        sweep: imp.sweep.map(Into::into),
        dynamics: imp.dynamics.map(Into::into),
        level_steps: imp.level_steps,
        ir: imp.ir.map(Into::into),
        mic_curve,
        crosstalk_mics,
    };
    crate::check::trace(&trace).map_err(|e| corrupt(format!("trace {}: {e}", t.meta.id)))?;
    Ok(trace)
}

fn load_inner(
    dir: &Path,
    name: &str,
    r: upgrade::Reader<'_>,
    mut dropped: Option<&mut Vec<Dropped>>,
) -> Result<(Manifest, Session, Vec<SplLogOnDisk>), SessionError> {
    let m = read_manifest_with(dir, name, r)?;
    let mut traces = Vec::with_capacity(m.traces.len());
    for t in &m.traces {
        let f = &t.file;
        if f.contains("..") || Path::new(f).is_absolute() {
            return Err(SessionError::Corrupt {
                path: dir.join(name),
                msg: format!("trace file {f:?} is outside the session"),
            });
        }
        if let Some(trace) = log_files::keep(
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
    log_files::check_named(&dir.join(name), "session", &m.spl_logs)?;
    for l in &m.spl_logs {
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
        let Some((mut log, at)) = log_files::read_log(dir, l, &mut dropped)? else {
            continue;
        };
        log.info.name = sm.config.name.clone();
        log.info.input = config.input;
        on_disk.push(at);
        spl_logs.push(log);
    }
    let s = Session {
        saved_at: m.saved_at,
        measurements: m.measurements.clone(),
        spl_logs,
        traces,
        walks: m.walks.clone(),
        plans: m.plans.clone(),
        remote_inputs: m.remote_inputs.clone(),
    };
    Ok((m, s, on_disk))
}

/// Sessions directly under `root`, by name, each manifest read with `steps` (one of an
/// earlier version upgraded in memory only: a listing writes and keeps nothing); directories
/// without a manifest that reads are skipped. A missing `root` lists nothing.
pub fn list(
    root: &Path,
    steps: &upgrade::Steps,
) -> Result<Vec<(String, PathBuf, Manifest)>, SessionError> {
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
        if let Ok(m) = read_manifest_with(&p, MANIFEST, upgrade::Reader::new(steps)) {
            out.push((e.file_name().to_string_lossy().into_owned(), p, m));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}
