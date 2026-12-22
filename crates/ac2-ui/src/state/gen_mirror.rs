//! The daemon's generator state as this app reads it: every generator of the rig, each by
//! its key; the bar shows the one of the measurement in focus.

use ac2_proto::model::{
    BandLimit, GenKey, GenKind, GenState, Generator, LeaseInfo, MeasKind, Signal, State,
};
use ac2_proto::units::{ClientId, Dbfs};

/// This client's lease: the newest under its name, since a reconnect's acquire ends the
/// one before.
pub(crate) fn own_lease<'a>(g: &'a Generator, me: Option<&ClientId>) -> Option<&'a LeaseInfo> {
    g.leases
        .iter()
        .filter(|l| Some(&l.client) == me)
        .max_by_key(|l| l.lease)
}

/// Lease `lease` is among the generator's.
pub(crate) fn has_lease(g: &Generator, lease: Option<ac2_proto::units::Rev>) -> bool {
    lease.is_some_and(|id| g.leases.iter().any(|l| l.lease == id))
}

/// The rig's first generator armed or firing: a background rig's chip states one level.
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
            // A dynamics or level-steps run plays a sine, its loudest the generator's level.
            GenKind::Run { level } => Some(Self {
                signal: meas.and_then(|m| match &m.config.kind {
                    MeasKind::Dynamics { config } => Some((
                        Signal::Sine {
                            freq: config.carrier,
                            on_bin: false,
                        },
                        None,
                    )),
                    MeasKind::LevelSteps { config } => {
                        let freq = *config.frequencies.first()?;
                        let on_bin = false;
                        Some((Signal::Sine { freq, on_bin }, None))
                    }
                    _ => None,
                }),
                level: *level,
                outputs,
                run: true,
            }),
        }
    }
}
