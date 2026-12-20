//! What an input of this rig uses (`docs/design/q7-calibration.md` §3): its sensitivity
//! calibration and mic curve by the matching rules, and the meter face they give.

use super::{Sensitivity, dbu_fs, mic};
use crate::model::{
    CalEntry, CurveChoice, DeviceId, InputKind, InputSetup, LineCalEntry, MeterFace, Mic,
    MicCurveRef, State,
};

/// Which mic curve an input applies, and when none, why.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CurveUse<'a> {
    /// The input has no mic name: no curve can apply.
    NoMic,
    /// The mic has no curve in the library.
    NoneStored {
        /// Mic name.
        mic: &'a str,
    },
    /// The mic has curves and none is chosen: none applies until the operator chooses.
    NotChosen {
        /// Mic name.
        mic: &'a str,
        /// Its curves.
        stored: &'a [MicCurveRef],
    },
    /// Switched off.
    Off {
        /// Mic name.
        mic: &'a str,
    },
    /// The chosen curve is not stored for this mic (deleted, or the mic renamed).
    Missing {
        /// Mic name.
        mic: &'a str,
        /// Chosen label.
        label: &'a str,
    },
    /// Another rig's input with a mic name on which that rig applies no curve: that rig
    /// relays the curve it applies, not why none does.
    NotApplied {
        /// Mic name.
        mic: &'a str,
    },
    /// Applied.
    Applied {
        /// Mic name.
        mic: &'a str,
        /// The curve.
        curve: &'a MicCurveRef,
    },
}

impl<'a> CurveUse<'a> {
    /// The curve applied.
    pub fn applied(&self) -> Option<&'a MicCurveRef> {
        match self {
            Self::Applied { curve, .. } => Some(curve),
            _ => None,
        }
    }
}

/// What an input uses.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InputUse<'a> {
    /// Input channel.
    pub channel: u16,
    /// What is on it ([`default_kind`] when undeclared).
    pub kind: &'a InputKind,
    /// Mic name on the input setup.
    pub mic: Option<&'a str>,
    /// Sensitivity calibration.
    pub sensitivity: Sensitivity<'a>,
    /// Mic curve.
    pub curve: CurveUse<'a>,
}

/// The kind of an undeclared input, with the lifetime of the state it is read from.
pub(super) static DEFAULT_KIND: InputKind = InputKind::Mic {
    mic: None,
    curve: CurveChoice::NotChosen,
};

/// The kind of an output opened as a source: the very sample written to the output, so 0
/// dBFS is its full scale and there is no converter or capsule to calibrate.
static OUTPUT_SOURCE_KIND: InputKind = InputKind::Digital;

/// The kind of undeclared stream channel `channel`: [`OUTPUT_SOURCE_KIND`] on an output
/// opened as a source, [`DEFAULT_KIND`] on any other.
pub(super) fn undeclared_kind(channel: u16) -> &'static InputKind {
    if crate::model::output_source(channel).is_some() {
        &OUTPUT_SOURCE_KIND
    } else {
        &DEFAULT_KIND
    }
}

/// What input `channel` of capture device `device` uses (`None`: no open stream, so only
/// calibrations of the input's mic on any device can match).
///
/// A mic's sensitivity, first match wins: the entry (device, input, mic) → verified; the
/// newest on (device, input) → other mic / input; the newest for the mic anywhere → other
/// mic / input; else uncalibrated. Curve: the input's chosen curve of its mic, only that
/// one. A line input: its line calibration on (device, input), else uncalibrated (dBFS). A
/// digital input is never calibrated.
pub fn input_use<'a>(
    calibrations: &'a [CalEntry],
    line_calibrations: &'a [LineCalEntry],
    mics: &'a [Mic],
    inputs: &'a [InputSetup],
    device: Option<&DeviceId>,
    channel: u16,
) -> InputUse<'a> {
    let row = inputs.iter().find(|i| i.channel == channel);
    let kind = row.map_or(undeclared_kind(channel), |r| &r.kind);
    let (mic_name, choice) = match kind {
        InputKind::Mic { mic, curve } => (mic.as_deref(), Some(curve)),
        InputKind::Line => {
            let line = device.and_then(|d| {
                line_calibrations
                    .iter()
                    .find(|e| e.key.device == *d && e.key.channel == channel)
            });
            return InputUse {
                channel,
                kind,
                mic: None,
                sensitivity: line.map_or(Sensitivity::Uncalibrated, Sensitivity::Line),
                curve: CurveUse::NoMic,
            };
        }
        InputKind::Digital => {
            return InputUse {
                channel,
                kind,
                mic: None,
                sensitivity: Sensitivity::Uncalibrated,
                curve: CurveUse::NoMic,
            };
        }
    };
    let here =
        |e: &&CalEntry| device.is_some_and(|d| e.key.device == *d) && e.key.channel == channel;
    let newest =
        |it: &mut dyn Iterator<Item = &'a CalEntry>| it.max_by_key(|e| e.spl.calibrated_at);
    let sensitivity = if let Some(e) =
        mic_name.and_then(|m| calibrations.iter().find(|e| here(e) && e.key.mic == m))
    {
        Sensitivity::Verified(e)
    } else if let Some(e) = newest(&mut calibrations.iter().filter(here)).or_else(|| {
        mic_name.and_then(|m| newest(&mut calibrations.iter().filter(|e| e.key.mic == m)))
    }) {
        Sensitivity::OtherMicOrInput(e)
    } else {
        Sensitivity::Uncalibrated
    };
    let curve = match (mic_name, choice) {
        (None, _) | (_, None) => CurveUse::NoMic,
        (Some(m), Some(choice)) => {
            let stored = mic(mics, m).map_or(&[][..], |x| x.curves.as_slice());
            match choice {
                CurveChoice::Off => CurveUse::Off { mic: m },
                CurveChoice::Curve { label } => match stored.iter().find(|c| c.label == *label) {
                    Some(c) => CurveUse::Applied { mic: m, curve: c },
                    None => CurveUse::Missing { mic: m, label },
                },
                CurveChoice::NotChosen if stored.is_empty() => CurveUse::NoneStored { mic: m },
                CurveChoice::NotChosen => CurveUse::NotChosen { mic: m, stored },
            }
        }
    };
    InputUse {
        channel,
        kind,
        mic: mic_name,
        sensitivity,
        curve,
    }
}

impl InputUse<'_> {
    /// What its meters read in: dBu on a line calibration, dB SPL on a sensitivity
    /// calibration, else dBFS.
    pub fn face(&self) -> MeterFace {
        match self.sensitivity {
            Sensitivity::Line(e) => MeterFace::Dbu {
                full_scale: dbu_fs(e.line.v_fs.0),
            },
            Sensitivity::Verified(e) | Sensitivity::OtherMicOrInput(e) => MeterFace::DbSpl {
                full_scale: crate::units::DbSpl(e.spl.sensitivity.0),
            },
            Sensitivity::Uncalibrated => MeterFace::Dbfs,
        }
    }
}

/// [`input_use`] on the open stream's capture device: this rig's own inputs. A stream
/// channel that may be another rig's input reads through [`stream_input`].
pub fn state_input_use(s: &State, channel: u16) -> InputUse<'_> {
    input_use(
        &s.calibrations,
        &s.line_calibrations,
        &s.mics,
        &s.inputs,
        s.stream.open.as_ref().map(|o| &o.input_device),
        channel,
    )
}
