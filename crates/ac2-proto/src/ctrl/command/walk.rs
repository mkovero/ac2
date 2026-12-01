//! Arguments of the commands that set up a spatial walk: its plan, measurements and points.

use serde::{Deserialize, Serialize};

use crate::model::{WalkKind, WalkPointSpec};
use crate::units::{MeasId, WalkId};

/// Arguments of `walk.new`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WalkNewArgs {
    /// Walk name.
    pub name: String,
    /// Plan name.
    pub plan: String,
    /// What a capture is.
    pub kind: WalkKind,
    /// The measurements capturing at the points: a live walk's in mic order, a sweep
    /// walk's one.
    pub meas: Vec<MeasId>,
    /// The points, in walking order (at most [`crate::model::WalkState::MAX_POINTS`]).
    pub points: Vec<WalkPointSpec>,
}

/// Arguments of `walk.update`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WalkUpdateArgs {
    /// The walk.
    pub walk: WalkId,
    /// New name.
    pub name: String,
    /// The points, in walking order.
    pub points: Vec<WalkPointSpec>,
}

/// Arguments of `walk.goto`: go to step `step` (moving the mics restarts the walk's
/// measurements).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WalkGotoArgs {
    /// The walk.
    pub walk: WalkId,
    /// Step index.
    pub step: u16,
}

/// Arguments of `walk.capture`: capture every pending point of the current step by its mic's
/// measurement (trace *<point> · <mic>* with its position), then go to the next step with a
/// pending point. A measurement not ready (averages full, no delay move since restart, no
/// arrival to pick, no fault) marks its trace `captured_unsettled`. The walk's average
/// follows from the second capture. A sweep walk refuses it: its capture is a `sweep.run`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WalkCaptureArgs {
    /// The walk.
    pub walk: WalkId,
}

/// Arguments of `walk.skip`: skip point `point` (a captured one's trace becomes superseded,
/// out of the average); when that leaves the current step nothing pending, go to the next
/// step with a pending point.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WalkSkipArgs {
    /// The walk.
    pub walk: WalkId,
    /// Point index.
    pub point: u16,
}

/// Arguments of `walk.redo`: redo point `point`: its capture becomes superseded (kept, out of
/// the average), it is pending again for the mic that captured it, and the walk goes to its
/// step.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WalkRedoArgs {
    /// The walk.
    pub walk: WalkId,
    /// Point index.
    pub point: u16,
}

/// Arguments of `walk.swap`: the mics standing at `points` (pending points of the current
/// step, at least two) move round by one: the mic at each goes to the next listed point, the
/// last one's to the first, so two points trade mics. Later steps follow the mics: the same
/// exchange applies to their pending points, so each mic goes on from where it now stands.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WalkSwapArgs {
    /// The walk.
    pub walk: WalkId,
    /// Point indices.
    pub points: Vec<u16>,
}

/// Arguments of `walk.delete`: delete a walk. Its traces and its average stay, as ordinary
/// traces and an ordinary average of them.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WalkDeleteArgs {
    /// The walk.
    pub walk: WalkId,
}
