//! A rig settings file of the format version the hosts last ran, upgraded to the current one.
//!
//! Only the one previous version is read ([`PREVIOUS`]), through a typed copy of its shape:
//! a file of that version is either read whole and upgraded, or refused and left to be set
//! aside like any other version. The upgraded settings must read back through the current
//! reader ([`super::file::read`]) with nothing lost, as a file a person wrote must, and must
//! hold exactly the max level the old file held: a step that would change or drop it is
//! refused, so an upgrade can never start the generator louder (or quieter) than the operator
//! left it.

use std::net::SocketAddr;

use ac2_proto::model::{
    ArtnetFade, ArtnetTarget, ColourFamily, LevelsSettings, MeasConfig, OutputSetup, PaneLayout,
    RigPeer, SacnTarget, StreamConfig,
};
use ac2_proto::units::MeasId;
use serde::{Deserialize, Deserializer};

use super::file::{self, FORMAT, Read, VERSION};
use super::{RigMeter, RigSettings};

/// The one older format version this build upgrades: the one the hosts last ran.
pub(super) const PREVIOUS: u32 = 16;

// A bump of the format must decide here what it upgrades from: a new reader for the
// version it replaces, or none (and this file's reader deleted).
const _: () = assert!(VERSION == PREVIOUS + 1);

/// A field that must be present, `null` or not: serde reads a missing `Option` as `None`,
/// which for the max level would read a damaged file as one that never held a level.
fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    Option::deserialize(d)
}

/// Format version 16 as a 110 daemon wrote it: every key always written, none other.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct V16 {
    format: String,
    version: u32,
    #[serde(deserialize_with = "present")]
    ceiling_dbfs: Option<f64>,
    outputs: Vec<OutputSetup>,
    meters: Vec<V16Meter>,
    monitor_at_start: bool,
    #[serde(deserialize_with = "present")]
    monitor_stream: Option<StreamConfig>,
    #[serde(deserialize_with = "present")]
    osc_target: Option<SocketAddr>,
    #[serde(deserialize_with = "present")]
    artnet_target: Option<ArtnetTarget>,
    artnet_fade: ArtnetFade,
    #[serde(deserialize_with = "present")]
    sacn_target: Option<SacnTarget>,
    levels: LevelsSettings,
    peers: Vec<RigPeer>,
}

/// A version 16 rig meter: no shown-or-hidden choice yet.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct V16Meter {
    id: MeasId,
    config: MeasConfig,
    running: bool,
    #[serde(deserialize_with = "present")]
    colour: Option<ColourFamily>,
    #[serde(deserialize_with = "present")]
    layout: Option<PaneLayout>,
}

/// 16 → 17: every meter is shown, as version 16 kept no hidden meter (a hidden curve was
/// the app's own choice then).
fn v16_to_17(old: V16) -> RigSettings {
    let mut meters: Vec<RigMeter> = old
        .meters
        .into_iter()
        .map(|m| RigMeter {
            id: m.id,
            config: m.config,
            running: m.running,
            colour: m.colour,
            layout: m.layout,
            visible: true,
        })
        .collect();
    meters.sort_by_key(|m| m.id);
    RigSettings {
        ceiling_dbfs: old.ceiling_dbfs,
        outputs: old.outputs,
        meters,
        monitor_at_start: old.monitor_at_start,
        monitor_stream: old.monitor_stream,
        osc_target: old.osc_target,
        artnet_target: old.artnet_target,
        artnet_fade: old.artnet_fade,
        sacn_target: old.sacn_target,
        levels: old.levels,
        peers: old.peers,
    }
}

/// The settings of `text`, a rig settings file of format `version`, upgraded to the current
/// version. `None`: this build does not upgrade that version. `Err`: it does, but this file
/// cannot be (the reason, in plain words).
pub(super) fn upgrade(version: u32, text: &[u8]) -> Option<Result<RigSettings, String>> {
    (version == PREVIOUS).then(|| checked(text, v16_to_17))
}

/// Only the max level, read on its own: what the upgraded file is held to, read apart from
/// the typed shape the step works on so that a mistake there cannot also hide here.
#[derive(Deserialize)]
struct Level {
    #[serde(deserialize_with = "present")]
    ceiling_dbfs: Option<f64>,
}

/// `text` read as version 16, upgraded by `step`, and checked: the result reads back
/// through the current reader with nothing lost and holds the max level `text` holds.
fn checked(text: &[u8], step: impl FnOnce(V16) -> RigSettings) -> Result<RigSettings, String> {
    let old: V16 = serde_json::from_slice(text).map_err(|e| e.to_string())?;
    if old.format != FORMAT || old.version != PREVIOUS {
        return Err(format!(
            "not a version {PREVIOUS} rig settings file ({} {})",
            old.format, old.version
        ));
    }
    let before = serde_json::from_slice::<Level>(text)
        .map_err(|e| e.to_string())?
        .ceiling_dbfs;
    let mut ids: Vec<MeasId> = old.meters.iter().map(|m| m.id).collect();
    ids.sort();
    let new = step(old);
    let bytes = file::write(&new).map_err(|e| e.to_string())?;
    let (sections, lost) = match file::read(&bytes)? {
        Read::File { sections, lost } => (*sections, lost),
        Read::OtherVersion(v) => return Err(format!("the upgrade wrote version {v}")),
    };
    if !lost.is_empty() {
        return Err(format!(
            "the upgraded file would not read whole: {}",
            lost.join("; ")
        ));
    }
    let after = sections.ceiling_dbfs.flatten();
    if before.map(f64::to_bits) != after.map(f64::to_bits) {
        return Err(format!(
            "the upgrade would change the system max level ({} → {})",
            level(before),
            level(after)
        ));
    }
    if new.meters.iter().map(|m| m.id).ne(ids.iter().copied()) {
        return Err("the upgrade would not keep every rig meter".into());
    }
    let read_back = sections.settings();
    if read_back != new {
        return Err("the upgraded settings do not read back as written".into());
    }
    Ok(read_back)
}

fn level(l: Option<f64>) -> String {
    l.map_or_else(|| "none".into(), |l| format!("{l} dBFS"))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use serde_json::{Value, json};

    /// The converter's current sample (`samples/new`, written as the 111 daemon writes it)
    /// with its meters back in the version 16 shape: the one step between them.
    fn v16_sample() -> (Value, Vec<u8>) {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tools/proto-next/samples/new/rig.json"
        );
        let new: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let mut old = new.clone();
        old["version"] = json!(16);
        for m in old["meters"].as_array_mut().unwrap() {
            m.as_object_mut().unwrap().remove("visible").unwrap();
        }
        (new, serde_json::to_vec_pretty(&old).unwrap())
    }

    #[test]
    fn version_16_upgrades_to_the_current_sample() {
        let (new, old) = v16_sample();
        let s = upgrade(16, &old).unwrap().unwrap();
        assert_eq!(s.ceiling_dbfs, Some(-30.0));
        assert!(!s.meters.is_empty());
        assert!(s.meters.iter().all(|m| m.visible));
        // Everything else is what the converter's file for the same rig reads as.
        let Ok(Read::File { sections, lost }) = file::read(&serde_json::to_vec(&new).unwrap())
        else {
            panic!("the current sample reads")
        };
        assert!(lost.is_empty(), "{lost:?}");
        assert_eq!(s, sections.settings());
    }

    #[test]
    fn only_the_previous_version_is_upgraded() {
        let (_, old) = v16_sample();
        for v in [1, 15, VERSION, VERSION + 1] {
            assert!(upgrade(v, &old).is_none(), "version {v}");
        }
    }

    #[test]
    fn a_damaged_file_is_refused() {
        let (_, old) = v16_sample();
        let mut v: Value = serde_json::from_slice(&old).unwrap();
        let edit = |f: &dyn Fn(&mut Value)| {
            let mut v = v.clone();
            f(&mut v);
            serde_json::to_vec(&v).unwrap()
        };
        let cases = [
            edit(&|v| drop(v.as_object_mut().unwrap().remove("ceiling_dbfs"))),
            edit(&|v| v["ceiling_dbfs"] = json!(6.0)),
            edit(&|v| v["meters"] = json!("garbage")),
            edit(&|v| v["meters"][0]["visible"] = json!(false)),
            edit(&|v| drop(v["meters"][0].as_object_mut().unwrap().remove("colour"))),
            edit(&|v| v["extra"] = json!(1)),
            edit(&|v| v["outputs"] = json!([{ "channel": 0, "label": null }])),
        ];
        for (i, text) in cases.iter().enumerate() {
            assert!(upgrade(16, text).unwrap().is_err(), "case {i}");
        }
        v["ceiling_dbfs"] = Value::Null;
        let none = upgrade(16, &serde_json::to_vec(&v).unwrap()).unwrap();
        assert_eq!(none.unwrap().ceiling_dbfs, None, "no level stays none");
    }

    #[test]
    fn a_step_that_changes_the_max_level_or_drops_a_meter_is_refused() {
        let (_, old) = v16_sample();
        for wrong in [Some(-29.0), Some(0.0), None] {
            let e = checked(&old, |o| RigSettings {
                ceiling_dbfs: wrong,
                ..v16_to_17(o)
            })
            .unwrap_err();
            assert!(e.contains("max level"), "{e}");
        }
        let e = checked(&old, |o| RigSettings {
            meters: Vec::new(),
            ..v16_to_17(o)
        })
        .unwrap_err();
        assert!(e.contains("rig meter"), "{e}");
    }

    /// At the store: the original kept beside the file under a name no earlier file holds,
    /// the file written in the current version, and a second start reading it as it is.
    #[test]
    fn the_store_keeps_the_original_and_writes_the_upgrade_once() {
        use super::super::RigStore;
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("rig.json");
        let (_, old) = v16_sample();
        std::fs::write(&p, &old).unwrap();
        // A version 16 file set aside by an earlier build stays as it was.
        std::fs::write(dir.path().join("rig.json.v16"), b"earlier").unwrap();
        let (mut store, s) = RigStore::open(&p);
        assert!(store.take_damage().is_none());
        assert_eq!(s.ceiling_dbfs, Some(-30.0));
        assert_eq!(store.stored_ceiling(), Some(-30.0));
        assert_eq!(
            std::fs::read(dir.path().join("rig.json.v16")).unwrap(),
            b"earlier"
        );
        let kept: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n.starts_with("rig.json.v16-"))
            .collect();
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert_eq!(std::fs::read(dir.path().join(&kept[0])).unwrap(), old);
        let written = std::fs::read(&p).unwrap();
        assert!(matches!(file::read(&written), Ok(Read::File { lost, .. }) if lost.is_empty()));

        let (mut again, s2) = RigStore::open(&p);
        assert!(again.take_damage().is_none());
        assert_eq!(s2, s);
        assert_eq!(std::fs::read(&p).unwrap(), written);
    }
}
