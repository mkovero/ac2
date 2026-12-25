//! The crate's integration tests, one binary with a module per area: every test binary
//! links the whole dependency graph, so one link replaces one per file. A single area:
//! `cargo nextest run -p ac2-proto -E 'test(/^doc_parity::/)'` or `cargo test -p ac2-proto --test it doc_parity::`.

mod bins;
mod delta;
mod doc_parity;
mod fixtures;
mod fuzz;
mod gen_state;
mod holds;
mod leq_presets;
mod per_frame;
mod roles;
mod roundtrip;
mod spl_log_history_band_log_caps;
mod sweep_crosstalk;
mod sweep_levels;
mod transfer_resolution;
