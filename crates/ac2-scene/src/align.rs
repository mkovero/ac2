//! An alignment of two systems in their overlap, as the app and the CLI say it
//! (`docs/design/alignment.md`): which one to delay and by how much, the polarity, how well
//! it fits, how fully the two then add; and the alignment view ([`view`]). The daemon fits; this only words and draws.

use ac2_proto::model::{
    AlignBand, AlignCandidate, AlignFit, AlignNoFit, AlignOutcome, AlignSide, AlignState,
};

use crate::format;
use crate::readout::delay_readout;

pub mod view;

/// Between the two systems' names in an alignment's expression: `Sub ↔ Main`.
pub const SYMBOL: &str = "↔";

/// `60–120 Hz`; `800 Hz–1.80 kHz` across the kilohertz.
pub fn band_text(b: AlignBand) -> String {
    if b.hi_hz.0 < 1000.0 {
        format!(
            "{}–{} Hz",
            format::freq_tick(b.lo_hz.0),
            format::freq_tick(b.hi_hz.0)
        )
    } else {
        format!(
            "{}–{}",
            format::freq_readout(b.lo_hz.0),
            format::freq_readout(b.hi_hz.0)
        )
    }
}

/// The name of the one `c` delays.
pub fn delayed<'a>(c: &AlignCandidate, a: &'a str, b: &'a str) -> &'a str {
    match c.delayed {
        AlignSide::A => a,
        AlignSide::B => b,
    }
}

/// A delay that reads 0.00 ms delays neither: which side it names is the sign of noise
/// below the readout's resolution.
fn none_needed(c: &AlignCandidate) -> bool {
    format::delay(c.delay.0)
        .chars()
        .filter(char::is_ascii_digit)
        .all(|ch| ch == '0')
}

/// `Main: delay 4.21 ms · 1.45 m @ 20 °C · polarity normal`; `… · polarity inverted`;
/// `no delay · polarity normal`. The name leads so that a system named "Delay tower" never
/// reads "Delay Delay tower".
pub fn suggestion(c: &AlignCandidate, a: &str, b: &str, temp_c: f64) -> String {
    let who = delayed(c, a, b);
    let polarity = if c.inverted { "inverted" } else { "normal" };
    if none_needed(c) {
        return format!("no delay · polarity {polarity}");
    }
    format!(
        "{who}: delay {} · polarity {polarity}",
        delay_readout(c.delay.0, temp_c)
    )
}

/// `Main +9.80 ms inverted, ±41°`; `Sub +1.20 ms, ±14°`; `no delay inverted, ±41°`.
pub fn short(c: &AlignCandidate, a: &str, b: &str) -> String {
    if none_needed(c) {
        return format!(
            "no delay{}, ±{}°",
            if c.inverted { " inverted" } else { "" },
            format::fixed(c.residual_deg, 0)
        );
    }
    format!(
        "{} +{}{}, ±{}°",
        delayed(c, a, b),
        format::delay(c.delay.0),
        if c.inverted { " inverted" } else { "" },
        format::fixed(c.residual_deg, 0)
    )
}

/// The aligned sum's legend note: `aligned: Main +4.21 ms`, `aligned: no delay inverted`.
pub fn legend_note(fit: &AlignFit, a: &str, b: &str) -> String {
    let c = &fit.best;
    if none_needed(c) {
        return format!(
            "aligned: no delay{}",
            if c.inverted { " inverted" } else { "" }
        );
    }
    format!(
        "aligned: {} +{}{}",
        delayed(c, a, b),
        format::delay(c.delay.0),
        if c.inverted { " inverted" } else { "" }
    )
}

/// Why there is no fit, in the band's words.
pub fn no_fit(why: AlignNoFit, band: AlignBand) -> String {
    let b = band_text(band);
    match why {
        AlignNoFit::FewOperands => "waiting for both curves (see the banner)".into(),
        AlignNoFit::FewColumns { found } => format!(
            "{found} {} with both curves in {b}: widen the band, or check both reach it",
            if found == 1 { "column" } else { "columns" }
        ),
        AlignNoFit::NoWeight => format!("no coherent signal from both curves in {b}"),
    }
}

/// The readout plate: a headline (what to do, or `No fit`) and the lines under it.
#[derive(Clone, Debug, PartialEq)]
pub struct Readout {
    pub headline: String,
    pub lines: Vec<String>,
    /// A fit was found (the headline says what to do).
    pub fit: bool,
}

/// The readout of `state` for systems `a` and `b` aligned in `band`.
pub fn readout(state: &AlignState, a: &str, b: &str, band: AlignBand, temp_c: f64) -> Readout {
    match &state.outcome {
        AlignOutcome::NoFit { why } => Readout {
            headline: "No fit".into(),
            lines: vec![no_fit(*why, band)],
            fit: false,
        },
        AlignOutcome::Fit { fit } => {
            let mut lines = vec![format!(
                "residual ±{}° over {} · summation {} → {} (worst {} → {})",
                format::fixed(fit.best.residual_deg, 0),
                band_text(band),
                format::db_readout(fit.before.mean_db),
                format::db_readout(fit.after.mean_db),
                format::db_readout(fit.before.worst_db),
                format::db_readout(fit.after.worst_db),
            )];
            if let Some(o) = &fit.other_polarity {
                lines.push(format!("other polarity: {}", short(o, a, b)));
            }
            if let Some(r) = &fit.runner_up {
                lines.push(format!(
                    "also fits: {} — the band is too narrow to tell: pick by distance",
                    short(r, a, b)
                ));
            }
            Readout {
                headline: suggestion(&fit.best, a, b, temp_c),
                lines,
                fit: true,
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
