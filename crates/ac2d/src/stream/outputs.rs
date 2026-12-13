//! The operator's enabled outputs on the running stream, and their links in the host's graph.
//!
//! An output carries a generator only while enabled: a disabled one is written zeros by the
//! callback (a flag per output, set before the stream starts and on every toggle). On a graph
//! host (JACK) the enabled outputs are linked to their physical playback ports by the patch,
//! which never removes a link it did not make (`ac2_audio::patch`). Routing a generator never
//! links or unlinks anything.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::Ordering;

use ac2_audio::{OutputLink as AudioLink, OutputLinks as AudioLinks};
use ac2_proto::ProtoError;
use ac2_proto::model::{BackendKind, DeviceSelector, OutputLink, OutputLinks, StreamConfig};
use ac2_proto::units::WallNs;

use super::Runtime;
use crate::util::{invalid, wall_ns};

/// The enabled outputs are ascending, each once, each an output of the stream.
pub(super) fn validate(cfg: &StreamConfig) -> Result<(), ProtoError> {
    for (i, &o) in cfg.enabled_outputs.iter().enumerate() {
        if o >= cfg.output_channels {
            return Err(invalid(format!(
                "enabled output {} is not an output of the stream",
                o + 1
            )));
        }
        if i > 0 && cfg.enabled_outputs[i - 1] >= o {
            return Err(invalid(
                "enabled outputs must be listed once each, ascending",
            ));
        }
    }
    Ok(())
}

/// Adds the loopback output to the enabled outputs: the reference hears only what that output
/// plays, so a loopback named on a disabled output would leave every transfer and the
/// timing check without a reference, silently. Kept ascending; a set given out of order is
/// left for [`validate`] to refuse.
pub(super) fn enable_loopback(cfg: &mut StreamConfig) {
    let Some(l) = cfg.loopback else { return };
    let set = &mut cfg.enabled_outputs;
    if l.output < cfg.output_channels && !set.contains(&l.output) {
        let at = set.iter().position(|&o| o > l.output).unwrap_or(set.len());
        set.insert(at, l.output);
    }
}

/// The output device a record of links belongs to: an output number means the same port
/// only on the same backend and device.
pub(crate) type LinkDevice = (BackendKind, DeviceSelector);

/// Output devices whose links are remembered: one rig switches between a handful.
const RECORDED_DEVICES: usize = 8;

/// Readings not yet confirmed by audio kept per stream: the graph changes only by hand, and
/// the keepalive confirms a reading within about one period of it while the audio flows.
const PENDING_READINGS: usize = 8;

/// Audio taken this long after a reading proves the host survived it: the newest block's
/// wall stamp is when the fan-out took it, up to a hand-off and a device period (93 ms at
/// 4096 / 44.1 kHz) after its last sample was captured, so a block taken sooner may have
/// been captured before the reading.
const CONFIRMED_AFTER_NS: u64 = 200_000_000;

/// What ac2 knows of one output device's links made or removed outside ac2. Kept across
/// every stream on the device: a reopen's new ports start unlinked, and the record says
/// what they get. Changed only by a reading that audio flowed after (a dying host shows our
/// ports linked to nothing, which is no evidence) and by the operator's toggle.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct LinkRecord {
    /// Enabled outputs whose link of ac2's was removed outside ac2: never linked again
    /// until the operator disables and enables the output.
    pub(crate) held: BTreeSet<u16>,
    /// Links made outside ac2, by output: made again on new ports.
    pub(crate) foreign: BTreeMap<u16, Vec<String>>,
}

/// The [`LinkRecord`] of each output device a stream with a graph ran on, most recently
/// used last.
#[derive(Debug, Default)]
pub(crate) struct LinkRecords {
    devices: Vec<(LinkDevice, LinkRecord)>,
}

impl LinkRecords {
    /// The record of `device`, made empty if there is none; the oldest other is dropped
    /// past [`RECORDED_DEVICES`].
    pub(crate) fn entry(&mut self, device: &LinkDevice) -> &mut LinkRecord {
        let rec = match self.devices.iter().position(|(d, _)| d == device) {
            Some(i) => self.devices.remove(i).1,
            None => LinkRecord::default(),
        };
        if self.devices.len() >= RECORDED_DEVICES {
            self.devices.remove(0);
        }
        self.devices.push((device.clone(), rec));
        let last = self.devices.len() - 1;
        &mut self.devices[last].1
    }

    /// The operator disabled `output` on `device`: enabled again, it is linked.
    pub(crate) fn release(&mut self, device: &LinkDevice, output: u16) {
        if let Some((_, r)) = self.devices.iter_mut().find(|(d, _)| d == device)
            && r.held.remove(&output)
        {
            tracing::info!(
                "output {} released: enabled again, it is linked",
                output + 1
            );
        }
    }

    /// Takes in a reading of `device`'s links that audio flowed after.
    fn confirm(&mut self, device: &LinkDevice, r: &Reading) {
        let rec = self.entry(device);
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
            rec.foreign.remove(&o);
        }
        for (o, ports) in &r.foreign {
            rec.foreign.insert(*o, ports.clone());
        }
    }
}

/// One reading of a stream's output links, not yet confirmed by audio after it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Reading {
    /// Wall clock once the reading was in.
    at: WallNs,
    /// Enabled outputs whose link of ac2's stood at the reading before and is gone now,
    /// their playback port still there.
    removed: Vec<u16>,
    /// Links made outside ac2, by output.
    foreign: Vec<(u16, Vec<String>)>,
    /// The outputs read.
    outputs: Vec<u16>,
}

impl Reading {
    /// `now` read at `at`, the stream's previous reading `before`, `enabled` its enabled
    /// outputs.
    fn new(
        at: WallNs,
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
    fn push(&mut self, r: Reading) {
        let mut r = r;
        if self.0.len() >= PENDING_READINGS
            && let Some(last) = self.0.pop()
        {
            // The newer reading stands for both; what the older saw removed waits on it.
            for o in last.removed {
                if !r.removed.contains(&o) {
                    r.removed.push(o);
                }
            }
        }
        self.0.push(r);
    }

    /// The readings audio last taken at `audio` (wall ns) proves the host survived.
    fn confirmed(&mut self, audio: u64) -> Vec<Reading> {
        let n = self
            .0
            .iter()
            .take_while(|r| r.at.0.saturating_add(CONFIRMED_AFTER_NS) <= audio)
            .count();
        self.0.drain(..n).collect()
    }

    /// `output` was disabled: no reading taken before says its link was removed.
    fn release(&mut self, output: u16) {
        for r in &mut self.0 {
            r.removed.retain(|&o| o != output);
        }
    }
}

fn wire(l: AudioLinks) -> OutputLinks {
    OutputLinks {
        output: l.output,
        link: match l.link {
            AudioLink::Ours { port, others } => OutputLink::Ours { port, others },
            AudioLink::Others { ports } => OutputLink::Others { ports },
            AudioLink::NotLinked => OutputLink::NotLinked,
            AudioLink::NoPort => OutputLink::NoPort,
        },
    }
}

impl Runtime {
    /// Whether `output` is enabled.
    pub(crate) fn output_enabled(&self, output: u16) -> bool {
        self.open.config.enabled_outputs.contains(&output)
    }

    /// Enables or disables `output` (an output of the stream), and links or unlinks it in
    /// the host's graph. The caller has made sure no generator is routed to it or fading on
    /// it: the switch steps. Whether anything changed.
    pub(crate) fn set_output_enabled(&mut self, output: u16, on: bool) -> bool {
        if self.output_enabled(output) == on {
            return false;
        }
        let set = &mut self.open.config.enabled_outputs;
        if on {
            set.push(output);
            set.sort_unstable();
        } else {
            set.retain(|&o| o != output);
            self.link_readings.release(output);
        }
        self.gen_handle.set_output_enabled(output, on);
        tracing::info!(
            "output {} {}",
            output + 1,
            if on { "enabled" } else { "disabled" }
        );
        self.sync_links();
        true
    }

    /// Links the enabled outputs, unlinks ac2's links of the others, and reads every
    /// output's link state into the open stream.
    pub(crate) fn sync_links(&mut self) {
        let Some(patch) = &self.patch else {
            return;
        };
        let enabled = self.open.config.enabled_outputs.clone();
        match patch.sync(&enabled) {
            Ok(links) => {
                for l in &links {
                    if let AudioLink::NoPort = l.link
                        && enabled.contains(&l.output)
                    {
                        tracing::warn!(
                            "output {} is enabled but the device has no playback port of its \
                             number",
                            l.output + 1
                        );
                    }
                }
                self.note_links(links.into_iter().map(wire).collect());
            }
            Err(e) => {
                tracing::warn!("cannot link the enabled outputs: {e}");
                self.refresh_links();
            }
        }
    }

    /// Reads every output's link state again (a link made or removed outside ac2); whether
    /// it changed. Nothing is linked or unlinked.
    pub(crate) fn refresh_links(&mut self) -> bool {
        let Some(patch) = &self.patch else {
            return false;
        };
        let now = match patch.output_links() {
            Ok(l) => l.into_iter().map(wire).collect::<Vec<_>>(),
            Err(e) => {
                tracing::debug!("cannot read the output links: {e}");
                return false;
            }
        };
        if Some(&now) == self.open.links.as_ref() {
            return false;
        }
        if let Some(old) = &self.open.links {
            for (o, n) in old.iter().zip(&now) {
                if o != n {
                    tracing::info!(
                        "output {} link changed outside ac2: {:?}",
                        n.output + 1,
                        n.link
                    );
                }
            }
        }
        self.note_links(now);
        true
    }

    /// Takes `now` as the outputs' link state, and keeps it for the record until audio
    /// after it confirms it.
    fn note_links(&mut self, now: Vec<OutputLinks>) {
        if Some(&now) != self.open.links.as_ref() {
            let r = Reading::new(
                WallNs(wall_ns()),
                self.open.links.as_deref(),
                &now,
                &self.open.config.enabled_outputs,
            );
            self.link_readings.push(r);
        }
        self.open.links = Some(now);
    }

    /// The output device whose [`LinkRecord`] this stream reads and changes: `None` without
    /// a graph (a replay, a host whose channels are the device's own) or without outputs
    /// (capture only), which says nothing of the device's outputs.
    pub(crate) fn link_device(&self) -> Option<LinkDevice> {
        (self.patch.is_some() && self.output_channels > 0)
            .then(|| (self.open.backend, self.open.config.output_device.clone()))
    }

    /// Takes into `records` the link readings that audio has flowed after since: a host
    /// that dies shows our ports linked to nothing, or gone, after its last audio, and
    /// that is no evidence of anything done by hand.
    pub(crate) fn confirm_links(&mut self, records: &mut LinkRecords) {
        let Some(device) = self.link_device() else {
            return;
        };
        let audio = self.fanout.last_audio.load(Ordering::Acquire);
        for r in self.link_readings.confirmed(audio) {
            records.confirm(&device, &r);
        }
    }
}

#[cfg(test)]
mod tests {
    use ac2_proto::model::DeviceSelector;

    use super::*;

    fn cfg(enabled: Vec<u16>) -> StreamConfig {
        StreamConfig {
            backend: None,
            input_device: DeviceSelector::Default,
            output_device: DeviceSelector::Default,
            input_channels: vec![0],
            spare_inputs: 0,
            output_channels: 4,
            sample_rate_hz: None,
            buffer_frames: None,
            loopback: None,
            remote_inputs: Vec::new(),
            link_offset: None,
            enabled_outputs: enabled,
        }
    }

    fn l(output: u16, link: OutputLink) -> OutputLinks {
        OutputLinks { output, link }
    }

    fn ours(port: &str, others: &[&str]) -> OutputLink {
        OutputLink::Ours {
            port: port.into(),
            others: others.iter().map(|&o| o.into()).collect(),
        }
    }

    fn dev(id: &str) -> DeviceSelector {
        DeviceSelector::Id {
            id: ac2_proto::model::DeviceId(id.into()),
        }
    }

    const DEV: (BackendKind, DeviceSelector) = (BackendKind::Fake, DeviceSelector::Default);
    const MS: u64 = 1_000_000;

    #[test]
    fn only_a_link_of_ours_gone_from_an_enabled_output_is_a_removal() {
        let before = [
            l(0, ours("p1", &[])),
            l(1, ours("p2", &[])),
            l(2, ours("p3", &[])),
            l(3, OutputLink::NotLinked),
        ];
        let now = [
            l(0, ours("p1", &["ac2:in_9"])),
            l(1, OutputLink::NotLinked),
            l(
                2,
                OutputLink::Others {
                    ports: vec!["x:in".into()],
                },
            ),
            l(3, OutputLink::NoPort),
        ];
        let r = Reading::new(WallNs(1), Some(&before), &now, &[0, 1, 2, 3]);
        assert_eq!(r.removed, [1, 2]);
        assert_eq!(
            r.foreign,
            vec![(0, vec!["ac2:in_9".into()]), (2, vec!["x:in".into()])]
        );
        let disabled = Reading::new(WallNs(1), Some(&before), &now, &[0, 2]);
        assert_eq!(
            disabled.removed,
            [2],
            "a disabled output is unlinked by ac2"
        );
        let first = Reading::new(WallNs(1), None, &now, &[0, 1, 2, 3]);
        assert!(first.removed.is_empty(), "never ours on this stream");
        let gone_port = Reading::new(
            WallNs(1),
            Some(&before[..1]),
            &[l(0, OutputLink::NoPort)],
            &[0],
        );
        assert!(
            gone_port.removed.is_empty(),
            "the playback port went, not the link"
        );
    }

    #[test]
    fn a_reading_counts_only_once_audio_flowed_after_it() {
        let mut p = Pending::default();
        let before = [l(0, ours("p1", &[]))];
        let gone = [l(0, OutputLink::NotLinked)];
        p.push(Reading::new(WallNs(1000 * MS), Some(&before), &gone, &[0]));
        assert!(
            p.confirmed(1000 * MS).is_empty(),
            "the audio before the reading"
        );
        assert!(
            p.confirmed(1100 * MS).is_empty(),
            "a block taken soon after may have been captured before"
        );
        let mut rec = LinkRecords::default();
        for r in p.confirmed(1300 * MS) {
            rec.confirm(&DEV, &r);
        }
        assert_eq!(rec.entry(&DEV).held, BTreeSet::from([0]));
        assert!(p.0.is_empty());
    }

    #[test]
    fn a_removal_then_a_disable_holds_nothing() {
        let mut p = Pending::default();
        let before = [l(0, ours("p1", &[]))];
        p.push(Reading::new(
            WallNs(MS),
            Some(&before),
            &[l(0, OutputLink::NotLinked)],
            &[0],
        ));
        p.release(0);
        let mut rec = LinkRecords::default();
        for r in p.confirmed(u64::MAX) {
            rec.confirm(&DEV, &r);
        }
        assert!(rec.entry(&DEV).held.is_empty());
    }

    #[test]
    fn held_grows_only_by_evidence_and_shrinks_only_by_release() {
        let mut rec = LinkRecords::default();
        let other = (BackendKind::Fake, dev("b"));
        let held = |outputs: &[u16]| Reading {
            at: WallNs(0),
            removed: outputs.to_vec(),
            foreign: Vec::new(),
            outputs: vec![0, 1, 2],
        };
        rec.confirm(&DEV, &held(&[1]));
        // A later reading with nothing removed (the output now reads not linked) keeps it.
        rec.confirm(&DEV, &held(&[]));
        assert_eq!(rec.entry(&DEV).held, BTreeSet::from([1]));
        assert!(rec.entry(&other).held.is_empty(), "each device its own");
        rec.release(&other, 1);
        assert_eq!(rec.entry(&DEV).held, BTreeSet::from([1]));
        rec.release(&DEV, 1);
        assert!(rec.entry(&DEV).held.is_empty());
    }

    #[test]
    fn foreign_links_follow_the_newest_confirmed_reading_of_the_outputs_read() {
        let mut rec = LinkRecords::default();
        let read = |foreign: Vec<(u16, Vec<String>)>, outputs: Vec<u16>| Reading {
            at: WallNs(0),
            removed: Vec::new(),
            foreign,
            outputs,
        };
        rec.confirm(
            &DEV,
            &read(
                vec![(0, vec!["a".into()]), (5, vec!["b".into()])],
                (0..6).collect(),
            ),
        );
        // A stream of two outputs says nothing of output 5.
        rec.confirm(&DEV, &read(vec![(1, vec!["c".into()])], vec![0, 1]));
        assert_eq!(
            rec.entry(&DEV).foreign,
            BTreeMap::from([(1, vec!["c".into()]), (5, vec!["b".into()])])
        );
    }

    #[test]
    fn pending_readings_are_bounded_and_a_removal_is_never_dropped() {
        let mut p = Pending::default();
        for i in 0..(PENDING_READINGS as u64 + 3) {
            p.push(Reading {
                at: WallNs(i),
                removed: if i == PENDING_READINGS as u64 {
                    vec![2]
                } else {
                    Vec::new()
                },
                foreign: Vec::new(),
                outputs: vec![0, 1, 2],
            });
        }
        assert_eq!(p.0.len(), PENDING_READINGS);
        let all = p.confirmed(u64::MAX);
        assert!(all.iter().any(|r| r.removed == [2]));
    }

    #[test]
    fn records_are_kept_for_a_bounded_number_of_devices() {
        let mut rec = LinkRecords::default();
        for i in 0..=RECORDED_DEVICES {
            rec.entry(&(BackendKind::Fake, dev(&i.to_string())))
                .held
                .insert(1);
        }
        assert_eq!(rec.devices.len(), RECORDED_DEVICES);
        let first = (BackendKind::Fake, dev("0"));
        assert!(rec.entry(&first).held.is_empty(), "the oldest went");
    }

    #[test]
    fn the_loopback_output_is_enabled_with_the_stream() {
        let with = |enabled: Vec<u16>, output: u16| {
            let mut c = cfg(enabled);
            c.loopback = Some(ac2_proto::model::LoopbackRoute { output, input: 0 });
            enable_loopback(&mut c);
            c.enabled_outputs
        };
        assert_eq!(with(vec![], 1), [1]);
        assert_eq!(with(vec![0, 3], 2), [0, 2, 3]);
        assert_eq!(with(vec![2], 2), [2], "named already");
        assert_eq!(
            with(vec![], 4),
            [] as [u16; 0],
            "not an output: validate says so"
        );
        let mut none = cfg(vec![3]);
        enable_loopback(&mut none);
        assert_eq!(none.enabled_outputs, [3]);
    }

    #[test]
    fn enabled_outputs_are_outputs_of_the_stream_once_ascending() {
        validate(&cfg(vec![])).expect("none");
        validate(&cfg(vec![0, 3])).expect("valid");
        assert!(validate(&cfg(vec![4])).is_err());
        assert!(validate(&cfg(vec![1, 1])).is_err());
        assert!(validate(&cfg(vec![2, 1])).is_err());
    }
}
