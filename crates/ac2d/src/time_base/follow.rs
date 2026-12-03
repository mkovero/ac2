//! What a move of this host's own time base tells the clock servos of the rigs it tracks.
//!
//! A tracked rig's stamps are placed on this rig's sample timeline through this rig's own
//! block stamps. When those run with the steered time base, a move of the time base moves
//! every placed stamp by as much, and nothing else aligns the two rigs: the servos must
//! follow it, and are told its size so that its stamps are taken as phase rather than as a
//! step. The size stated is the way D travelled from its line before the move while it was
//! moving, each sample adding how far it lies from the one before: a ramp's first sample
//! beyond the bound comes some way into it, so the size grows after it, and a move that
//! swings through the line (out one way, then further the other) moves the stamps by the
//! whole swing, not by the growth of its largest excursion. Once D holds still, its drift
//! from the old line is that line's own rate error, no move, and adds nothing. A change of
//! D's rate since before the move is stated likewise. Never more than D travelled, so a move
//! of the stamps beyond it is still a step.
//!
//! When the stamps run with the free-running clock, a move of D says nothing of them: no
//! widening. When which clock they run with is not measured, none either.

use super::detect::Moving;
use super::runs::StampClockRuns;

/// Growth of the stated size under this is left for later samples: a µs is nothing against
/// the stamps' own white part, and the journal row each widening gets stays one per move.
const MIN_PHASE_NS: f64 = 1_000.0;
/// Likewise for the rate: a hundredth of a ppm is under the servo's steady rate sd.
const MIN_RATE_PPM: f64 = 0.01;

/// One widening for every tracked servo: the sizes to add now, and what D said.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Widening {
    /// Raw time of the disturbance's first sample beyond the bound, ns.
    pub(crate) since_ns: u64,
    /// The phase's widening now, s (≥ 0; 0: none).
    pub(crate) phase_s: f64,
    /// The rate's widening now, ppm (≥ 0; 0: none).
    pub(crate) rate_ppm: f64,
    /// The way D travelled while moving so far, s: the sum of the phase widenings.
    pub(crate) stated_s: f64,
    /// The largest excursion of D from its line before the move, signed, s.
    pub(crate) by_s: f64,
    /// This sample's excursion, signed, s; `None`: refused.
    pub(crate) excursion_s: Option<f64>,
    /// D's change of rate since before the move, ppm, once there is a line to tell it.
    pub(crate) rate_change_ppm: Option<f64>,
}

/// What has been stated of the open disturbance.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct Follow {
    since: Option<u64>,
    /// The newest excursion read, ns.
    last_ns: f64,
    /// The way travelled while moving, and the part of it stated, ns.
    path_ns: f64,
    stated_ns: f64,
    rate_ppm: f64,
}

impl Follow {
    /// After a sample: the widening it adds, given the disturbance open (`None`: none) and
    /// the clock the block stamps run with.
    pub(crate) fn next(&mut self, open: Option<Moving>, runs: StampClockRuns) -> Option<Widening> {
        let Some(m) = open else {
            *self = Self::default();
            return None;
        };
        if self.since != Some(m.since_ns) {
            // The onset's excursion is measured from the line itself.
            *self = Self {
                since: Some(m.since_ns),
                ..Self::default()
            };
        }
        if let Some(r) = m.residual_ns {
            if m.moving_now {
                self.path_ns += (r - self.last_ns).abs();
            }
            self.last_ns = r;
        }
        // Stamps on the free-running clock never see the time base move; on a clock not
        // measured nothing says they do.
        if runs != StampClockRuns::Steered {
            return None;
        }
        let phase = self.path_ns - self.stated_ns;
        let rate = m.rate_change_ppm.map_or(0.0, |r| r.abs() - self.rate_ppm);
        let phase = if phase >= MIN_PHASE_NS { phase } else { 0.0 };
        let rate = if rate >= MIN_RATE_PPM { rate } else { 0.0 };
        if phase == 0.0 && rate == 0.0 {
            return None;
        }
        self.stated_ns += phase;
        self.rate_ppm += rate;
        Some(Widening {
            since_ns: m.since_ns,
            phase_s: phase * 1e-9,
            rate_ppm: rate,
            stated_s: self.stated_ns * 1e-9,
            by_s: m.by_ns * 1e-9,
            excursion_s: m.residual_ns.map(|r| r * 1e-9),
            rate_change_ppm: m.rate_change_ppm,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::runs::RunsNotMeasured;
    use super::*;

    fn at(since: u64, r_us: f64, moving: bool, rate: Option<f64>) -> Option<Moving> {
        Some(Moving {
            since_ns: since,
            by_ns: r_us * 1e3,
            residual_ns: Some(r_us * 1e3),
            rate_change_ppm: rate,
            moving_now: moving,
        })
    }

    fn us(w: Option<Widening>) -> f64 {
        (w.map_or(0.0, |w| w.phase_s) * 1e7).round() / 10.0
    }

    #[test]
    fn each_sample_while_moving_widens_by_the_way_it_travelled() {
        let mut f = Follow::default();
        let s = StampClockRuns::Steered;
        assert_eq!(us(f.next(at(5, -19.0, true, None), s)), 19.0);
        assert_eq!(us(f.next(at(5, -80.0, true, None), s)), 61.0);
        // Under a µs more: kept for later.
        assert_eq!(f.next(at(5, -80.5, true, None), s), None);
        assert_eq!(us(f.next(at(5, -125.0, true, None), s)), 45.0);
        // Back towards the line while moving: that is a move of the stamps too.
        assert_eq!(us(f.next(at(5, -100.0, true, None), s)), 25.0);
        // Holding still, the old line's rate error drifting it: nothing.
        assert_eq!(f.next(at(5, -103.0, false, None), s), None);
        let w = f.next(at(5, -103.0, false, Some(0.67)), s).expect("rate");
        assert_eq!((w.phase_s, w.rate_ppm), (0.0, 0.67));
        assert!((w.stated_s - 150e-6).abs() < 1e-12, "{w:?}");
        assert_eq!(f.next(at(5, -103.0, false, Some(-0.6)), s), None);
        // Over: a new disturbance starts from its line.
        assert_eq!(f.next(None, s), None);
        assert_eq!(us(f.next(at(9, 30.0, true, None), s)), 30.0);
    }

    /// Out one way and further the other: the whole swing, not the growth of the largest.
    #[test]
    fn a_swing_through_the_line_states_the_whole_swing() {
        let mut f = Follow::default();
        let s = StampClockRuns::Steered;
        let total: f64 = [45.0, 68.0, 0.0, -71.0, -121.0]
            .into_iter()
            .map(|r| us(f.next(at(5, r, true, None), s)))
            .sum();
        assert_eq!(total, 68.0 + 68.0 + 121.0);
    }

    #[test]
    fn stamps_on_the_free_running_clock_or_on_one_not_measured_are_not_widened() {
        for runs in [
            StampClockRuns::Free,
            StampClockRuns::NotMeasured(RunsNotMeasured::NoStampClock),
            StampClockRuns::NotMeasured(RunsNotMeasured::ClocksTooClose { d_ppm: 0.1 }),
        ] {
            let mut f = Follow::default();
            assert_eq!(
                f.next(at(5, -100.0, true, Some(1.0)), runs),
                None,
                "{runs:?}"
            );
        }
    }
}
