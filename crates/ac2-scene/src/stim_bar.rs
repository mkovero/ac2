//! The stimulus bar along the window's bottom edge: what the generator of the rig shown is
//! doing, what it plays (or would play on the next Space) and where, at what level, and
//! what Space and Enter do next.
//!
//! One row, its fields in a fixed order so the eye finds each where it was: the rig (with
//! several held), the state badge, the signal, the signal's second setting (a sine's
//! frequency, a noise's band, a periodic noise's period, a sweep's range), the level with
//! the max level beside it, the outputs, the running time, who else holds the generator,
//! and at the right end the key hint, the other rigs' chips and the stop. The whole bar
//! carries an edge in the state's colour, so an armed or sounding generator is seen from
//! across the room without reading a word.

use ac2_proto::model::{BandLimit, EssSpec, OutputSetup, Signal};
use ac2_proto::units::Dbfs;

use crate::format;
use crate::stimulus::{Elsewhere, SignalKind};
use crate::top_bar::Tone;

mod gens;
mod narrow;
mod source;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_gens;
mod texts;
mod values;
pub use gens::*;
pub use source::*;
pub use texts::*;
pub use values::*;

/// The generator of the rig shown, as the badge says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StimState {
    Off,
    /// Arm requested.
    Arming,
    /// Armed and silent.
    Armed,
    /// Fire requested: it may already sound.
    FirePending,
    Firing,
    /// Stop requested.
    Stopping,
}

impl StimState {
    /// The state's word, in capitals so it reads apart from the fields beside it.
    pub fn badge(self) -> &'static str {
        match self {
            StimState::Off => "STIM OFF",
            StimState::Arming => "ARMING…",
            StimState::Armed => "ARMED",
            StimState::FirePending => "FIRE…",
            StimState::Firing => "▶ FIRING",
            StimState::Stopping => "STOPPING…",
        }
    }

    /// Armed, playing or on the way to either: nothing about it is off.
    pub fn live(self) -> bool {
        !matches!(self, StimState::Off | StimState::Stopping)
    }

    /// It may sound: a fire on its way is treated as sounding, since it may already.
    pub fn sounding(self) -> bool {
        matches!(self, StimState::FirePending | StimState::Firing)
    }
}

/// What Space and Enter do now, as the app reads its own stimulus: the one source of the
/// keys the bar offers and of what a click on the badge does, so neither ever offers a key
/// that does something else.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StimKeys {
    /// Neither acts on it: an arm or a stop on its way, another client's stimulus, a run
    /// done playing, or a window has the keys.
    None,
    /// Off: Space arms what the bar shows.
    Off,
    Armed,
    /// The noise or sine plays or is about to.
    Playing,
    /// A sweep or dynamics run plays or is about to: a second Space or Enter must not
    /// discard it, so only Esc ends it.
    Run,
}

/// What the badge stands for besides the generator's state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarLink {
    /// No daemon answers for the rig shown: nothing can be armed.
    NotConnected,
    /// Connected, no audio stream open: nothing can sound.
    NoStream,
    Ready,
}

/// What the signal fields say.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Plays<'a> {
    /// The generator: its signal as sent (a sine on the bin it plays), its band (noise
    /// only).
    Generator {
        signal: Signal,
        band: Option<BandLimit>,
    },
    /// A run of the sweep measurement `name`.
    Sweep {
        name: &'a str,
        sweep: EssSpec,
        repeats: u8,
    },
    /// The sweep view with no sweep measurement: Space asks for one.
    NoSweep,
    /// A loopback detection's burst: no level or outputs of the generator's.
    Detection,
    /// A run whose sweep is not known here (another client's, before its sweep run is):
    /// level and outputs only.
    Run,
}

/// A field of the bar that is typed into.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarField {
    Level,
    Freq,
    Band,
    Period,
}

/// A menu of the bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarMenu {
    Signal,
    Outputs,
}

/// The field being typed into: what is typed so far, and why Enter refused it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Typing<'a> {
    pub field: BarField,
    pub text: &'a str,
    pub error: Option<&'a str>,
}

/// What the bar is built from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BarInputs<'a> {
    pub link: BarLink,
    pub state: StimState,
    /// More than one rig held: the rig shown, by name.
    pub rig: Option<&'a str>,
    pub plays: Plays<'a>,
    pub level: Dbfs,
    /// The rig's max level, once known.
    pub ceiling: Option<Dbfs>,
    /// Zero-based outputs, named by the rig's `labels` where it has them.
    pub outputs: &'a [u16],
    pub labels: &'a [OutputSetup],
    /// The open stream's sample rate, for a period in seconds.
    pub rate_hz: Option<u32>,
    pub keys: StimKeys,
    /// Off: what Space does, long and short ([`crate::stimulus::hint`]).
    pub next: Option<(&'a str, &'a str)>,
    /// Seconds since it started sounding.
    pub running_s: Option<f64>,
    /// A run's step and time left, as its progress says them.
    pub run: Option<(&'a str, Option<&'a str>)>,
    /// What a stop leaves of the run.
    pub run_stop: RunStop,
    /// The rigs not shown that are armed or playing.
    pub elsewhere: &'a [Elsewhere],
    /// The other armed or playing generators of the rig shown: the bar shows one
    /// generator (the focused measurement's, else the selected one's, else this client's
    /// ad-hoc one), these get a chip each.
    pub others: &'a [OtherGen<'a>],
    /// The stop-anywhere key.
    pub stop_key: &'a str,
    /// A window has the keys and the mouse: nothing in the bar takes either.
    pub window: bool,
    /// On a sweep, dynamics or level-steps view with nothing armed: the fields show the measurement's settings,
    /// which its own dialog edits.
    pub meas_idle: bool,
    /// A sweep or dynamics run is set up: its signal holds until the set-up ends.
    pub plan: bool,
    /// A dynamics run is set up: it plays its bursts at their own levels on its own
    /// outputs, so the level and outputs wait for it too.
    pub run_levels: bool,
    /// A run that plays a list of levels (a sweep with several, a level-steps run): the
    /// level field shows the list ([`levels_text`]) and edits nothing, its dialog does.
    pub levels: Option<&'a str>,
    /// A sine's frequency and bin lock as shown ([`crate::bin_lock::shown`]): its
    /// frequency field reads the frequency played and the lock item beside it says how.
    /// `None` when the bar shows no sine of the generator's own.
    pub lock: Option<&'a crate::bin_lock::LockShown>,
    pub typing: Option<Typing<'a>>,
    /// The keys that open the signal menu and type the level, for the fields' tips.
    pub signal_key: &'a str,
    pub level_key: &'a str,
    /// Whose settings the bar shows.
    pub source: BarSource<'a>,
}

/// A field as drawn: its text, its tooltip, and what is typed into it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Field {
    pub text: String,
    pub tip: String,
    /// Clicked (or a key) opens it for typing, or opens its menu.
    pub editable: bool,
    /// Being typed into: the text so far (drawn with a caret) and a refusal.
    pub typing: Option<(String, Option<String>)>,
}

/// The second field's meaning, for the click and the wheel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Second {
    Freq,
    Band,
    Period,
    /// A sweep's range and length: read only, the measurement's dialog edits them.
    Sweep,
}

/// The bar.
#[derive(Clone, Debug, PartialEq)]
pub struct StimBar {
    /// `pupu`, with several rigs held.
    pub rig: Option<String>,
    pub badge: String,
    pub badge_tone: Tone,
    /// Drawn on a filled plate (armed amber, sounding red).
    pub badge_filled: bool,
    pub badge_tip: String,
    /// A click on the badge does what Space would: arm, disarm or stop, never fire.
    pub badge_clickable: bool,
    /// The measurement whose stimulus the bar shows ([`source`]), beside the badge.
    pub source: Option<Field>,
    /// The measurement's name alone, for a narrow bar.
    pub source_short: Option<String>,
    /// The characters the source's cell holds ([`SOURCE_CHARS`], narrow
    /// [`SOURCE_SHORT_CHARS`]): its width never moves the fields after it.
    pub source_chars: usize,
    /// The colour of the bar's top edge: `None` while nothing is live.
    pub edge: Option<Tone>,
    pub signal: Field,
    pub second: Option<(Second, Field)>,
    /// A sine's bin lock (`on bin`, `as typed`, …): a click turns it on or off.
    pub lock: Option<Field>,
    pub level: Field,
    /// `max −10.0 dBFS`, dim beside the level.
    pub max: Option<String>,
    /// The level's step buttons' faces and tips.
    pub minus_text: &'static str,
    pub minus_tip: &'static str,
    pub plus_text: &'static str,
    pub plus_tip: &'static str,
    pub minus: bool,
    pub plus: bool,
    pub outputs: Field,
    /// The level, its steps, the max and the outputs are shown: not for a loopback
    /// detection's burst, which plays none of the generator's.
    pub settings: bool,
    /// `out 1, 2`: what a narrow bar shows for the outputs.
    pub outputs_short: String,
    /// `0:42` while it sounds; a run's `sweep 1 of 2 · about 4 s left`.
    pub running: Option<String>,
    /// `▶ Fire: Enter` while armed by this app: the mouse's way to fire, at the bar's
    /// right end, away from the badge so a double click never arms and fires.
    pub fire: Option<&'static str>,
    pub hint: Option<String>,
    pub hint_tip: String,
    /// `(text, playing)` per rig not shown, armed or playing.
    pub chips: Vec<(String, bool)>,
    /// A chip per other armed or playing generator of the rig shown.
    pub gen_chips: Vec<GenChip>,
    /// The generator chips as one `+N` on a narrow bar ([`Self::narrowed`]).
    pub gen_more: Option<MoreChip>,
    /// `■ Stop: Shift+Esc` while anything is live.
    pub stop: Option<String>,
    pub stop_tip: String,
}

/// The stop where the bar has no room for its key.
pub const SHORT_STOP: &str = "■ Stop";

/// The signal menu's rows: each kind by name.
pub fn signal_menu() -> [(SignalKind, &'static str); 4] {
    SignalKind::ALL.map(|k| (k, k.menu_name()))
}

/// What an output of a stream whose outputs are graph ports (JACK) was connected to at
/// open: only the stimulus outputs and the loopback output reach the device, so another
/// one ticked plays into nothing until the stream is opened with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputNote {
    Stimulus,
    Loopback,
    NotConnected,
}

impl OutputNote {
    pub fn text(self) -> &'static str {
        match self {
            OutputNote::Stimulus => "stimulus output",
            OutputNote::Loopback => "loopback",
            OutputNote::NotConnected => "not connected at open",
        }
    }
}

/// The open stream's outputs connected at open, on a backend whose outputs are graph ports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Connected<'a> {
    pub stimulus: &'a [u16],
    pub loopback: Option<u16>,
}

/// A row of the outputs menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutputRow {
    pub channel: u16,
    /// As the bar names it.
    pub name: String,
    /// The shown generator plays on it.
    pub ticked: bool,
    pub note: Option<OutputNote>,
    /// Another generator plays on it: the row is greyed and not tickable, this its hover
    /// (`out 3 plays Pink PA's generator`).
    pub owner: Option<String>,
}

/// The outputs menu's rows: every output of the open stream by name, in order, ticked
/// when the shown generator plays on it. `connected`: on a graph-port backend, what was
/// connected at open; `owned`: outputs another generator plays on, by its measurement's
/// name (`None`: an ad-hoc generator). An output the shown generator plays on is its own,
/// ticked, never greyed.
pub fn output_rows(
    channels: &[u16],
    labels: &[OutputSetup],
    ticked: &[u16],
    connected: Option<Connected<'_>>,
    owned: &[(u16, Option<&str>)],
) -> Vec<OutputRow> {
    channels
        .iter()
        .map(|&c| {
            let name = crate::rig::stimulus_outputs(&[c], labels);
            let ticked = ticked.contains(&c);
            let owner = owned
                .iter()
                .find(|(o, _)| *o == c)
                .filter(|_| !ticked)
                .map(|(_, by)| match by {
                    Some(n) => format!("{name} plays {n}'s generator"),
                    None => format!("{name} plays an {ADHOC}"),
                });
            let note = connected.map(|k| {
                if k.loopback == Some(c) {
                    OutputNote::Loopback
                } else if k.stimulus.contains(&c) {
                    OutputNote::Stimulus
                } else {
                    OutputNote::NotConnected
                }
            });
            OutputRow {
                channel: c,
                name,
                ticked,
                note,
                owner,
            }
        })
        .collect()
}

/// The outputs by number: `out 1, 2`, `no output`.
fn outputs_short(outputs: &[u16]) -> String {
    if outputs.is_empty() {
        return NO_OUTPUT.to_owned();
    }
    crate::rig::stimulus_outputs(outputs, &[])
}

/// No output ticked: nothing can be armed.
pub const NO_OUTPUT: &str = "no output";

/// The badge's word for the link and the state.
fn badge(i: &BarInputs<'_>) -> (String, Tone, bool) {
    let s = i.state;
    match i.link {
        BarLink::NotConnected => ("NOT CONNECTED".to_owned(), Tone::Dim, false),
        BarLink::NoStream if !s.live() => ("NO STREAM".to_owned(), Tone::Dim, false),
        _ => {
            let (tone, filled) = match state_tone(s) {
                Some(t) => (t, true),
                None => (Tone::Dim, false),
            };
            (s.badge().to_owned(), tone, filled)
        }
    }
}

/// The state's colour, through the one mapping the list's rows share ([`gen_tone`]).
fn state_tone(s: StimState) -> Option<Tone> {
    match s {
        StimState::Off | StimState::Stopping => None,
        StimState::Arming | StimState::Armed => gen_tone(true, false),
        StimState::FirePending | StimState::Firing => gen_tone(true, true),
    }
}

/// Armed: what the keys do.
pub const ARMED_KEYS: &str = "Space disarms";
/// The fire button while armed.
pub const FIRE: &str = "▶ Fire: Enter";
/// Its hover.
pub const FIRE_TIP: &str = "plays what is armed";
/// The level's step buttons.
pub const MINUS: &str = "−";
pub const MINUS_TIP: &str = "1 dB down";
pub const PLUS: &str = "+";
pub const PLUS_TIP: &str = "1 dB up, to the max level";
/// The caret after what is typed into a field.
pub const CARET: &str = "▏";
/// A key not bound, as a tip names it.
pub const NO_KEY: &str = "—";
/// Playing or about to: what the keys do.
pub const PLAYING_KEYS: &str = "Space or Enter stops";
/// What a stop leaves of a run playing or about to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RunStop {
    /// Nothing: a sweep of one level, a dynamics run.
    #[default]
    Discards,
    /// The levels finished: a sweep of several.
    KeepsLevels,
    /// The steps finished: a level-steps run.
    KeepsSteps,
}

impl RunStop {
    /// What ends the run, and what is left of it then.
    pub fn keys(self) -> &'static str {
        match self {
            Self::Discards => "Esc stops (and discards it)",
            Self::KeepsLevels => "Esc stops (keeps the finished levels)",
            Self::KeepsSteps => "Esc stops (keeps the finished steps)",
        }
    }
}
/// What the keys do now, short.
fn keys_text<'a>(i: &BarInputs<'a>) -> Option<&'a str> {
    match i.keys {
        StimKeys::None => None,
        StimKeys::Off => i.next.map(|(_, short)| short),
        StimKeys::Armed => Some(ARMED_KEYS),
        StimKeys::Playing => Some(PLAYING_KEYS),
        StimKeys::Run => Some(i.run_stop.keys()),
    }
}

/// A hover's longest line.
const TIP_CHARS: usize = 80;

/// The key hint's hover: what Space does, and how a level is typed while it can be, where
/// the one line has room for both. The hint itself stays short so a narrow bar keeps it.
fn hint_tip(next: Option<(&str, &str)>, level: bool, level_key: &str) -> String {
    let level = level.then(|| type_level(level_key));
    match (next.map(|(long, _)| long), level) {
        (Some(n), Some(l)) => {
            let both = format!("{n} · {l}");
            if both.chars().count() <= TIP_CHARS {
                both
            } else {
                n.to_owned()
            }
        }
        (n, l) => n.map(str::to_owned).or(l).unwrap_or_default(),
    }
}

/// What a click on the badge does: the badge's tooltip.
fn badge_tip(i: &BarInputs<'_>) -> String {
    match (i.link, i.keys) {
        (BarLink::NotConnected, _) => "no rig answers: nothing can be armed".to_owned(),
        (_, StimKeys::Off) => match i.next {
            Some((long, _)) => format!("click: {long}"),
            None => "off".to_owned(),
        },
        (_, StimKeys::Armed) => "click: disarm (Space) · ▶ Fire plays it".to_owned(),
        (_, StimKeys::Playing) => "click: stop (Space)".to_owned(),
        (_, StimKeys::Run) => format!("a run plays: {}", i.run_stop.keys()),
        (BarLink::NoStream, StimKeys::None) => "no audio I/O open: nothing can sound".to_owned(),
        (_, StimKeys::None) => i.state.badge().to_owned(),
    }
}

/// A field with `text`, typed into when `typing` is for `field`.
fn field(
    text: String,
    tip: &str,
    editable: bool,
    typing: Option<Typing<'_>>,
    f: BarField,
) -> Field {
    Field {
        text,
        tip: tip.to_owned(),
        editable,
        typing: typing
            .filter(|t| t.field == f)
            .map(|t| (t.text.to_owned(), t.error.map(str::to_owned))),
    }
}

/// Tips of the fields: how each is changed.
pub const SIGNAL_TIP: &str = "what the generator plays · click for the list";
pub const FREQ_TIP: &str = "click and type (997, 1k) · the wheel steps third octaves";
pub const BAND_TIP: &str = "click and type the corners (100-10k, 100-, -10k, full)";
pub const PERIOD_TIP: &str = "click and type samples (a power of two) · the wheel doubles";
pub const SWEEP_TIP: &str = "the measurement's settings · its dialog edits them";
/// The tip of a list of levels in the level field.
pub const LEVELS_TIP: &str = "the measurement's levels: its dialog edits them";
/// A run's list of levels as the level field shows it: `−50.0, −40.0, −30.0 dBFS`.
pub fn levels_text(levels: &[Dbfs]) -> String {
    let list: Vec<String> = levels.iter().map(|l| format::fixed(l.0, 1)).collect();
    format!("{} dBFS", list.join(", "))
}
pub const LEVEL_TIP: &str = "− and + (or ↓ and ↑) step 1 dB";
pub const OUTPUTS_TIP: &str = "where the stimulus plays · click for the outputs";

/// How a level is typed: `L or click: type a level`.
pub fn type_level(key: &str) -> String {
    if key == NO_KEY {
        "click: type a level".to_owned()
    } else {
        format!("{key} or click: type a level")
    }
}

/// A field's tip with the key that reaches it from anywhere: `… (L)`.
fn keyed_tip(tip: &str, key: &str) -> String {
    format!("{tip} ({key})")
}

/// The bar for `i`.
pub fn bar(i: &BarInputs<'_>) -> StimBar {
    let (badge, badge_tone, badge_filled) = badge(i);
    let connected = i.link != BarLink::NotConnected;
    let running_run = i.keys == StimKeys::Run || i.run.is_some();
    // A window has the mouse; a run plays what it was armed with.
    let free = connected && !i.window && !running_run;
    // A run set up plays its own signal: the signal and its second field wait for it.
    let free_signal = free && !i.plan;
    let freq_tip = match i.lock {
        Some(l) => format!("{} · {FREQ_TIP}", l.tip.lines().next().unwrap_or("")),
        None => FREQ_TIP.to_owned(),
    };
    let (signal, second) = match i.plays {
        Plays::Generator { signal, band } => {
            let kind = SignalKind::of_signal(&signal);
            let sig = field(
                kind.menu_name().to_owned(),
                &keyed_tip(SIGNAL_TIP, i.signal_key),
                free_signal,
                None,
                BarField::Level,
            );
            let second = match signal {
                Signal::Sine { freq, .. } => Some((
                    Second::Freq,
                    field(
                        i.lock
                            .map_or_else(|| format::freq_exact(freq.0), |l| l.freq.clone()),
                        &freq_tip,
                        free_signal,
                        i.typing,
                        BarField::Freq,
                    ),
                )),
                Signal::PeriodicPink { period } => Some((
                    Second::Period,
                    field(
                        period_text(u32::try_from(period.0).unwrap_or(0), i.rate_hz),
                        PERIOD_TIP,
                        free_signal,
                        i.typing,
                        BarField::Period,
                    ),
                )),
                Signal::Pink | Signal::White => Some((
                    Second::Band,
                    field(
                        band_text(band.as_ref()),
                        BAND_TIP,
                        free_signal,
                        i.typing,
                        BarField::Band,
                    ),
                )),
            };
            (sig, second)
        }
        Plays::Sweep {
            name,
            sweep,
            repeats,
        } => (
            Field {
                text: format!("Sweep · {name}"),
                tip: "Space on the sweep view runs this measurement".to_owned(),
                ..Field::default()
            },
            Some((
                Second::Sweep,
                field(
                    sweep_text(&sweep, repeats),
                    SWEEP_TIP,
                    false,
                    None,
                    BarField::Level,
                ),
            )),
        ),
        Plays::Detection => (
            Field {
                text: DETECTION.to_owned(),
                tip: "A loopback detection's test burst sounds".to_owned(),
                ..Field::default()
            },
            None,
        ),
        Plays::Run => (
            Field {
                text: "Sweep".to_owned(),
                tip: "A sweep run plays".to_owned(),
                ..Field::default()
            },
            None,
        ),
        Plays::NoSweep => (
            Field {
                text: NO_SWEEP.to_owned(),
                tip: "Space on the sweep view asks for one".to_owned(),
                ..Field::default()
            },
            None,
        ),
    };
    // On a run's view with nothing armed, the level and outputs are the measurement's.
    let settable = free && !i.meas_idle && !i.run_levels && i.levels.is_none();
    let ceiling = i.ceiling.map_or(0.0, |c| c.0.min(0.0));
    let level = field(
        i.levels.map_or_else(|| level_text(i.level), str::to_owned),
        &if i.levels.is_some() {
            LEVELS_TIP.to_owned()
        } else if i.meas_idle {
            SWEEP_TIP.to_owned()
        } else if i.run_levels {
            Locked::Bursts.text().to_owned()
        } else {
            format!("{} · {LEVEL_TIP}", type_level(i.level_key))
        },
        settable,
        i.typing,
        BarField::Level,
    );
    let outputs_text = if i.outputs.is_empty() {
        NO_OUTPUT.to_owned()
    } else {
        crate::rig::stimulus_outputs(i.outputs, i.labels)
    };
    let running = match (i.run, i.running_s) {
        (Some((step, left)), _) => Some(match left {
            Some(l) => format!("{step} · {l}"),
            None => step.to_owned(),
        }),
        (None, Some(s)) if i.state == StimState::Firing => Some(running(s)),
        _ => None,
    };
    let live = i.state.live() || !i.elsewhere.is_empty() || !i.others.is_empty() || running_run;
    let shows_settings = !matches!(i.plays, Plays::Detection);
    StimBar {
        rig: i.rig.map(str::to_owned),
        badge,
        badge_tone,
        badge_filled,
        badge_tip: badge_tip(i),
        source: source(i.source),
        source_short: source_name(i.source).map(|n| elide(n, SOURCE_SHORT_CHARS)),
        source_chars: SOURCE_CHARS,
        badge_clickable: connected
            && !i.window
            && matches!(i.keys, StimKeys::Off | StimKeys::Armed | StimKeys::Playing),
        edge: state_tone(i.state).filter(|_| connected),
        signal: Field {
            editable: free_signal && matches!(i.plays, Plays::Generator { .. }),
            ..signal
        },
        lock: match (i.plays, i.lock) {
            (
                Plays::Generator {
                    signal: Signal::Sine { .. },
                    ..
                },
                Some(l),
            ) => Some(Field {
                text: l.state.clone(),
                tip: l.tip.clone(),
                editable: free_signal,
                typing: None,
            }),
            _ => None,
        },
        second,
        level,
        max: i
            .ceiling
            .filter(|_| shows_settings)
            .map(|c| format!("max {}", level_text(c))),
        minus_text: MINUS,
        minus_tip: MINUS_TIP,
        plus_text: PLUS,
        plus_tip: PLUS_TIP,
        minus: shows_settings && settable && i.level.0 > LEVEL_FLOOR,
        plus: shows_settings && settable && i.level.0 < ceiling,
        outputs: field(
            outputs_text,
            if i.meas_idle {
                SWEEP_TIP
            } else if i.run_levels {
                Locked::Bursts.text()
            } else {
                OUTPUTS_TIP
            },
            settable,
            None,
            BarField::Level,
        ),
        settings: shows_settings,
        outputs_short: outputs_short(i.outputs),
        running,
        fire: (i.keys == StimKeys::Armed && connected && !i.window).then_some(FIRE),
        hint: keys_text(i).filter(|_| !i.window).map(str::to_owned),
        hint_tip: hint_tip(i.next, settable && shows_settings, i.level_key),
        chips: i
            .elsewhere
            .iter()
            .map(|e| (crate::stimulus::elsewhere_chip(e), e.firing))
            .collect(),
        gen_chips: gen_chips(i.others),
        gen_more: None,
        stop: live.then(|| crate::chrome::stop_label(i.stop_key)),
        stop_tip: if i.rig.is_some() {
            crate::stimulus::stop_every_rig_tip(i.stop_key)
        } else {
            crate::chrome::stop_tip(i.stop_key)
        },
    }
}
