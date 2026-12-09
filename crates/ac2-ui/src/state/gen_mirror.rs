//! The daemon's generator state as this app reads it. The daemon holds one lease and
//! plays one generator under it, so the first of each list is the one.

use ac2_proto::model::{
    BandLimit, GenKey, GenKind, GenState, Generator, LeaseInfo, MeasKind, Signal, State,
};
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

/// What a generator plays as the bar shows it: its signal and band (none for a sweep,
/// which only its run knows), its level and its outputs; `run`: a measurement's run plays
/// it, never the generator's own settings.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Mirrored {
    pub(crate) signal: Option<(Signal, Option<BandLimit>)>,
    pub(crate) level: Dbfs,
    pub(crate) outputs: Vec<u16>,
    pub(crate) run: bool,
}

impl Mirrored {
    /// `s` as it plays, a measurement's generator read with its measurement in `d`;
    /// `None` for a live generator without a stimulus.
    pub(crate) fn of(s: &GenState, d: Option<&State>) -> Option<Self> {
        let outputs = s.outputs.iter().map(|r| r.output).collect();
        let meas = match s.key {
            GenKey::Meas { meas } => d.and_then(|d| d.measurements.iter().find(|m| m.id == meas)),
            GenKey::Adhoc { .. } => None,
        };
        match &s.kind {
            GenKind::Live { spec } => {
                // A measurement's live generator plays its stored stimulus, which only the
                // measurement states.
                let m = match spec {
                    Some(spec) => spec.settings(),
                    None => meas?.config.stimulus.as_ref()?.settings(),
                };
                Some(Self {
                    signal: Some((m.signal, m.band)),
                    level: m.level,
                    outputs,
                    run: false,
                })
            }
            // A dynamics run plays its carrier, at its loudest burst the generator's level.
            GenKind::Run { level } => Some(Self {
                signal: meas.and_then(|m| match &m.config.kind {
                    MeasKind::Dynamics { config } => Some((
                        Signal::Sine {
                            freq: config.carrier,
                            on_bin: false,
                        },
                        None,
                    )),
                    _ => None,
                }),
                level: *level,
                outputs,
                run: true,
            }),
        }
    }
}
