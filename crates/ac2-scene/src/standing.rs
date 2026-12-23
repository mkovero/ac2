//! The clocks between this rig and each paired rig as its always-on levels show them
//! (`State.remote.standing`), in the words the lines between rigs use; never more than the
//! evidence: rates within the 2 ppm rule read *clocks agree*, never *locked*.

use ac2_proto::model::{
    CrossRule, PeerRelation, RemoteLink, RemoteState, StampSpread, StandingRig, StrictReason,
    WindowBound,
};
use ac2_proto::units::WallNs;

use crate::between_rigs::relation_text;
use crate::format;

/// The levels' verdict in a few words, wherever a line names it (a rig's line on the
/// Connection page, `ac2 status`, the tree's clock tag hover): [`relation_short`]'s words,
/// and while still measuring how long at most until a verdict where the report tells it:
/// *measuring clocks… at most 7 min*.
///
/// [`relation_short`]: crate::between_rigs::relation_short
pub fn state_words(s: &StandingRig, now: Option<WallNs>) -> String {
    let words = crate::between_rigs::relation_short(&s.name, &s.clock.relation);
    match (s.clock.relation, time_left(s, now)) {
        (PeerRelation::Measuring, Some(left)) => format!("{words} at most {}", left_text(left)),
        _ => words,
    }
}

/// The ten-minute window of the levels' rule, s: the window's span is on the wire only once
/// it counts, and it is ten minutes by the rule's own definition ([`CrossRule`]).
const SLOW_WINDOW_S: u64 = 600;

/// How long at most until levels still measured reach a verdict, s, where the report
/// bounds it; `None` where it does not, never a figure that could fall short. A count
/// ends at its needed minutes at the latest (two minutes below the entry bound end it
/// sooner). Else the unwidened rule holds until the ten-minute window spans ten minutes of
/// marks: `marks_since` is when the marks counted now began, which both strict reasons
/// restart from. Past that span with the rule still strict, the report says no more; nor
/// while the ten-minute window holds the relation (`slow_held`): it then waits for a whole
/// window read within, which the marks' age does not bound.
pub fn time_left(s: &StandingRig, now: Option<WallNs>) -> Option<u64> {
    if s.rule.is_some_and(|x| x.slow_held.is_some()) {
        return None;
    }
    if let Some(c) = s.counting {
        return (c.needed > c.counted).then(|| u64::from(c.needed - c.counted) * 60);
    }
    s.rule.and_then(|x| x.strict)?;
    let (since, now) = (s.marks_since?, now?);
    let age = now.0.checked_sub(since.0)? / 1_000_000_000;
    (age < SLOW_WINDOW_S).then(|| SLOW_WINDOW_S - age)
}

/// A time left in whole minutes where it is one, else to the second: *7 min*, *6 min 40 s*.
fn left_text(s: u64) -> String {
    if s >= 60 && s.is_multiple_of(60) {
        format!("{} min", s / 60)
    } else {
        whole_seconds(s)
    }
}

/// What a standing relation rests on, where a reader could take it for the audio-fed one.
pub const FROM_LEVELS: &str = "from the rigs' level frames";

/// The relation in short with what it is measured from: the line a hover adds beside the
/// pairing, *clocks agree (+0.12 ppm over 60 s) · from the rigs' level frames*. The count
/// and the marks' age are the details' ([`count`], [`marks`]).
pub fn evidence_line(r: &RemoteState, s: &StandingRig) -> String {
    evidence_line_at(r, s, "this rig")
}

/// [`evidence_line`] where the reporting rig has a name of its own beside others (the
/// app's tree): the line a tree tip adds beside a stream's verdict or the other daemon's.
pub fn evidence_line_at(r: &RemoteState, s: &StandingRig, here: &str) -> String {
    let rel = relation_text(r, &s.name, &s.clock).replace("this rig", here);
    let fig = match (&s.clock.relation, s.clock.ppm.zip(s.clock.span)) {
        // A statement rests on no figure; a not-locked verdict states its own.
        (PeerRelation::NotLocked { .. } | PeerRelation::SharedClock, _) | (_, None) => {
            String::new()
        }
        (_, Some((p, span))) => format!(
            " ({} ppm over {} s)",
            format::signed(p, 2),
            format::fixed(span.0, 0)
        ),
    };
    format!("{rel}{fig} · {FROM_LEVELS}")
}

/// Rig `who`'s sample clock against rig `against`'s: *ketunkolo runs +0.12 ppm against
/// pupu over 60 s*. Levels resolve a fit to hundredths; the wire figure is the paired rig's
/// clock against the reporting one, positive when fast.
pub fn figure_text(who: &str, against: &str, ppm: f64, span_s: f64) -> String {
    format!(
        "{who} runs {} ppm against {against} over {} s",
        format::signed(ppm, 2),
        format::fixed(span_s, 0)
    )
}

/// The verdict's figure as [`figure_text`] says it, the paired rig `who` against the
/// reporting rig `against`; none for a not-locked verdict, which states its own (a second
/// figure beside it would be another window's and could disagree), nor for a stated shared
/// clock, which rests on no figure.
pub fn figure(s: &StandingRig, who: &str, against: &str) -> Option<String> {
    if matches!(
        s.clock.relation,
        PeerRelation::NotLocked { .. } | PeerRelation::SharedClock
    ) {
        return None;
    }
    let (p, span) = s.clock.ppm.zip(s.clock.span)?;
    Some(figure_text(who, against, p, span.0))
}

/// Each rig's own clock line is beyond the rule past this, ppm, whatever the cross-rig
/// figure's bound; its margin is [`LINE_ENTER_PPM`].
const LINE_BOUND_PPM: f64 = 2.0;
const LINE_ENTER_PPM: f64 = 1.8;

/// The count toward a not-locked verdict, while one runs, with both ways out of it: a
/// verdict (not locked, or can't tell) at the minutes it needs, or agreement after two
/// minutes in a row below a margin under the count's bounds. A minute is beyond on its
/// cross-rig figure past the count's bound or on either rig's own line past 2 ppm: where the
/// two bounds differ (the rule widened by the marks' spread) both are named.
pub fn count(s: &StandingRig) -> Option<String> {
    let c = s.counting?;
    let ppm = |p: f64| format::fixed(p, 1);
    let (beyond, below) = if c.bound_ppm == LINE_BOUND_PPM && c.enter_ppm == LINE_ENTER_PPM {
        (format!("{} ppm", ppm(c.bound_ppm)), ppm(c.enter_ppm))
    } else {
        (
            format!(
                "{} ppm across or {} own",
                ppm(c.bound_ppm),
                ppm(LINE_BOUND_PPM)
            ),
            format!("{} across, {} own", ppm(c.enter_ppm), ppm(LINE_ENTER_PPM)),
        )
    };
    let tail = format!("a verdict at {}, agree after 2 min below {below}", c.needed);
    Some(if c.beyond == c.counted {
        format!("beyond {beyond} for {} min running · {tail}", c.beyond)
    } else {
        format!(
            "beyond {beyond} in {} of {} min · {tail}",
            c.beyond, c.counted
        )
    })
}

/// The cross-rate rule the marks are judged by now: *rule ±6.6 ppm over 40 s, ±4.4 ppm over
/// 60 s, ±2.0 ppm over 10 min · marks scatter ±38 µs*; while the unwidened rule is in force,
/// why; while the ten-minute window holds the relation not locked, since when, read at the
/// reporting daemon's wall time `now` (`None`: the hold without its age).
pub fn rule(r: &CrossRule, now: Option<WallNs>) -> String {
    let windows: Vec<String> = [Some(r.short), Some(r.long), r.slow]
        .into_iter()
        .flatten()
        .map(window_text)
        .collect();
    let mut parts = vec![format!("rule {}", windows.join(", "))];
    parts.extend(r.strict.map(|s| {
        match s {
            StrictReason::SlowFilling => "plain rule until ten minutes of marks",
            StrictReason::AfterCantTell => {
                "plain rule for ten minutes after the clocks could not be read"
            }
        }
        .to_owned()
    }));
    parts.extend(r.slow_held.map(|since| slow_held_text(r.slow, since, now)));
    parts.push(spread_text("marks", r.spread));
    parts.join(" · ")
}

/// The ten-minute window holding the relation not locked: *10 min window read beyond ±2.0
/// ppm: not locked held for 3 min 20 s, until it reads within for a whole window*, the
/// window's span and bound as the rule states them. With no such window in the rule the
/// hold is said without figures, which would be invented. The age only where the daemon's
/// time `now` is known and not before the hold began (two clocks' readings, which a step
/// can put out of order).
fn slow_held_text(slow: Option<WindowBound>, since: WallNs, now: Option<WallNs>) -> String {
    let held = now
        .filter(|n| n.0 >= since.0)
        .map_or_else(String::new, |n| {
            format!(" for {}", whole_seconds((n.0 - since.0) / 1_000_000_000))
        });
    let tail = format!("not locked held{held}, until it reads within for a whole window");
    match slow {
        Some(w) => format!(
            "{} window read beyond ±{} ppm: {tail}",
            span_text(w.span.0),
            format::fixed(w.bound_ppm, 1)
        ),
        None => format!("the ten-minute window read beyond its bound: {tail}"),
    }
}

/// *±4.4 ppm over 60 s*, *±2.0 ppm over 10 min*.
fn window_text(w: WindowBound) -> String {
    format!(
        "±{} ppm over {}",
        format::fixed(w.bound_ppm, 1),
        span_text(w.span.0)
    )
}

/// A window's span: *60 s*, *10 min*.
fn span_text(span: f64) -> String {
    if span >= 120.0 && span % 60.0 == 0.0 {
        format!("{} min", format::fixed(span / 60.0, 0))
    } else {
        format!("{} s", format::fixed(span, 0))
    }
}

/// How far `subject` scatters about its line, in the words every stamp line uses: *marks
/// scatter ±38 µs*; an empty subject where the line's own prefix names it (*capture stamps:
/// scatter ±38 µs*). A spread not yet measured, or held at the ceiling because the stamps
/// scatter past what latency scatter reaches, says so beside the figure taken, which is
/// what a move or a step is told against.
pub fn spread_text(subject: &str, s: StampSpread) -> String {
    let head = if subject.is_empty() {
        "scatter".to_owned()
    } else {
        format!("{subject} scatter")
    };
    match s {
        StampSpread::NotMeasured { taken } => {
            format!("{head} not measured yet, taken as ±{}", stamp_time(taken.0))
        }
        StampSpread::Measured { spread } => format!("{head} ±{}", stamp_time(spread.0)),
        StampSpread::AtCeiling { held, scatter } => format!(
            "{head} ±{}, past the ceiling: taken as ±{}",
            stamp_time(scatter.0),
            stamp_time(held.0)
        ),
    }
}

/// A stamp figure (a spread, a bound, a lag, all stated to the microsecond) in whole µs:
/// *38 µs*, *1250 µs*. One unit for all of them, so a bound reads against the spread it
/// is figured from.
pub fn stamp_time(s: f64) -> String {
    format!("{} µs", format::fixed(s.abs() * 1e6, 0))
}

/// How long marks have come, at the reporting daemon's wall time `now`.
pub fn marks(s: &StandingRig, now: WallNs) -> Option<String> {
    let since = s.marks_since?;
    let secs = now.0.saturating_sub(since.0) / 1_000_000_000;
    Some(format!("marks for {}", whole_seconds(secs)))
}

/// A time in whole seconds: *12 s*, *5 min 12 s*, *2 h 05 min*.
fn whole_seconds(s: u64) -> String {
    if s < 60 {
        format!("{s} s")
    } else {
        format::duration(s as f64)
    }
}

/// A link's state in a word or two, for a line with no room for a sentence: *unreachable*,
/// *not admitted*.
pub fn link_short(link: &RemoteLink) -> String {
    match link {
        RemoteLink::Up => "up".into(),
        RemoteLink::NotPaired => "not paired".into(),
        RemoteLink::NoServerKey => "no server key".into(),
        RemoteLink::Connecting => "connecting".into(),
        RemoteLink::NetworkOff => "its network is off".into(),
        RemoteLink::Unreachable { .. } => "unreachable".into(),
        RemoteLink::NotAdmitted => "not admitted".into(),
        RemoteLink::KeyChanged => "key changed".into(),
        RemoteLink::OtherRig { found } => format!("another rig answers ({found})"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ac2_proto::model::{
        CantTellReason, MinuteCount, NotLockedReason, PeerClock, StandingStream,
    };
    use ac2_proto::units::{RigId, Seconds};

    fn rig(link: RemoteLink, relation: PeerRelation, ppm: Option<f64>) -> RemoteState {
        RemoteState {
            standing: vec![StandingRig {
                rig: RigId(2),
                name: "ketunkolo".into(),
                link: link.clone(),
                stream: (link == RemoteLink::Up).then(|| StandingStream {
                    sample_rate_hz: 96_000,
                    channels: vec![0, 1, 4],
                }),
                clock: PeerClock {
                    relation,
                    ppm,
                    span: ppm.map(|_| Seconds(59.96)),
                    last_change: None,
                    tracking: None,
                },
                marks_since: ppm.map(|_| WallNs(NOW - 312_400_000_000)),
                counting: None,
                rule: None,
            }],
            ..RemoteState::default()
        }
    }

    const NOW: u64 = 1_790_000_000_000_000_000;

    /// A standing relation as a rig's details say it, the parts joined: the verdict, the
    /// figure, the count, the marks' age and the rule.
    fn one(r: &RemoteState) -> String {
        let s = &r.standing[0];
        let mut parts = vec![relation_text(r, &s.name, &s.clock)];
        parts.extend(figure(s, &s.name, "this rig"));
        parts.extend(count(s));
        parts.extend(marks(s, WallNs(NOW)));
        parts.extend(s.rule.as_ref().map(|x| rule(x, Some(WallNs(NOW)))));
        parts.join(" · ")
    }

    /// The tree's tip names the reporting rig where the details say *this rig*.
    #[test]
    fn the_evidence_line_names_the_reporting_rig() {
        let r = rig(
            RemoteLink::Up,
            PeerRelation::NotLocked {
                reason: NotLockedReason::CrossRate {
                    ppm: 3.9,
                    over: Seconds(600.0),
                },
            },
            Some(3.9),
        );
        let s = &r.standing[0];
        let here = evidence_line(&r, s);
        assert!(here.contains("against this rig"), "{here}");
        let named = evidence_line_at(&r, s, "pupu");
        assert_eq!(named, here.replace("this rig", "pupu"));
        assert!(!named.contains("this rig"), "{named}");
    }

    #[test]
    fn each_verdict_reads_in_the_words_between_rigs() {
        let up = RemoteLink::Up;
        assert_eq!(
            one(&rig(up.clone(), PeerRelation::Agree, Some(0.12))),
            "clocks agree · ketunkolo runs +0.12 ppm against this rig \
             over 60 s · marks for 5 min 12 s"
        );
        assert_eq!(
            one(&rig(up.clone(), PeerRelation::Measuring, None)),
            "measuring clocks…"
        );
        let mut counting = rig(up.clone(), PeerRelation::Measuring, Some(2.71));
        counting.standing[0].counting = Some(MinuteCount {
            beyond: 4,
            counted: 4,
            needed: 10,
            bound_ppm: 2.0,
            enter_ppm: 1.8,
        });
        assert_eq!(
            one(&counting),
            "measuring clocks… · ketunkolo runs +2.71 ppm against this \
             rig over 60 s · beyond 2.0 ppm for 4 min running · a verdict at 10, agree after 2 \
             min below 1.8 · marks for 5 min 12 s"
        );
        counting.standing[0].counting = Some(MinuteCount {
            beyond: 2,
            counted: 3,
            needed: 10,
            bound_ppm: 2.0,
            enter_ppm: 1.8,
        });
        counting.standing[0].marks_since = Some(WallNs(NOW - 12_400_000_000));
        assert_eq!(
            one(&counting),
            "measuring clocks… · ketunkolo runs +2.71 ppm against this \
             rig over 60 s · beyond 2.0 ppm in 2 of 3 min · a verdict at 10, agree after 2 min \
             below 1.8 · marks for 12 s"
        );
        assert_eq!(
            one(&rig(
                up.clone(),
                PeerRelation::NotLocked {
                    reason: NotLockedReason::CrossRate {
                        ppm: 3.12,
                        over: Seconds(60.0)
                    }
                },
                Some(3.12)
            )),
            "CLOCKS NOT LOCKED: ketunkolo runs +3.1 ppm against this \
             rig over 60 s · marks for 5 min 12 s"
        );
        assert_eq!(
            one(&rig(
                up.clone(),
                PeerRelation::CantTell {
                    reason: CantTellReason::NotSteady {
                        low: 0.42,
                        high: 3.13,
                        line: None
                    }
                },
                Some(1.85)
            )),
            "CLOCKS: CAN'T TELL (figure not steady: +0.4 … +3.1 ppm) · \
             ketunkolo runs +1.85 ppm against this rig over 60 s · marks for 5 min 12 s"
        );
        assert_eq!(
            one(&rig(
                up.clone(),
                PeerRelation::CantTell {
                    reason: CantTellReason::NotSteady {
                        low: 0.42,
                        high: 4.0,
                        line: Some(RigId(2))
                    }
                },
                Some(0.21)
            )),
            "CLOCKS: CAN'T TELL (ketunkolo's clock wanders +0.4 … \
             +4.0 ppm) · ketunkolo runs +0.21 ppm against this \
             rig over 60 s · marks for 5 min 12 s"
        );
        assert_eq!(
            one(&rig(
                up.clone(),
                PeerRelation::CantTell {
                    reason: CantTellReason::MarksKeepBreaking
                },
                None
            )),
            "CLOCKS: CAN'T TELL (ketunkolo's timing keeps breaking off)"
        );
        assert_eq!(
            one(&rig(
                up.clone(),
                PeerRelation::NotLocked {
                    reason: NotLockedReason::OtherRate {
                        theirs_hz: 48_000,
                        ours_hz: 96_000
                    }
                },
                None
            )),
            "CLOCKS NOT LOCKED: ketunkolo runs 48 kHz, this rig \
             96 kHz"
        );
        assert_eq!(
            one(&rig(
                up.clone(),
                PeerRelation::CantTell {
                    reason: CantTellReason::NoMarks
                },
                None
            )),
            "CLOCKS: CAN'T TELL (no timing in ketunkolo's levels)"
        );
        assert_eq!(
            one(&rig(
                up.clone(),
                PeerRelation::CantTell {
                    reason: CantTellReason::MarksLate { by: Seconds(0.25) }
                },
                None
            )),
            "CLOCKS: CAN'T TELL (ketunkolo's levels arrive 250 ms \
             late)"
        );
        assert_eq!(
            one(&rig(
                up,
                PeerRelation::CantTell {
                    reason: CantTellReason::NoStream { rig: RigId(1) }
                },
                None
            )),
            "CLOCKS: CAN'T TELL (this rig has no audio stream)"
        );
        assert_eq!(
            one(&rig(
                RemoteLink::Unreachable { since: WallNs(1) },
                PeerRelation::CantTell {
                    reason: CantTellReason::LinkDown
                },
                None
            )),
            "CLOCKS: CAN'T TELL (no replies from ketunkolo)"
        );
    }
    fn widened() -> CrossRule {
        let w = |span: f64, bound_ppm: f64| WindowBound {
            span: Seconds(span),
            bound_ppm,
        };
        CrossRule {
            short: w(40.0, 12.4),
            long: w(60.0, 8.3),
            slow: Some(w(600.0, 2.0)),
            spread: StampSpread::Measured {
                spread: Seconds(100e-6),
            },
            strict: None,
            slow_held: None,
        }
    }

    /// A count judged by a widened bound names it beside the own lines' 2 ppm, and its
    /// margin beside theirs.
    #[test]
    fn a_count_reads_its_own_bounds() {
        let mut r = rig(RemoteLink::Up, PeerRelation::Measuring, Some(9.12));
        r.standing[0].counting = Some(MinuteCount {
            beyond: 1,
            counted: 1,
            needed: 10,
            bound_ppm: 8.3,
            enter_ppm: 7.5,
        });
        assert_eq!(
            count(&r.standing[0]).as_deref(),
            Some(
                "beyond 8.3 ppm across or 2.0 own for 1 min running · a verdict at 10, agree after \
             2 min below 7.5 across, 1.8 own"
            )
        );
    }

    /// The rule in force in each regime: widened while the ten-minute window counts, else
    /// the plain rule and why; the marks' scatter in each of its states.
    #[test]
    fn the_rule_reads_in_each_regime() {
        assert_eq!(
            rule(&widened(), None),
            "rule ±12.4 ppm over 40 s, ±8.3 ppm over 60 s, ±2.0 ppm over 10 min · marks \
             scatter ±100 µs"
        );
        let plain = |strict, spread| CrossRule {
            short: WindowBound {
                span: Seconds(40.0),
                bound_ppm: 3.0,
            },
            long: WindowBound {
                span: Seconds(60.0),
                bound_ppm: 2.0,
            },
            slow: None,
            spread,
            strict: Some(strict),
            slow_held: None,
        };
        assert_eq!(
            rule(
                &plain(
                    StrictReason::SlowFilling,
                    StampSpread::NotMeasured {
                        taken: Seconds(150e-6)
                    }
                ),
                None
            ),
            "rule ±3.0 ppm over 40 s, ±2.0 ppm over 60 s · plain rule until ten minutes of \
             marks · marks scatter not measured yet, taken as ±150 µs"
        );
        assert_eq!(
            rule(
                &plain(
                    StrictReason::AfterCantTell,
                    StampSpread::AtCeiling {
                        held: Seconds(300e-6),
                        scatter: Seconds(420e-6)
                    }
                ),
                None
            ),
            "rule ±3.0 ppm over 40 s, ±2.0 ppm over 60 s · plain rule for ten minutes after \
             the clocks could not be read · marks scatter ±420 µs, past the ceiling: taken as ±300 µs"
        );
        // In the details after the marks' age.
        let mut r = rig(RemoteLink::Up, PeerRelation::Agree, Some(0.12));
        r.standing[0].rule = Some(widened());
        assert_eq!(
            one(&r),
            "clocks agree · ketunkolo runs +0.12 ppm against this rig over 60 s · marks for 5 \
             min 12 s · rule ±12.4 ppm over 40 s, ±8.3 ppm over 60 s, ±2.0 ppm over 10 min · \
             marks scatter ±100 µs"
        );
    }

    /// The ten-minute window holding not locked says since when at the daemon's time, and
    /// only the hold when that time is unknown.
    #[test]
    fn a_slow_hold_reads_its_age() {
        let mut r = widened();
        r.slow_held = Some(WallNs(1_000_000_000_000));
        assert_eq!(
            rule(&r, Some(WallNs(1_200_000_000_000))),
            "rule ±12.4 ppm over 40 s, ±8.3 ppm over 60 s, ±2.0 ppm over 10 min · 10 min window \
             read beyond ±2.0 ppm: not locked held for 3 min 20 s, until it reads within for a \
             whole window · marks scatter ±100 µs"
        );
        // The daemon's time unknown, or before the hold began: no age.
        let no_age = "10 min window read beyond ±2.0 ppm: not locked held, until it reads within \
                      for a whole window";
        assert!(rule(&r, None).contains(no_age), "{}", rule(&r, None));
        let early = rule(&r, Some(WallNs(999_000_000_000)));
        assert!(early.contains(no_age), "{early}");
        // No ten-minute window in the rule: the hold without figures.
        r.slow = None;
        assert_eq!(
            rule(&r, Some(WallNs(1_200_000_000_000))),
            "rule ±12.4 ppm over 40 s, ±8.3 ppm over 60 s · the ten-minute window read beyond \
             its bound: not locked held for 3 min 20 s, until it reads within for a whole window \
             · marks scatter ±100 µs"
        );
    }
}
