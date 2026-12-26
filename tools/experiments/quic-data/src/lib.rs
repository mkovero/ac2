//! Experiment: see README.md.
#![allow(clippy::missing_errors_doc)]

pub mod flat;
/// ac2-proto's own payload coding, compiled from its source: the module is private there, and
/// the experiment must use the same coder, not a copy that could drift.
#[path = "../../../../crates/ac2-proto/src/packing.rs"]
#[allow(dead_code)]
mod packing;
/// What `packing` names as `crate::frame`.
mod frame {
    pub(crate) use ac2_proto::frame::Elem;
}
pub mod content;
pub mod keys;
pub mod quic_side;
pub mod recording;
pub mod rx;
pub mod tx;
pub mod zmq_side;
