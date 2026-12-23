//! The rig settings file's shape, and reading it section by section.
//!
//! Each top-level key is a section read on its own: one that cannot be read (a type this
//! build changed, a value a person edited wrong) costs that section only, never the
//! max level, the outputs, the monitor, the stream to resume or the cues beside it. The rig
//! meters are read one by one, and within a meter its display choices (colour, layout,
//! shown or hidden) on their own: a meter that has lost its colour still watches its limit.
//!
//! A rig meter is kept as [`RigMeter`], what the operator set for it, not as a session
//! measurement: a field a session measurement gains (compare picks, display offsets, the
//! transfer delay) never changes this file. A change to [`RigMeter`] or to a section's
//! shape bumps [`VERSION`]; a file of any other version is not read here (the previous one
//! is upgraded first, [`super::upgrade`]).

use std::net::SocketAddr;

use ac2_proto::model::{
    ArtnetFade, ArtnetTarget, ColourFamily, LevelsSettings, MeasConfig, MeasKind, MeasScope,
    OutputSetup, PaneLayout, RigPeer, SacnTarget, StreamConfig,
};
use ac2_proto::units::MeasId;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use super::{RigMeter, RigSettings};

pub(super) const FORMAT: &str = "ac2-rig-settings";
pub(crate) const VERSION: u32 = 22;

/// The file as written: every section always present (`null` for none), so that a key
/// missing on read is damage, not a default.
#[derive(Serialize)]
struct Out<'a> {
    format: &'static str,
    version: u32,
    max_level_dbfs: Option<f64>,
    max_level_by: Option<&'a str>,
    outputs: &'a [OutputSetup],
    meters: &'a [RigMeter],
    monitor_at_start: bool,
    monitor_stream: Option<&'a StreamConfig>,
    resume_at_start: bool,
    resume_stream: Option<&'a StreamConfig>,
    osc_target: Option<SocketAddr>,
    artnet_target: Option<ArtnetTarget>,
    artnet_fade: ArtnetFade,
    sacn_target: Option<SacnTarget>,
    levels: LevelsSettings,
    peers: &'a [RigPeer],
}

/// `s` as the file's bytes.
pub(super) fn write(s: &RigSettings) -> serde_json::Result<Vec<u8>> {
    serde_json::to_vec_pretty(&Out {
        format: FORMAT,
        version: VERSION,
        max_level_dbfs: s.max_level_dbfs,
        max_level_by: s.max_level_by.as_deref(),
        outputs: &s.outputs,
        meters: &s.meters,
        monitor_at_start: s.monitor_at_start,
        monitor_stream: s.monitor_stream.as_ref(),
        resume_at_start: s.resume_at_start,
        resume_stream: s.resume_stream.as_ref(),
        osc_target: s.osc_target,
        artnet_target: s.artnet_target,
        artnet_fade: s.artnet_fade,
        sacn_target: s.sacn_target,
        levels: s.levels,
        peers: &s.peers,
    })
}

/// The sections of a file; `None`: that section was not read.
#[derive(Debug, Default)]
pub(super) struct Sections {
    pub(super) max_level_dbfs: Option<Option<f64>>,
    pub(super) max_level_by: Option<Option<String>>,
    pub(super) outputs: Option<Vec<OutputSetup>>,
    pub(super) meters: Option<Vec<RigMeter>>,
    pub(super) monitor_at_start: Option<bool>,
    pub(super) monitor_stream: Option<Option<StreamConfig>>,
    pub(super) resume_at_start: Option<bool>,
    pub(super) resume_stream: Option<Option<StreamConfig>>,
    pub(super) osc_target: Option<Option<SocketAddr>>,
    pub(super) artnet_target: Option<Option<ArtnetTarget>>,
    pub(super) artnet_fade: Option<ArtnetFade>,
    pub(super) sacn_target: Option<Option<SacnTarget>>,
    pub(super) levels: Option<LevelsSettings>,
    pub(super) peers: Option<Vec<RigPeer>>,
}

impl Sections {
    /// Each section not read taken from `other`; who set the max level goes with the level,
    /// so a level from `other` is never `self`'s name's.
    pub(super) fn or(self, other: Self) -> Self {
        Self {
            max_level_by: if self.max_level_dbfs.is_some() {
                self.max_level_by.or(other.max_level_by)
            } else {
                other.max_level_by
            },
            max_level_dbfs: self.max_level_dbfs.or(other.max_level_dbfs),
            outputs: self.outputs.or(other.outputs),
            meters: self.meters.or(other.meters),
            monitor_at_start: self.monitor_at_start.or(other.monitor_at_start),
            monitor_stream: self.monitor_stream.or(other.monitor_stream),
            resume_at_start: self.resume_at_start.or(other.resume_at_start),
            resume_stream: self.resume_stream.or(other.resume_stream),
            osc_target: self.osc_target.or(other.osc_target),
            artnet_target: self.artnet_target.or(other.artnet_target),
            artnet_fade: self.artnet_fade.or(other.artnet_fade),
            sacn_target: self.sacn_target.or(other.sacn_target),
            levels: self.levels.or(other.levels),
            peers: self.peers.or(other.peers),
        }
    }

    /// The names of the sections not read.
    pub(super) fn unread(&self) -> Vec<&'static str> {
        [
            ("max_level_dbfs", self.max_level_dbfs.is_none()),
            ("max_level_by", self.max_level_by.is_none()),
            ("outputs", self.outputs.is_none()),
            ("meters", self.meters.is_none()),
            ("monitor_at_start", self.monitor_at_start.is_none()),
            ("monitor_stream", self.monitor_stream.is_none()),
            ("resume_at_start", self.resume_at_start.is_none()),
            ("resume_stream", self.resume_stream.is_none()),
            ("osc_target", self.osc_target.is_none()),
            ("artnet_target", self.artnet_target.is_none()),
            ("artnet_fade", self.artnet_fade.is_none()),
            ("sacn_target", self.sacn_target.is_none()),
            ("levels", self.levels.is_none()),
            ("peers", self.peers.is_none()),
        ]
        .into_iter()
        .filter_map(|(k, unread)| unread.then_some(k))
        .collect()
    }

    /// The settings: each section not read as if it had never been set. An unread
    /// `max_level_dbfs` is `None`, which starts the generator quiet
    /// ([`super::start_level`]): the same as a missing or damaged file.
    pub(super) fn settings(self) -> RigSettings {
        RigSettings {
            max_level_dbfs: self.max_level_dbfs.flatten(),
            max_level_by: self.max_level_by.flatten(),
            outputs: self.outputs.unwrap_or_default(),
            meters: self.meters.unwrap_or_default(),
            monitor_at_start: self.monitor_at_start.unwrap_or_default(),
            monitor_stream: self.monitor_stream.flatten(),
            resume_at_start: self.resume_at_start.unwrap_or_default(),
            resume_stream: self.resume_stream.flatten(),
            osc_target: self.osc_target.flatten(),
            artnet_target: self.artnet_target.flatten(),
            artnet_fade: self.artnet_fade.unwrap_or_default(),
            sacn_target: self.sacn_target.flatten(),
            levels: self.levels.unwrap_or_default(),
            peers: self.peers.unwrap_or_default(),
        }
    }
}

/// What a rig settings file holds.
#[derive(Debug)]
pub(super) enum Read {
    /// A file of the version this ac2d reads: the sections read, and what could not be read
    /// (each entry names its section).
    File {
        sections: Box<Sections>,
        lost: Vec<String>,
    },
    /// A rig settings file of a version this ac2d does not read (an older or newer build's).
    OtherVersion(u32),
}

/// Reads `text`. `Err`: not a rig settings file at all (torn, garbage, another format).
pub(super) fn read(text: &[u8]) -> Result<Read, String> {
    let mut obj = match serde_json::from_slice::<Value>(text).map_err(|e| e.to_string())? {
        Value::Object(o) => o,
        _ => return Err("not a JSON object".into()),
    };
    match obj.remove("format") {
        Some(Value::String(f)) if f == FORMAT => {}
        other => return Err(format!("not a rig settings file (format {other:?})")),
    }
    let version = obj
        .remove("version")
        .and_then(|v| v.as_u64())
        .and_then(|v| u32::try_from(v).ok())
        .ok_or("no format version")?;
    if version != VERSION {
        return Ok(Read::OtherVersion(version));
    }
    let mut r = Reader {
        obj,
        lost: Vec::new(),
    };
    let sections = Sections {
        max_level_dbfs: r.section("max_level_dbfs", check_level),
        max_level_by: r.section("max_level_by", check_by),
        outputs: r.section("outputs", |o: &Vec<OutputSetup>| check_outputs(o)),
        meters: r.meters(),
        monitor_at_start: r.section("monitor_at_start", |_| Ok(())),
        monitor_stream: r.section("monitor_stream", check_stream),
        resume_at_start: r.section("resume_at_start", |_| Ok(())),
        resume_stream: r.section("resume_stream", check_stream),
        osc_target: r.section("osc_target", check_osc),
        artnet_target: r.section("artnet_target", |t: &Option<ArtnetTarget>| {
            t.map_or(Ok(()), |t| {
                crate::control::check_artnet_addr(t.addr).map_err(|e| e.to_string())
            })
        }),
        artnet_fade: r.section("artnet_fade", |_| Ok(())),
        sacn_target: r.section("sacn_target", |t: &Option<SacnTarget>| {
            t.as_ref().map_or(Ok(()), crate::control::check_sacn_target)
        }),
        levels: r.section("levels", |l: &LevelsSettings| l.check()),
        peers: r.section("peers", |p: &Vec<RigPeer>| crate::control::check_peers(p)),
    };
    let mut lost = r.lost;
    lost.extend(
        r.obj
            .keys()
            .map(|k| format!("{k}: not a rig setting this ac2d knows")),
    );
    Ok(Read::File {
        sections: Box::new(sections),
        lost,
    })
}

struct Reader {
    obj: Map<String, Value>,
    lost: Vec<String>,
}

impl Reader {
    /// The section `key`, read and checked; `None` (and the reason noted) when it cannot be.
    fn section<T: DeserializeOwned>(
        &mut self,
        key: &'static str,
        check: impl FnOnce(&T) -> Result<(), String>,
    ) -> Option<T> {
        field(&mut self.obj, key)
            .and_then(|t| check(&t).map(|()| t).map_err(|e| format!("{key}: {e}")))
            .map_err(|e| self.lost.push(e))
            .ok()
    }

    /// The rig meters, each read on its own: one that cannot be read is left out, noted.
    fn meters(&mut self) -> Option<Vec<RigMeter>> {
        let list: Vec<Value> = self.section("meters", |_| Ok(()))?;
        let mut out: Vec<RigMeter> = Vec::new();
        for v in list {
            match meter(v, &out) {
                Ok((m, notes)) => {
                    self.lost.extend(
                        notes
                            .into_iter()
                            .map(|n| format!("meters: meter {}: {n}", m.id)),
                    );
                    out.push(m);
                }
                Err(e) => self.lost.push(format!("meters: {e}")),
            }
        }
        out.sort_by_key(|m| m.id);
        Some(out)
    }
}

/// One rig meter, checked as the commands check it (a meter they would refuse never runs
/// from a file a person edited), and what of it could not be read.
fn meter(v: Value, kept: &[RigMeter]) -> Result<(RigMeter, Vec<String>), String> {
    let Value::Object(mut o) = v else {
        return Err("a meter that is not a JSON object".into());
    };
    let id: MeasId = field(&mut o, "id").map_err(|e| format!("a meter without an id ({e})"))?;
    let err = |e: String| format!("meter {id}: {e}");
    let config: MeasConfig = field(&mut o, "config").map_err(err)?;
    let running: bool = field(&mut o, "running").map_err(err)?;
    if kept.iter().any(|m| m.id == id) {
        return Err(err("listed twice".into()));
    }
    if config.scope != MeasScope::Rig || !matches!(config.kind, MeasKind::Spl { .. }) {
        return Err(err("not a rig SPL meter".into()));
    }
    crate::control::validate_meas(&config).map_err(|e| err(e.msg))?;
    // Display choices: without them the meter still meters, so only they are lost.
    let mut notes = Vec::new();
    let colour = field::<Option<ColourFamily>>(&mut o, "colour")
        .and_then(|c| match c {
            Some(c) if !c.is_valid() => Err(format!("colour: {c:?} is not a colour family")),
            c => Ok(c),
        })
        .unwrap_or_else(|e| {
            notes.push(e);
            None
        });
    let layout = field::<Option<PaneLayout>>(&mut o, "layout")
        .and_then(|l| match l {
            Some(l) => l
                .check()
                .map(|()| Some(l))
                .map_err(|e| format!("layout: {e}")),
            None => Ok(None),
        })
        .unwrap_or_else(|e| {
            notes.push(e);
            None
        });
    // Shown or hidden is a display choice like colour and layout: missing or malformed in
    // a file of this version it is damage, noted, but it costs only itself, as a meter
    // that measures beats a standalone meter that refuses to start over one cosmetic field.
    // Such a meter is shown: a level missing from the wall reads as a meter not working.
    let visible = field::<bool>(&mut o, "visible").unwrap_or_else(|e| {
        notes.push(e);
        true
    });
    notes.extend(
        o.keys()
            .map(|k| format!("{k}: not a rig meter setting this ac2d knows")),
    );
    Ok((
        RigMeter {
            id,
            config,
            running,
            colour,
            layout,
            visible,
        },
        notes,
    ))
}

/// `key` of `o`, taken out and read; the error names it.
fn field<T: DeserializeOwned>(o: &mut Map<String, Value>, key: &str) -> Result<T, String> {
    let v = o.remove(key).ok_or_else(|| format!("{key}: missing"))?;
    serde_json::from_value(v).map_err(|e| format!("{key}: {e}"))
}

fn check_stream(s: &Option<StreamConfig>) -> Result<(), String> {
    s.as_ref()
        .map_or(Ok(()), |c| crate::stream::validate(c).map_err(|e| e.msg))
}

pub(super) fn check_level(c: &Option<f64>) -> Result<(), String> {
    match c {
        Some(c) if !(c.is_finite() && *c <= 0.0) => {
            Err(format!("{c} is not a level at or below 0 dBFS"))
        }
        _ => Ok(()),
    }
}

/// A name as the daemon writes it: one short line.
fn check_by(by: &Option<String>) -> Result<(), String> {
    match by {
        Some(n) if n.is_empty() || n.chars().count() > 256 || n.chars().any(char::is_control) => {
            Err("not a name".into())
        }
        _ => Ok(()),
    }
}

fn check_osc(a: &Option<SocketAddr>) -> Result<(), String> {
    match a {
        Some(a) if a.ip().is_unspecified() || a.port() == 0 => {
            Err(format!("{a} is not an address to send to"))
        }
        _ => Ok(()),
    }
}

fn check_outputs(outputs: &[OutputSetup]) -> Result<(), String> {
    for (i, o) in outputs.iter().enumerate() {
        if outputs[..i].iter().any(|x| x.channel == o.channel) {
            return Err(format!("output {} is listed twice", o.channel + 1));
        }
        match &o.label {
            Some(l) => ac2_proto::model::check_output_label(l)
                .map_err(|e| format!("output {}: {e}", o.channel + 1))?,
            None => return Err(format!("output {} has no label", o.channel + 1)),
        }
    }
    Ok(())
}
