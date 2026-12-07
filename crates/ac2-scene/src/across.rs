//! Whether a measurement across this rig and another can run now: one line per other rig
//! for the Connection page's *Between rigs* and `ac2 status`, and the facts behind it, each
//! once, for the details folded under it.
//!
//! The answer is about the rig, not about any one measurement: *yes* exactly when the
//! daemon's gate ([`cross_rig::runs`]) lets a transfer function average on at least one
//! input the stream takes from the rig, so a measurement set up on it would run now. A
//! measurement's own state (stopped, late audio) is its pane's to say. Every other answer
//! is one of three: *wait* while the daemon measures on its own, *no* while the clocks are
//! not locked or no audio is taken from the rig, *can't tell* whenever the daemon cannot.

use ac2_proto::model::{
    Anchor, CantTellReason, NotLockedReason, PeerClock, PeerRelation, RemoteInput, RemoteLink,
    RemoteRig, RemoteState, StandingRig, TrackingMode,
};
use ac2_proto::units::{RigId, WallNs};

use crate::between_rigs::{
    cant_tell_why, link_text, no_stamps_for, other_rate, phase_words, relation_short,
    relation_text, servo_doing, servo_line, servo_stamps_line, tracked_words, who,
};
use crate::cross_rig;
use crate::format;
use crate::standing::{FROM_LEVELS, count, link_short, marks, rule, state_words};

/// Whether a measurement across this rig and another runs now.
#[derive(Clone, Debug, PartialEq)]
pub enum Across {
    /// It runs now.
    Yes,
    /// The daemon gets there by itself, nobody acting; `why` what it waits for.
    Wait { why: String },
    /// It does not run while this holds; `why` the one reason.
    No { why: String },
    /// The daemon cannot tell whether the clocks allow it; `why` what it lacks.
    CantTell { why: String },
}

/// Why a rig seen only by its levels is never measured across: the daemon has no audio of
/// it to average.
pub const NO_AUDIO: &str = "no audio taken from it";

/// The answer for rig `rig` (`inputs`: the stream's remote inputs). `None` for a rig the
/// state does not hold.
pub fn measure_across(r: &RemoteState, rig: RigId, inputs: &[RemoteInput]) -> Option<Across> {
    if let Some(x) = r.rigs.iter().find(|x| x.rig == rig) {
        return Some(by_audio(r, x, inputs));
    }
    r.standing.iter().any(|s| s.rig == rig).then(|| Across::No {
        why: NO_AUDIO.into(),
    })
}

/// Where each input taken from rig `x` is placed.
fn anchors(r: &RemoteState, x: &RemoteRig, inputs: &[RemoteInput]) -> Vec<Option<Anchor>> {
    inputs
        .iter()
        .filter(|i| i.rig == x.rig)
        .map(|i| {
            r.inputs
                .iter()
                .find(|s| s.slot == i.slot)
                .and_then(|s| s.anchor)
        })
        .collect()
}

fn by_audio(r: &RemoteState, x: &RemoteRig, inputs: &[RemoteInput]) -> Across {
    let c = &x.clock;
    let anchors = anchors(r, x, inputs);
    if anchors.iter().any(|a| cross_rig::runs(&c.relation, *a)) {
        return Across::Yes;
    }
    match &c.relation {
        _ if anchors.is_empty() => Across::No {
            why: NO_AUDIO.into(),
        },
        // Tracked always runs: only agreement waits on its inputs. The joiner moves an
        // input to capture time as soon as it can; the clocks are then measured again.
        PeerRelation::Agree | PeerRelation::Tracked => Across::Wait {
            why: "its inputs placed on arrival, not yet by capture time".into(),
        },
        PeerRelation::Measuring => Across::Wait {
            why: measuring_why(&x.name, c),
        },
        PeerRelation::NotLocked { reason } => Across::No {
            why: match reason {
                NotLockedReason::OtherRate { theirs_hz, ours_hz } => {
                    other_rate("it", *theirs_hz, *ours_hz)
                }
                NotLockedReason::CrossRate { .. } | NotLockedReason::OwnClock { .. } => {
                    "not followed".into()
                }
            },
        },
        PeerRelation::CantTell { reason } => Across::CantTell {
            why: unnamed(&cant_tell_why(r, &x.name, reason), &x.name),
        },
    }
}

/// What audio still measured waits for: the first minute of it, or what the clock servo
/// does with the rig's clock in its own line's words.
fn measuring_why(name: &str, c: &PeerClock) -> String {
    match c.tracking {
        None => "less than a minute of audio".into(),
        Some(t) => unnamed(&format!("clock servo: {}", servo_doing(name, t.mode)), name),
    }
}

/// The answer in words, after the rig's name and its clocks: *measure across: yes*,
/// *measure across: wait · less than a minute of audio*, *measure across: no · not
/// followed*, *measure across: can't tell · no link to it*.
pub fn across_text(a: &Across) -> String {
    match a {
        Across::Yes => "measure across: yes".into(),
        Across::Wait { why } => format!("measure across: wait · {why}"),
        Across::No { why } => format!("measure across: no · {why}"),
        Across::CantTell { why } => format!("measure across: can't tell · {why}"),
    }
}

/// The clocks between this rig and rig `rig` in the words the measurement list's heading
/// uses: *clocks agree*, *CLOCKS NOT LOCKED +7.8 ppm*, *CLOCKS: CAN'T TELL*; a rig whose
/// clock runs free and is followed reads as one thing, *TRACKED +7.5 ppm, its clock
/// followed*; one seen by its levels alone in their words ([`state_words`], with how long
/// a verdict can take) and says so (*· levels only*). `now`: the reporting daemon's wall
/// time.
pub fn clocks_words(r: &RemoteState, rig: RigId, now: Option<WallNs>) -> Option<String> {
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
    Some(format!("{} · levels only", state_words(s, now)))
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
        clocks_words(r, rig, now)?,
        across_text(&measure_across(r, rig, inputs)?)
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
            out.extend(levels_beside_audio(r, rig, s));
            out.extend(levels_facts(s, now));
        }
    } else if let Some(s) = standing {
        name = s.name.clone();
        // The line says the verdict in short; what a can't-tell lacks is said here.
        if let PeerRelation::CantTell { reason } = &s.clock.relation {
            out.push(format!("can't tell: {}", cant_tell_why(r, &s.name, reason)));
        }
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

/// What the levels say beside the audio's verdict, where it is another kind of verdict
/// (*levels: clocks agree* beside *CLOCKS NOT LOCKED*): said whole, as the two disagree.
/// Rates that differ where the servo follows them are no disagreement: the levels read the
/// rate it follows. `None` where they agree, or no audio or levels are held of the rig.
pub fn levels_disagree(r: &RemoteState, rig: RigId) -> Option<String> {
    let audio = &r.rigs.iter().find(|x| x.rig == rig)?.clock;
    let s = r.standing.iter().find(|s| s.rig == rig)?;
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
    (!same && !followed).then(|| {
        unnamed(
            &format!("levels: {}", relation_text(r, &s.name, &s.clock)),
            &s.name,
        )
    })
}

/// What the levels say beside the audio's verdict: the disagreement whole, else their figure.
fn levels_beside_audio(r: &RemoteState, rig: RigId, s: &StandingRig) -> Option<String> {
    levels_disagree(r, rig).or_else(|| levels_figure(r, s).map(|f| format!("levels: {f}")))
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
