//! Whether a transfer function's average has settled, as `ac2 tf run` waits for it and the
//! app's tree row and transfer pane title say it: `average 62 % full`, `average full (low
//! frequencies still settling)`, `settled`. One frame's evidence only; nothing is guessed
//! from time.

/// What one transfer-function frame says about its average.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Average {
    /// How full the average is, 0–1 (not finite: the frame states none).
    pub filled: f32,
    /// Some frequencies are still filling.
    pub settling: bool,
    /// A fault refuses blocks, so the average does not grow.
    pub refused: bool,
    /// Computed under the measurement's current configuration and delay.
    pub current: bool,
    /// No new frame for a while, or deltas lost since: the daemon's frames stopped.
    pub stale: bool,
    /// An ambiguous arrival waits for the operator's pick, so tracking is paused.
    pub awaiting_pick: bool,
    /// Part of it is averaged from before a pause of the signal.
    pub old_part: bool,
}

/// The word a settled average reads.
pub const SETTLED: &str = "settled";

impl Average {
    /// The frame is evidence of the average now: live, of the current configuration, with
    /// a fill figure.
    pub fn known(self) -> bool {
        self.filled.is_finite() && !self.stale && self.current
    }

    /// The average is full and nothing holds it: settled.
    pub fn full(self) -> bool {
        self.known()
            && self.filled >= 1.0
            && !self.settling
            && !self.refused
            && !self.awaiting_pick
            && !self.old_part
    }

    /// What keeps the average from counting as full, besides its fill.
    pub fn hold(self) -> Option<&'static str> {
        if self.stale {
            Some("the daemon's frames stopped")
        } else if !self.filled.is_finite() {
            Some("the frame states no fill")
        } else if !self.current {
            Some("computed under an older configuration")
        } else if self.refused {
            Some("a fault refuses its blocks")
        } else if self.awaiting_pick {
            Some("an ambiguous arrival waits for a pick (ac2 delay)")
        } else if self.filled >= 1.0 && self.settling {
            Some("low frequencies still settling")
        } else if self.old_part {
            Some("part of it is from before a pause")
        } else {
            None
        }
    }

    /// `62 % full`, `full`; `None` when the frame is no evidence.
    pub fn figure(self) -> Option<String> {
        if !self.known() {
            None
        } else if self.filled >= 1.0 {
            Some("full".to_owned())
        } else {
            percent(self.filled).map(|p| format!("{p} % full"))
        }
    }

    /// The state a row or title says: [`SETTLED`], `average 62 % full`, `average full (low
    /// frequencies still settling)`; `None` when the frame is no evidence of the average
    /// now (stale, or of an older configuration), so nothing is claimed.
    pub fn state(self) -> Option<String> {
        if self.full() {
            return Some(SETTLED.to_owned());
        }
        let fig = self.figure()?;
        let why = self.hold().map(|w| format!(" ({w})")).unwrap_or_default();
        Some(format!("average {fig}{why}"))
    }
}

/// A fill below 1 in whole percent. Floored and kept below 100: only a frame that counts
/// as full reads full.
pub fn percent(f: f32) -> Option<u32> {
    f.is_finite()
        .then(|| ((f.clamp(0.0, 1.0) * 100.0).floor() as u32).min(99))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn avg(filled: f32) -> Average {
        Average {
            filled,
            settling: false,
            refused: false,
            current: true,
            stale: false,
            awaiting_pick: false,
            old_part: false,
        }
    }

    #[test]
    fn averaging_then_settled() {
        assert_eq!(avg(0.625).state().as_deref(), Some("average 62 % full"));
        assert_eq!(avg(0.999).state().as_deref(), Some("average 99 % full"));
        assert_eq!(avg(1.0).state().as_deref(), Some(SETTLED));
        let settling = Average {
            settling: true,
            ..avg(1.0)
        };
        assert_eq!(
            settling.state().as_deref(),
            Some("average full (low frequencies still settling)")
        );
        let renewing = Average {
            old_part: true,
            ..avg(1.0)
        };
        assert!(!renewing.full());
        assert_eq!(
            renewing.state().as_deref(),
            Some("average full (part of it is from before a pause)")
        );
        let refused = Average {
            refused: true,
            ..avg(0.5)
        };
        assert_eq!(
            refused.state().as_deref(),
            Some("average 50 % full (a fault refuses its blocks)")
        );
        let stale = Average {
            stale: true,
            ..avg(1.0)
        };
        assert_eq!(stale.state(), None, "no evidence: nothing claimed");
        let old = Average {
            current: false,
            ..avg(1.0)
        };
        assert_eq!(old.state(), None);
    }
}
