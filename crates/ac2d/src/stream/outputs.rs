//! The operator's enabled outputs on the running stream, and their links in the host's graph.
//!
//! An output carries a generator only while enabled: a disabled one is written zeros by the
//! callback (a flag per output, set before the stream starts and on every toggle). On a graph
//! host (JACK) the enabled outputs are linked to their physical playback ports by the patch,
//! which never removes a link it did not make (`ac2_audio::patch`). Routing a generator never
//! links or unlinks anything.

use ac2_audio::{OutputLink as AudioLink, OutputLinks as AudioLinks};
use ac2_proto::ProtoError;
use ac2_proto::model::{OutputLink, OutputLinks, StreamConfig};

use super::Runtime;
use crate::util::invalid;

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
                self.open.links = Some(links.into_iter().map(wire).collect());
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
            Ok(l) => Some(l.into_iter().map(wire).collect::<Vec<_>>()),
            Err(e) => {
                tracing::debug!("cannot read the output links: {e}");
                return false;
            }
        };
        if now == self.open.links {
            return false;
        }
        if let (Some(old), Some(new)) = (&self.open.links, &now) {
            for (o, n) in old.iter().zip(new) {
                if o != n {
                    tracing::info!(
                        "output {} link changed outside ac2: {:?}",
                        n.output + 1,
                        n.link
                    );
                }
            }
        }
        self.open.links = now;
        true
    }

    /// The links made outside ac2 from each output, for the next stream's ports; `None`
    /// where the host cannot say.
    pub(crate) fn foreign_output_links(&self) -> Option<Vec<(u16, Vec<String>)>> {
        let Some(patch) = &self.patch else {
            return Some(Vec::new());
        };
        match patch.output_links() {
            Ok(l) => Some(ac2_audio::patch::foreign(&l)),
            Err(e) => {
                tracing::warn!("cannot read the output links: {e}");
                None
            }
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

    #[test]
    fn enabled_outputs_are_outputs_of_the_stream_once_ascending() {
        validate(&cfg(vec![])).expect("none");
        validate(&cfg(vec![0, 3])).expect("valid");
        assert!(validate(&cfg(vec![4])).is_err());
        assert!(validate(&cfg(vec![1, 1])).is_err());
        assert!(validate(&cfg(vec![2, 1])).is_err());
    }
}
