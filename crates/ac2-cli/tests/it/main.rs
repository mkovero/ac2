//! The crate's integration tests, one binary with a module per area: every test binary
//! links the whole dependency graph, so one link replaces one per file. A single area:
//! `cargo nextest run -p ac2-cli -E 'test(/^band_rig::/)'` or `cargo test -p ac2-cli --test it band_rig::`.

mod align_rig;
mod artnet_rig;
mod band_rig;
mod capture_rig;
mod common;
#[cfg(unix)]
mod deploy_check;
mod discover;
mod drift_rig;
mod eq_rig;
mod export_rig;
mod frames_rig;
mod harmonics_rig;
mod json;
mod leq_rig;
mod loopback_rig;
mod math_rig;
mod meas_rig;
mod noise_rig;
mod osc_rig;
mod out_device_rig;
mod pairing;
mod parse;
mod process;
mod rec_rig;
mod recovery_rig;
mod remote_names_rig;
mod sacn_rig;
mod salvage_rig;
mod server_rig;
mod session_load_rig;
mod spl_rig;
mod tree_rig;
mod walk_rig;
