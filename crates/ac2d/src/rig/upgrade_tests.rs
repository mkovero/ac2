#![allow(clippy::unwrap_used)]

use std::path::PathBuf;

use super::super::keep::keep_original;
use super::super::{OutputsReach, RigMeter, start_level};
use super::*;
use ac2_proto::model::{Cue, CueAction, MeasKind, StateFile, parse_dmx_list};
use serde_json::json;

/// A version 21 file, as a version 21 daemon wrote it: a rig meter with bands, cues, a
/// layout and a stimulus on two outputs, a label, a paired rig, and the monitor at start on
/// with a stream recorded.
fn fixture() -> Value {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/rig-v21.json");
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

/// The fixture with every section the sample leaves empty filled in: cue targets, a second
/// label, a meter cue, a second meter (without a stimulus) and a stream to resume.
fn full() -> Value {
    let mut v = fixture();
    v["resume_at_start"] = json!(true);
    v["resume_stream"] = v["monitor_stream"].clone();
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
    second["config"]["stimulus"] = Value::Null;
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
            visible: f(&m["visible"]),
        })
        .collect();
    meters.sort_by_key(|m| m.id);
    RigSettings {
        // The step's one change: no upgrade leaves a level above the quiet start.
        max_level_dbfs: f::<Option<f64>>(&old["ceiling_dbfs"]).map(|l| l.min(-50.0)),
        max_level_by: None,
        outputs: f(&old["outputs"]),
        meters,
        monitor_at_start: f(&old["monitor_at_start"]),
        monitor_stream: f(&old["monitor_stream"]),
        resume_at_start: f(&old["resume_at_start"]),
        resume_stream: f(&old["resume_stream"]),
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
fn the_version_21_sample_comes_over_whole() {
    for old in [fixture(), full()] {
        let (s, lost) = upgraded(&bytes(&old));
        assert!(lost.is_empty(), "{lost:?}");
        assert_eq!(s, expected(&old));
        assert_eq!(s.max_level_dbfs, Some(-50.0));
        assert!(s.monitor_at_start && s.monitor_stream.is_some());
        assert_eq!(s.resume_at_start, s.resume_stream.is_some());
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

/// The meter's stimulus comes over as the spec its generator plays: the level in the
/// signal, each output a route at 0 dB trim.
#[test]
fn a_meters_stimulus_is_a_spec_routed_at_the_level() {
    use ac2_proto::model::{BandLimit, FilterOrder, NoiseColour, Route, StimSignal, StimSpec};
    use ac2_proto::units::{Dbfs, Hz};
    let (s, lost) = upgraded(&bytes(&fixture()));
    assert!(lost.is_empty(), "{lost:?}");
    assert_eq!(
        s.meters[0].config.stimulus,
        Some(StimSpec {
            signal: StimSignal::Noise {
                colour: NoiseColour::Pink,
                band: Some(BandLimit {
                    highpass: None,
                    lowpass: Some(Hz(10_000.0)),
                    order: FilterOrder::Fourth,
                }),
                level: Dbfs(-22.0),
            },
            routes: vec![Route::unity(2), Route::unity(3)],
        })
    );
}

/// A meter whose stimulus does not read costs only that meter, noted, as damage in a current
/// file does.
#[test]
fn a_stimulus_the_step_cannot_read_costs_only_its_meter() {
    let mut old = full();
    old["meters"][0]["config"]["stimulus"]["outputs"] = json!("all");
    let (s, lost) = upgraded(&bytes(&old));
    assert_eq!(lost.len(), 1, "{lost:?}");
    assert!(lost[0].starts_with("meters:"), "{lost:?}");
    assert_eq!(s.meters.len(), 1);
    assert_eq!(s.meters[0].config.name, "FOH");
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

/// Whatever level the old file holds, the upgrade leaves the quiet start or that level if it
/// is lower: the file does not say what the host allowed, which may have been less.
#[test]
fn an_upgraded_level_is_never_above_the_quiet_start() {
    for (held, want) in [
        (json!(0.0), Some(-50.0)),
        (json!(-10.0), Some(-50.0)),
        (json!(-50.0), Some(-50.0)),
        (json!(-50.1), Some(-50.1)),
        (json!(-80.0), Some(-80.0)),
        (Value::Null, None),
    ] {
        let mut old = fixture();
        old["ceiling_dbfs"] = held;
        let (s, lost) = upgraded(&bytes(&old));
        assert!(lost.is_empty(), "{lost:?}");
        assert_eq!((s.max_level_dbfs, s.max_level_by), (want, None));
        assert!(start_level(want, OutputsReach::Loudspeakers) <= -50.0);
    }
    // No level at all in the file: none, the quiet start.
    let mut old = fixture();
    old.as_object_mut().unwrap().remove("ceiling_dbfs");
    let (s, _) = upgraded(&bytes(&old));
    assert_eq!(s.max_level_dbfs, None);
}

/// A file of a version this build does not read keeps only a level below the quiet start,
/// under either name it may have.
#[test]
fn an_unread_version_keeps_only_a_lower_level() {
    for (key, held, want) in [
        ("ceiling_dbfs", json!(-60.0), Some(-60.0)),
        ("max_level_dbfs", json!(-60.0), Some(-60.0)),
        ("ceiling_dbfs", json!(-20.0), None),
        ("ceiling_dbfs", json!("-60"), None),
    ] {
        for version in [PREVIOUS - 1, VERSION + 1] {
            let dir = tempfile::tempdir().unwrap();
            let p = dir.path().join("rig.json");
            let text = bytes(&json!({
                "format": "ac2-rig-settings",
                "version": version,
                key: held,
            }));
            std::fs::write(&p, text).unwrap();
            let (_, s) = RigStore::open(&p);
            assert_eq!(s, level_only(want), "version {version}, {key} {held}");
        }
    }
}

/// A peer entry the step cannot make sense of costs what it costs in a current file: the
/// peers section, noted.
#[test]
fn a_peer_the_step_cannot_read_costs_only_its_section() {
    let mut old = full();
    old["peers"] = json!(["rig-b"]);
    let (s, lost) = upgraded(&bytes(&old));
    assert_eq!(lost.len(), 1, "{lost:?}");
    assert!(lost[0].starts_with("peers:"), "{lost:?}");
    assert!(s.peers.is_empty());
    assert_eq!(s.meters.len(), 2);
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
        v21_to_22(d);
        d.remove("max_level_dbfs");
    }
    fn raise(d: &mut Map<String, Value>) {
        v21_to_22(d);
        d.insert("max_level_dbfs".into(), json!(-1.0));
    }
    fn clear(d: &mut Map<String, Value>) {
        v21_to_22(d);
        d.insert("max_level_dbfs".into(), Value::Null);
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
    assert_eq!(s.max_level_dbfs, None);
    assert!(lost[0].starts_with("max_level_dbfs:"), "{lost:?}");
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
    assert_eq!(store.stored_level(), Some(-50.0));
    assert_eq!(std::fs::read(dir.path().join("rig.json.v21")).unwrap(), old);
    let written = std::fs::read(&p).unwrap();
    assert!(matches!(file::read(&written), Ok(Read::File { lost, .. }) if lost.is_empty()));

    let (mut again, s2) = RigStore::open(&p);
    assert!(again.take_damage().is_none());
    assert_eq!(s2, s);
    assert_eq!(std::fs::read(&p).unwrap(), written);
    assert_eq!(names(dir.path(), "rig.json.v"), ["rig.json.v21"]);
}

fn kept(dir: &Path) -> PathBuf {
    dir.join("rig.json.v21")
}

/// The settings a current file at `p` reads as, with nothing lost.
fn on_disk(p: &Path) -> RigSettings {
    let Ok(Read::File { sections, lost }) = file::read(&std::fs::read(p).unwrap()) else {
        panic!("{} is a current file", p.display())
    };
    assert!(lost.is_empty(), "{lost:?}");
    sections.settings()
}

/// Only a max level, as a refused file is replaced by.
fn level_only(l: Option<f64>) -> RigSettings {
    RigSettings {
        max_level_dbfs: l,
        ..RigSettings::default()
    }
}

/// A current file holding `s`.
fn current(s: &RigSettings) -> Vec<u8> {
    file::write(s).unwrap()
}

/// The previous copy's name taken by a directory, so that a write of the file fails: the
/// write keeps the file it replaces as that copy first. A file is never renamed over a
/// directory, on Unix or on Windows (`std::fs::rename`).
fn block_writes(dir: &Path) -> PathBuf {
    let prev = dir.join("rig.json.prev");
    std::fs::create_dir(&prev).unwrap();
    std::fs::write(prev.join("x"), b"").unwrap();
    prev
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
    assert_eq!(
        d.set_aside_as,
        Some(kept(dir.path())),
        "the original is the copy"
    );
    assert_eq!(s.meters.len(), 1);
    assert_eq!(s.max_level_dbfs, Some(-50.0));
    assert_eq!(s.outputs.len(), 2);
    assert!(s.artnet_target.is_some() && !s.peers.is_empty());
    assert_eq!(std::fs::read(kept(dir.path())).unwrap(), bytes(&old));
    assert_eq!(on_disk(&p), s);
    assert_eq!(names(dir.path(), "rig.json.damaged"), Vec::<String>::new());
}

/// A damaged max level in a version 21 file is taken from the previous copy, as in
/// a current file.
#[test]
fn a_damaged_level_is_taken_from_the_previous_copy() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("rig.json");
    let mut old = full();
    old["ceiling_dbfs"] = json!("loud");
    std::fs::write(&p, bytes(&old)).unwrap();
    std::fs::write(
        dir.path().join("rig.json.prev"),
        current(&level_only(Some(-55.0))),
    )
    .unwrap();
    let (mut store, s) = RigStore::open(&p);
    let d = store.take_damage().unwrap();
    assert!(d.reason.contains("max_level_dbfs"), "{}", d.reason);
    assert_eq!(s.max_level_dbfs, Some(-55.0));
    assert_eq!(s.meters.len(), 2);
    assert_eq!(on_disk(&p), s);
}

/// Whatever the previous copy holds (a higher level, an older or the current format), the
/// file's own level wins, and the copy is replaced before the file is, so that a torn
/// write never starts louder.
#[test]
fn the_files_level_wins_over_any_previous_copy() {
    let mut v20 = fixture();
    v20["version"] = json!(20);
    v20["ceiling_dbfs"] = json!(-10.0);
    let mut v21 = fixture();
    v21["ceiling_dbfs"] = json!(-10.0);
    for prev in [current(&level_only(Some(-10.0))), bytes(&v20), bytes(&v21)] {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("rig.json");
        std::fs::write(&p, bytes(&full())).unwrap();
        std::fs::write(dir.path().join("rig.json.prev"), &prev).unwrap();
        let (store, s) = RigStore::open(&p);
        assert_eq!(s.max_level_dbfs, Some(-50.0));
        assert_eq!(store.stored_level(), Some(-50.0));
        // Torn now, the file comes back from that copy no louder.
        std::fs::write(&p, b"{").unwrap();
        assert_eq!(RigStore::open(&p).1.max_level_dbfs, Some(-50.0));
        let copy = std::fs::read(dir.path().join("rig.json.prev")).unwrap();
        assert_ne!(copy, prev, "the copy beside the file was replaced");
    }
}

#[cfg(unix)]
fn read_only(dir: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    // Root writes regardless of the mode: then nothing here can be tested.
    std::fs::write(dir.join("probe"), b"").is_err()
}

#[cfg(unix)]
fn writable(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// No copy of the original can be made: the file stays, the upgrade is in force, every
/// write is refused with words that say so (not "unreadable"), and the app is told.
#[cfg(unix)]
#[test]
fn an_original_that_cannot_be_kept_leaves_the_file_and_the_upgrade_in_force() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("rig.json");
    let mut old = full();
    old["meters"][1]["config"] = json!("garbage");
    std::fs::write(&p, bytes(&old)).unwrap();
    if !read_only(dir.path()) {
        writable(dir.path());
        return;
    }
    let (mut store, s) = RigStore::open(&p);
    let refused = store.persist(&level_only(Some(-60.0)));
    writable(dir.path());
    assert_eq!(s.max_level_dbfs, Some(-50.0));
    assert_eq!(s.meters.len(), 1);
    let e = refused.unwrap_err();
    assert!(e.msg.contains("in force but cannot be stored"), "{}", e.msg);
    assert!(!e.msg.contains("unreadable"), "{}", e.msg);
    let d = store.take_damage().unwrap();
    assert_eq!(d.set_aside_as, None);
    assert!(d.reason.contains("cannot be kept"), "{}", d.reason);
    assert!(
        d.reason.contains("meters:"),
        "names what was lost: {}",
        d.reason
    );
    assert_eq!(std::fs::read(&p).unwrap(), bytes(&old));
    assert!(names(dir.path(), "rig.json.").is_empty());
}

/// A start cut (or failing) between keeping the original and writing the upgrade: the
/// file stays version 21 and the upgrade is in force; the next start upgrades it again
/// and keeps the copy already there instead of adding another.
#[test]
fn a_write_that_fails_after_the_copy_upgrades_again_without_a_second_copy() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("rig.json");
    let old = bytes(&full());
    std::fs::write(&p, &old).unwrap();
    let prev = block_writes(dir.path());
    let (mut store, s) = RigStore::open(&p);
    assert_eq!(s, expected(&full()));
    assert!(store.check().is_ok());
    // Whole, but not stored: the app is told the file may still be version 21.
    let d = store.take_damage().unwrap();
    assert!(d.reason.contains("upgraded and in force"), "{}", d.reason);
    assert!(d.reason.contains("version 21"), "{}", d.reason);
    assert_eq!(d.set_aside_as, Some(kept(dir.path())));
    assert_eq!(std::fs::read(&p).unwrap(), old);
    assert_eq!(std::fs::read(kept(dir.path())).unwrap(), old);

    std::fs::remove_dir_all(&prev).unwrap();
    let (store, s2) = RigStore::open(&p);
    assert_eq!(s2, s);
    assert_eq!(store.stored_level(), Some(-50.0));
    assert_eq!(on_disk(&p), s);
    assert_eq!(names(dir.path(), "rig.json.v"), ["rig.json.v21"]);
}

/// The same with a meter lost: the file is never moved away, so a failed write leaves the
/// version 21 file where it was (the original's copy already made by a start cut short).
/// A write that does go through after it still leaves the previous copy alone.
#[cfg(unix)]
#[test]
fn a_failed_write_with_a_lost_meter_leaves_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("rig.json");
    let mut old = full();
    old["meters"][1]["config"] = json!("garbage");
    std::fs::write(&p, bytes(&old)).unwrap();
    std::fs::write(kept(dir.path()), bytes(&old)).unwrap();
    let good = current(&expected(&full()));
    let prev = crate::damage::prev_path(&p);
    std::fs::write(&prev, &good).unwrap();
    if !read_only(dir.path()) {
        writable(dir.path());
        return;
    }
    let (mut store, s) = RigStore::open(&p);
    writable(dir.path());
    assert_eq!(s.meters.len(), 1);
    let d = store.take_damage().unwrap();
    assert!(
        d.reason.contains("may not have been replaced"),
        "{}",
        d.reason
    );
    assert_eq!(std::fs::read(&p).unwrap(), bytes(&old));
    store.persist(&s).unwrap();
    assert_eq!(std::fs::read(&prev).unwrap(), good);
    assert_eq!(on_disk(&p), s);
    assert_eq!(names(dir.path(), "rig.json.v"), ["rig.json.v21"]);
}

#[test]
fn a_kept_name_already_taken_is_never_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("rig.json");
    std::fs::write(dir.path().join("rig.json.v21"), b"a").unwrap();
    std::fs::write(dir.path().join("rig.json.v21-100"), b"b").unwrap();
    let to = keep_original(&p, 21, b"c", 100).unwrap();
    assert_eq!(to, dir.path().join("rig.json.v21-100-2"));
    assert_eq!(std::fs::read(&to).unwrap(), b"c");
    assert_eq!(
        std::fs::read(dir.path().join("rig.json.v21")).unwrap(),
        b"a"
    );
    assert_eq!(
        std::fs::read(dir.path().join("rig.json.v21-100")).unwrap(),
        b"b"
    );
    // The same bytes again: the copy there is kept, nothing added.
    assert_eq!(
        keep_original(&p, 21, b"b", 200).unwrap(),
        dir.path().join("rig.json.v21-100")
    );
    assert_eq!(names(dir.path(), "rig.json.v21").len(), 3);
}

/// A stand-in step that raises the level: the upgrade is refused.
fn raises(v: u32, text: &[u8]) -> Option<Result<Upgraded, Refused>> {
    (v == PREVIOUS).then(|| {
        upgrade_with(text, |d| {
            v21_to_22(d);
            d.insert("max_level_dbfs".into(), json!(0.0));
        })
    })
}

/// A refused upgrade keeps the original and replaces the file by one holding only the
/// level it carries: never above the file's level, never above the quiet start; the next
/// start reads that level.
#[test]
fn a_refused_file_never_starts_above_its_level() {
    for (held, carry) in [(-60.0, -60.0), (-30.0, UNSTORED_START_DBFS)] {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("rig.json");
        let mut old = full();
        old["ceiling_dbfs"] = json!(held);
        std::fs::write(&p, bytes(&old)).unwrap();
        let (mut store, s) = RigStore::open_with(&p, raises);
        let d = store.take_damage().unwrap();
        assert!(d.reason.contains("could not be upgraded"), "{}", d.reason);
        assert_eq!(d.set_aside_as, Some(kept(dir.path())));
        assert_eq!(s, level_only(Some(carry)));
        assert_eq!(on_disk(&p), s);
        assert_eq!(std::fs::read(kept(dir.path())).unwrap(), bytes(&old));
        for reach in [OutputsReach::Loudspeakers, OutputsReach::Nothing] {
            assert_eq!(start_level(s.max_level_dbfs, reach), carry);
        }
        let (_, again) = RigStore::open(&p);
        assert_eq!(again.max_level_dbfs, Some(carry));
    }
}

/// A refused file that cannot be replaced stays where it is, refused again at the next
/// start, the carried level in force each time.
#[cfg(unix)]
#[test]
fn a_refused_file_that_cannot_be_replaced_stays() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("rig.json");
    let mut old = full();
    old["ceiling_dbfs"] = json!(-60.0);
    std::fs::write(&p, bytes(&old)).unwrap();
    std::fs::write(kept(dir.path()), bytes(&old)).unwrap();
    if !read_only(dir.path()) {
        writable(dir.path());
        return;
    }
    for _ in 0..2 {
        let (mut store, s) = RigStore::open_with(&p, raises);
        assert_eq!(s, level_only(Some(-60.0)));
        let d = store.take_damage().unwrap();
        assert!(d.reason.contains("in force: -60 dBFS"), "{}", d.reason);
        assert!(
            d.reason.contains("may not have been replaced"),
            "{}",
            d.reason
        );
        assert_eq!(std::fs::read(&p).unwrap(), bytes(&old));
    }
    writable(dir.path());
    assert_eq!(names(dir.path(), "rig.json.v"), ["rig.json.v21"]);
}

/// A version 21 file with a part lost, or refused, is never kept as the previous copy: a
/// good one stays byte for byte, so a torn file later still finds what it holds.
#[test]
fn a_damaged_or_refused_original_is_never_the_previous_copy() {
    let lost = {
        let mut old = full();
        old["meters"][1]["config"] = json!("garbage");
        old
    };
    let mut low = full();
    low["ceiling_dbfs"] = json!(-60.0);
    let cases: [(Value, Upgrader); 2] = [(lost, upgrade), (low, raises)];
    for (old, step) in cases {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("rig.json");
        let prev = crate::damage::prev_path(&p);
        let mut whole = expected(&full());
        whole.max_level_dbfs = Some(-70.0);
        let good = current(&whole);
        std::fs::write(&p, bytes(&old)).unwrap();
        std::fs::write(&prev, &good).unwrap();
        let (mut store, s) = RigStore::open_with(&p, step);
        assert!(store.take_damage().is_some());
        assert_eq!(std::fs::read(&prev).unwrap(), good);
        assert_eq!(on_disk(&p), s);
    }
}

/// A level written twice is refused (the section reader would take the last); the lowest
/// of its values is carried. One value that is not a level leaves no level to hold the
/// upgrade to: the start is quiet.
#[test]
fn a_level_written_twice_is_refused() {
    for (first, second, carry) in [
        ("-60.0", "-70.0", Some(-70.0)),
        ("-70.0", "-60.0", Some(-70.0)),
        ("-60.0", "\"loud\"", None),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("rig.json");
        let text = String::from_utf8(bytes(&full())).unwrap().replacen(
            "\"ceiling_dbfs\": -30.0,",
            &format!("\"ceiling_dbfs\": {first}, \"ceiling_dbfs\": {second},"),
            1,
        );
        assert!(text.contains(first));
        std::fs::write(&p, &text).unwrap();
        let (mut store, s) = RigStore::open(&p);
        let d = store.take_damage().unwrap();
        assert!(d.reason.contains("written 2 times"), "{}", d.reason);
        assert_eq!(s, level_only(carry));
        let want = carry.unwrap_or(UNSTORED_START_DBFS);
        assert_eq!(
            start_level(s.max_level_dbfs, OutputsReach::Loudspeakers),
            want
        );
        assert_eq!(on_disk(&p), s);
    }
}

/// After a refusal the previous copy holds at most the carried level: one higher is
/// replaced before the file, so the new file torn at the next start brings up at most
/// that level.
#[test]
fn a_refusal_leaves_no_higher_previous_copy() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("rig.json");
    let prev = crate::damage::prev_path(&p);
    let mut old = full();
    old["ceiling_dbfs"] = json!(-60.0);
    std::fs::write(&p, bytes(&old)).unwrap();
    std::fs::write(&prev, current(&level_only(Some(-10.0)))).unwrap();
    let (_, s) = RigStore::open_with(&p, raises);
    assert_eq!(s, level_only(Some(-60.0)));
    let at_most = |l: Option<f64>| l.is_some_and(|l| l <= -60.0);
    assert!(
        at_most(on_disk(&prev).max_level_dbfs),
        "{:?}",
        on_disk(&prev)
    );

    std::fs::write(&p, b"{\"format\":\"ac2-rig").unwrap();
    let (_, torn) = RigStore::open(&p);
    assert!(
        start_level(torn.max_level_dbfs, OutputsReach::Loudspeakers) <= -60.0,
        "{torn:?}"
    );
}

/// A torn file whose previous copy is version 21: the copy is upgraded and read; one whose
/// upgrade is refused gives only the level it carries.
#[test]
fn a_version_21_previous_copy_is_read() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("rig.json");
    std::fs::write(&p, b"{\"format\":\"ac2-rig-se").unwrap();
    std::fs::write(dir.path().join("rig.json.prev"), bytes(&full())).unwrap();
    let (mut store, s) = RigStore::open(&p);
    assert!(store.take_damage().is_some());
    // A previous copy never resumes a stream on its word.
    let want = RigSettings {
        resume_at_start: false,
        resume_stream: None,
        ..expected(&full())
    };
    assert_eq!(s, want);

    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("rig.json");
    std::fs::write(&p, b"{\"format\":\"ac2-rig-se").unwrap();
    let mut old = full();
    old["ceiling_dbfs"] = json!(-60.0);
    std::fs::write(dir.path().join("rig.json.prev"), bytes(&old)).unwrap();
    let (_, s) = RigStore::open_with(&p, raises);
    assert_eq!(s, level_only(Some(-60.0)));
}
