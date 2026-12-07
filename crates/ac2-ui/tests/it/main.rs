//! The crate's integration tests, one binary with a module per area: every test binary
//! links the whole dependency graph, so one link replaces one per file. A single area:
//! `cargo nextest run -p ac2-ui -E 'test(/^conn::/)'` or `cargo test -p ac2-ui --test it conn::`.

mod common;
mod connect;
mod gonio_parity;
mod keymap_doc;
mod no_dsp;
mod pane_title;
mod recorded;
mod rig;
mod start_local;
mod ui;
