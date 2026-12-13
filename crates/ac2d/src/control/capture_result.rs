//! Whether each measurement has a result a capture would store, as `trace.capture` refuses
//! it and as `State.results` publishes it. The wording is the clients' (`ac2-scene`); the
//! daemon says the reason as a typed value.

use std::time::{Duration, Instant};

use ac2_proto::event::Change;
use ac2_proto::model::{
    CapturedTrace, MeasKind, MeasResult, Measurement, NoResult, ResultAge, ResultStatus, TraceMeta,
};
use ac2_proto::units::{RigId, WallNs};
use ac2_proto::{ErrorCode, ErrorDetail, FrameData, ProtoError, ReplyBody};

use super::Control;
use crate::jobs::fresh::{Judged, Stall, Verdict};
use crate::util::{perr_detail, wall_ns};

/// How often the jobs' verdicts are looked at. A result turns old over several of its
/// hops, and a pane says why it is empty for as long as it stays so: a fraction of a second
/// late is not misread, and the state does not change with every block.
const RESULTS_EVERY: Duration = Duration::from_millis(500);

/// `trace.capture`'s refusal of `m` for having no result.
pub(super) fn no_result(m: &Measurement, why: NoResult) -> ProtoError {
    perr_detail(
        ErrorCode::Invalid,
        format!("{}: no result to capture", m.config.name),
        ErrorDetail::NoResult { meas: m.id, why },
    )
}

/// `trace.capture`'s refusal of `m` by its result's verdict; `None`: it may be stored.
pub(super) fn refusal(m: &Measurement, j: Judged) -> Option<ProtoError> {
    match j {
        Judged::Current => None,
        Judged::Nothing(why) => Some(no_result(m, why)),
        Judged::Old(age) => Some(perr_detail(
            ErrorCode::Invalid,
            format!("{}: no current result to capture", m.config.name),
            ErrorDetail::ResultOld { meas: m.id, age },
        )),
    }
}

/// How full the averages behind a captured frame are; `None` for a frame that states none.
pub(super) fn filled(data: &FrameData) -> Option<f32> {
    match data {
        FrameData::Tf(f) => Some(f.meta.filled),
        _ => None,
    }
}

/// The refusal of a capture that asked for a settled average and would have stored
/// `filled` of one.
pub(super) fn not_settled(m: &Measurement, filled: Option<f32>) -> ProtoError {
    perr_detail(
        ErrorCode::Invalid,
        format!("{}: the average is not settled", m.config.name),
        ErrorDetail::NotSettled { meas: m.id, filled },
    )
}

/// `trace.capture`'s reply: a stored trace with how settled its frame was.
pub(super) fn reply(body: ReplyBody, filled: Option<f32>, settled: bool) -> ReplyBody {
    match body {
        ReplyBody::Trace(trace) => captured(trace, filled, settled),
        other => other,
    }
}

fn captured(trace: TraceMeta, filled: Option<f32>, settled: bool) -> ReplyBody {
    ReplyBody::Captured(CapturedTrace {
        trace,
        filled,
        settled,
    })
}

/// Whether a measurement of `kind` has a result a capture stores.
fn capturable(kind: &MeasKind) -> bool {
    matches!(
        kind,
        MeasKind::Transfer { .. }
            | MeasKind::Spectrum { .. }
            | MeasKind::Rta { .. }
            | MeasKind::Math { .. }
    )
}

/// Two statuses that say the same: an old result's renewal is placed again at each look,
/// and a placement that moved by a block is not news.
fn same(a: &ResultStatus, b: &ResultStatus) -> bool {
    match (a, b) {
        (ResultStatus::Old { why: x, .. }, ResultStatus::Old { why: y, .. }) => x == y,
        _ => a == b,
    }
}

impl Control {
    /// What the reasons of `m` name: a transfer's reference and measurement inputs, and
    /// the other rig of a transfer between rigs.
    pub(super) fn result_names(&self, m: &Measurement) -> ((u16, u16), Option<RigId>) {
        let pair = match &m.config.kind {
            MeasKind::Transfer { config } => (config.reference_input, config.measurement_input),
            MeasKind::Spectrum { config } => (config.input, config.input),
            MeasKind::Rta { config } => (config.input, config.input),
            _ => (0, 0),
        };
        (pair, self.remote.cross.get(&m.id).map(|c| c.rig()))
    }

    /// `trace.capture`'s refusal of `m`, whose job has no result, for `stall`.
    pub(super) fn no_result_for(&self, m: &Measurement, stall: Option<Stall>) -> ProtoError {
        let (pair, rig) = self.result_names(m);
        no_result(
            m,
            stall.map_or(NoResult::NotMeasuredYet, |s| s.reason(pair, rig)),
        )
    }

    /// `m`'s verdict as the wire says it.
    pub(super) fn judged(&self, m: &Measurement, v: Verdict) -> Judged {
        let (pair, rig) = self.result_names(m);
        v.status(pair, rig)
    }

    /// `m`'s result as `State.results` has it; `None` for a measurement with nothing to
    /// capture.
    fn result_status(&self, m: &Measurement, wall: WallNs) -> Option<ResultStatus> {
        if !capturable(&m.config.kind) {
            return None;
        }
        let old = |age: ResultAge, from: WallNs| ResultStatus::Old {
            renewed_at: WallNs(from.0.saturating_sub((f64::from(age.age_s) * 1e9) as u64)),
            why: age.why,
        };
        let judged = |j: Judged, from: WallNs| match j {
            Judged::Current => ResultStatus::Current,
            Judged::Nothing(why) => ResultStatus::Nothing { why },
            Judged::Old(age) => old(age, from),
        };
        Some(match self.jobs.get(&m.id) {
            Some(j) => match j.verdict() {
                Some(v) => judged(self.judged(m, v), wall),
                None => ResultStatus::Nothing {
                    why: NoResult::NotMeasuredYet,
                },
            },
            None if m.running && self.stream.is_none() => ResultStatus::Nothing {
                why: NoResult::NoStream,
            },
            None if m.running => ResultStatus::Nothing {
                why: NoResult::NotMeasuredYet,
            },
            None => match self.kept.get(m.id) {
                // A kept result is judged as it was when its job stopped.
                Some(k) => match k.captured.fresh {
                    Some(f) => judged(self.judged(m, f.verdict()), k.at.wall),
                    None => ResultStatus::Current,
                },
                None => ResultStatus::Nothing {
                    why: NoResult::NotRunning,
                },
            },
        })
    }

    /// Publishes `State.results` when a measurement's status changed since; looked at no
    /// more often than [`RESULTS_EVERY`].
    pub(super) fn results_sync(&mut self, now: Instant) {
        if now < self.results_due {
            return;
        }
        self.results_due = now + RESULTS_EVERY;
        let wall = WallNs(wall_ns());
        let was = &self.store.state().results;
        let mut next: Vec<MeasResult> = self
            .store
            .state()
            .measurements
            .iter()
            .filter_map(|m| {
                let status = self.result_status(m, wall)?;
                let kept = was
                    .iter()
                    .find(|r| r.meas == m.id && same(&r.status, &status));
                Some(kept.copied().unwrap_or(MeasResult { meas: m.id, status }))
            })
            .collect();
        next.sort_by_key(|r| r.meas);
        if next != *was {
            self.commit(Change::Results(next));
        }
    }
}
