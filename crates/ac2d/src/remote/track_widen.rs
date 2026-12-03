//! A move of this rig's own time base, told to a tracked rig's servo
//! (`docs/design/tracked-clocks.md` §4.6).
//!
//! The stamps of every tracked rig are placed through this rig's block stamps; when those
//! run with the steered time base and it moves, every placed stamp moves with it, and there
//! is nothing else to align the two rigs by. The servo is told the move's size as D
//! measured it ([`Widening`]): its phase variance widened by it, so the stamps of the move
//! are followed as phase, not set aside as a step, and a move of the stamps larger than
//! the one stated is still one.

use std::collections::VecDeque;

use crate::time_base::Widening;

use super::{RigTrack, media_of_index};

/// The phase sd is back to normal within this share of what it was before the widening:
/// the sd a servo settles to depends on the stamps since, and approaches it from above.
const BACK: f64 = 1.05;
/// A stated move widens the phase by this share of its size as one sd. The servo's step
/// gate is 4 sd of a stamp's innovation, so a stamp moved by the stated size lies about
/// 3.3 sd out and is taken, with room for D's lag (a second's stamp is a mean of placements
/// made up to a second after the newest D sample, up to half a second of a ramp's move
/// past it), while a move half again as large lies about 5 sd out and still counts towards
/// a step. A variance of the whole size squared would put the gate at four times the move,
/// and an unstated move three times the stated one would pass. On the simulated moves (four
/// read phases, sixteen noise seeds each): at a quarter, one swing through the line of 64
/// tripped; at 0.32, 4 of 64 stamps moved 2.5 times the stated size passed; at 0.3,
/// neither.
pub(super) const STATED_SD: f64 = 0.3;
/// Widenings are kept this long for a step's trace of this rig's stamps: as far back as
/// the trace reaches.
const KEEP_S: f64 = crate::stamp_trace::DEPTH_S;

/// The relation's own account of the widenings told it.
#[derive(Debug, Default)]
pub(super) struct Widened {
    following: Option<Following>,
    /// The disturbance (raw time of its onset) whose move the journal was told of.
    told: Option<u64>,
    /// Phase widenings: this rig's index at each, and its size, µs.
    applied: VecDeque<(u64, f64)>,
}

#[derive(Debug, Clone, Copy)]
struct Following {
    /// The phase sd before the first widening, s.
    normal_s: f64,
    /// The stated size, s.
    by_s: f64,
}

fn us(s: f64) -> f64 {
    (s * 1e6).round() + 0.0
}

impl RigTrack {
    /// This rig's time base moved (`w`), its block stamps on the steered clock: the servo's
    /// phase and rate variance widened by what `w` adds, if the relation is tracking (an
    /// acquired servo whose stamps are not set aside). `latest`: one past this rig's newest
    /// sample.
    pub(crate) fn time_base(&mut self, w: &Widening, latest: u64) {
        if !self.started || self.held() || !self.acquired_since_reset {
            return;
        }
        let Some(servo) = self.servo.as_mut() else {
            return;
        };
        let now = media_of_index(latest, self.rate);
        let before = servo.status(now);
        let phase = w.phase_s > 0.0 && servo.widen_phase(w.phase_s * STATED_SD);
        let rate = w.rate_ppm > 0.0 && servo.widen_rate(w.rate_ppm);
        if !phase && !rate {
            return;
        }
        let after = servo.status(now);
        // The cross-rate windows hold the move as they hold a step's ramp, and would read it
        // as rate against the servo's (a re-acquire): they start over from the stamps after.
        self.windows_stale = true;
        let sd_us = |s: Option<f64>| s.map_or(f64::NAN, |s| s * 1e6);
        let mut row = format!("{}: time base widening:", self.who);
        if phase {
            row += &format!(
                " phase +{:.0} µs stated ({:.0} µs in all; D {} off its line before the move), widened as {:.1} µs sd: phase sd {:.1} → {:.1} µs;",
                w.phase_s * 1e6,
                w.stated_s * 1e6,
                w.excursion_s
                    .map_or_else(|| "refused".to_owned(), |e| format!("{:+.0} µs", e * 1e6)),
                w.phase_s * STATED_SD * 1e6,
                sd_us(before.phase_sd_s),
                sd_us(after.phase_sd_s),
            );
        }
        if rate {
            row += &format!(
                " rate +{:.2} ppm (D's rate {:+.2} ppm off its rate before the move): rate sd {:.2} → {:.2} ppm;",
                w.rate_ppm,
                w.rate_change_ppm.unwrap_or(f64::NAN),
                before.rate_sd_ppm.unwrap_or(f64::NAN),
                after.rate_sd_ppm.unwrap_or(f64::NAN),
            );
        }
        tracing::info!("{row} block stamps run with the steered clock");
        if !phase {
            return;
        }
        let rate = f64::from(self.rate);
        let v = &mut self.widened;
        while v
            .applied
            .front()
            .is_some_and(|&(at, _)| latest.saturating_sub(at) as f64 > KEEP_S * rate)
        {
            v.applied.pop_front();
        }
        v.applied.push_back((latest, w.phase_s * 1e6));
        let normal_s = v
            .following
            .map_or(before.phase_sd_s.unwrap_or(0.0), |f| f.normal_s);
        v.following = Some(Following {
            normal_s,
            by_s: w.by_s,
        });
        if v.told != Some(w.since_ns) {
            v.told = Some(w.since_ns);
            tracing::info!(
                "{}: this rig's time base moved {:+.0} µs: following, ±{:.0} µs",
                self.who,
                us(w.by_s),
                sd_us(after.phase_sd_s)
            );
        }
    }

    /// After a stamp fed: once the phase sd is back to what it was before the widening, the
    /// journal is told. A relation set aside or restarted meanwhile follows nothing.
    pub(super) fn widen_check(&mut self, latest: u64) {
        let Some(f) = self.widened.following else {
            return;
        };
        let sd = (!self.held() && self.acquired_since_reset)
            .then_some(self.servo.as_ref())
            .flatten()
            .and_then(|s| s.status(media_of_index(latest, self.rate)).phase_sd_s);
        let Some(sd) = sd else {
            self.widened.following = None;
            return;
        };
        if sd <= f.normal_s * BACK {
            self.widened.following = None;
            tracing::info!(
                "{}: this rig's time base moved {:+.0} µs: settled, ±{:.0} µs",
                self.who,
                us(f.by_s),
                sd * 1e6
            );
        }
    }

    /// The phase widenings of the last [`KEEP_S`]: this rig's index at each, and its
    /// size, µs.
    pub(super) fn widened_recent(&self, latest: u64) -> Vec<(u64, f64)> {
        let rate = f64::from(self.rate);
        self.widened
            .applied
            .iter()
            .filter(|&&(at, _)| latest.saturating_sub(at) as f64 <= KEEP_S * rate)
            .copied()
            .collect()
    }

    /// The phase sd is above its normal value for a widening.
    #[cfg(test)]
    pub(crate) fn following(&self) -> bool {
        self.widened.following.is_some()
    }
}
