//! A daemon that is still reading its autosave: clients are answered that it is restoring,
//! never shown an empty session, and nothing reaches the autosave until the session is
//! whole. One trace file is a FIFO until a test lets it be read, so the restore lasts
//! exactly as long as the test wants, whatever the machine.
#![allow(clippy::unwrap_used)]

use crate::common;

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ac2_client::{ClientConfig, Endpoints, Retry};
use ac2_proto::model::*;
use ac2_proto::units::*;
use ac2_proto::{Command, ErrorDetail, Reply, ReplyBody, Request};
use ac2d::{AutosaveConfig, Daemon, Handle, Listen};
use common::*;

const T: Duration = Duration::from_secs(10);
/// Longer than the daemon's wait before it writes a change to the autosave.
const PAST_THE_DEBOUNCE: Duration = Duration::from_millis(1800);
const TRACES: usize = 3;

fn start(listen: Listen, dir: &Path) -> Handle {
    init_log();
    let mut cfg = config(manual_rig(), listen);
    cfg.session_dir = Some(dir.join("sessions"));
    cfg.rig_settings = Some(dir.join("rig.json"));
    cfg.rig_logs = Some(dir.join("rig-logs"));
    cfg.autosave = Some(AutosaveConfig {
        dir: dir.join("autosave"),
        restore: true,
    });
    Daemon::start(cfg).unwrap()
}

/// An autosave of [`TRACES`] traces and a meter, and a rig meter, whose load at start
/// counts as a change to write.
fn seed(c: &mut Client) {
    for i in 0..TRACES {
        import_fixture(
            c,
            "rew_export.txt",
            &format!("t{i}.txt"),
            TraceOwner::Imported,
        );
    }
    c.ok(Command::MeasCreate {
        config: spl("level", 1),
    });
    c.ok(Command::MeasCreate {
        config: MeasConfig {
            scope: MeasScope::Rig,
            ..spl("stage", 0)
        },
    });
}

/// A trace file of the autosave that is read only once it is let.
struct Held {
    file: PathBuf,
    bytes: Vec<u8>,
}

impl Held {
    fn new(autosave: &Path) -> Self {
        let file = std::fs::read_dir(autosave.join("traces"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .min()
            .unwrap();
        let bytes = std::fs::read(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        let made = std::process::Command::new("mkfifo").arg(&file).status();
        assert!(made.unwrap().success());
        Self { file, bytes }
    }

    /// Puts the file back, with nobody reading the FIFO.
    fn put_back(&self) {
        let whole = self.file.with_extension("whole");
        std::fs::write(&whole, &self.bytes).unwrap();
        std::fs::rename(&whole, &self.file).unwrap();
    }

    /// Lets the daemon read it. Blocks until the daemon is at it.
    fn release(&self) {
        let mut fifo = std::fs::OpenOptions::new()
            .write(true)
            .open(&self.file)
            .unwrap();
        self.put_back();
        fifo.write_all(&self.bytes).unwrap();
    }

    /// Every other file under `dir`, with its content.
    fn others(&self, dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
        fn walk(dir: &Path, skip: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
            for e in std::fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    walk(&p, skip, out);
                } else if p != skip {
                    out.insert(p.clone(), std::fs::read(&p).unwrap());
                }
            }
        }
        let mut out = BTreeMap::new();
        walk(dir, &self.file, &mut out);
        out
    }
}

fn once(c: &mut Client, id: u64, cmd: Command) -> Reply {
    c.call_once(&Request::new(RequestId(id), cmd), Instant::now() + T)
}

fn assert_restoring(r: &Reply) {
    let e = r.result.as_ref().unwrap_err();
    assert_eq!(e.detail, Some(ErrorDetail::Restoring), "{e:?}");
}

/// Sees the daemon restoring through a raw client: hello and the state answer, the state
/// says it is restoring, and a command is refused undone.
fn sees_restoring(c: &mut Client) {
    let hello = once(
        c,
        900,
        Command::Hello {
            client: "early".into(),
        },
    );
    assert!(matches!(hello.result, Ok(ReplyBody::Welcome(_))));
    match once(c, 901, Command::StateSnapshot).result.unwrap() {
        ReplyBody::Snapshot(s) => {
            assert_eq!(s.state.autosave.state, AutosaveState::Restoring);
        }
        other => panic!("{other:?}"),
    }
    assert_restoring(&once(c, 902, Command::TraceList));
}

/// The whole way for a client that was there before the restart and one that comes during
/// it. The mirror never holds a session short of a trace, the refused command runs under
/// the same id once the session is in, and nothing is written while it is not, though the
/// rig meter's load left a change waiting.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn clients_see_a_restoring_rig_then_the_whole_session() {
    let dir = tempfile::tempdir().unwrap();
    let autosave = dir.path().join("autosave");
    let h = start(local(dir.path()), dir.path());
    let same = || Listen::Local {
        ctrl: h.ctrl_endpoint().to_owned(),
        data: h.data_endpoint().to_owned(),
    };
    let listen = same();
    seed(&mut Client::connect(h.context(), h.ctrl_endpoint()));
    let ep = Endpoints {
        ctrl: h.ctrl_endpoint().to_owned(),
        data: h.data_endpoint().to_owned(),
    };
    let app = mirror(&h, "app").await;
    // Fewest traces of any state the mirror showed.
    let fewest = Arc::new(Mutex::new(usize::MAX));
    let mut views = app.watch();
    let seen = fewest.clone();
    let watcher = tokio::spawn(async move {
        while views.changed().await.is_ok() {
            if let Some(s) = &views.borrow_and_update().state {
                let mut f = seen.lock().unwrap();
                *f = (*f).min(s.traces.len());
            }
        }
    });
    tokio::task::spawn_blocking(move || h.shutdown())
        .await
        .unwrap();

    let held = Held::new(&autosave);
    let before = held.others(&autosave);
    let h = start(listen, dir.path());
    let began = Instant::now();
    let mut raw = Client::connect(h.context(), h.ctrl_endpoint());
    sees_restoring(&mut raw);
    assert!(began.elapsed() < Duration::from_secs(1), "{began:?}");
    let ka = Sub::connect(h.context(), h.data_endpoint(), &[b"ka"]);
    assert!(ka.ka(T).is_some());
    until("the mirror says restoring", T, || app.view().restoring).await;
    assert!(app.view().state.is_none() && !app.view().synced());

    // A client gives up as on a daemon that does not answer, and says why.
    let mut cfg = ClientConfig::new(ep, "short");
    cfg.retry = Retry {
        timeout: Duration::from_millis(300),
        retries: 0,
    };
    let short = ac2_client::Client::connect(cfg).await.unwrap();
    assert!(
        short
            .call(Command::TraceList)
            .await
            .unwrap_err()
            .is_restoring()
    );
    assert!(short.snapshot().await.unwrap_err().is_restoring());
    let e = short.wait_synced(Duration::from_millis(700)).await;
    assert!(e.unwrap_err().is_restoring());

    let asked = {
        let c = app.clone();
        tokio::spawn(async move { c.call(Command::TraceList).await })
    };
    let create = || Command::MeasCreate {
        config: spl("early", 1),
    };
    assert_restoring(&once(&mut raw, 903, create()));
    tokio::time::sleep(PAST_THE_DEBOUNCE).await;
    sees_restoring(&mut raw);
    assert_eq!(held.others(&autosave), before);

    held.release();
    let ReplyBody::Traces(t) = asked.await.unwrap().unwrap() else {
        panic!("trace.list answers with traces")
    };
    assert_eq!(t.len(), TRACES);
    until("synced", T, || app.view().synced()).await;
    assert!(!app.view().restoring);
    assert_eq!(*fewest.lock().unwrap(), TRACES);
    let st = raw.state();
    assert_eq!(st.traces.len(), TRACES);
    assert_eq!(st.measurements.len(), 2);
    assert_ne!(st.autosave.saved_at, None);
    assert!(once(&mut raw, 903, create()).result.is_ok());
    assert_eq!(raw.state().measurements.len(), 3);
    watcher.abort();
    drop((app, short));
    tokio::task::spawn_blocking(move || h.shutdown())
        .await
        .unwrap();
}

/// A stop while the session is read writes nothing: the next start finds all of it.
#[test]
fn a_stop_while_restoring_leaves_the_autosave() {
    let dir = tempfile::tempdir().unwrap();
    let autosave = dir.path().join("autosave");
    let h = start(local(dir.path()), dir.path());
    seed(&mut Client::connect(h.context(), h.ctrl_endpoint()));
    h.shutdown();

    let held = Held::new(&autosave);
    let before = held.others(&autosave);
    let h = start(local(dir.path()), dir.path());
    sees_restoring(&mut Client::connect(h.context(), h.ctrl_endpoint()));
    h.stopper().stop();
    std::thread::scope(|s| {
        s.spawn(|| held.release());
        h.shutdown();
    });
    assert_eq!(held.others(&autosave), before);

    let h = start(local(dir.path()), dir.path());
    let mut c = Client::connect(h.context(), h.ctrl_endpoint());
    let st = c.state();
    assert_eq!((st.traces.len(), st.measurements.len()), (TRACES, 2));
    assert!(st.rig.damaged_files.is_empty());
    drop(c);
    h.shutdown();
}

/// The binary under a service manager: `READY=1` waits for the session, which clients do
/// not, and a kill while it is read costs nothing.
#[test]
fn ready_waits_for_the_session_and_a_kill_keeps_it() {
    let dir = tempfile::tempdir().unwrap();
    let autosave = dir.path().join("autosave");
    let h = start(local(dir.path()), dir.path());
    seed(&mut Client::connect(h.context(), h.ctrl_endpoint()));
    h.shutdown();

    let notify = dir.path().join("notify");
    let sock = std::os::unix::net::UnixDatagram::bind(&notify).unwrap();
    sock.set_nonblocking(true).unwrap();
    let told = |what: &str| {
        let mut buf = [0u8; 256];
        std::iter::from_fn(|| {
            let n = sock.recv(&mut buf).ok()?;
            Some(String::from_utf8_lossy(&buf[..n]).into_owned())
        })
        .any(|m| m.contains(what))
    };
    let at = |f: &str| dir.path().join(f);
    let ctrl = format!("ipc://{}", at("p/ctrl.sock").display());
    let spawn = || {
        std::process::Command::new(env!("CARGO_BIN_EXE_ac2d"))
            .args(["--backend", "fake", "--no-mdns", "--ctrl", &ctrl, "--data"])
            .arg(format!("ipc://{}", at("p/data.sock").display()))
            .args(["--autosave".as_ref(), autosave.as_os_str()])
            .args(["--settings".as_ref(), at("rig.json").as_os_str()])
            .args(["--rig-logs".as_ref(), at("rig-logs").as_os_str()])
            .args(["--cal-store".as_ref(), at("cal.json").as_os_str()])
            .args(["--plans".as_ref(), at("plans").as_os_str()])
            .args(["--recordings".as_ref(), at("recordings").as_os_str()])
            .env("AC2_RUNTIME_DIR", at("runtime"))
            .env("AC2_CONFIG_DIR", at("config"))
            .env("AC2_LOG_DIR", at("logs"))
            .env("AC2_SESSION_DIR", at("sessions"))
            .env("HOME", at("home"))
            .env("XDG_CONFIG_HOME", at("xdg/config"))
            .env("XDG_DATA_HOME", at("xdg/data"))
            .env("XDG_STATE_HOME", at("xdg/state"))
            .env("XDG_RUNTIME_DIR", at("xdg/runtime"))
            .env_remove("JOURNAL_STREAM")
            .env("NOTIFY_SOCKET", &notify)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap()
    };
    let ctx = ac2_zmq::Context::new().unwrap();

    let held = Held::new(&autosave);
    let before = held.others(&autosave);
    let mut d = spawn();
    sees_restoring(&mut Client::connect(&ctx, &ctrl));
    assert!(!told("READY=1"));
    d.kill().unwrap();
    d.wait().unwrap();
    assert_eq!(held.others(&autosave), before);

    let mut d = spawn();
    let mut c = Client::connect(&ctx, &ctrl);
    sees_restoring(&mut c);
    assert!(!told("READY=1"));
    held.release();
    let st = c.state();
    d.kill().unwrap();
    d.wait().unwrap();
    assert_eq!((st.traces.len(), st.measurements.len()), (TRACES, 2));
    assert!(told("READY=1"), "sent before any command is taken");
}
