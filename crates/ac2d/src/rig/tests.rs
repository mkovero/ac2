//! Tests of the rig settings store.

use super::*;
use ac2_proto::model::{MeasKind, MeasScope, StateFile};

fn label(channel: u16, l: &str) -> OutputSetup {
    OutputSetup {
        channel,
        label: Some(l.into()),
    }
}

#[test]
fn roundtrip_and_missing() {
    let dir = tempfile::tempdir().expect("tempdir");
    let p = dir.path().join("rig.json");
    let (store, s) = RigStore::open(&p);
    assert_eq!(s, RigSettings::default());
    let want = RigSettings {
        max_level_dbfs: Some(-40.0),
        max_level_by: Some("CLI on pupu".into()),
        outputs: vec![label(0, "Main L"), label(3, "Sub")],
        osc_target: Some("192.168.1.20:9000".parse().expect("addr")),
        artnet_target: Some(ArtnetTarget {
            addr: "2.255.255.255:6454".parse().expect("addr"),
            universe: ac2_proto::model::PortAddress::new(1).expect("universe"),
        }),
        artnet_fade: ArtnetFade::new(0.0).expect("fade"),
        sacn_target: Some(ac2_proto::model::SacnTarget {
            dest: ac2_proto::model::SacnDest::Multicast {
                interface: "10.0.0.5".parse().expect("addr"),
            },
            universe: ac2_proto::model::SacnUniverse::new(1).expect("universe"),
            priority: ac2_proto::model::SacnPriority::DEFAULT,
        }),
        ..RigSettings::default()
    };
    store.persist(&want).expect("write");
    let (mut store, got) = RigStore::open(&p);
    assert_eq!(got, want);
    assert!(store.take_damage().is_none());
    // Nothing stored: quiet where loudspeakers may listen, ready to measure where
    // nothing does.
    let hw = OutputsReach::Loudspeakers;
    assert_eq!(start_level(got.max_level_dbfs, hw), -40.0);
    assert_eq!(start_level(None, hw), UNSTORED_START_DBFS);
    assert_eq!(start_level(None, OutputsReach::Nothing), -10.0);
    use ac2_audio::BackendKind as K;
    assert_eq!(
        OutputsReach::of([K::Fake, K::Replay]),
        OutputsReach::Nothing
    );
    assert_eq!(OutputsReach::of([K::Fake, K::Jack]), hw);
}

fn rig_meter(id: u32, scope: MeasScope) -> RigMeter {
    use ac2_proto::model::{SplConfig, TimeWeighting, Weighting};
    RigMeter {
        id: MeasId(id),
        config: MeasConfig {
            name: "Stage".into(),
            kind: MeasKind::Spl {
                config: SplConfig::on_input(1, Weighting::A, TimeWeighting::Fast),
            },
            scope,
            stimulus: None,
        },
        running: true,
        colour: None,
        layout: None,
        visible: true,
    }
}

/// A meter the commands would refuse, or one listed twice, is left out and reported;
/// the other meters and every other section are read.
#[test]
fn a_bad_meter_costs_only_itself() {
    let dir = tempfile::tempdir().expect("tempdir");
    let p = dir.path().join("rig.json");
    let (store, _) = RigStore::open(&p);
    let want = RigSettings {
        max_level_dbfs: Some(-20.0),
        meters: vec![rig_meter(4, MeasScope::Rig)],
        monitor_at_start: true,
        ..RigSettings::default()
    };
    store.persist(&want).expect("write");
    let (store, got) = RigStore::open(&p);
    assert_eq!(got, want);

    for (bad, why) in [
        (
            rig_meter(5, MeasScope::Session),
            "meter 5: not a rig SPL meter",
        ),
        (rig_meter(4, MeasScope::Rig), "meter 4: listed twice"),
    ] {
        let mut meters = want.meters.clone();
        meters.push(bad);
        store
            .persist(&RigSettings {
                meters,
                ..want.clone()
            })
            .expect("write");
        let (mut store, got) = RigStore::open(&p);
        assert_eq!(got, want);
        assert!(store.check().is_ok());
        let d = store.take_damage().expect("damage");
        assert!(d.reason.contains(why), "{}", d.reason);
        // Written again with what was read: the next start finds nothing wrong.
        let (mut again, s) = RigStore::open(&p);
        assert_eq!(s, want);
        assert!(again.take_damage().is_none());
        std::fs::remove_file(d.set_aside_as.expect("aside")).expect("remove");
    }
}

#[test]
fn damaged_is_set_aside_and_other_versions_are_kept() {
    let dir = tempfile::tempdir().expect("tempdir");
    let p = dir.path().join("rig.json");
    for bad in [
        &b"garbage"[..],
        b"",
        b"{\"format\":\"ac2-rig-se",
        b"\0\0\0\0",
        b"[]",
        b"{\"format\":\"something else\"}",
    ] {
        std::fs::write(&p, bad).expect("write");
        let (mut store, s) = RigStore::open(&p);
        assert_eq!(s, RigSettings::default());
        assert!(store.check().is_ok());
        let d = store.take_damage().expect("damage");
        assert_eq!(d.kind, StateFile::RigSettings);
        assert_eq!(
            std::fs::read(d.set_aside_as.expect("aside")).expect("kept"),
            bad
        );
        store.persist(&RigSettings::default()).expect("writable");
        std::fs::remove_file(&p).expect("remove");
    }

    // Another version, older or newer, that this build does not upgrade: set aside
    // whole, nothing read from it, and reported as another version, not as damage —
    // it is a file of another build, not a broken one.
    for v in [VERSION - 2, 1, VERSION + 88] {
        let text = format!(
            r#"{{"format":"ac2-rig-settings","version":{v},"ceiling_dbfs":-3.0,"outputs":[]}}"#
        );
        std::fs::write(&p, &text).expect("write");
        let (mut store, s) = RigStore::open(&p);
        assert_eq!(s, RigSettings::default());
        assert!(store.check().is_ok());
        let d = store.take_damage().expect("reported");
        assert!(
            matches!(d.cause, crate::damage::Cause::OtherVersion { found, reads, .. } if (found, reads) == (v, VERSION)),
            "{d:?}"
        );
        assert_eq!(
            d.set_aside_as,
            Some(dir.path().join(format!("rig.json.v{v}")))
        );
        assert!(!p.exists());
        assert_eq!(
            std::fs::read_to_string(dir.path().join(format!("rig.json.v{v}"))).expect("kept"),
            text
        );
        store.persist(&RigSettings::default()).expect("writable");
        std::fs::remove_file(&p).expect("remove");
    }
}

/// Values a command would refuse cost their section only. The max level is taken from
/// the previous copy where it reads there, else none: the start then is as with none stored.
#[test]
fn a_refused_value_costs_its_section() {
    let dir = tempfile::tempdir().expect("tempdir");
    let p = dir.path().join("rig.json");
    let (store, _) = RigStore::open(&p);
    let good = RigSettings {
        max_level_dbfs: Some(-25.0),
        outputs: vec![label(0, "Main L")],
        ..RigSettings::default()
    };
    store.persist(&good).expect("write");
    let mut v: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&p).expect("read")).expect("json");
    v["max_level_dbfs"] = 3.0.into();
    v["artnet_fade"] = 99.0.into();
    v["outputs"] = serde_json::json!([{ "channel": 1, "label": "Main R" }]);
    // Written as a new copy, so that the good file is the previous copy.
    store
        .persist(&RigSettings {
            outputs: vec![label(1, "Main R")],
            ..good.clone()
        })
        .expect("write");
    std::fs::write(&p, serde_json::to_vec(&v).expect("json")).expect("write");
    let (mut store, s) = RigStore::open(&p);
    let d = store.take_damage().expect("damage");
    assert!(
        d.reason.contains("max_level_dbfs: 3 is not a level"),
        "{}",
        d.reason
    );
    assert!(d.reason.contains("artnet_fade:"), "{}", d.reason);
    assert_eq!(
        s,
        RigSettings {
            max_level_dbfs: Some(-50.0),
            outputs: vec![label(1, "Main R")],
            ..RigSettings::default()
        }
    );

    // No previous copy to take it from: no level, so the start is quiet.
    std::fs::remove_file(crate::damage::prev_path(&p)).expect("remove prev");
    std::fs::write(&p, serde_json::to_vec(&v).expect("json")).expect("write");
    let (mut store, s) = RigStore::open(&p);
    let d = store.take_damage().expect("damage");
    assert!(
        d.reason
            .contains("started without max_level_dbfs, artnet_fade"),
        "{}",
        d.reason
    );
    assert_eq!(s.max_level_dbfs, None);
    assert_eq!(
        start_level(s.max_level_dbfs, OutputsReach::Loudspeakers),
        UNSTORED_START_DBFS
    );
    assert_eq!(s.outputs, vec![label(1, "Main R")]);
}

/// A copy holding a level is above a write of none: a simulated daemon writing the
/// file's own none replaces the copy too, so a torn file cannot bring a level back.
#[test]
fn a_copy_with_a_level_is_above_a_write_of_none() {
    assert!(copy_above(Some(Some(-30.0)), None));
    assert!(!copy_above(Some(None), None));
    assert!(!copy_above(None, None));
    assert!(copy_above(Some(Some(-30.0)), Some(-40.0)));
    assert!(!copy_above(Some(Some(-50.0)), Some(-40.0)));
    assert!(copy_above(Some(None), Some(-40.0)));
    assert!(copy_above(None, Some(-40.0)));

    let dir = tempfile::tempdir().expect("tempdir");
    let p = dir.path().join("rig.json");
    let (store, _) = RigStore::open(&p);
    let loud = RigSettings {
        max_level_dbfs: Some(-30.0),
        ..RigSettings::default()
    };
    store.persist(&loud).expect("write");
    let prev = crate::damage::prev_path(&p);
    std::fs::copy(&p, &prev).expect("copy");
    let level = |p: &Path| {
        read_whole(&std::fs::read(p).expect("read"), upgrade::upgrade)
            .expect("whole")
            .max_level_dbfs
    };
    assert_eq!(level(&prev), Some(-50.0));
    let (mut store, _) = RigStore::open(&p);
    store.for_outputs(OutputsReach::Nothing, &RigSettings::default());
    store.persist(&loud).expect("write");
    assert_eq!((level(&p), level(&prev)), (None, None));
}

#[test]
fn upsert_sets_replaces_and_clears() {
    let cur = vec![label(0, "Main L"), label(2, "Fill")];
    let got = upsert_outputs(
        &cur,
        &[
            label(1, "Main R"),
            OutputSetup {
                channel: 2,
                label: None,
            },
            label(0, "Left"),
        ],
    );
    assert_eq!(got, vec![label(0, "Left"), label(1, "Main R")]);
}
