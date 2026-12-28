//! A state file of another format version at start (a deploy across a format change): the
//! daemon starts and meters without it, keeps it whole under its set-aside name, and says
//! so in `rig.damaged_files` as `other_version` with both versions, so that the operator
//! sees in the app and in `ac2 status` what this start runs without. The versions here
//! come from each format's own constant (`ac2d::RIG_SETTINGS_VERSION`,
//! `session::VERSION`, `rig_logs::VERSION`, `spl_log::VERSION`) or from a file the daemon wrote, never written
//! out, so that a format bump changes nothing in them. A file that cannot be renamed aside
//! is `set_aside_disk`'s.
#![allow(clippy::unwrap_used)]

use crate::common;
use crate::rig_file::VERSION as RIG_VERSION;
use crate::rig_meas::{log_total, rig_meter};
use ac2_proto::GenMaxLevelArgs;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ac2_proto::model::*;
use ac2_proto::spl_log;
use ac2_proto::units::*;
use ac2_proto::{Command, ErrorCode};
use ac2_traces::rig_logs::{self, MANIFEST as RIG_LOGS_MANIFEST, VERSION as RIG_LOGS_VERSION};
use ac2_traces::session::{FLOOR as SESSION_FLOOR, VERSION as SESSION_VERSION};
use ac2d::{AutosaveConfig, Daemon, Handle};
use common::*;

pub(crate) const T: Duration = Duration::from_secs(10);
pub(crate) const RIG_METER: MeasId = MeasId(1);

/// A daemon with every state file in `dir`; `hardware`: its outputs may reach loudspeakers,
/// so a start without a stored max level is quiet.
fn start(name: &str, dir: &Path, hardware: bool) -> (Handle, ac2_audio::FakeBackend) {
    start_with(name, dir, hardware, |_| {})
}

/// [`start`], `edit` changing the config before it.
pub(crate) fn start_with(
    name: &str,
    dir: &Path,
    hardware: bool,
    edit: impl FnOnce(&mut ac2d::DaemonConfig),
) -> (Handle, ac2_audio::FakeBackend) {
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
    edit(&mut cfg);
    (Daemon::start(cfg).unwrap(), backend)
}

/// The daemon meters: the stream opens and a new SPL meter logs. Returns the state then,
/// and shuts the daemon down.
pub(crate) fn meters(h: Handle, backend: &ac2_audio::FakeBackend) -> State {
    meters_with(h, backend, &[])
}

/// [`meters`], the meters `also` (already running) logging too.
fn meters_with(h: Handle, backend: &ac2_audio::FakeBackend, also: &[MeasId]) -> State {
    meters_for(h, backend, also, Duration::ZERO)
}

/// [`meters_with`], the daemon left running `linger` longer (real time, as the autosave's
/// wait is) before the state is taken.
pub(crate) fn meters_for(
    h: Handle,
    backend: &ac2_audio::FakeBackend,
    also: &[MeasId],
    linger: Duration,
) -> State {
    meters_then(h, backend, also, |_| std::thread::sleep(linger))
}

/// [`meters_with`], `then` run against the daemon once it meters, before the state is
/// taken.
pub(crate) fn meters_then(
    h: Handle,
    backend: &ac2_audio::FakeBackend,
    also: &[MeasId],
    then: impl FnOnce(&mut Client),
) -> State {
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
    while std::iter::once(id)
        .chain(also.iter().copied())
        .any(|m| log_total(&mut c, m) == 0)
    {
        assert!(Instant::now() < deadline, "the start never metered");
        run(&mut d, 0.5);
    }
    then(&mut c);
    let st = c.state();
    drop((c, sub));
    shutdown_driving(h, Some(d));
    st
}

/// The one entry, of `kind`, of another version: written by `found`, this build reading
/// `reads`.
pub(crate) fn entry(st: &State, kind: StateFile, found: u32, reads: u32) -> &DamagedFile {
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

pub(crate) fn shown(p: &Path) -> String {
    p.display().to_string()
}

/// Sets the `"version"` of the JSON file at `p` to `v`; returns the bytes written.
pub(crate) fn set_version(p: &Path, v: u32) -> Vec<u8> {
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

/// The autosave of a session format version older than the floor this build upgrades from:
/// the start is empty, and the whole directory is kept as `autosave.v<N>`.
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
    let found = SESSION_FLOOR - 1;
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

/// The rig meters' log directory of another rig logs format version: the meters come from
/// the rig settings and run; only their logs start anew, the old directory kept whole.
#[test]
fn rig_logs_of_another_version_are_reported_and_kept() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    provision_rig_meter(dir, rig_meter("Stage"));
    let found = RIG_LOGS_VERSION + 1;
    let bytes = set_version(&dir.join("rig-logs").join(RIG_LOGS_MANIFEST), found);

    let (h, backend) = start("set-aside-rig-logs", dir, false);
    // The rig meter logs rows anew, not only runs.
    let st = meters_with(h, &backend, &[RIG_METER]);
    let d = entry(&st, StateFile::RigLogs, found, RIG_LOGS_VERSION);
    let kept = dir.join(format!("rig-logs.v{found}"));
    assert_eq!(d.path, shown(&dir.join("rig-logs")));
    assert_eq!(d.set_aside_as, Some(shown(&kept)));
    assert_eq!(d.reason, "the rig meters' logs and Leq windows start anew");
    assert!(
        st.measurements
            .iter()
            .any(|m| m.id == RIG_METER && m.running)
    );
    assert_eq!(std::fs::read(kept.join(RIG_LOGS_MANIFEST)).unwrap(), bytes);
}

/// Rig logs of another version on a start with no rig meter (the rig settings gone): set
/// aside all the same, as a meter made later writes the folder.
#[test]
fn rig_logs_of_another_version_without_rig_meters_are_set_aside() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    provision_rig_meter(dir, rig_meter("Stage"));
    let found = RIG_LOGS_VERSION + 1;
    let bytes = set_version(&dir.join("rig-logs").join(RIG_LOGS_MANIFEST), found);
    std::fs::remove_file(dir.join("rig.json")).unwrap();

    let (h, backend) = start("set-aside-rig-logs-no-meter", dir, false);
    let st = meters(h, &backend);
    let d = entry(&st, StateFile::RigLogs, found, RIG_LOGS_VERSION);
    let kept = dir.join(format!("rig-logs.v{found}"));
    assert_eq!(d.set_aside_as, Some(shown(&kept)));
    assert_eq!(std::fs::read(kept.join(RIG_LOGS_MANIFEST)).unwrap(), bytes);
}

/// Rig logs of this version whose manifest is cut short past its version, on a start with
/// no rig meter: read all the same (not judged by the head alone), and set aside damaged.
#[test]
fn damaged_rig_logs_without_rig_meters_are_set_aside() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    provision_rig_meter(dir, rig_meter("Stage"));
    let m = dir.join("rig-logs").join(RIG_LOGS_MANIFEST);
    let text = std::fs::read_to_string(&m).unwrap();
    let cut = &text[..text.len() / 2];
    assert!(
        cut.contains(&format!("\"version\": {RIG_LOGS_VERSION}")),
        "{cut}"
    );
    std::fs::write(&m, cut).unwrap();
    let _ = std::fs::remove_file(dir.join("rig-logs").join(rig_logs::PREV_MANIFEST));
    std::fs::remove_file(dir.join("rig.json")).unwrap();

    let (h, backend) = start("damaged-rig-logs-no-meter", dir, false);
    let st = meters(h, &backend);
    let [d] = st.rig.damaged_files.as_slice() else {
        panic!("{:?}", st.rig.damaged_files)
    };
    assert_eq!(
        (d.kind, d.cause),
        (StateFile::RigLogs, SetAsideCause::Damaged)
    );
    let to = d.set_aside_as.clone().expect("set aside");
    let to = Path::new(&to);
    assert!(to.to_string_lossy().contains("rig-logs.damaged"), "{to:?}");
    assert_eq!(
        std::fs::read_to_string(dir.join(to.file_name().unwrap()).join(RIG_LOGS_MANIFEST)).unwrap(),
        cut
    );
}

/// Rig logs of this version on a start with no rig meter (the rig settings gone): the logs
/// of meters that no longer exist are set aside, never swept by the writes a meter made
/// later asks for (the second of which no longer keeps the manifest read at start).
#[test]
fn logs_of_meters_gone_are_set_aside_not_swept() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    provision_rig_meter(dir, with_bands(rig_meter("Stage")));
    let logs = dir.join("rig-logs");
    let l = log_with_bands(dir, "set-aside-gone-seed", &logs, RIG_METER);
    let mut files = vec![std::fs::read(logs.join(&l.file)).unwrap()];
    files.extend(l.companions.iter().map(|(_, b)| b.clone()));
    std::fs::remove_file(dir.join("rig.json")).unwrap();

    let (h, _backend) = start("set-aside-gone", dir, false);
    let (mut c, sub) = connect(&h, &[]);
    assert_eq!(c.state().rig.damaged_files, [], "nothing moved at start");
    // The manifest names files only: a write is seen by what it no longer names, the
    // second one rotating the manifest read at start out of the previous copy too.
    let past = |name: &str| {
        rig_logs::read_manifest_named(&logs, name)
            .is_ok_and(|m| m.logs.iter().all(|e| e.file != l.file))
    };
    for (name, rotated) in [
        ("One", rig_logs::MANIFEST),
        ("Two", rig_logs::PREV_MANIFEST),
    ] {
        c.ok(Command::MeasCreate {
            config: rig_meter(name),
        });
        let deadline = Instant::now() + T;
        while !(past(rig_logs::MANIFEST) && past(rotated)) {
            assert!(Instant::now() < deadline, "{name} never written");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    // Nothing is damaged: the journal alone says where they went.
    assert_eq!(c.state().rig.damaged_files, []);
    drop((c, sub));
    h.shutdown();
    let found = files_under(dir);
    for bytes in &files {
        let at: Vec<_> = found
            .iter()
            .filter(|(_, b)| *b == bytes)
            .map(|(p, _)| p)
            .collect();
        let [p] = at.as_slice() else {
            panic!("{} copies kept: {at:?}", at.len())
        };
        assert!(
            p.to_string_lossy().contains(".unnamed-"),
            "kept under a set-aside name: {}",
            p.display()
        );
    }
    // The manifest written names what is there: the next start reports nothing.
    let (h, _backend) = start("set-aside-gone-again", dir, false);
    let (mut c, sub) = connect(&h, &[]);
    assert_eq!(c.state().rig.damaged_files, []);
    drop((c, sub));
    h.shutdown();
}

/// Every file under `dir`, by path.
fn files_under(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    let mut walk = vec![dir.to_owned()];
    while let Some(d) = walk.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk.push(p);
            } else if let Ok(b) = std::fs::read(&p) {
                found.insert(p, b);
            }
        }
    }
    found
}

/// The names in `dir` that begin with `rig-logs`.
fn rig_logs_names(dir: &Path) -> Vec<String> {
    let mut n: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("rig-logs"))
        .collect();
    n.sort();
    n
}

/// Rig logs with their meters gone from the rig settings: `dir`'s rig.json removed (and
/// returned) after a meter logged.
fn logs_without_meters(dir: &Path, name: &str) -> Vec<u8> {
    provision_rig_meter(dir, with_bands(rig_meter("Stage")));
    log_with_bands(dir, name, &dir.join("rig-logs"), RIG_METER);
    let rig = std::fs::read(dir.join("rig.json")).unwrap();
    std::fs::remove_file(dir.join("rig.json")).unwrap();
    rig
}

/// Starts without rig meters, one after another, leave the rig logs exactly as they are:
/// nothing renamed or reported.
#[test]
fn starts_without_rig_meters_leave_their_logs_as_they_are() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    logs_without_meters(dir, "no-meter-seed");
    let logs = dir.join("rig-logs");
    let (before, names) = (files_under(&logs), rig_logs_names(dir));
    for run in ["no-meter-1", "no-meter-2"] {
        let (h, _backend) = start(run, dir, false);
        let (mut c, sub) = connect(&h, &[]);
        assert_eq!(c.state().rig.damaged_files, [], "{run}");
        drop((c, sub));
        h.shutdown();
        assert_eq!(files_under(&logs), before, "{run}");
        assert_eq!(rig_logs_names(dir), names, "{run}");
    }
}

/// A rig-logs manifest of this version whose body does not read, beside a good previous one, at a
/// start without rig meters: read as with meters (the damaged one set aside, the previous
/// one restored), so that a write of a meter made later never renames the damaged one
/// over the previous one.
#[test]
fn a_damaged_manifest_beside_a_good_previous_is_set_aside_without_meters() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    logs_without_meters(dir, "cut-manifest-seed");
    let logs = dir.join("rig-logs");
    let (cur, prev) = (
        logs.join(rig_logs::MANIFEST),
        logs.join(rig_logs::PREV_MANIFEST),
    );
    std::fs::copy(&cur, &prev).unwrap();
    let good = std::fs::read(&prev).unwrap();
    // Its head reads; what it holds does not.
    let mut v: serde_json::Value = serde_json::from_slice(&good).unwrap();
    v["logs"] = serde_json::json!("cut");
    let cut = serde_json::to_vec(&v).unwrap();
    std::fs::write(&cur, &cut).unwrap();
    assert_eq!(v["version"], RIG_LOGS_VERSION, "a head of this version");
    let (h, _backend) = start("cut-manifest", dir, false);
    let (mut c, sub) = connect(&h, &[]);
    // The start has read the folder once the state answers.
    let st = c.state();
    let [d] = st.rig.damaged_files.as_slice() else {
        panic!("{:?}", st.rig.damaged_files)
    };
    assert_eq!(d.kind, StateFile::RigLogs);
    assert!(
        d.reason.ends_with("; the damaged logs.json was set aside"),
        "nothing restored without a meter: {}",
        d.reason
    );
    let aside: Vec<_> = files_under(&logs)
        .into_iter()
        .filter(|(_, b)| *b == cut)
        .map(|(p, _)| p)
        .collect();
    let [aside] = aside.as_slice() else {
        panic!("{aside:?}")
    };
    assert!(
        aside
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("logs.json.damaged"),
        "{}",
        aside.display()
    );
    assert_eq!(std::fs::read(&prev).unwrap(), good);
    c.ok(Command::MeasCreate {
        config: rig_meter("One"),
    });
    let deadline = Instant::now() + T;
    while rig_logs::read_manifest(&logs).is_err() {
        assert!(Instant::now() < deadline, "never written");
        std::thread::sleep(Duration::from_millis(20));
    }
    // The writes rotated what they wrote, never the damaged one, which stays aside.
    assert_ne!(std::fs::read(&prev).unwrap(), cut);
    assert_eq!(std::fs::read(aside).unwrap(), cut);
    drop((c, sub));
    h.shutdown();
}

/// Rig meters put back in the rig settings after a run without them (no meter made): the
/// meter carries its log on.
#[test]
fn rig_meters_put_back_carry_their_logs_on() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let rig = logs_without_meters(dir, "put-back-seed");
    let (h, _backend) = start("put-back-none", dir, false);
    h.shutdown();
    std::fs::write(dir.join("rig.json"), rig).unwrap();
    let (h, _backend) = start("put-back", dir, false);
    let (mut c, sub) = connect(&h, &[]);
    assert_eq!(c.state().rig.damaged_files, []);
    assert!(crate::rig_meas::log_total(&mut c, RIG_METER) >= 3);
    drop((c, sub));
    h.shutdown();
}

/// A meter config with band Leq, so that its log has a band log beside it.
fn with_bands(mut config: MeasConfig) -> MeasConfig {
    if let MeasKind::Spl { config } = &mut config.kind {
        config.bands = Some(Box::new(BandLeqPreset::Finland545Lf.apply(None)));
    }
    config
}

/// An SPL log on disk with what belongs with it: the files relative to its directory and
/// the bytes of its band log and high-water mark.
struct Logged {
    dir: PathBuf,
    file: String,
    companions: [(String, Vec<u8>); 2],
}

/// A run in which `meas` (already in the rig settings or the autosave, running) logs rows
/// and band rows into `logs`; the log, its band log and its mark are then there.
fn log_with_bands(dir: &Path, name: &str, logs: &Path, meas: MeasId) -> Logged {
    let (h, backend) = start(name, dir, false);
    let (mut c, sub) = connect(&h, &[]);
    c.ok(Command::StreamOpen {
        config: stream(false),
    });
    // Restored stopped or running, it runs now.
    let _ = c.call(Command::MeasStart { meas });
    let mut d = driver(&backend);
    let deadline = Instant::now() + T;
    while log_total(&mut c, meas) < 3 {
        assert!(Instant::now() < deadline, "the meter never logged");
        run(&mut d, 0.5);
    }
    drop((c, sub));
    shutdown_driving(h, Some(d));
    let entries = rig_logs::read_manifest(logs).map_or_else(
        |_| ac2_traces::session::read_manifest(logs).unwrap().spl_logs,
        |m| m.files(),
    );
    let l = entries.iter().find(|l| l.meas == meas).unwrap();
    let bands = l.bands.clone().expect("a band log");
    let mark = ac2_traces::log_mark::rel_of(&l.file);
    let bytes = |rel: &str| std::fs::read(logs.join(rel)).unwrap();
    Logged {
        dir: logs.to_owned(),
        file: l.file.clone(),
        companions: [(bands.clone(), bytes(&bands)), (mark.clone(), bytes(&mark))],
    }
}

/// `e`'s reason names where the band log and mark of its log went: into `unnamed`, each
/// moved whole out of `spl/` with its path flattened into the name.
fn names_companions(e: &DamagedFile, l: &Logged, unnamed: &str) {
    let name = |rel: &str| {
        Path::new(rel)
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned()
    };
    assert!(
        e.reason.contains("; not read with it, set aside: "),
        "{}",
        e.reason
    );
    let at = l.dir.with_file_name(unnamed);
    for (rel, bytes) in &l.companions {
        let moved: Vec<_> = std::fs::read_dir(&at)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(&format!("{}.unnamed", rel.replace('/', "_"))))
            .collect();
        assert_eq!(moved.len(), 1, "{rel}: {moved:?}");
        assert!(
            e.reason
                .contains(&format!("{} as {unnamed}/{}", name(rel), moved[0])),
            "{}",
            e.reason
        );
        assert_eq!(&std::fs::read(at.join(&moved[0])).unwrap(), bytes);
    }
}

/// Rewrites the log's header to the log format version `found`; returns the text.
fn old_log(l: &Logged, found: u32) -> String {
    let path = l.dir.join(&l.file);
    let old = std::fs::read_to_string(&path).unwrap().replacen(
        spl_log::HEADER_LINE,
        &format!("{}{found}", spl_log::HEADER_PREFIX),
        1,
    );
    std::fs::write(&path, &old).unwrap();
    old
}

/// A rig SPL log of another log format version: moved whole into
/// `rig-logs.old-version-files/`; its band log and high-water mark, then not read, are set
/// aside with it, and the one entry names where each went.
#[test]
fn an_spl_log_of_another_version_is_reported_with_what_went_with_it() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    provision_rig_meter(dir, with_bands(rig_meter("Stage")));
    let logs = dir.join("rig-logs");
    let l = log_with_bands(dir, "set-aside-spl-log-seed", &logs, RIG_METER);
    let found = spl_log::OLDEST_READ - 1;
    let old = old_log(&l, found);

    let (h, backend) = start("set-aside-spl-log", dir, false);
    let st = meters(h, &backend);
    let e = entry(&st, StateFile::SplLog, found, spl_log::VERSION);
    assert_eq!(e.path, shown(&logs.join(&l.file)));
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
    assert!(
        e.reason.starts_with(
            "left out as plain CSV of its own version; the meter starts a new log; not read \
             with it, set aside: "
        ),
        "{}",
        e.reason
    );
    names_companions(e, &l, "rig-logs.unnamed-files");
}

/// The same in the session's autosave: a session meter's log of another log format
/// version, its band log and mark set aside by the autosave's own start.
#[test]
fn an_autosaved_spl_log_of_another_version_names_what_went_with_it() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (h, _backend) = start("set-aside-autosave-log-meter", dir, false);
    let (mut c, _sub) = connect(&h, &[]);
    c.ok(Command::MeasCreate {
        config: with_bands(spl("hall", 1)),
    });
    let id = c
        .state()
        .measurements
        .iter()
        .find(|m| m.config.name == "hall")
        .unwrap()
        .id;
    c.ok(Command::MeasStart { meas: id });
    drop(c);
    h.shutdown();
    let logs = dir.join("autosave");
    let l = log_with_bands(dir, "set-aside-autosave-log-seed", &logs, id);
    let found = spl_log::OLDEST_READ - 1;
    old_log(&l, found);

    let (h, backend) = start("set-aside-autosave-log", dir, false);
    let st = meters(h, &backend);
    let e = entry(&st, StateFile::SplLog, found, spl_log::VERSION);
    assert_eq!(e.path, shown(&logs.join(&l.file)));
    names_companions(e, &l, "autosave.unnamed-files");
}

/// A damaged rig SPL log: its band log and mark, not read with it, are named the same way.
#[test]
fn a_damaged_spl_log_names_what_went_with_it() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    provision_rig_meter(dir, with_bands(rig_meter("Stage")));
    let logs = dir.join("rig-logs");
    let l = log_with_bands(dir, "set-aside-damaged-log-seed", &logs, RIG_METER);
    std::fs::write(logs.join(&l.file), b"not a log at all\n").unwrap();

    let (h, backend) = start("set-aside-damaged-log", dir, false);
    let st = meters(h, &backend);
    assert_eq!(st.rig.damaged_files.len(), 1, "{:?}", st.rig.damaged_files);
    let e = &st.rig.damaged_files[0];
    assert_eq!(
        (e.kind, e.cause),
        (StateFile::SplLog, SetAsideCause::Damaged)
    );
    assert_eq!(e.path, shown(&logs.join(&l.file)));
    names_companions(e, &l, "rig-logs.unnamed-files");
}

/// `rig.json` of a version neither current nor the previous one, in `dir`; returns its
/// path, bytes and version.
pub(crate) fn old_rig_json(dir: &Path) -> (PathBuf, Vec<u8>, u32) {
    let found = RIG_VERSION - 2;
    let file = dir.join("rig.json");
    let bytes = serde_json::to_vec_pretty(&serde_json::json!({
        "format": "ac2-rig-settings",
        "version": found,
        "ceiling_dbfs": -30.0,
    }))
    .unwrap();
    std::fs::write(&file, &bytes).unwrap();
    (file, bytes, found)
}

/// What the daemon says of a level, as the entry does.
fn dbfs(l: Dbfs) -> String {
    format!("{:.1}", l.0).replace('-', "\u{2212}")
}

/// What the rig settings' loss takes with it, as the entry ends.
pub(crate) const LOST: &str = "the rig meters, output labels,";

/// Sets the max level, typed twice.
pub(crate) fn max_level(c: &mut Client, dbfs: f64) -> Result<Generator, ErrorCode> {
    c.call(Command::GenMaxLevel(GenMaxLevelArgs {
        max_level: Dbfs(dbfs),
        confirm: Some(Dbfs(dbfs)),
    }))
    .map(|r| r.generator())
    .map_err(|e| e.code)
}

/// `rig.json` of another version on a rig whose outputs may reach loudspeakers: nothing is
/// read from it, the start is quiet, and the entry says the level the start began at, a
/// fact that a raise afterwards leaves true.
#[test]
fn rig_settings_of_another_version_say_the_max_level_the_start_began_at() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (file, bytes, found) = old_rig_json(dir);

    let (h, backend) = start("set-aside-rig-json", dir, true);
    let (mut c, _sub) = connect(&h, &[]);
    assert_eq!(c.state().generator.max_level, Dbfs(-50.0));
    assert_eq!(max_level(&mut c, -40.0).unwrap().max_level, Dbfs(-40.0));
    drop(c);
    let st = meters(h, &backend);
    assert_eq!(st.generator.max_level, Dbfs(-40.0));
    let d = entry(&st, StateFile::RigSettings, found, RIG_VERSION);
    let kept = dir.join(format!("rig.json.v{found}"));
    assert_eq!(d.path, shown(&file));
    assert_eq!(d.set_aside_as, Some(shown(&kept)));
    assert_eq!(d.start_max_level, Some(Dbfs(-50.0)));
    assert!(
        d.reason.starts_with(&format!(
            "no max level read: this start began at −50.0 dBFS; {LOST}"
        )),
        "{}",
        d.reason
    );
    assert_eq!(std::fs::read(&kept).unwrap(), bytes);
}

/// The same on a simulated rig, which starts at its own max level: the entry names that.
#[test]
fn rig_settings_of_another_version_on_a_simulated_rig_say_its_level() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (_, _, found) = old_rig_json(dir);
    let (h, backend) = start("set-aside-rig-json-sim", dir, false);
    let st = meters(h, &backend);
    let began = st.generator.max_level;
    let d = entry(&st, StateFile::RigSettings, found, RIG_VERSION);
    assert_eq!(d.start_max_level, Some(began));
    assert!(
        d.reason.starts_with(&format!(
            "no max level read: this start began at {} dBFS; {LOST}",
            dbfs(began)
        )),
        "{}",
        d.reason
    );
}

/// A mic curve to import.
pub(crate) fn curve() -> ac2_proto::CalCurveImportArgs {
    ac2_proto::CalCurveImportArgs {
        mic: "M30".into(),
        label: None,
        file_name: "c.txt".into(),
        content: Blob(b"* test mic\n20 0\n1000 0\n4000 0\n8000 6\n24000 6\n".to_vec()),
        channel: None,
    }
}

/// The calibration store of another version: an empty store, the old one kept whole.
#[test]
fn a_calibration_store_of_another_version_is_reported_and_kept() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (h, _backend) = start("set-aside-cal-seed", dir, false);
    let (mut c, _sub) = connect(&h, &[]);
    c.ok(Command::CalCurveImport(curve()));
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
    assert_eq!(
        d.reason,
        "started with an empty store: every calibration and mic curve must be made or \
         imported again"
    );
    assert!(st.mics.is_empty(), "{:?}", st.mics);
    assert_eq!(std::fs::read(&kept).unwrap(), bytes);
}
