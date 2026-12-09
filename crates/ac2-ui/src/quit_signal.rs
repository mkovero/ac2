//! A termination signal (SIGTERM, SIGINT, SIGHUP) closes the window as its close button
//! does: preferences written, links closed, the owned `ac2d` stopped. A kiosk's stop sends
//! SIGTERM to the app and its compositor at once; once the compositor is gone the window's
//! surface is too, and the renderer panics on the next frame it paints. So the app leaves
//! before building another frame ([`requested`], read first in each pass), and a panic
//! that still comes from that race ends the process without a core
//! ([`ac2_paths::log::install_panic_hook`]).
//!
//! Ctrl-C in a terminal is the same orderly quit; a second Ctrl-C (any second termination
//! signal) ends the process at once.
//!
//! The orderly quit needs another pass of the window, and a pass is not certain: on Wayland
//! a repaint is asked of the compositor, which answers only for a surface it shows (none
//! for a hidden one, none once it is gone itself), and a pass stuck in a native dialog or a
//! hung exit never ends. So the first signal also starts a deadline ([`QUIT_DEADLINE`]);
//! still running then, the process ends itself with [`FORCED_QUIT`], as it does on a second
//! signal. Either way the owned `ac2d` sees its pipe close and stops on its own.
//!
//! The flag is [`ac2_paths::log::exiting`], which the panic hook reads too.

use std::time::Duration;

use eframe::egui;

/// How long the orderly quit may take before the process ends itself: the owned `ac2d`
/// children are given [`crate::spawn::STOP_WAIT`] to stop, and closing the links and writing
/// the preferences take moments beside that.
pub const QUIT_DEADLINE: Duration = crate::spawn::STOP_WAIT.saturating_add(Duration::from_secs(5));

/// The exit status when the process ends itself after a termination signal (the deadline
/// passed, or a second signal came): what a shell reports for a process SIGTERM ended,
/// which is what the stop asked for.
pub const FORCED_QUIT: i32 = 128 + 15;

/// Watches for the termination signals. The first sets the flag, starts the `deadline`
/// ([`QUIT_DEADLINE`] in the app) and wakes the window, whose next pass asks it to close; a
/// second ends the process at once. The handler runs on a thread of its own, not inside the
/// signal, so it may wake the UI; it takes the signals one after another, so it never
/// waits itself: the deadline runs on another thread. One per process; a second call fails.
#[cfg(unix)]
pub fn install(ctx: &egui::Context, deadline: Duration) -> Result<(), String> {
    let ctx = ctx.clone();
    let mut seen = false;
    ctrlc::set_handler(move || {
        if seen {
            ac2_paths::log::end_process("ac2-ui: a second termination signal", FORCED_QUIT);
        }
        seen = true;
        ac2_paths::log::set_exiting();
        let watchdog = std::thread::Builder::new()
            .name("quit-deadline".into())
            .spawn(move || {
                std::thread::sleep(deadline);
                ac2_paths::log::end_process(
                    &format!(
                        "ac2-ui: still running {:.0} s after a termination signal",
                        deadline.as_secs_f64()
                    ),
                    FORCED_QUIT,
                );
            });
        if let Err(e) = watchdog {
            tracing::warn!("ac2-ui: no quit deadline: {e}");
        }
        // Harmless once eframe's loop is gone: the wake-up's send fails and is ignored.
        ctx.request_repaint();
    })
    .map_err(|e| format!("no termination signal handler: {e}"))
}

/// A Windows window program gets no console signals: its window's close is the way out.
#[cfg(not(unix))]
pub fn install(_ctx: &egui::Context, _deadline: Duration) -> Result<(), String> {
    Ok(())
}

/// A termination signal arrived: the window closes and no frame is built.
pub fn requested() -> bool {
    ac2_paths::log::exiting()
}
