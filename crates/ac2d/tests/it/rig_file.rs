//! The rig settings file (`rig.json`) across builds: a file of the current format version
//! loads whole; one of the previous version is upgraded, its original kept; one of any
//! other version is set aside and nothing read from it; a meters
//! section that cannot be read costs the meters only, never the max level, the outputs, the
//! monitor at start or the Art-Net cues; and what a daemon writes, the next one reads
//! unchanged.
#![allow(clippy::unwrap_used)]

use crate::common;

use std::net::UdpSocket;
use std::path::Path;

use ac2_proto::model::*;
use ac2_proto::units::*;
use ac2d::{Daemon, Handle};
use common::*;
use serde_json::{Value, json};

fn start(name: &str, dir: &Path) -> Handle {
    init_log();
    let mut cfg = config(manual_rig(), inproc(&unique(name)));
    cfg.session_dir = Some(dir.join("sessions"));
    cfg.rig_settings = Some(dir.join("rig.json"));
    cfg.rig_logs = Some(dir.join("rig-logs"));
    Daemon::start(cfg).unwrap()
}

/// A rig SPL meter with a night limit, a warn margin and a DMX cue.
fn night_meter() -> MeasConfig {
    let dmx = |t: &str| {
        Some(CueAction {
            osc: None,
            dmx: parse_dmx_list(t).unwrap(),
        })
    };
    let MeasKind::Spl { mut config } = spl("FOH night", 1).kind else {
        unreachable!()
    };
    config.weighting = Weighting::A;
    config.leq = LeqConfig {
        windows: vec![LeqWindow {
            cue: Some(Box::new(Cue {
                ok: dmx("1=0"),
                near: dmx("1=128"),
                over: dmx("1=255"),
                fault: dmx("2=255"),
            })),
            duration: Seconds(1.0),
            weighting: Weighting::A,
            limit: Some(DbSpl(96.0)),
            warn_margin: Db(3.0),
        }],
        horizon: Seconds(2.0),
        peaks: Default::default(),
    };
    MeasConfig {
        scope: MeasScope::Rig,
        name: "FOH night".into(),
        kind: MeasKind::Spl { config },
        stimulus: None,
    }
}

struct Seeded {
    meter: MeasConfig,
    target: ArtnetTarget,
    monitor: StreamConfig,
    /// A paired rig's server key.
    peer_key: String,
    /// Kept open: the Art-Net frames the daemon sends land here.
    _node: UdpSocket,
}

fn seeded() -> Seeded {
    let node = UdpSocket::bind("127.0.0.1:0").unwrap();
    Seeded {
        meter: night_meter(),
        target: ArtnetTarget {
            addr: node.local_addr().unwrap(),
            universe: PortAddress::new(0).unwrap(),
        },
        monitor: stream(false),
        peer_key: ac2_zmq::KeyPair::generate().unwrap().public.to_z85(),
        _node: node,
    }
}

/// The format version this build reads.
pub(crate) const VERSION: u32 = ac2d::RIG_SETTINGS_VERSION;

/// A rig settings file of the current version holding the seeded settings and `meters`.
fn file_with_meters(s: &Seeded, meters: Value) -> Value {
    json!({
        "format": "ac2-rig-settings",
        "version": VERSION,
        "max_level_dbfs": -30.0,
        "max_level_by": "CLI on pupu",
        "outputs": [{ "channel": 0, "label": "Main L" }, { "channel": 3, "label": "Sub" }],
        "meters": meters,
        "monitor_at_start": true,
        "monitor_stream": s.monitor,
        "resume_at_start": false,
        "resume_stream": null,
        "osc_target": null,
        "artnet_target": s.target,
        "artnet_fade": 2.5,
        "sacn_target": null,
        "levels": LevelsSettings::default(),
        "peers": [{
            "rig": PEER_RIG,
            "name": "rig-b",
            "ctrl": "tcp://127.0.0.1:9",
            "key": s.peer_key,
            "shared_clock": false
        }]
    })
}

/// A paired rig's id past 2^53, as the file writes it: a decimal string, so a reader whose
/// JSON numbers are doubles cannot change it.
const PEER_RIG: &str = "18446744073709551557";

/// The seeded night meter as the file keeps it.
fn meter_json(s: &Seeded) -> Value {
    json!({
        "id": 1,
        "config": s.meter,
        "running": true,
        "colour": null,
        "layout": null,
        "visible": true
    })
}

fn rig_json(dir: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(dir.join("rig.json")).unwrap()).unwrap()
}

/// Everything but the meters is as seeded, set by the person the file names.
fn assert_rig_kept(st: &State, s: &Seeded) {
    assert_eq!(st.generator.max_level, Dbfs(-30.0));
    let by = st.generator.max_level_by.as_ref().map(|b| b.name.as_str());
    assert_eq!(by, Some("CLI on pupu"));
    assert_sections_kept(st, s);
}

/// As [`assert_rig_kept`] after an upgrade: the max level −50 dBFS, set by nobody, since
/// the old file does not say what the host allowed.
fn assert_rig_upgraded(st: &State, s: &Seeded) {
    assert_eq!(st.generator.max_level, Dbfs(-50.0));
    assert_eq!(st.generator.max_level_by, None);
    assert_sections_kept(st, s);
}

/// The labels, the monitor at start and the Art-Net cue as seeded.
fn assert_sections_kept(st: &State, s: &Seeded) {
    let labels: Vec<_> = st
        .outputs
        .iter()
        .map(|o| (o.channel, o.label.clone().unwrap()))
        .collect();
    assert_eq!(labels, [(0, "Main L".into()), (3, "Sub".into())]);
    assert!(st.rig.monitor_at_start);
    assert_eq!(st.rig.artnet_target, Some(s.target));
    assert_eq!(st.rig.artnet_fade, ArtnetFade::new(2.5).unwrap());
}

#[test]
fn a_current_file_loads_whole_and_round_trips() {
    let dir = tempfile::tempdir().unwrap();
    let s = seeded();
    let file = file_with_meters(&s, json!([meter_json(&s)]));
    std::fs::write(
        dir.path().join("rig.json"),
        serde_json::to_vec_pretty(&file).unwrap(),
    )
    .unwrap();

    let h = start("rig-file-current", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    let st = c.state();
    assert!(
        st.rig.damaged_files.is_empty(),
        "{:?}",
        st.rig.damaged_files
    );
    assert_rig_kept(&st, &s);
    assert_eq!(st.remote.peers[0].rig, RigId(PEER_RIG.parse().unwrap()));
    let m = st.measurements.iter().find(|m| m.id == MeasId(1)).unwrap();
    assert_eq!(m.config, s.meter, "limits and cue intact");
    drop(c);
    h.shutdown();
    let rj = rig_json(dir.path());
    assert_eq!(rj["version"], VERSION);
    assert!(rj["meters"][0].get("compared").is_none());
    assert_eq!(rj["peers"][0]["rig"], PEER_RIG);
    let written = std::fs::read(dir.path().join("rig.json")).unwrap();

    // What it wrote, the next start reads unchanged and leaves unchanged.
    let h = start("rig-file-current-again", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    let again = c.state();
    assert!(again.rig.damaged_files.is_empty());
    assert_rig_kept(&again, &s);
    let m = again
        .measurements
        .iter()
        .find(|m| m.id == MeasId(1))
        .unwrap();
    assert_eq!(m.config, s.meter);
    assert_eq!(m.config.scope, MeasScope::Rig);
    drop(c);
    h.shutdown();
    assert_eq!(std::fs::read(dir.path().join("rig.json")).unwrap(), written);
}

/// The seeded settings in the previous version's shape: the max level under its old name.
fn previous_file(s: &Seeded) -> Value {
    let mut file = file_with_meters(s, json!([meter_json(s)]));
    file["version"] = json!(VERSION - 1);
    let f = file.as_object_mut().unwrap();
    let level = f.remove("max_level_dbfs").unwrap();
    f.remove("max_level_by").unwrap();
    f.insert("ceiling_dbfs".into(), level);
    file
}

/// A file of the previous format version is upgraded at start: everything in it in
/// force, the max level −50 dBFS, the meter metering and shown, the resume off, the
/// original kept beside it as `rig.json.v<previous>`; nothing reported damaged, and the next start changes nothing.
#[test]
fn the_previous_version_is_upgraded_and_the_original_kept() {
    let dir = tempfile::tempdir().unwrap();
    let s = seeded();
    let bytes = serde_json::to_vec_pretty(&previous_file(&s)).unwrap();
    std::fs::write(dir.path().join("rig.json"), &bytes).unwrap();
    let kept = dir.path().join(format!("rig.json.v{}", VERSION - 1));

    let h = start("rig-file-upgrade", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    let st = c.state();
    assert!(
        st.rig.damaged_files.is_empty(),
        "{:?}",
        st.rig.damaged_files
    );
    assert_rig_upgraded(&st, &s);
    assert_eq!(st.remote.peers[0].rig, RigId(PEER_RIG.parse().unwrap()));
    assert_eq!(st.remote.peers[0].name, "rig-b");
    let m = st.measurements.iter().find(|m| m.id == MeasId(1)).unwrap();
    assert_eq!(m.config, s.meter, "limits and cue intact");
    assert!(m.visible);
    assert!(m.running);
    assert!(!st.rig.resume_stream_at_start && st.rig.resume_stream.is_none());
    drop(c);
    h.shutdown();
    assert_eq!(std::fs::read(&kept).unwrap(), bytes);
    let rj = rig_json(dir.path());
    let mut want = file_with_meters(&s, json!([meter_json(&s)]));
    want["max_level_dbfs"] = json!(-50.0);
    want["max_level_by"] = Value::Null;
    assert_eq!(rj, want);
    let written = std::fs::read(dir.path().join("rig.json")).unwrap();

    let h = start("rig-file-upgrade-again", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    let again = c.state();
    assert!(again.rig.damaged_files.is_empty());
    assert_rig_upgraded(&again, &s);
    assert!(again.measurements.iter().any(|m| m.id == MeasId(1)));
    drop(c);
    h.shutdown();
    assert_eq!(std::fs::read(dir.path().join("rig.json")).unwrap(), written);
    assert_eq!(std::fs::read(&kept).unwrap(), bytes);
    let names: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.starts_with("rig.json."))
        .collect();
    let kept_name = format!("rig.json.v{}", VERSION - 1);
    assert!(
        names
            .iter()
            .all(|n| *n == kept_name || n == "rig.json.prev"),
        "{names:?}"
    );
}

/// The previous version's file with its second meter broken: that meter is lost and
/// reported, as in a current file; the level, the other meter, the labels, the cue targets
/// and the peers come over.
#[test]
fn a_bad_meter_in_the_previous_version_costs_only_itself() {
    let dir = tempfile::tempdir().unwrap();
    let s = seeded();
    let mut file = previous_file(&s);
    let mut bad = file["meters"][0].clone();
    bad["id"] = json!(2);
    bad["config"] = json!("garbage");
    file["meters"].as_array_mut().unwrap().push(bad);
    let bytes = serde_json::to_vec_pretty(&file).unwrap();
    std::fs::write(dir.path().join("rig.json"), &bytes).unwrap();

    let h = start("rig-file-upgrade-bad-meter", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    let st = c.state();
    let d = damage(&st);
    assert!(d.reason.contains("meters: meter 2"), "{}", d.reason);
    assert_rig_upgraded(&st, &s);
    assert_eq!(st.remote.peers[0].rig, RigId(PEER_RIG.parse().unwrap()));
    let ids: Vec<_> = st.measurements.iter().map(|m| m.id).collect();
    assert_eq!(ids, [MeasId(1)]);
    drop(c);
    h.shutdown();
    let kept = dir.path().join(format!("rig.json.v{}", VERSION - 1));
    assert_eq!(std::fs::read(kept).unwrap(), bytes);
    assert_eq!(rig_json(dir.path())["version"], VERSION);
}

/// A lower level than the quiet start is a person's choice: the upgrade keeps it.
#[test]
fn an_upgraded_level_below_the_quiet_start_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let mut file = previous_file(&seeded());
    file["ceiling_dbfs"] = json!(-60.0);
    std::fs::write(dir.path().join("rig.json"), file.to_string()).unwrap();
    let h = start("rig-file-upgrade-low", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    assert_eq!(c.state().generator.max_level, Dbfs(-60.0));
    drop(c);
    h.shutdown();
    assert_eq!(rig_json(dir.path())["max_level_dbfs"], json!(-60.0));
}

/// A file of an older version (as every build before the previous one wrote) or a newer one
/// is set aside under its version and nothing is read from it: the rig starts as with no
/// file, never at a level read from a shape this
/// build does not know.
#[test]
fn another_version_is_set_aside_and_nothing_read() {
    let s = seeded();
    let files = [VERSION - 2, 1, VERSION + 1].map(|v| {
        let mut file = file_with_meters(&s, json!([meter_json(&s)]));
        file["version"] = json!(v);
        (v, file)
    });
    for (v, file) in files {
        let dir = tempfile::tempdir().unwrap();
        let bytes = serde_json::to_vec_pretty(&file).unwrap();
        std::fs::write(dir.path().join("rig.json"), &bytes).unwrap();

        let h = start(&format!("rig-file-v{v}"), dir.path());
        let (mut c, _sub) = connect(&h, &[]);
        let st = c.state();
        assert_ne!(st.generator.max_level, Dbfs(-30.0), "version {v}");
        assert!(st.outputs.iter().all(|o| o.label.is_none()), "version {v}");
        assert!(st.measurements.is_empty(), "version {v}");
        assert!(!st.rig.monitor_at_start, "version {v}");
        assert_eq!(st.rig.artnet_target, None, "version {v}");
        let kept = dir.path().join(format!("rig.json.v{v}"));
        assert_eq!(std::fs::read(&kept).unwrap(), bytes, "version {v}");
        let [d] = st.rig.damaged_files.as_slice() else {
            panic!("version {v}: {:?}", st.rig.damaged_files)
        };
        assert_eq!(d.kind, StateFile::RigSettings);
        assert_eq!(
            d.cause,
            SetAsideCause::OtherVersion {
                found: v,
                reads: VERSION
            }
        );
        assert_eq!(d.set_aside_as, Some(kept.display().to_string()));
        assert_eq!(
            d.start_max_level,
            Some(st.generator.max_level),
            "version {v}"
        );
        assert!(
            d.reason
                .starts_with("no max level read: this start began at "),
            "{}",
            d.reason
        );
        drop(c);
        h.shutdown();
    }
}

/// The current version's file holding `meters`: what of them can be read is, the rest of
/// the file always is.
fn write_with_meters(dir: &Path, s: &Seeded, meters: Value) -> Vec<u8> {
    let bytes = serde_json::to_vec_pretty(&file_with_meters(s, meters)).unwrap();
    std::fs::write(dir.join("rig.json"), &bytes).unwrap();
    bytes
}

fn damage(st: &State) -> &DamagedFile {
    assert_eq!(st.rig.damaged_files.len(), 1, "{:?}", st.rig.damaged_files);
    let d = &st.rig.damaged_files[0];
    assert_eq!(d.kind, StateFile::RigSettings);
    assert_eq!(d.cause, SetAsideCause::Damaged);
    d
}

#[test]
fn unreadable_meters_keep_the_max_level_monitor_and_artnet() {
    let s = seeded();
    let meter = meter_json(&s);

    // A meters section that is not a list: the meters are lost, nothing else.
    let dir = tempfile::tempdir().unwrap();
    let bytes = write_with_meters(dir.path(), &s, json!("garbage"));
    let h = start("rig-file-garbage", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    let st = c.state();
    assert_rig_kept(&st, &s);
    assert!(st.measurements.is_empty());
    let d = damage(&st);
    assert!(d.reason.contains("meters:"), "{}", d.reason);
    assert!(d.reason.contains("started without meters"), "{}", d.reason);
    let aside = d.set_aside_as.clone().unwrap();
    assert_eq!(std::fs::read(aside).unwrap(), bytes);
    // Written again with what was read, every section there.
    assert_eq!(rig_json(dir.path())["meters"], json!([]));
    assert_eq!(rig_json(dir.path())["max_level_dbfs"], json!(-30.0));
    drop(c);
    h.shutdown();

    // One meter of a shape this build does not know, and one whose layout and shown choice
    // it cannot read (a pane type that changed): the first is lost, the second meters
    // without its layout, shown.
    let dir = tempfile::tempdir().unwrap();
    let mut bad_layout = meter.clone();
    bad_layout["layout"] = json!({ "a pane": "of another build" });
    bad_layout["visible"] = json!("no");
    let unknown = json!({ "id": 2, "config": { "kind": "a later kind" }, "running": true });
    write_with_meters(dir.path(), &s, json!([bad_layout, unknown]));
    let h = start("rig-file-meter", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    let st = c.state();
    assert_rig_kept(&st, &s);
    let ids: Vec<_> = st.measurements.iter().map(|m| m.id).collect();
    assert_eq!(ids, [MeasId(1)]);
    assert_eq!(st.measurements[0].config, s.meter);
    assert_eq!(st.measurements[0].layout, None);
    assert!(st.measurements[0].visible);
    let d = damage(&st);
    assert!(
        d.reason.contains("meters: meter 1: layout:"),
        "{}",
        d.reason
    );
    assert!(
        d.reason.contains("meters: meter 1: visible:"),
        "{}",
        d.reason
    );
    assert!(
        d.reason.contains("meters: meter 2: config:"),
        "{}",
        d.reason
    );
    drop(c);
    h.shutdown();
}

/// A rig meter's stored name is not held to the name rule an operator's is: a blank one
/// still loads.
#[test]
fn a_rig_meter_with_a_blank_stored_name_still_loads() {
    let dir = tempfile::tempdir().unwrap();
    let s = seeded();
    let mut meter = meter_json(&s);
    meter["config"]["name"] = json!("");
    let file = file_with_meters(&s, json!([meter]));
    std::fs::write(
        dir.path().join("rig.json"),
        serde_json::to_vec_pretty(&file).unwrap(),
    )
    .unwrap();

    let h = start("rig-file-blank-name", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    let st = c.state();
    assert!(
        st.rig.damaged_files.is_empty(),
        "{:?}",
        st.rig.damaged_files
    );
    let m = st.measurements.iter().find(|m| m.id == MeasId(1));
    assert_eq!(m.map(|m| m.config.name.as_str()), Some(""));
    drop(c);
    h.shutdown();
}

/// A shared clock stated on a paired rig is kept in the rig settings and in force after a
/// restart; stating it of a rig not paired is `not_found` and changes nothing.
#[test]
fn a_stated_shared_clock_survives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let rig = RigId(0x7374_7564);
    let h = start("rig-file-shared-clock", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    c.ok(ac2_proto::Command::RigPair {
        peer: crate::remote_inputs::unreachable_peer(rig, "studer"),
    });
    c.ok(ac2_proto::Command::RigSharedClock {
        rig_id: rig,
        shared: true,
    });
    let e = c
        .call(ac2_proto::Command::RigSharedClock {
            rig_id: RigId(1),
            shared: true,
        })
        .unwrap_err();
    assert_eq!(e.code, ac2_proto::ErrorCode::NotFound, "{e:?}");
    assert!(c.state().remote.peers[0].shared_clock);
    drop(c);
    h.shutdown();
    assert_eq!(rig_json(dir.path())["peers"][0]["shared_clock"], true);

    let h = start("rig-file-shared-clock-again", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    let st = c.state();
    assert!(
        st.rig.damaged_files.is_empty(),
        "{:?}",
        st.rig.damaged_files
    );
    assert_eq!(st.remote.peers.len(), 1);
    assert!(st.remote.peers[0].shared_clock);
    c.ok(ac2_proto::Command::RigSharedClock {
        rig_id: rig,
        shared: false,
    });
    assert!(!c.state().remote.peers[0].shared_clock);
    drop(c);
    h.shutdown();
}
