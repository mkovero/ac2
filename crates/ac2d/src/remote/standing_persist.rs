//! How a standing entry's system-time figures hold still: a disagreement's persistence in
//! and out, and where the marks counted now began.

use std::time::Duration;

use ac2_proto::units::WallNs;

use super::standing_verdict::{LATE_IN, LATE_OUT};

/// A shown lateness moves only by more than this, s.
const LATE_STEP: f64 = 0.01;
/// `marks_since` is placed again only when it is more than this off, ns.
const SINCE_STEP_NS: u64 = 2_000_000_000;

/// A system-time disagreement (late or ahead) with a persistence in and out, its figure
/// moved only by more than [`LATE_STEP`].
#[derive(Debug, Default)]
pub(super) struct Persist {
    over_since: Option<Duration>,
    clean_since: Option<Duration>,
    by: Option<f64>,
}

impl Persist {
    /// The disagreement at `now`, `by`; what is shown.
    pub(super) fn update(&mut self, by: Option<f64>, now: Duration) -> Option<f64> {
        match by {
            Some(b) => {
                self.clean_since = None;
                let since = *self.over_since.get_or_insert(now);
                let moved = self.by.is_none_or(|s| (b - s).abs() > LATE_STEP);
                if moved && (self.by.is_some() || now.saturating_sub(since) >= LATE_IN) {
                    self.by = Some(b);
                }
            }
            None => {
                self.over_since = None;
                let since = *self.clean_since.get_or_insert(now);
                if now.saturating_sub(since) >= LATE_OUT {
                    self.by = None;
                }
            }
        }
        self.by
    }
}

/// When the marks counted now began, at wall time `wall` with them paired for `streaming`;
/// the one placed before (`was`) kept unless more than [`SINCE_STEP_NS`] off, so the
/// entry does not move with the second the two clocks are read in.
pub(super) fn place_since(was: Option<WallNs>, wall: WallNs, streaming: Duration) -> WallNs {
    let at = WallNs(wall.0.saturating_sub(streaming.as_nanos() as u64));
    match was {
        Some(s) if s.0.abs_diff(at.0) <= SINCE_STEP_NS => s,
        _ => at,
    }
}
