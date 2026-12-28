use super::*;

use ac2_proto::spl_log::{SplLogInfo, export_csv};
use ac2_proto::units::{MeasId, WallNs};

fn entry(meas: u32) -> LogFiles {
    LogFiles {
        meas: MeasId(meas),
        file: format!("spl/1-{meas}.csv"),
        bands: None,
    }
}

fn log_file(dir: &Path, e: &LogFiles) {
    let info = SplLogInfo {
        meas: e.meas,
        name: "FOH".into(),
        input: 2,
        mic: None,
        curve: ac2_proto::model::LogCurve::None,
        zone: "UTC".into(),
        started: WallNs(1_790_000_000_000_000_000),
    };
    fs::create_dir_all(dir.join(SPL_DIR)).unwrap();
    fs::write(dir.join(&e.file), export_csv(&info, &[])).unwrap();
}

#[test]
fn a_manifest_reads_back_as_written() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("rig-logs");
    let m = Manifest::new(vec![
        entry(3),
        LogFiles {
            bands: Some("spl/1-4.bands.csv".into()),
            ..entry(4)
        },
    ]);
    write(&dir, &m, &[]).unwrap();
    assert_eq!(read_manifest(&dir).unwrap(), m);
    let json: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join(MANIFEST)).unwrap()).unwrap();
    assert_eq!(json["format"], FORMAT);
    assert_eq!(json["version"], VERSION);
}

/// The manifest's exact text. It fails on any change of the shape written, the entry's
/// fields or how a meter's id is written included: such a change needs [`VERSION`] bumped,
/// as a host's daemon of the other version cannot read it and sets every rig meter's log
/// aside.
#[test]
fn the_manifest_text_is_its_version_one_shape() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("rig-logs");
    let m = Manifest::new(vec![
        entry(3),
        LogFiles {
            bands: Some("spl/1-4.bands.csv".into()),
            ..entry(4)
        },
    ]);
    write(&dir, &m, &[]).unwrap();
    let text = String::from_utf8(fs::read(dir.join(MANIFEST)).unwrap()).unwrap();
    assert_eq!(VERSION, 1, "a new version: write its shape here");
    let want = r#"{
  "format": "ac2-rig-logs",
  "version": 1,
  "logs": [
    {
      "meas": 3,
      "file": "spl/1-3.csv",
      "bands": null
    },
    {
      "meas": 4,
      "file": "spl/1-4.csv",
      "bands": "spl/1-4.bands.csv"
    }
  ]
}"#;
    assert_eq!(
        text, want,
        "logs.json changed shape: bump rig_logs::VERSION, or keep the shape"
    );
}

#[test]
fn an_unknown_field_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    fs::write(
        dir.join(MANIFEST),
        format!(r#"{{"format":"{FORMAT}","version":{VERSION},"logs":[],"meters":[]}}"#),
    )
    .unwrap();
    assert!(matches!(
        read_manifest(dir),
        Err(RigLogsError::Corrupt { .. })
    ));
}

#[test]
fn another_version_is_named() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    fs::write(
        dir.join(MANIFEST),
        format!(
            r#"{{"format":"{FORMAT}","version":{},"shape":"new"}}"#,
            VERSION + 1
        ),
    )
    .unwrap();
    let e = read_manifest(dir).unwrap_err();
    assert_eq!(
        e,
        RigLogsError::Version {
            path: dir.join(MANIFEST),
            found: VERSION + 1
        }
    );
}

#[test]
fn a_session_manifest_is_not_a_rig_logs_manifest() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    fs::write(
        dir.join(MANIFEST),
        br#"{"format":"ac2-session","version":1}"#,
    )
    .unwrap();
    assert!(matches!(
        read_manifest(dir),
        Err(RigLogsError::NotRigLogs(_))
    ));
}

#[test]
fn files_outside_the_folder_or_two_logs_of_a_meter_are_damage() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    for logs in [
        vec![LogFiles {
            file: "../x.csv".into(),
            ..entry(1)
        }],
        vec![LogFiles {
            bands: Some("/etc/x".into()),
            ..entry(1)
        }],
        vec![entry(1), entry(1)],
    ] {
        fs::write(
            dir.join(MANIFEST),
            serde_json::to_vec(&Manifest::new(logs)).unwrap(),
        )
        .unwrap();
        assert!(
            matches!(read_manifest(dir), Err(RigLogsError::Corrupt { .. })),
            "{:?}",
            read_manifest(dir)
        );
    }
}

/// A cut that tore the current manifest leaves the previous one whole, naming the files it
/// named: the second write renamed the first aside before writing.
#[test]
fn a_torn_current_manifest_leaves_the_previous_one() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("rig-logs");
    let first = Manifest::new(vec![entry(1)]);
    log_file(&dir, &entry(1));
    write(&dir, &first, &[]).unwrap();
    log_file(&dir, &entry(2));
    write(&dir, &Manifest::new(vec![entry(2)]), &[]).unwrap();
    assert_eq!(read_manifest_named(&dir, PREV_MANIFEST).unwrap(), first);
    fs::write(dir.join(MANIFEST), b"{\"format\":\"ac2-rig").unwrap();
    assert!(matches!(
        read_manifest(&dir),
        Err(RigLogsError::Corrupt { .. })
    ));
    let (logs, on_disk, dropped) = load_lenient(&dir, PREV_MANIFEST).unwrap();
    assert!(dropped.is_empty(), "{dropped:?}");
    assert_eq!(logs.len(), 1);
    assert_eq!(on_disk[0].file, entry(1).file);
    // Both logs are still there: the previous manifest's files outlive a write.
    assert!(dir.join(entry(1).file).is_file());
    assert!(dir.join(entry(2).file).is_file());
}

/// A write removes the files neither manifest names, but never one set aside in place or
/// one the caller keeps (a file whose set-aside failed).
#[test]
fn a_write_sweeps_only_what_nothing_keeps() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("rig-logs");
    let spl = dir.join(SPL_DIR);
    fs::create_dir_all(&spl).unwrap();
    for f in ["stray.csv", "old.csv.v3-1790000000", "kept.csv"] {
        fs::write(spl.join(f), b"x").unwrap();
    }
    write(&dir, &Manifest::new(Vec::new()), &["spl/kept.csv".into()]).unwrap();
    assert!(!spl.join("stray.csv").exists());
    assert!(spl.join("old.csv.v3-1790000000").is_file());
    assert!(spl.join("kept.csv").is_file());
}

/// A log that does not read costs only itself; its meter's other files are named with it.
#[test]
fn a_damaged_log_costs_only_itself() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("rig-logs");
    log_file(&dir, &entry(1));
    fs::write(dir.join(entry(2).file), b"garbage").unwrap();
    write(&dir, &Manifest::new(vec![entry(1), entry(2)]), &[]).unwrap();
    let (logs, _, dropped) = load_lenient(&dir, MANIFEST).unwrap();
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0].info.meas, MeasId(1));
    assert_eq!(
        logs[0].info.input, 2,
        "the header's, until the rig settings say"
    );
    assert_eq!(dropped.len(), 1);
    assert_eq!(dropped[0].file, entry(2).file);
}
