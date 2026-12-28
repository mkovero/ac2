//! Calibration store (`docs/design/q7-calibration.md`, `programme-meter.md` §1): sensitivity
//! calibrations keyed by device + input channel + mic name, line calibrations keyed by
//! device + input channel, the mic library (named curves per mic, with their points), the
//! input setup with its pairs; the JSON file behind them; and the matching that decides what
//! a job on an input uses.
//!
//! The file is read once at start. One that cannot be read is never written: the store
//! comes up empty and read-only and every calibration command is refused with the reason,
//! so an operator's calibrations are never replaced by an empty set. A store of any other
//! format version, older or newer, is set aside (renamed, never deleted) and the daemon
//! starts with an empty store.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ac2_core::mic_curve::{Correction, MicCurve, MicCurveFileError};
use ac2_proto::cal::{self, InputUse};
use ac2_proto::model::StateFile;
use ac2_proto::model::{
    CalEntry, CalStatus, DeviceId, InputSetup, LineCalEntry, LogCurve, Mic, MicCurveId,
    MicCurveRef, Pair, State,
};
use ac2_proto::{ErrorCode, ErrorDetail, MicCurveFileReason, ProtoError};
use serde::{Deserialize, Serialize};

use crate::util::{internal, invalid, perr_detail};

const FORMAT: &str = "ac2-calibrations";
const VERSION: u32 = 5;
/// Normalisation frequency when no sensitivity calibration applies.
pub(crate) const DEFAULT_F_NORM: f64 = 1000.0;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileCurve {
    reference: MicCurveRef,
    /// (Hz, dB) pairs, ascending.
    points: Vec<[f64; 2]>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileMic {
    name: String,
    curves: Vec<FileCurve>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoreFile {
    format: String,
    version: u32,
    sensitivities: Vec<CalEntry>,
    lines: Vec<LineCalEntry>,
    mics: Vec<FileMic>,
    inputs: Vec<InputSetup>,
    pairs: Vec<Pair>,
}

/// Just enough of any store file to tell its version.
#[derive(Debug, Deserialize)]
struct Header {
    format: String,
    version: u32,
}

/// What the store holds, as mirrored.
#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct Contents {
    pub(crate) calibrations: Vec<CalEntry>,
    pub(crate) line_calibrations: Vec<LineCalEntry>,
    pub(crate) mics: Vec<Mic>,
    pub(crate) inputs: Vec<InputSetup>,
    pub(crate) pairs: Vec<Pair>,
}

/// The curves' points, by mic and label.
pub(crate) type Curves = HashMap<MicCurveId, Arc<MicCurve>>;

/// What a job on one input uses.
#[derive(Debug, Clone)]
pub(crate) struct InputCal {
    pub(crate) status: CalStatus,
    /// dB SPL of 0 dBFS.
    pub(crate) sensitivity: Option<f64>,
    /// Mic curve normalised at the calibrator frequency, when one is chosen and stored.
    pub(crate) correction: Option<Arc<Correction>>,
    /// The entry whose sensitivity calibration is applied.
    pub(crate) spl_entry: Option<CalEntry>,
    /// The applied mic curve.
    pub(crate) curve: Option<MicCurveRef>,
    /// The input's calibration, or that it has none, is known: another rig's is not until
    /// that rig says what is on the input.
    pub(crate) known: bool,
}

impl InputCal {
    pub(crate) fn none() -> Self {
        Self {
            status: CalStatus::Uncalibrated,
            sensitivity: None,
            correction: None,
            spl_entry: None,
            curve: None,
            known: true,
        }
    }

    /// The mic curve in force, as an SPL log records it.
    pub(crate) fn log_curve(&self) -> LogCurve {
        self.correction
            .as_ref()
            .map_or(LogCurve::None, |c| LogCurve::Applied {
                label: self
                    .curve
                    .as_ref()
                    .map_or_else(String::new, |r| r.label.clone()),
                fingerprint: format!("{:016x}", c.fingerprint()),
            })
    }

    /// The same as one number ([`Correction::fingerprint`]); 0 without a curve.
    pub(crate) fn curve_key(&self) -> u64 {
        self.correction.as_ref().map_or(0, |c| c.fingerprint())
    }

    /// A remote input's whose rig is not heard.
    pub(crate) fn unknown() -> Self {
        Self {
            known: false,
            ..Self::none()
        }
    }
}

/// The daemon's calibration store.
#[derive(Debug)]
pub(crate) struct CalStore {
    path: Option<PathBuf>,
    /// Why nothing may be written; the store is then read-only.
    read_only: Option<ReadOnly>,
    curves: Curves,
    /// The file was damaged at start and kept as a copy.
    damage: Option<crate::damage::Damage>,
    /// The file on disk is damaged (kept as a copy, its replacement not yet written): it is
    /// never kept as the previous copy, which holds what was recovered, until a write
    /// replaces it.
    damaged_in_place: bool,
}

/// Why the calibration store may not be written.
#[derive(Debug)]
enum ReadOnly {
    /// The file could not be read: a write would replace what was not read, and nothing
    /// from it is in force.
    Unreadable(String),
    /// The file was damaged and what was recovered is in force, but the damaged file could
    /// not be kept beside it: a write would replace the only copy of it.
    NotStored(String),
}

/// Validates a mic name: 1 … 64 characters, no control characters, no surrounding space.
pub(crate) fn check_mic_name(m: &str) -> Result<(), ProtoError> {
    cal::check_mic_name(m).map_err(invalid)
}

/// Validates a curve label.
pub(crate) fn check_label(l: &str) -> Result<(), ProtoError> {
    cal::check_label(l).map_err(invalid)
}

/// The protocol error for a refused mic-curve file.
pub(crate) fn curve_error(e: MicCurveFileError) -> ProtoError {
    let reason = match e {
        MicCurveFileError::TooFewPoints { .. } => MicCurveFileReason::TooFewPoints,
        MicCurveFileError::TooManyPoints { .. } => MicCurveFileReason::TooManyPoints,
        MicCurveFileError::BadNumber { .. } => MicCurveFileReason::BadNumber,
        MicCurveFileError::MissingGain { .. } => MicCurveFileReason::MissingGain,
        MicCurveFileError::NonPositiveFrequency { .. } => MicCurveFileReason::NonPositiveFrequency,
        MicCurveFileError::NonFinite { .. } => MicCurveFileReason::NonFinite,
        MicCurveFileError::GainOutOfRange { .. } => MicCurveFileReason::GainOutOfRange,
        MicCurveFileError::NotAscending { .. } => MicCurveFileReason::NotAscending,
    };
    perr_detail(
        ErrorCode::Invalid,
        format!("mic curve file refused: {e}"),
        ErrorDetail::MicCurveFile {
            line: e.line().map(|l| u32::try_from(l).unwrap_or(u32::MAX)),
            reason,
        },
    )
}

/// FNV-1a 64 of `b`, 16 lowercase hex digits.
pub(crate) fn content_hash(b: &[u8]) -> String {
    let h = b.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &x| {
        (h ^ u64::from(x)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    format!("{h:016x}")
}

/// Renames `p` to `<p>.<tag>` (the time appended if that exists). Returns where it went.
fn set_aside(p: &Path, tag: &str) -> Option<PathBuf> {
    let name = p.file_name()?.to_string_lossy().into_owned();
    let mut to = p.with_file_name(format!("{name}.{tag}"));
    if to.exists() {
        to = p.with_file_name(format!(
            "{name}.{tag}-{}",
            crate::util::wall_ns() / 1_000_000_000
        ));
    }
    std::fs::rename(p, &to).ok().map(|()| to)
}

impl CalStore {
    /// A store without a file (tests, in-process daemons without a config directory).
    pub(crate) fn memory() -> Self {
        Self {
            path: None,
            read_only: None,
            curves: HashMap::new(),
            damage: None,
            damaged_in_place: false,
        }
    }

    /// What was found damaged at start, once.
    pub(crate) fn take_damage(&mut self) -> Option<crate::damage::Damage> {
        self.damage.take()
    }

    /// Reads `path`. Missing → empty. Another format version → set aside, empty. Damaged
    /// (torn, garbage) → the previous copy read, else empty, and the file kept as damaged
    /// and replaced by that ([`Self::replace_damaged`]); when it cannot be kept, what was
    /// recovered is in force and the store read-only. A file that cannot be read at all, or
    /// set aside → empty and read-only.
    pub(crate) fn open(path: &Path) -> (Self, Contents) {
        let mut store = Self {
            path: Some(path.to_owned()),
            read_only: None,
            curves: HashMap::new(),
            damage: None,
            damaged_in_place: false,
        };
        let text = match std::fs::read(path) {
            Ok(t) => t,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return (store, Contents::default());
            }
            Err(e) => {
                store.refuse(format!("cannot read it: {e}"));
                return (store, Contents::default());
            }
        };
        let header = serde_json::from_slice::<Header>(&text).ok();
        if let Some(h) = &header
            && h.format == FORMAT
            && h.version != VERSION
        {
            match set_aside(path, &format!("v{}", h.version)) {
                Some(to) => {
                    tracing::warn!(
                        "calibration store {} is format version {} (this ac2d reads {VERSION}); \
                         set aside as {} and starting with an empty store — calibrate again \
                         (`ac2 cal spl` or `ac2 cal electrical`) and import the mic curves again \
                         (`ac2 cal curve import FILE --mic NAME`); the old file shows the mic names \
                         and file names",
                        path.display(),
                        h.version,
                        to.display()
                    );
                    store.damage = Some(crate::damage::Damage::other_version(
                        StateFile::Calibrations,
                        path.to_owned(),
                        Some(to),
                        (h.version, VERSION),
                        "started with an empty store: every calibration and mic curve must be \
                         made or imported again"
                            .into(),
                    ));
                    return (store, Contents::default());
                }
                None => {
                    store.refuse(format!(
                        "format version {} (this ac2d reads {VERSION}) and it cannot be renamed \
                         out of the way",
                        h.version
                    ));
                    store.damage = Some(crate::damage::Damage::other_version(
                        StateFile::Calibrations,
                        path.to_owned(),
                        None,
                        (h.version, VERSION),
                        "never written over; the store is empty and \
                         read-only until the file is moved away and ac2d restarted"
                            .into(),
                    ));
                    return (store, Contents::default());
                }
            }
        }
        match parse(&text) {
            Ok((contents, curves)) => {
                store.curves = curves;
                tracing::info!(
                    "calibration store {}: {} sensitivity calibrations, {} line calibrations, \
                     {} mics",
                    path.display(),
                    contents.calibrations.len(),
                    contents.line_calibrations.len(),
                    contents.mics.len()
                );
                (store, contents)
            }
            Err(reason) => {
                let prev = crate::damage::prev_path(path);
                let (got, what) = match std::fs::read(&prev)
                    .map_err(|e| e.to_string())
                    .and_then(|b| parse(&b))
                {
                    Ok(v) => (
                        Some(v),
                        format!("read the previous copy {}", prev.display()),
                    ),
                    Err(_) => (None, "started without it".to_owned()),
                };
                let (contents, curves) = got.unwrap_or_default();
                store.replace_damaged(path, &text, &contents, curves, format!("{reason}; {what}"));
                (store, contents)
            }
        }
    }

    /// Keeps `text`, the damaged file at `path`, as `<path>.damaged-<time>`, then replaces
    /// the file with what was recovered (`reason`: what was wrong, and from where the rest
    /// came), and reports it. Renaming it away first would leave no file at all until the
    /// next save: a power cut then starts with an empty store although the previous copy
    /// is on disk. A copy that cannot be made leaves the file as it is and the store
    /// read-only, what was recovered in force but not stored.
    fn replace_damaged(
        &mut self,
        path: &Path,
        text: &[u8],
        contents: &Contents,
        curves: Curves,
        mut reason: String,
    ) {
        let now_s = crate::util::wall_ns() / 1_000_000_000;
        let kept = match crate::damage::keep_copy(path, "damaged", text, now_s, true) {
            Ok(to) => {
                self.damaged_in_place = true;
                if let Err(e) = self.persist(contents, curves.clone()) {
                    self.curves = curves;
                    reason += &format!(
                        "; it may not have been replaced ({}): if not, the damaged file stays \
                         where it is and is read the same way at the next start",
                        e.msg
                    );
                }
                Some(to)
            }
            Err(e) => {
                self.curves = curves;
                reason = format!(
                    "{reason}, and it may not have been kept aside ({e}); what was read is in \
                     force but not stored, the file left as it is"
                );
                self.read_only = Some(ReadOnly::NotStored(reason.clone()));
                None
            }
        };
        let d = crate::damage::Damage {
            kind: StateFile::Calibrations,
            cause: crate::damage::Cause::Damaged,
            unread: Vec::new(),
            start_max_level: None,
            path: path.to_owned(),
            set_aside_as: kept,
            reason,
        };
        d.log();
        self.damage = Some(d);
    }

    fn refuse(&mut self, reason: String) {
        if let Some(p) = &self.path {
            tracing::error!(
                "calibration store {} is unreadable ({reason}); it will not be written — \
                 fix or move it away and restart ac2d",
                p.display()
            );
        }
        self.read_only = Some(ReadOnly::Unreadable(reason));
    }

    /// Ok unless the store is read-only: the file could not be read at start, or what was
    /// recovered from a damaged one cannot be stored.
    pub(crate) fn check(&self) -> Result<(), ProtoError> {
        let (Some(ro), Some(path)) = (&self.read_only, &self.path) else {
            return Ok(());
        };
        let (msg, reason) = match ro {
            ReadOnly::Unreadable(reason) => (
                format!(
                    "calibration store {} is unreadable ({reason}); it is never overwritten — \
                     fix or move it away and restart ac2d",
                    path.display()
                ),
                reason,
            ),
            ReadOnly::NotStored(reason) => (
                format!(
                    "calibration store {} was damaged; what was recovered is in force but \
                     cannot be stored ({reason}); leave the file where it is, free space or \
                     make its directory writable, then restart ac2d",
                    path.display()
                ),
                reason,
            ),
        };
        Err(perr_detail(
            ErrorCode::Refused,
            msg,
            ErrorDetail::CalStore {
                path: path.display().to_string(),
                reason: reason.clone(),
            },
        ))
    }

    /// Ok unless the file could not be read at start: the store is then empty in place of
    /// the file's calibrations, and an empty list would read as none kept. Recovered
    /// calibrations that cannot be stored are in force and read as usual.
    pub(crate) fn check_readable(&self) -> Result<(), ProtoError> {
        match self.read_only {
            Some(ReadOnly::Unreadable(_)) => self.check(),
            _ => Ok(()),
        }
    }

    /// The points of a curve.
    pub(crate) fn curve(&self, mic: &str, label: &str) -> Option<&Arc<MicCurve>> {
        self.curves.get(&MicCurveId {
            mic: mic.to_owned(),
            label: label.to_owned(),
        })
    }

    /// Writes `c` with `curves` (the full new curve set) atomically, then adopts `curves`.
    /// Nothing changes when the write fails.
    pub(crate) fn persist(&mut self, c: &Contents, curves: Curves) -> Result<(), ProtoError> {
        self.check()?;
        if let Some(path) = &self.path {
            let file = StoreFile {
                format: FORMAT.into(),
                version: VERSION,
                sensitivities: c.calibrations.clone(),
                lines: c.line_calibrations.clone(),
                mics: c
                    .mics
                    .iter()
                    .map(|m| FileMic {
                        name: m.name.clone(),
                        curves: m
                            .curves
                            .iter()
                            .filter_map(|r| {
                                let id = MicCurveId {
                                    mic: m.name.clone(),
                                    label: r.label.clone(),
                                };
                                curves.get(&id).map(|p| FileCurve {
                                    reference: r.clone(),
                                    points: p
                                        .freqs()
                                        .iter()
                                        .zip(p.gains())
                                        .map(|(f, g)| [*f, *g])
                                        .collect(),
                                })
                            })
                            .collect(),
                    })
                    .collect(),
                inputs: c.inputs.clone(),
                pairs: c.pairs.clone(),
            };
            let text = serde_json::to_vec_pretty(&file)
                .map_err(|e| internal(format!("calibration store: {e}")))?;
            let written = if self.damaged_in_place {
                ac2_paths::write_private_atomic(path, &text)
            } else {
                crate::damage::write_with_prev(path, &text)
            };
            written.map_err(|e| {
                internal(format!(
                    "cannot write calibration store {}: {e}",
                    path.display()
                ))
            })?;
            self.damaged_in_place = false;
        }
        self.curves = curves;
        Ok(())
    }

    /// A copy of the curve set to modify before [`CalStore::persist`].
    pub(crate) fn curves(&self) -> Curves {
        self.curves.clone()
    }
}

/// The file, of the current format version.
fn read_file(text: &[u8]) -> Result<StoreFile, String> {
    let h: Header = serde_json::from_slice(text).map_err(|e| e.to_string())?;
    if h.format != FORMAT {
        return Err(format!("format {:?}, expected {FORMAT:?}", h.format));
    }
    match h.version {
        VERSION => serde_json::from_slice(text).map_err(|e| e.to_string()),
        v => Err(format!(
            "format {FORMAT:?} version {v}, expected version {VERSION}"
        )),
    }
}

fn parse(text: &[u8]) -> Result<(Contents, Curves), String> {
    let f = read_file(text)?;
    let mut calibrations: Vec<CalEntry> = Vec::new();
    for e in f.sensitivities {
        if calibrations.iter().any(|x| x.key == e.key) {
            return Err(format!("duplicate calibration {:?}", e.key));
        }
        cal::check_mic_name(&e.key.mic)?;
        calibrations.push(e);
    }
    let mut line_calibrations: Vec<LineCalEntry> = Vec::new();
    for e in f.lines {
        if line_calibrations.iter().any(|x| x.key == e.key) {
            return Err(format!("duplicate line calibration {:?}", e.key));
        }
        if !(e.line.v_fs.0.is_finite() && e.line.v_fs.0 > 0.0) {
            return Err(format!(
                "line calibration {:?}: full scale {} V is not a voltage",
                e.key, e.line.v_fs.0
            ));
        }
        line_calibrations.push(e);
    }
    let mut mics: Vec<Mic> = Vec::new();
    let mut curves = HashMap::new();
    for m in f.mics {
        cal::check_mic_name(&m.name)?;
        if mics.iter().any(|x| x.name == m.name) {
            return Err(format!("mic {:?} listed twice", m.name));
        }
        if m.curves.is_empty() {
            return Err(format!("mic {:?} holds no curve", m.name));
        }
        let mut refs: Vec<MicCurveRef> = Vec::new();
        for c in m.curves {
            cal::check_label(&c.reference.label).map_err(|e| format!("mic {:?}: {e}", m.name))?;
            if refs.iter().any(|r| r.label == c.reference.label) {
                return Err(format!(
                    "mic {:?}: curve {:?} listed twice",
                    m.name, c.reference.label
                ));
            }
            let pts: Vec<(f64, f64)> = c.points.iter().map(|p| (p[0], p[1])).collect();
            let curve = MicCurve::from_points(&pts)
                .map_err(|err| format!("curve {:?} of {:?}: {err}", c.reference.label, m.name))?;
            curves.insert(
                MicCurveId {
                    mic: m.name.clone(),
                    label: c.reference.label.clone(),
                },
                Arc::new(curve),
            );
            refs.push(c.reference);
        }
        mics.push(Mic {
            name: m.name,
            curves: refs,
        });
    }
    mics.sort_by(|a, b| a.name.cmp(&b.name));
    let mut inputs = f.inputs;
    inputs.sort_by_key(|i| i.channel);
    if inputs.windows(2).any(|w| w[0].channel == w[1].channel) {
        return Err("duplicate input channel".into());
    }
    for i in &inputs {
        if let Some(m) = i.kind.mic() {
            cal::check_mic_name(m)?;
        }
    }
    let mut pairs = f.pairs;
    pairs.sort_by_key(|p| p.left);
    cal::check_pairs(&inputs, &pairs, None)?;
    if inputs != cal::apply_pair_sides(&inputs, &pairs) {
        return Err("the pair sides of the inputs do not match the pairs".into());
    }
    Ok((
        Contents {
            calibrations,
            line_calibrations,
            mics,
            inputs,
            pairs,
        },
        curves,
    ))
}

/// The normalisation frequency of a sensitivity calibration in use
/// ([`ac2_proto::cal::f_norm`]); 1 kHz without one.
pub(crate) fn f_norm(spl: Option<&CalEntry>) -> f64 {
    spl.map_or(DEFAULT_F_NORM, |e| cal::f_norm(&e.spl).0)
}

/// What a job on `channel` of `device` uses (Q7 §3, `ac2_proto::cal::input_use`).
pub(crate) fn resolve(st: &State, store: &CalStore, device: &DeviceId, channel: u16) -> InputCal {
    let u: InputUse<'_> = cal::input_use(
        &st.calibrations,
        &st.line_calibrations,
        &st.mics,
        &st.inputs,
        Some(device),
        channel,
    );
    let spl = u.sensitivity.entry();
    let applied = match u.curve {
        cal::CurveUse::Applied { mic, curve } => {
            store.curve(mic, &curve.label).map(|p| (curve.clone(), p))
        }
        _ => None,
    };
    let f = f_norm(spl);
    InputCal {
        status: u.sensitivity.status(),
        sensitivity: spl.map(|e| e.spl.sensitivity.0),
        correction: applied.as_ref().map(|(_, p)| Arc::new(p.normalised(f))),
        spl_entry: spl.cloned(),
        curve: applied.map(|(r, _)| r),
        known: true,
    }
}

#[cfg(test)]
mod tests;
