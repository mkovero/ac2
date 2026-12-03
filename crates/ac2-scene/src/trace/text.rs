//! What a trace's notes say in words: an import's notes, an IR file, the mic and the mic
//! curve applied to it.

use super::*;

/// What an import note tells the operator.
pub fn import_note(n: ImportNote) -> &'static str {
    match n {
        ImportNote::SweepOffGrid => {
            "sweep export off the grid its header names: the response was resampled and \
             the distortion (never resampled) dropped"
        }
        ImportNote::MicCurveNotApplied => {
            "the export showed a mic curve applied after capture; the columns are without \
             it (apply it again: ac2 trace mic)"
        }
        ImportNote::IrTruncated => {
            "impulse response longer than the 131072 samples a trace keeps: cut from shortly \
             before its peak"
        }
    }
}

/// An imported impulse-response file in one line, the same in the app and the CLI:
/// `IR · channel 2 of 2 · 48 kHz · 4096 samples · peak at 2.083 ms · whole file · phase re peak`.
pub fn ir_file_text(f: &ac2_proto::model::IrFile) -> String {
    use ac2_proto::model::{IrAlign, IrImportWindow};
    let rate = format!("{} kHz", f.sample_rate_hz.0 / 1000.0);
    let samples = if u64::from(f.kept) == f.frames {
        format!("{} samples", f.frames)
    } else {
        format!("{} of {} samples from {}", f.kept, f.frames, f.first)
    };
    let window = match f.import.window {
        IrImportWindow::Whole => "whole file".to_owned(),
        IrImportWindow::Gate { pre, post } => format!(
            "gate {} before, {} after the peak",
            crate::format::ms(pre.0, 1),
            crate::format::ms(post.0, 1)
        ),
    };
    let align = match f.import.align {
        IrAlign::Peak => "phase re peak",
        IrAlign::Start => "phase re file start",
    };
    format!(
        "IR · channel {} of {} · {rate} · {samples} · peak at {} · {window} · {align}",
        u32::from(f.channel) + 1,
        f.channels,
        crate::format::ms(f.peak.0, 3),
    )
}

/// A trace's mic and curve, e.g. `MM1 34804 (curve 90° in the columns, file …)`,
/// `MM1 34804 (curve 90° applied after capture, 0 dB at 1000 Hz, file …)`, `—`.
pub fn mic_text(mic: Option<&MicState>, applied: Option<&TraceMicCurve>) -> String {
    match (mic, applied) {
        (_, Some(a)) => format!(
            "{} (curve {} applied after capture, 0 dB at {} Hz, file {})",
            a.mic,
            a.curve.label,
            crate::format::fixed(a.f_norm.0, 0),
            a.curve.file_name
        ),
        (Some(m), None) => match &m.curve {
            Some(c) => format!(
                "{} (curve {} in the columns, file {})",
                m.name, c.label, c.file_name
            ),
            None => format!("{} (no curve)", m.name),
        },
        (None, None) => "—".into(),
    }
}

/// The mic-curve note of a stored trace's caption: `mic curve: MM1 34804 90°` whether the
/// curve is in its columns or applied afterwards; nothing without one.
pub fn curve_note(mic: Option<&MicState>, applied: Option<&TraceMicCurve>) -> Option<String> {
    match (mic, applied) {
        (_, Some(a)) => Some(format!(
            "mic curve: {}",
            crate::cal::curve_name(&a.mic, &a.curve.label)
        )),
        (Some(m), None) => m
            .curve
            .as_ref()
            .map(|c| format!("mic curve: {}", crate::cal::curve_name(&m.name, &c.label))),
        (None, None) => None,
    }
}
