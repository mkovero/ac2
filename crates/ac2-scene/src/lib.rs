//! Pure display layer: turns frames and view state into plain-data scenes (geometry, axes,
//! readouts, banners).
//!
//! If a displayed value can be wrong, it is computed here, where a test can assert it
//! without a window: tick values and labels, readout strings, banner choice and order,
//! frame age, the phase-comparison rotation, coherence alpha, gaps for invalid columns.
//! `ac2-plot` only places pixels for the [`primitives`] produced here.
//!
//! Every builder is a pure function of its inputs (data, [`ViewState`], [`Theme`], size).
//! Nothing here reads a clock, opens a socket or touches the GPU; the caller passes "now"
//! and the clock offset ([`time`]).
//!
//! Builders: [`tf::transfer_scene`], [`spectrum::spectrum_scene`],
//! [`spectrograph::spectrograph_scene`], [`ir::ir_scene`],
//! [`spl::spl_scene`], [`leq::leq_scene`], [`meter_leq::meter_leq_scene`],
//! [`distortion::distortion_scene`]. Strings without geometry: [`readout`], [`banner::banners`],
//! [`spl::spl_readout`].
#![forbid(unsafe_code)]

pub mod across;
pub mod advice;
pub mod align;
pub mod artnet;
pub mod audio;
pub mod autosave;
pub mod axis;
pub mod band_leq;
pub mod band_transfer;
pub mod banner;
pub mod bar_ease;
pub mod between_rigs;
pub mod bin_lock;
pub mod cal;
pub mod cal_notice;
mod canvas;
pub mod caption;
pub mod capture;
pub mod chrome;
pub mod clock;
pub mod clock_domain;
pub mod colormap;
pub mod comb;
pub mod cross_rig;
pub mod cursor_jump;
pub mod curve_ease;
pub mod distortion;
pub mod dynamics;
pub mod eq;
pub mod families;
pub mod finding;
pub mod format;
pub mod freq_column;
pub mod gonio;
pub mod grid;
pub mod health;
pub mod ir;
pub mod legend;
pub mod leq;
pub mod leq_preset;
pub mod loopback;
pub mod math;
pub mod math_drop;
pub mod meas_list;
pub mod meter;
pub mod meter_leq;
pub mod min_max;
pub mod missing;
pub mod network;
pub mod new_meas;
pub mod not_measured;
pub mod osc;
pub mod pairing;
pub mod pane_edit;
mod peak_marks;
pub mod plate;
pub mod primitives;
pub mod programme;
pub mod progress;
pub mod range_band;
pub mod readout;
pub mod recording;
pub mod remote_inputs;
pub mod rig;
pub mod rig_tree;
pub mod room;
pub mod sacn;
pub mod scroll_clock;
pub mod sessions;
pub mod settle;
pub mod sim_rows;
pub mod spectrograph;
pub mod spectrograph_3d;
pub mod spectrum;
pub mod spl;
pub mod stale;
pub mod standing;
pub mod stim_bar;
pub mod stim_rows;
pub mod stimulus;
pub mod stitch;
pub mod system_time;
pub mod target_curve;
pub mod tf;
pub mod theme;
pub mod time;
pub mod toast;
pub mod top_bar;
pub mod trace;
pub mod trace_list;
pub mod unit_text;
pub mod unresolved;
pub mod view;
pub mod walk;

#[cfg(test)]
mod hover_tests;
#[cfg(test)]
pub(crate) mod naked_tests;
#[cfg(test)]
pub(crate) mod served_tests;

pub use primitives::*;
pub use theme::Theme;
pub use view::ViewState;
