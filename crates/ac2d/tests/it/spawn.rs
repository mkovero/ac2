//! The `ac2d` binary as a process a parent starts: one per user whatever its endpoints
//! (an instance lock; a second exits 3 and touches nothing), an `--ephemeral` one beside
//! it, `--print-endpoints`, `--stop-on-stdin-eof` (the
//! parent's pipe closing stops it in order), `--ephemeral` (nothing kept), and a hard kill
//! that neither blocks the next start nor costs the last good autosave.
//!
//! Every run is on the fake backend with its runtime, config, data and log directories in
//! a temp dir of its own, so no test reaches the user's daemon, stores or audio.
#![allow(clippy::unwrap_used)]

use crate::common;

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command as Process, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use ac2_proto::model::{TraceMeta, TraceOwner};
use ac2_proto::{Command, ReplyBody};
use ac2_zmq::Context;
use ac2d::instance::{Instance, exit};
use common::Client;

const T: Duration = Duration::from_secs(10);
/// The daemon's wait after the last edit of a burst before it writes the autosave.
const DEBOUNCE: Duration = Duration::from_millis(1500);

/// A private home for one daemon run: every directory the daemon may touch.
struct Home {
    root: tempfile::TempDir,
}

impl Home {
    fn new() -> Self {
        Self {
            root: tempfile::tempdir().unwrap(),
        }
    }

    fn path(&self, sub: &str) -> PathBuf {
        self.root.path().join(sub)
    }

    fn runtime(&self) -> PathBuf {
        self.path("runtime")
    }

    /// `--ctrl`/`--data` on an ipc pair of this home's named `name`, apart from the
    /// default endpoints so runs never meet there.
    fn pair(&self, name: &str) -> [String; 4] {
        let dir = self.path(name);
        [
            "--ctrl".into(),
            format!("ipc://{}", dir.join("ctrl.sock").display()),
            "--data".into(),
            format!("ipc://{}", dir.join("data.sock").display()),
        ]
    }

    fn logs(&self) -> PathBuf {
        self.path("logs")
    }

    fn autosave(&self) -> PathBuf {
        self.path("data/autosave")
    }

    /// `ac2d --backend fake --no-mdns` with every per-user directory inside this home: the
    /// variables `ac2_paths` and the runtime dir follow, and on Linux the XDG ones the
    /// platform dirs come from. No mDNS: a test daemon must send nothing onto the LAN.
    fn ac2d(&self) -> Process {
        let mut p = Process::new(env!("CARGO_BIN_EXE_ac2d"));
        p.arg("--backend")
            .arg("fake")
            .arg("--no-mdns")
            .env("AC2_RUNTIME_DIR", self.runtime())
            .env("AC2_CONFIG_DIR", self.path("config"))
            .env("AC2_LOG_DIR", self.logs())
            .env("AC2_SESSION_DIR", self.path("data/sessions"))
            .env("HOME", self.path("home"))
            .env("XDG_CONFIG_HOME", self.path("xdg/config"))
            .env("XDG_DATA_HOME", self.path("xdg/data"))
            .env("XDG_STATE_HOME", self.path("xdg/state"))
            .env("XDG_RUNTIME_DIR", self.path("xdg/runtime"))
            .env("RUST_LOG", "warn,ac2=info")
            .env_remove("JOURNAL_STREAM")
            .env_remove("NOTIFY_SOCKET")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        p
    }

    /// [`Self::ac2d`] keeping its stores in this home's data dir, as `ac2d` with no
    /// store flags keeps them in the user's.
    fn ac2d_with_stores(&self) -> Process {
        let mut p = self.ac2d();
        p.arg("--settings")
            .arg(self.path("config/rig.json"))
            .arg("--cal-store")
            .arg(self.path("config/calibrations.json"))
            .arg("--plans")
            .arg(self.path("data/plans"))
            .arg("--rig-logs")
            .arg(self.path("data/rig-logs"))
            .arg("--recordings")
            .arg(self.path("data/recordings"))
            .arg("--autosave")
            .arg(self.autosave());
        p
    }

    /// Every file under this home, relative to it.
    fn files(&self) -> Vec<PathBuf> {
        fn walk(dir: &Path, root: &Path, out: &mut Vec<PathBuf>) {
            for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, root, out);
                } else {
                    out.push(p.strip_prefix(root).unwrap().to_owned());
                }
            }
        }
        let mut out = Vec::new();
        walk(self.root.path(), self.root.path(), &mut out);
        out.sort();
        out
    }
}

/// A running `ac2d`, killed if a test fails before it ends.
struct Daemon {
    child: Child,
}

impl Daemon {
    fn spawn(mut p: Process) -> Self {
        Self {
            child: p.spawn().unwrap(),
        }
    }

    /// Spawns with `--print-endpoints` and reads the line: (ctrl, data).
    fn spawn_printing(p: Process) -> (Self, String, String) {
        Self::try_spawn_printing(p).unwrap_or_else(|(st, err)| {
            panic!("ac2d ended before the endpoints line: {st}, stderr: {err}")
        })
    }

    /// [`Self::spawn_printing`], or how the daemon ended (status, stderr) when it exits
    /// before printing the line, as when a port chosen ahead of it was taken meanwhile.
    fn try_spawn_printing(mut p: Process) -> Result<(Self, String, String), (ExitStatus, String)> {
        p.arg("--print-endpoints")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut d = Self::spawn(p);
        let mut stderr = d.child.stderr.take().unwrap();
        let mut line = String::new();
        BufReader::new(d.child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        if line.is_empty() {
            let st = d.wait(T);
            let mut err = String::new();
            std::io::Read::read_to_string(&mut stderr, &mut err).unwrap();
            return Err((st, err));
        }
        // Drained so the daemon's later log lines never fill the pipe and block it.
        std::thread::spawn(move || std::io::copy(&mut stderr, &mut std::io::sink()));
        let rest = line
            .trim_end()
            .strip_prefix("ac2d: listening ctrl=")
            .unwrap_or_else(|| panic!("not the endpoints line: {line:?}"));
        let (ctrl, data) = rest.split_once(" data=").unwrap();
        Ok((d, ctrl.to_owned(), data.to_owned()))
    }

    /// Waits up to `limit` for the process to end.
    fn wait(&mut self, limit: Duration) -> ExitStatus {
        let deadline = Instant::now() + limit;
        loop {
            if let Some(st) = self.child.try_wait().unwrap() {
                return st;
            }
            assert!(
                Instant::now() < deadline,
                "ac2d still running after {limit:?}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn stdin(&mut self) -> ChildStdin {
        self.child.stdin.take().unwrap()
    }

    fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.kill();
    }
}

fn wait_for(what: &str, mut ok: impl FnMut() -> bool) {
    let deadline = Instant::now() + T;
    while !ok() {
        assert!(Instant::now() < deadline, "no {what} within {T:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn answers(ctx: &Context, ctrl: &str) -> bool {
    let mut c = Client::connect(ctx, ctrl);
    matches!(c.ok(Command::StateSnapshot), ReplyBody::Snapshot(_))
}

fn import(c: &mut Client, name: &str) -> TraceMeta {
    let file = format!("{name}.txt");
    common::import_fixture(c, "rew_export.txt", &file, TraceOwner::Imported)
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

fn ipc_ctrl(home: &Home) -> String {
    format!("ipc://{}", home.runtime().join("ctrl.sock").display())
}

/// A held instance lock: a daemon exits 3 at once, before it
/// rotates the log, writes the pid file or binds a socket.
#[test]
fn a_held_lock_refuses_a_second_daemon() {
    let home = Home::new();
    let _held = Instance::lock(&home.runtime()).unwrap();
    std::fs::create_dir_all(home.logs()).unwrap();
    std::fs::write(home.logs().join("ac2d.log"), "the running daemon's log\n").unwrap();
    std::fs::write(home.runtime().join("ac2d.pid"), "4242\n").unwrap();
    let mut p = home.ac2d_with_stores();
    p.stderr(Stdio::piped());
    let mut d = Daemon::spawn(p);
    assert_eq!(d.wait(T).code(), Some(i32::from(exit::ANOTHER_RUNNING)));
    let mut err = String::new();
    std::io::Read::read_to_string(&mut d.child.stderr.take().unwrap(), &mut err).unwrap();
    assert!(
        err.contains("another ac2d is running for this user"),
        "{err}"
    );
    assert_eq!(
        read(&home.logs().join("ac2d.log")),
        "the running daemon's log\n"
    );
    assert!(!home.logs().join("ac2d.log.1").exists());
    assert_eq!(read(&home.runtime().join("ac2d.pid")), "4242\n");
    assert!(std::fs::symlink_metadata(home.runtime().join("ctrl.sock")).is_err());
    assert!(!home.path("data").exists(), "{:?}", home.files());
}

/// Without the lock, libzmq would let a second daemon unlink and take over `ctrl.sock`
/// while the first keeps the audio interface: the second exits 3 and the first keeps
/// serving on its socket, its pid file untouched.
#[test]
fn a_second_daemon_leaves_the_first_serving() {
    let home = Home::new();
    let first = Daemon::spawn(home.ac2d_with_stores());
    let pid_file = home.runtime().join("ac2d.pid");
    wait_for("pid file", || pid_file.exists());
    let pid = format!("{}\n", first.child.id());
    assert_eq!(read(&pid_file), pid);
    let ctx = Context::new().unwrap();
    assert!(answers(&ctx, &ipc_ctrl(&home)));
    let mut second = Daemon::spawn(home.ac2d_with_stores());
    assert_eq!(
        second.wait(T).code(),
        Some(i32::from(exit::ANOTHER_RUNNING))
    );
    assert!(answers(&ctx, &ipc_ctrl(&home)));
    assert_eq!(read(&pid_file), pid);
}

/// `kill -9` leaves `ctrl.sock` and the pid file behind, but the OS drops the lock with
/// the process: the next daemon starts, binds over the stale socket, serves and writes its
/// own pid; stopped in order it removes the pid file.
#[test]
fn a_hard_killed_daemon_does_not_block_the_next() {
    let home = Home::new();
    let pid_file = home.runtime().join("ac2d.pid");
    let mut first = Daemon::spawn(home.ac2d_with_stores());
    wait_for("pid file", || pid_file.exists());
    first.kill();
    // A Windows AF_UNIX socket file is a reparse point that `exists` (which follows it)
    // may read as absent.
    assert!(std::fs::symlink_metadata(home.runtime().join("ctrl.sock")).is_ok());
    assert!(pid_file.exists());
    let mut p = home.ac2d_with_stores();
    p.arg("--stop-on-stdin-eof").stdin(Stdio::piped());
    let mut next = Daemon::spawn(p);
    let pid = format!("{}\n", next.child.id());
    wait_for("the next daemon's pid", || {
        std::fs::read_to_string(&pid_file).is_ok_and(|s| s == pid)
    });
    let ctx = Context::new().unwrap();
    assert!(answers(&ctx, &ipc_ctrl(&home)));
    drop(next.stdin());
    assert!(next.wait(T).success());
    assert!(!pid_file.exists());
}

/// The lock guards the user's audio and stores, not the endpoints: a daemon on explicit
/// endpoints takes it and writes its pid and endpoints beside it, a second one on other
/// endpoints exits 3, and an `--ephemeral` one (keeping nothing) serves beside it.
#[test]
fn explicit_endpoints_still_lock_and_ephemeral_never_does() {
    let home = Home::new();
    let explicit = || {
        let mut p = home.ac2d_with_stores();
        p.args(home.pair("explicit"));
        p
    };
    let ctx = Context::new().unwrap();
    let (first, ctrl, data) = Daemon::spawn_printing(explicit());
    assert!(answers(&ctx, &ctrl));
    let pid = format!("{}\n", first.child.id());
    assert_eq!(read(&home.runtime().join("ac2d.pid")), pid);
    assert_eq!(
        read(&home.runtime().join("ac2d.endpoints")),
        format!("ac2d: listening ctrl={ctrl} data={data}\n")
    );

    let mut second = Daemon::spawn(explicit());
    assert_eq!(
        second.wait(T).code(),
        Some(i32::from(exit::ANOTHER_RUNNING))
    );

    let mut p = home.ac2d();
    p.arg("--ephemeral").args(home.pair("sim"));
    let (_sim, sim_ctrl, _) = Daemon::spawn_printing(p);
    assert!(answers(&ctx, &sim_ctrl));
    assert!(answers(&ctx, &ctrl));
    assert_eq!(read(&home.runtime().join("ac2d.pid")), pid);
}

/// An ephemeral daemon takes no lock, so it must not take over the default endpoints
/// either: without its own `--ctrl/--data` it is refused as a usage error.
#[test]
fn ephemeral_needs_its_own_endpoints() {
    let home = Home::new();
    let mut p = home.ac2d();
    p.arg("--ephemeral");
    let mut d = Daemon::spawn(p);
    assert_eq!(d.wait(T).code(), Some(i32::from(exit::SETUP)));
    assert!(!home.runtime().exists());
}

/// A daemon with the network on (a stage machine's service) holds the lock too and still
/// serves its local endpoints, which the endpoints file names: a second daemon, as an app on
/// that host would start, exits 3 instead of opening the same interface. The network port
/// need not be free: a port taken is retried, never fatal.
#[test]
fn a_networked_daemon_locks_and_names_its_local_endpoints() {
    let home = Home::new();
    let mut p = home.ac2d_with_stores();
    p.args(["--listen", "tcp://127.0.0.1:47960"])
        .arg("--key-file")
        .arg(home.path("config/server.key"))
        .arg("--authorized")
        .arg(home.path("config/authorized_clients"));
    let (net, ctrl, data) = Daemon::spawn_printing(p);
    assert_ne!(
        ctrl, "tcp://127.0.0.1:47960",
        "the line names the local pair"
    );
    let ctx = Context::new().unwrap();
    assert!(answers(&ctx, &ctrl));
    assert_eq!(
        read(&home.runtime().join("ac2d.endpoints")),
        format!("ac2d: listening ctrl={ctrl} data={data}\n")
    );
    assert_eq!(
        read(&home.runtime().join("ac2d.pid")),
        format!("{}\n", net.child.id())
    );
    let mut local = Daemon::spawn(home.ac2d_with_stores());
    assert_eq!(local.wait(T).code(), Some(i32::from(exit::ANOTHER_RUNNING)));
}

/// The max level is the one stored in the rig settings: a start that still states one on the
/// command line (an old service file) is refused by name, before any audio or store is
/// opened.
#[test]
fn a_start_with_the_old_max_level_flag_is_refused() {
    for flag in [&["--max-level", "-3"][..], &["--max-level=-3"]] {
        let home = Home::new();
        let mut p = home.ac2d_with_stores();
        p.args(home.pair("pair")).args(flag).stderr(Stdio::piped());
        let out = p.output().unwrap();
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            err.contains("unexpected argument '--max-level'"),
            "names the flag: {err}"
        );
        assert!(!home.runtime().join("ac2d.pid").exists());
    }
}

/// `--print-endpoints` reports the pair the daemon bound, where a client reaches it.
#[test]
fn print_endpoints_reports_the_bound_endpoints() {
    let home = Home::new();
    let mut p = home.ac2d();
    let pair = home.pair("printed");
    p.arg("--ephemeral").args(&pair);
    let (_d, ctrl, data) = Daemon::spawn_printing(p);
    assert_eq!([&ctrl, &data], [&pair[1], &pair[3]]);
    assert!(answers(&Context::new().unwrap(), &ctrl));
}

/// Started with few open files allowed, it allows itself more, as far as the hard limit.
#[cfg(target_os = "linux")]
#[test]
fn the_limit_of_open_files_is_raised_at_the_start() {
    for (hard, want) in [("512", "512"), ("$(ulimit -Hn)", "10240")] {
        let home = Home::new();
        let mut plain = home.ac2d();
        plain.arg("--ephemeral").args(home.pair("files"));
        let mut p = Process::new("sh");
        p.arg("-c")
            .arg(format!(
                "ulimit -Sn 256 && ulimit -Hn {hard} && exec \"$0\" \"$@\""
            ))
            .arg(plain.get_program())
            .args(plain.get_args())
            .stdin(Stdio::null());
        for (k, v) in plain.get_envs() {
            match v {
                Some(v) => p.env(k, v),
                None => p.env_remove(k),
            };
        }
        let (d, ..) = Daemon::spawn_printing(p);
        let limits = read(Path::new(&format!("/proc/{}/limits", d.child.id())));
        let line = limits.lines().find(|l| l.starts_with("Max open files"));
        let soft = line.unwrap().split_whitespace().nth(3).unwrap();
        assert_eq!(soft, want);
    }
}

/// The parent's pipe closing stops the daemon through its orderly shutdown: exit 0, and
/// an edit made just before (inside the autosave's debounce) is in the autosave.
#[test]
fn stdin_eof_stops_in_order_with_the_autosave_written() {
    let home = Home::new();
    let mut p = home.ac2d_with_stores();
    p.args(home.pair("pair"))
        .arg("--stop-on-stdin-eof")
        .stdin(Stdio::piped());
    let (mut d, ctrl, _) = Daemon::spawn_printing(p);
    let stdin = d.stdin();
    let ctx = Context::new().unwrap();
    let mut c = Client::connect(&ctx, &ctrl);
    let edited = Instant::now();
    import(&mut c, "kept");
    drop(stdin);
    assert!(d.wait(T).success());
    assert!(
        edited.elapsed() < DEBOUNCE,
        "the debounced write could have run before the stop"
    );
    let saved = ac2_traces::session::load(&home.autosave()).unwrap();
    assert_eq!(saved.traces.len(), 1);
}

/// A stdin that ends at once was never a parent's pipe: the daemon still stops in order,
/// and the log says at error level that the flag was misused.
#[test]
fn an_early_stdin_eof_is_logged_as_an_error() {
    let home = Home::new();
    let mut p = home.ac2d();
    p.arg("--ephemeral")
        .args(home.pair("pair"))
        .arg("--stop-on-stdin-eof");
    let mut d = Daemon::spawn(p);
    assert!(d.wait(T).success());
    let log = read(&home.logs().join("ac2d-sim.log"));
    let line = log
        .lines()
        .find(|l| l.contains("--stop-on-stdin-eof"))
        .unwrap_or_else(|| panic!("{log}"));
    assert!(line.contains("ERROR"), "{line}");
}

/// `--ephemeral` keeps nothing: after an edit, a session saved by name, a wait past the
/// autosave's debounce and an orderly stop, the only files in the whole home are its logs,
/// `ac2d-sim.log` and the audit trail `ac2d-sim-audit.log`, and what the user's daemon had
/// staged in the user's session directory, untouched. The session went to a directory of
/// the daemon's own, gone once it stopped.
#[test]
fn ephemeral_writes_nothing_but_its_log() {
    let home = Home::new();
    let staged = home.path("data/sessions/.incoming/upload-1/part");
    std::fs::create_dir_all(staged.parent().unwrap()).unwrap();
    std::fs::write(&staged, b"the user's daemon is unpacking this").unwrap();
    let mut p = home.ac2d();
    p.arg("--ephemeral")
        .args(home.pair("pair"))
        .arg("--stop-on-stdin-eof")
        .stdin(Stdio::piped());
    let (mut d, ctrl, _) = Daemon::spawn_printing(p);
    let stdin = d.stdin();
    let mut c = Client::connect(&Context::new().unwrap(), &ctrl);
    import(&mut c, "forgotten");
    let ReplyBody::SessionFile(saved) = c.ok(Command::FileSave {
        session: ac2_proto::model::SessionRef::Name {
            name: "scratch".into(),
        },
        overwrite: false,
    }) else {
        panic!("file.save answers with the session")
    };
    let saved = PathBuf::from(saved.path);
    assert!(
        saved.starts_with(std::env::temp_dir()),
        "{}",
        saved.display()
    );
    assert!(!saved.starts_with(home.root.path()), "{}", saved.display());
    assert!(saved.is_dir());
    std::thread::sleep(DEBOUNCE + Duration::from_millis(500));
    drop(stdin);
    assert!(d.wait(T).success());
    assert!(!saved.parent().unwrap().exists(), "{}", saved.display());
    assert_eq!(
        home.files(),
        vec![
            PathBuf::from("data/sessions/.incoming/upload-1/part"),
            PathBuf::from("logs/ac2d-sim-audit.log"),
            PathBuf::from("logs/ac2d-sim.log")
        ]
    );
}

/// A hard kill at instants around the debounced write (traces first, then the manifest
/// renamed into place) leaves an autosave the next daemon restores, with at least the edits
/// of the write before. Between the current manifest becoming the previous one and the new
/// one landing there is no current manifest, and the restore takes the previous; so the
/// check is what a restart restores, not a read of the current manifest alone. The write
/// takes milliseconds, so the kills sample the window rather than promise to land inside
/// it.
#[test]
fn slow_a_kill_around_the_autosave_write_leaves_a_loadable_autosave() {
    for offset_ms in [0u64, 5, 10, 20, 40] {
        let home = Home::new();
        let mut p = home.ac2d_with_stores();
        p.args(home.pair("pair"));
        let (mut d, ctrl, _) = Daemon::spawn_printing(p);
        let mut c = Client::connect(&Context::new().unwrap(), &ctrl);
        import(&mut c, "first");
        let manifest = home.autosave().join("session.json");
        wait_for("first autosave", || manifest.exists());
        for i in 0..4 {
            import(&mut c, &format!("more {i}"));
        }
        std::thread::sleep(DEBOUNCE + Duration::from_millis(offset_ms));
        d.kill();
        drop(c);
        let mut p = home.ac2d_with_stores();
        p.args(home.pair("pair"));
        let (_next, ctrl, _) = Daemon::spawn_printing(p);
        let mut c = Client::connect(&Context::new().unwrap(), &ctrl);
        let snap = c.snapshot(Command::StateSnapshot);
        // A cut write is not damage: nothing is set aside.
        let damaged = &snap.state.rig.damaged_files;
        assert!(damaged.is_empty(), "killed {offset_ms} ms in: {damaged:?}");
        let traces = snap.state.traces.len();
        assert!(
            matches!(traces, 1 | 5),
            "killed {offset_ms} ms into the write: {traces} traces restored"
        );
    }
}

/// Under a zone the host names only by a rule, an SPL log's header gives the offset in
/// force when the log started, not the one when it was written: a log started in summer
/// and saved in winter says summer's. Only where `TZ` sets the host's local time.
#[cfg(unix)]
#[test]
fn a_logs_zone_offset_is_the_one_at_its_start() {
    use ac2_proto::model::SessionRef;
    let home = Home::new();
    let mut p = home.ac2d_with_stores();
    p.args(home.pair("zone"))
        .env("TZ", "EET-2EEST,M3.5.0/3,M10.5.0/4");
    let (_d, ctrl, _) = Daemon::spawn_printing(p);
    let ctx = Context::new().unwrap();
    let mut c = Client::connect(&ctx, &ctrl);
    c.ok(Command::StreamOpen {
        config: common::stream(false),
    });
    for input in [0, 1] {
        c.ok(Command::MeasCreate {
            config: common::spl(&format!("in {input}"), input),
        });
    }
    let ids: Vec<_> = c.state().measurements.iter().map(|m| m.id).collect();
    for meas in &ids {
        c.ok(Command::MeasStart { meas: *meas });
    }
    std::thread::sleep(Duration::from_millis(2500));
    let path = |d: &Path| SessionRef::Path {
        path: d.to_string_lossy().into_owned(),
    };
    let first = home.path("first");
    c.ok(Command::FileSave {
        session: path(&first),
        overwrite: false,
    });
    let logs = |d: &Path| -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = std::fs::read_dir(d.join("spl"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.to_string_lossy().ends_with(".csv"))
            .filter(|p| !p.to_string_lossy().ends_with(".bands.csv"))
            .collect();
        v.sort();
        v
    };
    let started = ["2026-01-15T12:00:00.000Z", "2026-07-15T12:00:00.000Z"];
    let files = logs(&first);
    assert_eq!(files.len(), 2, "{files:?}");
    for (f, at) in files.iter().zip(started) {
        let text = read(f);
        let line = text.lines().find(|l| l.starts_with("# started: ")).unwrap();
        std::fs::write(f, text.replace(line, &format!("# started: {at}"))).unwrap();
    }
    c.ok(Command::FileLoad {
        session: path(&first),
        discard: true,
    });
    let second = home.path("second");
    c.ok(Command::FileSave {
        session: path(&second),
        overwrite: false,
    });
    let zones: Vec<String> = logs(&second)
        .iter()
        .map(|f| {
            let text = read(f);
            let at = text.lines().find(|l| l.starts_with("# started: ")).unwrap();
            let zone = text.lines().find(|l| l.starts_with("# zone: ")).unwrap();
            format!("{at} {zone}")
        })
        .collect();
    assert_eq!(
        zones,
        [
            "# started: 2026-01-15T12:00:00.000Z # zone: +02:00",
            "# started: 2026-07-15T12:00:00.000Z # zone: +03:00"
        ]
    );
}
