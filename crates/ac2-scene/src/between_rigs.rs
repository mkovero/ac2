//! The words for the clocks and the link between this rig and the rigs its remote inputs
//! come from (`docs/design/remote-inputs.md` §5): the app's Connection page (*Between
//! rigs*) and Audio I/O rows, and `ac2 status` under *RIGS*, a rig's line in short and its
//! inputs under it.

use ac2_proto::model::{
    Anchor, ArrivalReason, CantTellReason, NotLockedReason, PeerClock, PeerRelation, RemoteAudio,
    RemoteInput, RemoteInputStatus, RemoteLink, RemoteRig, RemoteState, TRACK_RANGE_PPM,
    TrackingMode,
};
use ac2_proto::units::{RigId, WallNs};

use crate::audio::rate_text;
use crate::format;

/// A rig's name among the remote rigs, else its id.
pub fn name_of(r: &RemoteState, rig: RigId) -> String {
    r.rigs
        .iter()
        .find(|x| x.rig == rig)
        .map_or_else(|| rig.to_string(), |x| x.name.clone())
}

/// The name of remote input `i`'s rig: as it answers, else as the stream keeps it (it is
/// named while unreachable too).
pub fn rig_name(r: &RemoteState, i: &RemoteInput) -> String {
    r.rigs
        .iter()
        .find(|x| x.rig == i.rig)
        .map_or_else(|| i.rig_name.clone(), |x| x.name.clone())
}

/// A relation with no verdict yet.
pub const MEASURING: &str = "measuring clocks…";

/// The word of a tracked rig, alone.
pub const TRACKED: &str = "TRACKED";

/// A tracked rig's clock servo rate, ppm: the remote rig against this one.
pub fn tracked_rate(c: &PeerClock) -> Option<f64> {
    match c.tracking?.mode {
        TrackingMode::Acquiring => None,
        TrackingMode::Deciding { rate_ppm }
        | TrackingMode::NotTracked { rate_ppm }
        | TrackingMode::Saturated { rate_ppm }
        | TrackingMode::Tracking { rate_ppm, .. }
        | TrackingMode::Coasting { rate_ppm, .. }
        | TrackingMode::SetAside { rate_ppm } => Some(rate_ppm),
    }
}

/// A tracked rig in words: *TRACKED +7.3 ppm*, the servo's rate to one decimal.
pub fn tracked_words(c: &PeerClock) -> String {
    match tracked_rate(c) {
        Some(p) => format!("{TRACKED} {} ppm", format::signed(p, 1)),
        None => TRACKED.to_owned(),
    }
}

/// A tracked rig's capture stamps stopped: *cm4's capture stamps stopped*.
pub fn stamps_stopped(who: &str) -> String {
    format!("{who}'s capture stamps stopped")
}

/// A tracked rig's servo did not place its samples in time: *cm4's clock not acquired from
/// its stamps in 60 s*.
pub fn not_acquired(who: &str) -> String {
    format!("{who}'s clock not acquired in 60 s")
}

/// A tracked rig's stamps jumped against the servo's line: *cm4's capture stamps jumped; set
/// aside for a minute*. A step of system time on either rig, a rate step past the gate, or a
/// stamp's frame lost on the link do it alike, so the words name no cause and blame no rig.
pub fn stamps_stepped(who: &str) -> String {
    format!("{who}'s capture stamps jumped; set aside")
}

/// A tracked rig's servo steers at its limit: *cm4's clock servo at its limit*.
pub fn servo_saturated(who: &str) -> String {
    format!("{who}'s clock servo at its limit")
}

/// A tracked rig's servo places its samples outside its audio: *cm4's stamps place its audio
/// outside what arrived*.
pub fn not_placed(who: &str) -> String {
    format!("{who}'s audio placed outside what arrived")
}

/// The relation with rig `other` in words: *clocks agree*, *CLOCKS NOT LOCKED +5.6 ppm*,
/// *TRACKED +7.3 ppm*, …
pub fn relation_text(r: &RemoteState, other: &str, c: &PeerClock) -> String {
    let ppm = |p: f64| format!("{} ppm", format::signed(p, 1));
    match &c.relation {
        PeerRelation::Agree => "clocks agree".into(),
        PeerRelation::Measuring => MEASURING.into(),
        PeerRelation::Tracked => tracked_words(c),
        PeerRelation::NotLocked { reason } => match reason {
            NotLockedReason::CrossRate { ppm: p, over } => format!(
                "CLOCKS NOT LOCKED: {other} runs {} against this rig over {} s",
                ppm(*p),
                format::fixed(over.0, 0)
            ),
            NotLockedReason::OwnClock { rig, ppm: p } => format!(
                "CLOCKS NOT LOCKED: {}'s interface runs {} off its system clock",
                name_of(r, *rig),
                ppm(*p)
            ),
            NotLockedReason::OtherRate {
                theirs_hz: theirs,
                ours_hz: ours,
            } => {
                format!("CLOCKS NOT LOCKED: {}", other_rate(other, *theirs, *ours))
            }
        },
        PeerRelation::CantTell { reason } => {
            format!("CLOCKS: CAN'T TELL ({})", cant_tell_why(r, other, reason))
        }
    }
}

/// The relation in a few words, for a column beside the rig's name (`ac2 status`): the
/// capitals and figure the measurement list's heading uses (*CLOCKS NOT LOCKED +7.8 ppm*),
/// *CLOCKS: CAN'T TELL* without its reason (the reason is a sentence of its own),
/// *clocks agree*, *measuring clocks…*.
pub fn relation_short(other: &str, rel: &PeerRelation) -> String {
    match rel {
        PeerRelation::Agree => "clocks agree".into(),
        PeerRelation::Measuring => MEASURING.into(),
        PeerRelation::NotLocked { reason } => match reason {
            NotLockedReason::CrossRate { ppm, .. } | NotLockedReason::OwnClock { ppm, .. } => {
                format!("CLOCKS NOT LOCKED {} ppm", format::signed(*ppm, 1))
            }
            NotLockedReason::OtherRate { theirs_hz, ours_hz } => {
                format!(
                    "CLOCKS NOT LOCKED: {}",
                    other_rate(other, *theirs_hz, *ours_hz)
                )
            }
        },
        PeerRelation::Tracked => TRACKED.into(),
        PeerRelation::CantTell { .. } => "CLOCKS: CAN'T TELL".into(),
    }
}

/// [`relation_short`] with the clock's figure and its window where the relation does not
/// state a figure of its own: *clocks agree · +0.03 ppm over 60 s*, *measuring clocks… ·
/// −0.69 ppm over 60 s*. A not-locked verdict keeps only its own figure: a second one
/// would be another window's and could disagree. `digits`: decimals of the figure, as
/// the source resolves it.
pub fn clock_short(other: &str, c: &PeerClock, digits: usize) -> String {
    let rel = relation_short(other, &c.relation);
    match (&c.relation, c.ppm, c.span) {
        (PeerRelation::Agree | PeerRelation::Measuring, Some(p), Some(span)) => format!(
            "{rel} · {} ppm over {} s",
            format::signed(p, digits),
            format::fixed(span.0, 0)
        ),
        (PeerRelation::Tracked, _, _) => match c.tracking.map(|t| t.mode) {
            Some(TrackingMode::Coasting { since_stamp, .. }) => {
                format!("{} · {}", tracked_words(c), no_stamps_for(since_stamp.0))
            }
            _ => tracked_words(c),
        },
        _ => rel,
    }
}

/// A tracked rig's servo holding its rate without stamps: *no capture stamps for 12 s*.
fn no_stamps_for(s: f64) -> String {
    format!("no capture stamps for {} s", format::fixed(s, 0))
}

/// The phase a tracked rig's samples may wander over minutes, as time and as the angle it
/// makes at 10 kHz, where a cross-rig transfer function's phase is most at risk: *about 30 µs
/// rms (108° at 10 kHz)*.
fn phase_words(sd_s: f64) -> String {
    format!(
        "about {} µs rms ({}° at 10 kHz)",
        format::fixed(sd_s * 1e6, 0),
        format::fixed(sd_s * 10e3 * 360.0, 0)
    )
}

/// Rig `other` and this one at two nominal rates: *ketunkolo runs 48 kHz, this rig 96 kHz*,
/// as a refused remote input says it.
pub fn other_rate(other: &str, theirs: u32, ours: u32) -> String {
    format!(
        "{other} runs {}, this rig {}",
        rate_text(theirs),
        rate_text(ours)
    )
}

/// A rig the remote state names (a remote or a paired rig), else this one: the state holds
/// only the others.
fn who(r: &RemoteState, rig: RigId) -> String {
    r.rigs
        .iter()
        .map(|x| (x.rig, &x.name))
        .chain(r.standing.iter().map(|x| (x.rig, &x.name)))
        .chain(r.peers.iter().map(|x| (x.rig, &x.name)))
        .find(|(id, _)| *id == rig)
        .map_or_else(|| "this rig".to_owned(), |(_, n)| n.clone())
}

/// Why the relation with rig `other` cannot be told: *ketunkolo's system clock is not
/// synced*, …
pub fn cant_tell_why(r: &RemoteState, other: &str, reason: &CantTellReason) -> String {
    match reason {
        CantTellReason::NoAudio => "no audio".to_owned(),
        CantTellReason::NoMarks => no_marks(other),
        CantTellReason::NoStream { rig } => no_stream(&who(r, *rig)),
        CantTellReason::LinkDown => link_down(other),
        CantTellReason::MarksLate { by } => marks_late(other, by.0),
        CantTellReason::NotSteady {
            low,
            high,
            line: None,
        } => not_steady(*low, *high),
        CantTellReason::NotSteady {
            low,
            high,
            line: Some(rig),
        } => line_not_steady(&who(r, *rig), *low, *high),
        CantTellReason::MarksKeepBreaking => marks_keep_breaking(other),
        CantTellReason::SystemClockUnsynced { rig, why } => {
            crate::clock::not_corrected_reason(&name_of(r, *rig), *why)
        }
        CantTellReason::SystemClockNotStated { rig } => {
            format!("{}'s system time is not stated", name_of(r, *rig))
        }
        CantTellReason::NotAgainstSystemClock { rig } => {
            format!("{}'s interface timed by its own crystal", name_of(r, *rig))
        }
        CantTellReason::NoCaptureStamps => "no capture times".to_owned(),
        CantTellReason::ClocksDisagree { by } => format!(
            "the system clocks disagree by {}",
            format::clock_offset(by.0)
        ),
        CantTellReason::ClocksAgreeAgain => {
            "the system clocks agree again: inputs wait to re-anchor".to_owned()
        }
        CantTellReason::StampsStopped { rig } => stamps_stopped(&who(r, *rig)),
        CantTellReason::NotAcquired { rig } => not_acquired(&who(r, *rig)),
        CantTellReason::StampsStepped { rig } => stamps_stepped(&who(r, *rig)),
        CantTellReason::ServoSaturated { rig } => servo_saturated(&who(r, *rig)),
        CantTellReason::NotPlaced { rig } => not_placed(&who(r, *rig)),
    }
}

/// The levels-fed figure over the minutes a verdict needs, on both sides of the rule or
/// of both signs: *figure not steady: +0.4 … +3.1 ppm*.
pub fn not_steady(low: f64, high: f64) -> String {
    format!(
        "figure not steady: {} … {} ppm",
        format::signed(low, 1),
        format::signed(high, 1)
    )
}

/// Rig `who`'s own line came and went beyond the rule over the minutes a verdict needs:
/// *ketunkolo's clock wanders +0.4 … +4.0 ppm*.
pub fn line_not_steady(who: &str, low: f64, high: f64) -> String {
    format!(
        "{who}'s clock wanders {} … {} ppm",
        format::signed(low, 1),
        format::signed(high, 1)
    )
}

/// Holes in rig `other`'s timing keep every minute from closing: *ketunkolo's timing keeps
/// breaking off*: a minute of it never comes in.
pub fn marks_keep_breaking(other: &str) -> String {
    format!("{other}'s timing keeps breaking off")
}

/// Rig `other`'s levels carry no timing: *no timing in ketunkolo's levels*.
pub fn no_marks(other: &str) -> String {
    format!("no timing in {other}'s levels")
}

/// *ketunkolo has no audio stream*, *this rig has no audio stream*.
pub fn no_stream(who: &str) -> String {
    format!("{who} has no audio stream")
}

/// *no link to ketunkolo*.
pub fn link_down(other: &str) -> String {
    format!("no link to {other}")
}

/// Marks of rig `other` later than the link offset allows by `by` s; the network or its
/// clock, which the age alone cannot tell apart.
pub fn marks_late(other: &str, by: f64) -> String {
    format!(
        "{other}'s levels arrive {} ms late",
        format::fixed(by * 1e3, 0)
    )
}

/// The relation with the evidence behind it, for the Connection page: an agreement says
/// over how long and what it does not prove (stamps resolve about 2 ppm a minute, which two
/// free crystals can meet), a measurement in progress says why it has no answer yet.
pub fn relation_with_evidence(r: &RemoteState, other: &str, c: &PeerClock) -> String {
    let rel = relation_text(r, other, c);
    let mode = c.tracking.map(|t| t.mode);
    let resampled = format!("{other}'s audio resampled onto this rig's clock from capture stamps");
    match (&c.relation, c.ppm, c.span) {
        (PeerRelation::Tracked, ..) => match mode {
            Some(TrackingMode::Tracking { phase_sd, .. }) => format!(
                "{rel}: {resampled}; phase over minutes {}",
                phase_words(phase_sd.0)
            ),
            Some(TrackingMode::Coasting { since_stamp, .. }) => {
                format!("{rel}: {}, holding the rate", no_stamps_for(since_stamp.0))
            }
            // A phase re-acquire after a gap: the rate holds, the samples are placed anew.
            Some(TrackingMode::Acquiring) => {
                format!("{rel}: placing {other}'s samples again from its stamps")
            }
            _ => format!("{rel}: {resampled}"),
        },
        (PeerRelation::Measuring, ..) if mode.is_some() => {
            format!("{rel} (the clock servo acquiring {other}'s clock)")
        }
        (PeerRelation::Agree, Some(p), Some(span)) => format!(
            "{rel}: {} ppm over the last {} s, both system clocks synced; a lock is not proven \
             below 2 ppm",
            format::signed(p, 1),
            format::fixed(span.0, 0)
        ),
        (PeerRelation::Agree, _, _) => {
            format!("{rel}, both system clocks synced; a lock is not proven below 2 ppm")
        }
        (PeerRelation::Measuring, ..) => {
            format!("{rel} (less than a minute of audio since the stream started)")
        }
        _ => rel,
    }
}

/// Rig `other`'s clock servo, once tracking started for its stream: its re-acquires, and
/// where the relation line does not say it (a held relation shown while the servo is not
/// engaged, or a stop), what the servo does: *clock servo: cm4 +0.1 ppm against this rig, not
/// tracked · 0 re-acquired*.
pub fn servo_line(other: &str, c: &PeerClock) -> Option<String> {
    let t = c.tracking?;
    let rate = |p: f64| format!("{other} {} ppm against this rig", format::signed(p, 1));
    let range = || format!("±{TRACK_RANGE_PPM:.0} ppm");
    let doing = match (c.relation, t.mode) {
        (PeerRelation::Tracked | PeerRelation::Measuring, _) => None,
        (_, TrackingMode::Acquiring) => Some(format!("acquiring {other}'s clock")),
        (_, TrackingMode::Deciding { rate_ppm }) => {
            Some(format!("{}, not tracked yet", rate(rate_ppm)))
        }
        (_, TrackingMode::NotTracked { rate_ppm }) if rate_ppm.abs() >= TRACK_RANGE_PPM => {
            Some(format!(
                "{}, not tracked: beyond the resampler's {}",
                rate(rate_ppm),
                range()
            ))
        }
        (_, TrackingMode::NotTracked { rate_ppm }) => {
            Some(format!("{}, not tracked", rate(rate_ppm)))
        }
        (_, TrackingMode::Saturated { rate_ppm }) => Some(format!(
            "{}, tracked but clamped at the resampler's {}",
            rate(rate_ppm),
            range()
        )),
        (_, TrackingMode::Tracking { rate_ppm, .. }) => {
            Some(format!("{}, tracked", rate(rate_ppm)))
        }
        (
            _,
            TrackingMode::Coasting {
                rate_ppm,
                since_stamp,
                ..
            },
        ) => Some(format!(
            "{}, {}",
            rate(rate_ppm),
            no_stamps_for(since_stamp.0)
        )),
        (_, TrackingMode::SetAside { rate_ppm }) => {
            Some(format!("{}, stamps set aside", rate(rate_ppm)))
        }
    };
    let count = format!("{} re-acquired", t.reacquired);
    Some(match doing {
        Some(d) => format!("clock servo: {d} · {count}"),
        None => format!("clock servo: {count}"),
    })
}

/// What the clock servo of rig `other`'s stream reads of its stamps, once tracking started:
/// how far they scatter about the tracked phase, the bound past which a stamp counts toward
/// a step of them, and how far the placed audio may be off the stamps' line while a rate
/// change is followed (a bound, not a measured error; a delay measured across the rigs is
/// uncertain by it beside the scatter): *clock servo: cm4's stamps scatter ±42 µs · a stamp
/// beyond ±105 µs counts toward a step · placed audio up to 12 µs off the stamps' line*.
/// Bounds not held now show no part.
pub fn servo_stamps_line(other: &str, c: &PeerClock) -> Option<String> {
    use crate::standing::{spread_text, stamp_time};
    let t = c.tracking?;
    let mut parts = vec![spread_text(&format!("{other}'s stamps"), t.spread)];
    parts.extend(
        t.step_bound
            .map(|b| format!("a stamp beyond ±{} counts toward a step", stamp_time(b.0))),
    );
    // Stated to the microsecond: 0 is a bound under half of one, as real as any other.
    parts.extend(t.lag.map(|l| {
        format!(
            "placed audio up to {} off the stamps' line",
            stamp_time(l.0)
        )
    }));
    Some(format!("clock servo: {}", parts.join(" · ")))
}

/// The link to a remote rig in words: *up, 3.1 Mbit/s*, *unreachable*, *ketunkolo has not
/// admitted this rig*, …
pub fn link_text(r: &RemoteRig) -> String {
    match &r.link {
        RemoteLink::Up => format!("up, {}", bit_rate(r.bytes_per_s)),
        link => link_down_text(&r.name, link).unwrap_or_default(),
    }
}

/// The link to rig `name` in [`link_text`]'s words when it is not up; `None` when it is.
pub fn link_down_text(name: &str, link: &RemoteLink) -> Option<String> {
    Some(match link {
        RemoteLink::Up => return None,
        RemoteLink::NotPaired => "not paired: pair the rigs from the app".into(),
        RemoteLink::NoServerKey => {
            "this rig has no server key yet: turn its network on once".into()
        }
        RemoteLink::Connecting => "connecting".into(),
        RemoteLink::NetworkOff => format!("{name} turned its network off; not heard since"),
        RemoteLink::Unreachable { .. } => "unreachable".into(),
        RemoteLink::NotAdmitted => format!("{name} has not admitted this rig"),
        RemoteLink::KeyChanged => {
            format!("{name}'s key changed: pair the rigs again from the app")
        }
        RemoteLink::OtherRig { found } => format!("another rig answers there ({found})"),
    })
}

/// Audio received, `3.1 Mbit/s`.
fn bit_rate(bytes_per_s: f64) -> String {
    format!("{} Mbit/s", format::fixed(bytes_per_s * 8.0 / 1e6, 1))
}

/// Where a remote input's audio stands, `channel` its rig's input: *streaming*, *ketunkolo
/// does not capture in 1 (open it there)*, …
pub fn audio_text(a: RemoteAudio, rig: &str, channel: u16) -> String {
    let n = u32::from(channel) + 1;
    match a {
        RemoteAudio::Waiting => format!("waiting for {rig}"),
        RemoteAudio::OnThisRig => "that input is on this rig".into(),
        RemoteAudio::NoStream => format!("no audio from {rig} (no stream)"),
        RemoteAudio::NotCaptured => format!("{rig} does not capture in {n} (open it there)"),
        RemoteAudio::Replaying => format!("{rig} is replaying a recording"),
        RemoteAudio::RateMismatch { theirs_hz, ours_hz } => {
            format!(
                "{rig} runs {}, this rig {}",
                rate_text(theirs_hz),
                rate_text(ours_hz)
            )
        }
        RemoteAudio::Starting => "starting".into(),
        RemoteAudio::Streaming => "streaming".into(),
    }
}

/// How a remote input's samples are placed against this rig's.
pub fn anchor_text(a: &Anchor) -> &'static str {
    match a {
        Anchor::SystemTime => "by capture time",
        Anchor::Arrival { reason } => match reason {
            ArrivalReason::NoCaptureStamps => "on arrival (no capture times)",
            ArrivalReason::SystemClock => "on arrival (a clock not synced)",
            ArrivalReason::NoStampMap => "on arrival (no clock map yet)",
            ArrivalReason::ClocksDisagree { .. } => "on arrival (clocks disagree)",
        },
    }
}

/// `1 late frame`, `2 late frames`: a count with its noun.
fn counted(n: u64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// A remote input's late frames and slips: `1 late in the last hour · 0 slips`.
pub fn input_counts(st: &RemoteInputStatus) -> String {
    format!(
        "{} late in the last hour · {}",
        st.late_frames_hour,
        counted(u64::from(st.slips), "slip", "slips")
    )
}

/// `ac2 status`'s short form: `1 late in last hour · 0 slips`.
pub fn input_counts_short(st: &RemoteInputStatus) -> String {
    format!(
        "{} late in last hour · {}",
        st.late_frames_hour,
        counted(u64::from(st.slips), "slip", "slips")
    )
}

/// A remote input's state in words, and how it is coloured: problems are said, never only
/// coloured.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputState {
    pub text: String,
    pub tone: InputTone,
}

/// How a remote input's state is coloured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputTone {
    /// Streaming, or on its way.
    Plain,
    /// No audio because its rig was told to stop serving (its network turned off): meant,
    /// so not a fault, yet nothing arrives.
    Warn,
    /// No audio, or audio that cannot be used.
    Fault,
}

impl InputTone {
    /// No audio, or audio that cannot be used, for whatever reason.
    pub fn is_problem(self) -> bool {
        self != Self::Plain
    }
}

/// Remote input `i`'s state: its rig's link first (no audio comes over a link that is not
/// up), then its audio, and while it streams how it is placed and its late frames and slips.
/// `at` gives a wall time as the reader's clock (`None`: the words go without it).
pub fn input_state(
    r: &RemoteState,
    i: &RemoteInput,
    at: &dyn Fn(WallNs) -> Option<String>,
) -> InputState {
    let rig = rig_name(r, i);
    let problem = |text: String| InputState {
        text,
        tone: InputTone::Fault,
    };
    let link = r.rigs.iter().find(|x| x.rig == i.rig).map(|x| &x.link);
    match link {
        Some(RemoteLink::NotPaired) => {
            return problem(format!(
                "not paired with {rig}: add the input again from the app"
            ));
        }
        Some(RemoteLink::NoServerKey) => {
            return problem(format!(
                "no audio from {rig}: this rig has no server key yet (turn its network on \
                 once)"
            ));
        }
        Some(RemoteLink::NetworkOff) => {
            return InputState {
                text: format!(
                    "no audio from {rig}: {rig} turned its network off and is not heard since \
                     (turn it on there)"
                ),
                tone: InputTone::Warn,
            };
        }
        Some(RemoteLink::Unreachable { since }) => {
            return problem(match at(*since) {
                Some(t) => format!("no audio from {rig} (unreachable since {t})"),
                None => format!("no audio from {rig} (unreachable)"),
            });
        }
        Some(RemoteLink::NotAdmitted) => {
            return problem(format!(
                "no audio from {rig}: {rig} has not admitted this rig (add the input again \
                 from the app)"
            ));
        }
        Some(RemoteLink::KeyChanged) => {
            return problem(format!(
                "{rig}'s key changed: pair the rigs again from the app"
            ));
        }
        Some(RemoteLink::OtherRig { .. }) => {
            return problem(format!(
                "no audio from {rig}: another rig answers at its address (pair the rigs again \
                 from the app)"
            ));
        }
        Some(RemoteLink::Connecting) => {
            return InputState {
                text: format!("connecting to {rig}…"),
                tone: InputTone::Plain,
            };
        }
        Some(RemoteLink::Up) | None => {}
    }
    let Some(st) = r.inputs.iter().find(|s| s.slot == i.slot) else {
        return problem(format!("waiting for {rig}"));
    };
    let mut text = audio_text(st.audio, &rig, i.channel);
    let streaming = matches!(st.audio, RemoteAudio::Streaming);
    if let Some(a) = &st.anchor {
        text.push_str(&format!(", {}", anchor_text(a)));
    }
    text.push_str(&format!(" · {}", input_counts(st)));
    let fault = !matches!(st.audio, RemoteAudio::Streaming | RemoteAudio::Starting)
        || (streaming && st.late_frames_hour > 0);
    InputState {
        text,
        tone: if fault {
            InputTone::Fault
        } else {
            InputTone::Plain
        },
    }
}

/// The *Between rigs* block of remote rig `rig` on the Connection page: the relation and
/// why, its last change, the link, then the link offset and what its inputs' audio met
/// (late frames, slips, the least arrival margin).
pub fn rig_block(
    r: &RemoteState,
    rig: &RemoteRig,
    inputs: &[RemoteInput],
    at: &dyn Fn(WallNs) -> Option<String>,
) -> Vec<String> {
    let mut out = vec![format!(
        "{}: {}",
        rig.name,
        relation_with_evidence(r, &rig.name, &rig.clock)
    )];
    out.extend(servo_line(&rig.name, &rig.clock));
    out.extend(servo_stamps_line(&rig.name, &rig.clock));
    if let Some(t) = rig.clock.last_change.and_then(at) {
        out.push(format!("last change {t}"));
    }
    let mut link = format!("link {}", link_text(rig));
    if let RemoteLink::Unreachable { since } = rig.link
        && let Some(t) = at(since)
    {
        link.push_str(&format!(" since {t}"));
    }
    link.push_str(&format!(" · window {} KiB", rig.window / 1024));
    out.push(link);
    let sts: Vec<&RemoteInputStatus> = inputs
        .iter()
        .filter(|i| i.rig == rig.rig)
        .filter_map(|i| r.inputs.iter().find(|s| s.slot == i.slot))
        .collect();
    let mut audio = Vec::new();
    if let Some(o) = r.link_offset {
        audio.push(format!("{} ms link offset", format::fixed(o.0 * 1e3, 0)));
    }
    if !sts.is_empty() {
        let late: u64 = sts.iter().map(|s| u64::from(s.late_frames_hour)).sum();
        let slips: u64 = sts.iter().map(|s| u64::from(s.slips)).sum();
        audio.push(format!("{late} late in the last hour"));
        audio.push(counted(slips, "slip", "slips"));
        let margin = sts
            .iter()
            .filter_map(|s| s.arrival_margin)
            .map(|m| m.0)
            .reduce(f64::min);
        if let Some(m) = margin {
            audio.push(format!("arrival margin {} ms", format::fixed(m * 1e3, 1)));
        }
    }
    if !audio.is_empty() {
        out.push(audio.join(" · "));
    }
    out
}

#[cfg(test)]
mod tests;
