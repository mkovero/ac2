//! The spread of the stamps between this rig and a tracked one, measured from those stamps,
//! and the bound the step rule tells a step by.
//!
//! A stamp's error is mostly the audio callback's wake latency on either host. On some hosts
//! that latency changes level for seconds to over a minute, about hourly, and the stamps swing
//! well beyond the servo's gate (which is set by the noise model, the same for every
//! relation) while neither clock moves. The relation measures how far its own stamps reach
//! ([`SpreadBlocks`]), and a stamp counts towards a step only beyond [`STEP_SPREADS`] times
//! that as well as beyond the gate. A level change the step rule takes as phase also tilts the
//! relation's cross-rate windows, so their re-acquire bounds widen by what it can put on a
//! window's fitted rate ([`rate_bound_ppm`]). The spread mixes both rigs' stamps: it is the
//! relation's, never one rig's.

use ac2_core::stamp_spread::{BLOCK_S, KEPT_BLOCKS, STEP_SPREADS, SpreadBlocks, rate_bound_ppm};
use ac2_resampler::servo::{Innovation, Mode, Status};

/// The servo is settled once it has tracked this many stamps in a row since it acquired, s.
/// It acquires with its rate known to 1 ppm; over the stamp wander's 100 s correlation that is
/// up to 100 µs of residual the line's own error puts on the stamps, which would widen the
/// spread with recovery, not with the stamps' reach. Three correlation times bring the rate to
/// its steady error (a few hundredths of a ppm). Settling is counted in stamps, not read from
/// the servo's rate sd: a latency swing itself inflates that sd for a while, and a figure that
/// dropped the swing's seconds would not measure what it exists to.
const SETTLE_S: u32 = 300;

/// Seconds of the spread remembered for the cross-rate windows: the longer one's span and a
/// second over. See [`RelationSpread::before`].
const HISTORY_S: usize = crate::remote::join::CROSS_LONG_S as usize + 2;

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

    /// The bound, ppm, a cross-rate window spanning `span_s` must differ from the servo's rate
    /// by to tell a rate step, against its `base_ppm`: widened by the tilt a level change inside
    /// the step bound can put on the window's fit.
    pub(super) fn rate_bound_ppm(self, base_ppm: f64, span_s: f64) -> f64 {
        rate_bound_ppm(base_ppm, self.s, span_s)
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
    /// The spread at the end of each of the last [`HISTORY_S`] seconds, by second modulo
    /// that; infinite where not yet written since the last reset.
    history: [f64; HISTORY_S],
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
            history: [f64::INFINITY; HISTORY_S],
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
        self.history = [f64::INFINITY; HISTORY_S];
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
        // The seconds passed over held the spread as it was.
        let was = self.spread().s;
        for k in 1..gap.min(HISTORY_S as u64) {
            self.history[((now - k) % HISTORY_S as u64) as usize] = was;
        }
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
        self.history[(now % HISTORY_S as u64) as usize] = self.spread().s;
    }

    /// The spread a cross-rate window spanning `span_s` up to now is judged by: the least it
    /// read over that span, so as it stood before the window's own stamps. A block's figure
    /// follows anything the stamps hold for a few seconds, a rate step's growing residuals as
    /// well as a latency swing; judged by the spread as it is now, a rate step would widen
    /// its own bound as fast as its window's rate grows and never be told. A swing up to
    /// [`STEP_SPREADS`] times the spread from before it is still covered.
    pub(super) fn before(&self, span_s: f64) -> Spread {
        let now = self.spread();
        let Some(second) = self.second else {
            return now;
        };
        let back = (span_s.ceil().max(0.0) as u64 + 1).min(HISTORY_S as u64);
        let least = (0..back)
            .filter_map(|k| second.checked_sub(k))
            .map(|j| self.history[(j % HISTORY_S as u64) as usize])
            .fold(now.s, f64::min);
        Spread { s: least, ..now }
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
