//! The daemon's generator state as this app reads it. The daemon holds one lease and
//! plays one generator under it, so the first of each list is the one.

use ac2_proto::model::{BandLimit, GenKind, GenState, Generator, LeaseInfo, Signal, StimSpec};
use ac2_proto::units::Dbfs;

/// The lease the generator is held under.
pub(crate) fn holder(g: &Generator) -> Option<&LeaseInfo> {
    g.leases.first()
}

/// The generator armed or firing.
pub(crate) fn live(g: &Generator) -> Option<&GenState> {
    g.generators.first()
}

/// The rig sounds: a generator firing, or a loopback detection's burst, which the bar shows
/// as firing like any other sound the rig makes for a client.
pub(crate) fn sounding(g: &Generator) -> bool {
    g.firing() || g.detecting
}

/// Only a loopback detection's burst sounds: no generator is armed or firing.
pub(crate) fn detection_only(g: &Generator) -> bool {
    g.detecting && !g.armed_or_firing()
}

/// The rig's stimulus is armed or sounding.
pub(crate) fn active(g: &Generator) -> bool {
    g.armed_or_firing() || g.detecting
}

/// What a generator plays as the bar shows it: its signal and band (none for a run's
/// sweep, which only its run knows), its level and its outputs.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Mirrored {
    pub(crate) signal: Option<(Signal, Option<BandLimit>)>,
    pub(crate) level: Dbfs,
    pub(crate) outputs: Vec<u16>,
}

impl Mirrored {
    /// `s` as it plays; `None` for a live generator without a stimulus.
    pub(crate) fn of(s: &GenState) -> Option<Self> {
        let outputs = s.outputs.iter().map(|r| r.output).collect();
        match &s.kind {
            GenKind::Live { spec } => spec.as_ref().map(StimSpec::settings).map(|m| Self {
                signal: Some((m.signal, m.band)),
                level: m.level,
                outputs,
            }),
            GenKind::Run { level } => Some(Self {
                signal: None,
                level: *level,
                outputs,
            }),
        }
    }
}
