//! The spread of the stamps between this rig and a tracked one, measured from those stamps,
//! and the bound the step rule tells a step by.
//!
//! A stamp's error is mostly the audio callback's wake latency on either host. On some hosts
//! that latency changes level for seconds to over a minute, about hourly, and the stamps swing
//! well beyond the servo's gate (which is set by the noise model, the same for every
//! relation) while neither clock moves. The relation measures how far its own stamps reach
//! ([`SpreadBlocks`]), and a stamp counts towards a step only beyond [`STEP_SPREADS`] times
//! that as well as beyond the gate. The spread mixes both rigs' stamps: it is the relation's,
//! never one rig's.

use ac2_core::stamp_spread::{BLOCK_S, KEPT_BLOCKS, SpreadBlocks};
use ac2_resampler::servo::{Innovation, Mode, Status};

/// A stamp counts towards a step only beyond this many times the relation's spread. The
/// spread is the largest block figure of four hours, and swings come about hourly with sizes
/// of 50–110 µs and lengths of 5–79 s: four hours can hold only short or small ones, whose
/// figures sit near the noise, before a long large one comes. On a relation with those
/// swings the figure reads 38–107 µs about the tracked phase, while the next swing reaches up
/// to 110 µs plus the stamps' wander against the line from before it; it takes three times
/// the quietest figure to clear that (simulated, 24 runs of 18 h: steps declared on a swing
/// 201 at the gate alone, 47 at 1.5 times the spread, 11 at 2, 1 at 2.5, none at 3). On a quiet
/// relation (spread 30–50 µs) the bound is 90–150 µs. A step of system time that matters is
/// milliseconds; one under the bound the servo follows as phase.
pub(super) const STEP_SPREADS: f64 = 3.0;

/// The servo is settled once it has tracked this many stamps in a row since it acquired, s.
/// It acquires with its rate known to 1 ppm; over the stamp wander's 100 s correlation that is
/// up to 100 µs of residual the line's own error puts on the stamps, which would widen the
/// spread with recovery, not with the stamps' reach. Three correlation times bring the rate to
/// its steady error (a few hundredths of a ppm). Settling is counted in stamps, not read from
/// the servo's rate sd: a latency swing itself inflates that sd for a while, and a figure that
/// dropped the swing's seconds would not measure what it exists to.
const SETTLE_S: u32 = 300;

/// The bound in use is logged when it moves by more than this share of the last one logged:
/// the operator sees it grow with a swing, not its every block.
const LOG_SHARE: f64 = 0.25;

/// The relation's spread as the step rule reads it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Spread {
    /// The spread, s; the start value until measured.
    pub(super) s: f64,
    pub(super) measured: bool,
}

impl Spread {
    /// A spread that leaves the servo's gate in charge of every stamp.
    #[cfg(test)]
    pub(super) const GATE: Self = Self {
        s: 0.0,
        measured: true,
    };

    /// The bound a stamp must lie beyond, against its gate `gate_s`, to count towards a step.
    pub(super) fn bound_s(self, gate_s: f64) -> f64 {
        gate_s.max(STEP_SPREADS * self.s)
    }

    /// The spread and the bound for gates `lo`–`hi`, s, for the journal.
    pub(super) fn text(self, gates: Option<(f64, f64)>) -> String {
        let us = |s: f64| (s * 1e6).round();
        let spread = if self.measured {
            format!("the relation's measured spread ±{:.0} µs", us(self.s))
        } else {
            format!(
                "the relation's spread not yet measured, taken as ±{:.0} µs",
                us(self.s)
            )
        };
        let bound = match gates.map(|(l, h)| (us(self.bound_s(l)), us(self.bound_s(h)))) {
            None => format!("±{:.0} µs or the gate", us(STEP_SPREADS * self.s)),
            Some((l, h)) if l == h => format!("±{l:.0} µs"),
            Some((l, h)) => format!("±{l:.0}–{h:.0} µs"),
        };
        format!("{spread}, steps told beyond {bound}")
    }
}

/// The relation's spread and the second it last accounted.
#[derive(Debug, Clone)]
pub(super) struct RelationSpread {
    blocks: SpreadBlocks,
    /// This rig's second (index over the rate) of the last stamp accounted.
    second: Option<u64>,
    /// Stamps the servo has tracked in a row since it last acquired, up to [`SETTLE_S`].
    tracked: u32,
    /// The bound last logged, s, and whether the spread was measured then.
    logged: Option<(f64, bool)>,
    /// Tests that judge the gate alone pin the spread.
    #[cfg(test)]
    pub(super) pinned: Option<Spread>,
    /// Bound lines logged.
    #[cfg(test)]
    pub(super) logged_lines: u32,
}

impl RelationSpread {
    pub(super) fn new() -> Self {
        Self {
            blocks: SpreadBlocks::new(),
            second: None,
            tracked: 0,
            logged: None,
            #[cfg(test)]
            pinned: None,
            #[cfg(test)]
            logged_lines: 0,
        }
    }

    /// A new stream of the rig: its stamps come through a new capture, whose latency says
    /// nothing of the last one's.
    pub(super) fn reset(&mut self) {
        self.blocks.reset();
        self.second = None;
        self.tracked = 0;
        self.logged = None;
    }

    pub(super) fn spread(&self) -> Spread {
        #[cfg(test)]
        if let Some(p) = self.pinned {
            return p;
        }
        Spread {
            s: self.blocks.spread_s(),
            measured: self.blocks.measured(),
        }
    }

    /// One second's stamp, closed at this rig's `index`: `taken`, its innovation when the servo
    /// took it acquired, and the servo's `status` after it. A stamp counts once the servo is
    /// settled: tracking (not acquiring; not coasting, whose line has drifted from the stamps
    /// by the coast; not saturated) for [`SETTLE_S`] stamps in a row. Every other second, and
    /// those with no stamp since the last (set aside, or not full), only pass time, so a break
    /// and the servo's recovery from it stay out of the figure.
    pub(super) fn second(
        &mut self,
        index: u64,
        rate: u32,
        taken: Option<Innovation>,
        status: &Status,
        who: &str,
    ) {
        let now = index / u64::from(rate);
        let gap = self.second.map_or(1, |p| now.saturating_sub(p).max(1));
        self.second = Some(now);
        // Past four hours of gap every block is forgotten anyway.
        let cap = (KEPT_BLOCKS * BLOCK_S) as u64;
        (1..gap.min(cap + 1)).for_each(|_| self.blocks.skip());
        self.tracked = match (status.mode, taken) {
            (Mode::Tracking, Some(_)) => (self.tracked + 1).min(SETTLE_S),
            (Mode::Tracking, None) => self.tracked,
            _ => 0,
        };
        match taken.filter(|_| self.tracked >= SETTLE_S) {
            Some(i) => {
                self.blocks.push(i.about_phase_s);
                self.log_bound(who, i.gate_s);
            }
            None => self.blocks.skip(),
        }
    }

    /// Logs the bound in use against a stamp's gate `gate_s` when it first becomes measured
    /// or has moved by more than [`LOG_SHARE`] since the last logged; the first is noted
    /// silently, the step line stating it if a step comes first.
    fn log_bound(&mut self, who: &str, gate_s: f64) {
        let spread = self.spread();
        let bound = spread.bound_s(gate_s);
        let Some((old, was_measured)) = self.logged else {
            self.logged = Some((bound, spread.measured));
            return;
        };
        if spread.measured == was_measured && (bound - old).abs() <= LOG_SHARE * old {
            return;
        }
        self.logged = Some((bound, spread.measured));
        #[cfg(test)]
        {
            self.logged_lines += 1;
        }
        tracing::info!(
            "stamps between this rig and {who}: {} (was ±{:.0} µs; gate ±{:.0} µs)",
            spread.text(Some((gate_s, gate_s))),
            old * 1e6,
            gate_s * 1e6
        );
    }
}

#[cfg(test)]
impl super::RigTrack {
    /// The step rule judges against the servo's gate alone, for tests of what a step does
    /// rather than of the bound it is told by.
    pub(crate) fn gate_only(&mut self) {
        self.spread.pinned = Some(Spread::GATE);
    }
}
