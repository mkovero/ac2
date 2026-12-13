//! What ac2 knows of each output device's links made or removed outside ac2, and the link
//! readings of a running stream that wait for audio after them before they count.
//!
//! A reopen's new ports start unlinked, so the record of the device says what they get: the
//! links someone else made, made again, and the outputs whose link of ac2's someone removed
//! (held), left unlinked. The record changes only by evidence (a reading the audio flowed
//! after) and by the operator's toggle, and the rig settings keep it, so a daemon restart
//! (every deploy, the host graph still up) does not link a held output again either.

use std::collections::{BTreeMap, BTreeSet};

use ac2_proto::model::{BackendKind, DeviceId, OutputLink, OutputLinks};
use serde::{Deserialize, Serialize};

/// The output device a record of links belongs to, as the stream opened it (the backend's
/// negotiated device, never the selector a client spelled): an output number means the
/// same port only on the same backend and device.
pub(crate) type LinkDevice = (BackendKind, DeviceId);

/// Output devices whose links are remembered: one rig switches between a handful.
pub(crate) const RECORDED_DEVICES: usize = 8;

/// Readings not yet confirmed by audio kept per stream: the graph changes only by hand, and
/// the keepalive confirms a reading within about one period of it while the audio flows.
const PENDING_READINGS: usize = 8;

/// Audio taken this long after a reading proves the host survived it: the newest block's
/// stamp is when the fan-out took it, up to a hand-off and a device period (93 ms at
/// 4096 / 44.1 kHz) after its last sample was captured, so a block taken sooner may have
/// been captured before the reading. Both stamps are on the monotonic clock: a step of the
/// wall clock (its reference coming and going) must not make a dying host's reading look
/// older than its last audio.
pub(super) const CONFIRMED_AFTER_NS: u64 = 200_000_000;

/// What ac2 knows of one output device's links made or removed outside ac2.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct LinkRecord {
    /// Enabled outputs whose link of ac2's was removed outside ac2: never linked again
    /// until the operator disables and enables the output.
    pub(crate) held: BTreeSet<u16>,
    /// Links made outside ac2, by output: made again on new ports.
    pub(crate) foreign: BTreeMap<u16, Vec<String>>,
}

/// One device's [`LinkRecord`] as the rig settings keep it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct StoredLinks {
    pub(crate) backend: BackendKind,
    pub(crate) device: DeviceId,
    /// Held outputs, zero-based, ascending.
    pub(crate) held: BTreeSet<u16>,
    /// Links made outside ac2, by zero-based output.
    pub(crate) foreign: BTreeMap<u16, Vec<String>>,
}

/// The stored records name each device once, and no more devices than are remembered.
pub(crate) fn check_stored(s: &[StoredLinks]) -> Result<(), String> {
    if s.len() > RECORDED_DEVICES {
        return Err(format!(
            "{} devices, at most {RECORDED_DEVICES} are remembered",
            s.len()
        ));
    }
    for (i, d) in s.iter().enumerate() {
        if s[..i]
            .iter()
            .any(|x| x.backend == d.backend && x.device == d.device)
        {
            return Err(format!("device {:?} is listed twice", d.device.0));
        }
    }
    Ok(())
}

/// The [`LinkRecord`] of each output device a stream with a graph ran on, most recently
/// used last.
#[derive(Debug, Default)]
pub(crate) struct LinkRecords {
    devices: Vec<(LinkDevice, LinkRecord)>,
    /// A record changed since the rig settings last held them.
    changed: bool,
    /// The last write of them failed (said once until one succeeds).
    unstored: bool,
}

impl LinkRecords {
    /// The records the rig settings held at start.
    pub(crate) fn from_stored(stored: &[StoredLinks]) -> Self {
        Self {
            devices: stored
                .iter()
                .map(|s| {
                    (
                        (s.backend, s.device.clone()),
                        LinkRecord {
                            held: s.held.clone(),
                            foreign: s.foreign.clone(),
                        },
                    )
                })
                .collect(),
            ..Self::default()
        }
    }

    /// The records as the rig settings keep them: a device with nothing recorded is left
    /// out.
    pub(crate) fn stored(&self) -> Vec<StoredLinks> {
        self.devices
            .iter()
            .filter(|(_, r)| *r != LinkRecord::default())
            .map(|((backend, device), r)| StoredLinks {
                backend: *backend,
                device: device.clone(),
                held: r.held.clone(),
                foreign: r.foreign.clone(),
            })
            .collect()
    }

    /// Whether a record changed since the last call: the rig settings are due a write.
    pub(crate) fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    /// The write after [`Self::take_changed`] failed: due again. Whether this is the first
    /// failure since the last write that succeeded.
    pub(crate) fn not_stored(&mut self) -> bool {
        self.changed = true;
        !std::mem::replace(&mut self.unstored, true)
    }

    /// The rig settings hold the records. Whether a failure was said before.
    pub(crate) fn stored_again(&mut self) -> bool {
        std::mem::take(&mut self.unstored)
    }

    /// The record of `device`, made empty if there is none; the oldest other is dropped
    /// past [`RECORDED_DEVICES`].
    pub(crate) fn entry(&mut self, device: &LinkDevice) -> &mut LinkRecord {
        let rec = match self.devices.iter().position(|(d, _)| d == device) {
            Some(i) => self.devices.remove(i).1,
            None => LinkRecord::default(),
        };
        if self.devices.len() >= RECORDED_DEVICES {
            let (_, dropped) = self.devices.remove(0);
            self.changed |= dropped != LinkRecord::default();
        }
        self.devices.push((device.clone(), rec));
        let last = self.devices.len() - 1;
        &mut self.devices[last].1
    }

    /// What a stream opening on `device` with `enabled` outputs of `outputs` applies: the
    /// held outputs it opens enabled (one it opens disabled is released: enabled later, it
    /// is linked) and the links made outside ac2 to its outputs.
    pub(crate) fn for_open(
        &mut self,
        device: &LinkDevice,
        enabled: &[u16],
        outputs: u16,
    ) -> (Vec<u16>, Vec<(u16, Vec<String>)>) {
        let rec = self.entry(device);
        let before = rec.held.len();
        rec.held.retain(|o| enabled.contains(o));
        let released = rec.held.len() != before;
        let held = rec.held.iter().copied().collect();
        let foreign = rec
            .foreign
            .iter()
            .filter(|(o, _)| **o < outputs)
            .map(|(o, p)| (*o, p.clone()))
            .collect();
        self.changed |= released;
        (held, foreign)
    }

    /// The operator disabled `output` on `device`: enabled again, it is linked.
    pub(crate) fn release(&mut self, device: &LinkDevice, output: u16) {
        if let Some((_, r)) = self.devices.iter_mut().find(|(d, _)| d == device)
            && r.held.remove(&output)
        {
            self.changed = true;
            tracing::info!(
                "output {} released: enabled again, it is linked",
                output + 1
            );
        }
    }

    /// Takes in a reading of `device`'s links that audio flowed after. The recorded links
    /// of an output `remake` still keeps stand whatever the reading shows.
    pub(super) fn confirm(&mut self, device: &LinkDevice, r: &Reading, remake: &mut Remake) {
        let rec = self.entry(device);
        let before = rec.clone();
        for &o in &r.removed {
            if rec.held.insert(o) {
                tracing::info!(
                    "output {} held: its link was removed outside ac2, not made again until \
                     it is disabled and enabled",
                    o + 1
                );
            }
        }
        for &o in &r.outputs {
            if !remake.keeps(o, r) {
                rec.foreign.remove(&o);
            }
        }
        for (o, ports) in &r.foreign {
            rec.foreign.insert(*o, ports.clone());
        }
        let changed = *rec != before;
        self.changed |= changed;
    }
}

/// One reading of a stream's output links, not yet confirmed by audio after it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Reading {
    /// Monotonic clock once the reading was in, ns ([`crate::util::mono_ns`]).
    pub(super) at: u64,
    /// Enabled outputs whose link of ac2's stood at the reading before and is gone now,
    /// their playback port still there.
    pub(super) removed: Vec<u16>,
    /// Links made outside ac2, by output.
    pub(super) foreign: Vec<(u16, Vec<String>)>,
    /// The outputs read.
    pub(super) outputs: Vec<u16>,
}

impl Reading {
    /// `now` read at `at`, the stream's previous reading `before`, `enabled` its enabled
    /// outputs.
    pub(super) fn new(
        at: u64,
        before: Option<&[OutputLinks]>,
        now: &[OutputLinks],
        enabled: &[u16],
    ) -> Self {
        let was_ours = |o: u16| {
            before.is_some_and(|b| {
                b.iter()
                    .any(|l| l.output == o && matches!(l.link, OutputLink::Ours { .. }))
            })
        };
        let mut r = Self {
            at,
            removed: Vec::new(),
            foreign: Vec::new(),
            outputs: now.iter().map(|l| l.output).collect(),
        };
        for l in now {
            match &l.link {
                OutputLink::Ours { others, .. } if !others.is_empty() => {
                    r.foreign.push((l.output, others.clone()));
                }
                OutputLink::Others { ports } => r.foreign.push((l.output, ports.clone())),
                _ => {}
            }
            let gone = matches!(l.link, OutputLink::NotLinked | OutputLink::Others { .. });
            if gone && enabled.contains(&l.output) && was_ours(l.output) {
                r.removed.push(l.output);
            }
        }
        r
    }
}

/// A stream's readings awaiting audio after them, oldest first.
#[derive(Debug, Default)]
pub(super) struct Pending(Vec<Reading>);

impl Pending {
    pub(super) fn push(&mut self, r: Reading) {
        let mut r = r;
        if self.0.len() >= PENDING_READINGS
            && let Some(last) = self.0.pop()
        {
            // The popped reading is the newest of the old ones: the new reading stands for
            // both, and what the popped one saw removed waits on it.
            for o in last.removed {
                if !r.removed.contains(&o) {
                    r.removed.push(o);
                }
            }
        }
        self.0.push(r);
    }

    /// The readings audio last taken at `audio` (monotonic ns) proves the host survived.
    pub(super) fn confirmed(&mut self, audio: u64) -> Vec<Reading> {
        let n = self
            .0
            .iter()
            .take_while(|r| r.at.saturating_add(CONFIRMED_AFTER_NS) <= audio)
            .count();
        self.0.drain(..n).collect()
    }

    /// When the newest reading was taken, if any waits.
    pub(super) fn newest(&self) -> Option<u64> {
        self.0.last().map(|r| r.at)
    }

    /// `output` was disabled: no reading taken before says its link was removed.
    pub(super) fn release(&mut self, output: u16) {
        for r in &mut self.0 {
            r.removed.retain(|&o| o != output);
        }
    }
}

/// The recorded links made outside ac2 that a stream's open could not make again (the
/// other client not back yet: its ports do not exist). Tried again at each keepalive, and
/// the record keeps them until a reading shows the output linked to something outside ac2
/// (the other client back, or its links made by hand), a reading taken after every one was
/// made shows the output as it is, or the operator disables the output; a reading without
/// them before that is no evidence they were removed.
#[derive(Debug, Default)]
pub(super) struct Remake {
    /// Ports not yet linked again, by output.
    todo: BTreeMap<u16, Vec<String>>,
    /// Outputs whose recorded links stand: since when every port is made (monotonic ns),
    /// `None` while some is still to make.
    kept: BTreeMap<u16, Option<u64>>,
}

impl Remake {
    /// Links of `output` to `ports` could not be made at the open.
    pub(super) fn failed(&mut self, output: u16, ports: Vec<String>) {
        self.todo.insert(output, ports);
        self.kept.insert(output, None);
    }

    /// The links still to make, by output.
    pub(super) fn todo(&self) -> Vec<(u16, Vec<String>)> {
        self.todo.iter().map(|(o, p)| (*o, p.clone())).collect()
    }

    /// The links in `made` stand now (`at`, monotonic ns).
    pub(super) fn made(&mut self, made: &[(u16, String)], at: u64) {
        for (o, port) in made {
            let Some(ports) = self.todo.get_mut(o) else {
                continue;
            };
            ports.retain(|p| p != port);
            if ports.is_empty() {
                self.todo.remove(o);
                if let Some(k) = self.kept.get_mut(o) {
                    *k = Some(at);
                }
            }
        }
    }

    /// The operator disabled `output`: what is recorded for it follows the readings again.
    pub(super) fn release(&mut self, output: u16) {
        self.todo.remove(&output);
        self.kept.remove(&output);
    }

    /// Whether the record keeps `output`'s links through `r`, which shows none for it;
    /// a reading that ends the keeping ends it for good.
    fn keeps(&mut self, output: u16, r: &Reading) -> bool {
        let Some(&since) = self.kept.get(&output) else {
            return false;
        };
        let shows = r.foreign.iter().any(|(o, _)| *o == output);
        if shows || since.is_some_and(|t| r.at >= t) {
            self.kept.remove(&output);
            return false;
        }
        true
    }
}

#[cfg(test)]
#[path = "link_record_tests.rs"]
mod tests;
