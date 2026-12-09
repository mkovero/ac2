//! `ac2-ui`: the desktop app.
#![deny(unsafe_code)]

use std::process::ExitCode;
use std::time::Instant;

use ac2_client::{ClientConfig, Endpoints, KeyDir, RemoteAddr};
use ac2_proto::model::BackendKind;
use ac2_scene::theme::ThemeName;
use ac2_ui::conn::Target;
use ac2_ui::connect::{Choice, ConnectDialog};
use ac2_ui::keys::{Keymap, config_path};
use ac2_ui::prefs::RigAddr;
use ac2_ui::prefs::UiPrefs;
use ac2_ui::{App, AppOptions};
use clap::{Parser, ValueEnum};
use eframe::egui;

#[derive(Clone, Copy, Debug, ValueEnum)]
enum BackendArg {
    /// The Core Audio HAL directly; macOS.
    #[value(name = "coreaudio")]
    CoreAudio,
    /// JACK (JACK2, or PipeWire through pipewire-jack); Linux.
    Jack,
    /// ASIO drivers; Windows.
    Asio,
    /// Simulated rig: out 1 → in 1 loopback, out 1 → in 2 acoustic path. No real audio.
    Fake,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum ThemeArg {
    Dark,
    Light,
    HighContrast,
}

/// ac2 desktop analyzer UI.
#[derive(Debug, Parser)]
#[command(name = "ac2-ui", version)]
struct Args {
    /// Connect to a remote daemon over CURVE: `host` or `host:port`. This computer's ac2d is
    /// still started (Settings › Connection), unless HOST is this computer (a loopback
    /// address): that daemon is its own service's to start.
    #[arg(long, value_name = "HOST[:PORT]", conflicts_with_all = ["ctrl", "backend"])]
    remote: Option<RemoteAddr>,
    /// Explicit ctrl endpoint (with --data), e.g. `ipc:///run/user/1000/ac2/ctrl.sock`. As
    /// `--remote`: this computer's ac2d is started unless the endpoint is on this computer.
    #[arg(
        long,
        requires = "data",
        value_name = "ENDPOINT",
        conflicts_with = "backend"
    )]
    ctrl: Option<String>,
    /// Explicit data endpoint (with --ctrl).
    #[arg(long, requires = "ctrl", value_name = "ENDPOINT")]
    data: Option<String>,
    /// This computer's ac2d on this backend: started as `ac2d --backend NAME` unless one
    /// runs, and one running on another backend refused. `fake`: the simulated rig.
    #[arg(long, value_enum)]
    backend: Option<BackendArg>,
    /// Key directory for CURVE (default: the per-user ac2 config dir).
    #[arg(long, value_name = "DIR")]
    key_dir: Option<std::path::PathBuf>,
    /// Key bindings file (default: `keys.toml` in the ac2 config directory, `~/.config/ac2` on
    /// Linux).
    #[arg(long, value_name = "FILE")]
    keys: Option<std::path::PathBuf>,
    /// Theme for this run (default: the one last chosen in Settings › Display, else dark).
    #[arg(long, value_enum)]
    theme: Option<ThemeArg>,
    /// Open the connect dialog (this computer, the simulated rig, or a rig found on the
    /// network) instead of connecting at start. This computer's ac2d is still started
    /// (Settings › Connection), as at every start of the app.
    #[arg(long, conflicts_with_all = ["remote", "ctrl", "backend"])]
    connect: bool,
    /// Do not browse the network for rigs in the connect dialog.
    #[arg(long)]
    no_discovery: bool,
    /// Print the time to the first presented frame and exit.
    #[arg(long)]
    bench_startup: bool,
    /// Wait for the daemon's device list, print it ("smoke: ok" last) and exit; a link
    /// that brings none within a minute, or a daemon that did not start, prints "smoke:
    /// failed". For scripted checks.
    #[arg(long)]
    smoke: bool,
    /// Write a CSV row per pane per presented frame to FILE: when the newest data frame it
    /// shows was captured, read, applied, drawn and submitted, and how far the drawn curve
    /// trails it (`tools/latency/summarize.py` reads it). Off by default.
    #[arg(long, value_name = "FILE")]
    latency_log: Option<std::path::PathBuf>,
}

const NAME: &str = concat!("ac2-ui ", env!("CARGO_PKG_VERSION"));

/// The daemon named by `--remote` or `--ctrl/--data`, if any.
fn target(a: &Args) -> Option<Result<(Target, RigAddr), String>> {
    if let Some(r) = &a.remote {
        let kd = KeyDir::new(
            a.key_dir
                .clone()
                .unwrap_or_else(ac2_client::keys::default_key_dir),
        );
        return Some(
            kd.curve_client(&r.host)
                .map_err(|e| e.to_string())
                .map(|curve| {
                    let mut config = ClientConfig::new(Endpoints::remote(r), NAME);
                    let addr = RigAddr::Network {
                        host: r.host.clone(),
                        port: r.port,
                        fingerprint: Some(curve.server_key.fingerprint()),
                        mdns_host: None,
                    };
                    config.curve = Some(curve);
                    let t = Target {
                        config,
                        describe: format!("daemon at {r}"),
                    };
                    (t, addr)
                }),
        );
    }
    let (c, d) = (a.ctrl.as_ref()?, a.data.as_ref()?);
    Some(Ok((
        Target {
            config: ClientConfig::new(
                Endpoints {
                    ctrl: c.clone(),
                    data: d.clone(),
                },
                NAME,
            ),
            describe: format!("daemon at {c}"),
        },
        RigAddr::Endpoints {
            ctrl: c.clone(),
            data: d.clone(),
        },
    )))
}

/// `--backend`: this computer's ac2d on it, or the simulated rig.
fn backend_choice(b: BackendArg) -> Choice {
    let kind = match b {
        BackendArg::CoreAudio => BackendKind::CoreAudio,
        BackendArg::Jack => BackendKind::Jack,
        BackendArg::Asio => BackendKind::Asio,
        BackendArg::Fake => return Choice::Simulated,
    };
    Choice::Local {
        backend: Some(kind),
    }
}

fn main() -> ExitCode {
    let started = Instant::now();
    let args = Args::parse();
    let _timer = fine_timer::begin();
    // A GUI launch has no terminal, so the file is what a tester can send back; the daemon
    // logs to its own file (`ac2d.log`).
    if let Some(path) = ac2_paths::log::init("ac2-ui") {
        tracing::info!("{NAME}: logging to {}", path.display());
    }
    ac2_paths::log::install_panic_hook("ac2-ui");
    // A simulated rig killed with its app left its socket files; no later one takes them.
    ac2_ui::spawn::sweep_gone_sims(&ac2_client::endpoint::runtime_dir());
    let mut notices = Vec::new();
    let prefs_path = ac2_paths::ui_prefs();
    let (prefs, err) = UiPrefs::load(Some(&prefs_path));
    notices.extend(err);
    if prefs.app_daemon_dropped {
        notices
            .push("the app's own daemon is gone; this computer's ac2d is connected instead".into());
    }
    let named = target(&args);
    // The rigs held last time are connected again (by the app); this computer's ac2d among
    // them when it was.
    let remembered =
        named.is_none() && args.backend.is_none() && !args.connect && !prefs.rigs.is_empty();
    let local_remembered = prefs.rigs.iter().any(|r| r.addr == RigAddr::Local);
    let dialog = args.connect.then(|| {
        let kd = KeyDir::new(
            args.key_dir
                .clone()
                .unwrap_or_else(ac2_client::keys::default_key_dir),
        );
        let mdns = ac2_discovery::Options::default();
        ConnectDialog::new(
            kd,
            NAME,
            ac2_ui::connect::local_daemon_running(),
            (!args.no_discovery).then_some(&mdns),
        )
    });
    let mut start = None;
    let target = match named {
        Some(Ok(t)) => Some(t),
        // The window opens anyway, saying why it is not connected: a program that exits
        // here is restarted into the same error by its unit.
        Some(Err(e)) => {
            tracing::error!("ac2-ui: {e}");
            notices.push(e);
            None
        }
        None => {
            if let Some(b) = args.backend {
                start = Some(backend_choice(b));
            } else if !args.connect
                && (!remembered || (prefs.app_daemon_dropped && !local_remembered))
            {
                start = Some(Choice::Local { backend: None });
            }
            None
        }
    };
    let keymap_path = Some(args.keys.clone().unwrap_or_else(config_path));
    let (keymap, err) = Keymap::load(keymap_path.as_deref());
    notices.extend(err);
    let theme = match args.theme {
        Some(ThemeArg::Dark) => ThemeName::Dark,
        Some(ThemeArg::Light) => ThemeName::Light,
        Some(ThemeArg::HighContrast) => ThemeName::HighContrast,
        None => prefs.theme.unwrap_or(ThemeName::Dark),
    };
    let key_dir = args
        .key_dir
        .clone()
        .unwrap_or_else(ac2_client::keys::default_key_dir);
    // Shown, never made here: a key is made when the operator pairs with a rig.
    let client_key = KeyDir::new(key_dir.clone())
        .client_keypair()
        .ok()
        .map(|kp| ac2_ui::settings::ClientKey {
            fingerprint: kp.public.fingerprint(),
            key: kp.public.to_z85(),
        });
    let (target, target_addr) = target.unzip();
    let at_exit = ac2_ui::spawn::AtExit::default();
    let opts = AppOptions {
        target,
        target_addr,
        start,
        // The app provokes this computer's ac2d whatever it shows first; the daemon's own
        // setting says whether it listens beyond this computer.
        local_at_start: true,
        named_ctrl: args
            .remote
            .as_ref()
            .map(|r| Endpoints::remote(r).ctrl)
            .or_else(|| args.ctrl.clone()),
        ac2d: None,
        at_exit: Some(at_exit.clone()),
        theme,
        keymap,
        keymap_path,
        prefs,
        prefs_path: Some(prefs_path),
        notices,
        started,
        bench_startup: args.bench_startup,
        smoke: args.smoke,
        // A daemon without an audio I/O (one just started has none) lands on the Sessions
        // dialog once; one with audio open (a rig, a kiosk) does not. The simulated rig
        // starts measuring.
        open_session_dialog: true,
        client_key,
        connect: Some(ac2_ui::app::ConnectSetup {
            key_dir,
            client_name: NAME.into(),
            discovery: !args.no_discovery,
        }),
        rasterizer: None,
    };
    // The window as last left; the app makes it fit the screen if that changed.
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("ac2")
        .with_app_id("ac2")
        .with_inner_size(
            opts.prefs
                .window
                .map_or([1280.0, 800.0], |w| [w.width as f32, w.height as f32]),
        )
        .with_min_inner_size([
            ac2_ui::prefs::WindowPrefs::MIN.0 as f32,
            ac2_ui::prefs::WindowPrefs::MIN.1 as f32,
        ]);
    if let Some((x, y)) = opts.prefs.window.and_then(|w| w.pos) {
        viewport = viewport.with_position([x as f32, y as f32]);
    }
    let native = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Wgpu,
        wgpu_options: ac2_ui::gpu::wgpu_options(),
        ..Default::default()
    };
    let latency_log = args.latency_log.clone();
    let r = eframe::run_native(
        "ac2",
        native,
        Box::new(move |cc| {
            if let Err(e) =
                ac2_ui::quit_signal::install(&cc.egui_ctx, ac2_ui::quit_signal::Deadlines::APP)
            {
                tracing::warn!("ac2-ui: {e}");
            }
            let mut app = App::new(cc, opts);
            if let Some(d) = dialog {
                app.open_connect(d);
            }
            if let Some(path) = latency_log {
                match ac2_ui::latency::Latency::create(&path, &render_notes(cc)) {
                    Ok(l) => app.set_latency_log(l),
                    Err(e) => tracing::error!("ac2-ui: latency log {}: {e}", path.display()),
                }
            }
            Ok(Box::new(app))
        }),
    );
    // The window and the links (which stop our stimulus) are gone; now the ac2d children
    // this app owns.
    at_exit.stop();
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!("ac2-ui: {e}");
            ExitCode::FAILURE
        }
    }
}

/// The latency log's notes on what draws the window: adapter, backend and present mode.
fn render_notes(cc: &eframe::CreationContext<'_>) -> Vec<String> {
    use ac2_plot::wgpu::PresentMode;
    let Some(rs) = &cc.wgpu_render_state else {
        return vec!["renderer: not wgpu".into()];
    };
    let info = rs.adapter.get_info();
    let requested = ac2_ui::gpu::PRESENT_MODE;
    let (resolved, how) = match surface_present_modes(cc, rs) {
        // wgpu's rule for AutoNoVsync, against what the surface offers.
        Some(modes) => (
            [
                PresentMode::Immediate,
                PresentMode::Mailbox,
                PresentMode::Fifo,
            ]
            .into_iter()
            .find(|m| modes.contains(m))
            .map_or_else(|| "unknown".into(), |m| format!("{m:?}")),
            format!("surface offers {modes:?}"),
        ),
        None if info.backend == ac2_plot::wgpu::Backend::Gl => {
            ("Fifo".into(), "GL surfaces offer FIFO only".into())
        }
        None => (
            "unknown".into(),
            "surface not probed on this backend".into(),
        ),
    };
    vec![
        format!(
            "adapter: {} ({:?}, {}, {})",
            info.name, info.backend, info.driver, info.driver_info
        ),
        format!(
            "present_mode: requested {requested:?}, resolved {resolved} ({how}); \
             frame latency {:?}",
            ac2_ui::gpu::wgpu_options()
                .surface
                .desired_maximum_frame_latency
        ),
        "present timing: submit_ns is stamped as egui-wgpu paints the frame's last \
         callback, after the surface acquire and just before queue.submit and present; \
         wgpu reports nothing after present"
            .into(),
    ]
}

/// What the window's surface offers, read through a second surface on the same window,
/// dropped at once. Vulkan only: a second surface is an ordinary object there, while a
/// GL or Metal one would take over the window's own.
#[allow(unsafe_code)]
fn surface_present_modes(
    cc: &eframe::CreationContext<'_>,
    rs: &egui_wgpu::RenderState,
) -> Option<Vec<ac2_plot::wgpu::PresentMode>> {
    use ac2_plot::wgpu;
    if rs.adapter.get_info().backend != wgpu::Backend::Vulkan {
        return None;
    }
    // SAFETY: the display and window are the live window's, which outlives this function;
    // the surface made from them is dropped before it returns.
    let target = unsafe { wgpu::SurfaceTargetUnsafe::from_display_and_window(cc, cc) }.ok()?;
    // SAFETY: as above.
    let surface = unsafe { rs.instance.create_surface_unsafe(target) }.ok()?;
    Some(surface.get_capabilities(&rs.adapter).present_modes)
}

/// Millisecond timer resolution for the app's lifetime (Windows; elsewhere nothing).
///
/// Windows ends a timed wait that is not a high-resolution waitable timer on its 15.6 ms
/// tick. The link's display clock (33 ms) and the client's data poll (8 ms) are tokio
/// timers, which wait in the I/O completion port with a millisecond timeout and so on that
/// tick: frames would be fetched 33 to 47 ms apart, unevenly, and each up to 16 ms late.
/// A daemon asks the same for its own process, which does not cover this one.
mod fine_timer {
    #[cfg(windows)]
    pub(crate) struct Guard(bool);

    #[cfg(windows)]
    #[allow(unsafe_code)]
    pub(crate) fn begin() -> Guard {
        // SAFETY: no pointers; ended in `Drop` only when it succeeded.
        Guard(unsafe { windows_sys::Win32::Media::timeBeginPeriod(1) } == 0)
    }

    #[cfg(windows)]
    #[allow(unsafe_code)]
    impl Drop for Guard {
        fn drop(&mut self) {
            if self.0 {
                // SAFETY: pairs with the successful `timeBeginPeriod(1)` above.
                unsafe {
                    windows_sys::Win32::Media::timeEndPeriod(1);
                }
            }
        }
    }

    #[cfg(not(windows))]
    pub(crate) struct Guard;

    #[cfg(not(windows))]
    pub(crate) fn begin() -> Guard {
        Guard
    }
}
