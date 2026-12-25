//! The holds over a measurement's live curve (`hold/<meas>/<kind>`): the highest level each
//! column has had (peak hold) and the band between its lowest and highest (min / max).
//!
//! They are folded here, from every result the job forms, so a burst between two frames a
//! client reads is in them, and every client watching the measurement sees the same hold.
//! The peak hold is kept while the measurement's peak mode asks for it, the band while a
//! client subscribes to it; without either no curve is formed for them.
//!
//! What is folded is the curve as its live frame draws it: the same calibration, smoothing,
//! columns and coherence mask. A hold over a curve made differently is not a hold of this
//! one, so it starts over with any of them.

use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use ac2_core::extremes::{Extremes, trusted};
use ac2_proto::frame::{
    CodedFrame, Frame, FrameData, FrameStamp, HoldFrame, HoldMeta, HoldReading, ValidityMask,
};
use ac2_proto::grid::GridId;
use ac2_proto::topic::{HoldKind, Topic};
use ac2_proto::units::{MeasId, Rev};

use super::{Analysis, Due, Emitter, StampArgs};
use crate::outbox::Unsent;

/// What a measurement's settings say of its holds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct HoldAsk {
    /// The measurement's own: a delay has another revision, and a tracked one moves all the
    /// time without changing the magnitude held.
    pub(crate) config_rev: Rev,
    /// Its peak mode holds.
    pub(crate) peak: bool,
    /// Its coherence mask.
    pub(crate) blank_below: Option<f64>,
}

/// A measurement's holds. Control keeps them past the job, so a hold goes on over a stop and
/// a start.
#[derive(Debug)]
pub(crate) struct HoldCell {
    meas: MeasId,
    state: Mutex<State>,
}

#[derive(Debug)]
struct State {
    ask: HoldAsk,
    peak: Option<Kept>,
    band: Option<Kept>,
    /// Counts the changes of both.
    version: u64,
}

#[derive(Debug)]
struct Kept {
    of: Extremes,
    basis: Basis,
    /// The newest curve folded in.
    stamp: FrameStamp,
    version: u64,
}

/// What two curves must share for their levels to be of one hold.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Basis {
    reading: Option<HoldReading>,
    grid: Option<GridId>,
    /// The mask the levels were taken under; the band's only ([`HoldMeta::blank_below`]).
    blank_below: Option<f64>,
}

impl HoldCell {
    pub(crate) fn new(meas: MeasId, ask: HoldAsk) -> Self {
        Self {
            meas,
            state: Mutex::new(State {
                ask,
                peak: None,
                band: None,
                version: 0,
            }),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes the measurement's settings; whether they ended the peak hold.
    pub(crate) fn follow(&self, ask: HoldAsk) -> bool {
        let mut s = self.state();
        if s.ask.config_rev != ask.config_rev {
            s.peak = None;
            s.band = None;
        }
        let ended = s.ask.peak && !ask.peak;
        if ended {
            s.peak = None;
        }
        s.ask = ask;
        ended
    }

    /// Empties hold `kind` and returns it as it now reads, its `seq` unset; `None` when
    /// nothing was held.
    pub(crate) fn clear(&self, kind: HoldKind) -> Option<Frame> {
        let mut s = self.state();
        s.clear(kind);
        s.frame(self.meas, kind)
    }
}

impl State {
    fn kept(&mut self, kind: HoldKind) -> &mut Option<Kept> {
        match kind {
            HoldKind::Peak => &mut self.peak,
            HoldKind::MinMax => &mut self.band,
        }
    }

    fn clear(&mut self, kind: HoldKind) {
        self.version += 1;
        let version = self.version;
        if let Some(k) = self.kept(kind) {
            k.of.clear();
            k.version = version;
        }
    }

    fn fold(&mut self, kind: HoldKind, stamp: FrameStamp, data: &FrameData) {
        let level: &[f32] = match data {
            FrameData::Spec(f) => &f.level,
            FrameData::Rta(f) => &f.level,
            FrameData::Tf(f) => &f.mag,
            _ => return,
        };
        let below = self.ask.blank_below.map(|b| b as f32);
        let column = |i: usize| {
            let l = level[i];
            let valid = |v: &[ValidityMask]| v.get(i) == Some(&ValidityMask::NONE);
            match data {
                FrameData::Rta(f) if !valid(&f.validity) => f32::NAN,
                FrameData::Tf(f) if !valid(&f.validity) => f32::NAN,
                FrameData::Tf(f) => {
                    // Compared as the frame carries it, in ten-thousandths, so a column the
                    // client draws at the mask is held and one it leaves out is not.
                    let coh = f.coh.get(i).map_or(f32::NAN, |g| (g * 1e4).round() / 1e4);
                    trusted(l, coh, below)
                }
                _ => l,
            }
        };
        let basis = Basis {
            reading: HoldReading::of(data),
            grid: stamp.grid_id,
            blank_below: self
                .ask
                .blank_below
                .filter(|_| kind == HoldKind::MinMax && matches!(data, FrameData::Tf(_))),
        };
        let version = self.version + 1;
        let slot = self.kept(kind);
        let k = match slot {
            Some(k) if k.basis == basis => k,
            _ => slot.insert(Kept {
                of: Extremes::default(),
                basis,
                stamp,
                version,
            }),
        };
        k.stamp = stamp;
        let moved = k.of.fold((0..level.len()).map(column));
        if moved.hi || (moved.lo && kind == HoldKind::MinMax) {
            k.version = version;
            self.version = version;
        }
    }

    fn frame(&mut self, meas: MeasId, kind: HoldKind) -> Option<Frame> {
        let k = self.kept(kind).as_ref()?;
        Some(Frame {
            stamp: k.stamp,
            data: FrameData::Hold(HoldFrame {
                meas,
                meta: HoldMeta {
                    hold: kind,
                    reading: k.basis.reading,
                    blank_below: k.basis.blank_below,
                },
                hi: k.of.hi().to_vec(),
                lo: (kind == HoldKind::MinMax).then(|| k.of.lo().to_vec()),
            }),
        })
    }
}

/// What this job has folded and sent of its measurement's holds.
#[derive(Debug, Default)]
pub(super) struct Folds {
    /// The result generation each hold ([`HoldKind::ALL`]) took in last; `None` before the
    /// first, after a clear, and while it is not kept.
    folded: [Option<u64>; 2],
    /// A curve of this job is in the holds: their stamp is of its stream.
    begun: bool,
    /// The version last sent of each hold ([`HoldKind::ALL`]), while subscribed.
    sent: [Option<u64>; 2],
}

fn topic(meas: MeasId, hold: HoldKind) -> Topic {
    Topic::Hold { meas, hold }
}

impl Emitter {
    /// Whether the curve of result generation `generation` is still to be folded into a
    /// hold. A band nobody watches ends here.
    pub(super) fn hold_due(&self, generation: u64) -> bool {
        let Some(cell) = &self.env.hold else {
            return false;
        };
        let band = self.wants(topic(cell.meas, HoldKind::MinMax));
        let mut s = cell.state();
        if !band && s.band.take().is_some() {
            self.outbox
                .clear(&topic(cell.meas, HoldKind::MinMax).to_bytes());
        }
        let mut due = false;
        let mut folds = self.folds.borrow_mut();
        for (wanted, folded) in [s.ask.peak, band].into_iter().zip(&mut folds.folded) {
            if wanted {
                due |= *folded != Some(generation);
            } else {
                *folded = None;
            }
        }
        due
    }

    /// Folds the result `a` stands at before more audio changes it: after a stall a job
    /// takes in several hand-offs between two frames, and each result counts.
    pub(super) fn hold_result(&self, a: &mut dyn Analysis) {
        if let Some(g) = a.result_generation()
            && self.hold_due(g)
            && let Some((stamp, f)) = a.curve()
        {
            self.fold(g, stamp, &f);
            self.send_holds();
        }
    }

    /// Hands on the curve of result generation `generation`, formed at most once: into the
    /// holds, and out if `due` says so. The holds go first, so a client never has a curve
    /// above its hold. `None` when it was not sent, else whether it got away.
    pub(super) fn curve(
        &self,
        due: Due,
        generation: u64,
        form: impl FnOnce() -> Option<(StampArgs, FrameData)>,
    ) -> Option<bool> {
        let hold = self.hold_due(generation);
        if due != Due::Send && !hold {
            return None;
        }
        let (stamp, data) = form()?;
        if hold {
            self.fold(generation, stamp, &data);
            self.send_holds();
        }
        (due == Due::Send).then(|| self.send(stamp, data))
    }

    fn fold(&self, generation: u64, stamp: StampArgs, data: &FrameData) {
        let Some(cell) = &self.env.hold else {
            return;
        };
        let mut folds = self.folds.borrow_mut();
        let mut s = cell.state();
        let wanted = [s.ask.peak, self.wants(topic(cell.meas, HoldKind::MinMax))];
        folds.folded = wanted.map(|w| w.then_some(generation));
        // A result of the configuration before the one the holds are of.
        if stamp.config_rev < s.ask.config_rev {
            return;
        }
        folds.begun = true;
        let stamp = self.frame_stamp(stamp, 0);
        for (kind, _) in HoldKind::ALL.into_iter().zip(wanted).filter(|(_, w)| *w) {
            s.fold(kind, stamp, data);
        }
    }

    /// Sends each subscribed hold that changed since it was last sent, or that nobody
    /// received until now. One that stands is not sent again: the latest slot keeps it.
    pub(super) fn send_holds(&self) {
        let mut folds = self.folds.borrow_mut();
        let Some(cell) = self.env.hold.as_ref().filter(|_| folds.begun) else {
            return;
        };
        for (kind, sent) in HoldKind::ALL.into_iter().zip(&mut folds.sent) {
            let topic = topic(cell.meas, kind);
            if !self.wants(topic) {
                *sent = None;
                continue;
            }
            // Queued under the lock: a hold control ended is then not queued after it
            // cleared the slot.
            let mut s = cell.state();
            let version = s.kept(kind).as_ref().map(|k| k.version);
            if version.is_none() || version == *sent {
                continue;
            }
            let Some(mut f) = s.frame(cell.meas, kind) else {
                continue;
            };
            f.stamp.seq = self.env.seqs.next(topic);
            let went = CodedFrame::from_frame(&f)
                .map_err(Unsent::NotEncodable)
                .and_then(|c| self.env.frames.send(c));
            drop(s);
            self.outbox.wake();
            self.drops
                .borrow_mut()
                .observe(Instant::now(), topic, &went);
            if went.is_ok() {
                *sent = version;
            }
        }
    }

    /// Starts hold `kind` over, from the result the job stands at.
    pub(super) fn clear_hold(&self, kind: HoldKind) {
        if let Some(cell) = &self.env.hold {
            cell.state().clear(kind);
            self.folds.borrow_mut().folded = [None; 2];
        }
    }
}

#[cfg(test)]
#[path = "hold_tests.rs"]
mod tests;
