//! The holds over the live curves ([`crate::jobs::HoldCell`]) as control keeps them: past a
//! measurement's job, following its settings.

use std::collections::HashMap;
use std::sync::Arc;

use ac2_proto::model::{MeasKind, Measurement, State};
use ac2_proto::topic::Topic;
use ac2_proto::units::MeasId;
use ac2_proto::{CodedFrame, MeasHoldClearArgs, ProtoError, ReplyBody};

use super::Control;
use crate::jobs::{HoldAsk, HoldCell};
use crate::util::invalid;

/// Every measurement's holds.
#[derive(Debug, Default)]
pub(super) struct Holds(HashMap<MeasId, Arc<HoldCell>>);

impl Holds {
    /// The holds of `meas`, following `ask`.
    pub(super) fn of(&mut self, meas: MeasId, ask: HoldAsk) -> Arc<HoldCell> {
        let c = self
            .0
            .entry(meas)
            .or_insert_with(|| Arc::new(HoldCell::new(meas, ask)));
        c.follow(ask);
        Arc::clone(c)
    }
}

/// What `m`'s settings say of its holds; `None` for a kind without a live curve. A math
/// trace is drawn with its owner's peak mode.
pub(super) fn hold_of(state: &State, m: &Measurement) -> Option<HoldAsk> {
    let peak = match &m.config.kind {
        MeasKind::Transfer { .. } | MeasKind::Spectrum { .. } | MeasKind::Rta { .. } => {
            m.config.kind.peak()
        }
        MeasKind::Math { config } => config
            .owner
            .meas()
            .and_then(|id| state.measurements.iter().find(|o| o.id == id))
            .and_then(|o| o.config.kind.peak()),
        MeasKind::Spl { .. }
        | MeasKind::Sweep { .. }
        | MeasKind::Dynamics { .. }
        | MeasKind::LevelSteps { .. } => return None,
    };
    Some(HoldAsk {
        config_rev: m.config_rev,
        peak: peak.is_some_and(|p| p.holds()),
        blank_below: m.coherence_mask,
    })
}

impl Control {
    /// Every hold follows its measurement as now committed: a new configuration starts it
    /// over, and a peak hold turned off goes, from the slots too. So do its peaks: they are
    /// read under its coherence mask.
    pub(super) fn holds_follow(&mut self) {
        let state = self.store.state();
        let mask = |m: &Measurement| Some((m.id, m.coherence_mask? as f32));
        self.known
            .masks
            .set(state.measurements.iter().filter_map(mask).collect());
        let asks: HashMap<MeasId, HoldAsk> = state
            .measurements
            .iter()
            .filter_map(|m| Some((m.id, hold_of(state, m)?)))
            .collect();
        self.holds.0.retain(|id, _| asks.contains_key(id));
        for (id, cell) in &self.holds.0 {
            if let Some(ask) = asks.get(id)
                && cell.follow(*ask)
            {
                let hold = ac2_proto::topic::HoldKind::Peak;
                let t = Topic::Hold { meas: *id, hold };
                self.s.outbox.clear(&t.to_bytes());
            }
        }
    }

    /// `meas.hold_clear`: a running job starts the hold over from the result it stands at;
    /// a stopped measurement's is emptied and sent so, to every client that shows it.
    pub(super) fn clear_hold(&mut self, a: MeasHoldClearArgs) -> Result<ReplyBody, ProtoError> {
        let MeasHoldClearArgs { meas, hold } = a;
        if hold_of(self.store.state(), self.meas(meas)?).is_none() {
            return Err(invalid("the measurement has no live curve to hold"));
        }
        if let Some(j) = self.jobs.get(&meas) {
            j.clear_hold(hold);
        } else if let Some(mut f) = self.holds.0.get(&meas).and_then(|c| c.clear(hold)) {
            f.stamp.seq = self.seqs.next(f.topic());
            match CodedFrame::from_frame(&f) {
                Ok(c) if self.send_retrying(c.clone()) => {}
                Ok(_) => tracing::warn!("{}: the emptied hold could not be sent", f.topic()),
                Err(e) => tracing::error!("{}: hold not encodable: {e}", f.topic()),
            }
        }
        Ok(ReplyBody::Ack {
            rev: self.store.rev(),
        })
    }
}
