//! Reading a session of another format version, best effort and never silently: every
//! setting of this version the old file cannot fill, and every old setting this version has
//! no place for, is named in a note.
//!
//! The daemon reads one manifest version only (`ac2_traces::session`). This reader is the
//! client's: it builds the current typed values from the old JSON, so the daemon is only
//! ever given commands it checks as usual.

use std::collections::BTreeSet;
use std::path::Path;

use ac2_proto::model::{
    BandFraction, ColourFamily, CurveRef, MeasConfig, MeasKind, PaneLayout, Polarity, RtaConfig,
    SpectrumConfig, SplConfig, TimeWeighting, TraceOwner, TransferConfig, TransferResolution,
    Weighting,
};
use ac2_proto::units::{Db, MeasId, TraceId};
use ac2_traces::session::{self, SavedDelay, SavedMeasurement};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A session read leniently.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Plan {
    /// The manifest's format version, if it says.
    pub version: Option<u64>,
    /// Measurements, in manifest order.
    pub measurements: Vec<OldMeas>,
    /// Stored traces, in manifest order.
    pub traces: Vec<OldTrace>,
    /// Entries that could not be read at all.
    pub unread: Vec<Unread>,
    /// Per-second SPL logs the session kept.
    pub spl_logs: Vec<OldSplLog>,
}

/// A measurement as the old session had it, in this version's types.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct OldMeas {
    /// Its id in the old session (math traces and stored traces name it).
    pub old_id: Option<MeasId>,
    /// Configuration.
    pub config: MeasConfig,
    /// Running when saved.
    pub running: bool,
    /// Applied delay and tracking of a transfer measurement.
    pub delay: Option<SavedDelay>,
    /// Colour family the operator chose.
    pub colour: Option<ColourFamily>,
    /// Its own pane layout.
    pub layout: Option<PaneLayout>,
    /// How its live curves read: offset, polarity, coherence mask, the curve its phase is
    /// referred to (by old ids), shown or hidden.
    pub curves: OldCurves,
    /// What was not read as saved.
    pub notes: Vec<String>,
}

/// How an old measurement's live curves read; a format that kept none of it reads as
/// measured, shown.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct OldCurves {
    pub offset: Db,
    pub polarity: Polarity,
    pub coherence_mask: Option<f64>,
    pub phase_reference: Option<CurveRef>,
    pub visible: bool,
}

impl Default for OldCurves {
    fn default() -> Self {
        Self {
            offset: Db(0.0),
            polarity: Polarity::Normal,
            coherence_mask: None,
            phase_reference: None,
            visible: true,
        }
    }
}

/// A stored trace entry of the old manifest.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct OldTrace {
    /// Its id in the old session (math traces name it).
    pub old_id: Option<TraceId>,
    /// Data file, relative to the session directory.
    pub file: String,
    /// Name, for the report.
    pub name: String,
    /// Owner, by old measurement id.
    pub owner: TraceOwner,
    /// The old editable properties, read onto the imported trace's.
    pub edit: Value,
    /// Label of a mic curve applied after capture.
    pub mic_curve: Option<String>,
    /// What was not read as saved.
    pub notes: Vec<String>,
}

/// A per-second SPL log the old session kept.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct OldSplLog {
    /// Its SPL measurement, by old id.
    pub meas: Option<MeasId>,
    /// Log file, relative to the session directory.
    pub file: String,
}

/// An entry that could not be read at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Unread {
    /// Which entry (`measurement 3`, a file name).
    pub what: String,
    /// Why.
    pub reason: String,
}

/// Reads the manifest of `dir`, any version.
pub(crate) fn read(dir: &Path) -> Result<Plan, String> {
    let path = dir.join(session::MANIFEST);
    let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let v: Value = serde_json::from_slice(&bytes)
        .map_err(|e| format!("{}: not a session manifest: {e}", path.display()))?;
    if v.get("format").and_then(Value::as_str) != Some(session::FORMAT) {
        return Err(format!("{}: not an ac2 session", path.display()));
    }
    let mut plan = Plan {
        version: v.get("version").and_then(Value::as_u64),
        measurements: Vec::new(),
        traces: Vec::new(),
        unread: Vec::new(),
        spl_logs: Vec::new(),
    };
    for (i, m) in list(&v, "measurements").iter().enumerate() {
        match old_meas(m) {
            Ok(m) => plan.measurements.push(m),
            Err(reason) => plan.unread.push(Unread {
                what: format!("measurement {}", i + 1),
                reason,
            }),
        }
    }
    for (i, t) in list(&v, "traces").iter().enumerate() {
        match old_trace(t) {
            Ok(t) => plan.traces.push(t),
            Err(reason) => plan.unread.push(Unread {
                what: format!("trace {}", i + 1),
                reason,
            }),
        }
    }
    for l in list(&v, "spl_logs") {
        if let Some(file) = l.get("file").and_then(Value::as_str) {
            plan.spl_logs.push(OldSplLog {
                meas: l.get("meas").and_then(MeasId::deserialize_value),
                file: file.to_owned(),
            });
        }
    }
    // A trace file no entry names is one a save left behind (or an entry too broken to
    // name its file): its metadata is gone, so it is reported, not guessed at.
    let named: BTreeSet<&str> = plan.traces.iter().map(|t| t.file.as_str()).collect();
    if let Ok(rd) = std::fs::read_dir(dir.join("traces")) {
        let mut stray: Vec<String> = rd
            .flatten()
            .filter_map(|e| {
                let n = format!("traces/{}", e.file_name().to_string_lossy());
                (!named.contains(n.as_str())).then_some(n)
            })
            .collect();
        stray.sort();
        for f in stray {
            plan.unread.push(Unread {
                what: f,
                reason: "no trace entry of the manifest names it".into(),
            });
        }
    }
    Ok(plan)
}

fn list<'v>(v: &'v Value, key: &str) -> &'v [Value] {
    v.get(key)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

trait FromValue: Sized {
    fn deserialize_value(v: &Value) -> Option<Self>;
}

impl<T: DeserializeOwned> FromValue for T {
    fn deserialize_value(v: &Value) -> Option<Self> {
        T::deserialize(v).ok()
    }
}

/// The keys of a saved measurement in this version.
fn meas_keys() -> Vec<String> {
    let sample = SavedMeasurement {
        id: MeasId(0),
        config: MeasConfig {
            scope: ac2_proto::model::MeasScope::Session,
            name: String::new(),
            kind: MeasKind::Spectrum {
                config: SpectrumConfig::on_input(0),
            },
            stimulus: None,
        },
        running: false,
        delay: None,
        colour: None,
        layout: None,
        offset: ac2_proto::units::Db(0.0),
        polarity: ac2_proto::model::Polarity::Normal,
        coherence_mask: None,
        phase_reference: None,
        visible: true,
        eq: Vec::new(),
        next_run: 1,
    };
    match serde_json::to_value(sample) {
        Ok(Value::Object(m)) => m.keys().cloned().collect(),
        _ => Vec::new(),
    }
}

fn old_meas(v: &Value) -> Result<OldMeas, String> {
    if let Some(m) = SavedMeasurement::deserialize_value(v) {
        return Ok(OldMeas {
            old_id: Some(m.id),
            config: m.config,
            running: m.running,
            delay: m.delay,
            colour: m.colour,
            layout: m.layout,
            curves: OldCurves {
                offset: m.offset,
                polarity: m.polarity,
                coherence_mask: m.coherence_mask,
                phase_reference: m.phase_reference,
                visible: m.visible,
            },
            notes: Vec::new(),
        });
    }
    let obj = v.as_object().ok_or("not an object")?;
    let mut notes = Vec::new();
    let config = obj.get("config").ok_or("no configuration")?;
    let config = meas_config(config, &mut notes)?;
    let old_id = obj.get("id").and_then(MeasId::deserialize_value);
    if old_id.is_none() {
        notes.push("its old id is unreadable: no stored trace or math trace finds it".into());
    }
    let running = match obj.get("running").and_then(Value::as_bool) {
        Some(r) => r,
        None => {
            notes.push("`running` unreadable: left stopped".into());
            false
        }
    };
    let optional = |key: &str| obj.get(key).filter(|v| !v.is_null());
    let delay = optional("delay").and_then(|d| lenient::<SavedDelay>(d, None, "delay", &mut notes));
    let colour =
        optional("colour").and_then(|d| lenient::<ColourFamily>(d, None, "colour", &mut notes));
    // A pane layout is taken whole or not at all: a pane half read could show something
    // the operator never put there. One not of this version's shape gives way to the
    // default layout the client opens a measurement with.
    let layout = optional("layout").map(|d| {
        let mut d = d.clone();
        panes_of_format_51(&mut d, &mut notes);
        d
    });
    let layout = layout.and_then(|d| match serde_json::from_value::<PaneLayout>(d) {
        Ok(l) => Some(l),
        Err(e) => {
            notes.push(format!(
                "its pane layout is not of this version ({e}): the default layout instead"
            ));
            None
        }
    });
    // Each kept on its own: a format before it took the default, nothing to say.
    let d = OldCurves::default();
    let curves = OldCurves {
        offset: optional("offset")
            .and_then(|v| lenient::<Db>(v, None, "offset", &mut notes))
            .unwrap_or(d.offset),
        polarity: optional("polarity")
            .and_then(|v| lenient::<Polarity>(v, None, "polarity", &mut notes))
            .unwrap_or(d.polarity),
        coherence_mask: optional("coherence_mask")
            .and_then(|v| lenient::<f64>(v, None, "coherence_mask", &mut notes)),
        phase_reference: optional("phase_reference")
            .and_then(|v| lenient::<CurveRef>(v, None, "phase_reference", &mut notes)),
        visible: optional("visible")
            .and_then(|v| lenient::<bool>(v, None, "visible", &mut notes))
            .unwrap_or(d.visible),
    };
    // The compare list of an older version has no place of its own in this one: its curves
    // are picked into a pane again.
    if let Some(n) = obj
        .get("compared")
        .and_then(Value::as_array)
        .map(Vec::len)
        .filter(|&n| n > 0)
    {
        notes.push(format!(
            "its compare list ({n} curve(s)) is dropped: pick them into a pane again"
        ));
    }
    let known = meas_keys();
    for (k, v) in obj {
        if !known.contains(k) && k != "compared" {
            notes.push(format!("`{k}` is not kept by this version: dropped ({v})"));
        }
    }
    Ok(OldMeas {
        old_id,
        config,
        running,
        delay,
        colour,
        layout,
        curves,
        notes,
    })
}

/// A measurement configuration, field by field onto this version's default of its kind. A
/// sweep (whose level is never invented) and a math trace (whose expression has no
/// default) are taken whole or not at all.
fn meas_config(v: &Value, notes: &mut Vec<String>) -> Result<MeasConfig, String> {
    let name = v
        .get("name")
        .and_then(Value::as_str)
        .ok_or("no name")?
        .to_owned();
    let ty = v
        .pointer("/kind/type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let kind = match ty {
        "transfer" => Some(MeasKind::Transfer {
            config: TransferConfig::with_inputs(0, 1),
        }),
        "spectrum" => Some(MeasKind::Spectrum {
            config: SpectrumConfig::on_input(0),
        }),
        "rta" => Some(MeasKind::Rta {
            config: RtaConfig::on_input(0, BandFraction::Third),
        }),
        "spl" => Some(MeasKind::Spl {
            config: SplConfig::on_input(0, Weighting::A, TimeWeighting::Fast),
        }),
        _ => None,
    };
    let base = kind.map(|kind| MeasConfig {
        scope: ac2_proto::model::MeasScope::Session,
        name,
        kind,
        stimulus: None,
    });
    // Every measurement of a format without `scope` was the session's: nothing to note.
    let mut v = v.clone();
    if let Some(o) = v.as_object_mut() {
        o.entry("scope").or_insert_with(|| Value::from("session"));
    }
    cue_messages_as_actions(&mut v);
    let mut own = Vec::new();
    let c = lenient(&v, base.as_ref(), "", &mut own);
    match c {
        Some(c) => {
            notes.extend(own);
            Ok(c)
        }
        None => Err(own.join("; ")),
    }
}

fn old_trace(v: &Value) -> Result<OldTrace, String> {
    let file = v
        .get("file")
        .and_then(Value::as_str)
        .ok_or("names no data file")?
        .to_owned();
    let meta = v.get("meta").unwrap_or(&Value::Null);
    let edit = meta.get("edit").cloned().unwrap_or(Value::Null);
    let mut notes = Vec::new();
    let owner = match edit.get("owner").and_then(TraceOwner::deserialize_value) {
        Some(o) => o,
        None => {
            notes.push("its owner is unreadable: filed under Imported".into());
            TraceOwner::Imported
        }
    };
    let mic_curve = match meta.get("mic_curve").filter(|m| !m.is_null()) {
        Some(m) => Some(
            m.pointer("/curve/label")
                .and_then(Value::as_str)
                .unwrap_or("a mic curve")
                .to_owned(),
        ),
        None => v
            .get("mic_curve_points")
            .filter(|p| !p.is_null())
            .map(|_| "a mic curve".to_owned()),
    };
    Ok(OldTrace {
        old_id: meta.get("id").and_then(TraceId::deserialize_value),
        name: edit
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or(&file)
            .to_owned(),
        file,
        owner,
        edit,
        mic_curve,
        notes,
    })
}

/// `old` as a `T`: whole if it fits; otherwise, with a `base`, each old field that fits
/// is put onto `base`, largest pieces first, and each that does not (and each setting the
/// old value lacks) is named in `notes`. `None` (with the reason in `notes`) when nothing
/// can be made of it.
pub(crate) fn lenient<T: DeserializeOwned + Serialize>(
    old: &Value,
    base: Option<&T>,
    at: &str,
    notes: &mut Vec<String>,
) -> Option<T> {
    let whole = match T::deserialize(old) {
        Ok(t) => return Some(t),
        Err(e) => e,
    };
    let Some(mut doc) = base.and_then(|b| serde_json::to_value(b).ok()) else {
        notes.push(format!("{}unreadable ({whole}): dropped", label(at, "")));
        return None;
    };
    let fits = |d: &Value| T::deserialize(d).is_ok();
    overlay(&mut doc, "", old, &fits, at, notes);
    T::deserialize(&doc).ok()
}

fn label(at: &str, ptr: &str) -> String {
    let p = format!("{at}{}", ptr.replace('/', "."));
    let p = p.trim_start_matches('.');
    if p.is_empty() {
        String::new()
    } else {
        format!("`{p}` ")
    }
}

fn child(ptr: &str, key: &str) -> String {
    format!("{ptr}/{}", key.replace('~', "~0").replace('/', "~1"))
}

/// Puts the fields of `old` onto the object or array at `ptr` of `doc`, each only if the
/// whole document still fits.
fn overlay(
    doc: &mut Value,
    ptr: &str,
    old: &Value,
    fits: &dyn Fn(&Value) -> bool,
    at: &str,
    notes: &mut Vec<String>,
) {
    let Some(cur) = doc.pointer(ptr).cloned() else {
        return;
    };
    match (&cur, old) {
        (Value::Object(cur), Value::Object(old)) => {
            // A tagged enum of another variant: its fields belong to that variant, so
            // none of them can be put onto this one.
            if cur.get("type").is_some() && cur.get("type") != old.get("type") {
                notes.push(format!(
                    "{}{} does not fit this version: kept {}",
                    label(at, ptr),
                    Value::Object(old.clone()),
                    Value::Object(cur.clone())
                ));
                return;
            }
            for (k, v) in old {
                let p = child(ptr, k);
                let prev = cur.get(k).cloned();
                set(doc, ptr, k, Some(v.clone()));
                if fits(doc) {
                    continue;
                }
                set(doc, ptr, k, prev.clone());
                if prev.is_none()
                    && let Some((nk, nv)) = moved(k, v)
                    && !old.contains_key(nk)
                {
                    let before = cur.get(nk).cloned();
                    set(doc, ptr, nk, Some(nv.clone()));
                    if fits(doc) {
                        continue;
                    }
                    set(doc, ptr, nk, before);
                }
                match prev {
                    Some(prev) if prev.is_object() || prev.is_array() => {
                        overlay(doc, &p, v, fits, at, notes);
                    }
                    Some(prev) => notes.push(format!(
                        "{}= {v} does not fit this version: kept {prev}",
                        label(at, &p)
                    )),
                    None => notes.push(format!(
                        "{}is not a setting of this version: dropped ({v})",
                        label(at, &p)
                    )),
                }
            }
            for (k, v) in cur {
                let moved_here = old
                    .iter()
                    .any(|(ok, ov)| moved(ok, ov).is_some_and(|(nk, _)| nk == k));
                if !old.contains_key(k) && !moved_here {
                    notes.push(format!(
                        "{}was not in the old session: {v} (this version's default)",
                        label(at, &child(ptr, k))
                    ));
                }
            }
        }
        (Value::Array(cur), Value::Array(old)) => {
            // Each old element onto this version's first element as its template.
            let Some(template) = cur.first() else {
                notes.push(format!(
                    "{}= {} does not fit this version: kept []",
                    label(at, ptr),
                    Value::Array(old.clone())
                ));
                return;
            };
            if let Some(slot) = doc.pointer_mut(ptr) {
                *slot = Value::Array(vec![template.clone(); old.len()]);
            }
            if !fits(doc) {
                if let Some(slot) = doc.pointer_mut(ptr) {
                    *slot = Value::Array(cur.clone());
                }
                notes.push(format!(
                    "{}= {} does not fit this version: kept {}",
                    label(at, ptr),
                    Value::Array(old.clone()),
                    Value::Array(cur.clone())
                ));
                return;
            }
            for (i, v) in old.iter().enumerate() {
                let p = format!("{ptr}/{i}");
                if let Some(slot) = doc.pointer_mut(&p) {
                    let prev = std::mem::replace(slot, v.clone());
                    if fits(doc) {
                        continue;
                    }
                    if let Some(slot) = doc.pointer_mut(&p) {
                        *slot = prev;
                    }
                }
                overlay(doc, &p, v, fits, at, notes);
            }
        }
        _ => notes.push(match transfer_resolution(ptr, &cur) {
            Some(now) => format!(
                "{}the transfer's resolution was not kept ({old} in the old session): now {now}",
                label(at, ptr)
            ),
            None => format!(
                "{}= {old} does not fit this version: kept {cur}",
                label(at, ptr)
            ),
        }),
    }
}

/// A transfer's resolution as an operator reads it, when `cur` at `ptr` is one: the old
/// session's value is quoted as found, never read as a grid, so the note says what it
/// became rather than leave the operator a tagged value.
fn transfer_resolution(ptr: &str, cur: &Value) -> Option<String> {
    if !ptr.ends_with("/resolution") {
        return None;
    }
    Some(match TransferResolution::deserialize(cur).ok()? {
        TransferResolution::Grid { grid } => {
            format!("1/{} oct", grid.ppo())
        }
        TransferResolution::Bins => "bins".into(),
    })
}

/// A cue of format 26 held one OSC message per state; this version holds an action (an OSC
/// message and DMX levels) per state. Every state that is an old message becomes an action
/// sending that message and holding no levels, wherever a `cue` sits in the config.
fn cue_messages_as_actions(v: &mut Value) {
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

/// Settings an earlier version kept under another key or shape, as this version has them.
/// Tried only where this version has no field of the old name.
fn moved(key: &str, v: &Value) -> Option<(&'static str, Value)> {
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

/// Sets (or with `None` removes) `key` of the object at `ptr`.
fn set(doc: &mut Value, ptr: &str, key: &str, v: Option<Value>) {
    if let Some(Value::Object(o)) = doc.pointer_mut(ptr) {
        match v {
            Some(v) => {
                o.insert(key.to_owned(), v);
            }
            None => {
                o.remove(key);
            }
        }
    }
}

/// The panes of a format-51 layout (`d`) in this version's shape: the display switches and
/// settings it did not keep at a new pane's (the reference harmonics on, a sweep's peaks
/// and min/max off, the display a pane starts with), and a spectrum
/// pane split over its spectrograph, a view this version has not, in the curve view, said
/// in a note. A layout of an older shape still lacks what it lacks and falls back as such.
fn panes_of_format_51(d: &mut Value, notes: &mut Vec<String>) {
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

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
