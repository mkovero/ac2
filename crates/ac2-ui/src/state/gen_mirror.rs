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
