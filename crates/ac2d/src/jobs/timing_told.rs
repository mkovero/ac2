//! What the loopback monitor's Lost event tells the log. The tracker leaves Lost whenever
//! the stimulus on the loopback output pauses and reaches it again a second after the
//! stimulus resumes: with a loopback that has never returned anything (not cabled, a wrong
//! channel) that is a fresh Lost at every resumption without anything having changed for
//! the operator, so that case is told once per stream.

use ac2_proto::model::LoopbackRoute;

/// One line for the log, at warning level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Told {
    /// Nothing has come back since the stream opened.
    NothingReturns,
    /// A lock was lost.
    TimingLost,
}

impl Told {
    /// The text of the line, naming the route one-based as the operator typed it.
    pub(crate) fn line(&self, route: LoopbackRoute) -> String {
        match self {
            Told::NothingReturns => format!(
                "loopback: nothing returns on input {} from output {} since the stream opened \
                 (is it cabled?)",
                route.input + 1,
                route.output + 1
            ),
            Told::TimingLost => "loopback timing lost".into(),
        }
    }
}

/// The loopback's state for one stream (one timing job).
#[derive(Debug, Default)]
pub(crate) struct LoopbackTold {
    /// Locked at least once since the stream opened.
    locked: bool,
    nothing_told: bool,
}

impl LoopbackTold {
    pub(crate) fn locked(&mut self) {
        self.locked = true;
    }

    /// The line a Lost event logs, if any.
    pub(crate) fn lost(&mut self) -> Option<Told> {
        if self.locked {
            return Some(Told::TimingLost);
        }
        if self.nothing_told {
            return None;
        }
        self.nothing_told = true;
        Some(Told::NothingReturns)
    }
}

#[cfg(test)]
#[path = "timing_told_tests.rs"]
mod tests;
