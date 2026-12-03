//! A state file of another format version at start (a deploy across a format change): the
//! daemon starts and meters without it, keeps it whole under its set-aside name, and says
//! so in `rig.damaged_files` as `other_version` with both versions, so that the operator
//! sees in the app and in `ac2 status` what this start runs without. The versions here are
//! taken from each format's own constant, never written out, so that a format bump changes
//! nothing in them.
#![allow(clippy::unwrap_used)]

use crate::common;
use crate::rig_file::VERSION as RIG_VERSION;
use crate::rig_meas::{log_total, rig_meter};

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ac2_proto::Command;
use ac2_proto::model::*;
use ac2_proto::spl_log;
use ac2_proto::units::*;
use ac2_traces::session::VERSION as SESSION_VERSION;
use ac2d::{AutosaveConfig, Daemon, Handle};
use common::*;

const T: Duration = Duration::from_secs(10);
const RIG_METER: MeasId = MeasId(1);

/// A daemon with every state file in `dir`; `hardware`: its outputs may reach loudspeakers,
/// so a start without a stored max level is quiet.
fn start(name: &str, dir: &Path, hardware: bool) -> (Handle, ac2_audio::FakeBackend) {
    init_log();
    let backend = manual_rig();
    let listen = inproc(&unique(name));
    let mut cfg = if hardware {
        hardware_config(backend.clone(), listen)
    } else {
        config(backend.clone(), listen)
    };
    cfg.lease_expiry = Duration::from_secs(60);
    cfg.session_dir = Some(dir.join("sessions"));
    cfg.rig_settings = Some(dir.join("rig.json"));
    cfg.rig_id = ac2d::config::RigIdSource::File(dir.join("rig-id"));
    cfg.rig_logs = Some(dir.join("rig-logs"));
    cfg.cal_store = Some(dir.join("calibrations.json"));
    cfg.autosave = Some(AutosaveConfig {
        dir: dir.join("autosave"),
        restore: true,
    });
    (Daemon::start(cfg).unwrap(), backend)
}

/// The daemon meters: the stream opens and a new SPL meter logs. Returns the state then,
/// and shuts the daemon down.
fn meters(h: Handle, backend: &ac2_audio::FakeBackend) -> State {
    let (mut c, sub) = connect(&h, &[]);
    c.ok(Command::StreamOpen {
        config: stream(false),
    });
    c.ok(Command::MeasCreate {
        config: spl("check", 1),
    });
    let id = c
        .state()
        .measurements
        .iter()
        .find(|m| m.config.name == "check")
        .unwrap()
        .id;
    c.ok(Command::MeasStart { meas: id });
    let mut d = driver(backend);
    let deadline = Instant::now() + T;
    while log_total(&mut c, id) == 0 {
        assert!(Instant::now() < deadline, "the start never metered");
        run(&mut d, 0.5);
    }
    let st = c.state();
    drop((c, sub));
    shutdown_driving(h, Some(d));
    st
}

/// The one entry, of `kind`, of another version: written by `found`, this build reading
/// `reads`.
fn entry(st: &State, kind: StateFile, found: u32, reads: u32) -> &DamagedFile {
    assert_eq!(st.rig.damaged_files.len(), 1, "{:?}", st.rig.damaged_files);
    let d = &st.rig.damaged_files[0];
    assert_eq!(d.kind, kind, "{d:?}");
    assert_eq!(
        d.cause,
        SetAsideCause::OtherVersion { found, reads },
        "{d:?}"
    );
    d
}

fn shown(p: &Path) -> String {
    p.display().to_string()
}

/// Sets the `"version"` of the JSON file at `p` to `v`; returns the bytes written.
fn set_version(p: &Path, v: u32) -> Vec<u8> {
    let mut j: serde_json::Value = serde_json::from_slice(&std::fs::read(p).unwrap()).unwrap();
    j["version"] = serde_json::json!(v);
    let bytes = serde_json::to_vec_pretty(&j).unwrap();
    std::fs::write(p, &bytes).unwrap();
    bytes
}

/// A first run that leaves a rig meter (running) in the rig settings and its log manifest.
fn provision_rig_meter(dir: &Path, config: MeasConfig) {
    let (h, _backend) = start("set-aside-provision", dir, false);
    let (mut c, _sub) = connect(&h, &[]);
    c.ok(Command::MeasCreate { config });
    c.ok(Command::MeasStart { meas: RIG_METER });
    drop(c);
    h.shutdown();
}

/// The autosave of another session format version: the start is empty, and the whole
/// directory is kept as `autosave.v<N>`.
#[test]
fn an_autosave_of_another_version_is_reported_and_kept() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (h, _backend) = start("set-aside-autosave-seed", dir, false);
    let (mut c, _sub) = connect(&h, &[]);
    c.ok(Command::MeasCreate {
        config: spl("seeded", 1),
    });
    drop(c);
    h.shutdown();
    let found = SESSION_VERSION - 1;
    let bytes = set_version(&dir.join("autosave/session.json"), found);

    let (h, backend) = start("set-aside-autosave", dir, false);
    let st = meters(h, &backend);
    let d = entry(&st, StateFile::Autosave, found, SESSION_VERSION);
    let kept = dir.join(format!("autosave.v{found}"));
    assert_eq!(d.path, shown(&dir.join("autosave")));
    assert_eq!(d.set_aside_as, Some(shown(&kept)));
    assert_eq!(d.reason, "started with an empty session");
    assert!(st.measurements.iter().all(|m| m.config.name != "seeded"));
    assert_eq!(std::fs::read(kept.join("session.json")).unwrap(), bytes);
}

/// The rig meters' log directory of another session format version: the meters come from
/// the rig settings and run; only their logs start anew, the old directory kept whole.
#[test]
fn rig_logs_of_another_version_are_reported_and_kept() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    provision_rig_meter(dir, rig_meter("Stage"));
    let found = SESSION_VERSION - 1;
    let bytes = set_version(&dir.join("rig-logs/session.json"), found);

    let (h, backend) = start("set-aside-rig-logs", dir, false);
    let st = meters(h, &backend);
    let d = entry(&st, StateFile::RigLogs, found, SESSION_VERSION);
    let kept = dir.join(format!("rig-logs.v{found}"));
    assert_eq!(d.path, shown(&dir.join("rig-logs")));
    assert_eq!(d.set_aside_as, Some(shown(&kept)));
    assert_eq!(d.reason, "the rig meters' logs and Leq windows start anew");
    assert!(
        st.measurements
            .iter()
            .any(|m| m.id == RIG_METER && m.running)
    );
    assert_eq!(std::fs::read(kept.join("session.json")).unwrap(), bytes);
}

/// A rig SPL log of another log format version: moved whole into
/// `rig-logs.old-version-files/`; its band log and high-water mark, then not read, are set
/// aside with it, and the one entry names where each went.
#[test]
fn an_spl_log_of_another_version_is_reported_with_what_went_with_it() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let mut meter = rig_meter("Stage");
    if let MeasKind::Spl { config } = &mut meter.kind {
        config.bands = Some(Box::new(BandLeqPreset::Finland545Lf.apply(None)));
    }
    provision_rig_meter(dir, meter);
    // A run that logs rows and band rows, so the log, its band log and its mark are there.
    let (h, backend) = start("set-aside-spl-log-seed", dir, false);
    let (mut c, sub) = connect(&h, &[]);
    c.ok(Command::StreamOpen {
        config: stream(false),
    });
    let mut d = driver(&backend);
    let deadline = Instant::now() + T;
    while log_total(&mut c, RIG_METER) < 3 {
        assert!(Instant::now() < deadline, "the rig meter never logged");
        run(&mut d, 0.5);
    }
    drop((c, sub));
    shutdown_driving(h, Some(d));
    let logs = dir.join("rig-logs");
    let m = ac2_traces::session::read_manifest(&logs).unwrap();
    let file = m.spl_logs[0].file.clone();
    let bands = m.spl_logs[0].bands.clone().expect("a band log");
    let mark = ac2_traces::log_mark::rel_of(&file);
    let band_bytes = std::fs::read(logs.join(&bands)).unwrap();
    let mark_bytes = std::fs::read(logs.join(&mark)).unwrap();
    let found = spl_log::VERSION - 1;
    let old = std::fs::read_to_string(logs.join(&file)).unwrap().replacen(
        spl_log::HEADER_LINE,
        &format!("{}{found}", spl_log::HEADER_PREFIX),
        1,
    );
    std::fs::write(logs.join(&file), &old).unwrap();

    let (h, backend) = start("set-aside-spl-log", dir, false);
    let st = meters(h, &backend);
    let e = entry(&st, StateFile::SplLog, found, spl_log::VERSION);
    assert_eq!(e.path, shown(&logs.join(&file)));
    let aside = PathBuf::from(e.set_aside_as.clone().expect("set aside"));
    assert_eq!(
        aside.parent(),
        Some(dir.join("rig-logs.old-version-files").as_path())
    );
    assert_eq!(std::fs::read_to_string(&aside).unwrap(), old, "kept whole");
    assert!(
        st.measurements
            .iter()
            .any(|m| m.id == RIG_METER && m.running)
    );
    let name = |rel: &str| {
        Path::new(rel)
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned()
    };
    assert!(
        e.reason.starts_with(
            "left out as plain CSV of its own version; the meter starts a new log; not read \
             with it, set aside: "
        ),
        "{}",
        e.reason
    );
    let unnamed = dir.join("rig-logs.unnamed-files");
    for (rel, bytes) in [(&bands, &band_bytes), (&mark, &mark_bytes)] {
        let moved: Vec<_> = std::fs::read_dir(&unnamed)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            // Moved out of `spl/`, its path flattened into the name.
            .filter(|n| n.starts_with(&format!("{}.unnamed", rel.replace('/', "_"))))
            .collect();
        assert_eq!(moved.len(), 1, "{rel}: {moved:?}");
        assert!(
            e.reason.contains(&format!(
                "{} as rig-logs.unnamed-files/{}",
                name(rel),
                moved[0]
            )),
            "{}",
            e.reason
        );
        assert_eq!(&std::fs::read(unnamed.join(&moved[0])).unwrap(), bytes);
    }
}

/// `rig.json` of a version neither current nor the previous one on a rig whose outputs
/// may reach loudspeakers: nothing is read from it, the start is quiet, and the entry says
/// which max level is in force and that it must be set again.
#[test]
fn rig_settings_of_another_version_say_the_max_level_in_force() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let found = RIG_VERSION - 2;
    let file = dir.join("rig.json");
    let bytes = serde_json::to_vec_pretty(&serde_json::json!({
        "format": "ac2-rig-settings",
        "version": found,
        "ceiling_dbfs": -30.0,
    }))
    .unwrap();
    std::fs::write(&file, &bytes).unwrap();

    let (h, backend) = start("set-aside-rig-json", dir, true);
    let st = meters(h, &backend);
    assert_eq!(st.generator.ceiling, Dbfs(-50.0));
    let d = entry(&st, StateFile::RigSettings, found, RIG_VERSION);
    let kept = dir.join(format!("rig.json.v{found}"));
    assert_eq!(d.path, shown(&file));
    assert_eq!(d.set_aside_as, Some(shown(&kept)));
    assert!(
        d.reason.starts_with(
            "nothing read from it: the system max level in force is −50.0 dBFS until it is \
             set again; the rig meters, output labels,"
        ),
        "{}",
        d.reason
    );
    assert_eq!(std::fs::read(&kept).unwrap(), bytes);
}

/// The calibration store of another version: an empty store, the old one kept whole.
#[test]
fn a_calibration_store_of_another_version_is_reported_and_kept() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (h, _backend) = start("set-aside-cal-seed", dir, false);
    let (mut c, _sub) = connect(&h, &[]);
    c.ok(Command::CalCurveImport(ac2_proto::CalCurveImportArgs {
        mic: "M30".into(),
        label: None,
        file_name: "c.txt".into(),
        content: Blob(b"* test mic\n20 0\n1000 0\n4000 0\n8000 6\n24000 6\n".to_vec()),
        channel: None,
    }));
    drop(c);
    h.shutdown();
    let store = dir.join("calibrations.json");
    let written: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&store).unwrap()).unwrap();
    let reads = u32::try_from(written["version"].as_u64().unwrap()).unwrap();
    let found = reads - 1;
    let bytes = set_version(&store, found);

    let (h, backend) = start("set-aside-cal", dir, false);
    let st = meters(h, &backend);
    let d = entry(&st, StateFile::Calibrations, found, reads);
    let kept = dir.join(format!("calibrations.json.v{found}"));
    assert_eq!(d.path, shown(&store));
    assert_eq!(d.set_aside_as, Some(shown(&kept)));
    assert!(st.mics.is_empty(), "{:?}", st.mics);
    assert_eq!(std::fs::read(&kept).unwrap(), bytes);
}
