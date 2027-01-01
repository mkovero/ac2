//! The words of a transfer function between two rigs (`docs/design/remote-inputs.md` §5):
//! its pane title naming the remote side, its status lines, the faint-phase verdict of a
//! held result, its pane banner and why while it is stopped, its cue in the measurement list,
//! the basis of its delay readout, and `ac2 status`'s lines. Wherever a cross-rig result
//! appears its clock relation is said next to it, in words.

use ac2_proto::model::{
    Anchor, CrossRigTransfer, CrossTfState, NotLockedReason, PeerRelation, RelockOutcome,
    RemoteRig, RemoteSide, RemoteState, StopWhy,
};

use crate::between_rigs::{cant_tell_why, name_of};
use crate::format;

/// The cross-rig entry of measurement `meas`, if it is one.
pub fn entry(r: &RemoteState, meas: ac2_proto::units::MeasId) -> Option<&CrossRigTransfer> {
    r.transfers.iter().find(|x| x.meas == meas)
}

/// The pane title: *TF 3 · meas from ketunkolo*, *TF 3 · ref from ketunkolo*.
pub fn pane_title(label: &str, x: &CrossRigTransfer, r: &RemoteState) -> String {
    let side = match x.side {
        RemoteSide::Reference => "ref",
        RemoteSide::Measurement => "meas",
    };
    format!("{label} · {side} from {}", name_of(r, x.rig))
}

/// Why it does not average, as the pane says it over the held curve; the verdict stays
/// with the plot chrome hidden. `None` while it averages. A result held from before a
/// re-anchor is said even while the clocks are measured again: the curve on screen is not
/// what the clocks now measure.
pub fn stop_verdict(x: &CrossRigTransfer) -> Option<&'static str> {
    match x.state {
        CrossTfState::Running => None,
        CrossTfState::Stopped { why, held } => Some(match (why, held) {
            (StopWhy::Measuring, false) => "Measuring clocks…: averaging waits",
            (StopWhy::Measuring, true) => "Measuring clocks…: averaging waits · result from before",
            (StopWhy::NotLocked, _) => "Clocks not locked: averaging stopped",
            (StopWhy::CantTell, _) => "Clocks: can't tell: averaging stopped",
            (StopWhy::Placing, false) => "Placing the remote audio…: averaging waits",
            (StopWhy::Placing, true) => {
                "Placing the remote audio…: averaging waits · result from before"
            }
        }),
    }
}

/// The phase is drawn faint (the magnitude stands, as for an independent-epoch trace) under
/// these words: any held result (its time base is not known to hold across the stop,
/// whatever the clocks say now), or a delay that may have moved and waits for the operator.
pub fn faint_phase(x: &CrossRigTransfer) -> Option<&'static str> {
    if let CrossTfState::Stopped { why, held: true } = x.state {
        return Some(match why {
            StopWhy::NotLocked => "clocks not locked",
            StopWhy::CantTell => "clocks: can't tell",
            StopWhy::Measuring => "measuring clocks: result from before",
            StopWhy::Placing => "placing the remote audio: result from before",
        });
    }
    match x.relock.map(|r| r.outcome) {
        Some(RelockOutcome::FindAgain) => Some("delay may have moved: find it again"),
        Some(RelockOutcome::Ambiguous) => Some("delay ambiguous: pick one"),
        _ => None,
    }
}

/// What a passage through a stop did to the delay: *clocks not locked for 3 min 10 s ·
/// delay tracked: 13.41 ms (was 12.38 ms)*. `find`: how the operator runs the delay
/// finder where the words are read (the app's key, `ac2 delay find` on the command line).
pub fn relock_text(x: &CrossRigTransfer, find: &str) -> Option<String> {
    let r = x.relock?;
    let span = format::duration(r.after.0);
    let passage = match r.from {
        StopWhy::NotLocked => format!("clocks not locked for {span}"),
        StopWhy::CantTell => format!("clocks: can't tell for {span}"),
        StopWhy::Measuring => format!("clocks measured again for {span}"),
        // The move, not the wait for it, is what the delay answers for.
        StopWhy::Placing => "remote audio placed anew".to_owned(),
    };
    let delay = match r.outcome {
        RelockOutcome::Tracking => "tracking the delay again…".to_owned(),
        RelockOutcome::Tracked { delay, was } => format!(
            "delay tracked: {} (was {})",
            format::delay(delay.0),
            format::delay(was.0)
        ),
        RelockOutcome::Ambiguous => format!("delay ambiguous: {find} picks"),
        RelockOutcome::FindAgain => format!("delay may have moved: {find}"),
    };
    Some(format!("{passage} · {delay}"))
}

/// What a finished run says when the clocks to `rigs` did not hold through it: *Run 3: the
/// clocks with ketunkolo did not hold through it · its phase and delay may be off*.
pub fn clocks_lost_text(run: &str, rigs: &[String]) -> String {
    format!(
        "{run}: the clocks with {} did not hold through it · its phase and delay may be off",
        rigs.join(", ")
    )
}

/// How a caption's tag that [`clocks_lost_tag`] made ends.
pub(crate) const CLOCKS_LOST: &str = "did not hold";

/// What a stored curve says wherever it is shown when the clocks to `rigs` did not hold
/// through the run that recorded it, or one it was made of: *clocks with ketunkolo did not
/// hold*. `None`: none is known of.
pub fn clocks_lost_tag(rigs: &[String]) -> Option<String> {
    (!rigs.is_empty()).then(|| format!("clocks with {} {CLOCKS_LOST}", rigs.join(", ")))
}

/// A curve's legend `note` with [`clocks_lost_tag`] after it.
pub(crate) fn with_clocks_lost(note: Option<String>, rigs: &[String]) -> Option<String> {
    let said: Vec<String> = note.into_iter().chain(clocks_lost_tag(rigs)).collect();
    (!said.is_empty()).then(|| said.join(" · "))
}

/// The drift cue: *delay drifting 0.30 ms/min*.
fn drift_text(x: &CrossRigTransfer) -> Option<String> {
    x.delay_drift.map(|d| {
        format!(
            "delay drifting {} ms/min",
            format::fixed(d.0.abs() * 1e3, 2)
        )
    })
}

/// The gaps cue: *had 5 gaps in the last minute (48.0 ms missing)*. Each gap restarted the
/// averages, so a result read after them rests on less audio than its settings say.
fn gaps_text(x: &CrossRigTransfer) -> Option<String> {
    x.gaps.map(|g| {
        let n = match g.spans {
            1 => "1 gap".to_owned(),
            n => format!("{n} gaps"),
        };
        format!(
            "had {n} in the last minute ({} missing)",
            format::small_time(g.missing.0)
        )
    })
}

/// The pane's status lines: the clock line first (*clocks agree · ketunkolo*,
/// or why it stopped), then a relock for a minute, a slip, gaps, the drift and late cues.
/// `find`: as for [`relock_text`].
pub fn status_lines(x: &CrossRigTransfer, r: &RemoteState, find: &str) -> Vec<String> {
    let rig = name_of(r, x.rig);
    let mut out = vec![match stop_verdict(x) {
        None => format!("{} · {rig}", running_clock_line(x, r)),
        Some(v) => format!("{v} · {rig}"),
    }];
    out.extend(relock_text(x, find));
    if let Some(s) = x.slip {
        out.push(format!(
            "{rig}'s audio slipped {} · delay moved with it",
            format::slip(s.by.0.abs())
        ));
    }
    if let Some(g) = gaps_text(x) {
        out.push(format!("{rig}'s audio {g} · averages restarted"));
    }
    if let Some(d) = drift_text(x) {
        out.push(format!("{d}: path or clocks"));
    }
    if x.late {
        out.push(late_text(r));
    }
    out
}

/// The clock line of a transfer function that averages. It still averages for a moment
/// after the relation leaves Agree (the gate acts on the audio once it is past the link
/// offset), and then the relation is said in its few words, not the agreement it no longer
/// has; the reason is the stop's banner a moment later.
fn running_clock_line(x: &CrossRigTransfer, r: &RemoteState) -> String {
    let name = name_of(r, x.rig);
    match r.rigs.iter().find(|g| g.rig == x.rig).map(|g| &g.clock) {
        Some(c)
            if matches!(
                c.relation,
                PeerRelation::Agree | PeerRelation::SharedClock | PeerRelation::Tracked
            ) =>
        {
            crate::between_rigs::relation_text(r, &name, c)
        }
        // The line ends in the rig's name, so the rates go without it.
        Some(c) => match c.relation {
            PeerRelation::NotLocked {
                reason: NotLockedReason::OtherRate { theirs_hz, ours_hz },
            } => format!(
                "CLOCKS NOT LOCKED: {} against this rig's {}",
                crate::audio::rate_text(theirs_hz),
                crate::audio::rate_text(ours_hz)
            ),
            _ => crate::between_rigs::relation_short(&name, &c.relation),
        },
        // The remote state holds no relation for the rig: that much is known, not why.
        None => "CLOCKS: CAN'T TELL (no clock reading)".into(),
    }
}

/// *link offset too small: raise Wait for remote inputs (now 10 ms)*.
fn late_text(r: &RemoteState) -> String {
    let now = r
        .link_offset
        .map(|o| format!(" (now {})", format::ms(o.0, 0)))
        .unwrap_or_default();
    format!("link offset too small: raise Wait for remote inputs{now}")
}

/// Why the clocks stop it, and the fix where one helps: the detail of its pane banner and a
/// line of `ac2 status -v`. `ours`: this rig's name. `None` while it averages or only waits
/// for the clocks to be measured.
pub fn banner(label: &str, x: &CrossRigTransfer, r: &RemoteState, ours: &str) -> Option<String> {
    let rig = r.rigs.iter().find(|g| g.rig == x.rig)?;
    let theirs = &rig.name;
    let CrossTfState::Stopped { why, .. } = x.state else {
        return None;
    };
    match (why, rig.clock.relation) {
        (StopWhy::Measuring | StopWhy::Placing, _) => None,
        (StopWhy::NotLocked, PeerRelation::NotLocked { reason }) => Some(match reason {
            NotLockedReason::CrossRate { ppm, .. } => format!(
                "{label} stopped: clocks {} ppm apart · lock both to one reference",
                format::signed(ppm, 1)
            ),
            // One rig's interface against its own host: its crystal, or a host whose
            // discipline wanders, not the two rigs against each other.
            NotLockedReason::OwnClock { rig: who, ppm } => {
                let who = if who == x.rig { theirs.as_str() } else { ours };
                format!(
                    "{label} stopped: {who}'s interface runs {} ppm off · lock it to its host's \
                     reference",
                    format::signed(ppm, 1)
                )
            }
            NotLockedReason::OtherRate {
                theirs_hz: t,
                ours_hz: o,
            } => format!(
                "{label} stopped: {}.",
                crate::between_rigs::other_rate(theirs, t, o)
            ),
        }),
        (StopWhy::NotLocked, _) => Some(format!(
            "{label} stopped: clocks not locked · lock both to one reference"
        )),
        (StopWhy::CantTell, PeerRelation::CantTell { reason }) => Some(format!(
            "{label} stopped: can't tell the clocks: {}",
            cant_tell_why(r, theirs, &reason)
        )),
        (StopWhy::CantTell, _) => Some(format!("{label} stopped: can't tell the clocks")),
    }
}

/// Its short cue in the measurement list, so it shows with its pane closed: *clocks* while
/// the clocks stop it, else the slip, gaps, drift or late cue.
pub fn list_cue(x: &CrossRigTransfer) -> Option<String> {
    match x.state {
        CrossTfState::Stopped {
            why: StopWhy::NotLocked | StopWhy::CantTell,
            ..
        } => return Some("clocks".into()),
        CrossTfState::Stopped {
            why: StopWhy::Measuring,
            ..
        } => return Some("measuring clocks…".into()),
        CrossTfState::Stopped {
            why: StopWhy::Placing,
            ..
        } => return Some("placing its audio…".into()),
        CrossTfState::Running => {}
    }
    if matches!(
        x.relock.map(|r| r.outcome),
        Some(RelockOutcome::FindAgain | RelockOutcome::Ambiguous)
    ) {
        return Some("delay may have moved".into());
    }
    if let Some(s) = x.slip {
        return Some(format!("audio slipped {}", format::slip(s.by.0.abs())));
    }
    if let Some(g) = x.gaps {
        return Some(match g.spans {
            1 => "audio had 1 gap".to_owned(),
            n => format!("audio had {n} gaps"),
        });
    }
    if let Some(d) = drift_text(x) {
        return Some(d);
    }
    x.late.then(|| "link offset too small".into())
}

/// The two rigs a delay was found between and how the remote one's audio was placed, which
/// decides what the delay holds besides the path between the two captures.
///
/// Placed by system time, samples captured at the same system time are paired: the offset
/// between the two system clocks is in it, the network is not. Placed on arrival, a block
/// is paired with what this rig captured when it came in: the network's transit is in it
/// (added where the measurement is remote, taken off where the reference is),
/// and no clock offset, since the remote rig's clock was not read. The link offset is in
/// neither: this rig's own audio is held back as long.
#[derive(Clone, Debug, PartialEq)]
pub struct DelayBetween {
    /// This rig's name.
    pub ours: String,
    /// The remote rig's.
    pub theirs: String,
    /// How the remote input was placed; `None` before it was.
    pub anchor: Option<Anchor>,
}

impl DelayBetween {
    /// The delay of `x`, measured by the rig named `ours`.
    pub fn new(x: &CrossRigTransfer, r: &RemoteState, ours: &str) -> Self {
        Self {
            ours: ours.to_owned(),
            theirs: name_of(r, x.rig),
            anchor: x.anchor,
        }
    }

    /// The delay with its basis: *12.38 ms · includes the clock offset between pupu and
    /// ketunkolo (not measured)*, placed on arrival *12.38 ms · off by the network transit
    /// from ketunkolo (not measured)*: longer by it with the measurement remote, shorter with
    /// the reference.
    pub fn basis(&self, delay_s: f64) -> String {
        let delay = format::delay(delay_s);
        let Self { ours, theirs, .. } = self;
        match self.anchor {
            Some(Anchor::Arrival { .. }) => {
                format!("{delay} · off by the network transit from {theirs} (not measured)")
            }
            Some(Anchor::SystemTime) | None => {
                format!(
                    "{delay} · includes the clock offset between {ours} and {theirs} (not measured)"
                )
            }
        }
    }

    /// [`Self::basis`] for a page with room to say what the delay does not hold.
    pub fn basis_long(&self, delay_s: f64) -> String {
        format!("{}{}", self.basis(delay_s), self.not_the_link())
    }

    /// [`Self::basis_long`] in short, for a line that names the rigs elsewhere: *12.38 ms ·
    /// incl. the rigs' clock offset (not measured), not the link offset*.
    pub fn basis_short(&self, delay_s: f64) -> String {
        let holds = match self.anchor {
            Some(Anchor::Arrival { .. }) => "off by the network transit",
            Some(Anchor::SystemTime) | None => "incl. the rigs' clock offset",
        };
        format!(
            "{} · {holds} (not measured){}",
            format::delay(delay_s),
            self.not_the_link()
        )
    }

    fn not_the_link(&self) -> &'static str {
        match self.anchor {
            Some(_) => ", not the link offset",
            None => "",
        }
    }
}

/// The clocks between this rig and remote rig `rig`, for that rig's heading in the
/// measurement list, and whether it is a warning: *clocks agree*, *measuring clocks…*,
/// *TRACKED +7.3 ppm* (the servo's rate; resampled, so no warning), or as a warning
/// *CLOCKS NOT LOCKED +5.6 ppm*, *CLOCKS: CAN'T TELL*, and a link offset too small for a
/// transfer function on it. A warning is said in capitals: a heading has one colour.
pub fn clock_words(r: &RemoteState, rig: &RemoteRig) -> (String, bool) {
    match rig.clock.relation {
        PeerRelation::NotLocked { reason } => match reason {
            NotLockedReason::CrossRate { ppm, .. } | NotLockedReason::OwnClock { ppm, .. } => (
                format!("CLOCKS NOT LOCKED {} ppm", format::signed(ppm, 1)),
                true,
            ),
            NotLockedReason::OtherRate {
                theirs_hz: theirs,
                ours_hz: ours,
            } => (
                format!(
                    "CLOCKS NOT LOCKED: {}",
                    crate::between_rigs::other_rate(&rig.name, theirs, ours)
                ),
                true,
            ),
        },
        PeerRelation::CantTell { .. } => (
            crate::between_rigs::relation_text(r, &rig.name, &rig.clock),
            true,
        ),
        _ if r.transfers.iter().any(|x| x.rig == rig.rig && x.late) => {
            ("LINK OFFSET TOO SMALL".into(), true)
        }
        PeerRelation::Measuring => ("measuring clocks…".into(), false),
        PeerRelation::Agree => ("clocks agree".into(), false),
        PeerRelation::SharedClock => (crate::between_rigs::SHARED_CLOCK.into(), false),
        PeerRelation::Tracked => (crate::between_rigs::tracked_words(&rig.clock), false),
    }
}

/// The clock line a pane's title carries while the transfer function averages on clocks
/// that agree or on a rig resampled onto this one: *clocks agree · ketunkolo*, *TRACKED +7.3
/// ppm · cm4*. Otherwise the pane's banner and the rig's heading in the list say it, and the
/// title says nothing it would contradict.
pub fn caption(x: &CrossRigTransfer, r: &RemoteState) -> Option<String> {
    if !matches!(x.state, CrossTfState::Running) {
        return None;
    }
    let clock = &r.rigs.iter().find(|g| g.rig == x.rig)?.clock;
    let words = match clock.relation {
        PeerRelation::Agree => "clocks agree".to_owned(),
        PeerRelation::SharedClock => crate::between_rigs::SHARED_CLOCK.to_owned(),
        PeerRelation::Tracked => crate::between_rigs::tracked_words(clock),
        _ => return None,
    };
    Some(format!("{words} · {}", name_of(r, x.rig)))
}

/// A line of a cross-rig transfer function's banner strip on its pane: its stop verdict
/// (which stays with the plot chrome hidden), the relock, slip, drift and late cues.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaneBanner {
    pub text: String,
    /// Why, and what to do.
    pub detail: Option<String>,
    /// A warning (the operator has something to do or the result is held); else a note.
    pub warn: bool,
}

/// The banner lines of the pane showing cross-rig transfer function `x` (`label` its name,
/// `ours` this rig's name, `find` as for [`relock_text`]).
pub fn pane_banners(
    label: &str,
    x: &CrossRigTransfer,
    r: &RemoteState,
    ours: &str,
    find: &str,
) -> Vec<PaneBanner> {
    let rig = name_of(r, x.rig);
    let mut out = Vec::new();
    if let (Some(v), CrossTfState::Stopped { why, held }) = (stop_verdict(x), x.state) {
        // A clock servo started on the rig: it is the servo that is waited for, which a
        // rate re-acquire restarts long after the stream's first minute.
        let servo = r
            .rigs
            .iter()
            .any(|g| g.rig == x.rig && g.clock.tracking.is_some());
        let why_text = match why {
            StopWhy::Measuring if servo => Some(format!("the clock servo acquiring {rig}'s clock")),
            StopWhy::Measuring => Some(format!("under a minute of audio from {rig} yet")),
            _ => banner(label, x, r, ours),
        };
        // What stands on the plot: a held result's phase is drawn faint. A verdict that waits
        // already names a held result.
        let kept = match (why, held) {
            (StopWhy::Measuring | StopWhy::Placing, true) => None,
            (_, true) => Some("result from before, phase faint"),
            (_, false) => Some("no result from before"),
        };
        let detail = match (why_text, kept) {
            (Some(w), Some(k)) => Some(format!("{w} · {k}")),
            (w, k) => w.or(k.map(str::to_owned)),
        };
        out.push(PaneBanner {
            text: v.to_owned(),
            detail,
            warn: !matches!(why, StopWhy::Measuring | StopWhy::Placing),
        });
    }
    if let Some(t) = relock_text(x, find) {
        let asks = matches!(
            x.relock.map(|r| r.outcome),
            Some(RelockOutcome::FindAgain | RelockOutcome::Ambiguous)
        );
        out.push(PaneBanner {
            text: t,
            detail: asks.then(|| format!("{find} finds the delay · phase faint until then")),
            warn: asks,
        });
    }
    if let Some(s) = x.slip {
        out.push(PaneBanner {
            text: format!(
                "{rig}'s audio slipped {} · delay moved with it",
                format::slip(s.by.0.abs())
            ),
            detail: None,
            warn: false,
        });
    }
    if let Some(g) = gaps_text(x) {
        out.push(PaneBanner {
            text: format!("{rig}'s audio {g} · averages restarted"),
            detail: None,
            warn: false,
        });
    }
    if let Some(d) = drift_text(x) {
        out.push(PaneBanner {
            text: format!("{d}: path or clocks"),
            detail: Some("delay moved over 0.05 ms a minute for two minutes".into()),
            warn: false,
        });
    }
    if x.late {
        out.push(PaneBanner {
            text: late_text(r),
            detail: Some(format!(
                "audio from {rig} arrives late · Settings › Connection"
            )),
            warn: true,
        });
    }
    out
}

/// The Connection page's link offset control, as `late_text` names it.
pub const LINK_OFFSET: &str = "Wait for remote inputs";

/// The link offset control's line: *Wait for remote inputs (link offset): 30 ms*, or
/// *…: default (10 ms)*. `set`: the stream's own setting; `r`: what the daemon runs. A set
/// value below the least that works is raised to it by the daemon (below it every remote
/// sample is late), and then the line says both: *1 ms set · 17 ms in force, the least
/// that works*.
pub fn link_offset_line(set: Option<ac2_proto::units::Seconds>, r: &RemoteState) -> String {
    let v = match (set, r.link_offset) {
        (Some(s), Some(o)) if o.0 > s.0 && format::ms(o.0, 0) != format::ms(s.0, 0) => format!(
            "{} set · {} in force, the least that works",
            format::ms(s.0, 0),
            format::ms(o.0, 0)
        ),
        (Some(s), _) => format::ms(s.0, 0),
        (None, Some(o)) => format!("default ({})", format::ms(o.0, 0)),
        (None, None) => "default".to_owned(),
    };
    format!("{LINK_OFFSET} (link offset): {v}")
}

/// `ac2 status`'s short form: `link offset 15 ms`, whether set or the daemon's default.
pub fn link_offset_short(set: Option<ac2_proto::units::Seconds>, r: &RemoteState) -> String {
    let v = match (set, r.link_offset) {
        (Some(s), Some(o)) if o.0 > s.0 && format::ms(o.0, 0) != format::ms(s.0, 0) => format!(
            "{} set, {} in force",
            format::ms(s.0, 0),
            format::ms(o.0, 0)
        ),
        (Some(s), _) => format::ms(s.0, 0),
        (None, Some(o)) => format::ms(o.0, 0),
        (None, None) => "default".to_owned(),
    };
    format!("link offset {v}")
}

/// What the link offset control asks while it is typed.
pub const LINK_OFFSET_PROMPT: &str =
    "Wait for remote inputs (a time up to 500 ms, e.g. 20ms, or default):";

/// The longest link offset the daemon takes: audio meeting a remote input waits this long
/// at most.
pub const LINK_OFFSET_MAX_S: f64 = 0.5;

/// A typed link offset: `20ms`, `20` (a bare number reads as ms, as the delay field reads
/// it), or `default` (`None`: the least that works).
pub fn parse_link_offset(s: &str) -> Result<Option<f64>, String> {
    use crate::unit_text::{Time, UnitText};
    let t = s.trim();
    if t.is_empty() || t.eq_ignore_ascii_case("default") {
        return Ok(None);
    }
    let Time(sec) = Time::parse_text(t, Some("ms")).map_err(|e| e.0)?;
    if sec.0 <= 0.0 || sec.0 > LINK_OFFSET_MAX_S {
        return Err(format!(
            "{t}: the link offset is above 0 and at most 500 ms (or default)"
        ));
    }
    Ok(Some(sec.0))
}

/// The toast after the link offset is set: the stream reopens, its remote inputs anchor
/// again.
pub fn link_offset_toast(offset_s: Option<f64>) -> String {
    let v = offset_s.map_or_else(|| "default".to_owned(), |s| format::ms(s, 0));
    format!("link offset {v}: the remote inputs anchor again, their averages restart")
}

#[cfg(test)]
#[path = "cross_rig_tests.rs"]
mod tests;
