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
    &[
        Step {
            from: 54,
            apply: sines_locked_of_54,
        },
        Step {
            from: 55,
            apply: stimuli_as_specs_of_55,
        },
        Step {
            from: 56,
            apply: spectra_without_analysis_of_56,
        },
        Step {
            from: 57,
            apply: sweep_levels_of_57,
        },
        Step {
            from: 58,
            apply: sweep_crosstalk_of_58,
        },
        Step {
            from: 59,
            apply: level_steps_of_59,
        },
        Step {
            from: 60,
            apply: captured_tones_of_60,
        },
        Step {
            from: 61,
            apply: rta_weighting_of_61,
        },
        Step {
            from: 62,
            apply: dynamics_signal_of_62,
        },
        Step {
            from: 63,
            apply: dynamics_thd_of_63,
        },
        Step {
            from: 64,
            apply: crosstalk_mics_of_64,
        },
        Step {
            from: 65,
            apply: stale_captures_of_65,
        },
        Step {
            from: 66,
            apply: crosstalk_mic_rev_of_66,
        },
        Step {
            from: 67,
            apply: clocks_lost_of_67,
        },
    ],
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

/// 55 → 56: a measurement's stimulus is the spec its generator plays: the level moves into
/// the signal, a noise's colour and band with it, and each output becomes a route at the
/// level (0 dB trim), as every output played at the level before.
fn stimuli_as_specs_of_55(m: &mut Map<String, Value>) -> Result<(), String> {
    let Some(ms) = m.get_mut("measurements") else {
        return Ok(());
    };
    let Value::Array(ms) = ms else {
        return Err("measurements is not a list".into());
    };
    for (i, meas) in ms.iter_mut().enumerate() {
        if let Some(st) = meas.get_mut("config").and_then(|c| c.get_mut("stimulus")) {
            stimulus_as_spec(st).map_err(|why| format!("measurement {}: {why}", i + 1))?;
        }
    }
    Ok(())
}

/// 56 → 57: a trace keeps the analysis of a captured spectrum. Format 56 kept none, so every
/// stored trace has none: its window, averaging and band levels at capture are not known.
fn spectra_without_analysis_of_56(m: &mut Map<String, Value>) -> Result<(), String> {
    let Some(ts) = m.get_mut("traces") else {
        return Ok(());
    };
    let Value::Array(ts) = ts else {
        return Err("traces is not a list".into());
    };
    for (i, t) in ts.iter_mut().enumerate() {
        let Some(Value::Object(meta)) = t.get_mut("meta") else {
            return Err(format!("trace {} has no metadata", i + 1));
        };
        meta.insert("spectrum".into(), Value::Null);
    }
    Ok(())
}

/// 57 → 58: a sweep measurement plays a list of levels, its one level the list's only
/// entry; a sweep trace keeps its measured input's name and kind. Format 57 kept neither:
/// the name reads as the input's channel (`Input N`, as an unnamed input is named), the kind
/// as a mic when the trace carries one, else as a line input.
fn sweep_levels_of_57(m: &mut Map<String, Value>) -> Result<(), String> {
    if let Some(Value::Array(ms)) = m.get_mut("measurements") {
        for (i, meas) in ms.iter_mut().enumerate() {
            let Some(kind) = meas.get_mut("config").and_then(|c| c.get_mut("kind")) else {
                continue;
            };
            if kind.get("type").and_then(Value::as_str) != Some("sweep") {
                continue;
            }
            let Some(Value::Object(c)) = kind.get_mut("config") else {
                return Err(format!(
                    "measurement {}: a sweep without its settings",
                    i + 1
                ));
            };
            let level = c
                .remove("level")
                .ok_or_else(|| format!("measurement {}: a sweep without a level", i + 1))?;
            c.insert("levels".into(), Value::Array(vec![level]));
        }
    }
    if let Some(Value::Array(ts)) = m.get_mut("traces") {
        for (i, t) in ts.iter_mut().enumerate() {
            let Some(Value::Object(meta)) = t.get_mut("meta") else {
                return Err(format!("trace {} has no metadata", i + 1));
            };
            let mic = meta.get("mic").is_some_and(|v| !v.is_null());
            let Some(Value::Object(src)) = meta.get_mut("source") else {
                continue;
            };
            if src.get("type").and_then(Value::as_str) != Some("sweep") {
                continue;
            }
            let input = src
                .get("measurement_input")
                .and_then(Value::as_u64)
                .ok_or_else(|| format!("trace {}: a sweep without its input", i + 1))?;
            src.insert(
                "input_name".into(),
                Value::from(format!("Input {}", input + 1)),
            );
            src.insert(
                "input_kind".into(),
                Value::from(if mic { "mic" } else { "line" }),
            );
        }
    }
    Ok(())
}

/// 58 → 59: a sweep measurement lists the inputs the operator states are undriven, read as
/// crosstalk on the measurement input's trace. Format 58 had none, so each sweep lists
/// none. (A sweep trace's crosstalk curves live in its CSV, which reads without them.)
fn sweep_crosstalk_of_58(m: &mut Map<String, Value>) -> Result<(), String> {
    if let Some(Value::Array(ms)) = m.get_mut("measurements") {
        for (i, meas) in ms.iter_mut().enumerate() {
            let Some(kind) = meas.get_mut("config").and_then(|c| c.get_mut("kind")) else {
                continue;
            };
            if kind.get("type").and_then(Value::as_str) != Some("sweep") {
                continue;
            }
            let Some(Value::Object(c)) = kind.get_mut("config") else {
                return Err(format!(
                    "measurement {}: a sweep without its settings",
                    i + 1
                ));
            };
            c.insert("crosstalk_inputs".into(), Value::Array(Vec::new()));
        }
    }
    Ok(())
}

/// 59 → 60: a measurement or trace may be of the level-steps kind, which format 59 had
/// none of: nothing of a format-59 manifest changes.
fn level_steps_of_59(_: &mut Map<String, Value>) -> Result<(), String> {
    Ok(())
}

/// A measurement's stored stimulus of format 55 and before (`signal`, `level`, `band`,
/// `outputs`) as this version's spec (`signal` carrying the level, and the band of a noise;
/// `routes` at 0 dB trim). A stimulus already in this shape, or none (`null`), is left as
/// it is; a sine's band, which the daemon never kept, is dropped. Shared with the rig
/// settings' step and the CLI's salvage reader, which meet the same shape.
pub fn stimulus_as_spec(st: &mut Value) -> Result<(), String> {
    let Value::Object(o) = st else {
        return match st {
            Value::Null => Ok(()),
            _ => Err("a stimulus that is not an object".into()),
        };
    };
    if o.contains_key("routes") {
        return Ok(());
    }
    let level = o
        .get("level")
        .filter(|l| l.is_number())
        .cloned()
        .ok_or("a stimulus without a level")?;
    let band = o.get("band").cloned().unwrap_or(Value::Null);
    let Some(Value::Object(old)) = o.get("signal") else {
        return Err("a stimulus without a signal".into());
    };
    let colour = |c: &str| {
        let mut col = Map::new();
        col.insert("type".into(), Value::from(c));
        if let Some(p) = old.get("period") {
            col.insert("period".into(), p.clone());
        }
        serde_json::json!({ "type": "noise", "colour": col, "band": band, "level": level })
    };
    let signal = match old.get("type").and_then(Value::as_str) {
        Some(c @ ("white" | "pink" | "periodic_pink")) => colour(c),
        Some("sine") => {
            let freq = old
                .get("freq")
                .cloned()
                .ok_or("a sine without a frequency")?;
            // Format 54 kept no lock; its step gives one, and so does a salvage.
            let on_bin = old.get("on_bin").cloned().unwrap_or(Value::Bool(true));
            serde_json::json!({ "type": "sine", "freq": freq, "on_bin": on_bin, "level": level })
        }
        other => return Err(format!("a stimulus signal of type {other:?}")),
    };
    let Some(Value::Array(outputs)) = o.get("outputs") else {
        return Err("a stimulus without outputs".into());
    };
    let routes: Vec<Value> = outputs
        .iter()
        .map(|out| serde_json::json!({ "output": out, "trim": 0.0 }))
        .collect();
    *st = serde_json::json!({ "signal": signal, "routes": routes });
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

/// 60 → 61: a captured spectrum keeps the tones of the generator's sine read at capture.
/// Format 60 kept none, and they cannot be told from its columns: each reads as having
/// none, so its tone is smoothed with the floor as that format showed it. The A-weighted
/// band level it kept is dropped: the unweighted one is what the band holds. Its imports read
/// as levels, as no file named a level difference; a capture of levels subtracted is a
/// difference, and so is an average of one still in the session.
fn captured_tones_of_60(m: &mut Map<String, Value>) -> Result<(), String> {
    let Some(ts) = m.get_mut("traces") else {
        return Ok(());
    };
    let Value::Array(ts) = ts else {
        return Err("traces is not a list".into());
    };
    let mut differences = Vec::new();
    for (i, t) in ts.iter_mut().enumerate() {
        let Some(Value::Object(meta)) = t.get_mut("meta") else {
            return Err(format!("trace {} has no metadata", i + 1));
        };
        if let Some(s) = meta.get_mut("spectrum") {
            capture_of_60(s);
        }
        let id = meta.get("id").cloned();
        let levels = matches!(
            meta.get("kind").and_then(|k| k.get("type")?.as_str()),
            Some("spectrum" | "rta")
        );
        let Some(Value::Object(s)) = meta.get_mut("source") else {
            continue;
        };
        let difference = match s.get("type").and_then(Value::as_str) {
            Some("imported") => false,
            Some("math") => {
                let op = s.get("expr").and_then(|e| e.get("op")?.as_str());
                levels && op == Some("subtract")
            }
            Some("average") => {
                let of = s.get("traces").and_then(Value::as_array);
                of.is_some_and(|of| of.iter().any(|t| differences.contains(t)))
            }
            _ => continue,
        };
        let v = s
            .entry("level_difference")
            .or_insert(Value::Bool(difference));
        if *v == Value::Bool(true) {
            differences.extend(id);
        }
    }
    Ok(())
}

/// 61 → 62: a stored RTA keeps the weighting its bands were measured with. Format 61 kept
/// none, and the measurement it was captured from may have been set to another since, so it
/// is not known.
fn rta_weighting_of_61(m: &mut Map<String, Value>) -> Result<(), String> {
    let Some(ts) = m.get_mut("traces") else {
        return Ok(());
    };
    let Value::Array(ts) = ts else {
        return Err("traces is not a list".into());
    };
    for (i, t) in ts.iter_mut().enumerate() {
        let Some(Value::Object(meta)) = t.get_mut("meta") else {
            return Err(format!("trace {} has no metadata", i + 1));
        };
        if let Some(Value::Object(kind)) = meta.get_mut("kind")
            && kind.get("type").and_then(Value::as_str) == Some("rta")
        {
            kind.entry("weighting").or_insert(Value::Null);
        }
    }
    Ok(())
}

/// 62 → 63: a dynamics trace's file says `no_signal` where an input held no carrier, which a
/// build of format 62 refuses. A file of format 62 has a number there and reads as it did,
/// and its manifest is the same.
#[allow(clippy::unnecessary_wraps)]
fn dynamics_signal_of_62(_: &mut Map<String, Value>) -> Result<(), String> {
    Ok(())
}

/// 63 → 64: a dynamics trace's file holds the THD of each envelope point, a column a build of
/// format 63 refuses. A file of format 63 has none and reads without it; its step table and
/// its manifest are the same.
#[allow(clippy::unnecessary_wraps)]
fn dynamics_thd_of_63(_: &mut Map<String, Value>) -> Result<(), String> {
    Ok(())
}

/// 64 → 65: a sweep trace's file names the mic and the mic curve of each crosstalk input, and
/// the manifest holds that curve's points. Format 64 recorded neither, so a trace of it is not
/// corrected for those mics: which curve was in use at the run is not known.
fn crosstalk_mics_of_64(m: &mut Map<String, Value>) -> Result<(), String> {
    let Some(ts) = m.get_mut("traces") else {
        return Ok(());
    };
    let Value::Array(ts) = ts else {
        return Err("traces is not a list".into());
    };
    for (i, t) in ts.iter_mut().enumerate() {
        let Some(t) = t.as_object_mut() else {
            return Err(format!("trace {} is not an object", i + 1));
        };
        t.entry("crosstalk_mic_points")
            .or_insert_with(|| Value::Array(Vec::new()));
    }
    Ok(())
}

/// 65 → 66: a transfer trace may state which part of it was averaged from before a pause of
/// the signal. No trace of format 65 could be captured in that state, and a trace without
/// the statement has no such part: nothing of a format-65 manifest changes.
#[allow(clippy::unnecessary_wraps)]
fn stale_captures_of_65(_: &mut Map<String, Value>) -> Result<(), String> {
    Ok(())
}

/// 66 → 67: a trace counts the changes made after capture to its crosstalk inputs' mic
/// curves. Format 66 could not change them.
fn crosstalk_mic_rev_of_66(m: &mut Map<String, Value>) -> Result<(), String> {
    let Some(ts) = m.get_mut("traces") else {
        return Ok(());
    };
    let Value::Array(ts) = ts else {
        return Err("traces is not a list".into());
    };
    for (i, t) in ts.iter_mut().enumerate() {
        let Some(meta) = t.get_mut("meta").and_then(Value::as_object_mut) else {
            return Err(format!("trace {} has no metadata", i + 1));
        };
        meta.insert("crosstalk_mic_rev".into(), Value::from(0));
    }
    Ok(())
}

/// 67 → 68: a trace names the rigs whose clocks did not hold through the run that recorded
/// it. Format 67 kept nothing of that: its traces name none.
fn clocks_lost_of_67(m: &mut Map<String, Value>) -> Result<(), String> {
    let Some(ts) = m.get_mut("traces") else {
        return Ok(());
    };
    let Value::Array(ts) = ts else {
        return Err("traces is not a list".into());
    };
    for (i, t) in ts.iter_mut().enumerate() {
        let Some(meta) = t.get_mut("meta").and_then(Value::as_object_mut) else {
            return Err(format!("trace {} has no metadata", i + 1));
        };
        meta.insert("clocks_lost".into(), Value::Array(Vec::new()));
    }
    Ok(())
}

/// A captured spectrum's analysis `s` as format 60 wrote it, in the manifest or in the
/// header of a trace's file: no tones unless it has them, no A-weighted band level.
pub(crate) fn capture_of_60(s: &mut Value) {
    if let Some(m) = s.as_object_mut() {
        m.entry("tones").or_insert_with(|| Value::Array(Vec::new()));
    }
    if let Some(r) = s
        .pointer_mut("/noise/reading")
        .and_then(Value::as_object_mut)
    {
        r.remove("a_weighted");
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
