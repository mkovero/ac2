//! A session manifest of an earlier format version, read as a current one.
//!
//! Deploys skip format versions: a host can jump several bumps at once, so the reader has to
//! cover every version from the last one deployed to the hosts ([`FLOOR`]) up to this
//! build's ([`VERSION`]), not only the one before. Each version in that range has one
//! [`Step`] that turns its manifest JSON into the next version's; [`Steps::upgrade`] runs
//! them in order and reads the result as a current [`Manifest`], which then goes through
//! the same checks as a manifest written by this build. Anything older than the floor, or
//! newer than this build, is not read here.
//!
//! Only the manifest changes: trace files and SPL logs are named by it and carry their own
//! formats, so they are read where they lie.
//!
//! The salvage reader of the CLI (for folders older than the floor) shares the shape fixups
//! of formats before the floor at the end of this module: they are not steps, because no
//! host can still hold those versions, but salvage is how an operator brings one back.

use std::path::Path;

use serde_json::{Map, Value};
use thiserror::Error;

use super::{FLOOR, FORMAT, Manifest, VERSION};

/// One version's step: its manifest JSON (`version` still `from`) changed in place into the
/// shape of `from + 1`. The version field itself is set by [`Steps::upgrade`], and a step
/// leaves it and `format` alone (checked after each step).
///
/// A step runs on a file from disk while the daemon starts, so it must not panic: checked
/// access only (`get`, `as_*`, `if let`), never indexing or `unwrap`; whatever it cannot make
/// sense of it returns as an error, and the manifest is then not read.
#[derive(Debug, Clone, Copy)]
pub struct Step {
    /// The version this step reads.
    pub from: u32,
    /// The change; `Err` says why the manifest cannot be brought to `from + 1`.
    pub apply: fn(&mut Map<String, Value>) -> Result<(), String>,
}

/// The steps from a floor up to [`VERSION`]: exactly one per version, in order, which
/// [`Steps::new`] checks while compiling a `static` of it.
#[derive(Debug, Clone, Copy)]
pub struct Steps {
    floor: u32,
    steps: &'static [Step],
}

impl Steps {
    /// The steps from `floor`, `steps[i]` reading version `floor + i`, the last reading
    /// `VERSION - 1`. Panics otherwise, which in a `static` fails the build: a format bump
    /// that adds no step, or a floor raised without dropping the steps below it, cannot
    /// compile.
    pub const fn new(floor: u32, steps: &'static [Step]) -> Self {
        assert!(floor <= VERSION, "the floor is above this build's version");
        assert!(
            steps.len() == (VERSION - floor) as usize,
            "one step per version from the floor up to this build's"
        );
        let mut i = 0;
        while i < steps.len() {
            assert!(
                steps[i].from == floor + i as u32,
                "the steps read the versions from the floor up, in order"
            );
            i += 1;
        }
        Self { floor, steps }
    }

    /// The lowest version read.
    pub const fn floor(&self) -> u32 {
        self.floor
    }

    /// Whether a manifest of `found` is read by upgrading it: from the floor up to the
    /// version before this build's.
    pub const fn upgrades(&self, found: u32) -> bool {
        found >= self.floor && found < VERSION
    }

    /// The versions read by upgrading, each with its step.
    pub fn each(&self) -> impl Iterator<Item = &Step> {
        self.steps.iter()
    }

    /// `doc`, a manifest of `found`, as JSON of this build's version: the steps from
    /// `found` applied and `version` set. A manifest of this version is returned as it is.
    pub fn upgrade_value(&self, found: u32, mut doc: Value) -> Result<Value, UpgradeError> {
        if found > VERSION {
            return Err(UpgradeError::Newer { found });
        }
        if found < self.floor {
            return Err(UpgradeError::Older {
                found,
                floor: self.floor,
            });
        }
        let Value::Object(map) = &mut doc else {
            return Err(UpgradeError::Unreadable("not an object".into()));
        };
        if map.get("format").and_then(Value::as_str) != Some(FORMAT) {
            return Err(UpgradeError::Unreadable("not an ac2 session".into()));
        }
        if map.get("version").and_then(Value::as_u64) != Some(u64::from(found)) {
            return Err(UpgradeError::Unreadable(format!(
                "its version is not {found}"
            )));
        }
        let from = (found - self.floor) as usize;
        for s in &self.steps[from..] {
            (s.apply)(map).map_err(|why| UpgradeError::Step { from: s.from, why })?;
            // The type keeps the document an object; what says what it is stays as it was.
            if map.get("format").and_then(Value::as_str) != Some(FORMAT)
                || map.get("version").and_then(Value::as_u64) != Some(u64::from(found))
            {
                return Err(UpgradeError::Step {
                    from: s.from,
                    why: "the step changed the manifest's format or version".into(),
                });
            }
        }
        map.insert("version".into(), Value::from(VERSION));
        Ok(doc)
    }

    /// `doc`, a manifest of `found`, upgraded ([`Self::upgrade_value`]) and read as a
    /// current [`Manifest`].
    pub fn upgrade(&self, found: u32, doc: Value) -> Result<Manifest, UpgradeError> {
        let doc = self.upgrade_value(found, doc)?;
        serde_json::from_value(doc).map_err(|e| UpgradeError::Unreadable(e.to_string()))
    }
}

/// The steps this build reads with: from [`FLOOR`], the session format version the hosts
/// last ran.
pub static STEPS: Steps = Steps::new(
    FLOOR,
    &[Step {
        from: 54,
        apply: sines_locked_of_54,
    }],
);

/// 54 → 55: a measurement's sine carries its bin lock. Format 54 kept the lock per rig in
/// the app's settings, on unless turned off, so every stored sine takes it on: a sine the
/// operator played as typed is played on a bin until the lock is turned off on it.
fn sines_locked_of_54(m: &mut Map<String, Value>) -> Result<(), String> {
    if let Some(v) = m.get_mut("measurements") {
        sines_without_lock(v);
    }
    Ok(())
}

/// No step: this build's version only. For a reader whose file this build wrote itself.
pub static THIS_VERSION: Steps = Steps::new(VERSION, &[]);

/// What is done with a manifest's bytes, exactly as read, before they are upgraded: the
/// path, the version found, the bytes. An error refuses the read
/// ([`super::SessionError::Unkept`]).
pub type BeforeUpgrade = fn(&Path, u32, &[u8]) -> std::io::Result<()>;

/// How a manifest is read: the steps that upgrade one of an earlier version, and what is
/// done with its bytes first. Every reader of a session takes one, so the caller decides in
/// one place which versions it reads and whether an original is kept.
#[derive(Debug, Clone, Copy)]
pub struct Reader<'a> {
    /// The steps.
    pub steps: &'a Steps,
    /// Called once per upgraded read, with the bytes that were read.
    pub before_upgrade: Option<BeforeUpgrade>,
}

impl<'a> Reader<'a> {
    /// Reads with `steps`, keeping nothing.
    pub const fn new(steps: &'a Steps) -> Self {
        Self {
            steps,
            before_upgrade: None,
        }
    }

    /// Reads with `steps`, `before` given the bytes of every manifest upgraded.
    pub const fn keeping(steps: &'a Steps, before: BeforeUpgrade) -> Self {
        Self {
            steps,
            before_upgrade: Some(before),
        }
    }

    /// This build's version only.
    pub const fn this_version() -> Reader<'static> {
        Reader::new(&THIS_VERSION)
    }
}

/// Why a manifest was not upgraded.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum UpgradeError {
    /// Older than the floor: no step reads it.
    #[error("session format version {found} is older than {floor}, the oldest this build reads")]
    Older {
        /// Its version.
        found: u32,
        /// The oldest read.
        floor: u32,
    },
    /// Written by a newer build.
    #[error("session format version {found} is newer than this build's ({VERSION})")]
    Newer {
        /// Its version.
        found: u32,
    },
    /// The step from `from` could not make sense of the manifest.
    #[error("the step from version {from}: {why}")]
    Step {
        /// The version the step reads.
        from: u32,
        /// Why.
        why: String,
    },
    /// Upgraded, but not a manifest of this version.
    #[error("{0}")]
    Unreadable(String),
}

// Shape fixups of formats before the floor, for the CLI's salvage reader. Each looks for the
// old shape rather than at the version number: a salvage reads a file field by field, and
// a field written in the old shape is fixed wherever it is found.

/// A cue of format 26 held one OSC message per state; this version holds an action (an OSC
/// message and DMX levels) per state. Every state that is an old message becomes an action
/// sending that message and holding no levels, wherever a `cue` sits in `v`.
pub fn cue_messages_as_actions(v: &mut Value) {
    match v {
        Value::Object(o) => {
            for (k, child) in o.iter_mut() {
                if k == "cue"
                    && let Value::Object(cue) = child
                {
                    for state in ["ok", "near", "over", "fault"] {
                        if let Some(m) = cue.get_mut(state)
                            && m.get("path").is_some()
                        {
                            let msg = m.take();
                            *m = serde_json::json!({ "osc": msg, "dmx": [] });
                        }
                    }
                } else {
                    cue_messages_as_actions(child);
                }
            }
        }
        Value::Array(a) => a.iter_mut().for_each(cue_messages_as_actions),
        _ => {}
    }
}

/// A setting an earlier format kept under another key or shape (`key`, `v`), as this
/// version has it. Only meaningful where this version has no field named `key`.
pub fn moved(key: &str, v: &Value) -> Option<(&'static str, Value)> {
    match key {
        // A spectrum's one FFT length became a fixed resolution beside multi-resolution.
        "fft_len" => Some((
            "resolution",
            serde_json::json!({ "type": "fixed", "fft_len": v }),
        )),
        // Field names took their unit and the British spelling of the wire.
        "color" => Some(("colour", v.clone())),
        "lo" => Some(("lo_hz", v.clone())),
        "hi" => Some(("hi_hz", v.clone())),
        "sample_rate" => Some(("sample_rate_hz", v.clone())),
        _ => None,
    }
}

/// The panes of a format-51 layout (`d`) in this version's shape: the display switches and
/// settings it did not keep at a new pane's (the reference harmonics on, a sweep's peaks
/// and min/max off, the display a pane starts with), and a spectrum pane split over its
/// spectrograph, a view this version has not, in the curve view, said in `notes`. A layout
/// of an older shape still lacks what it lacks and reads as such.
pub fn panes_of_format_51(d: &mut Value, notes: &mut Vec<String>) {
    match d {
        Value::Object(m) => {
            if m.contains_key("chrome") && m.contains_key("content") {
                m.entry("sweep_reference").or_insert(Value::Bool(true));
                m.entry("sweep_peaks").or_insert(Value::Bool(false));
                m.entry("min_max").or_insert(Value::Bool(false));
                m.entry("display").or_insert_with(|| {
                    serde_json::to_value(ac2_proto::model::layout::PaneDisplay::default())
                        .expect("a struct of numbers and enums always serialises")
                });
                if let Some(v) = m.get_mut("spectrum_view")
                    && v.as_str() == Some("spectrum_spectrograph")
                {
                    *v = Value::from("spectrum");
                    notes.push(
                        "a spectrum pane over its spectrograph shows the curve: the \
                         spectrograph goes in a pane of its own (N, then G)"
                            .into(),
                    );
                }
            }
            for v in m.values_mut() {
                panes_of_format_51(v, notes);
            }
        }
        Value::Array(a) => {
            for v in a {
                panes_of_format_51(v, notes);
            }
        }
        _ => {}
    }
}

/// A sine of format 54 and before had no `on_bin`; this version's sine carries the bin
/// lock, which the app kept on by default. Every sine signal (`type: sine` with a `freq`)
/// without one, wherever it sits in `v`, takes it on.
pub fn sines_without_lock(v: &mut Value) {
    match v {
        Value::Object(m) => {
            if m.get("type").and_then(Value::as_str) == Some("sine")
                && m.contains_key("freq")
                && !m.contains_key("on_bin")
            {
                m.insert("on_bin".into(), Value::Bool(true));
            }
            for v in m.values_mut() {
                sines_without_lock(v);
            }
        }
        Value::Array(a) => {
            for v in a {
                sines_without_lock(v);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
