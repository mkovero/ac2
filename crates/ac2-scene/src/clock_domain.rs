//! Which rigs of a list share a sample clock, as a tag on each rig's row and the words
//! behind it: `AGREE`, `FREE`, `TRACKED`, `TIMING`, `UNKNOWN`.
//!
//! A transfer function between two rigs means something only when both count samples on
//! one clock. Three kinds of evidence say whether they do, strongest first:
//!
//! 1. the nominal sample rates: two rates are never one clock;
//! 2. a daemon's own verdict on the stream it takes from the other rig
//!    ([`PeerClock`], the *between rigs* line); where neither rig takes an input from the
//!    other, a daemon's verdict from the paired rig's always-on levels ([`StandingRig`],
//!    the *from levels* line) in its place, `TIMING` until it has one;
//! 3. each rig's sample clock against its own system clock, which compares the two rigs
//!    only while both system clocks are held to a common time closely enough.
//!
//! Neither 2 nor 3 can prove a lock: block stamps resolve about 2 ppm over a minute, and
//! two free crystals can sit that close. Both therefore earn the same tag, `AGREE`, and
//! the tooltip states which of the two the agreement rests on ([`Basis`]).
//!
//! A rig another rig's daemon resamples onto its own clock (`docs/design/tracked-clocks.md`)
//! is its own domain, tagged `TRACKED` with the servo's rate: its clock still differs, and a
//! transfer function across the two runs only because the samples are re-timed.
//!
//! `LOCKED` means a tracked rig whose audio trims the servo on the measurement's signal
//! (`docs/design/tracked-clocks.md` §6, stage 2): its clock still differs and is corrected,
//! the placement checked against the audio itself. No tag reads it before stage 2.

use ac2_proto::model::{
    CantTellReason, ClockBasis, Clocks, NotLockedReason, PeerClock, PeerRelation, RemoteRig,
    RemoteState, SampleClock, StandingRig, SystemClock,
};
use ac2_proto::units::{RigId, WallNs};

use crate::audio::rate_text;
use crate::between_rigs;
use crate::clock::{TimeState, system_clock_text};
use crate::format;
use crate::standing::{self, FROM_LEVELS};

mod evidence;
mod words;
use evidence::pair;

/// How far two sample clocks may read apart and still agree, ppm. Stamps resolve 0.34–0.40
/// ppm (one sd) over a minute, so the difference of two rigs' figures has an sd near 0.55
/// ppm and one clock read twice lands inside ±2 ppm; it is also the bound the daemon's own
/// between-rigs verdict uses, so both kinds of evidence mean the same by *agree*.
pub const AGREE_PPM: f64 = 2.0;

/// The kernel widens its error bound by this much per second without an update from the
/// discipline daemon (Linux `MAXFREQ`, the worst oscillator it assumes), s/s.
const BOUND_GROWTH: f64 = 500e-6;

/// What the app knows about one rig of the list.
#[derive(Debug, Clone, Copy)]
pub struct RigClockFacts<'a> {
    /// The rig's id, when it has stated one; what [`RemoteRig::rig`] of another rig is
    /// matched against.
    pub id: Option<RigId>,
    /// Its display name.
    pub name: &'a str,
    /// Its stream's sample rate, Hz; `None` with no audio stream.
    pub rate_hz: Option<u32>,
    /// Its clocks.
    pub clocks: &'a Clocks,
    /// The rigs its stream takes inputs from, each with the daemon's verdict on the clocks
    /// between the two (`State.remote.rigs`); empty when it takes none or is not known.
    pub between: &'a [RemoteRig],
    /// Its daemon's state of the rigs it is paired with, read for the clocks its levels
    /// show (`State.remote.standing`); `None` when not read.
    pub levels: Option<Levels<'a>>,
}

/// A daemon's standing relations ([`StandingRig`]): the clocks between it and each paired
/// rig from their always-on levels. They stand in for a pair's evidence only where neither
/// rig's stream takes an input from the other: a stream's verdict is the one a
/// measurement across the two rests on.
#[derive(Debug, Clone, Copy)]
pub struct Levels<'a> {
    /// The daemon's remote state, `standing` in it.
    pub remote: &'a RemoteState,
    /// Its wall time now, which the marks' age is read against; `None` while the app does
    /// not know that daemon's clock, which leaves the age out.
    pub now: Option<WallNs>,
}

/// What a group's agreement rests on. Both read `AGREE`: the tooltip says which, and a
/// tag for a proven lock (see the module text) would be earned on top of
/// [`Basis::BetweenRigs`], never on system clocks alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Basis {
    /// Daemons' verdicts on the streams between the group's rigs join all of it.
    BetweenRigs,
    /// At least one rig is joined only by its figure against its system clock.
    SystemClocks,
}

/// Where a rig stands among the rigs of the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Domain {
    /// No audio stream: no sample clock to speak of.
    NoStream,
    /// The only rig with a stream: nothing to compare with.
    NotCompared,
    /// One of a group of rigs whose clocks agree; `index` counts groups in list order of
    /// their first rig.
    Group {
        /// The group.
        index: usize,
        /// What the agreement rests on.
        basis: Basis,
    },
    /// Shown to differ from every other rig with a stream.
    Own,
    /// The evidence does not say.
    CantTell,
}

/// One rig's row tag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DomainTag {
    /// The tag: `AGREE`, `AGREE A`, `FREE`, `TRACKED +7.3 ppm`, `TIMING`, `UNKNOWN`; `None`
    /// where there is nothing to say (no stream, or no other rig to compare with).
    pub tag: Option<String>,
    /// The tooltip: the other rigs of the group and the basis, or what differs, or what is
    /// missing. `None` exactly when `tag` is.
    pub tip: Option<String>,
    /// The same as a value.
    pub domain: Domain,
}

/// Whether two rigs count samples on one clock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SameDomain {
    /// The evidence puts them in one group (see the group's [`Basis`]: agreement within
    /// [`AGREE_PPM`], never a proven lock).
    Yes,
    /// Shown to differ.
    No {
        /// What differs, as a sentence without a full stop.
        reason: String,
    },
    /// The evidence does not say.
    CantTell {
        /// What is missing.
        reason: String,
    },
}

/// The clock domains of a list of rigs: [`clock_domains`]' answer.
#[derive(Debug, Clone, PartialEq)]
pub struct ClockDomains {
    /// One tag per rig, in the order given.
    pub rigs: Vec<DomainTag>,
    names: Vec<String>,
    rates: Vec<Option<u32>>,
    pairs: Vec<Vec<Pair>>,
    /// Per rig: why a chain of agreements it belongs to makes no group.
    broken: Vec<Option<String>>,
    /// Per pair: each standing relation its tag does not rest on, as the tag it would earn
    /// and its line.
    beside: Vec<Vec<Vec<Beside>>>,
}

/// A standing relation beside the verdict a pair's tag rests on: a stream's, or the other
/// daemon's from levels.
#[derive(Debug, Clone, PartialEq)]
struct Beside {
    /// The tag it would earn alone: `AGREE`, `FREE`, `TIMING` or `UNKNOWN`.
    tag: &'static str,
    /// It in words ([`standing::evidence_line_at`]).
    line: String,
}

/// What the evidence says of two rigs; ppm figures are the row rig against the column rig.
#[derive(Debug, Clone, PartialEq)]
enum Pair {
    /// One of them has no stream (or it is the rig itself).
    Skip,
    Agree {
        /// By a daemon's between-rigs verdict.
        direct: bool,
        /// That verdict's figure: ppm, span s.
        figure: Option<(f64, f64)>,
        /// The verdict is from the rigs' levels: what backs it beside the figure (the count,
        /// how long marks have come).
        levels: Option<Vec<String>>,
    },
    /// A daemon's operator states the two run on one sample clock: nothing measured.
    Stated,
    Differ(Differ),
    CantTell(Vec<String>),
    /// A daemon is still measuring the two: no evidence yet, but a verdict is coming.
    Measuring(Vec<String>),
}

#[derive(Debug, Clone, PartialEq)]
enum Differ {
    Rates,
    /// The daemon saw the two sample clocks run apart.
    Cross {
        ppm: f64,
        over: f64,
        /// Seen in the rigs' levels: what backs it.
        levels: Option<Vec<String>>,
    },
    /// The daemon saw one rig's interface run off its own system clock.
    OwnClock {
        who: String,
        ppm: f64,
        /// Seen in the rigs' levels: what backs it.
        levels: Option<Vec<String>>,
    },
    /// The two figures against each rig's system clock differ.
    BySystemClocks {
        ppm: f64,
    },
    /// The daemon of rig `onto` resamples rig `resampled` onto its own clock; `ppm`: its
    /// servo's rate, `resampled` against `onto` (`None` while it places the samples anew).
    Tracked {
        resampled: String,
        onto: String,
        ppm: Option<f64>,
    },
}

impl Pair {
    /// The same seen from the other rig.
    fn mirrored(&self) -> Self {
        match self {
            Self::Agree {
                direct,
                figure,
                levels,
            } => Self::Agree {
                direct: *direct,
                figure: figure.map(|(p, s)| (-p, s)),
                levels: levels.clone(),
            },
            Self::Differ(Differ::Cross { ppm, over, levels }) => Self::Differ(Differ::Cross {
                ppm: -ppm,
                over: *over,
                levels: levels.clone(),
            }),
            Self::Differ(Differ::BySystemClocks { ppm }) => {
                Self::Differ(Differ::BySystemClocks { ppm: -ppm })
            }
            other => other.clone(),
        }
    }
}

/// The clock domains of `rigs`, one tag per rig.
///
/// Groups are rigs joined by agreement, direct or through other rigs, with no two of them
/// shown to differ. Where a chain of agreements holds a pair that differs (A and B within
/// 2 ppm, B and C within 2 ppm, A and C not), the chain is no group: its rigs fall back to
/// the groups the between-rigs verdicts alone make, and the rest read `UNKNOWN`.
///
/// ```
/// use ac2_proto::model::{
///     ClockBasis, Clocks, DeviceClock, DeviceId, RtcState, SampleClock, SystemClock,
/// };
/// use ac2_proto::units::Seconds;
/// use ac2_scene::clock_domain::{RigClockFacts, clock_domains};
///
/// let clocks = Clocks {
///     system: SystemClock::Synced { maxerror_us: 3027 },
///     capture: Some(DeviceClock {
///         device: DeviceId("system".into()),
///         rate: SampleClock::Measured {
///             ppm: 0.2,
///             span: Seconds(59.9),
///             against: ClockBasis::SystemClock,
///         },
///     }),
///     stamp_map: None,
///     stamp_watch: None,
///     rtc: RtcState::NotRead,
/// };
/// let rig = |name, rate_hz| RigClockFacts {
///     id: None,
///     name,
///     rate_hz: Some(rate_hz),
///     clocks: &clocks,
///     between: &[],
///     levels: None,
/// };
/// let d = clock_domains(&[rig("pupu", 96_000), rig("ketunkolo", 96_000), rig("cm4", 48_000)]);
/// assert_eq!(d.rigs[0].tag.as_deref(), Some("AGREE"));
/// assert_eq!(d.rigs[2].tag.as_deref(), Some("FREE"));
/// assert_eq!(
///     d.rigs[2].tip.as_deref(),
///     Some("48 kHz here; pupu and ketunkolo at 96 kHz")
/// );
/// ```
pub fn clock_domains(rigs: &[RigClockFacts<'_>]) -> ClockDomains {
    let n = rigs.len();
    // Each pair is judged once, from its earlier rig, and mirrored for the later one, so the
    // two rigs can never read each other differently.
    let (pairs, beside): (Vec<Vec<Pair>>, Vec<Vec<Vec<Beside>>>) = (0..n)
        .map(|i| {
            (0..n)
                .map(|j| match i.cmp(&j) {
                    std::cmp::Ordering::Less => pair(rigs, i, j),
                    std::cmp::Ordering::Equal => (Pair::Skip, Vec::new()),
                    std::cmp::Ordering::Greater => {
                        let (p, b) = pair(rigs, j, i);
                        (p.mirrored(), b)
                    }
                })
                .unzip()
        })
        .unzip();
    let active: Vec<usize> = (0..n).filter(|&i| rigs[i].rate_hz.is_some()).collect();
    let mut out = ClockDomains {
        rigs: rigs
            .iter()
            .map(|r| DomainTag {
                tag: None,
                tip: None,
                domain: match r.rate_hz {
                    Some(_) => Domain::NotCompared,
                    None => Domain::NoStream,
                },
            })
            .collect(),
        names: rigs.iter().map(|r| r.name.to_owned()).collect(),
        rates: rigs.iter().map(|r| r.rate_hz).collect(),
        pairs,
        broken: vec![None; n],
        beside,
    };
    if active.len() < 2 {
        return out;
    }

    // Groups, each with its basis, in list order of their first rig.
    let mut groups: Vec<(Vec<usize>, Basis)> = Vec::new();
    for chain in components(&active, |a, b| {
        matches!(out.pairs[a][b], Pair::Agree { .. } | Pair::Stated)
    }) {
        let by_verdicts = |a: usize, b: usize| {
            matches!(
                out.pairs[a][b],
                Pair::Agree { direct: true, .. } | Pair::Stated
            )
        };
        let whole = components(&chain, by_verdicts);
        match first_differing(&out.pairs, &chain) {
            None if chain.len() >= 2 => {
                let basis = match whole.len() {
                    1 => Basis::BetweenRigs,
                    _ => Basis::SystemClocks,
                };
                groups.push((chain, basis));
            }
            None => {}
            Some((a, b)) => {
                let why = format!(
                    "the rates agree in a chain within {} ppm, but {}",
                    format::fixed(AGREE_PPM, 0),
                    out.sentence(a, b)
                );
                for part in whole {
                    if part.len() >= 2 && first_differing(&out.pairs, &part).is_none() {
                        groups.push((part, Basis::BetweenRigs));
                    } else {
                        for i in part {
                            out.broken[i] = Some(why.clone());
                        }
                    }
                }
            }
        }
    }
    groups.sort_by_key(|(members, _)| members[0]);

    for (index, (members, basis)) in groups.iter().enumerate() {
        // A group joined by statements alone is the operator's word, not a measurement.
        let stated = members.iter().enumerate().all(|(k, &a)| {
            members[k + 1..]
                .iter()
                .all(|&b| matches!(out.pairs[a][b], Pair::Stated))
        });
        let word = if stated { "STATED" } else { "AGREE" };
        let tag = match groups.len() {
            1 => word.to_owned(),
            _ => format!("{word} {}", group_letter(index)),
        };
        for &i in members {
            out.rigs[i] = DomainTag {
                tag: Some(tag.clone()),
                tip: Some(out.group_tip(i, members, *basis)),
                domain: Domain::Group {
                    index,
                    basis: *basis,
                },
            };
        }
    }
    for &i in &active {
        if matches!(out.rigs[i].domain, Domain::Group { .. }) {
            continue;
        }
        let others = || active.iter().copied().filter(|&j| j != i);
        let alone = others().all(|j| matches!(out.pairs[i][j], Pair::Differ(_)));
        // Resampled onto another rig's clock: its own domain whatever the rest says, and
        // the tag says so with the rate the heading's words would.
        let tracked = others().find_map(|j| match &out.pairs[i][j] {
            Pair::Differ(Differ::Tracked {
                resampled,
                onto,
                ppm,
            }) if *resampled == out.names[i] => Some((onto.clone(), *ppm)),
            _ => None,
        });
        out.rigs[i] = if let Some((onto, ppm)) = tracked {
            DomainTag {
                tag: Some(tracked_tag(ppm)),
                tip: Some(format!("resampled onto {onto}'s clock")),
                domain: Domain::Own,
            }
        } else if alone {
            DomainTag {
                tag: Some("FREE".into()),
                tip: Some(out.own_tip(i, others())),
                domain: Domain::Own,
            }
        } else {
            // Only a wait reads TIMING: anything else missing would still be missing once
            // the measuring ends.
            let waiting = out.broken[i].is_none()
                && others().any(|j| matches!(out.pairs[i][j], Pair::Measuring(_)))
                && others()
                    .all(|j| matches!(out.pairs[i][j], Pair::Measuring(_) | Pair::Differ(_)));
            DomainTag {
                tag: Some(if waiting { "TIMING" } else { "UNKNOWN" }.into()),
                tip: Some(out.cant_tell_tip(i, others())),
                domain: Domain::CantTell,
            }
        };
    }
    out.add_beside();
    out
}

/// What backs a standing verdict in words: its figure as the reporting daemon sees it
/// (named, so it reads the same from either rig), then the count, the marks' age and the
/// rule they are judged by.
struct LevelsWords {
    /// The verdict in a few words, as a rig's line says it ([`standing::state_words`]).
    head: String,
    figure: Option<String>,
    rest: Vec<String>,
}

/// A tracked rig's tag: `TRACKED +7.3 ppm`, the servo's rate as the rig's heading says it.
fn tracked_tag(ppm: Option<f64>) -> String {
    match ppm {
        Some(p) => format!("{} {} ppm", between_rigs::TRACKED, format::signed(p, 1)),
        None => between_rigs::TRACKED.to_owned(),
    }
}

/// A verdict's words with what backs it, said as resting on the levels.
fn with_levels(head: String, details: &[String]) -> String {
    let mut parts = vec![head];
    parts.extend(details.iter().cloned());
    parts.push(FROM_LEVELS.to_owned());
    parts.join(" · ")
}

/// `clock`, `by`'s daemon's relation with `other`, as a pair's evidence; `levels`: it is a
/// standing relation, with what backs it. A stream still measuring is no evidence (the
/// system clocks are judged instead); levels still measuring are a wait for a verdict,
/// since a standing relation is the pair's only evidence where no stream runs.
fn judged(
    by: &RigClockFacts<'_>,
    other: &RigClockFacts<'_>,
    clock: &PeerClock,
    levels: Option<LevelsWords>,
) -> Option<Pair> {
    let id = other.id?;
    // A verdict names one of its two rigs: the remote one by its id, else the measuring one.
    let name = |rig: RigId| if rig == id { other.name } else { by.name };
    let said = |why: String| match &levels {
        None => why,
        Some(w) => {
            let parts: Vec<String> = w.figure.iter().chain(&w.rest).cloned().collect();
            with_levels(why, &parts)
        }
    };
    let rest = levels.as_ref().map(|w| w.rest.clone());
    // The wire figure is the remote rig against the measuring one.
    Some(match &clock.relation {
        PeerRelation::Measuring => match &levels {
            None => return None,
            Some(w) => Pair::Measuring(vec![said(w.head.clone())]),
        },
        PeerRelation::SharedClock => Pair::Stated,
        PeerRelation::Agree => Pair::Agree {
            direct: true,
            figure: clock.ppm.zip(clock.span).map(|(p, s)| (-p, s.0)),
            levels: rest,
        },
        PeerRelation::NotLocked { reason } => Pair::Differ(match reason {
            NotLockedReason::CrossRate { ppm, over } => Differ::Cross {
                ppm: -ppm,
                over: over.0,
                levels: rest.clone(),
            },
            NotLockedReason::OwnClock { rig, ppm } => Differ::OwnClock {
                who: name(*rig).to_owned(),
                ppm: *ppm,
                levels: rest,
            },
            NotLockedReason::OtherRate { .. } => Differ::Rates,
        }),
        // Resampled onto the measuring rig's clock: the two clocks still differ.
        PeerRelation::Tracked => Pair::Differ(Differ::Tracked {
            resampled: other.name.to_owned(),
            onto: by.name.to_owned(),
            ppm: between_rigs::tracked_rate(clock),
        }),
        PeerRelation::CantTell { reason } => Pair::CantTell(vec![said(match reason {
            CantTellReason::NoAudio => format!("no audio between {} and {}", by.name, other.name),
            CantTellReason::NoMarks => between_rigs::no_marks(other.name),
            CantTellReason::NoStream { rig } => between_rigs::no_stream(name(*rig)),
            CantTellReason::LinkDown => between_rigs::link_down(other.name),
            CantTellReason::MarksLate { by: late } => between_rigs::marks_late(other.name, late.0),
            CantTellReason::NotSteady {
                low,
                high,
                line: None,
            } => between_rigs::not_steady(*low, *high),
            CantTellReason::NotSteady {
                low,
                high,
                line: Some(rig),
            } => between_rigs::line_not_steady(name(*rig), *low, *high),
            CantTellReason::MarksKeepBreaking => between_rigs::marks_keep_breaking(other.name),
            CantTellReason::SystemClockUnsynced { rig, why } => {
                crate::clock::not_corrected_reason(name(*rig), *why)
            }
            CantTellReason::SystemClockNotStated { rig } => {
                crate::clock::not_stated_reason(name(*rig))
            }
            CantTellReason::NotAgainstSystemClock { rig } => {
                format!("{}'s interface timed by its own crystal", name(*rig))
            }
            CantTellReason::NoCaptureStamps => {
                format!("{} stamps no capture times", other.name)
            }
            CantTellReason::ClocksDisagree { by: d } => format!(
                "the system clocks of {} and {} disagree by {}",
                by.name,
                other.name,
                format::clock_offset(d.0.abs())
            ),
            CantTellReason::ClocksAgreeAgain => format!(
                "the system clocks of {} and {} agree again: inputs wait to re-anchor",
                by.name, other.name
            ),
            CantTellReason::StampsStopped { rig } => between_rigs::stamps_stopped(name(*rig)),
            CantTellReason::NotAcquired { rig } => between_rigs::not_acquired(name(*rig)),
            CantTellReason::StampsStepped { rig } => between_rigs::stamps_stepped(name(*rig)),
            CantTellReason::ServoSaturated { rig } => between_rigs::servo_saturated(name(*rig)),
            CantTellReason::NotPlaced { rig } => between_rigs::not_placed(name(*rig)),
        })]),
    })
}

/// A rig's sample clock against true time, ppm, as far as its system clock can carry it;
/// else the fact that is missing.
///
/// The figure is against the rig's system clock, so it compares with another rig's only
/// while both system clocks run at one rate over the window measured. The OS states no
/// rate error, only a bound on the offset, and the kernel widens that bound by 500 µs every
/// second it goes without an update from the discipline daemon. A bound under what one
/// window adds (30 ms for a minute) therefore shows the clock was steered within about the
/// window; a wider one allows that it ran on its crystal for all of it (629.5 ms: up to 21
/// minutes unsteered), which makes the figure one against that crystal: no evidence
/// between rigs. The bound also holds the distance to the time source, so a rig synced to a
/// far or poor source is refused as well; that errs to *can't tell*.
fn own_rate(r: &RigClockFacts<'_>) -> Result<f64, String> {
    let name = r.name;
    let (ppm, span) = match r.clocks.capture.as_ref().map(|c| c.rate) {
        None => return Err(format!("{name} reports no sample clock")),
        Some(SampleClock::Measuring) => {
            return Err(format!(
                "{name}'s sample clock is still being measured (less than a minute of audio)"
            ));
        }
        Some(SampleClock::Synthetic) => {
            return Err(format!("{name} plays a recording: no device clock"));
        }
        Some(SampleClock::Measured {
            against: ClockBasis::HostCrystal,
            ..
        }) => {
            return Err(format!("{name}'s interface timed by its own crystal"));
        }
        Some(SampleClock::Measured {
            ppm,
            span,
            against: ClockBasis::SystemClock,
        }) => (ppm, span.0),
    };
    match (TimeState::of(&r.clocks.system), r.clocks.system) {
        (TimeState::NotCorrected(why), _) => Err(crate::clock::not_corrected_reason(name, why)),
        (TimeState::NotStated, _) => Err(crate::clock::not_stated_reason(name)),
        (TimeState::Corrected, SystemClock::Synced { maxerror_us })
            if f64::from(maxerror_us) * 1e-6 > span * BOUND_GROWTH =>
        {
            Err(format!(
                "{name}'s system time is {}: too loose to compare rates between rigs",
                system_clock_text(&r.clocks.system)
            ))
        }
        (TimeState::Corrected, _) => Ok(ppm),
    }
}

/// `of` split into the sets `joined` connects, each in `of`'s order, by first member.
fn components(of: &[usize], joined: impl Fn(usize, usize) -> bool) -> Vec<Vec<usize>> {
    let mut out: Vec<Vec<usize>> = Vec::new();
    let mut seen = vec![false; of.len()];
    for start in 0..of.len() {
        if seen[start] {
            continue;
        }
        seen[start] = true;
        let mut part = vec![start];
        let mut next = 0;
        while next < part.len() {
            let at = part[next];
            next += 1;
            for k in 0..of.len() {
                if !seen[k] && joined(of[at], of[k]) {
                    seen[k] = true;
                    part.push(k);
                }
            }
        }
        part.sort_unstable();
        out.push(part.into_iter().map(|k| of[k]).collect());
    }
    out
}

/// The first two rigs of `set` shown to differ.
fn first_differing(pairs: &[Vec<Pair>], set: &[usize]) -> Option<(usize, usize)> {
    set.iter().enumerate().find_map(|(k, &a)| {
        set[k + 1..]
            .iter()
            .find(|&&b| matches!(pairs[a][b], Pair::Differ(_)))
            .map(|&b| (a, b))
    })
}

/// A group's letter: `A`… in list order; past `Z` its number.
fn group_letter(index: usize) -> String {
    match u8::try_from(index) {
        Ok(i) if i < 26 => char::from(b'A' + i).to_string(),
        _ => (index + 1).to_string(),
    }
}

/// `a`, `a and b`, `a, b and c`.
fn list<'a>(names: impl Iterator<Item = &'a str>) -> String {
    let names: Vec<&str> = names.collect();
    match names.as_slice() {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [head @ .., last] => format!("{} and {last}", head.join(", ")),
    }
}

fn push_new(to: &mut Vec<String>, s: String) {
    if !to.contains(&s) {
        to.push(s);
    }
}

#[cfg(test)]
mod levels_tests;
#[cfg(test)]
mod tests;
