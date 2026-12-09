//! A real SIGTERM to the app's process, as `systemctl stop` sends it: the watcher sets the
//! flag, the next pass asks the window to close without building a frame, and the close
//! runs the quit as the close button does (preferences written, the owned `ac2d` stopped).
//! The window here is egui_kittest's, so eframe's own loop is played by hand: the close
//! request comes back as the next pass's input, and `on_exit` is called as eframe calls it.
//!
//! When no pass answers (a window the compositor does not show, a stuck frame) the process
//! ends itself after the answer time; when the quit a pass began never ends, after the quit
//! time; on a second signal, at once. Those run this binary again as a child with no real
//! window, because they end the process.
//!
//! Its own binary: the signal and the flag are the whole process's, and a process gets one
//! handler. Unix only (the signal, the stub `ac2d` script).
#![cfg(unix)]

use std::path::Path;
use std::time::{Duration, Instant};

use ac2_client::{ClientConfig, Endpoints};
use ac2_scene::theme::ThemeName;
use ac2_ui::conn::Target;
use ac2_ui::keys::Keymap;
use ac2_ui::quit_signal::Deadlines;
use ac2_ui::{App, AppOptions};
use eframe::egui;
use egui_kittest::Harness;

/// A documentation address: nothing answers there.
const ELSEWHERE: &str = "192.0.2.1";

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_default()
}

fn wait_for(what: &str, done: impl Fn() -> bool) {
    let t0 = Instant::now();
    while !done() {
        assert!(t0.elapsed() < Duration::from_secs(20), "{what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn commands(h: &Harness<'_, App>) -> Vec<egui::ViewportCommand> {
    h.output()
        .viewport_output
        .get(&egui::ViewportId::ROOT)
        .map(|v| v.commands.clone())
        .unwrap_or_default()
}

fn sigterm_self() {
    let kill = std::process::Command::new("kill")
        .args(["-TERM", &std::process::id().to_string()])
        .status()
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(kill.success());
}

/// The child's markers: extra name filters no test has, so only a run given one acts.
const NO_PASS: &str = "child-no-pass";
const STUCK: &str = "child-quit-stuck";
const TWICE: &str = "child-signalled-twice";
/// The child's deadlines when it waits for one; the other is never reached.
const ANSWER: Duration = Duration::from_millis(300);
const QUIT: Duration = Duration::from_millis(500);
const NEVER: Duration = Duration::from_secs(3600);

#[test]
fn child() {
    let args: Vec<String> = std::env::args().collect();
    let is = |m: &str| args.iter().any(|a| a == m);
    let (no_pass, stuck, twice) = (is(NO_PASS), is(STUCK), is(TWICE));
    if !(no_pass || stuck || twice) {
        return;
    }
    // No window runs a pass here: a pass's part is played by hand or not at all.
    let ctx = egui::Context::default();
    // Each case waits on one deadline; the stuck quit is answered at once, so its short
    // answer time passes unnoticed.
    let deadlines = Deadlines {
        answer: if twice { NEVER } else { ANSWER },
        quit: if stuck { QUIT } else { NEVER },
    };
    ac2_ui::quit_signal::install(&ctx, deadlines).unwrap_or_else(|e| panic!("{e}"));
    sigterm_self();
    if stuck {
        // A pass answers and begins a quit that never ends.
        wait_for(
            "the signal never set the flag",
            ac2_ui::quit_signal::requested,
        );
        ac2_ui::quit_signal::answered();
    }
    if twice {
        wait_for(
            "the signal never set the flag",
            ac2_ui::quit_signal::requested,
        );
        sigterm_self();
    }
    std::thread::sleep(Duration::from_secs(30));
    panic!("still running");
}

/// The child's exit status, its stderr and how long it ran.
fn run_child(marker: &str) -> (Option<i32>, String, Duration) {
    let exe = std::env::current_exe().unwrap_or_else(|e| panic!("{e}"));
    let t0 = Instant::now();
    let out = std::process::Command::new(exe)
        .args([
            "child",
            marker,
            "--exact",
            "--nocapture",
            "--test-threads=1",
        ])
        .output()
        .unwrap_or_else(|e| panic!("{e}"));
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        t0.elapsed(),
    )
}

/// No pass answers: the process ends at the answer time, not the quit time.
#[test]
fn with_no_pass_the_answer_time_ends_the_process() {
    let (code, err, took) = run_child(NO_PASS);
    assert_eq!(code, Some(ac2_ui::quit_signal::FORCED_QUIT), "{err}");
    assert!(
        err.contains("no frame answered a termination signal"),
        "{err}"
    );
    assert!(took >= ANSWER && took < Duration::from_secs(10), "{took:?}");
}

/// A pass answers, but the quit it began never ends: the quit time ends the process.
#[test]
fn a_quit_that_never_ends_is_ended_by_the_quit_time() {
    let (code, err, took) = run_child(STUCK);
    assert_eq!(code, Some(ac2_ui::quit_signal::FORCED_QUIT), "{err}");
    assert!(
        err.contains("the quit on a termination signal took over"),
        "{err}"
    );
    assert!(
        took >= ANSWER + QUIT && took < Duration::from_secs(10),
        "{took:?}"
    );
}

#[test]
fn a_second_signal_ends_the_process_at_once() {
    let (code, err, took) = run_child(TWICE);
    assert_eq!(code, Some(ac2_ui::quit_signal::FORCED_QUIT), "{err}");
    assert!(err.contains("a second termination signal"), "{err}");
    assert!(took < Duration::from_secs(10), "{took:?}");
}

#[test]
fn a_termination_signal_quits_as_the_close_button_does() {
    let tmp = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
    for (var, sub) in [("AC2_LOG_DIR", "logs"), ("AC2_RUNTIME_DIR", "run")] {
        // SAFETY: this binary's only test, run before it starts any thread.
        unsafe { std::env::set_var(var, tmp.path().join(sub)) };
    }
    // An owned `ac2d` serves until its pipe closes; the line after says it was stopped.
    let calls = tmp.path().join("calls");
    let stub = tmp.path().join("ac2d");
    std::fs::write(
        &stub,
        format!(
            "#!/bin/sh\necho started >> '{c}'\ncat >/dev/null\necho stopped >> '{c}'\n",
            c = calls.display()
        ),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755))
        .unwrap_or_else(|e| panic!("{e}"));
    let prefs_path = tmp.path().join("ui.toml");
    let endpoints = Endpoints {
        ctrl: format!("tcp://{ELSEWHERE}:47820"),
        data: format!("tcp://{ELSEWHERE}:47821"),
    };
    let opts = AppOptions {
        target: Some(Target {
            config: ClientConfig::new(endpoints.clone(), "ac2-ui test"),
            describe: format!("daemon at {ELSEWHERE}:47820"),
        }),
        target_addr: None,
        start: None,
        local_at_start: true,
        named_ctrl: Some(endpoints.ctrl),
        ac2d: Some(stub),
        at_exit: None,
        theme: ThemeName::Dark,
        keymap: Keymap::default(),
        keymap_path: None,
        prefs: ac2_ui::prefs::UiPrefs::default(),
        prefs_path: Some(prefs_path.clone()),
        notices: vec![],
        started: Instant::now(),
        bench_startup: false,
        smoke: false,
        open_session_dialog: false,
        client_key: None,
        connect: None,
        rasterizer: Some(ac2_plot::Rasterizer::Software),
    };
    let mut h = Harness::builder()
        .with_size(egui::vec2(1280.0, 800.0))
        .build_eframe(move |cc| App::new(cc, opts));
    h.state_mut().health_measured = false;
    wait_for("the stub never ran", || read(&calls).contains("started"));
    // A preference changed and not yet written: the quit writes it.
    h.state_mut().state.prefs_dirty = true;
    h.step();
    assert!(!commands(&h).contains(&egui::ViewportCommand::Close));

    // Deadlines past the test's end: the quit here is the orderly one.
    let never = Deadlines {
        answer: NEVER,
        quit: NEVER,
    };
    ac2_ui::quit_signal::install(&h.ctx, never).unwrap_or_else(|e| panic!("{e}"));
    sigterm_self();
    wait_for(
        "the signal never set the flag",
        ac2_ui::quit_signal::requested,
    );

    // The pass after the signal asks to close, and nothing was built: no widget, so the
    // pass's shapes are empty.
    h.step();
    assert!(commands(&h).contains(&egui::ViewportCommand::Close));
    assert!(h.output().shapes.is_empty(), "a frame was built");
    // eframe hands the close back as the next pass's input; nothing cancels it (no
    // unsaved-changes question).
    h.input_mut()
        .viewports
        .entry(egui::ViewportId::ROOT)
        .or_default()
        .events
        .push(egui::ViewportEvent::Close);
    h.step();
    assert!(!commands(&h).contains(&egui::ViewportCommand::CancelClose));

    eframe::App::on_exit(h.state_mut());
    assert!(read(&calls).contains("stopped"), "{}", read(&calls));
    assert!(prefs_path.exists(), "the preferences were not written");
    assert!(!h.state().state.prefs_dirty);
}
