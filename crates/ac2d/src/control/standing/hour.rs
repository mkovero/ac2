//! A relation's standing evidence over an hour, as one log line.
//!
//! A minute closes every minute per paired rig for as long as the daemon runs, and the judge
//! flips between agreement and measuring whenever a rig's own line swings near the rule. A
//! line for each fills the log of a rig that runs unattended for years on flash storage, and
//! says little one by one: what tells is the hour's range, and the minute at which the judge
//! turned. So the hour is summed here, and only a turn is logged as it happens.

use std::collections::BTreeMap;
use std::time::Duration;

use ac2_proto::model::PeerRelation;
use ac2_proto::units::RigId;

use crate::remote::standing_verdict::{Closed, same_raw};

/// The span one line sums.
const HOUR: Duration = Duration::from_secs(3600);

/// The judge's relations, as counted over the hour.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
struct Judged {
    agree: u32,
    measuring: u32,
    not_locked: u32,
    cant_tell: u32,
    stated: u32,
}

impl Judged {
    fn count(&mut self, raw: &PeerRelation) {
        match raw {
            // The standing judge has no joined stream to call tracked; one read here is
            // agreement by another route.
            PeerRelation::Agree | PeerRelation::Tracked => self.agree += 1,
            PeerRelation::Measuring => self.measuring += 1,
            PeerRelation::NotLocked { .. } => self.not_locked += 1,
            PeerRelation::CantTell { .. } => self.cant_tell += 1,
            // Stated by the operator, not judged: counted apart from every measured verdict.
            PeerRelation::SharedClock => self.stated += 1,
        }
    }

    fn text(&self) -> String {
        let parts: Vec<String> = [
            ("agree", self.agree),
            ("measuring", self.measuring),
            ("not locked", self.not_locked),
            ("cannot tell", self.cant_tell),
            ("shared clock as stated", self.stated),
        ]
        .iter()
        .filter(|(_, n)| *n > 0)
        .map(|(what, n)| format!("{what} {n}"))
        .collect();
        parts.join(", ")
    }
}

/// A rig's own line over the hour: its reading furthest from zero, ppm, and how many of
/// the minutes it was read young in.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Line {
    worst: f64,
    young: u32,
}

/// One relation's minutes and judge changes since `since`.
#[derive(Debug, Clone, PartialEq)]
pub(in crate::control) struct HourRow {
    /// When the hour began, as time since the daemon's start; `None` until something counts.
    since: Option<Duration>,
    minutes: u32,
    thin: u32,
    /// Minutes whose cross-rig figure lay beyond the bound they were judged by.
    beyond: u32,
    /// The cross-rig figures' range, ppm.
    cross: Option<(f64, f64)>,
    /// The range of the bounds the minutes were judged by, ppm.
    bound: Option<(f64, f64)>,
    lines: BTreeMap<RigId, Line>,
    unclassed: u32,
    judged: Judged,
    /// Changes of the judge's relation before the hold, logged one by one or not.
    changes: u32,
    /// The judge's relation at the last minute closed, kept across hours: a minute judged
    /// otherwise is a turn.
    last: Option<PeerRelation>,
}

impl HourRow {
    pub(in crate::control) fn new() -> Self {
        Self {
            since: None,
            minutes: 0,
            thin: 0,
            beyond: 0,
            cross: None,
            bound: None,
            lines: BTreeMap::new(),
            unclassed: 0,
            judged: Judged::default(),
            changes: 0,
            last: None,
        }
    }

    /// Counts a minute as it closed at `now`. `true`: the judge read it otherwise than the
    /// minute before, so it is worth its own line.
    pub(in crate::control) fn minute(&mut self, c: &Closed, now: Duration) -> bool {
        self.since.get_or_insert(now);
        self.minutes += 1;
        match c.cross {
            Some(p) => {
                self.cross = Some(widened(self.cross, p));
                if p.abs() > c.bound {
                    self.beyond += 1;
                }
            }
            None => self.thin += 1,
        }
        self.bound = Some(widened(self.bound, c.bound));
        for l in &c.lines {
            let line = self.lines.entry(l.rig).or_insert(Line {
                worst: l.ppm,
                young: 0,
            });
            if l.ppm.abs() > line.worst.abs() {
                line.worst = l.ppm;
            }
            line.young += u32::from(l.young);
        }
        self.unclassed += u32::from(!c.classed);
        self.judged.count(&c.raw);
        let turned = self.last.as_ref().is_some_and(|b| !same_raw(b, &c.raw));
        self.last = Some(c.raw);
        turned
    }

    /// Counts `n` changes of the judge's relation before the hold at `now`.
    pub(in crate::control) fn changed(&mut self, n: u32, now: Duration) {
        self.since.get_or_insert(now);
        self.changes += n;
    }

    /// The hour's line once it is over at `now`, and the next hour begun. `None` while the
    /// hour runs, and for an hour in which nothing counted.
    pub(in crate::control) fn take(&mut self, now: Duration) -> Option<String> {
        let since = self.since?;
        if now.saturating_sub(since) < HOUR {
            return None;
        }
        let text = self.text();
        let last = self.last.take();
        *self = Self::new();
        self.last = last;
        Some(text)
    }

    fn text(&self) -> String {
        let range = |r: Option<(f64, f64)>, sign: &str| match r {
            Some((lo, hi)) if sign.is_empty() => format!("{lo:+.2} … {hi:+.2} ppm"),
            Some((lo, hi)) if lo == hi => format!("{sign}{lo:.2} ppm"),
            Some((lo, hi)) => format!("{sign}{lo:.2} … {sign}{hi:.2} ppm"),
            None => "none".into(),
        };
        let lines: Vec<String> = self
            .lines
            .iter()
            .map(|(rig, l)| {
                let young = if l.young > 0 {
                    format!(" (young in {})", l.young)
                } else {
                    String::new()
                };
                format!("rig {rig} {:+.2} ppm{young}", l.worst)
            })
            .collect();
        let lines = if lines.is_empty() {
            "none".into()
        } else {
            lines.join(", ")
        };
        let judged = if self.minutes == 0 {
            String::new()
        } else {
            format!(", judged {}", self.judged.text())
        };
        // Counts of nothing are left out: an hour in agreement is the common line, and it
        // is read for what stands out.
        let mut counts = String::new();
        for (n, what) in [
            (self.thin, "too thin to fit"),
            (self.beyond, "beyond its bound"),
            (self.unclassed, "not classed"),
        ] {
            if n > 0 {
                counts.push_str(&format!(", {n} {what}"));
            }
        }
        let changes = if self.changes > 0 {
            format!(
                "; the judge before the hold changed {} time(s)",
                self.changes
            )
        } else {
            String::new()
        };
        format!(
            "{} minute(s) closed at {} (bounds {}){counts}; worst own lines \
             {lines}{judged}{changes}",
            self.minutes,
            range(self.cross, ""),
            range(self.bound, "±"),
        )
    }
}

/// `range` widened to hold `v`.
fn widened(range: Option<(f64, f64)>, v: f64) -> (f64, f64) {
    range.map_or((v, v), |(lo, hi)| (lo.min(v), hi.max(v)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote::standing_verdict::Reading;
    use ac2_proto::model::NotLockedReason;
    use ac2_proto::units::Seconds;

    fn closed(cross: Option<f64>, bound: f64, own: f64, raw: PeerRelation) -> Closed {
        Closed {
            cross,
            bound,
            lines: vec![Reading {
                rig: RigId(7),
                ppm: own,
                young: false,
            }],
            classed: true,
            raw,
        }
    }

    fn apart(ppm: f64) -> PeerRelation {
        PeerRelation::NotLocked {
            reason: NotLockedReason::CrossRate {
                ppm,
                over: Seconds(600.0),
            },
        }
    }

    #[test]
    fn an_hour_of_minutes_is_one_line_with_their_range() {
        let mut row = HourRow::new();
        let s = Duration::from_secs;
        assert!(!row.minute(&closed(Some(-0.8), 2.0, 0.3, PeerRelation::Agree), s(60)));
        assert!(!row.minute(&closed(Some(0.5), 11.38, -1.9, PeerRelation::Agree), s(120)));
        assert!(!row.minute(&closed(None, 2.0, 0.1, PeerRelation::Agree), s(180)));
        row.changed(3, s(200));
        assert_eq!(row.take(s(3659)), None);
        let text = row.take(s(3660)).expect("the hour is over");
        assert_eq!(
            text,
            "3 minute(s) closed at -0.80 … +0.50 ppm (bounds ±2.00 … ±11.38 ppm), 1 too thin \
             to fit; worst own lines rig 0000000000000007 -1.90 ppm, judged agree 3; the judge \
             before the hold changed 3 time(s)"
        );
        // The next hour begins empty, at its first count.
        assert_eq!(row.take(s(9000)), None);
    }

    #[test]
    fn a_minute_judged_otherwise_than_the_one_before_is_a_turn() {
        let mut row = HourRow::new();
        let s = Duration::from_secs;
        assert!(!row.minute(&closed(Some(7.8), 2.0, 0.1, apart(7.8)), s(60)));
        // The same reason at another figure is no turn: a steady offset logs once.
        assert!(!row.minute(&closed(Some(8.1), 2.0, 0.1, apart(8.1)), s(120)));
        assert!(row.minute(&closed(Some(0.2), 2.0, 0.1, PeerRelation::Agree), s(180)));
        // The turn is told across the hour's edge too.
        let text = row.take(s(3700)).expect("the hour is over");
        assert!(text.contains("2 beyond its bound"), "{text}");
        assert!(text.contains("judged agree 1, not locked 2"), "{text}");
        assert!(row.minute(&closed(Some(7.9), 2.0, 0.1, apart(7.9)), s(3720)));
    }

    #[test]
    fn an_hour_with_nothing_counted_has_no_line() {
        let mut row = HourRow::new();
        assert_eq!(row.take(Duration::from_secs(100_000)), None);
    }
}
