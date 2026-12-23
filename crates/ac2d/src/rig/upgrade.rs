//! A rig settings file of the format version before the current one, read as a current one.
//!
//! The previous version ([`PREVIOUS`]) differs from the current one by a small, known step;
//! a daemon that met it with nothing but "another version" would start with no max level,
//! no meters and no cues, and a standalone meter with no meter at all. So the step is
//! applied to the old file's JSON ([`v21_to_22`]) and the result goes through the same
//! section reader as a current file ([`file::read`]): each section typed and checked on its
//! own, and damage in it costs exactly what it costs in a current file. Only one version
//! back is read; older ones are set aside whole.
//!
//! The max level is held to what the old file says, read on its own ([`level`]), or to the
//! quiet start if that is lower ([`held_quiet`]): a step that would leave another is refused,
//! and a refused file carries at most that into the start, never more.
//!
//! On disk the old file is never moved away: its original is copied beside it
//! ([`keep_original`]) and only then is the file replaced, atomically, by what is in force.
//! A cut or a failed write at any point leaves the old file in place, read the same way at
//! the next start, so there is never a moment when the file is gone and the level lives
//! only in memory.

use std::path::Path;

use serde::de::{IgnoredAny, MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value};

use super::file::{self, Read, VERSION};
use super::keep::keep_original;
use super::{LOST_WITH_IT, ReadOnly, RigSettings, RigStore, UNSTORED_START_DBFS};

/// The one older format version this build reads.
pub(super) const PREVIOUS: u32 = 21;

// A bump of the format must decide here what it reads from the version it replaces: a new
// step, or none (and this one deleted).
const _: () = assert!(VERSION == PREVIOUS + 1);

/// 21 → 22: `ceiling_dbfs` becomes `max_level_dbfs`, held to the quiet start
/// ([`held_quiet`]), set by nobody. A version 21 daemon played no louder than the lower of
/// this level and a bound its command line stated, which the file does not hold: what the
/// host allowed cannot be read here, so only a person raises the level again. A value that
/// is no level is left as it is, for the section reader to report as it does in a current
/// file; every other section is left as it is.
fn v21_to_22(doc: &mut Map<String, Value>) {
    doc.insert("version".into(), Value::from(VERSION));
    if let Some(old) = doc.remove("ceiling_dbfs") {
        let level = match serde_json::from_value::<Option<f64>>(old.clone()) {
            Ok(l) if file::check_level(&l).is_ok() => Value::from(held_quiet(l)),
            _ => old,
        };
        doc.insert("max_level_dbfs".into(), level);
        doc.insert("max_level_by".into(), Value::Null);
    }
}

/// `level`, never above the quiet start: a level that was not read from a current file is
/// what an older build or an earlier moment allowed, not what the operator set for this one.
pub(super) fn held_quiet(level: Option<f64>) -> Option<f64> {
    level.map(|l| l.min(UNSTORED_START_DBFS))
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
    (version == PREVIOUS).then(|| upgrade_with(text, v21_to_22))
}

/// Every max level a file holds, under the name any version gave it, read apart from
/// everything else. A level written twice
/// is kept as its lowest value: a duplicate key is read by the section reader as its last
/// value, which may be the higher one.
#[derive(Debug, Default)]
struct Levels {
    /// How many times the key is written.
    seen: usize,
    /// One of them is not a level (nor `null`).
    bad: bool,
    /// The lowest of those that are; `None`: all `null`.
    lowest: Option<f64>,
}

impl<'de> Deserialize<'de> for Levels {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Each;
        impl<'de> Visitor<'de> for Each {
            type Value = Levels;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a rig settings object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut m: A) -> Result<Levels, A::Error> {
                let mut l = Levels::default();
                while let Some(k) = m.next_key::<String>()? {
                    if k != "ceiling_dbfs" && k != "max_level_dbfs" {
                        m.next_value::<IgnoredAny>()?;
                        continue;
                    }
                    l.seen += 1;
                    // Read as a value first, so that one that is not a level does not stop
                    // the others being seen.
                    match serde_json::from_value::<Option<f64>>(m.next_value::<Value>()?) {
                        Ok(Some(x)) => l.lowest = Some(l.lowest.map_or(x, |y| y.min(x))),
                        Ok(None) => {}
                        Err(_) => l.bad = true,
                    }
                }
                Ok(l)
            }
        }
        d.deserialize_map(Each)
    }
}

/// The max level `text` holds (`Some(None)`: none; `None`: it cannot be read: missing, or
/// one of its values not a level), and how many times it is written.
fn level(text: &[u8]) -> (Option<Option<f64>>, usize) {
    match serde_json::from_slice::<Levels>(text) {
        Ok(l) if l.seen > 0 && !l.bad => (Some(l.lowest), l.seen),
        Ok(l) => (None, l.seen),
        Err(_) => (None, 0),
    }
}

/// The most a start may take from `text`, a file of a version this build does not read: the
/// lowest level it holds, only where that is below the quiet start.
pub(super) fn lower_than_quiet(text: &[u8]) -> Option<f64> {
    serde_json::from_slice::<Levels>(text)
        .ok()?
        .lowest
        .filter(|l| l.is_finite() && *l < UNSTORED_START_DBFS)
}

fn upgrade_with(
    text: &[u8],
    step: impl FnOnce(&mut Map<String, Value>),
) -> Result<Upgraded, Refused> {
    let (before, times) = level(text);
    let refuse = |reason: String| Refused {
        reason,
        carry: held_quiet(before.flatten()),
    };
    if times > 1 {
        return Err(refuse(format!("the max level is written {times} times")));
    }
    let mut doc: Map<String, Value> =
        serde_json::from_slice(text).map_err(|e| refuse(e.to_string()))?;
    step(&mut doc);
    let bytes = serde_json::to_vec(&doc).map_err(|e| refuse(e.to_string()))?;
    let (sections, lost) = match file::read(&bytes).map_err(&refuse)? {
        Read::File { sections, lost } => (*sections, lost),
        Read::OtherVersion(v) => return Err(refuse(format!("the upgrade wrote version {v}"))),
    };
    // The level that reads after the step must be the old file's, held quiet, to the bit. A
    // max level section that does not read is damage, handled as in a current file (taken from the
    // previous copy, else none: the quiet start), but only where the old file's own level
    // is damaged too: a good level the step lost is the step's fault.
    let same = match sections.max_level_dbfs {
        Some(after) => {
            before.is_some_and(|b| held_quiet(b).map(f64::to_bits) == after.map(f64::to_bits))
        }
        None => before.is_none_or(|b| file::check_level(&b).is_err()),
    };
    if !same {
        return Err(refuse(format!(
            "the upgrade would leave another max level ({} → {})",
            before.map_or_else(|| "unreadable".into(), show),
            sections
                .max_level_dbfs
                .map_or_else(|| "unreadable".into(), show)
        )));
    }
    Ok(Upgraded { sections, lost })
}

fn show(l: Option<f64>) -> String {
    l.map_or_else(|| "none".into(), |l| format!("{l} dBFS"))
}

/// How a level in force is said in the journal.
fn in_force(level: Option<f64>) -> String {
    level.map_or_else(
        || "as with none stored (−50 dBFS; −10 dBFS on a simulated rig)".into(),
        |l| format!("{l} dBFS"),
    )
}

impl RigStore {
    /// Opens `text`, the file at `path` of the previous format `from`, as `r` read it: the
    /// original copied beside it first, then the file replaced by what is in force: the
    /// upgrade, or, refused, a file holding only the level it carries. Damage in the
    /// upgrade and a refusal are reported as damage, the kept original as the copy set
    /// aside. An original that cannot be kept leaves the file as it is and the store
    /// read-only ([`ReadOnly::NotStored`]).
    pub(super) fn open_previous(
        &mut self,
        path: &Path,
        from: u32,
        text: &[u8],
        r: Result<Upgraded, Refused>,
    ) -> RigSettings {
        let now_s = crate::util::wall_ns() / 1_000_000_000;
        let kept = keep_original(path, from, text, now_s);
        let refused = r.is_err();
        let (s, reason) = match r {
            Ok(u) if u.lost.is_empty() => (u.sections.settings(), None),
            Ok(u) => {
                let (s, why) = super::salvage(path, u.sections, &u.lost, self.upgrade);
                (s, Some(why))
            }
            Err(r) => {
                let s = RigSettings {
                    max_level_dbfs: r.carry,
                    ..RigSettings::default()
                };
                let why = format!(
                    "format version {from} could not be upgraded ({}); nothing read but the \
                     max level, in force: {}; {LOST_WITH_IT}",
                    r.reason,
                    in_force(r.carry)
                );
                (s, Some(why))
            }
        };
        let kept = match kept {
            Ok(kept) => kept,
            Err(e) => {
                let mut why = format!(
                    "format version {from}, read and in force (max level {}), but \
                     not stored: the original cannot be kept beside it ({e}; a copy may be \
                     left there); the file is left as it is",
                    in_force(s.max_level_dbfs)
                );
                if let Some(r) = reason {
                    why += &format!("; {r}");
                }
                self.report(path, None, why.clone());
                self.read_only = Some(ReadOnly::NotStored(why));
                return s;
            }
        };
        // A damaged or refused original is never kept as the previous copy, as for a damaged
        // current file: until a write succeeds, every write leaves that copy as it is.
        let written = if refused || reason.is_some() {
            self.damaged_in_place.set(true);
            self.write(&s, true)
        } else {
            self.persist_saying(&s)
        };
        // A failed write may still have replaced the file (a failed directory sync after the
        // rename): either way the next start reads whatever is there, the same way.
        let may_not = |e: &super::NotWritten| {
            format!(
                "may not have been replaced ({}): if not, the file stays as it is, version \
                 {from}, read the same way at the next start",
                e.why
            )
        };
        match (reason, &written) {
            (Some(why), Ok(())) if refused => {
                self.report(
                    path,
                    Some(kept.clone()),
                    why + "; the file now holds only that level",
                );
            }
            (Some(why), Ok(())) => self.report(path, Some(kept.clone()), why),
            (Some(why), Err(e)) => {
                self.report(
                    path,
                    Some(kept.clone()),
                    format!("{why}; it {}", may_not(e)),
                );
            }
            // Read whole, but not stored: the app is told the file may still be the old
            // version.
            (None, Err(e)) => self.report(
                path,
                Some(kept.clone()),
                format!(
                    "format version {from}, upgraded and in force (max level {}), but \
                     the file {}",
                    in_force(s.max_level_dbfs),
                    may_not(e)
                ),
            ),
            (None, Ok(())) => {}
        }
        match written {
            Ok(()) if refused => {}
            Ok(()) => tracing::info!(
                "rig settings {} upgraded from format version {from} to {VERSION}; the \
                 original is kept as {}",
                path.display(),
                kept.display()
            ),
            Err(e) => tracing::error!(
                "rig settings {} read from format version {from} and in force (max \
                 level {}), but the file {}; the original is kept as {}",
                path.display(),
                in_force(s.max_level_dbfs),
                may_not(&e),
                kept.display()
            ),
        }
        s
    }
}

#[cfg(test)]
#[path = "upgrade_tests.rs"]
mod tests;
