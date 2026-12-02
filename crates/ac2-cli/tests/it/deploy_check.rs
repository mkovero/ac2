//! `tools/release/deploy-check.sh` run for real against a daemon on the simulated rig with
//! its stores in a config and a data directory of the test's own: a capture compares clean
//! with nothing changed (also across a restart), and each change it watches is named.
#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use ac2_client::Endpoints;
use ac2d::{AutosaveConfig, Handle, RigIdSource};

use super::common::{self, fake_backend, rig_on};

fn script() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/release/deploy-check.sh")
}

/// Whether python3 runs here; the script needs it. Said on stderr when it does not, so a
/// host without it shows the test as not run rather than passed.
fn have_python() -> bool {
    let ok = Command::new("python3")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success());
    if !ok {
        eprintln!("SKIPPED: no python3 on this host; deploy-check.sh needs it");
    }
    ok
}

/// The two directories a host's daemon keeps its files in.
struct Dirs {
    _tmp: tempfile::TempDir,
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
            _tmp: tmp,
            config,
            data,
            keys,
        }
    }

    fn capture(&self) -> PathBuf {
        self.config.parent().unwrap().join("before.json")
    }

    /// A daemon on the fake backend storing what a host's daemon stores, where it does.
    fn daemon(&self) -> (Handle, Endpoints) {
        rig_on(fake_backend(), |cfg| {
            cfg.rig_settings = Some(self.config.join("rig.json"));
            cfg.cal_store = Some(self.config.join("calibrations.json"));
            cfg.rig_id = RigIdSource::File(self.config.join("rig-id"));
            cfg.rig_logs = Some(self.data.join("rig-logs"));
            cfg.autosave = Some(AutosaveConfig {
                dir: self.data.join("autosave"),
                restore: true,
            });
        })
    }

    /// `deploy-check.sh <action> <capture> <extra…>` against the daemon at `ep`: exit code
    /// and stdout followed by stderr.
    fn run(&self, ep: &Endpoints, action: &str, extra: &[&str]) -> (i32, String) {
        let out = Command::new("bash")
            .arg(script())
            .arg(action)
            .arg(self.capture())
            .arg("--ac2")
            .arg(env!("CARGO_BIN_EXE_ac2"))
            .arg("--config-dir")
            .arg(&self.config)
            .arg("--data-dir")
            .arg(&self.data)
            .args(extra)
            .arg("--")
            .arg("--key-dir")
            .arg(&self.keys)
            .args(["--ctrl-endpoint", &ep.ctrl, "--data-endpoint", &ep.data])
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.code().unwrap_or(-1), text)
    }

    /// The highest run in the rig meter's log mark, once one is there.
    fn highest_run(&self) -> Option<u64> {
        let spl = self.data.join("rig-logs/spl");
        let mark = std::fs::read_dir(spl)
            .ok()?
            .filter_map(Result::ok)
            .find(|e| e.file_name().to_string_lossy().ends_with(".csv.mark"))?;
        let v: serde_json::Value =
            serde_json::from_slice(&std::fs::read(mark.path()).ok()?).ok()?;
        v["highest_run"].as_u64()
    }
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
    ok(
        ep,
        &[
            "spl",
            "leq",
            "set",
            "--meas",
            "Stage",
            "--windows",
            "1min",
            "--limit",
            "1min=99db",
        ],
    )
    .await;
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
        let f = dirs.data.parent().unwrap().join(format!("{label}.frd"));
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

fn assert_names(code: i32, text: &str, line: &str) {
    assert_eq!(code, 1, "{text}");
    assert!(
        text.lines()
            .any(|l| l.starts_with("DIFF: ") && l.contains(line)),
        "no DIFF line with {line:?} in:\n{text}"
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
    assert!(
        text.contains(&format!("ok: PROTO {}", ac2_proto::PROTO_VERSION)),
        "{text}"
    );

    // Each change below stays, so every compare from here names it again with the next.
    ok(&ep, &["gen", "ceiling", "-30dbfs"]).await;
    let (code, text) = dirs.run(&ep, "compare", &[]);
    assert_names(code, &text, "max level in force, -10.0 dBFS → -30.0 dBFS");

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
    let (code, text) = dirs.run(&ep, "capture", &[]);
    assert_eq!(code, 0, "{text}");

    std::fs::write(dirs.config.join("rig.json.v16"), b"{}").unwrap();
    std::fs::write(dirs.config.join("calibrations.json.damaged-1"), b"{}").unwrap();
    let (code, text) = dirs.run(&ep, "compare", &[]);
    assert_names(code, &text, "set-aside file, none → config:rig.json.v16");
    assert_names(
        code,
        &text,
        "set-aside file, none → config:calibrations.json.damaged-1",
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
    assert_eq!(code, 1, "{text}");
    assert!(
        text.contains("NOT CHECKED: max level in force: after:"),
        "{text}"
    );
    assert!(!text.contains("ok: max level"), "{text}");
    // The on-disk items need no daemon; the logs do, to know which meters run.
    assert!(text.contains("ok: rig.json format"), "{text}");
    assert!(text.contains("NOT CHECKED: rig meter logs"), "{text}");

    // Named as expected, a check that cannot be made is reported and does not fail; one
    // not named still does.
    let (code, text) = dirs.run(
        &ep,
        "compare",
        &["--timeout", "200ms", "--no-files", "--skip", "proto"],
    );
    assert!(text.contains("SKIPPED: rig-logs (--no-files)"), "{text}");
    assert!(text.contains("SKIPPED: PROTO (--skip proto"), "{text}");
    assert_eq!(code, 1, "{text}");
}

/// The deploy: capture, stop, start, reopen the stream, compare. The rig meter's log goes
/// on in the same file with the rows the stop flushed and one run more.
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
    ok(&ep, &["stream", "open", "--backend", "fake", "--in", "1-4"]).await;
    let deadline = Instant::now() + Duration::from_secs(10);
    while dirs.highest_run() == run && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let (code, text) = dirs.run(&ep, "compare", &[]);
    assert_clean(code, &text);
    assert!(text.contains("restarted"), "{text}");
    assert!(text.contains("ok: rig meter 1 (Stage) log"), "{text}");
    assert!(
        text.contains(&format!(
            "ok: session format (autosave/session.json) {}",
            ac2_traces::session::VERSION
        )),
        "{text}"
    );
    h.shutdown();
}
