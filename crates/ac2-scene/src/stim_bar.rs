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
use ac2_proto::units::{Dbfs, Hz};

use crate::format;
use crate::stimulus::{Elsewhere, SignalKind};
use crate::top_bar::Tone;

#[cfg(test)]
mod tests;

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
    /// Armed under this client's name, not by this run of the app (an earlier
    /// connection's lease): Space disarms it, Enter cannot fire it.
    ElsewhereArmed,
    /// Playing under this client's name, not started by this run of the app.
    ElsewherePlaying,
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
    /// Another client holds the generator, by name.
    pub held_by: Option<&'a str>,
    pub keys: StimKeys,
    /// Off: what Space does, long and short ([`crate::stimulus::hint`]).
    pub next: Option<(&'a str, &'a str)>,
    /// Seconds since it started sounding.
    pub running_s: Option<f64>,
    /// A run's step and time left, as its progress says them.
    pub run: Option<(&'a str, Option<&'a str>)>,
    /// The rigs not shown that are armed or playing.
    pub elsewhere: &'a [Elsewhere],
    /// The stop-anywhere key.
    pub stop_key: &'a str,
    /// A window has the keys and the mouse: nothing in the bar takes either.
    pub window: bool,
    /// On the sweep view with nothing armed: the fields show the measurement's settings,
    /// which its own dialog edits.
    pub sweep_idle: bool,
    /// A sweep or dynamics run is set up: its signal holds until the set-up ends.
    pub plan: bool,
    /// A dynamics run is set up: it plays its bursts at their own levels on its own
    /// outputs, so the level and outputs wait for it too.
    pub run_levels: bool,
    /// A sine as it will be played: `sine 999.76 Hz · on an FFT bin of the spectrum`.
    pub sine_note: Option<&'a str>,
    pub typing: Option<Typing<'a>>,
    /// The keys that open the signal menu and type the level, for the fields' tips.
    pub signal_key: &'a str,
    pub level_key: &'a str,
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
    /// The colour of the bar's top edge: `None` while nothing is live.
    pub edge: Option<Tone>,
    pub signal: Field,
    pub second: Option<(Second, Field)>,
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
    /// `out 1, 2`: what a narrow bar shows for the outputs.
    pub outputs_short: String,
    /// `0:42` while it sounds; a run's `sweep 1 of 2 · about 4 s left`.
    pub running: Option<String>,
    /// `held by alice`, in the warn colour.
    pub held: Option<String>,
    /// Its hover: who holds it, whatever the narrowed text says.
    pub held_tip: String,
    /// `▶ Fire: Enter` while armed by this app: the mouse's way to fire, at the bar's
    /// right end, away from the badge so a double click never arms and fires.
    pub fire: Option<&'static str>,
    /// The take-over button's label while another client holds the generator.
    pub take_over: Option<&'static str>,
    pub hint: Option<String>,
    pub hint_tip: String,
    /// `(text, playing)` per rig not shown, armed or playing.
    pub chips: Vec<(String, bool)>,
    /// `■ Stop: Shift+Esc` while anything is live.
    pub stop: Option<String>,
    pub stop_tip: String,
}

impl StimBar {
    /// The steps [`Self::narrowed`] takes.
    pub const STEPS: usize = 6;

    /// The bar for less room, `step` 0 being all of it: the key hint goes first, then the
    /// outputs' names give way to their numbers, then the band; past those the max level
    /// goes (the + still stops at it), `held by …` shortens to `held` (its hover names who)
    /// and the stop to `■ Stop` (its hover has the key). The badge, the signal, a sine's
    /// frequency and the level never go: they are what sounds.
    pub fn narrowed(&self, step: usize) -> StimBar {
        let mut n = self.clone();
        if step >= 1 {
            n.hint = None;
        }
        if step >= 2 {
            n.outputs.tip = format!("{} · {}", n.outputs.text, n.outputs.tip);
            n.outputs.text = n.outputs_short.clone();
        }
        if step >= 3 && matches!(n.second, Some((Second::Band, _))) && n.typing_none() {
            n.second = None;
        }
        if step >= 4 {
            n.max = None;
            if n.held.is_some() {
                n.held = Some("held".into());
            }
        }
        if step >= 5 && n.stop.is_some() {
            n.stop = Some(SHORT_STOP.into());
        }
        n
    }

    fn typing_none(&self) -> bool {
        self.second.as_ref().is_none_or(|(_, f)| f.typing.is_none())
    }
}

/// The stop where the bar has no room for its key.
pub const SHORT_STOP: &str = "■ Stop";

/// The lowest level the − button and ↓ reach: below it nothing measures above the noise.
pub const LEVEL_FLOOR: f64 = -90.0;

/// The level a rig starts at before the operator sets one: quiet enough for any system to
/// be switched on into, loud enough to read on a mic in a quiet room. A rig whose max level
/// is lower starts at its max level.
pub const DEFAULT_LEVEL: Dbfs = Dbfs(-50.0);

/// The level as the bar says it.
pub fn level_text(l: Dbfs) -> String {
    format::dbfs(l.0)
}

/// Running time: `0:42`, `12:03`.
pub fn running(seconds: f64) -> String {
    let s = seconds.max(0.0).floor() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// A noise's band: `full band`, `100 Hz–10 kHz`, `above 100 Hz`, `below 10 kHz`.
pub fn band_text(band: Option<&BandLimit>) -> String {
    match band.map(|b| (b.highpass, b.lowpass)) {
        None | Some((None, None)) => FULL_BAND.to_owned(),
        Some((Some(h), Some(l))) => format!("{}–{}", corner(h.0), corner(l.0)),
        Some((Some(h), None)) => format!("above {}", corner(h.0)),
        Some((None, Some(l))) => format!("below {}", corner(l.0)),
    }
}

/// A corner or a sweep's end as typed: `100 Hz`, `31.5 Hz`, `10 kHz`, `12.5 kHz`.
fn corner(hz: f64) -> String {
    let t = format::freq_tick(hz);
    match t.strip_suffix('k') {
        Some(k) => format!("{k} kHz"),
        None => format!("{t} Hz"),
    }
}

/// The band of a noise with no limit.
pub const FULL_BAND: &str = "full band";

/// A periodic noise's period: `65536 samples · 1.37 s` (the seconds at `rate_hz`).
pub fn period_text(period: u32, rate_hz: Option<u32>) -> String {
    match rate_hz.filter(|r| *r > 0) {
        Some(r) => format!(
            "{period} samples · {} s",
            format::fixed(f64::from(period) / f64::from(r), 2)
        ),
        None => format!("{period} samples"),
    }
}

/// A sweep's range and length: `20 Hz–20 kHz · 3 s × 2`.
pub fn sweep_text(sweep: &EssSpec, repeats: u8) -> String {
    format!(
        "{}–{} · {} s × {repeats}",
        corner(sweep.start.0),
        corner(sweep.end.0),
        format::fixed(sweep.duration.0, 1)
            .trim_end_matches(".0")
            .to_owned()
    )
}

/// Typed band corners: `full` (or nothing) for no limit; `100-10k` for both; `100-` a
/// high-pass alone, `-10k` a low-pass alone. Slopes are 24 dB/octave: steep enough to keep
/// a band-limited noise out of a driver it must not reach.
pub fn parse_band(text: &str, rate_hz: Option<u32>) -> Result<Option<BandLimit>, String> {
    let t = text.trim();
    if t.is_empty() || t.eq_ignore_ascii_case("full") || t.eq_ignore_ascii_case(FULL_BAND) {
        return Ok(None);
    }
    let Some((lo, hi)) = t.split_once(['-', '–']) else {
        return Err(BAND_FORMS.to_owned());
    };
    let corner = |s: &str| -> Result<Option<Hz>, String> {
        let s = s.trim();
        if s.is_empty() {
            return Ok(None);
        }
        crate::unit_text::in_field::<crate::unit_text::Freq>(s, "hz")
            .map(|f| Some(f.0))
            .map_err(|e| e.to_string())
    };
    let (highpass, lowpass) = (corner(lo)?, corner(hi)?);
    if let Some(fs) = rate_hz
        && [highpass, lowpass]
            .into_iter()
            .flatten()
            .any(|c| !band_fits(c, fs))
    {
        return Err(corner_above_half(fs));
    }
    if let (Some(h), Some(l)) = (highpass, lowpass)
        && h.0 >= l.0
    {
        return Err("the low corner must be below the high one".to_owned());
    }
    if highpass.is_none() && lowpass.is_none() {
        return Ok(None);
    }
    Ok(Some(BandLimit {
        highpass,
        lowpass,
        order: ac2_proto::model::FilterOrder::Fourth,
    }))
}

/// What a band is typed as, said when it cannot be read.
pub const BAND_FORMS: &str = "type corners as 100-10k, 100- or -10k, or full";

/// A typed period: a power of two in samples, 2^10 … 2^24.
pub fn parse_period(text: &str) -> Result<u32, String> {
    let (lo, hi) = crate::stimulus::PERIOD_RANGE;
    let refuse = || format!("a period is a power of two from {lo} to {hi} samples");
    let p: u32 = text.trim().parse().map_err(|_| refuse())?;
    if p.is_power_of_two() && (lo..=hi).contains(&p) {
        Ok(p)
    } else {
        Err(refuse())
    }
}

/// The level typed in the bar, checked against full scale and the max level.
pub fn parse_level(text: &str, ceiling: Option<Dbfs>) -> Result<Dbfs, String> {
    let v = crate::unit_text::in_field::<crate::unit_text::LevelDbfs>(text, "dbfs")
        .map_err(|e| e.to_string())?
        .0
        .0;
    if let Some(c) = ceiling
        && v > c.0
    {
        return Err(crate::stim_rows::above_max(c));
    }
    let floor = level_floor(ceiling);
    if v < floor {
        return Err(format!(
            "below the lowest level, {}",
            level_text(Dbfs(floor))
        ));
    }
    Ok(Dbfs(v))
}

/// The lowest level typed or stepped: [`LEVEL_FLOOR`], or a max level below it.
pub fn level_floor(ceiling: Option<Dbfs>) -> f64 {
    ceiling.map_or(LEVEL_FLOOR, |c| LEVEL_FLOOR.min(c.0))
}

/// `level` stepped by `db`: on a tenth of a decibel (so ↑ then ↓ returns exactly), then
/// kept between the floor and the max level (and 0 dBFS), never above the max level
/// whatever the rounding.
pub fn stepped_level(level: Dbfs, db: f64, ceiling: Option<Dbfs>) -> Dbfs {
    let top = ceiling.map_or(0.0, |c| c.0.min(0.0));
    let floor = level_floor(ceiling).min(top);
    let v = ((level.0 + db) * 10.0).round() / 10.0;
    Dbfs(v.clamp(floor, top))
}

/// A band corner the stream can carry: below half its sample rate.
pub fn band_fits(corner: Hz, rate_hz: u32) -> bool {
    corner.0 < f64::from(rate_hz) / 2.0
}

/// A band corner refused at `rate_hz`.
pub fn corner_above_half(rate_hz: u32) -> String {
    format!(
        "the corners must be below {}, half the sample rate",
        format::freq_exact(f64::from(rate_hz) / 2.0)
    )
}

/// A sine kept from before that the stream's rate cannot play: said once, as it falls
/// back.
pub fn sine_refit(was: Hz, now: Hz, rate_hz: u32) -> String {
    format!(
        "sine {} is above half the {} rate: back to {}",
        format::freq_exact(was.0),
        crate::audio::rate_text(rate_hz),
        format::freq_exact(now.0)
    )
}

/// A sine or band the stream's rate cannot carry while the stimulus is armed or playing:
/// nothing is changed under it until it stops.
pub fn refit_later(rate_hz: u32) -> String {
    format!(
        "the stimulus's sine or band does not fit the {} rate: it falls back once stopped",
        crate::audio::rate_text(rate_hz)
    )
}

/// A band kept from before with a corner the stream's rate cannot carry.
pub fn band_refit(rate_hz: u32) -> String {
    format!(
        "the noise band reaches half the {} rate: back to {FULL_BAND}",
        crate::audio::rate_text(rate_hz)
    )
}

/// The third-octave centre `steps` from `hz` (the nearest centre first), within the
/// sine's range: the mouse wheel over the frequency.
pub fn step_third_octave(hz: f64, steps: i32, rate_hz: Option<u32>) -> f64 {
    let all = &ac2_proto::model::THIRD_OCTAVE_NOMINAL_HZ;
    // Only the centres a sine can be played at: below half the sample rate.
    let fit = all
        .iter()
        .take_while(|c| rate_hz.is_none_or(|r| **c < f64::from(r) / 2.0))
        .count()
        .max(1);
    let centres = &all[..fit];
    let near = centres
        .iter()
        .enumerate()
        .min_by(|a, b| {
            (a.1.ln() - hz.ln())
                .abs()
                .total_cmp(&(b.1.ln() - hz.ln()).abs())
        })
        .map_or(0, |(i, _)| i as i32);
    // Off a centre, the first step lands on the nearest one in that direction.
    let at = centres[near as usize];
    let from = if (at - hz).abs() < 1e-6 * hz || steps == 0 {
        near
    } else if (at > hz) == (steps > 0) {
        near - steps.signum()
    } else {
        near
    };
    centres[(from + steps).clamp(0, centres.len() as i32 - 1) as usize]
}

/// The signal menu's rows: each kind by name.
pub fn signal_menu() -> [(SignalKind, &'static str); 4] {
    SignalKind::ALL.map(|k| (k, k.menu_name()))
}

/// The outputs menu's rows: every output of the open stream by name, ticked when the
/// stimulus plays on it.
pub fn output_rows(
    channels: &[u16],
    labels: &[OutputSetup],
    ticked: &[u16],
) -> Vec<(u16, String, bool)> {
    channels
        .iter()
        .map(|&c| {
            (
                c,
                crate::rig::stimulus_outputs(&[c], labels),
                ticked.contains(&c),
            )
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
            let (tone, filled) = match s {
                StimState::Off | StimState::Stopping => (Tone::Dim, false),
                StimState::Arming | StimState::Armed => (Tone::Warn, true),
                StimState::FirePending | StimState::Firing => (Tone::Fault, true),
            };
            (s.badge().to_owned(), tone, filled)
        }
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
/// Armed under this client's name from elsewhere: the one key that acts on it.
pub const ELSEWHERE_ARMED_KEYS: &str = "Space disarms";
/// Playing under this client's name from elsewhere.
pub const ELSEWHERE_PLAYING_KEYS: &str = "Space stops";
/// A sweep or dynamics run playing or about to: what ends it.
pub const RUN_KEYS: &str = "Esc stops (and discards it)";
/// The take-over button.
pub const TAKE_OVER: &str = "Take over";

/// What the keys do now, short.
fn keys_text<'a>(i: &BarInputs<'a>) -> Option<&'a str> {
    match i.keys {
        StimKeys::None => None,
        StimKeys::Off => i.next.map(|(_, short)| short),
        StimKeys::Armed => Some(ARMED_KEYS),
        StimKeys::Playing => Some(PLAYING_KEYS),
        StimKeys::Run => Some(RUN_KEYS),
        StimKeys::ElsewhereArmed => Some(ELSEWHERE_ARMED_KEYS),
        StimKeys::ElsewherePlaying => Some(ELSEWHERE_PLAYING_KEYS),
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
        (_, StimKeys::ElsewhereArmed) => {
            "armed elsewhere under this name · click: disarm".to_owned()
        }
        (_, StimKeys::ElsewherePlaying) => {
            "playing elsewhere under this name · click: stop".to_owned()
        }
        (_, StimKeys::Run) => format!("a run plays: {RUN_KEYS}"),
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
pub const SWEEP_TIP: &str = "the sweep measurement's settings · its dialog edits them";
pub const LEVEL_TIP: &str = "click and type · − and + (or ↓ and ↑) step 1 dB";
pub const OUTPUTS_TIP: &str = "where the stimulus plays · click for the outputs";
/// Why the fields cannot be changed while another client holds the generator.
pub const HELD_TIP: &str = "another client holds the generator: these are its settings";

/// A field's tip with the key that reaches it from anywhere: `… (L)`.
fn keyed_tip(tip: &str, key: &str, held: bool) -> String {
    if held {
        tip.to_owned()
    } else {
        format!("{tip} ({key})")
    }
}

/// The bar for `i`.
pub fn bar(i: &BarInputs<'_>) -> StimBar {
    let (badge, badge_tone, badge_filled) = badge(i);
    let held = i.held_by.is_some();
    let connected = i.link != BarLink::NotConnected;
    let running_run = i.keys == StimKeys::Run || i.run.is_some();
    // A window has the mouse; another client's settings are its own; a run plays what it
    // was armed with.
    let free = connected && !i.window && !held && !running_run;
    let tip = |t: &'static str| if held { HELD_TIP } else { t };
    // A run set up plays its own signal: the signal and its second field wait for it.
    let free_signal = free && !i.plan;
    let freq_tip = match i.sine_note {
        Some(n) if !held => format!("{n} · {FREQ_TIP}"),
        _ => tip(FREQ_TIP).to_owned(),
    };
    let (signal, second) = match i.plays {
        Plays::Generator { signal, band } => {
            let kind = SignalKind::of_signal(&signal).unwrap_or_default();
            let sig = field(
                kind.menu_name().to_owned(),
                &keyed_tip(tip(SIGNAL_TIP), i.signal_key, held),
                free_signal,
                None,
                BarField::Level,
            );
            let second = match signal {
                Signal::Sine { freq } => Some((
                    Second::Freq,
                    field(
                        format::freq_exact(freq.0),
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
                        tip(PERIOD_TIP),
                        free_signal,
                        i.typing,
                        BarField::Period,
                    ),
                )),
                Signal::Pink | Signal::White => Some((
                    Second::Band,
                    field(
                        band_text(band.as_ref()),
                        tip(BAND_TIP),
                        free_signal,
                        i.typing,
                        BarField::Band,
                    ),
                )),
                Signal::Ess { sweep } => Some((
                    Second::Sweep,
                    field(
                        sweep_text(&sweep, 1),
                        SWEEP_TIP,
                        false,
                        None,
                        BarField::Level,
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
        Plays::NoSweep => (
            Field {
                text: NO_SWEEP.to_owned(),
                tip: "Space on the sweep view asks for one".to_owned(),
                ..Field::default()
            },
            None,
        ),
    };
    // On the sweep view with nothing armed, the level and outputs are the measurement's.
    let settable = free && !i.sweep_idle && !i.run_levels;
    let ceiling = i.ceiling.map_or(0.0, |c| c.0.min(0.0));
    let level = field(
        level_text(i.level),
        &if i.sweep_idle {
            SWEEP_TIP.to_owned()
        } else if i.run_levels {
            Locked::Bursts.text().to_owned()
        } else {
            keyed_tip(tip(LEVEL_TIP), i.level_key, held)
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
    let live = i.state.live() || !i.elsewhere.is_empty() || running_run;
    StimBar {
        rig: i.rig.map(str::to_owned),
        badge,
        badge_tone,
        badge_filled,
        badge_tip: badge_tip(i),
        badge_clickable: connected
            && !i.window
            && matches!(
                i.keys,
                StimKeys::Off
                    | StimKeys::Armed
                    | StimKeys::Playing
                    | StimKeys::ElsewhereArmed
                    | StimKeys::ElsewherePlaying
            ),
        edge: match i.state {
            StimState::Arming | StimState::Armed if connected => Some(Tone::Warn),
            StimState::FirePending | StimState::Firing if connected => Some(Tone::Fault),
            _ => None,
        },
        signal: Field {
            editable: free_signal && matches!(i.plays, Plays::Generator { .. }),
            ..signal
        },
        second,
        level,
        max: i.ceiling.map(|c| format!("max {}", level_text(c))),
        minus_text: MINUS,
        minus_tip: MINUS_TIP,
        plus_text: PLUS,
        plus_tip: PLUS_TIP,
        minus: settable && i.level.0 > LEVEL_FLOOR,
        plus: settable && i.level.0 < ceiling,
        outputs: field(
            outputs_text,
            if i.sweep_idle {
                SWEEP_TIP
            } else if i.run_levels {
                Locked::Bursts.text()
            } else {
                tip(OUTPUTS_TIP)
            },
            settable,
            None,
            BarField::Level,
        ),
        outputs_short: outputs_short(i.outputs),
        running,
        held: i.held_by.map(|w| format!("held by {w}")),
        held_tip: i
            .held_by
            .map_or_else(String::new, |w| format!("held by {w} · {HELD_TIP}")),
        fire: (i.keys == StimKeys::Armed && connected && !i.window).then_some(FIRE),
        take_over: (held && connected && !i.window).then_some(TAKE_OVER),
        hint: keys_text(i).filter(|_| !i.window).map(str::to_owned),
        hint_tip: i.next.map_or_else(String::new, |(long, _)| long.to_owned()),
        chips: i
            .elsewhere
            .iter()
            .map(|e| (crate::stimulus::elsewhere_chip(e), e.firing))
            .collect(),
        stop: live.then(|| crate::chrome::stop_label(i.stop_key)),
        stop_tip: if i.rig.is_some() {
            crate::stimulus::stop_every_rig_tip(i.stop_key)
        } else {
            crate::chrome::stop_tip(i.stop_key)
        },
    }
}

/// Why the bar's settings cannot be changed now, said when a key asks for one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Locked {
    NotConnected,
    /// Another client holds the generator.
    Held,
    /// A sweep or dynamics run plays what it was armed with.
    Run,
    /// A sweep or dynamics run is set up (armed, not yet playing): its signal holds.
    Plan,
    /// A dynamics run is set up: it plays its bursts at their own levels on its own
    /// outputs.
    Bursts,
    /// The sweep view with nothing armed: the measurement's own settings.
    Sweep,
    /// The outputs menu with no stream open: there are no outputs to list.
    NoStream,
    /// The second field of a signal that has none to type (a sweep).
    Nothing,
}

impl Locked {
    pub fn text(self) -> &'static str {
        match self {
            Locked::NotConnected => "not connected",
            Locked::Held => "another client holds the stimulus: Take over first",
            Locked::Run => "a run plays: its settings hold until it ends",
            Locked::Plan => "a sweep or dynamics run is set up: its signal holds until it ends",
            Locked::Bursts => {
                "a dynamics run is set up: it plays its bursts at their own levels on its own \
                 outputs"
            }
            Locked::Sweep => "the sweep measurement's settings: its dialog edits them",
            Locked::NoStream => "no audio I/O open: its outputs are listed once it is",
            Locked::Nothing => "nothing to type for this signal",
        }
    }
}

/// Unticking the last output: the stimulus plays somewhere or is not armed at all.
pub const LAST_OUTPUT: &str = "the stimulus needs an output: tick another first";

/// The sweep view with no sweep measurement.
pub const NO_SWEEP: &str = "Sweep · no sweep measurement";

/// Space with another client holding the generator: this app's arm would be refused, and
/// taking it over is a deliberate step of its own.
pub fn held_elsewhere(who: &str) -> String {
    format!("held by {who}: Take over (in the stimulus bar) arms this view's in its place")
}

/// Enter with nothing armed.
pub const NOT_ARMED: &str = "not armed: Space arms first";
/// Enter on a stimulus armed under this client's name by an earlier connection: this
/// connection holds no lease to fire it under.
pub const ARMED_ELSEWHERE: &str = "armed elsewhere under this name: Space disarms";
/// Enter on a stimulus playing under this client's name, not started by this run of the app.
pub const PLAYING_ELSEWHERE: &str = "playing elsewhere under this name: Space stops";

/// The toast once a dynamics run is armed: the bar names no run, so the toast does.
pub fn armed_dynamics_toast(plays: &str, name: &str) -> String {
    format!("armed: {plays} · Enter plays the run of {name} · Esc stops")
}

/// The toast once a sweep run plays: `sweep playing: 2 × 3.5 s · Esc stops (and discards
/// it)`.
pub fn sweep_started(repeats: u8, seconds: f64) -> String {
    format!(
        "sweep playing: {repeats} × {} s · {RUN_KEYS}",
        format::fixed(seconds, 1)
    )
}

/// The toast once a dynamics run plays.
pub fn dynamics_started(name: &str, longest_s: f64) -> String {
    format!(
        "dynamics run playing: {name} · at most {} · {RUN_KEYS}",
        format::duration(longest_s)
    )
}

/// The lease was lost: the daemon took the stimulus back (expired, taken over).
pub fn lease_lost(why: &str) -> String {
    format!("stimulus lease lost: {why}")
}

/// The daemon refused a stimulus request, or it could not be sent.
pub fn refused(why: &str) -> String {
    format!("stimulus: {why}")
}

/// Enter on a sweep whose level or outputs changed while armed: the daemon refused them as
/// the measurement's settings, so no run was sent and nothing played.
pub fn sweep_settings_refused(name: &str, why: &str) -> String {
    format!("{name} not run: its new settings were refused ({why}); still armed")
}

/// A re-sweep asked for while this app's stop is on its way.
pub const RESWEEP_AFTER_STOP: &str =
    "stopping… arms the re-sweep once the stop is done (Esc cancels)";
/// The sweep has played and the daemon works out its result.
pub const SWEEP_ANALYSING: &str = "sweep recorded: analysing";

/// The sweep run failed in the daemon.
pub fn sweep_failed(why: &str) -> String {
    format!("sweep failed: {why}")
}

/// What plays and where, for a dynamics run's toast: `sine 1000 Hz −14.0 dBFS → out 1`.
pub fn plays(signal: &Signal, level: Dbfs, outputs: &str) -> String {
    format!(
        "{} {} → {outputs}",
        crate::stimulus::signal_name(signal),
        level_text(level)
    )
}
