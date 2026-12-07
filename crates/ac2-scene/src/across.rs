//! Whether a measurement across this rig and another can run now: one line per other rig
//! for the Connection page's *Between rigs* and `ac2 status`, and the facts behind it, each
//! once, for the details folded under it.
//!
//! The answer reads back the daemon's own gate, never a second judgement that could
//! disagree with it: a cross-rig transfer function averages on clocks that agree with every
//! input of the rig placed by capture time, or on a rig whose clock the servo follows
//! (TRACKED); one the daemon reports stopped is never answered *yes*. A rig seen only by its
//! levels has no audio here to measure with: its answer rests on what its levels say.

use ac2_proto::model::{
    Anchor, CantTellReason, CrossTfState, NotLockedReason, PeerClock, PeerRelation, RemoteInput,
    RemoteLink, RemoteRig, RemoteState, StandingRig, StopWhy, StrictReason, TrackingMode,
};
use ac2_proto::units::{RigId, Seconds, WallNs};

use crate::between_rigs::{
    cant_tell_why, link_text, no_stamps_for, other_rate, phase_words, relation_short,
    relation_text, servo_line, servo_stamps_line, tracked_words, who,
};
use crate::format;
use crate::standing::{FROM_LEVELS, count, link_short, marks, rule, whole_seconds};

/// Whether a measurement across this rig and another runs now.
#[derive(Clone, Debug, PartialEq)]
pub enum Across {
    /// It runs now.
    Yes,
    /// The daemon gets there by itself, nobody acting: `left` is how long at most until a
    /// verdict, where the daemon's report tells it; `why` what it waits for.
    Wait { left: Option<Seconds>, why: String },
    /// It does not run now; `why` the one reason.
    No { why: String },
}

/// The ten-minute window of the levels' rule, s: the window's span is on the wire only
/// once it counts, and it is ten minutes by the rule's own definition
/// ([`ac2_proto::model::CrossRule`]).
const SLOW_WINDOW_S: u64 = 600;

/// The answer for rig `rig`: by its audio when the stream takes inputs from it (`inputs`:
/// the stream's remote inputs), else by its levels (`now`: the reporting daemon's wall time,
/// for how long its levels' window still fills). `None` for a rig the state does not hold.
pub fn measure_across(
    r: &RemoteState,
    rig: RigId,
    inputs: &[RemoteInput],
    now: Option<WallNs>,
) -> Option<Across> {
    if let Some(x) = r.rigs.iter().find(|x| x.rig == rig) {
        return Some(by_audio(r, x, inputs));
    }
    let s = r.standing.iter().find(|s| s.rig == rig)?;
    Some(by_levels(r, s, now))
}

/// Every input taken from rig `x` is placed by capture time.
fn by_capture_time(r: &RemoteState, x: &RemoteRig, inputs: &[RemoteInput]) -> bool {
    let mut anchors = inputs
        .iter()
        .filter(|i| i.rig == x.rig)
        .map(|i| {
            r.inputs
                .iter()
                .find(|s| s.slot == i.slot)
                .and_then(|s| s.anchor)
        })
        .peekable();
    anchors.peek().is_some() && anchors.all(|a| a == Some(Anchor::SystemTime))
}

fn by_audio(r: &RemoteState, x: &RemoteRig, inputs: &[RemoteInput]) -> Across {
    let c = &x.clock;
    let said = match &c.relation {
        PeerRelation::Tracked => Across::Yes,
        PeerRelation::Agree if by_capture_time(r, x, inputs) => Across::Yes,
        // The joiner moves an input to capture time as soon as it can; the clocks are then
        // measured again from there.
        PeerRelation::Agree => Across::Wait {
            left: None,
            why: "its inputs placed on arrival, not yet by capture time".into(),
        },
        PeerRelation::Measuring => Across::Wait {
            left: None,
            why: measuring_why(c).into(),
        },
        PeerRelation::NotLocked { reason } => Across::No {
            why: not_locked_why(reason, NOT_FOLLOWED),
        },
        PeerRelation::CantTell { reason } => cant_tell(r, &x.name, reason),
    };
    // A stop the daemon reports is its own word, whatever the relation read a moment
    // before its gate acted on the audio.
    let stop = r
        .transfers
        .iter()
        .filter(|t| t.rig == x.rig)
        .find_map(|t| match t.state {
            CrossTfState::Stopped { why, .. } => Some(why),
            CrossTfState::Running => None,
        });
    match (said, stop) {
        (Across::Yes, Some(StopWhy::Measuring)) => Across::Wait {
            left: None,
            why: crate::between_rigs::MEASURING.into(),
        },
        (Across::Yes, Some(StopWhy::NotLocked)) => Across::No {
            why: "clocks not locked".into(),
        },
        (Across::Yes, Some(StopWhy::CantTell)) => Across::No {
            why: "clocks: can't tell".into(),
        },
        (said, _) => said,
    }
}

/// What a relation still measured waits for.
fn measuring_why(c: &PeerClock) -> &'static str {
    match c.tracking.map(|t| t.mode) {
        Some(TrackingMode::Acquiring) => "the clock servo acquiring its clock",
        Some(TrackingMode::Deciding { .. }) => "the clock servo deciding whether to follow it",
        Some(_) => "its clock measured again",
        None => "less than a minute of audio",
    }
}

/// Why clocks that differ by rate are not measured across: the servo does not follow it.
const NOT_FOLLOWED: &str = "not followed";

fn not_locked_why(reason: &NotLockedReason, rate: &str) -> String {
    match reason {
        NotLockedReason::OtherRate { theirs_hz, ours_hz } => other_rate("it", *theirs_hz, *ours_hz),
        NotLockedReason::CrossRate { .. } | NotLockedReason::OwnClock { .. } => rate.to_owned(),
    }
}

/// A relation that cannot be told: said as such. The daemon clears some of these by
/// itself (the inputs re-anchor, stamps set aside come back, a servo at its limit settles),
/// so they wait; the rest need the reason gone.
fn cant_tell(r: &RemoteState, name: &str, reason: &CantTellReason) -> Across {
    let why = unnamed(
        &format!("can't tell: {}", cant_tell_why(r, name, reason)),
        name,
    );
    match reason {
        CantTellReason::ClocksAgreeAgain
        | CantTellReason::StampsStepped { .. }
        | CantTellReason::ServoSaturated { .. }
        | CantTellReason::NotPlaced { .. } => Across::Wait { left: None, why },
        _ => Across::No { why },
    }
}

fn by_levels(r: &RemoteState, s: &StandingRig, now: Option<WallNs>) -> Across {
    match &s.clock.relation {
        PeerRelation::Agree => Across::Yes,
        PeerRelation::Measuring => {
            let (left, why) = levels_wait(s, now);
            Across::Wait { left, why }
        }
        PeerRelation::NotLocked { reason } => {
            // Held not locked by the ten-minute window while its figure is back within:
            // the hold ends by itself once it has read within for a whole window.
            let held = s.rule.and_then(|x| x.slow_held.and(x.slow)).is_some_and(|w| {
                matches!(reason, NotLockedReason::CrossRate { ppm, .. } if ppm.abs() <= w.bound_ppm)
            });
            if held {
                Across::Wait {
                    left: None,
                    why: "held until the ten-minute window reads within for a whole window".into(),
                }
            } else {
                Across::No {
                    why: not_locked_why(reason, "not followed: no audio taken from it"),
                }
            }
        }
        PeerRelation::CantTell { reason } => cant_tell(r, &s.name, reason),
        // Never from levels: the servo follows audio only.
        PeerRelation::Tracked => Across::Yes,
    }
}

/// How long levels still measured wait for a verdict, where the report tells it: the
/// minutes still to count, or the ten-minute window still filling.
fn levels_wait(s: &StandingRig, now: Option<WallNs>) -> (Option<Seconds>, String) {
    if let Some(c) = s.counting {
        let left = u64::from(c.needed.saturating_sub(c.counted)) * 60;
        return (
            Some(Seconds(left as f64)),
            "minutes counted toward a verdict".into(),
        );
    }
    let strict = s.rule.and_then(|x| x.strict);
    let age = s
        .marks_since
        .zip(now)
        .map(|(since, n)| n.0.saturating_sub(since.0) / 1_000_000_000);
    match (strict, age) {
        (Some(why), Some(age)) if age < SLOW_WINDOW_S => (
            Some(Seconds((SLOW_WINDOW_S - age) as f64)),
            match why {
                StrictReason::SlowFilling => "the ten-minute window filling",
                StrictReason::AfterCantTell => "the ten-minute window filling again",
            }
            .into(),
        ),
        _ => (None, "less than a minute of marks".into()),
    }
}

/// The answer in words, after the rig's name and its clocks: *measure across: yes*,
/// *measure across: wait · at most 7 min*, *measure across: wait · less than a minute
/// of audio*, *measure across: no · not followed*.
pub fn across_text(a: &Across) -> String {
    match a {
        Across::Yes => "measure across: yes".into(),
        // The time left says what is waited for; the details say how it is counted.
        Across::Wait { left: Some(l), .. } => {
            format!("measure across: wait · at most {}", left_text(l.0))
        }
        Across::Wait { left: None, why } => format!("measure across: wait · {why}"),
        Across::No { why } => format!("measure across: no · {why}"),
    }
}

/// A time left in whole minutes where it is one, else to the second: *7 min*, *6 min 40 s*.
fn left_text(s: f64) -> String {
    let s = s.max(0.0).round() as u64;
    if s >= 60 && s.is_multiple_of(60) {
        format!("{} min", s / 60)
    } else {
        whole_seconds(s)
    }
}

/// The clocks between this rig and rig `rig` in the words the measurement list's heading
/// uses: *clocks agree*, *CLOCKS NOT LOCKED +7.8 ppm*, *CLOCKS: CAN'T TELL*; a rig whose
/// clock runs free and is followed reads as one thing, *TRACKED +7.5 ppm, its clock
/// followed*, and one seen by its levels alone says so (*· levels only*).
pub fn clocks_words(r: &RemoteState, rig: RigId) -> Option<String> {
    if let Some(x) = r.rigs.iter().find(|x| x.rig == rig) {
        let c = &x.clock;
        return Some(match (c.relation, c.tracking.map(|t| t.mode)) {
            (PeerRelation::Tracked, Some(TrackingMode::Coasting { since_stamp, .. })) => format!(
                "{}, its clock followed · {}",
                tracked_words(c),
                no_stamps_for(since_stamp.0)
            ),
            (PeerRelation::Tracked, _) => format!("{}, its clock followed", tracked_words(c)),
            (rel, _) => relation_short(&x.name, &rel),
        });
    }
    let s = r.standing.iter().find(|s| s.rig == rig)?;
    Some(format!(
        "{} · levels only",
        relation_short(&s.name, &s.clock.relation)
    ))
}

/// The rigs to answer for, in the order they are listed: those the stream takes inputs
/// from, then those seen by their levels alone.
pub fn rigs(r: &RemoteState) -> Vec<(RigId, String)> {
    r.rigs
        .iter()
        .map(|x| (x.rig, x.name.clone()))
        .chain(
            r.standing
                .iter()
                .filter(|s| r.rigs.iter().all(|x| x.rig != s.rig))
                .map(|s| (s.rig, s.name.clone())),
        )
        .collect()
}

/// A rig's line on the Connection page: *ac2pi: TRACKED +7.5 ppm, its clock followed ·
/// measure across: yes*.
pub fn rig_line(
    r: &RemoteState,
    rig: RigId,
    inputs: &[RemoteInput],
    now: Option<WallNs>,
) -> Option<String> {
    let name = rigs(r).into_iter().find(|(id, _)| *id == rig)?.1;
    Some(format!(
        "{name}: {} · {}",
        clocks_words(r, rig)?,
        across_text(&measure_across(r, rig, inputs, now)?)
    ))
}

/// A line under rig `name`'s own line with the rig said as *it*: the line already names it.
pub fn unnamed(line: &str, name: &str) -> String {
    line.replace(&format!("{name}'s "), "its ")
        .replace(&format!("{name} runs "), "it runs ")
}

/// The facts behind rig `rig`'s line, each once and none the line already says: how the
/// clocks were judged, the servo, the last change, the link and the arrival margin; then
/// what its levels say (their figure, the count, how long marks have come, the rule). The
/// link offset is the stream's (its own row), the late frames and slips each input's (its
/// own line). `at`: a wall time as the reader's clock; `now`: the daemon's wall time.
pub fn rig_details(
    r: &RemoteState,
    rig: RigId,
    inputs: &[RemoteInput],
    at: &dyn Fn(WallNs) -> Option<String>,
    now: Option<WallNs>,
) -> Vec<String> {
    let mut out = Vec::new();
    let standing = r.standing.iter().find(|s| s.rig == rig);
    let name;
    if let Some(x) = r.rigs.iter().find(|x| x.rig == rig) {
        name = x.name.clone();
        out.extend(evidence(r, &x.clock));
        out.extend(servo_line(&name, &x.clock));
        out.extend(servo_stamps_line(&name, &x.clock));
        if let Some(t) = x.clock.last_change.and_then(at) {
            out.push(format!("last change {t}"));
        }
        let mut link = format!("link {}", link_text(x));
        if let RemoteLink::Unreachable { since } = x.link
            && let Some(t) = at(since)
        {
            link.push_str(&format!(" since {t}"));
        }
        link.push_str(&format!(" · window {} KiB", x.window / 1024));
        out.push(link);
        let margin = inputs
            .iter()
            .filter(|i| i.rig == rig)
            .filter_map(|i| r.inputs.iter().find(|s| s.slot == i.slot))
            .filter_map(|s| s.arrival_margin)
            .map(|m| m.0)
            .reduce(f64::min);
        if let Some(m) = margin {
            out.push(format!("arrival margin {} ms", format::fixed(m * 1e3, 1)));
        }
        if let Some(s) = standing {
            out.extend(levels_beside_audio(r, &x.clock, s));
            out.extend(levels_facts(s, now));
        }
    } else if let Some(s) = standing {
        name = s.name.clone();
        out.extend(levels_figure(r, s));
        out.extend(levels_facts(s, now));
        if s.link == RemoteLink::Up {
            out.push(match &s.stream {
                Some(x) => format!(
                    "{}, {} input{}",
                    crate::audio::rate_text(x.sample_rate_hz),
                    x.channels.len(),
                    if x.channels.len() == 1 { "" } else { "s" }
                ),
                None => "no stream".into(),
            });
        }
        // A link down is the line's reason already.
        if !matches!(
            s.clock.relation,
            PeerRelation::CantTell {
                reason: CantTellReason::LinkDown
            }
        ) {
            out.push(format!("link {}", link_short(&s.link)));
        }
        out.push(FROM_LEVELS.into());
    } else {
        return out;
    }
    out.into_iter().map(|l| unnamed(&l, &name)).collect()
}

/// How the audio's clocks were judged, where the line's words do not say it: what a
/// followed clock does to the phase, what an agreement rests on, which clock runs off.
fn evidence(r: &RemoteState, c: &PeerClock) -> Option<String> {
    let mode = c.tracking.map(|t| t.mode);
    let resampled = "its audio resampled onto this rig's clock from capture stamps";
    match (&c.relation, c.ppm, c.span) {
        (PeerRelation::Tracked, ..) => Some(match mode {
            Some(TrackingMode::Tracking { phase_sd, .. }) => format!(
                "{resampled}; phase over minutes {}",
                phase_words(phase_sd.0)
            ),
            // The line says how long since a stamp.
            Some(TrackingMode::Coasting { .. }) => "holding the rate".into(),
            // A phase re-acquire after a gap: the rate holds, the samples are placed anew.
            Some(TrackingMode::Acquiring) => "placing its samples again from its stamps".into(),
            _ => resampled.into(),
        }),
        (PeerRelation::Agree, Some(p), Some(span)) => Some(format!(
            "{} ppm over the last {} s, both system clocks synced; a lock is not proven below \
             2 ppm",
            format::signed(p, 1),
            format::fixed(span.0, 0)
        )),
        (PeerRelation::Agree, _, _) => {
            Some("both system clocks synced; a lock is not proven below 2 ppm".into())
        }
        (PeerRelation::NotLocked { reason }, ..) => not_locked_figure(r, "it", reason),
        _ => None,
    }
}

/// A rate verdict's figure: *it runs +7.6 ppm against this rig over 600 s*, *ketunkolo's
/// interface runs +7.8 ppm off its system clock*. None for another nominal rate, which
/// the line's reason states.
fn not_locked_figure(r: &RemoteState, other: &str, reason: &NotLockedReason) -> Option<String> {
    match reason {
        NotLockedReason::CrossRate { ppm, over } => Some(format!(
            "{other} runs {} ppm against this rig over {} s",
            format::signed(*ppm, 1),
            format::fixed(over.0, 0)
        )),
        NotLockedReason::OwnClock { rig, ppm } => Some(format!(
            "{}'s interface runs {} ppm off its system clock",
            who(r, *rig),
            format::signed(*ppm, 1)
        )),
        NotLockedReason::OtherRate { .. } => None,
    }
}

/// What the levels say beside the audio's verdict. A verdict of the same kind, or rates
/// that differ where the servo follows them (the levels read the rate it follows: the same
/// fact), say only the levels' figure; a verdict of another kind is said whole, as it
/// disagrees.
fn levels_beside_audio(r: &RemoteState, audio: &PeerClock, s: &StandingRig) -> Option<String> {
    let same = std::mem::discriminant(&audio.relation) == std::mem::discriminant(&s.clock.relation);
    let followed = matches!(
        (audio.relation, s.clock.relation),
        (
            PeerRelation::Tracked,
            PeerRelation::NotLocked {
                reason: NotLockedReason::CrossRate { .. } | NotLockedReason::OwnClock { .. }
            }
        )
    );
    if same || followed {
        levels_figure(r, s).map(|f| format!("levels: {f}"))
    } else {
        Some(format!("levels: {}", relation_text(r, &s.name, &s.clock)))
    }
}

/// The levels' figure: a rate verdict's own, else the figure beside the verdict.
fn levels_figure(r: &RemoteState, s: &StandingRig) -> Option<String> {
    match &s.clock.relation {
        PeerRelation::NotLocked { reason } => not_locked_figure(r, &s.name, reason),
        _ => crate::standing::figure(s, &s.name, "this rig"),
    }
}

/// The levels' count, how long marks have come, and the rule they are judged by.
fn levels_facts(s: &StandingRig, now: Option<WallNs>) -> Vec<String> {
    let mut out = Vec::new();
    out.extend(count(s));
    out.extend(now.and_then(|n| marks(s, n)));
    out.extend(s.rule.as_ref().map(|x| rule(x, now)));
    out
}

/// The fold under a rig's line on the Connection page: *details: hidden (Enter)*.
pub fn details_fold(shown: bool) -> String {
    format!(
        "details: {} (Enter)",
        if shown { "shown" } else { "hidden" }
    )
}

#[cfg(test)]
mod tests;
