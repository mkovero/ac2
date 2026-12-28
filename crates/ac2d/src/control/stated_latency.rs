//! The second figure of a transfer measurement's delay: the delay with the device latency
//! the audio backend states taken off, where that latency is in it
//! (`docs/design/remote-outputs.md`, decision 3).
//!
//! An output source's column at capture index `i` is the sample written at output index `i`:
//! it is heard `output_frames` later, and what is read at index `i` arrived `input_frames`
//! earlier. Against an input of the same rig the delay therefore holds both. A device input
//! as the reference shares the input latency with the measured one: nothing of it is left.
//!
//! Between two rigs the samples are paired by capture stamps. Where a rig's stamps are the
//! time at its converter, its inputs are placed when they arrived, without its input latency,
//! and its output source, stamped as if it were an input, lies `input_frames` before it was
//! written. So the delay holds the input and the output latency of the output's rig, and
//! none of the other's. Placed on arrival, or by stamps that hold some other part of a
//! latency, what is in the delay is not known.

use ac2_core::device_latency::{round_trip_s, without};
use ac2_proto::event::{Change, Patch};
use ac2_proto::model::{
    Anchor, Delay, DeviceLatency, MeasKind, WithoutStatedLatency, output_source, remote_slot,
};
use ac2_proto::units::{Rev, RigId, Seconds};

use super::Control;

/// One channel of a transfer function, as the rig it is on states it.
#[derive(Debug, Clone, Copy)]
struct End {
    /// The other rig it comes from; `None`: this one.
    rig: Option<RigId>,
    /// The channel on its rig.
    channel: u16,
    spare: bool,
    latency: Option<DeviceLatency>,
    rate_hz: u32,
    /// Its samples are placed by its rig's capture stamps; an own channel is where the others
    /// are placed against.
    by_stamps: bool,
}

/// The stated latency in a delay between `reference` and `measured`, s; `None` where there
/// is none, or it is not known.
fn in_delay(reference: &End, measured: &End) -> Option<f64> {
    output_source(reference.channel)?;
    if output_source(measured.channel).is_some() || measured.spare {
        return None;
    }
    let l = reference.latency?;
    if reference.rig != measured.rig {
        // Two other rigs: nothing judges the clocks between them.
        let one_is_ours = reference.rig.is_none() || measured.rig.is_none();
        let placed = |e: &End| e.by_stamps && e.latency.is_some_and(|l| l.stamps_at_converter);
        if !(one_is_ours && placed(reference) && placed(measured)) {
            return None;
        }
    }
    Some(round_trip_s(
        l.input_frames,
        l.output_frames,
        reference.rate_hz,
    ))
}

/// `d` as a recording keeps it: what this figure was follows from the device of the day,
/// which a replay does not have.
pub(super) fn recorded(d: &Delay) -> Delay {
    Delay {
        without_stated_latency: None,
        ..d.clone()
    }
}

impl Control {
    /// Stream channel `ch` as its rig states it; `None` while nothing captures it.
    fn end(&self, ch: u16) -> Option<End> {
        let rt = self.stream.as_ref()?;
        let Some(slot) = remote_slot(ch) else {
            return rt.input_map.contains(&ch).then(|| End {
                rig: None,
                channel: ch,
                spare: rt.open.spare_ports.iter().any(|s| s.input == ch),
                latency: rt.device_latency,
                rate_hz: rt.sample_rate,
                by_stamps: true,
            });
        };
        let r = self.remote_input(ch).filter(|r| r.rig != self.s.rig_id)?;
        let s = self.remote.sources.get(&r.rig)?.stream.as_ref()?;
        let input = s.inputs.iter().find(|i| i.channel == r.channel)?;
        let placed = self.store.state().remote.inputs.iter();
        Some(End {
            rig: Some(r.rig),
            channel: r.channel,
            spare: input.spare,
            latency: s.device_latency,
            rate_hz: s.sample_rate_hz,
            by_stamps: placed
                .filter(|i| i.slot == slot)
                .any(|i| i.anchor == Some(Anchor::SystemTime)),
        })
    }

    fn without_stated_latency(&self, d: &Delay) -> Option<WithoutStatedLatency> {
        // None applied: no delay was found that could hold it.
        if d.applied.0 == 0.0 {
            return None;
        }
        let MeasKind::Transfer { config } = &self.meas(d.meas).ok()?.config.kind else {
            return None;
        };
        let latency = in_delay(
            &self.end(config.reference_input)?,
            &self.end(config.measurement_input)?,
        )?;
        Some(WithoutStatedLatency {
            applied: Seconds(without(d.applied.0, latency)),
            arrival: Seconds(without(d.applied.0 - d.nudged.0, latency)),
        })
    }

    /// Puts the figure on a delay about to be committed.
    pub(super) fn state_latency(&self, change: &mut Change) {
        if let Change::Delay(Patch::Set(d)) = change {
            d.without_stated_latency = self.without_stated_latency(d);
        }
    }

    /// Commits the delays whose figure changed with the stream, a measurement or what
    /// another rig states; the last commit's rev.
    pub(super) fn sync_stated_latency(&mut self) -> Option<Rev> {
        let changed: Vec<Delay> = self
            .store
            .state()
            .delays
            .iter()
            .filter(|d| self.without_stated_latency(d) != d.without_stated_latency)
            .cloned()
            .collect();
        changed
            .into_iter()
            .map(|d| self.commit(Change::Delay(Patch::Set(d))))
            .last()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ac2_proto::model::OUT_BASE;

    const THEIRS: Option<RigId> = Some(RigId(7));

    fn end(rig: Option<RigId>, channel: u16) -> End {
        End {
            rig,
            channel,
            spare: false,
            latency: Some(DeviceLatency {
                input_frames: if rig.is_some() { 480 } else { 96 },
                output_frames: if rig.is_some() { 960 } else { 192 },
                stamps_at_converter: true,
            }),
            rate_hz: 96_000,
            by_stamps: true,
        }
    }

    #[test]
    fn the_output_rigs_latency_is_in_the_delay_and_no_other() {
        let (ours, theirs) = (Some(0.003), Some(0.015));
        // One rig, this or the other.
        assert_eq!(in_delay(&end(None, OUT_BASE), &end(None, 0)), ours);
        assert_eq!(in_delay(&end(THEIRS, OUT_BASE), &end(THEIRS, 0)), theirs);
        // Across: only the rig that plays.
        assert_eq!(in_delay(&end(None, OUT_BASE), &end(THEIRS, 0)), ours);
        assert_eq!(in_delay(&end(THEIRS, OUT_BASE), &end(None, 0)), theirs);
    }

    #[test]
    fn an_input_as_reference_and_an_output_as_measured_hold_none() {
        for (r, m) in [(None, None), (None, THEIRS), (THEIRS, None)] {
            assert_eq!(in_delay(&end(r, 1), &end(m, 0)), None);
            assert_eq!(in_delay(&end(r, OUT_BASE), &end(m, OUT_BASE + 1)), None);
            assert_eq!(in_delay(&end(r, 1), &end(m, OUT_BASE)), None);
        }
        let spare = End {
            spare: true,
            ..end(None, 18)
        };
        assert_eq!(in_delay(&end(None, OUT_BASE), &spare), None);
    }

    #[test]
    fn what_is_not_known_is_not_taken_off() {
        let out = end(THEIRS, OUT_BASE);
        let input = end(None, 0);
        let unstated = |e: End| End { latency: None, ..e };
        let on_arrival = |e: End| End {
            by_stamps: false,
            ..e
        };
        let driver_stamps = |mut e: End| {
            if let Some(l) = &mut e.latency {
                l.stamps_at_converter = false;
            }
            e
        };
        assert_eq!(in_delay(&unstated(out), &input), None);
        assert_eq!(in_delay(&out, &unstated(input)), None);
        assert_eq!(in_delay(&on_arrival(out), &input), None);
        assert_eq!(in_delay(&driver_stamps(out), &input), None);
        assert_eq!(in_delay(&out, &driver_stamps(input)), None);
        assert_eq!(in_delay(&out, &end(Some(RigId(8)), 0)), None);
        // On one rig the two share a sample index: how they were placed is in neither.
        let one = in_delay(&driver_stamps(on_arrival(out)), &on_arrival(end(THEIRS, 0)));
        assert_eq!(one, Some(0.015));
    }
}
