//! A real SIGTERM to the app's process, as `systemctl stop` sends it: the watcher sets the
//! flag, the next pass asks the window to close without building a frame, and the close
//! runs the quit as the close button does (preferences written, the owned `ac2d` stopped).
//! The window here is egui_kittest's, so eframe's own loop is played by hand: the close
//! request comes back as the next pass's input, and `on_exit` is called as eframe calls it.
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

    ac2_ui::quit_signal::install(&h.ctx).unwrap_or_else(|e| panic!("{e}"));
    let kill = std::process::Command::new("kill")
        .args(["-TERM", &std::process::id().to_string()])
        .status()
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(kill.success());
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
