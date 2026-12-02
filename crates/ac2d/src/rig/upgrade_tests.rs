#![allow(clippy::unwrap_used)]

use super::super::{OutputsReach, RigMeter, RigSettings, RigStore, start_ceiling};
use super::*;
use ac2_proto::model::{Cue, CueAction, MeasKind, StateFile, parse_dmx_list};
use serde_json::json;

/// A version 16 file as the converter's sample of that version was checked in
/// (`git show 16489627:tools/proto-next/samples/new/rig.json`).
fn fixture() -> Value {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/rig-v16.json");
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

/// The fixture with every section the sample leaves empty filled in: cue targets, a second
/// label, a meter cue and a second meter.
fn full() -> Value {
    let mut v = fixture();
    v["osc_target"] = json!("127.0.0.1:9000");
    v["artnet_target"] = json!({ "addr": "127.0.0.1:6454", "universe": 0 });
    v["sacn_target"] = json!({
        "dest": { "type": "unicast", "addr": "127.0.0.1" },
        "universe": 1,
        "priority": 100
    });
    v["outputs"]
        .as_array_mut()
        .unwrap()
        .push(json!({ "channel": 3, "label": "Sub" }));
    let cue = Cue {
        ok: Some(CueAction {
            osc: None,
            dmx: parse_dmx_list("1=0").unwrap(),
        }),
        near: None,
        over: Some(CueAction {
            osc: None,
            dmx: parse_dmx_list("1=255").unwrap(),
        }),
        fault: None,
    };
    v["meters"][0]["config"]["kind"]["config"]["cue"] = serde_json::to_value(cue).unwrap();
    let mut second = v["meters"][0].clone();
    second["id"] = json!(2);
    second["config"]["name"] = json!("FOH");
    second["layout"] = Value::Null;
    v["meters"].as_array_mut().unwrap().push(second);
    v
}

fn bytes(v: &Value) -> Vec<u8> {
    serde_json::to_vec_pretty(v).unwrap()
}

/// What each section of `old` holds, read as its type: what the upgrade must carry over.
fn expected(old: &Value) -> RigSettings {
    fn f<T: serde::de::DeserializeOwned>(v: &Value) -> T {
        serde_json::from_value(v.clone()).unwrap()
    }
    let mut meters: Vec<RigMeter> = old["meters"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| RigMeter {
            id: f(&m["id"]),
            config: f(&m["config"]),
            running: f(&m["running"]),
            colour: f(&m["colour"]),
            layout: f(&m["layout"]),
            visible: true,
        })
        .collect();
    meters.sort_by_key(|m| m.id);
    RigSettings {
        ceiling_dbfs: f(&old["ceiling_dbfs"]),
        outputs: f(&old["outputs"]),
        meters,
        monitor_at_start: f(&old["monitor_at_start"]),
        monitor_stream: f(&old["monitor_stream"]),
        osc_target: f(&old["osc_target"]),
        artnet_target: f(&old["artnet_target"]),
        artnet_fade: f(&old["artnet_fade"]),
        sacn_target: f(&old["sacn_target"]),
        levels: f(&old["levels"]),
        peers: f(&old["peers"]),
    }
}

fn upgraded(text: &[u8]) -> (RigSettings, Vec<String>) {
    let u = upgrade(PREVIOUS, text).unwrap().unwrap();
    (u.sections.settings(), u.lost)
}

#[test]
fn the_version_16_sample_comes_over_whole() {
    for old in [fixture(), full()] {
        let (s, lost) = upgraded(&bytes(&old));
        assert!(lost.is_empty(), "{lost:?}");
        assert_eq!(s, expected(&old));
        assert_eq!(s.ceiling_dbfs, Some(-30.0));
        assert!(s.monitor_at_start && s.monitor_stream.is_some());
        assert_eq!(s.outputs[0].label.as_deref(), Some("Main L"));
        assert_eq!(s.peers[0].name, "rig-b");
        let m = &s.meters[0];
        assert!(m.visible && m.running && m.layout.is_some());
        let MeasKind::Spl { config } = &m.config.kind else {
            panic!("{m:?}")
        };
        let bands = config.bands.as_ref().unwrap();
        assert!(bands.windows.iter().all(|w| w.limit.is_some()));
        assert!(!bands.windows.is_empty() && bands.transfer.is_some());
    }
    let (s, _) = upgraded(&bytes(&full()));
    assert_eq!(s.meters.len(), 2);
    assert!(s.osc_target.is_some() && s.artnet_target.is_some() && s.sacn_target.is_some());
    assert_eq!(s.outputs.len(), 2);
    let MeasKind::Spl { config } = &s.meters[0].config.kind else {
        unreachable!()
    };
    assert!(config.cue.is_some());
}

/// A paired measurement time is a u64: the daemon writes it as a decimal string, the
/// converter as a JSON number; both come over the same.
#[test]
fn measured_at_in_either_spelling() {
    let at = |v: Value| {
        let mut f = fixture();
        f["meters"][0]["config"]["kind"]["config"]["bands"]["transfer"]["measured_at"] = v;
        upgraded(&bytes(&f))
    };
    let (number, lost_n) = at(json!(1_789_500_000_000_000_000_u64));
    let (string, lost_s) = at(json!("1789500000000000000"));
    assert!(
        lost_n.is_empty() && lost_s.is_empty(),
        "{lost_n:?} {lost_s:?}"
    );
    assert_eq!(number, string);
}

#[test]
fn only_the_previous_version_is_upgraded() {
    let text = bytes(&fixture());
    for v in [1, PREVIOUS - 1, VERSION, VERSION + 1] {
        assert!(upgrade(v, &text).is_none(), "version {v}");
    }
}

/// Damage in an upgraded file costs what it costs in a current one: the item, noted.
#[test]
fn one_bad_meter_costs_only_itself() {
    let mut old = full();
    old["meters"][1]["config"] = json!("garbage");
    let (s, lost) = upgraded(&bytes(&old));
    assert_eq!(lost.len(), 1, "{lost:?}");
    assert!(lost[0].starts_with("meters:"), "{lost:?}");
    assert_eq!(s.meters.len(), 1);
    let mut want = expected(&full());
    want.meters.truncate(1);
    assert_eq!(s, want);
}

/// A step that would change or lose a good max level is refused, and the refusal carries
/// no more than the old level (or the quiet start) into the start.
#[test]
fn a_step_that_changes_the_level_is_refused() {
    fn lose(d: &mut Map<String, Value>) {
        v16_to_17(d);
        d.remove("ceiling_dbfs");
    }
    fn raise(d: &mut Map<String, Value>) {
        v16_to_17(d);
        d.insert("ceiling_dbfs".into(), json!(-1.0));
    }
    fn clear(d: &mut Map<String, Value>) {
        v16_to_17(d);
        d.insert("ceiling_dbfs".into(), Value::Null);
    }
    for (held, carry) in [(-60.0, -60.0), (-30.0, UNSTORED_START_DBFS)] {
        let mut old = fixture();
        old["ceiling_dbfs"] = json!(held);
        let text = bytes(&old);
        for step in [lose as fn(&mut Map<String, Value>), raise, clear] {
            let r = upgrade_with(&text, step).unwrap_err();
            assert!(r.reason.contains("max level"), "{}", r.reason);
            assert_eq!(r.carry, Some(carry));
        }
    }
    // A damaged level in the old file is damage, as in a current file.
    let mut old = fixture();
    old["ceiling_dbfs"] = json!(6.0);
    let (s, lost) = upgraded(&bytes(&old));
    assert_eq!(s.ceiling_dbfs, None);
    assert!(lost[0].starts_with("ceiling_dbfs:"), "{lost:?}");
}

fn names(dir: &Path, prefix: &str) -> Vec<String> {
    let mut n: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.starts_with(prefix))
        .collect();
    n.sort();
    n
}

#[test]
fn the_store_keeps_the_original_and_upgrades_once() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("rig.json");
    let old = bytes(&full());
    std::fs::write(&p, &old).unwrap();
    let (mut store, s) = RigStore::open(&p);
    assert!(store.take_damage().is_none());
    assert!(store.check().is_ok());
    assert_eq!(s, expected(&full()));
    assert_eq!(store.stored_ceiling(), Some(-30.0));
    assert_eq!(std::fs::read(dir.path().join("rig.json.v16")).unwrap(), old);
    let written = std::fs::read(&p).unwrap();
    assert!(matches!(file::read(&written), Ok(Read::File { lost, .. }) if lost.is_empty()));

    let (mut again, s2) = RigStore::open(&p);
    assert!(again.take_damage().is_none());
    assert_eq!(s2, s);
    assert_eq!(std::fs::read(&p).unwrap(), written);
    assert_eq!(names(dir.path(), "rig.json.v"), ["rig.json.v16"]);
}

#[test]
fn a_bad_meter_in_the_store_is_reported_as_damage() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("rig.json");
    let mut old = full();
    old["meters"][1]["config"] = json!("garbage");
    std::fs::write(&p, bytes(&old)).unwrap();
    let (mut store, s) = RigStore::open(&p);
    let d = store.take_damage().unwrap();
    assert_eq!(d.kind, StateFile::RigSettings);
    assert!(d.reason.contains("meters:"), "{}", d.reason);
    assert_eq!(s.meters.len(), 1);
    assert_eq!(s.ceiling_dbfs, Some(-30.0));
    assert_eq!(s.outputs.len(), 2);
    assert!(s.artnet_target.is_some() && !s.peers.is_empty());
    assert_eq!(
        std::fs::read(dir.path().join("rig.json.v16")).unwrap(),
        bytes(&old)
    );
    let Ok(Read::File { sections, lost }) = file::read(&std::fs::read(&p).unwrap()) else {
        panic!("written as a current file")
    };
    assert!(lost.is_empty());
    assert_eq!(sections.settings(), s);
}

/// Running as a user the directory's mode binds (not root).
fn read_only(dir: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    std::fs::write(dir.join("probe"), b"").is_err()
}

fn writable(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
#[test]
fn an_original_that_cannot_be_kept_leaves_the_file_and_the_upgrade_in_force() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("rig.json");
    let old = bytes(&full());
    std::fs::write(&p, &old).unwrap();
    if !read_only(dir.path()) {
        writable(dir.path());
        return;
    }
    let (store, s) = RigStore::open(&p);
    writable(dir.path());
    assert_eq!(s, expected(&full()));
    assert!(
        store.check().is_err(),
        "read-only: a write would lose the original"
    );
    assert_eq!(std::fs::read(&p).unwrap(), old);
    assert!(names(dir.path(), "rig.json.").is_empty());
}

/// A start cut (or failing) between keeping the original and writing the upgrade: the
/// file stays version 16 and the upgrade is in force; the next start upgrades it again
/// and keeps the copy already there instead of adding another.
#[test]
fn a_write_that_fails_after_the_copy_upgrades_again_without_a_second_copy() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("rig.json");
    let old = bytes(&full());
    std::fs::write(&p, &old).unwrap();
    // The previous copy's name taken by a directory: the write cannot keep it, so fails.
    let prev = dir.path().join("rig.json.prev");
    std::fs::create_dir(&prev).unwrap();
    std::fs::write(prev.join("x"), b"").unwrap();
    let (store, s) = RigStore::open(&p);
    assert_eq!(s, expected(&full()));
    assert!(store.check().is_ok());
    assert_eq!(std::fs::read(&p).unwrap(), old);
    assert_eq!(std::fs::read(dir.path().join("rig.json.v16")).unwrap(), old);

    std::fs::remove_dir_all(&prev).unwrap();
    let (store, s2) = RigStore::open(&p);
    assert_eq!(s2, s);
    assert_eq!(store.stored_ceiling(), Some(-30.0));
    assert!(matches!(
        file::read(&std::fs::read(&p).unwrap()),
        Ok(Read::File { .. })
    ));
    assert_eq!(names(dir.path(), "rig.json.v"), ["rig.json.v16"]);
}

#[test]
fn a_kept_name_already_taken_is_never_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("rig.json");
    std::fs::write(dir.path().join("rig.json.v16"), b"a").unwrap();
    std::fs::write(dir.path().join("rig.json.v16-100"), b"b").unwrap();
    let to = keep_original(&p, 16, b"c", 100).unwrap();
    assert_eq!(to, dir.path().join("rig.json.v16-100-2"));
    assert_eq!(std::fs::read(&to).unwrap(), b"c");
    assert_eq!(
        std::fs::read(dir.path().join("rig.json.v16")).unwrap(),
        b"a"
    );
    assert_eq!(
        std::fs::read(dir.path().join("rig.json.v16-100")).unwrap(),
        b"b"
    );
    // The same bytes again: the copy there is kept, nothing added.
    assert_eq!(
        keep_original(&p, 16, b"b", 200).unwrap(),
        dir.path().join("rig.json.v16-100")
    );
    assert_eq!(names(dir.path(), "rig.json.v16").len(), 3);
}

/// A refused upgrade sets the file aside, as before, but the level it held still bounds
/// the start: never above it, never above the quiet start.
#[test]
fn a_refused_file_never_starts_above_its_level() {
    fn raises(v: u32, text: &[u8]) -> Option<Result<Upgraded, Refused>> {
        (v == PREVIOUS).then(|| {
            upgrade_with(text, |d| {
                v16_to_17(d);
                d.insert("ceiling_dbfs".into(), json!(0.0));
            })
        })
    }
    for (held, carry) in [(-60.0, -60.0), (-30.0, UNSTORED_START_DBFS)] {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("rig.json");
        let mut old = full();
        old["ceiling_dbfs"] = json!(held);
        std::fs::write(&p, bytes(&old)).unwrap();
        let (mut store, s) = RigStore::open_with(&p, raises);
        assert!(store.take_damage().is_none());
        assert_eq!(s.ceiling_dbfs, Some(carry));
        assert!(s.meters.is_empty() && s.outputs.is_empty());
        assert!(!p.exists());
        assert_eq!(
            std::fs::read(dir.path().join("rig.json.v16")).unwrap(),
            bytes(&old)
        );
        for reach in [OutputsReach::Loudspeakers, OutputsReach::Nothing] {
            assert_eq!(start_ceiling(s.ceiling_dbfs, 0.0, reach), carry);
        }
    }
}

/// A torn file whose previous copy is version 16: the copy is upgraded and read.
#[test]
fn a_version_16_previous_copy_is_read() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("rig.json");
    std::fs::write(&p, b"{\"format\":\"ac2-rig-se").unwrap();
    std::fs::write(dir.path().join("rig.json.prev"), bytes(&full())).unwrap();
    let (mut store, s) = RigStore::open(&p);
    assert!(store.take_damage().is_some());
    assert_eq!(s, expected(&full()));
}
