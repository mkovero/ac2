//! The operator's enabled outputs on the running stream, and their links in the host's graph.
//!
//! An output carries a generator only while enabled: a disabled one is written zeros by the
//! callback (a flag per output, set before the stream starts and on every toggle). On a graph
//! host (JACK) the enabled outputs are linked to their physical playback ports by the patch,
//! which never removes a link it did not make (`ac2_audio::patch`). Routing a generator never
//! links or unlinks anything.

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

/// What a reopen carries over from the closed stream's output links: the new stream's ports
/// are new, so the graph would otherwise forget them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CarriedLinks {
    /// The backend and output device the links were read on: the held outputs mean
    /// something only on the same ports.
    pub(crate) device: Option<(BackendKind, DeviceSelector)>,
    /// Links made outside ac2, by output: made again on the new ports.
    pub(crate) foreign: Vec<(u16, Vec<String>)>,
    /// Enabled outputs not linked to their playback port, ac2's link having been removed
    /// outside ac2: left unlinked on the new ports, as on the old.
    pub(crate) held: Vec<u16>,
}

/// Which reading of the links a closing stream carries over.
#[derive(Clone, Copy, Debug)]
pub(crate) enum LinkRead {
    /// The graph read now (a stream the daemon closes itself, its host alive), the newest
    /// reading where it cannot be read.
    Now,
    /// The newest reading taken before the audio last ran at this wall time: a host dying
    /// with the audio may have shown our ports linked to nothing, or gone, after it.
    Before(WallNs),
}

/// The outputs' link readings, each stamped with when it was first read, the one before the
/// newest kept. A reading equal to the newest is the same state and keeps its stamp.
#[derive(Debug, Default)]
pub(super) struct LinkReadings {
    newest: Option<(WallNs, Vec<OutputLinks>)>,
    before: Option<(WallNs, Vec<OutputLinks>)>,
}

impl LinkReadings {
    fn note(&mut self, at: WallNs, links: &[OutputLinks]) {
        if self.newest.as_ref().is_some_and(|(_, l)| l == links) {
            return;
        }
        self.before = self.newest.replace((at, links.to_vec()));
    }

    /// The state the links were in at `t`: the newest reading first taken by then.
    fn at(&self, t: WallNs) -> Option<&[OutputLinks]> {
        [&self.newest, &self.before]
            .into_iter()
            .flatten()
            .find(|(at, _)| at.0 <= t.0)
            .map(|(_, l)| l.as_slice())
    }
}

impl CarriedLinks {
    /// Read from `links`, the state of a stream with `enabled` outputs.
    fn read(links: &[OutputLinks], enabled: &[u16], device: (BackendKind, DeviceSelector)) -> Self {
        let mut c = Self {
            device: Some(device),
            ..Self::default()
        };
        for l in links {
            let on = enabled.contains(&l.output);
            match &l.link {
                OutputLink::Ours { others, .. } if !others.is_empty() => {
                    c.foreign.push((l.output, others.clone()));
                }
                OutputLink::Others { ports } => {
                    c.foreign.push((l.output, ports.clone()));
                    if on {
                        c.held.push(l.output);
                    }
                }
                OutputLink::NotLinked if on => c.held.push(l.output),
                _ => {}
            }
        }
        c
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
                let links: Vec<OutputLinks> = links.into_iter().map(wire).collect();
                self.link_readings.note(WallNs(wall_ns()), &links);
                self.open.links = Some(links);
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
        self.link_readings.note(WallNs(wall_ns()), &now);
        let now = Some(now);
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

    /// Whether the stream's host has a graph of links (JACK).
    pub(crate) fn has_graph(&self) -> bool {
        self.patch.is_some()
    }

    /// What the next stream's ports take over from this one's output links, read as `read`
    /// says. `None` without a graph, or where the host has one but nothing of it is known.
    pub(crate) fn carried_links(&self, read: LinkRead) -> Option<CarriedLinks> {
        let patch = self.patch.as_ref()?;
        let device = (self.open.backend, self.open.config.output_device.clone());
        let enabled = &self.open.config.enabled_outputs;
        let read_now;
        let links = match read {
            LinkRead::Now => {
                read_now = match patch.output_links() {
                    Ok(l) => Some(l.into_iter().map(wire).collect::<Vec<_>>()),
                    Err(e) => {
                        tracing::warn!(
                            "cannot read the output links, the last reading serves: {e}"
                        );
                        None
                    }
                };
                read_now.as_deref().or(self.open.links.as_deref())?
            }
            LinkRead::Before(t) => self.link_readings.at(t)?,
        };
        Some(CarriedLinks::read(links, enabled, device))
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
    fn a_reopen_carries_foreign_links_and_holds_enabled_unlinked_outputs() {
        let l = |output, link| OutputLinks { output, link };
        let links = [
            l(
                0,
                OutputLink::Ours {
                    port: "p1".into(),
                    others: vec!["ac2:in_9".into()],
                },
            ),
            l(1, OutputLink::NotLinked),
            l(
                2,
                OutputLink::Others {
                    ports: vec!["x:in".into()],
                },
            ),
            l(3, OutputLink::NotLinked),
        ];
        let c = CarriedLinks::read(
            &links,
            &[0, 1, 2],
            (BackendKind::Fake, DeviceSelector::Default),
        );
        assert_eq!(
            c.foreign,
            vec![(0, vec!["ac2:in_9".into()]), (2, vec!["x:in".into()])]
        );
        assert_eq!(c.held, vec![1, 2], "a disabled output is not held");
    }

    #[test]
    fn a_reading_taken_after_the_audio_stopped_is_not_carried() {
        let l = |link| vec![OutputLinks { output: 0, link }];
        let ours = l(OutputLink::Ours {
            port: "p1".into(),
            others: Vec::new(),
        });
        let mut r = LinkReadings::default();
        assert_eq!(r.at(WallNs(5)), None, "nothing read yet");
        r.note(WallNs(10), &ours);
        r.note(WallNs(20), &ours);
        // The host dying after the audio stopped at 30: our port read linked to nothing.
        r.note(WallNs(40), &l(OutputLink::NotLinked));
        assert_eq!(r.at(WallNs(30)), Some(ours.as_slice()), "the state at 30");
        assert_eq!(r.at(WallNs(45)), Some(l(OutputLink::NotLinked).as_slice()));
        assert_eq!(r.at(WallNs(5)), None, "none taken by then");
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
