//! What ac2 knows of each output device's links made or removed outside ac2, and the link
//! readings of a running stream that wait for audio after them before they count.
//!
//! A reopen's new ports start unlinked, so the record of the device says what they get: the
//! links someone else made, made again, and the outputs whose link of ac2's someone removed
//! (held), left unlinked. The record changes only by evidence (a reading the audio flowed
//! after) and by the operator's toggle, and the rig settings keep it, so a daemon restart
//! (every deploy, the host graph still up) does not link a held output again either. A
//! reboot or a power cut ends it: the graph is new, nothing in it was removed by hand and no
//! link made outside ac2 survived, so a record of another boot is dropped at the start.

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
    /// The host's boot the record was made in ([`ac2_paths::boot_id`]).
    pub(crate) boot: String,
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
    /// The host's boot (`None`: the host cannot tell, and no record outlives the daemon).
    boot: Option<String>,
    /// A record changed since the rig settings last held them.
    changed: bool,
    /// The last write of them failed (said once until one succeeds).
    unstored: bool,
}

impl LinkRecords {
    /// The records the rig settings held at start that were made in `boot`, the host's
    /// boot now; the others are dropped (and the rig settings due a write).
    pub(crate) fn from_stored(stored: &[StoredLinks], boot: Option<String>) -> Self {
        let this = |s: &&StoredLinks| boot.as_deref() == Some(s.boot.as_str());
        let dropped = stored.iter().filter(|s| !this(s)).count();
        if dropped > 0 {
            tracing::info!(
                "{dropped} output link record(s) of an earlier boot dropped: the host's graph \
                 is new since"
            );
        }
        Self {
            changed: dropped > 0,
            devices: stored
                .iter()
                .filter(this)
                .map(|s| {
                    (
                        (s.backend, s.device.clone()),
                        LinkRecord {
                            held: s.held.clone(),
                            foreign: s.foreign.iter().map(|(o, p)| (*o, sorted(p))).collect(),
                        },
                    )
                })
                .collect(),
            boot,
            unstored: false,
        }
    }

    /// The records as the rig settings keep them: a device with nothing recorded is left
    /// out, and all of them on a host that cannot tell its boot.
    pub(crate) fn stored(&self) -> Vec<StoredLinks> {
        let Some(boot) = &self.boot else {
            return Vec::new();
        };
        self.devices
            .iter()
            .filter(|(_, r)| *r != LinkRecord::default())
            .map(|((backend, device), r)| StoredLinks {
                boot: boot.clone(),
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

    /// The record of `device`, if there is one.
    pub(crate) fn get(&self, device: &LinkDevice) -> Option<&LinkRecord> {
        self.devices
            .iter()
            .find(|(d, _)| d == device)
            .map(|(_, r)| r)
    }

    /// Takes in a reading of `device`'s links that audio flowed after. The recorded links
    /// `remake` still keeps stand whatever the reading shows. Port lists are kept sorted:
    /// the host's order of links is no change.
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
            let shown = r
                .foreign
                .iter()
                .find(|(x, _)| *x == o)
                .map(|(_, p)| p.clone())
                .unwrap_or_default();
            let mut ports = remake.keeps(o, r, &shown);
            ports.extend(shown);
            ports.sort_unstable();
            ports.dedup();
            if ports.is_empty() {
                rec.foreign.remove(&o);
            } else {
                rec.foreign.insert(o, ports);
            }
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
    /// The outputs read, their playback port there.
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
            // An output without its playback port says nothing of its links: the record
            // keeps what it had for it.
            outputs: now
                .iter()
                .filter(|l| l.link != OutputLink::NoPort)
                .map(|l| l.output)
                .collect(),
        };
        for l in now {
            match &l.link {
                OutputLink::Ours { others, .. } if !others.is_empty() => {
                    r.foreign.push((l.output, sorted(others)));
                }
                OutputLink::Others { ports } => r.foreign.push((l.output, sorted(ports))),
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

fn sorted(ports: &[String]) -> Vec<String> {
    let mut p = ports.to_vec();
    p.sort_unstable();
    p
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
/// other client not back yet: its ports do not exist). Tried again at each keepalive. The
/// record keeps each such port, one by one, until a reading shows it linked (made again, by
/// ac2 or by hand), a reading taken after ac2 made it again shows it gone (removed by hand
/// since), or the operator disables the output; a reading without it before that is no
/// evidence it was removed.
#[derive(Debug, Default)]
pub(super) struct Remake {
    /// Ports the record keeps, by output: since when ac2 made each again (monotonic ns),
    /// `None` while it is still to make.
    kept: BTreeMap<u16, BTreeMap<String, Option<u64>>>,
}

impl Remake {
    /// Links of `output` to `ports` could not be made at the open.
    pub(super) fn failed(&mut self, output: u16, ports: Vec<String>) {
        self.kept
            .insert(output, ports.into_iter().map(|p| (p, None)).collect());
    }

    /// The links still to make, by output.
    pub(super) fn todo(&self) -> Vec<(u16, Vec<String>)> {
        self.kept
            .iter()
            .map(|(o, ports)| {
                let todo = ports
                    .iter()
                    .filter(|(_, since)| since.is_none())
                    .map(|(p, _)| p.clone());
                (*o, todo.collect::<Vec<_>>())
            })
            .filter(|(_, p)| !p.is_empty())
            .collect()
    }

    /// The links in `made` stand now (`at`, monotonic ns).
    pub(super) fn made(&mut self, made: &[(u16, String)], at: u64) {
        for (o, port) in made {
            if let Some(since) = self.kept.get_mut(o).and_then(|p| p.get_mut(port)) {
                since.get_or_insert(at);
            }
        }
    }

    /// The operator disabled `output`: what is recorded for it follows the readings again.
    pub(super) fn release(&mut self, output: u16) {
        self.kept.remove(&output);
    }

    /// Drops the ports `record` no longer lists for their output (`None`: no record of
    /// the device left): a port the record forgot is not ac2's to make.
    pub(super) fn follow(&mut self, record: Option<&LinkRecord>) {
        self.kept.retain(|o, ports| {
            let listed = record.and_then(|r| r.foreign.get(o));
            ports.retain(|p, _| listed.is_some_and(|l| l.contains(p)));
            !ports.is_empty()
        });
    }

    /// The ports of `output` the record keeps through `r` beyond those `r` shows linked
    /// (`shown`); a port whose keeping `r` ends is let go for good.
    fn keeps(&mut self, output: u16, r: &Reading, shown: &[String]) -> Vec<String> {
        let Some(ports) = self.kept.get_mut(&output) else {
            return Vec::new();
        };
        ports.retain(|p, since| !shown.contains(p) && !since.is_some_and(|t| r.at >= t));
        let keep = ports.keys().cloned().collect();
        if ports.is_empty() {
            self.kept.remove(&output);
        }
        keep
    }
}

#[cfg(test)]
#[path = "link_record_tests.rs"]
mod tests;
