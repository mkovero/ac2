//! What the evidence says of one pair of rigs: the rates, each daemon's standing relation
//! and stream verdict on the other, then the system clocks, the strongest first.

use super::*;

/// What the evidence says of rigs `i` and `j`, strongest evidence first.
pub(super) fn pair(rigs: &[RigClockFacts<'_>], i: usize, j: usize) -> (Pair, Vec<Beside>) {
    let (a, b) = (&rigs[i], &rigs[j]);
    let (Some(ra), Some(rb)) = (a.rate_hz, b.rate_hz) else {
        return (Pair::Skip, Vec::new());
    };
    if ra != rb {
        return (Pair::Differ(Differ::Rates), Vec::new());
    }
    // A statement outweighs every measurement: the operator knows the two share a clock,
    // and what either daemon would measure of it is noise. Then one that differs outweighs
    // one that cannot tell, which outweighs one that agrees: two daemons watch different
    // feeds, and a difference seen on either is a difference.
    let rank = |p: &Pair| match p {
        Pair::Stated => 0,
        Pair::Differ(_) => 1,
        Pair::CantTell(_) | Pair::Measuring(_) => 2,
        _ => 3,
    };
    // Each daemon's standing relation with the other, as seen from `i`.
    let mut levels: Vec<(Pair, Beside)> = [(a, b), (b, a)]
        .into_iter()
        .filter_map(|(by, other)| {
            let (l, s) = standing_of(by, other)?;
            let words = LevelsWords {
                head: standing::state_words(s, l.now),
                figure: standing::figure(s, other.name, by.name),
                rest: standing::count(s)
                    .into_iter()
                    .chain(l.now.and_then(|n| standing::marks(s, n)))
                    .chain(s.rule.as_ref().map(|r| standing::rule(r, l.now)))
                    .collect(),
            };
            let p = judged(by, other, &s.clock, Some(words))?;
            // A verdict from `j`'s daemon is seen from `j`; mirrored, it reads from `i`.
            let p = if std::ptr::eq(by, a) { p } else { p.mirrored() };
            let beside = Beside {
                tag: tag_of(&s.clock.relation),
                line: standing::evidence_line_at(l.remote, s, by.name),
            };
            Some((p, beside))
        })
        .collect();
    let streams = takes_from(a, b) || takes_from(b, a);
    if !streams && let Some(k) = (0..levels.len()).min_by_key(|&k| rank(&levels[k].0)) {
        let (p, _) = levels.remove(k);
        return (p, levels.into_iter().map(|(_, b)| b).collect());
    }
    let beside: Vec<Beside> = levels.into_iter().map(|(_, b)| b).collect();
    // Each daemon's verdict on the stream it takes from the other, as seen from `i`.
    let verdicts = [verdict(a, b), verdict(b, a).map(|p| p.mirrored())];
    if let Some(v) = verdicts.into_iter().flatten().min_by_key(rank) {
        return (v, beside);
    }
    let p = match (own_rate(a), own_rate(b)) {
        (Ok(pa), Ok(pb)) if (pa - pb).abs() <= AGREE_PPM => Pair::Agree {
            direct: false,
            figure: None,
            levels: None,
        },
        (Ok(pa), Ok(pb)) => Pair::Differ(Differ::BySystemClocks { ppm: pa - pb }),
        // The system clocks cannot place the two, but a stream's verdict is on its way.
        (ea, eb) if stream_measuring(a, b) || stream_measuring(b, a) => {
            Pair::Measuring(ea.err().into_iter().chain(eb.err()).collect())
        }
        (ea, eb) => Pair::CantTell(ea.err().into_iter().chain(eb.err()).collect()),
    };
    (p, beside)
}

/// `by`'s daemon is still measuring the stream it takes from `other`.
fn stream_measuring(by: &RigClockFacts<'_>, other: &RigClockFacts<'_>) -> bool {
    other.id.is_some_and(|id| {
        by.between
            .iter()
            .any(|r| r.rig == id && r.clock.relation == PeerRelation::Measuring)
    })
}

/// `by`'s stream takes an input from `other`: its daemon has a stream's verdict on the two.
fn takes_from(by: &RigClockFacts<'_>, other: &RigClockFacts<'_>) -> bool {
    other
        .id
        .is_some_and(|id| by.between.iter().any(|r| r.rig == id))
}

/// `by`'s daemon's standing relation with `other`, if it lists one.
fn standing_of<'a>(
    by: &RigClockFacts<'a>,
    other: &RigClockFacts<'_>,
) -> Option<(Levels<'a>, &'a StandingRig)> {
    let (l, id) = (by.levels?, other.id?);
    Some((l, l.remote.standing.iter().find(|s| s.rig == id)?))
}

/// The tag a relation earns between two rigs alone: a lock is never claimed, a verdict still
/// being measured reads apart from one that cannot be had, and the rest is *can't tell*.
fn tag_of(rel: &PeerRelation) -> &'static str {
    match rel {
        PeerRelation::Agree => "AGREE",
        PeerRelation::SharedClock => "STATED",
        PeerRelation::NotLocked { .. } => "FREE",
        PeerRelation::Measuring => "TIMING",
        PeerRelation::Tracked => between_rigs::TRACKED,
        PeerRelation::CantTell { .. } => "UNKNOWN",
    }
}

/// `by`'s daemon on the clocks between it and `other`; `None` when it takes no input from
/// that rig or is still measuring. Figures are `by` against `other`.
fn verdict(by: &RigClockFacts<'_>, other: &RigClockFacts<'_>) -> Option<Pair> {
    let id = other.id?;
    let clock: &PeerClock = &by.between.iter().find(|r| r.rig == id)?.clock;
    judged(by, other, clock, None)
}
