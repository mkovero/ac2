//! ac2 desktop UI: egui chrome, `ac2-plot` plots in egui-wgpu paint callbacks, every scene
//! from `ac2-scene`, the daemon through `ac2-client`.
//!
//! - [`state`]: the pure reducer (keys, commands, link events → state + requests).
//! - [`keys`]: the one scoped binding table, `keys.toml` overrides; [`hints`]: the panes'
//!   key-hint lines; [`palette`]: fuzzy command search.
//! - [`conn`]: the link thread (client, data drain, stimulus lease); [`link_wants`]: which
//!   streams it receives and how often.
//! - [`scenes`]: frames + state → `ac2-scene` builders; [`plot`]: scene → pixels inside
//!   egui's pass.
//! - [`app`] / `view`: the eframe app and its drawing.
//!
//! This crate has no DSP and computes no displayed value; `ac2-scene` does display math.
#![forbid(unsafe_code)]

/// This build's id: `<version>+<git commit>`, the same as `ac2 --version` prints for the
/// same checkout.
pub const BUILD_ID: &str = env!("AC2_BUILD_ID");

pub mod acoustic_dialog;
pub mod anim;
pub mod app;
pub mod cal_view;
pub mod caret;
pub mod conn;
pub mod connect;
pub mod electrical_dialog;
pub mod focus_line;

pub mod eq_editor;
pub mod forms;
pub mod gpu;
pub mod health;
pub mod hints;
pub mod ir_import_dialog;
pub mod keys;
pub mod latency;
pub mod leq_dialog;
pub mod line_dialog;
pub mod link_wants;
pub mod marquee;
pub mod math_dialog;
pub mod meter_dialog;
pub mod pace;
pub mod palette;
pub mod pane_export;
pub mod pane_menu;
pub mod plot;
pub mod prefs;
pub mod quit_signal;
pub mod remote_inputs;
pub mod scenes;
pub mod sessions;
pub mod settings;
pub mod sim;
pub mod spawn;
pub mod state;
pub mod stream_dialog;
pub mod target_dialog;
pub mod theme;
mod view;
pub mod walk_setup;

pub use app::{App, AppOptions};
