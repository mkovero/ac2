//! `tools/release/deploy-check.sh` run for real against a daemon on the simulated rig with
//! its stores in a config and a data directory of the test's own: a capture compares clean
//! with nothing changed (also across a restart), each change it watches is named, and what
//! it cannot read fails as not checked.
#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use ac2_client::Endpoints;
use ac2d::{AutosaveConfig, DaemonConfig, Handle, RigIdSource};

use super::common::{self, fake_backend, rig_on};

fn script() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/release/deploy-check.sh")
}

/// Whether python3 runs here; the script needs it. Without it the test returns early, which
/// the runner counts as passed: the line on stderr says it did not run, and under CI (`CI`
/// set) a missing python3 fails the test instead, so CI never passes it unrun.
fn have_python() -> bool {
    let ok = Command::new("python3")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success());
    if !ok {
        assert!(
            std::env::var_os("CI").is_none(),
            "no python3 under CI; deploy-check.sh needs it"
        );
        eprintln!("SKIPPED: no python3 on this host; deploy-check.sh needs it");
    }
    ok
}

/// The two directories a host's daemon keeps its files in.
struct Dirs {
    tmp: tempfile::TempDir,
    config: PathBuf,
    data: PathBuf,
    keys: PathBuf,
}

impl Dirs {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let config = tmp.path().join("config");
        let data = tmp.path().join("data");
        let keys = tmp.path().join("keys");
        for d in [&config, &data, &keys] {
            std::fs::create_dir_all(d).unwrap();
        }
        Self {
            tmp,
            config,
            data,
            keys,
        }
    }

    fn capture(&self) -> PathBuf {
        self.tmp.path().join("before.json")
    }

    /// A daemon on the fake backend storing what a host's daemon stores, where it does.
    fn daemon(&self) -> (Handle, Endpoints) {
        self.daemon_with(|_| {})
    }

    fn daemon_with(&self, more: impl FnOnce(&mut DaemonConfig)) -> (Handle, Endpoints) {
        rig_on(fake_backend(), |cfg| {
            cfg.rig_settings = Some(self.config.join("rig.json"));
            cfg.cal_store = Some(self.config.join("calibrations.json"));
            cfg.rig_id = RigIdSource::File(self.config.join("rig-id"));
            cfg.rig_logs = Some(self.data.join("rig-logs"));
            cfg.autosave = Some(AutosaveConfig {
                dir: self.data.join("autosave"),
                restore: true,
            });
            more(cfg);
        })
    }

    /// `deploy-check.sh <action> <capture> <extra…>` against the daemon at `ep`: exit code
    /// and stdout followed by stderr.
    fn run(&self, ep: &Endpoints, action: &str, extra: &[&str]) -> (i32, String) {
        self.run_with(Path::new(env!("CARGO_BIN_EXE_ac2")), ep, action, extra)
    }

    fn run_with(&self, ac2: &Path, ep: &Endpoints, action: &str, extra: &[&str]) -> (i32, String) {
        let out = Command::new("bash")
            .arg(script())
            .arg(action)
            .arg(self.capture())
            .arg("--ac2")
            .arg(ac2)
            .arg("--config-dir")
            .arg(&self.config)
            .arg("--data-dir")
            .arg(&self.data)
            .args(extra)
            .arg("--")
            .arg("--key-dir")
            .arg(&self.keys)
            .args(["--ctrl-endpoint", &ep.ctrl])
            .arg(format!("--data-endpoint={}", ep.data))
            .env("REAL_AC2", env!("CARGO_BIN_EXE_ac2"))
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.code().unwrap_or(-1), text)
    }

    /// The rig meter's log file.
    fn log(&self) -> Option<PathBuf> {
        let spl = self.data.join("rig-logs/spl");
        std::fs::read_dir(spl)
            .ok()?
            .filter_map(Result::ok)
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|x| x == "csv"))
    }

    /// The highest run in the rig meter's log mark, once one is there.
    fn highest_run(&self) -> Option<u64> {
        let mut mark = self.log()?.into_os_string();
        mark.push(".mark");
        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(mark).ok()?).ok()?;
        v["highest_run"].as_u64()
    }

    /// Waits up to 10 s for the rig log's mark to hold a run other than `run`.
    async fn wait_run_past(&self, run: Option<u64>) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while self.highest_run() == run && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

/// An `ac2` whose `state dump` passes through the Python lines `edit` of the document `d`.
fn doctored(dirs: &Dirs, edit: &str) -> PathBuf {
    let path = dirs.tmp.path().join("ac2-doctored");
    std::fs::write(
        &path,
        format!(
            "#!/bin/sh\n\
             if [ \"$2\" = state ]; then\n\
             \"$REAL_AC2\" \"$@\" | python3 -c 'import json, sys\n\
             d = json.load(sys.stdin)\n\
             {edit}\
             json.dump(d, sys.stdout)'\n\
             else exec \"$REAL_AC2\" \"$@\"; fi\n"
        ),
    )
    .unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    path
}

async fn ok(ep: &Endpoints, args: &[&str]) {
    let r = common::ac2(ep, true, args).await;
    assert_eq!(r.code, 0, "{args:?}: {} {}", r.stdout, r.stderr);
}

/// The stream open, a running rig meter with a limit, a session measurement and a trace,
/// and a mic with two curves on input 1.
async fn set_up(ep: &Endpoints, dirs: &Dirs) {
    ok(ep, &["stream", "open", "--backend", "fake", "--in", "1-4"]).await;
    ok(
        ep,
        &["meas", "new", "spl", "--input", "1", "--name", "Stage"],
    )
    .await;
    let leq = [
        "spl",
        "leq",
        "set",
        "--meas",
        "Stage",
        "--windows",
        "1min",
        "--limit",
        "1min=99db",
    ];
    ok(ep, &leq).await;
    ok(ep, &["meas", "scope", "Stage", "rig"]).await;
    ok(ep, &["meas", "start", "Stage"]).await;
    ok(
        ep,
        &["meas", "new", "rta", "--input", "2", "--name", "Room"],
    )
    .await;
    ok(ep, &["meas", "start", "Room"]).await;
    ok(ep, &["trace", "target", "flat"]).await;
    for (label, top) in [("0deg", "1.5"), ("90deg", "-3")] {
        let f = dirs.tmp.path().join(format!("{label}.frd"));
        std::fs::write(&f, format!("20 0\n1000 0\n20000 {top}\n")).unwrap();
        let f = f.to_str().unwrap().to_owned();
        let args = [
            "cal",
            "curve",
            "import",
            "--channel",
            "1",
            "--mic",
            "M30",
            "--label",
            label,
            &f,
        ];
        ok(ep, &args).await;
    }
    ok(ep, &["cal", "use", "1", "0deg"]).await;
}

fn assert_clean(code: i32, text: &str) {
    assert_eq!(code, 0, "{text}");
    assert!(!text.contains("DIFF:"), "{text}");
    assert!(!text.contains("NOT CHECKED:"), "{text}");
}

fn has_line(text: &str, kind: &str, part: &str) -> bool {
    text.lines()
        .any(|l| l.starts_with(&format!("{kind}: ")) && l.contains(part))
}

fn assert_names(code: i32, text: &str, part: &str) {
    assert_eq!(code, 1, "{text}");
    assert!(
        has_line(text, "DIFF", part),
        "no DIFF line with {part:?} in:\n{text}"
    );
}

fn assert_not_checked(code: i32, text: &str, part: &str) {
    assert_eq!(code, 1, "{text}");
    assert!(
        has_line(text, "NOT CHECKED", part),
        "no NOT CHECKED line with {part:?} in:\n{text}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unchanged_is_clean_and_each_change_is_named() {
    if !have_python() {
        return;
    }
    let dirs = Dirs::new();
    let (h, ep) = dirs.daemon();
    set_up(&ep, &dirs).await;

    let (code, text) = dirs.run(&ep, "capture", &[]);
    assert_eq!(code, 0, "{text}");
    let (code, text) = dirs.run(&ep, "compare", &[]);
    assert_clean(code, &text);
    assert!(
        text.contains("ok: rig meters (ids, names, limits): 1 Stage"),
        "{text}"
    );
    let proto = format!("ok: PROTO {}", ac2_proto::PROTO_VERSION);
    assert!(text.contains(&proto), "{text}");
    // No restart between the two: said, and repeated in the summary.
    assert!(has_line(&text, "WARN", "has not restarted"), "{text}");
    assert!(
        text.contains("SKIPPED (WARN: the daemon has not restarted"),
        "{text}"
    );

    // Each change below stays, so every compare from here names it again with the next.
    ok(&ep, &["gen", "max-level", "-30.25dbfs"]).await;
    let (code, text) = dirs.run(&ep, "compare", &[]);
    assert_names(code, &text, "max level, -10.0 dBFS → -30.25 dBFS");

    ok(
        &ep,
        &["meas", "new", "rta", "--input", "3", "--name", "Extra"],
    )
    .await;
    let (code, text) = dirs.run(&ep, "compare", &[]);
    assert_names(code, &text, "measurements, 2 → 3, new: Extra (session rta)");

    ok(&ep, &["meas", "stop", "Room"]).await;
    let (code, text) = dirs.run(&ep, "compare", &[]);
    assert_names(code, &text, "running measurements, 2 → 1, stopped: Room");

    ok(&ep, &["cal", "use", "1", "90deg"]).await;
    let (code, text) = dirs.run(&ep, "compare", &[]);
    assert_names(code, &text, "input 1, ");
    assert!(text.contains("90deg"), "{text}");

    ok(&ep, &["rig", "monitor-at-start", "on"]).await;
    let (code, text) = dirs.run(&ep, "compare", &[]);
    assert_names(code, &text, "monitor at start, off → on");

    ok(&ep, &["rig", "resume-stream-at-start", "on"]).await;
    let (code, text) = dirs.run(&ep, "compare", &[]);
    assert_names(code, &text, "resume stream at start, off → on, ");

    // A stated expectation that does not hold is a difference too.
    let wrong = (ac2_proto::PROTO_VERSION + 1).to_string();
    let (code, text) = dirs.run(&ep, "compare", &["--expect-proto", &wrong]);
    assert_names(code, &text, &format!("(expected {wrong})"));
    h.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn new_set_aside_files_are_named_unless_allowed() {
    if !have_python() {
        return;
    }
    let dirs = Dirs::new();
    let (h, ep) = dirs.daemon();
    set_up(&ep, &dirs).await;
    // A directory of set-aside logs there before the capture: what is added to it is new.
    let unnamed = dirs.data.join("rig-logs.unnamed-files");
    std::fs::create_dir_all(&unnamed).unwrap();
    std::fs::write(unnamed.join("1-1.csv.unnamed-100"), b"#").unwrap();
    let (code, text) = dirs.run(&ep, "capture", &[]);
    assert_eq!(code, 0, "{text}");

    std::fs::write(dirs.config.join("rig.json.v16"), b"{}").unwrap();
    std::fs::write(dirs.config.join("calibrations.json.damaged-1"), b"{}").unwrap();
    std::fs::write(unnamed.join("1-2.csv.ended-200"), b"#").unwrap();
    std::fs::create_dir_all(dirs.data.join("autosave.set-aside-300")).unwrap();
    std::fs::write(dirs.data.join("rig-logs/spl/9-9.csv.unnamed-400"), b"#").unwrap();
    let (code, text) = dirs.run(&ep, "compare", &[]);
    for name in [
        "config:rig.json.v16",
        "config:calibrations.json.damaged-1",
        "data:rig-logs.unnamed-files/1-2.csv.ended-200",
        "data:autosave.set-aside-300",
        "data:rig-logs/spl/9-9.csv.unnamed-400",
    ] {
        assert_names(code, &text, &format!("set-aside file, none → {name}"));
    }
    assert!(
        !text.contains("1-1.csv.unnamed-100"),
        "there before: {text}"
    );

    let (code, text) = dirs.run(&ep, "compare", &["--allow-new", "rig.json.v16*"]);
    assert!(
        text.contains("ok: new set-aside config:rig.json.v16"),
        "{text}"
    );
    assert!(!text.contains("→ config:rig.json.v16"), "{text}");
    assert_names(code, &text, "config:calibrations.json.damaged-1");
    h.shutdown();
}

/// A deploy whose start set a state file aside as of another format version: the daemon's
/// new entry is a DIFF in those words, with both versions.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_set_aside_as_another_version_is_named() {
    if !have_python() {
        return;
    }
    let dirs = Dirs::new();
    let (h, ep) = dirs.daemon();
    set_up(&ep, &dirs).await;
    let (code, text) = dirs.run(&ep, "capture", &[]);
    assert_eq!(code, 0, "{text}");
    h.shutdown();
    let store = dirs.config.join("calibrations.json");
    let mut j: serde_json::Value = serde_json::from_slice(&std::fs::read(&store).unwrap()).unwrap();
    let reads = j["version"].as_u64().unwrap();
    j["version"] = serde_json::json!(reads - 1);
    std::fs::write(&store, serde_json::to_vec(&j).unwrap()).unwrap();

    let (h, ep) = dirs.daemon();
    let (code, text) = dirs.run(&ep, "compare", &[]);
    assert_names(
        code,
        &text,
        "file of another format version the daemon set aside, none → ",
    );
    let versions = format!(
        "\"cause\":{{\"found\":{},\"reads\":{reads},\"type\":\"other_version\"}}",
        reads - 1
    );
    assert_names(code, &text, &versions);
    // The reason leads, so a cut line keeps what the start runs without.
    assert_names(
        code,
        &text,
        "set aside, none → {\"reason\":\"started with an empty store",
    );
    // Expected: the deploy says which calibration format the new build reads.
    let n = reads.to_string();
    let (_, text) = dirs.run(&ep, "compare", &["--expect-cal-format", &n]);
    assert!(
        has_line(
            &text,
            "ok",
            &format!(
                "calibrations {} set aside as format {}, this build reads {reads} (expected by \
                 --expect-cal-format {reads})",
                store.display(),
                reads - 1
            )
        ),
        "{text}"
    );
    assert!(!text.contains("the daemon set aside, none →"), "{text}");
    // Another number expected: still a DIFF.
    let other = (reads + 1).to_string();
    let (code, text) = dirs.run(&ep, "compare", &["--expect-cal-format", &other]);
    assert_names(
        code,
        &text,
        "file of another format version the daemon set aside, none → ",
    );
    h.shutdown();
}

/// Marks `dir` read-only until dropped; `None` where that does not stop a write (root),
/// which under CI fails instead.
#[cfg(unix)]
struct ReadOnly(PathBuf);

#[cfg(unix)]
impl ReadOnly {
    fn new(dir: &Path) -> Option<Self> {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        let g = Self(dir.to_owned());
        let probe = dir.join(".probe");
        if std::fs::write(&probe, b"").is_ok() {
            let _ = std::fs::remove_file(probe);
            // CI never passes a test whose read-only folder did not hold.
            assert!(
                std::env::var_os("CI").is_none(),
                "a read-only directory had no effect under CI"
            );
            return None;
        }
        Some(g)
    }
}

#[cfg(unix)]
impl Drop for ReadOnly {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755));
    }
}

/// One less than the `version` of the JSON file at `p`, written back; the version it had.
fn older(p: &Path) -> u64 {
    at_version(p, |v| v - 1)
}

/// Writes the file's `version` as `to` gives it from the current one; returns the current.
fn at_version(p: &Path, to: impl FnOnce(u64) -> u64) -> u64 {
    let mut j: serde_json::Value = serde_json::from_slice(&std::fs::read(p).unwrap()).unwrap();
    let v = j["version"].as_u64().unwrap();
    j["version"] = serde_json::json!(to(v));
    std::fs::write(p, serde_json::to_vec(&j).unwrap()).unwrap();
    v
}

/// A deploy whose new format was expected but whose files could not be set aside (their
/// folders refuse changes): the calibration store is named as not set aside, never `ok`,
/// and the autosave off for the run and the rig logs held are named too.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_expected_format_left_in_place_is_named() {
    if !have_python() {
        return;
    }
    let dirs = Dirs::new();
    let (h, ep) = dirs.daemon();
    set_up(&ep, &dirs).await;
    let (code, text) = dirs.run(&ep, "capture", &[]);
    assert_eq!(code, 0, "{text}");
    h.shutdown();
    let cal = older(&dirs.config.join("calibrations.json")).to_string();
    // A session one format back may be one the daemon upgrades; format 1 it never reads.
    let session = at_version(&dirs.data.join("autosave/session.json"), |_| 1).to_string();
    let rig_logs = older(&dirs.data.join("rig-logs/logs.json")).to_string();
    let (Some(_config), Some(_data)) = (ReadOnly::new(&dirs.config), ReadOnly::new(&dirs.data))
    else {
        return;
    };
    let (h, ep) = dirs.daemon();
    let expect = [
        "--expect-cal-format",
        &cal,
        "--expect-session-format",
        &session,
        "--expect-rig-logs-format",
        &rig_logs,
    ];
    let (code, text) = dirs.run(&ep, "compare", &expect);
    let store = dirs.config.join("calibrations.json");
    assert_names(
        code,
        &text,
        &format!(
            "calibrations {} of format {} could not be set aside, none → ",
            store.display(),
            cal.parse::<u64>().unwrap() - 1
        ),
    );
    assert!(!has_line(&text, "ok", "calibrations "), "{text}");
    assert_names(
        code,
        &text,
        " → off_this_run (autosave folder of another format; move it away, restart ac2d)",
    );
    assert_names(code, &text, "rig logs, written → held this run");
    h.shutdown();
}

/// A deploy after which the daemon no longer autosaves at all is named, never `ok`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn autosave_no_longer_on_is_named() {
    if !have_python() {
        return;
    }
    let dirs = Dirs::new();
    let (h, ep) = dirs.daemon();
    set_up(&ep, &dirs).await;
    let (code, text) = dirs.run(&ep, "capture", &[]);
    assert_eq!(code, 0, "{text}");
    h.shutdown();
    let (h, ep) = dirs.daemon_with(|cfg| cfg.autosave = None);
    let (code, text) = dirs.run(&ep, "compare", &["--no-files"]);
    // Before: saved or pending, as the capture caught it.
    assert_eq!(code, 1, "{text}");
    assert!(
        text.lines()
            .any(|l| l.starts_with("DIFF: autosave, ") && l.ends_with(" → off")),
        "{text}"
    );
    assert!(!has_line(&text, "ok", "autosave "), "{text}");
    h.shutdown();
}

/// A capture from a daemon before PROTO 113, whose entries carry no `cause`: the check is
/// not checked, saying why, never an `ok` or a DIFF it cannot tell.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_capture_without_a_cause_is_not_checked() {
    if !have_python() {
        return;
    }
    let dirs = Dirs::new();
    let (h, ep) = dirs.daemon();
    set_up(&ep, &dirs).await;
    let old = dirs.tmp.path().join("ac2-112");
    std::fs::write(
        &old,
        "#!/bin/sh\n\
         if [ \"$2\" = state ]; then\n\
         \"$REAL_AC2\" \"$@\" | python3 -c 'import json, sys\n\
         d = json.load(sys.stdin)\n\
         del d[\"state\"][\"autosave\"][\"rig_logs_held\"]\n\
         d[\"state\"][\"rig\"][\"damaged_files\"] = [{\"kind\": \"rig_settings\", \
         \"path\": \"/c/rig.json\", \"set_aside_as\": \"/c/rig.json.v16\", \"reason\": \"r\", \
         \"at\": 1}]\n\
         json.dump(d, sys.stdout)'\n\
         else exec \"$REAL_AC2\" \"$@\"; fi\n",
    )
    .unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let why = "an entry without `cause` (a daemon before PROTO 113";
    let (code, text) = dirs.run_with(&old, &ep, "capture", &[]);
    assert_eq!(code, 1, "{text}");
    assert!(
        text.contains(&format!(
            "NOT READ: state:damaged-files: `state dump`: {why}"
        )),
        "{text}"
    );
    let (code, text) = dirs.run(&ep, "compare", &["--no-files"]);
    assert_not_checked(
        code,
        &text,
        &format!("damaged or other-version files the daemon reports: before: `state dump`: {why}"),
    );
    // What pupu.md says to pass across that deploy.
    let skip = ["--skip", "damaged-files"];
    let (code, text) = dirs.run_with(&old, &ep, "capture", &[&skip[..], &["--force"]].concat());
    assert_eq!(code, 0, "{text}");
    let (code, text) = dirs.run(&ep, "compare", &[&skip[..], &["--no-files"]].concat());
    assert_eq!(code, 0, "{text}");
    assert!(
        text.contains("SKIPPED: damaged or other-version files the daemon reports"),
        "{text}"
    );
    // That capture has no `rig_logs_held` either: allowed before, not after.
    assert!(has_line(&text, "ok", "autosave "), "{text}");
    h.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unreachable_daemon_is_not_checked_and_fails() {
    if !have_python() {
        return;
    }
    let dirs = Dirs::new();
    let (h, ep) = dirs.daemon();
    set_up(&ep, &dirs).await;
    let (code, text) = dirs.run(&ep, "capture", &[]);
    assert_eq!(code, 0, "{text}");
    h.shutdown();

    // No daemon answers: a short reply deadline keeps the test short.
    let (code, text) = dirs.run(&ep, "compare", &["--timeout", "200ms"]);
    assert_not_checked(code, &text, "max level: after:");
    assert!(!text.contains("ok: max level"), "{text}");
    // The on-disk items need no daemon; the logs do, to know which meters run.
    assert!(text.contains("ok: rig.json format"), "{text}");
    assert_not_checked(code, &text, "rig meter logs");

    // Named as expected, a check that cannot be made is reported and does not fail; one
    // not named still does.
    let extra = ["--timeout", "200ms", "--no-files", "--skip", "proto"];
    let (code, text) = dirs.run(&ep, "compare", &extra);
    assert!(text.contains("SKIPPED: rig-logs (--no-files)"), "{text}");
    assert!(text.contains("SKIPPED: PROTO (--skip proto"), "{text}");
    assert_eq!(code, 1, "{text}");
}

/// An `ac2` whose `state dump` lost a field and holds null for another: each check that
/// needs one is not checked, never an `ok` of two missing values.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_field_missing_from_the_state_is_not_checked() {
    if !have_python() {
        return;
    }
    let dirs = Dirs::new();
    let (h, ep) = dirs.daemon();
    set_up(&ep, &dirs).await;
    let (code, text) = dirs.run(&ep, "capture", &[]);
    assert_eq!(code, 0, "{text}");

    let doctored = doctored(
        &dirs,
        "del d[\"state\"][\"generator\"][\"max_level\"]\n\
         del d[\"state\"][\"autosave\"][\"rig_logs_held\"]\n\
         d[\"state\"][\"autosave\"][\"state\"] = {\"type\": \"failed\", \"reason\": \"disk full\"}\n\
         d[\"state\"][\"rig\"][\"monitor_at_start\"] = None\n",
    );
    let (code, text) = dirs.run_with(&doctored, &ep, "compare", &["--no-files"]);
    assert_not_checked(
        code,
        &text,
        "max level: after: `state dump`: no `generator.max_level`",
    );
    assert_not_checked(
        code,
        &text,
        "monitor at start: after: `state dump`: `rig.monitor_at_start` is null",
    );
    assert_not_checked(
        code,
        &text,
        "rig logs: after: `state dump`: no `autosave.rig_logs_held`",
    );
    // The state still read: a failing autosave is named all the same.
    assert_names(code, &text, " → failed (disk full)");
    assert!(text.contains("ok: rig meters"), "{text}");
    h.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unusable_arguments_and_captures_exit_2() {
    if !have_python() {
        return;
    }
    let dirs = Dirs::new();
    let (h, ep) = dirs.daemon();
    let (code, text) = dirs.run(&ep, "capture", &[]);
    assert_eq!(code, 0, "{text}");
    // A capture is not replaced by accident.
    let (code, text) = dirs.run(&ep, "capture", &[]);
    assert_eq!(code, 2, "{text}");
    assert!(text.contains("without --force"), "{text}");
    let (code, text) = dirs.run(&ep, "capture", &["--force"]);
    assert_eq!(code, 0, "{text}");

    // A capture of another version of the script.
    let mut v: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dirs.capture()).unwrap()).unwrap();
    v["version"] = serde_json::json!(1);
    std::fs::write(dirs.capture(), v.to_string()).unwrap();
    let (code, text) = dirs.run(&ep, "compare", &[]);
    assert_eq!(code, 2, "{text}");
    assert!(
        text.contains("not a deploy-check capture of version"),
        "{text}"
    );

    // After `--` only ac2's global options.
    let out = Command::new("bash")
        .arg(script())
        .args(["compare", "x.json", "--", "gen", "sine"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("after `--` only"),
        "{out:?}"
    );
    h.shutdown();
}

/// Another rig answering, or another max level: named, unless the level is stated as
/// expected; a level in force that is not stored is never taken for the one expected.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn another_rig_or_max_level_is_named() {
    if !have_python() {
        return;
    }
    let dirs = Dirs::new();
    let (h, ep) = dirs.daemon();
    let (code, text) = dirs.run(&ep, "capture", &[]);
    assert_eq!(code, 0, "{text}");
    h.shutdown();

    let (h, ep) = dirs.daemon_with(|cfg| cfg.rig_id = RigIdSource::Ephemeral);
    ok(&ep, &["gen", "max-level", "-20dbfs"]).await;
    let (code, text) = dirs.run(&ep, "compare", &[]);
    assert_names(code, &text, "rig id, ");
    assert_names(code, &text, "max level, -10.0 dBFS → -20.0 dBFS");
    let (code, text) = dirs.run(&ep, "compare", &["--expect-max-level", "-20"]);
    assert!(
        text.contains("ok: max level -20.0 dBFS (expected; was -10.0 dBFS)"),
        "{text}"
    );
    assert_names(code, &text, "rig id, ");
    h.shutdown();
}

/// A level in force for this run only (the rig settings could not keep it) is not the one
/// the next start reads: never taken as expected.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_max_level_not_stored_is_not_checked_as_the_one_expected() {
    if !have_python() {
        return;
    }
    let dirs = Dirs::new();
    let (h, ep) = dirs.daemon();
    let (code, text) = dirs.run(&ep, "capture", &[]);
    assert_eq!(code, 0, "{text}");
    let unstored = doctored(
        &dirs,
        "d[\"state\"][\"generator\"][\"max_level_not_stored\"] = \
         {\"reason\": \"disk full\", \"restart_takes\": -50.0}\n",
    );
    let (code, text) = dirs.run_with(&unstored, &ep, "compare", &["--expect-max-level", "-10"]);
    assert_not_checked(
        code,
        &text,
        "max level: after: `state dump`: -10.0 dBFS is in force but not stored (disk full)",
    );
    h.shutdown();
}

/// The deploy: capture, stop, start, reopen the stream, compare. The rig meter's log goes
/// on in the same file with the rows the stop flushed and one run more; a compare before the
/// stream is reopened names the run not advanced, and a log cut short is named.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn restart_with_nothing_changed_is_clean() {
    if !have_python() {
        return;
    }
    let dirs = Dirs::new();
    let (h, ep) = dirs.daemon();
    set_up(&ep, &dirs).await;
    // A rig's autosave is on disk before a deploy: its format is then compared too.
    let autosave = dirs.data.join("autosave/session.json");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !autosave.exists() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let (code, text) = dirs.run(&ep, "capture", &[]);
    assert_eq!(code, 0, "{text}");
    let run = dirs.highest_run();
    // Seconds metered after the capture, which the stop writes to the log.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    h.shutdown();

    let (h, ep) = dirs.daemon();
    let (code, text) = dirs.run(&ep, "compare", &[]);
    assert_names(code, &text, "stream, open on fake");
    assert_names(code, &text, "rerun the compare in a few seconds");
    ok(&ep, &["stream", "open", "--backend", "fake", "--in", "1-4"]).await;
    dirs.wait_run_past(run).await;
    let (code, text) = dirs.run(&ep, "compare", &[]);
    assert_clean(code, &text);
    assert!(!text.contains("WARN"), "{text}");
    assert!(text.contains("ok: rig meter 1 (Stage) log"), "{text}");
    let session = format!(
        "ok: session format (autosave/session.json) {}",
        ac2_traces::session::VERSION
    );
    assert!(text.contains(&session), "{text}");
    let rig_logs = format!(
        "ok: rig logs format (rig-logs/logs.json) {}",
        ac2_traces::rig_logs::VERSION
    );
    assert!(text.contains(&rig_logs), "{text}");

    // The log cut back to its header lines after a capture that counted rows in it.
    let (code, text) = dirs.run(&ep, "capture", &["--force"]);
    assert_eq!(code, 0, "{text}");
    let log = dirs.log().unwrap();
    let body = std::fs::read_to_string(&log).unwrap();
    let head: String = body
        .lines()
        .take_while(|l| l.starts_with('#'))
        .chain(body.lines().find(|l| !l.starts_with('#')))
        .map(|l| format!("{l}\n"))
        .collect();
    std::fs::write(&log, head).unwrap();
    let (code, text) = dirs.run(&ep, "compare", &[]);
    assert_names(code, &text, "rows, ");
    assert_names(code, &text, "(fewer)");
    h.shutdown();
}

/// The one deploy that brings the rig logs' own manifest, onto a host whose rig logs are in
/// the session format (`rig-logs/session.json`, no `logs.json`). The capture there, by a
/// daemon that keeps no rig logs of this shape (it runs without a rig logs folder, so the
/// folder stays as it is), finds no `logs.json` and no log; the compare with
/// `--expect-rig-logs-format 1` and `--allow-new 'rig-logs.session-v*'` takes the folder set
/// aside once and the new format as expected, and names each rig meter's new log file: the
/// one DIFF of that deploy.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_deploy_that_brings_the_rig_logs_manifest_is_described() {
    if !have_python() {
        return;
    }
    let dirs = Dirs::new();
    let (h, ep) = dirs.daemon();
    set_up(&ep, &dirs).await;
    dirs.wait_run_past(None).await;
    h.shutdown();
    let logs = dirs.data.join("rig-logs");
    let m = ac2_traces::rig_logs::read_manifest(&logs).unwrap();
    std::fs::remove_file(logs.join(ac2_traces::rig_logs::MANIFEST)).unwrap();
    let _ = std::fs::remove_file(logs.join(ac2_traces::rig_logs::PREV_MANIFEST));
    let v = ac2_traces::session::VERSION;
    let old = serde_json::json!({
        "format": "ac2-session", "version": v, "saved_at": 1, "measurements": [],
        "spl_logs": m.logs, "traces": [], "walks": [], "plans": [], "remote_inputs": [],
    });
    std::fs::write(logs.join("session.json"), old.to_string()).unwrap();
    let (h, ep) = dirs.daemon_with(|cfg| cfg.rig_logs = None);
    ok(&ep, &["stream", "open", "--backend", "fake", "--in", "1-4"]).await;
    let (code, text) = dirs.run(&ep, "capture", &[]);
    assert_eq!(code, 0, "{text}");
    h.shutdown();
    let snap: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dirs.capture()).unwrap()).unwrap();
    assert!(
        snap["disk"]["formats"]["rig_logs"].is_null(),
        "{}",
        snap["disk"]
    );
    assert_eq!(snap["disk"]["rig_logs"], serde_json::json!({}));

    let (h, ep) = dirs.daemon();
    ok(&ep, &["stream", "open", "--backend", "fake", "--in", "1-4"]).await;
    // The new log has a file once the meter logs: before that, the line is NOT CHECKED.
    dirs.wait_run_past(None).await;
    let n = ac2_traces::rig_logs::VERSION.to_string();
    let expect = [
        "--expect-rig-logs-format",
        n.as_str(),
        "--allow-new",
        "rig-logs.session-v*",
    ];
    let (code, text) = dirs.run(&ep, "compare", &expect);
    let ok_line = |part: &str| assert!(has_line(&text, "ok", part), "no ok line {part:?}:\n{text}");
    ok_line(&format!(
        "rig_logs {} set aside as format 0, this build reads {n} (expected by \
         --expect-rig-logs-format {n})",
        logs.display()
    ));
    ok_line(&format!(
        "rig logs format (rig-logs/logs.json) {n} (expected; was no file)"
    ));
    ok_line(&format!(
        "new set-aside data:rig-logs.session-v{v} (expected by --allow-new)"
    ));
    assert_names(code, &text, "rig meter 1 (Stage) log file, none → spl/");
    let diffs: Vec<&str> = text.lines().filter(|l| l.starts_with("DIFF:")).collect();
    assert_eq!(diffs.len(), 1, "{text}");
    assert!(!text.contains("NOT CHECKED:"), "{text}");
    h.shutdown();
}
