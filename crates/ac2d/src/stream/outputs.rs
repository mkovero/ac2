//! The operator's enabled outputs on the running stream, and their links in the host's graph.
//!
//! An output carries a generator only while enabled: a disabled one is written zeros by the
//! callback (a flag per output, set before the stream starts and on every toggle). On a graph
//! host (JACK) the enabled outputs are linked to their physical playback ports by the patch,
//! which never removes a link it did not make (`ac2_audio::patch`). Routing a generator never
//! links or unlinks anything.

use std::sync::atomic::Ordering;
use std::time::Duration;

use ac2_audio::{OutputLink as AudioLink, OutputLinks as AudioLinks};
use ac2_proto::ProtoError;
use ac2_proto::model::{OutputLink, OutputLinks, StreamConfig};

use super::Runtime;
use super::link_record::{CONFIRMED_AFTER_NS, LinkDevice, LinkRecords, Reading};
use crate::util::{invalid, mono_ns};

/// How long past [`CONFIRMED_AFTER_NS`] a close ac2 decides waits for the audio to pass its
/// last link reading: a hand-off and a device period, with room for a loaded host. A stream
/// whose audio has stopped gives none, and the close goes on once it is past.
const CLOSE_SLACK_NS: u64 = 250_000_000;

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
            self.remake.release(output);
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
                mono_ns(),
                self.open.links.as_deref(),
                &now,
                &self.open.config.enabled_outputs,
            );
            self.link_readings.push(r);
        }
        self.open.links = Some(now);
    }

    /// The output device whose [`LinkRecord`](super::link_record::LinkRecord) this stream
    /// reads and changes, as the backend opened it (a client may name one device by its id
    /// or as the default): `None` without a graph (a replay, a host whose channels are the
    /// device's own) or without outputs (capture only), which says nothing of the device's
    /// outputs.
    pub(crate) fn link_device(&self) -> Option<LinkDevice> {
        (self.patch.is_some() && self.output_channels > 0)
            .then(|| (self.open.backend, self.open.output_device.clone()))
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
            records.confirm(&device, &r, &mut self.remake);
        }
    }

    /// Before a close ac2 decides (a client's close or open, a reopen of its own; never
    /// one after the audio stopped): reads the links a last time, waits a moment for audio
    /// to pass the newest reading, and takes in what it confirms. A change made within the
    /// last keepalive is seen too, as long as the audio still flows.
    pub(crate) fn confirm_links_at_close(&mut self, records: &mut LinkRecords) {
        if self.link_device().is_none() {
            return;
        }
        self.refresh_links();
        if let Some(at) = self.link_readings.newest() {
            let due = at.saturating_add(CONFIRMED_AFTER_NS);
            let give_up = due.saturating_add(CLOSE_SLACK_NS);
            while self.fanout.last_audio.load(Ordering::Acquire) < due && mono_ns() < give_up {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        self.confirm_links(records);
    }

    /// Tries again to make the recorded links made outside ac2 that the open could not
    /// (their ports not there yet) and that `records` still lists. A connect to a port
    /// still missing just fails.
    pub(crate) fn retry_links(&mut self, records: &LinkRecords) {
        let Some(device) = self.link_device() else {
            return;
        };
        self.remake.follow(records.get(&device));
        let Some(patch) = &self.patch else {
            return;
        };
        let todo = self.remake.todo();
        if todo.is_empty() {
            return;
        }
        let done = patch.link_outputs(&todo);
        for p in &done.problems {
            tracing::debug!("output link made outside ac2 still not made again: {p}");
        }
        for (o, port) in &done.made {
            tracing::info!("output {} linked again to {port} (made outside ac2)", o + 1);
        }
        self.remake.made(&done.made, mono_ns());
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
