//! A termination signal (SIGTERM, SIGINT, SIGHUP) closes the window as its close button
//! does: preferences written, links closed, the owned `ac2d` stopped. A kiosk's stop sends
//! SIGTERM to the app and its compositor at once; once the compositor is gone the window's
//! surface is too, and the renderer panics on the next frame it paints. So the app leaves
//! before building another frame ([`requested`], read first in each pass), and a panic
//! that still comes from that race ends the process without a core
//! ([`ac2_paths::log::install_panic_hook`]).
//!
//! The flag is [`ac2_paths::log::exiting`], which the panic hook reads too.

use eframe::egui;

/// Watches for the termination signals: each sets the flag and wakes the window, whose next
/// pass asks it to close. The handler runs on a thread of its own, not inside the signal,
/// so it may wake the UI. One per process; a second call fails.
#[cfg(unix)]
pub fn install(ctx: &egui::Context) -> Result<(), String> {
    let ctx = ctx.clone();
    ctrlc::set_handler(move || {
        ac2_paths::log::set_exiting();
        ctx.request_repaint();
    })
    .map_err(|e| format!("no termination signal handler: {e}"))
}

/// A Windows window program gets no console signals: its window's close is the way out.
#[cfg(not(unix))]
pub fn install(_ctx: &egui::Context) -> Result<(), String> {
    Ok(())
}

/// A termination signal arrived: the window closes and no frame is built.
pub fn requested() -> bool {
    ac2_paths::log::exiting()
}
