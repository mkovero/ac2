//! The summary of a stored sweep in words, as `ac2 sweep run` prints it when its run is done
//! and the sweep pane's summary plate shows it: the arrival and reference level, THD at a
//! few frequencies, each order's highest point, the reference's own, each crosstalk input,
//! and where an order comes near the reference's own.

use ac2_proto::model::{CurveReadings, HarmonicCurve, SweepData, SweepReadings};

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
    /// Where an order reads near the reference's own.
    pub near_reference: Vec<String>,
}

/// The summary of `s` with what the daemon `said` of it, its readings in dB.
pub fn summary_text(s: &SweepData, said: &SweepReadings) -> SummaryText {
    let sum = summary(s, said);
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
    let margin = s.info.floor_margin.0;
    let harmonic = |all: &[HarmonicCurve], said: &[CurveReadings], k: u8| {
        let c = all.iter().zip(said).find(|(h, _)| h.order == k);
        no_maximum(c.map(|(_, c)| c), margin)
    };
    let reference = s.reference_harmonics.as_deref().unwrap_or_default();
    // A level there is what leaks into the window's whole cell, not the distortion at `f`.
    let coarse = |f: f64| {
        let ranges = s.unresolved.iter().flat_map(|u| &u.harmonics.ranges);
        ranges
            .into_iter()
            .any(|r| (r.lo_hz.0..=r.hi_hz.0).contains(&f))
    };
    for (f, r) in &sum.thd {
        readings.push(format!(
            "THD at {:>9}  {:>12}  {}{}",
            format::freq_readout(*f),
            reading_text(*r, unit),
            match r {
                Reading::Level(v) => percent_text(*v),
                _ => String::new(),
            },
            match r {
                Reading::Level(_) if coarse(*f) => " · not resolved",
                _ => "",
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
                "max {:<3}         {}",
                order_name(*k),
                harmonic(&s.harmonics, &said.harmonics, *k)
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
            None => format!(
                "max {name:<12} {}",
                harmonic(reference, &said.reference_harmonics, *k)
            ),
        });
    }
    for (x, c) in sum.crosstalk.iter().zip(&said.crosstalk) {
        let in_noise = in_noise(Some(&c.curve), margin);
        let nowhere = no_maximum(Some(&c.curve), margin);
        readings.extend(crosstalk_lines(x, &in_noise, &nowhere, margin, unit));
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

/// Where a curve's values within the noise lie: `less than 6 dB above the noise floor`, or
/// `< −144.4 dB` where a sample resolves no less ([`CurveReadings::sample_bound`]).
fn in_noise(c: Option<&CurveReadings>, margin_db: f64) -> String {
    match c.and_then(|c| c.sample_bound) {
        Some(b) => reading_text(Reading::BelowFloor(b.0), DistortionUnit::Db),
        None => format!(
            "less than {} dB above the noise floor",
            format::fixed(margin_db, 0)
        ),
    }
}

/// What stands for the maximum of a curve without one: within its noise everywhere, or above
/// it only where its window does not resolve the columns, where no number is the curve's.
fn no_maximum(c: Option<&CurveReadings>, margin_db: f64) -> String {
    if c.is_some_and(|c| c.only_unresolved) {
        "above the noise only where not resolved".to_owned()
    } else {
        format!("{} everywhere", in_noise(c, margin_db))
    }
}

/// A crosstalk input's lines: its reading at 1 kHz and its highest point, then where it
/// reads within its noise.
fn crosstalk_lines(
    x: &CrosstalkSummary,
    in_noise: &str,
    nowhere: &str,
    margin: f64,
    unit: DistortionUnit,
) -> Vec<String> {
    let name = crosstalk_name(&x.name);
    let mut t = Vec::new();
    for (f, r) in &x.at {
        let highest = match x.max {
            Some((hz, db)) => format!(" · highest {} at {}", db_text(db), format::freq_readout(hz)),
            None => format!(" · {nowhere}"),
        };
        t.push(format!(
            "{name:<21} at {}  {}{highest}",
            format::freq_readout(*f),
            crosstalk_text(*r, margin, unit),
        ));
    }
    if let (Some((lo, hi)), true) = (x.below_span, x.below > 0) {
        t.push(format!(
            "{name:<21} {in_noise} at {} of {} points ({} – {})",
            x.below,
            x.measured,
            format::freq_readout(lo),
            format::freq_readout(hi)
        ));
    }
    t
}
