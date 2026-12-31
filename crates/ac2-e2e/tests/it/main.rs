//! The app's end-to-end tests, one binary with a module per area. Without a window or GPU
//! (but `connect`): the reducer and the link thread driven exactly as the app drives them,
//! against real daemons on the simulated rig (never real audio).
//!
//! - The simulated rig starts measuring: stream open, "demo" running, frames that show the
//!   rig's acoustic path once the stimulus plays.
//! - An empty daemon (the simulated rig with no setup, as a daemon on real audio starts; or
//!   a stand-alone local daemon) is made to measure from the app alone: the stream dialog
//!   opens a stream, the new-measurement dialog creates and starts a measurement, frames
//!   arrive.

// The fake rig and pane helpers of ac2-ui's own tests, shared rather than copied.
mod colours_kept;
#[path = "../../../ac2-ui/tests/it/common/mod.rs"]
mod common;
mod connect;
mod cross_rig;
mod cross_rig_layout;
mod curve_settings;

mod advice;
mod align;
mod bins;
mod calibration;
mod cursor;
mod drop_math;
mod duplicate;
mod dynamics;
mod edit_chain;
mod eq;
mod gen_voices;
mod harness;
mod hidden_curves;
mod holds;
mod ir_overlay;
mod keep;
mod level_steps;
mod link;
mod lost_answers;
mod math;
mod network;
mod panes;
mod paused;
mod recorded;
mod reference_output;
mod refused_dialogs;
mod run_stopped;
mod session;
mod spatial;
mod spl;
mod standing;
mod stim_meas;
mod stim_truth;
mod stimulus;
mod stream_dialog;
mod sweep;
mod traces;
mod transfer;
mod truth_align;
mod truth_cal_change;
mod truth_cursor;
mod truth_curves;
mod truth_dynamics;
mod truth_holds;
mod truth_ir;
mod truth_leq;
mod truth_level_steps;
mod truth_louder;
mod truth_math;
mod truth_mic_curve;
mod truth_programme;
mod truth_remote;
mod truth_rig;
mod truth_room;
mod truth_rta;
mod truth_rta_live;
mod truth_sim;
mod truth_spectrograph;
mod truth_spectrograph_3d;
mod truth_spectrum;
mod truth_spl;
mod truth_sweep;
mod truth_sweep_floor;
mod truth_transfer;
mod truth_walk;
mod walk;
mod window;
