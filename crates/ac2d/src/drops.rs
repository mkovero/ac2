//! Log lines for dropped frames, as counts: a job sends tens of frames a second on each
//! topic, and a fault that drops one usually drops them all, so a line each would flood the
//! log. The first is told at once, the ones after it at most once per [`EVERY`].

use std::fmt::Display;
use std::time::{Duration, Instant};

use ac2_proto::Topic;

use crate::outbox::Unsent;

/// No more than one line this often, per cause and job.
const EVERY: Duration = Duration::from_secs(10);

/// Why a frame was dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cause {
    NotEncodable,
    /// The I/O thread's frame queue had no room.
    QueueFull,
}

/// Frames dropped for one cause. What is untold when it goes is logged then, so the lines
/// add up to every drop.
#[derive(Debug)]
pub(crate) struct Drops {
    cause: Cause,
    /// Dropped since the last line, by topic.
    untold: Vec<(Topic, u64)>,
    /// What the newest drop said.
    why: String,
    told_at: Option<Instant>,
}

impl Drops {
    pub(crate) fn new(cause: Cause) -> Self {
        Self {
            cause,
            untold: Vec::new(),
            why: String::new(),
            told_at: None,
        }
    }

    /// Counts one dropped frame of `topic` and logs the count if a line is due.
    pub(crate) fn dropped(&mut self, now: Instant, topic: Topic, why: &dyn Display) {
        self.count(topic, why);
        self.tell_due(now);
    }

    /// Logs the drops not told yet, once their line is due.
    pub(crate) fn tell_due(&mut self, now: Instant) {
        if let Some(line) = self.due(now) {
            self.log(&line);
        }
    }

    #[cfg(test)]
    pub(crate) fn untold(&self) -> u64 {
        self.untold.iter().map(|(_, n)| n).sum()
    }

    fn count(&mut self, topic: Topic, why: &dyn Display) {
        match self.untold.iter_mut().find(|(t, _)| *t == topic) {
            Some((_, n)) => *n += 1,
            None => self.untold.push((topic, 1)),
        }
        self.why = why.to_string();
    }

    fn due(&mut self, now: Instant) -> Option<String> {
        if self.untold.is_empty() || self.told_at.is_some_and(|t| now.duration_since(t) < EVERY) {
            return None;
        }
        self.told_at = Some(now);
        self.line()
    }

    /// The untold drops as one line, which tells them.
    fn line(&mut self) -> Option<String> {
        if self.untold.is_empty() {
            return None;
        }
        let topics: Vec<String> = self
            .untold
            .drain(..)
            .map(|(t, n)| format!("{t} {n}"))
            .collect();
        Some(format!(
            "frames dropped since the last such line: {} ({})",
            topics.join(", "),
            self.why
        ))
    }

    fn log(&self, line: &str) {
        match self.cause {
            Cause::NotEncodable => tracing::error!("{line}"),
            Cause::QueueFull => tracing::warn!("{line}"),
        }
    }
}

impl Drop for Drops {
    fn drop(&mut self) {
        if let Some(line) = self.line() {
            self.log(&line);
        }
    }
}

/// The frames one job drops on its way to the I/O thread.
#[derive(Debug)]
pub(crate) struct FrameDrops {
    unencodable: Drops,
    unqueued: Drops,
}

impl Default for FrameDrops {
    fn default() -> Self {
        Self {
            unencodable: Drops::new(Cause::NotEncodable),
            unqueued: Drops::new(Cause::QueueFull),
        }
    }
}

impl FrameDrops {
    /// Takes what became of a frame of `topic`.
    pub(crate) fn observe(&mut self, now: Instant, topic: Topic, sent: &Result<(), Unsent>) {
        match sent {
            Err(Unsent::NotEncodable(e)) => self.unencodable.count(topic, e),
            Err(Unsent::Full) => self
                .unqueued
                .count(topic, &"the I/O thread's queue is full"),
            Ok(()) | Err(Unsent::Closed) => {}
        }
        self.unencodable.tell_due(now);
        self.unqueued.tell_due(now);
    }

    /// Dropped for a full queue and not told yet.
    #[cfg(test)]
    pub(crate) fn unqueued(&self) -> u64 {
        self.unqueued.untold()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ac2_proto::topic::Stream;
    use ac2_proto::units::MeasId;

    fn topic(meas: u32) -> Topic {
        Topic::Data {
            meas: MeasId(meas),
            stream: Stream::Tf,
        }
    }

    #[test]
    fn a_flood_is_a_line_per_interval_and_the_lines_count_every_drop() {
        let t0 = Instant::now();
        let mut d = Drops::new(Cause::NotEncodable);
        d.count(topic(1), &"too long");
        let first = d.due(t0).unwrap_or_default();
        assert!(first.contains("d/1/tf 1 (too long)"), "{first}");
        for i in 1..=300 {
            d.count(topic(1 + i % 3 / 2), &"too long");
            assert_eq!(d.due(t0 + Duration::from_millis(u64::from(i))), None);
        }
        // Told once the interval has passed, with or without another drop.
        let line = d.due(t0 + EVERY).unwrap_or_default();
        assert!(line.contains("d/1/tf 200, d/2/tf 100"), "{line}");
        assert_eq!(d.due(t0 + 3 * EVERY), None);
        // What is left when the job ends is told then.
        d.count(topic(2), &"too long");
        assert!(d.line().unwrap_or_default().contains("d/2/tf 1"));
        assert_eq!(d.line(), None);
    }
}
