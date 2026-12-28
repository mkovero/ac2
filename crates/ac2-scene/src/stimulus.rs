//! What the stimulus keys start next, as the stimulus bar says it ([`crate::stim_bar`]).
//!
//! The focused view decides what Space arms: the sweep view a run of the selected sweep
//! measurement with its settings (the new-sweep-measurement dialog when there is none),
//! every other view the noise generator for live measuring. Enter fires what is armed. The hint names it with its
//! level, so the operator reads what will play before it plays.

use ac2_proto::model::{OutputSetup, Signal, output_source_name};
use ac2_proto::units::{Dbfs, Hz};

use crate::format;

/// What the stimulus keys would play.
#[derive(Clone, Debug, PartialEq)]
pub enum Stimulus {
    /// The generator: a noise (or tone) at a level on outputs (zero-based), named by the
    /// rig's `labels` where it has them.
    Generator {
        signal: Signal,
        level: Dbfs,
        outputs: Vec<u16>,
        labels: Vec<OutputSetup>,
    },
    /// A run of the sweep measurement named `meas`, with its settings.
    Sweep {
        meas: String,
        duration_s: f64,
        level: Dbfs,
    },
    /// The sweep view with no sweep measurement yet: Space opens the dialog that makes one.
    SweepDialog,
}

/// Which key the hint is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// Idle: Space arms.
    Space,
    /// Armed: Enter fires.
    Enter,
}

/// The stimulus bar's hint, long and short: `Enter fires: sweep Genelec 1 m · 3 s −50
/// dBFS`, `Space arms: pink −50 dBFS → out 1`.
pub fn hint(next: Next, what: &Stimulus) -> (String, String) {
    match (next, what) {
        (Next::Space, Stimulus::SweepDialog) => (
            "Space sets up a sweep measurement".into(),
            "Space: sweep…".into(),
        ),
        (Next::Space, w) => (format!("Space arms: {}", describe(w)), "Space arms".into()),
        (Next::Enter, w) => (
            format!("Enter fires: {}", describe(w)),
            "Enter fires".into(),
        ),
    }
}

/// `pink −50 dBFS → out 1`, `sweep Genelec 1 m · 3 s −50 dBFS`.
pub fn describe(what: &Stimulus) -> String {
    match what {
        Stimulus::Generator {
            signal,
            level,
            outputs,
            labels,
        } => format!(
            "{} {} → {}",
            signal_name(signal),
            level_text(*level),
            crate::rig::stimulus_outputs(outputs, labels)
        ),
        Stimulus::Sweep {
            meas,
            duration_s,
            level,
        } => format!(
            "sweep {meas} · {} s {}",
            short_number(*duration_s),
            level_text(*level)
        ),
        Stimulus::SweepDialog => "new sweep measurement".into(),
    }
}

/// What this app's own stimulus is doing, for a transfer measurement whose reference
/// carries nothing (NO REFERENCE): with nothing armed or playing here the likely cause is
/// that nobody started it, and the texts name the keys that start it; with it playing, the
/// patch between output and reference input is what is left to check, unless it plays on
/// another output than the one the reference records.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Drive {
    /// Playing, a request in flight, or another client's stimulus: the loopback patch is
    /// the suspect.
    #[default]
    Playing,
    /// Playing on `outputs` (zero-based), and not on `reference`, the output the reference
    /// records.
    Elsewhere { outputs: Vec<u16>, reference: u16 },
    /// As [`Self::Playing`], for a reference no cable of this rig feeds: `reference` (an
    /// output taken as a source, another rig's input) carries nothing.
    NoSignalOn { reference: String },
    /// Nothing armed or playing: `arm` arms the generator on this view, `fire` plays it.
    Idle { arm: String, fire: String },
    /// The generator armed and silent: `fire` plays it.
    Armed { fire: String },
    /// Nothing playing and the sweep view focused: there the arm key arms a sweep, so the
    /// generator is armed from a transfer pane.
    SweepView,
}

/// NO REFERENCE's detail: `stimulus off: Space arms, Enter starts it`. Every variant is
/// short enough to sit beside NO REFERENCE in a banner row in every theme (a longer one is
/// left out of the row, and then the operator reads only the fault).
pub fn no_reference_detail(d: &Drive) -> String {
    match d {
        Drive::Playing => "reference silent: check the loopback cable".into(),
        Drive::Elsewhere { outputs, reference } => format!(
            "the stimulus plays on {}, not {}",
            crate::rig::stimulus_outputs(outputs, &[]),
            output_source_name(*reference)
        ),
        Drive::NoSignalOn { reference } => {
            format!("reference silent: no signal on {reference}")
        }
        Drive::Idle { arm, fire } => format!("stimulus off: {arm} arms, {fire} starts it"),
        Drive::Armed { fire } => format!("stimulus armed: {fire} starts it"),
        Drive::SweepView => "stimulus off: arm it from a transfer pane".into(),
    }
}

/// The empty IR pane's reason without a reference, which has the room to say it whole:
/// `no reference: nothing is playing — Space arms, Enter starts the stimulus` (it breaks
/// at the dash in a narrow pane).
pub fn no_reference_note(d: &Drive) -> String {
    match d {
        Drive::Playing => "no reference: nothing is driving the loopback".into(),
        Drive::Elsewhere { outputs, reference } => format!(
            "no reference: the stimulus plays on {}, not {}",
            crate::rig::stimulus_outputs(outputs, &[]),
            output_source_name(*reference)
        ),
        Drive::NoSignalOn { reference } => format!("no reference: no signal on {reference}"),
        Drive::Idle { arm, fire } => {
            format!("no reference: nothing is playing — {arm} arms, {fire} starts the stimulus")
        }
        Drive::Armed { fire } => format!("no reference: armed — {fire} starts the stimulus"),
        Drive::SweepView => {
            "no reference: nothing is playing — arm the stimulus from a transfer pane".into()
        }
    }
}

/// Which signal the generator plays for the live views: a noise or a sine, never a sweep
/// (a sweep is a measurement's, armed from the sweep view).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SignalKind {
    #[default]
    Pink,
    PeriodicPink,
    White,
    Sine,
}

impl SignalKind {
    /// In the order the bar's signal menu lists them.
    pub const ALL: [SignalKind; 4] = [
        SignalKind::Pink,
        SignalKind::PeriodicPink,
        SignalKind::White,
        SignalKind::Sine,
    ];

    /// ←/→ on the signal row from `now`.
    pub fn step(now: Self, d: i32) -> Self {
        let n = Self::ALL.len() as i32;
        let i = Self::ALL.iter().position(|x| *x == now).unwrap_or(0) as i32 + d;
        Self::ALL[i.rem_euclid(n) as usize]
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Pink => "pink noise",
            Self::PeriodicPink => "periodic pink noise",
            Self::White => "white noise",
            Self::Sine => "sine",
        }
    }

    /// The name in the bar's signal field and menu.
    pub fn menu_name(self) -> &'static str {
        match self {
            Self::Pink => "Pink",
            Self::PeriodicPink => "Periodic pink",
            Self::White => "White",
            Self::Sine => "Sine",
        }
    }

    /// A noise, which a band limit shapes; a sine has none to shape.
    pub fn noise(self) -> bool {
        self != Self::Sine
    }

    /// The kind `s` is of.
    pub fn of_signal(s: &Signal) -> Self {
        match s {
            Signal::Pink => Self::Pink,
            Signal::PeriodicPink { .. } => Self::PeriodicPink,
            Signal::White => Self::White,
            Signal::Sine { .. } => Self::Sine,
        }
    }
}

/// The periodic pink period before the operator sets another: 2^16 samples, 1.4 s at 48
/// kHz, long enough for a room's decay at the transfer's lowest bands.
pub const DEFAULT_PERIOD: u32 = 1 << 16;
/// The periods the generator plays: powers of two from 2^10 to 2^24 samples.
pub const PERIOD_RANGE: (u32, u32) = (1 << 10, 1 << 24);

/// The sine as the operator set it: the frequency typed, and whether the daemon plays it
/// on an FFT bin (the measurement keeps both).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SineSetting {
    pub freq: Hz,
    pub on_bin: bool,
}

/// The sine before the operator types another: 1 kHz, where distortion is quoted unless
/// said otherwise, on a bin.
pub const DEFAULT_SINE: SineSetting = SineSetting {
    freq: Hz(1000.0),
    on_bin: true,
};

/// The generator's signal as the operator chose it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SignalChoice {
    Pink,
    /// Pink noise repeating every `period` samples.
    PeriodicPink {
        period: u32,
    },
    White,
    Sine {
        freq: Hz,
        on_bin: bool,
    },
}

/// A sine's frequency as its settings row and the stimulus bar read it: as every
/// frequency field does (`997`, `1k`, `1.5 kHz`). `rate_hz` is the open stream's sample
/// rate when known: a sine at or above half of it cannot be played.
pub fn parse_sine_freq(text: &str, rate_hz: Option<u32>) -> Result<Hz, String> {
    let hz = crate::unit_text::in_field::<crate::unit_text::Freq>(text, "hz")?
        .0
        .0;
    if let Some(fs) = rate_hz
        && hz >= f64::from(fs) / 2.0
    {
        return Err(format!(
            "a sine must be below {}, half the sample rate",
            format::freq_exact(f64::from(fs) / 2.0)
        ));
    }
    Ok(Hz(hz))
}

/// The frequency's text when Enter takes it, in Settings and in the stimulus bar: a
/// frequency ([`parse_sine_freq`]), or what to type instead.
pub fn typed_sine_freq(text: &str, rate_hz: Option<u32>) -> Result<Hz, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err(SINE_FREQ_EMPTY.into());
    }
    parse_sine_freq(text, rate_hz)
}

impl SignalChoice {
    /// `kind` with the sine and the period as set.
    pub fn of(kind: SignalKind, sine: SineSetting, period: u32) -> Self {
        match kind {
            SignalKind::Pink => Self::Pink,
            SignalKind::PeriodicPink => Self::PeriodicPink { period },
            SignalKind::White => Self::White,
            SignalKind::Sine => Self::Sine {
                freq: sine.freq,
                on_bin: sine.on_bin,
            },
        }
    }

    pub fn kind(self) -> SignalKind {
        match self {
            Self::Pink => SignalKind::Pink,
            Self::PeriodicPink { .. } => SignalKind::PeriodicPink,
            Self::White => SignalKind::White,
            Self::Sine { .. } => SignalKind::Sine,
        }
    }

    /// What the generator is asked to play: a sine at its typed frequency with its lock,
    /// which the daemon resolves to the frequency played.
    pub fn signal(self) -> Signal {
        match self {
            Self::Pink => Signal::Pink,
            Self::PeriodicPink { period } => Signal::PeriodicPink {
                period: ac2_proto::units::Samples(i64::from(period)),
            },
            Self::White => Signal::White,
            Self::Sine { freq, on_bin } => Signal::Sine { freq, on_bin },
        }
    }
}

/// A row of the stimulus signal choice in Settings › Audio I/O ([`signal_rows`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignalRow {
    /// Pink noise, white noise or a sine: ←/→.
    Signal,
    /// The sine's frequency, typed.
    Frequency,
    /// A noise's band, typed.
    Band,
    /// The periodic noise's period, typed.
    Period,
}

impl SignalRow {
    /// Every row, top to bottom ([`Self::shown`] of the default signal are drawn).
    pub const ALL: [SignalRow; 4] = [
        SignalRow::Signal,
        SignalRow::Frequency,
        SignalRow::Band,
        SignalRow::Period,
    ];

    /// The rows with `kind` the default signal. The sine's frequency is there whatever the
    /// signal: it is what the next sine plays. A noise's band and period are there with the
    /// signals that use them.
    pub fn shown(kind: SignalKind) -> Vec<SignalRow> {
        Self::ALL
            .into_iter()
            .filter(|r| match r {
                SignalRow::Signal | SignalRow::Frequency => true,
                SignalRow::Band => kind.noise(),
                SignalRow::Period => kind == SignalKind::PeriodicPink,
            })
            .collect()
    }

    /// The row takes typed text; the signal steps with ←/→.
    pub fn typed(self) -> bool {
        self != SignalRow::Signal
    }

    /// What is typed, as the focused row asks for it.
    pub fn new_value(self) -> &'static str {
        match self {
            SignalRow::Signal => "new signal",
            SignalRow::Frequency => "new frequency",
            SignalRow::Band => "new band",
            SignalRow::Period => "new period",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            SignalRow::Signal => SIGNAL_ROW,
            SignalRow::Frequency => SINE_FREQ_ROW,
            SignalRow::Band => NOISE_BAND_ROW,
            SignalRow::Period => NOISE_PERIOD_ROW,
        }
    }

    /// The hint line under the row in Settings.
    pub fn settings_hint(self) -> &'static str {
        match self {
            SignalRow::Signal => SIGNAL_ROW_HINT,
            SignalRow::Frequency => SINE_FREQ_HINT,
            SignalRow::Band => NOISE_BAND_HINT,
            SignalRow::Period => NOISE_PERIOD_HINT,
        }
    }
}

/// A row of the signal choice as shown: its title and its value.
#[derive(Clone, Debug, PartialEq)]
pub struct SignalRowText {
    pub row: SignalRow,
    pub title: &'static str,
    pub value: String,
}

/// The rows of the signal choice for `kind`, with the sine, the noise's band and its period
/// as set. `rate_hz`: the open stream's sample rate, which gives a period its seconds.
pub fn signal_rows(
    kind: SignalKind,
    sine: SineSetting,
    band: Option<&ac2_proto::model::BandLimit>,
    period: u32,
    rate_hz: Option<u32>,
) -> Vec<SignalRowText> {
    SignalRow::shown(kind)
        .into_iter()
        .map(|row| SignalRowText {
            row,
            title: row.title(),
            value: match row {
                SignalRow::Signal => kind.name().to_owned(),
                SignalRow::Frequency => format::freq_exact(sine.freq.0),
                SignalRow::Band => crate::stim_bar::band_text(band),
                SignalRow::Period => crate::stim_bar::period_text(period, rate_hz),
            },
        })
        .collect()
}

/// The settings section of the rows.
pub const SIGNAL_SECTION: &str = "Stimulus";
/// The signal row: title, its hint line.
pub const SIGNAL_ROW: &str = "Default signal";
pub const SIGNAL_ROW_HINT: &str = "What a new measurement starts with. The measurements there \
     are, and what is armed or plays, stay as they are.";
/// The sine frequency row.
pub const SINE_FREQ_ROW: &str = "Default sine frequency";
pub const SINE_FREQ_HINT: &str =
    "What a new sine plays. Type a frequency (997, 1k, 1.5 kHz), then Enter.";
/// The noise's rows.
pub const NOISE_BAND_ROW: &str = "Default noise band";
pub const NOISE_BAND_HINT: &str =
    "A new noise's band. Type corners (100-10k, 100-, -10k) or full, then Enter.";
pub const NOISE_PERIOD_ROW: &str = "Default noise period";
pub const NOISE_PERIOD_HINT: &str =
    "A new periodic noise's period. Type samples, a power of two, then Enter.";
pub const SINE_FREQ_EMPTY: &str = "type the sine's frequency (e.g. 1k), then Enter";

/// A signal by name, a sine with its frequency to the hundredth of a hertz as the
/// harmonics plate prints it: a sine on an FFT bin (`999.76 Hz`) must not read `1.00 kHz`
/// here and its true frequency there.
pub fn signal_name(s: &Signal) -> String {
    match s {
        Signal::White => "white".into(),
        Signal::Pink => "pink".into(),
        Signal::PeriodicPink { .. } => "periodic pink".into(),
        Signal::Sine { freq, .. } => format!("sine {}", format::freq_exact(freq.0)),
    }
}

fn level_text(l: Dbfs) -> String {
    format!("{} dBFS", short_number(l.0))
}

/// Whole numbers without decimals (`−50`, `3`), else one (`−50.5`).
fn short_number(v: f64) -> String {
    let one = format::fixed(v, 1);
    match one.strip_suffix(".0") {
        Some(whole) => whole.to_string(),
        None => one,
    }
}

/// The stimulus of a rig not shown, armed or playing: sound from a system the operator is
/// not looking at is never silent in the UI.
#[derive(Clone, Debug, PartialEq)]
pub struct Elsewhere {
    /// The rig, by name.
    pub rig: String,
    /// Playing (else armed).
    pub firing: bool,
    /// Its level, as the rig's generator has it.
    pub level: Dbfs,
}

/// The stimulus bar's chip for `e`, beside the stop that stops every rig's: `▶ pupu −20 dBFS`,
/// `pupu armed −20 dBFS`.
pub fn elsewhere_chip(e: &Elsewhere) -> String {
    let level = level_text(e.level);
    if e.firing {
        format!("▶ {} {level}", e.rig)
    } else {
        format!("{} armed {level}", e.rig)
    }
}

/// The stop's tip with more than one rig: it stops every generator of each.
pub fn stop_every_rig_tip(stop: &str) -> String {
    format!("{stop} stops every generator of every rig")
}

#[cfg(test)]
mod tests;
