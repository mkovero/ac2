//! A rig settings file of the format version before the current one, read as a current one.
//!
//! The previous version ([`PREVIOUS`]) differs from the current one by a small, known step;
//! a daemon that met it with nothing but "another version" would start with no max level,
//! no meters and no cues, and a standalone meter with no meter at all. So the step is
//! applied to the old file's JSON ([`v16_to_17`]) and the result goes through the same
//! section reader as a current file ([`file::read`]): each section typed and checked on its
//! own, and damage in it costs exactly what it costs in a current file. Only one version
//! back is read; older ones are set aside as before.
//!
//! The max level is held to what the old file says, read on its own ([`level`]): a step
//! that would change it is refused, and a refused file carries at most that level (or the
//! quiet start, if lower) into the start, never more.

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value};

use super::file::{self, Read, VERSION};
use super::{UNSTORED_START_DBFS, free_name};

/// The one older format version this build reads.
pub(super) const PREVIOUS: u32 = 16;

// A bump of the format must decide here what it reads from the version it replaces: a new
// step, or none (and this one deleted).
const _: () = assert!(VERSION == PREVIOUS + 1);

/// 16 → 17: every rig meter gains whether it is shown; version 16 kept no hidden meter,
/// so each is shown. Anything that is not a list of meter objects is left as it is, for the
/// section reader to report as it reports the same damage in a current file.
fn v16_to_17(doc: &mut Map<String, Value>) {
    doc.insert("version".into(), Value::from(VERSION));
    if let Some(Value::Array(meters)) = doc.get_mut("meters") {
        for m in meters {
            if let Value::Object(m) = m {
                m.entry("visible").or_insert(Value::Bool(true));
            }
        }
    }
}

/// A file of the previous version, upgraded and read as a current one.
#[derive(Debug)]
pub(super) struct Upgraded {
    pub(super) sections: file::Sections,
    /// What could not be read, as [`file::read`] reports it for a current file.
    pub(super) lost: Vec<String>,
}

/// A file of the previous version that was not upgraded.
#[derive(Debug)]
pub(super) struct Refused {
    pub(super) reason: String,
    /// The most the max level may start at: the old file's level or the quiet start,
    /// whichever is lower; `None` when the old file held none or it cannot be read.
    pub(super) carry: Option<f64>,
}

/// What reads a file of an older version: [`upgrade`], or a stand-in in tests.
pub(super) type Upgrader = fn(u32, &[u8]) -> Option<Result<Upgraded, Refused>>;

/// `text`, a rig settings file of format `version`, upgraded and read. `None`: this build
/// does not read that version.
pub(super) fn upgrade(version: u32, text: &[u8]) -> Option<Result<Upgraded, Refused>> {
    (version == PREVIOUS).then(|| upgrade_with(text, v16_to_17))
}

/// `text` read through [`file::read`], a file of the previous version upgraded on the way;
/// one that is not upgraded reads as another version, as before.
pub(super) fn read(text: &[u8]) -> Result<Read, String> {
    match file::read(text)? {
        Read::OtherVersion(v) => match upgrade(v, text) {
            Some(Ok(u)) => Ok(Read::File {
                sections: Box::new(u.sections),
                lost: u.lost,
            }),
            _ => Ok(Read::OtherVersion(v)),
        },
        r => Ok(r),
    }
}

/// A field that must be present, `null` or not: serde reads a missing `Option` as `None`,
/// which would read a file whose level is lost as one that never held a level.
fn present<'de, D: Deserializer<'de>>(d: D) -> Result<Option<f64>, D::Error> {
    Option::deserialize(d)
}

/// Only the max level of a file, read apart from everything else.
#[derive(Deserialize)]
struct Level {
    #[serde(deserialize_with = "present")]
    ceiling_dbfs: Option<f64>,
}

/// The max level `text` holds: `Some(None)`, none; `None`, it cannot be read.
pub(super) fn level(text: &[u8]) -> Option<Option<f64>> {
    serde_json::from_slice::<Level>(text)
        .ok()
        .map(|l| l.ceiling_dbfs)
}

fn upgrade_with(
    text: &[u8],
    step: impl FnOnce(&mut Map<String, Value>),
) -> Result<Upgraded, Refused> {
    let before = level(text);
    let refuse = |reason: String| Refused {
        reason,
        carry: before.flatten().map(|l| l.min(UNSTORED_START_DBFS)),
    };
    let mut doc: Map<String, Value> =
        serde_json::from_slice(text).map_err(|e| refuse(e.to_string()))?;
    step(&mut doc);
    let bytes = serde_json::to_vec(&doc).map_err(|e| refuse(e.to_string()))?;
    let (sections, lost) = match file::read(&bytes).map_err(&refuse)? {
        Read::File { sections, lost } => (*sections, lost),
        Read::OtherVersion(v) => return Err(refuse(format!("the upgrade wrote version {v}"))),
    };
    // The level that reads after the step must be the old file's, to the bit. A ceiling
    // section that does not read is damage, handled as in a current file (taken from the
    // previous copy, else none: the quiet start), but only where the old file's own level
    // is damaged too: a good level the step lost is the step's fault.
    let same = match sections.ceiling_dbfs {
        Some(after) => before.is_some_and(|b| b.map(f64::to_bits) == after.map(f64::to_bits)),
        None => before.is_none_or(|b| file::check_ceiling(&b).is_err()),
    };
    if !same {
        return Err(refuse(format!(
            "the upgrade would change the system max level ({} → {})",
            before.map_or_else(|| "unreadable".into(), show),
            sections
                .ceiling_dbfs
                .map_or_else(|| "unreadable".into(), show)
        )));
    }
    Ok(Upgraded { sections, lost })
}

fn show(l: Option<f64>) -> String {
    l.map_or_else(|| "none".into(), |l| format!("{l} dBFS"))
}

/// Keeps `text`, the file at `path` of format `from`, beside it as `<path>.v<from>`: a copy
/// already there with the same bytes (from a start cut short before the upgrade was
/// written) is kept as it is, and no existing file is ever replaced.
pub(super) fn keep_original(
    path: &Path,
    from: u32,
    text: &[u8],
    now_s: u64,
) -> io::Result<PathBuf> {
    let tag = format!("v{from}");
    if let (Some(dir), Some(name)) = (path.parent(), path.file_name()) {
        let stem = format!("{}.{tag}", name.to_string_lossy());
        let dir = if dir.as_os_str().is_empty() {
            Path::new(".")
        } else {
            dir
        };
        for e in std::fs::read_dir(dir)?.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            let ours = n == stem || n.strip_prefix(&stem).is_some_and(|r| r.starts_with('-'));
            if ours && std::fs::read(e.path()).is_ok_and(|b| b == text) {
                return Ok(e.path());
            }
        }
    }
    let to = free_name(path, &tag, now_s)
        .ok_or_else(|| io::Error::other("no file name to keep it under"))?;
    ac2_paths::write_private_atomic(&to, text)?;
    Ok(to)
}

#[cfg(test)]
#[path = "upgrade_tests.rs"]
mod tests;
