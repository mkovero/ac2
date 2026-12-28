//! Which of a stage's averages still holds audio from before a pause.
//!
//! While protection rejects blocks (the reference is silent) the averages stand still, and
//! once blocks come again they replace the old ones only one by one. A FIFO of `n` blocks
//! holds none from before the pause after `n` new ones. An exponential average never quite
//! loses them; after three time constants, the count it is called full at
//! ([`super::StageAveraging::full_blocks`]), they weigh e⁻³.

use super::{ColumnSource, Mtw};

/// A stage's average that holds audio older than the bound: from when, and how many blocks
/// have come since.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Old {
    newest: u64,
    blocks_since: u64,
}

/// One stage's record. Input sample indices throughout.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Hold {
    /// One past the newest input sample of the newest averaged block.
    newest: Option<u64>,
    old: Option<Old>,
}

impl Hold {
    /// A block ending at `end` entered an average that is full after `full` blocks.
    pub(super) fn block(&mut self, end: u64, bound: u64, full: f64) {
        self.at(end, bound);
        self.newest = Some(end);
        if let Some(old) = &mut self.old {
            old.blocks_since += 1;
            if old.blocks_since as f64 >= full {
                self.old = None;
            }
        }
    }

    /// The input has reached sample `now`. A second pause before the first is averaged out
    /// starts the count over: the blocks between the two are old as well by then.
    pub(super) fn at(&mut self, now: u64, bound: u64) {
        if let Some(newest) = self.newest
            && now.saturating_sub(newest) > bound
        {
            self.old = Some(Old {
                newest,
                blocks_since: 0,
            });
        }
    }

    /// The average started over: nothing old is in it.
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    /// The newest sample of the old audio, while the average holds any.
    pub(super) fn old(&self) -> Option<u64> {
        self.old.map(|o| o.newest)
    }
}

/// A run of columns whose value holds audio from before a pause.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StaleSpan {
    /// Lower edge of its first column, Hz.
    pub lo_hz: f64,
    /// Upper edge of its last column, Hz.
    pub hi_hz: f64,
    /// One past the newest input sample from before the pause.
    pub newest: u64,
}

impl Mtw {
    /// Call an average stale once it has stood still for more than `samples` of input.
    /// Never, until this is set.
    pub fn set_stale_after(&mut self, samples: u64) {
        self.stale_after = samples;
    }

    /// The columns whose averages hold audio from before a pause longer than
    /// [`Mtw::set_stale_after`], as runs of one age, upwards in frequency. A column blended
    /// from two stages is as old as the older of them.
    pub fn stale(&self) -> Vec<StaleSpan> {
        let mut spans: Vec<StaleSpan> = Vec::new();
        if self.stages.iter().all(|s| s.hold.old().is_none()) {
            return spans;
        }
        let old = |stage: usize| self.stages[stage].hold.old();
        // Whether the previous column that has a source belongs to the last span: a column
        // no bin falls in has no value and does not end a run.
        let mut open = false;
        for (i, src) in self.plan.iter().enumerate() {
            let newest = match src {
                ColumnSource::None => continue,
                ColumnSource::Stage(b) => old(b.stage),
                ColumnSource::Blend { deep, shallow, .. } => [old(deep.stage), old(shallow.stage)]
                    .into_iter()
                    .flatten()
                    .min(),
            };
            let Some(newest) = newest else {
                open = false;
                continue;
            };
            let (lo_hz, hi_hz) = self.config.grid.edges(i);
            match spans.last_mut() {
                Some(s) if open && s.newest == newest => s.hi_hz = hi_hz,
                _ => spans.push(StaleSpan {
                    lo_hz,
                    hi_hz,
                    newest,
                }),
            }
            open = true;
        }
        spans
    }

    /// The newest input sample from before a pause that any stage's average still holds the
    /// audio of: for an engine read whole and not by column.
    pub fn stale_newest(&self) -> Option<u64> {
        self.stages.iter().filter_map(|s| s.hold.old()).min()
    }
}
