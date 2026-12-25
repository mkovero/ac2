//! The audio of a run (a sweep, a dynamics run, a level-steps run) as one unbroken take:
//! the columns its job reads, and what breaks it. A gap in the sample counter, an xrun or
//! overflow flag, the stream's own stamps moving against its count, or a remote input's
//! sample missing or moved ends the run: what is measured across it would be wrong, never
//! missing.

use super::broken_at;
use crate::fanout::Block;

/// The columns a run's job reads.
pub(crate) struct Take {
    pub(crate) reference: usize,
    /// One per recorded input, in the order asked.
    pub(crate) recorded: Vec<usize>,
    /// Those that carry another rig's audio, with their names.
    pub(crate) remote: Vec<(usize, String)>,
    /// Whether they are the joined feed's.
    pub(crate) joined: bool,
    /// The first sample of the take: 0 takes from the first block on.
    pub(crate) from: u64,
    /// Where the last block ended.
    pub(crate) end: Option<u64>,
}

impl Take {
    pub(crate) fn new(reference: usize, recorded: Vec<usize>) -> Self {
        Self {
            reference,
            recorded,
            remote: Vec::new(),
            joined: false,
            from: 0,
            end: None,
        }
    }

    /// Whether `b`, the next block, holds audio of the take; `Err` when it breaks it, saying
    /// how (`during`: while what) and to do it `again`.
    pub(crate) fn follows(&mut self, b: &Block, during: &str, again: &str) -> Result<bool, String> {
        if let Some(e) = self.end
            && (b.start_sample != e || b.flags.breaks_continuity())
        {
            return Err(format!("{}; {again}", broken_at(b, e, during)));
        }
        self.end = Some(b.end_sample());
        if b.end_sample() <= self.from {
            return Ok(false);
        }
        match self.remote.iter().find(|(c, _)| b.marks.breaks(*c)) {
            Some((_, name)) => Err(format!(
                "remote input {name}: audio was lost {during}; {again}"
            )),
            None => Ok(true),
        }
    }
}
