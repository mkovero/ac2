//! Input meters and channel labels of the stream and measurement dialogs: how full a bar
//! is, what it reads and which state colours it, and what an input or output is called.
//!
//! Scale: −60 … 0 dBFS, linear in dB. Below −60 dBFS a bar is empty, but the readout keeps
//! the number down to −120 dBFS: a measurement mic's room noise (−70 … −90 dBFS) is the
//! floor every later measurement sits on, so it is worth reading before a sweep. Only digital
//! silence (or less than −120 dBFS) reads `—`. RMS is the bar, the
//! sample peak a tick on it, so a noise stimulus (crest ≈ 12 dB) shows both its body and
//! its headroom.

use crate::format::{self, NO_VALUE};

/// Lowest level shown, dBFS.
pub const FLOOR_DBFS: f64 = -60.0;
/// Lowest level the readout prints, dBFS; below it (or digital silence) it reads `—`.
pub const READOUT_FLOOR_DBFS: f64 = -120.0;
/// RMS below this reads as no signal.
pub const SIGNAL_DBFS: f64 = -50.0;
/// Peak above this is close to clipping.
pub const HOT_PEAK_DBFS: f64 = -6.0;

/// What a meter shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeterState {
    /// Nothing measured yet (no frame for this input).
    NoData,
    /// Below [`SIGNAL_DBFS`].
    Silent,
    /// Signal with headroom.
    Signal,
    /// Peak within 6 dB of full scale.
    Hot,
    /// Clipped (now, or within the hold time).
    Clip,
}

/// One input's meter.
#[derive(Clone, Debug, PartialEq)]
pub struct MeterReading {
    /// Bar length, 0 … 1 (RMS).
    pub rms_fill: f32,
    /// Peak tick position, 0 … 1.
    pub peak_fill: f32,
    /// RMS readout: `−12.3`, or `—` for digital silence (below [`READOUT_FLOOR_DBFS`]).
    pub text: String,
    pub state: MeterState,
}

fn fill(dbfs: f64) -> f32 {
    if dbfs.is_finite() {
        ((dbfs - FLOOR_DBFS) / -FLOOR_DBFS).clamp(0.0, 1.0) as f32
    } else {
        0.0
    }
}

impl MeterReading {
    /// No frame for this input.
    pub fn none() -> Self {
        Self {
            rms_fill: 0.0,
            peak_fill: 0.0,
            text: NO_VALUE.into(),
            state: MeterState::NoData,
        }
    }

    /// From a frame's peak and RMS (dBFS; −∞ for digital silence, NaN for no reading: a
    /// remote input whose rig sent no levels) and clip state (`clipped` = in this
    /// interval or held).
    pub fn new(peak_dbfs: f32, rms_dbfs: f32, clipped: bool) -> Self {
        if peak_dbfs.is_nan() && rms_dbfs.is_nan() {
            return Self::none();
        }
        let (peak, rms) = (f64::from(peak_dbfs), f64::from(rms_dbfs));
        let state = if clipped {
            MeterState::Clip
        } else if peak.is_finite() && peak >= HOT_PEAK_DBFS {
            MeterState::Hot
        } else if rms.is_finite() && rms >= SIGNAL_DBFS {
            MeterState::Signal
        } else {
            MeterState::Silent
        };
        let text = if rms.is_finite() && rms >= READOUT_FLOOR_DBFS {
            format::fixed(rms, 1)
        } else {
            NO_VALUE.into()
        };
        Self {
            rms_fill: fill(rms),
            peak_fill: fill(peak),
            text,
            state,
        }
    }

    /// The readout with its unit: `−12.3 dBFS`, `—`.
    pub fn with_unit(&self) -> String {
        if self.text == NO_VALUE {
            self.text.clone()
        } else {
            format!("{} dBFS", self.text)
        }
    }
}

/// What an input is called: the mic name the operator gave it, else the name the backend
/// gives the channel, else `Input N` (one-based). An output opened as a source is its
/// output, `out 5`: it has no capsule to name and no capture port of the device.
pub fn input_name(channel: u16, mic: Option<&str>, device_name: Option<&str>) -> String {
    fn named(s: Option<&str>) -> Option<&str> {
        s.map(str::trim).filter(|s| !s.is_empty())
    }
    if let Some(n) = ac2_proto::model::output_source(channel) {
        return output_source_name(n);
    }
    // A remote channel is numbered by its slot: its own number says nothing here.
    if ac2_proto::model::remote_slot(channel).is_some() {
        return named(mic).map_or_else(|| ac2_proto::model::input_words(channel), str::to_owned);
    }
    named(mic).or(named(device_name)).map_or_else(
        || format!("Input {}", u32::from(channel) + 1),
        str::to_owned,
    )
}

/// An input of a named pair, named as the Inputs list marks its side: `Ref L`, `Ref R`.
pub fn pair_side_name(pair: &str, right: bool) -> String {
    let mark = if right { PAIR_MARKS.1 } else { PAIR_MARKS.0 };
    format!("{pair} {mark}")
}

pub use ac2_proto::model::output_source_name;

/// A stream channel a dialog lists although the stream does not capture it, so an edit
/// does not move a measurement to another input unasked: `In 3 (not captured)`,
/// `out 5 (not captured)`, `remote input 2 (not captured)` (its rig is not known any more).
pub fn not_captured_choice(channel: u16) -> String {
    format!("{} (not captured)", unlisted_name(channel))
}

/// A stream channel no list names, as a dialog's row would: `In 3`, `out 5`,
/// `remote input 2`.
pub fn unlisted_name(channel: u16) -> String {
    if channel < ac2_proto::model::OUT_BASE {
        format!("In {}", channel + 1)
    } else {
        ac2_proto::model::input_words(channel)
    }
}

/// A spare input (a port held open for a connection made later) with no name of its own:
/// `Input 11`, by its channel as any unnamed input, in the audio I/O dialog, the pickers and
/// the Inputs list alike. Its port's name is the stream's, not what is plugged into it.
pub fn spare_input_name(channel: u16) -> String {
    input_name(channel, None, None)
}

/// What an output is called: the backend's name, else `Output N`.
pub fn output_name(channel: u16, device_name: Option<&str>) -> String {
    device_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(
            || format!("Output {}", u32::from(channel) + 1),
            str::to_owned,
        )
}

/// A channel choice in a list: `2 · Room mic`. A remote input's name already says its rig
/// and that rig's input (`ketunkolo in 1`), an output source's its output (`out 5`): either
/// goes without a number of this rig's inputs.
pub fn channel_choice(channel: u16, name: &str) -> String {
    if names_itself(channel) {
        return name.to_owned();
    }
    format!("{} · {name}", u32::from(channel) + 1)
}

/// What the row's name is followed by: the reference role, else the input's declared kind.
/// The word is the same in the Audio & I/O chips, the toasts and the user guide.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputRole {
    /// The loopback return of the stimulus.
    Reference,
    /// A measurement microphone.
    Mic,
    /// Analogue line level.
    Line,
    /// A digital feed.
    Digital,
}

impl InputRole {
    /// The word after the name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Reference => "reference",
            Self::Mic => "mic",
            Self::Line => "line",
            Self::Digital => "digital",
        }
    }
}

/// What the operation in focus (the running sweep, else the selected measurement) uses an
/// input as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputUse {
    Reference,
    Measurement,
}

impl InputUse {
    /// The short mark next to the meter.
    pub fn tag(self) -> &'static str {
        match self {
            Self::Reference => "REF",
            Self::Measurement => "MEAS",
        }
    }
}

/// A stream input's row in the always-on meters: its label, what the operation in focus
/// uses it as, and its reading.
#[derive(Clone, Debug, PartialEq)]
pub struct InputRow {
    /// The input, or a pair's left input.
    pub channel: u16,
    pub label: String,
    pub used: Option<InputUse>,
    /// The input's reading, or the pair's left reading.
    pub reading: MeterReading,
    /// A line calibration's `dBu · full scale +13.0 dBu · 3 h ago`; `None` for an
    /// uncalibrated line or digital input, whose numbers carry their unit, and for a mic,
    /// whose label names its curve.
    pub cal: Option<String>,
    /// A pair's right input and its reading: the row then draws two meters, `L` and `R`.
    pub right: Option<(u16, MeterReading)>,
}

impl InputRow {
    /// The row's label line: the label, then the line calibration it reads by, where the
    /// mic's curve already is for a mic.
    pub fn label_line(&self) -> String {
        match &self.cal {
            Some(c) => format!("{} · {c}", self.label),
            None => self.label.clone(),
        }
    }
}

/// The mark beside a pair's meter.
pub const PAIR_MARKS: (&str, &str) = ("L", "R");

/// What a line or digital input reads without a line calibration.
pub const DBFS: &str = "dBFS";

/// A stream input's label: its name ([`input_name`]), its role, and the one-based input
/// number when the name does not already say it, with the mic curve in use
/// ([`crate::cal::curve_short`]) after a mic's name: `MM1 34804 · 90° · mic (in 1)`,
/// `loopback · reference (in 2)`, `Input 3 · mic`, `capture_4 (in 4)`.
pub fn input_label(
    channel: u16,
    name: &str,
    curve: Option<&str>,
    role: Option<InputRole>,
) -> String {
    let n = u32::from(channel) + 1;
    let generic = name == format!("Input {n}") || names_itself(channel);
    let mut s = name.to_owned();
    if let Some(c) = curve {
        s.push_str(" · ");
        s.push_str(c);
    }
    if let Some(r) = role {
        s.push_str(" · ");
        s.push_str(r.name());
    }
    if !generic {
        s.push_str(&format!(" (in {n})"));
    }
    s
}

/// Whether stream channel `channel`'s name says where it is: a remote input names its rig's
/// input, an output source its output. Its stream channel number is no input of any rig.
fn names_itself(channel: u16) -> bool {
    ac2_proto::model::remote_slot(channel).is_some()
        || ac2_proto::model::output_source(channel).is_some()
}

/// The name of a pair not named by the operator: `Main L + Main R`.
pub fn pair_name(left: &str, right: &str) -> String {
    format!("{left} + {right}")
}

/// A pair's row label: the pair's name, the kind of both inputs, `pair`, and both inputs
/// (the name of a pair never says them both): `Main L + Main R · line · pair (in 3, 4)`,
/// `Stereo bus · digital · pair (in 5, 6)`. `sides`: each side's stream channel with its
/// name, which names a side on another rig (`pupu in 2`; its stream channel number is no
/// input of any rig). `kind`: `None` when the sides' kinds are not one known kind (a side
/// on another rig is what that rig declares), and then none is claimed.
pub fn pair_label(sides: [(u16, &str); 2], name: &str, kind: Option<InputRole>) -> String {
    let side = |(c, n): (u16, &str)| match names_itself(c) {
        true => n.to_owned(),
        false => (u32::from(c) + 1).to_string(),
    };
    let kind = kind.map_or_else(String::new, |k| format!(" · {}", k.name()));
    format!(
        "{name}{kind} · pair (in {}, {})",
        side(sides[0]),
        side(sides[1])
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_states_and_text() {
        let m = MeterReading::new(-6.0, -18.0, false);
        assert_eq!(m.state, MeterState::Hot);
        assert!((m.rms_fill - 0.7).abs() < 1e-6);
        assert!((m.peak_fill - 0.9).abs() < 1e-6);
        assert_eq!(m.text, "\u{2212}18.0");
        assert_eq!(m.with_unit(), "\u{2212}18.0 dBFS");
        assert_eq!(
            MeterReading::new(-20.0, -32.0, false).state,
            MeterState::Signal
        );
        let quiet = MeterReading::new(-58.0, -70.0, false);
        assert_eq!(quiet.state, MeterState::Silent);
        assert_eq!(quiet.text, "\u{2212}70.0");
        assert_eq!(quiet.rms_fill, 0.0);
        assert_eq!(MeterReading::new(-120.0, -130.0, false).text, NO_VALUE);
        let silent = MeterReading::new(f32::NEG_INFINITY, f32::NEG_INFINITY, false);
        assert_eq!(silent.state, MeterState::Silent);
        assert_eq!(silent.with_unit(), NO_VALUE);
        assert_eq!(
            MeterReading::new(-40.0, -50.0, true).state,
            MeterState::Clip
        );
        assert_eq!(MeterReading::new(3.0, 0.5, false).rms_fill, 1.0);
        assert_eq!(MeterReading::none().state, MeterState::NoData);
        // A remote input whose rig sent no levels has no reading, not silence.
        assert_eq!(
            MeterReading::new(f32::NAN, f32::NAN, false),
            MeterReading::none()
        );
    }

    #[test]
    fn names_fall_back_in_order() {
        assert_eq!(input_name(2, None, None), "Input 3");
        assert_eq!(input_name(2, None, Some("capture_3")), "capture_3");
        assert_eq!(input_name(2, Some("M30 FOH"), Some("capture_3")), "M30 FOH");
        assert_eq!(input_name(0, Some("  "), Some("")), "Input 1");
        let (out5, remote2) = (
            ac2_proto::model::OUT_BASE + 4,
            ac2_proto::model::REMOTE_BASE + 1,
        );
        assert_eq!(input_name(out5, None, None), "out 5");
        assert_eq!(input_name(remote2, None, None), "remote input 2");
        assert_eq!(input_name(remote2, Some("M30 FOH"), None), "M30 FOH");
        assert_eq!(
            [2, out5, remote2].map(unlisted_name),
            ["In 3", "out 5", "remote input 2"]
        );
        assert_eq!(output_name(1, None), "Output 2");
        assert_eq!(output_name(1, Some("playback_2")), "playback_2");
        assert_eq!(channel_choice(1, "Room mic"), "2 · Room mic");
        assert_eq!(pair_side_name("Ref", false), "Ref L");
        assert_eq!(pair_side_name("Ref", true), "Ref R");
        assert_eq!(channel_choice(10, &spare_input_name(10)), "11 · Input 11");
        assert_eq!(
            input_label(10, &spare_input_name(10), None, Some(InputRole::Reference)),
            "Input 11 · reference"
        );
    }

    #[test]
    fn an_output_source_is_its_output_everywhere_an_input_is_named() {
        let out5 = ac2_proto::model::OUT_BASE + 4;
        assert_eq!(input_name(out5, None, None), "out 5");
        // No capsule and no capture port: a mic or device name is another channel's.
        assert_eq!(
            input_name(out5, Some("MM1"), Some("capture_16389")),
            "out 5"
        );
        assert_eq!(channel_choice(out5, "out 5"), "out 5");
        assert_eq!(
            input_label(out5, "out 5", None, Some(InputRole::Digital)),
            "out 5 · digital"
        );
        assert_eq!(not_captured_choice(out5), "out 5 (not captured)");
        assert_eq!(not_captured_choice(2), "In 3 (not captured)");
        assert_eq!(
            not_captured_choice(ac2_proto::model::REMOTE_BASE + 1),
            "remote input 2 (not captured)"
        );
    }

    #[test]
    fn input_labels_name_the_role_and_the_input() {
        assert_eq!(
            input_label(0, "MM1 34804", None, Some(InputRole::Mic)),
            "MM1 34804 · mic (in 1)"
        );
        assert_eq!(
            input_label(0, "MM1 34804", Some("90°"), Some(InputRole::Mic)),
            "MM1 34804 · 90° · mic (in 1)"
        );
        assert_eq!(
            input_label(1, "loopback", None, Some(InputRole::Reference)),
            "loopback · reference (in 2)"
        );
        assert_eq!(
            input_label(2, "Input 3", None, Some(InputRole::Mic)),
            "Input 3 · mic"
        );
        assert_eq!(input_label(3, "capture_4", None, None), "capture_4 (in 4)");
        assert_eq!(input_label(3, "Input 4", None, None), "Input 4");
        assert_eq!(InputUse::Reference.tag(), "REF");
        assert_eq!(InputUse::Measurement.tag(), "MEAS");
    }

    #[test]
    fn input_labels_name_the_kind_and_a_pair_is_one_row() {
        assert_eq!(
            input_label(2, "Main L", None, Some(InputRole::Line)),
            "Main L · line (in 3)"
        );
        assert_eq!(
            input_label(4, "AES 1", None, Some(InputRole::Digital)),
            "AES 1 · digital (in 5)"
        );
        assert_eq!(
            input_label(1, "loopback", None, Some(InputRole::Reference)),
            "loopback · reference (in 2)"
        );
        assert_eq!(pair_name("Main L", "Main R"), "Main L + Main R");
        assert_eq!(
            pair_label(
                [(2, "Main L"), (3, "Main R")],
                &pair_name("Main L", "Main R"),
                Some(InputRole::Line)
            ),
            "Main L + Main R · line · pair (in 3, 4)"
        );
        assert_eq!(
            pair_label([(4, ""), (5, "")], "Stereo bus", Some(InputRole::Digital)),
            "Stereo bus · digital · pair (in 5, 6)"
        );
        let remote = ac2_proto::model::REMOTE_BASE + 1;
        assert_eq!(
            pair_label([(2, "Main L"), (remote, "pupu in 2")], "Main", None),
            "Main · pair (in 3, pupu in 2)"
        );
        assert_eq!(PAIR_MARKS, ("L", "R"));
        assert_eq!(DBFS, "dBFS");
    }
}
