//! The summary of a stored sweep in words, as `ac2 sweep run` prints it when its run is done
//! and the sweep pane's summary plate shows it: the arrival and reference level, THD at a
//! few frequencies, each order's highest point, the reference's own, each crosstalk input,
//! and where an order comes near the reference's own.

use ac2_proto::model::SweepData;

use super::reading::*;
use crate::format;
use crate::view::DistortionUnit;

/// A sweep's summary lines, each without the CLI's indent.
#[derive(Clone, Debug, PartialEq)]
pub struct SummaryText {
    /// `arrival 12.50 ms · reference −20.0 dB · 2 × 3.00 s`, with `CLIPPED: lower the level`
    /// when the run clipped.
    pub head: String,
    /// THD at each frequency, each order's highest point, the reference's own, the
    /// crosstalk inputs: a line each.
    pub readings: Vec<String>,
    /// Where an order reads within [`REFERENCE_BOUND_DB`] of the reference's own.
    pub near_reference: Vec<String>,
}

/// The summary of `s` over `freqs`, its readings in dB.
pub fn summary_text(s: &SweepData, freqs: &[f64]) -> SummaryText {
    let sum = summary(s, freqs);
    let unit = DistortionUnit::Db;
    let head = format!(
        "arrival {} · reference {} · {} × {} s{}",
        format::delay(s.info.arrival.0),
        format::db_readout(s.info.reference_level.0),
        s.info.repeats,
        format::fixed(s.info.duration.0, 2),
        if s.info.clipped {
            " · CLIPPED: lower the level"
        } else {
            ""
        }
    );
    let mut readings = Vec::new();
    for (f, r) in &sum.thd {
        readings.push(format!(
            "THD at {:>9}  {:>12}  {}",
            format::freq_readout(*f),
            reading_text(*r, unit),
            match r {
                Reading::Level(v) => percent_text(*v),
                _ => String::new(),
            }
        ));
    }
    for (k, p) in &sum.peaks {
        readings.push(match p {
            Some((f, v)) => format!(
                "max {:<3}         {:>12}  {} at {}",
                order_name(*k),
                db_text(*v),
                percent_text(*v),
                format::freq_readout(*f)
            ),
            None => format!(
                "max {:<3}         below the noise floor everywhere",
                order_name(*k)
            ),
        });
    }
    for (k, p) in &sum.reference_peaks {
        let name = reference_order_name(*k);
        readings.push(match p {
            Some((f, v)) => format!(
                "max {name:<12}{:>12}  {} at {}",
                db_text(*v),
                percent_text(*v),
                format::freq_readout(*f)
            ),
            None => format!("max {name:<12} below the noise floor everywhere"),
        });
    }
    for x in &sum.crosstalk {
        readings.extend(crosstalk_lines(x, unit));
    }
    let near_reference = sum
        .near_reference
        .iter()
        .map(|n| {
            format!(
                "{}: the loopback's own distortion may be in it",
                near_reference_text(n)
            )
        })
        .collect();
    SummaryText {
        head,
        readings,
        near_reference,
    }
}

/// A crosstalk input's lines: its reading at 1 kHz and its highest point, then where it
/// reads below its noise floor.
fn crosstalk_lines(x: &CrosstalkSummary, unit: DistortionUnit) -> Vec<String> {
    let name = crosstalk_name(&x.name);
    let mut t = Vec::new();
    for (f, r) in &x.at {
        let highest = match x.max {
            Some((hz, db)) => format!(" · highest {} at {}", db_text(db), format::freq_readout(hz)),
            None => " · below the noise floor everywhere".to_string(),
        };
        t.push(format!(
            "{name:<21} at {}  {}{highest}",
            format::freq_readout(*f),
            crosstalk_text(*r, unit),
        ));
    }
    if let (Some((lo, hi)), true) = (x.below_span, x.below > 0) {
        t.push(format!(
            "{name:<21} below the noise floor at {} of {} points ({} – {})",
            x.below,
            x.measured,
            format::freq_readout(lo),
            format::freq_readout(hi)
        ));
    }
    t
}
