//! The app starts this computer's `ac2d` once as it starts, whatever rig it shows first.
//! The `ac2d` started is a stub script that writes a line per start and then waits on its
//! pipe as `--stop-on-stdin-eof` does (or exits as one that lost the instance lock): never
//! a daemon, so nothing opens audio. Unix only, for the script.
//!
//! What the app started is read from its own record ([`App::watched_daemons`]): it starts
//! an `ac2d` only inside `App::new` or on a rig's choice, synchronously, so the record right
//! after either is final and a test that expects none cannot pass early.
//!
//! Each test points the process's `AC2_RUNTIME_DIR` and `AC2_LOG_DIR` at its own folder
//! (the local link and the stub's log name, never the user's own daemon's): the file relies
//! on nextest running each test in a process of its own.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ac2_client::{ClientConfig, Endpoints};
use ac2_scene::theme::ThemeName;
use ac2_ui::conn::Target;
use ac2_ui::connect::{Choice, ConnectDialog};
use ac2_ui::keys::Keymap;
use ac2_ui::prefs::{RememberedRig, RigAddr, UiPrefs};
use ac2_ui::spawn::Kind;
use ac2_ui::state::{ConnState, Severity};
use ac2_ui::{App, AppOptions};
use eframe::egui;
use egui_kittest::Harness;

/// What stands where the app's `ac2d` is.
#[derive(Clone, Copy)]
enum Stub {
    /// Runs until its pipe closes, as an owned `ac2d` does.
    Serves,
    /// Exits at once as an `ac2d` that found another holding the instance lock.
    LostLock,
    /// A file that cannot be run: an `ac2d` found that fails to start.
    Broken,
    /// Nothing: an installation with no `ac2d` beside the app.
    Missing,
}

/// The daemon the command line names.
#[derive(Clone, Copy)]
enum Named<'a> {
    None,
    /// `--remote HOST`, its link set up.
    Linked(&'a str),
    /// `--remote HOST` whose client setup failed (no key pinned): no link, the name stays.
    Unlinked(&'a str),
}

/// A documentation address: nothing answers there.
const ELSEWHERE: &str = "192.0.2.1";

struct Setup {
    tmp: tempfile::TempDir,
    stub: PathBuf,
}

impl Setup {
    fn new(stub: Stub) -> Self {
        let tmp = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        for (var, sub) in [("AC2_LOG_DIR", "logs"), ("AC2_RUNTIME_DIR", "run")] {
            // SAFETY: nextest runs each test in a process of its own, and this runs before
            // the test starts any thread that reads the environment.
            unsafe { std::env::set_var(var, tmp.path().join(sub)) };
        }
        let calls = tmp.path().join("calls");
        let stub_path = tmp.path().join("ac2d");
        let (end, mode) = match stub {
            Stub::Serves => ("exec cat >/dev/null".to_owned(), 0o755),
            Stub::LostLock => (format!("exit {}", ac2_ui::spawn::ANOTHER_RUNNING), 0o755),
            Stub::Broken => (String::new(), 0o644),
            Stub::Missing => {
                return Self {
                    tmp,
                    stub: stub_path,
                };
            }
        };
        std::fs::write(
            &stub_path,
            format!("#!/bin/sh\necho \"$*\" >> '{}'\n{end}\n", calls.display()),
        )
        .unwrap_or_else(|e| panic!("{e}"));
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&stub_path, std::fs::Permissions::from_mode(mode))
            .unwrap_or_else(|e| panic!("{e}"));
        Self {
            tmp,
            stub: stub_path,
        }
    }

    /// The stub's starts so far, a line of arguments each.
    fn starts(&self) -> Vec<String> {
        read_lines(&self.tmp.path().join("calls"))
    }

    fn options(&self, named: Named<'_>, start: Option<Choice>, prefs: UiPrefs) -> AppOptions {
        let (target, named_ctrl) = match named {
            Named::None => (None, None),
            Named::Linked(host) => {
                let t = remote(host);
                let ctrl = t.config.endpoints.ctrl.clone();
                (Some(t), Some(ctrl))
            }
            Named::Unlinked(host) => (None, Some(remote(host).config.endpoints.ctrl)),
        };
        AppOptions {
            target,
            target_addr: None,
            start,
            local_at_start: true,
            named_ctrl,
            ac2d: Some(self.stub.clone()),
            at_exit: None,
            theme: ThemeName::Dark,
            keymap: Keymap::default(),
            keymap_path: None,
            prefs,
            prefs_path: None,
            notices: vec![],
            started: Instant::now(),
            bench_startup: false,
            smoke: false,
            open_session_dialog: false,
            client_key: None,
            connect: Some(ac2_ui::app::ConnectSetup {
                key_dir: self.tmp.path().join("keys"),
                client_name: "ac2-ui test".into(),
                discovery: false,
            }),
            rasterizer: Some(ac2_plot::Rasterizer::Software),
        }
    }
}

fn read_lines(p: &Path) -> Vec<String> {
    std::fs::read_to_string(p)
        .map(|s| s.lines().map(str::to_owned).collect())
        .unwrap_or_default()
}

fn harness(opts: AppOptions) -> Harness<'static, App> {
    let mut h = Harness::builder()
        .with_size(egui::vec2(1280.0, 800.0))
        .build_eframe(move |cc| App::new(cc, opts));
    h.state_mut().health_measured = false;
    h
}

fn remote(host: &str) -> Target {
    let endpoints = Endpoints {
        ctrl: format!("tcp://{host}:47820"),
        data: format!("tcp://{host}:47821"),
    };
    Target {
        config: ClientConfig::new(endpoints, "ac2-ui test"),
        describe: format!("daemon at {host}:47820"),
    }
}

fn prefs() -> UiPrefs {
    crate::common::grid_ui_prefs()
}

fn remembered_here() -> UiPrefs {
    let mut p = prefs();
    p.rigs = vec![RememberedRig {
        id: ac2_proto::units::RigId(0x36),
        name: "ac2 on this computer".into(),
        addr: RigAddr::Local,
    }];
    p
}

/// The slot of the rig on this computer.
fn local_slot(app: &App) -> u32 {
    app.state
        .rigs()
        .find(|r| r.addr == Some(RigAddr::Local))
        .map(|r| r.slot)
        .unwrap_or_else(|| panic!("no rig on this computer"))
}

fn faults(app: &App) -> Vec<String> {
    app.state
        .toasts
        .list
        .iter()
        .filter(|t| t.severity == Severity::Fault)
        .map(|t| t.text.clone())
        .collect()
}

/// Steps frames (in real time: the stub runs on its own) until `done` holds, at most 20 s.
fn step_until(h: &mut Harness<'_, App>, what: &str, done: impl Fn(&App) -> bool) {
    let t0 = Instant::now();
    while !done(h.state()) {
        assert!(t0.elapsed() < Duration::from_secs(20), "{what}");
        h.step();
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_remote_first_rig_starts_this_computers_ac2d_once() {
    let s = Setup::new(Stub::Serves);
    let h = harness(s.options(Named::Linked(ELSEWHERE), None, prefs()));
    assert_eq!(h.state().watched_daemons(), [(Kind::Local, None)]);
    // No rig is added for it: the remote rig is the only one.
    assert_eq!(h.state().state.rigs().count(), 1);
    assert!(h.state().state.rig.addr.is_none());
    let t0 = Instant::now();
    while s.starts().is_empty() {
        assert!(t0.elapsed() < Duration::from_secs(20), "the stub never ran");
        std::thread::sleep(Duration::from_millis(10));
    }
    // Owned (Settings › Connection stops it with the app), and nothing else passed: how it
    // listens is its own setting.
    assert_eq!(s.starts(), ["--stop-on-stdin-eof"]);
    // The app goes: the child it owns stops with it (the stub ends when its pipe closes).
    drop(h);
}

/// Another computer's rig remembered first, this computer's second: the app opens on this
/// computer's rig, the other held beside it.
#[test]
fn this_computers_rig_is_shown_first_though_remembered_second() {
    let s = Setup::new(Stub::Serves);
    let mut p = prefs();
    let elsewhere = remote(ELSEWHERE).config.endpoints;
    p.rigs = vec![
        RememberedRig {
            id: ac2_proto::units::RigId(0x51),
            name: "the other rig".into(),
            addr: RigAddr::Endpoints {
                ctrl: elsewhere.ctrl,
                data: elsewhere.data,
            },
        },
        remembered_here().rigs.remove(0),
    ];
    let h = harness(s.options(Named::None, None, p));
    let app = h.state();
    assert_eq!(app.state.rigs().count(), 2);
    assert_eq!(app.state.rig.addr, Some(RigAddr::Local));
    assert_eq!(app.state.rig.name, "ac2 on this computer");
    assert_eq!(
        app.watched_daemons(),
        [(Kind::Local, Some(app.state.rig.slot))]
    );
}

#[test]
fn start_ac2d_off_starts_none() {
    let s = Setup::new(Stub::Serves);
    let mut p = prefs();
    p.daemon.start_local = false;
    let h = harness(s.options(Named::Linked(ELSEWHERE), None, p));
    assert!(h.state().watched_daemons().is_empty());
}

#[test]
fn a_daemon_named_on_this_computer_is_left_to_its_service() {
    // A kiosk's `--remote 127.0.0.1` beside the ac2d its unit runs.
    let s = Setup::new(Stub::Serves);
    let h = harness(s.options(Named::Linked("127.0.0.1"), None, prefs()));
    assert!(h.state().watched_daemons().is_empty());
}

#[test]
fn a_daemon_named_on_this_computer_is_left_to_it_when_its_link_cannot_be_set_up() {
    let s = Setup::new(Stub::Serves);
    let h = harness(s.options(Named::Unlinked("127.0.0.1"), None, prefs()));
    assert!(h.state().watched_daemons().is_empty());
    drop(h);
    // Another computer's, not set up: this computer's is still started.
    let s = Setup::new(Stub::Serves);
    let h = harness(s.options(Named::Unlinked(ELSEWHERE), None, prefs()));
    assert_eq!(h.state().watched_daemons(), [(Kind::Local, None)]);
}

#[test]
fn this_computer_first_and_remembered_starts_one() {
    let s = Setup::new(Stub::Serves);
    let start = Some(Choice::Local { backend: None });
    let h = harness(s.options(Named::None, start, remembered_here()));
    let app = h.state();
    assert_eq!(
        app.watched_daemons(),
        [(Kind::Local, Some(local_slot(app)))]
    );
}

#[test]
fn a_remembered_rig_on_this_computer_beside_a_remote_one_starts_one() {
    // ketunkolo: `--remote` to the other rig, its own rig remembered.
    let s = Setup::new(Stub::Serves);
    let h = harness(s.options(Named::Linked(ELSEWHERE), None, remembered_here()));
    let app = h.state();
    assert_eq!(app.state.rigs().count(), 2);
    assert_eq!(
        app.watched_daemons(),
        [(Kind::Local, Some(local_slot(app)))]
    );
}

#[test]
fn this_computer_added_later_takes_the_ac2d_started_at_launch() {
    let s = Setup::new(Stub::Serves);
    let mut h = harness(s.options(Named::Linked(ELSEWHERE), None, prefs()));
    assert_eq!(h.state().watched_daemons(), [(Kind::Local, None)]);
    let ctx = h.ctx.clone();
    let kd = ac2_client::KeyDir::new(s.tmp.path().join("keys"));
    h.state_mut()
        .open_connect(ConnectDialog::new(kd, "ac2-ui test", true, None));
    h.state_mut()
        .connect_to(&ctx, Choice::Local { backend: None });
    let app = h.state();
    assert!(!app.connect_open(), "this computer added");
    assert_eq!(app.state.rigs().count(), 2);
    // The same child, now the new rig's: none started beside it.
    assert_eq!(
        app.watched_daemons(),
        [(Kind::Local, Some(local_slot(app)))]
    );
}

#[test]
fn an_ac2d_that_finds_another_running_leaves_the_remote_rig_alone() {
    let s = Setup::new(Stub::LostLock);
    // The harness's first frames may already have seen the stub end: that it ran is read
    // from its line below.
    let mut h = harness(s.options(Named::Linked(ELSEWHERE), None, prefs()));
    step_until(&mut h, "its end was never seen", |a| {
        a.watched_daemons().is_empty()
    });
    // A frame after the end was handled: anything it reported is in the state now.
    h.step();
    let app = h.state();
    assert!(
        !matches!(app.state.rig.conn, ConnState::Failed { .. }),
        "{:?}",
        app.state.rig.conn
    );
    assert!(!app.connect_open(), "the connect dialog opened");
    assert!(faults(app).is_empty(), "{:?}", faults(app));
    assert_eq!(s.starts().len(), 1);
}

#[test]
fn no_ac2d_beside_the_app_is_said_only_in_the_log() {
    let s = Setup::new(Stub::Missing);
    let h = harness(s.options(Named::Linked(ELSEWHERE), None, prefs()));
    let app = h.state();
    assert!(app.watched_daemons().is_empty());
    assert!(faults(app).is_empty(), "{:?}", faults(app));
}

#[test]
fn an_ac2d_that_cannot_start_is_said_once() {
    let s = Setup::new(Stub::Broken);
    let h = harness(s.options(Named::Linked(ELSEWHERE), None, prefs()));
    let app = h.state();
    assert!(app.watched_daemons().is_empty());
    assert_eq!(faults(app).len(), 1, "{:?}", faults(app));
}

#[test]
fn a_first_rig_whose_ac2d_cannot_start_is_not_tried_again_at_launch() {
    let s = Setup::new(Stub::Broken);
    let start = Some(Choice::Local { backend: None });
    let h = harness(s.options(Named::None, start, prefs()));
    let app = h.state();
    assert!(app.watched_daemons().is_empty());
    // Said once, by the first rig's connect dialog; the launch start adds nothing.
    assert!(app.connect_open(), "the first rig's failure is not shown");
    assert!(faults(app).is_empty(), "{:?}", faults(app));
}
