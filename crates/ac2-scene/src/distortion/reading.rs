//! What a distortion curve reads at a column, its texts, the sweep summary and the legend
//! entries: the values the view, its cursor and the CLI print.

use ac2_proto::model::{DistortionAt, DistortionReading};

use super::*;
use crate::trace::TraceKey;

/// What a distortion curve says at one column.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reading {
    /// Not measured there (outside the band this order can be measured in).
    NotMeasured,
    /// Within the noise: all that is known is that it lies under this bound (dB re
    /// fundamental).
    BelowFloor(f64),
    /// Distortion, dB re fundamental.
    Level(f64),
}

/// The reading of `c` at column `i`, `said` of it by the daemon.
pub fn reading(c: &DistortionCurve, said: &CurveReadings, i: usize) -> Reading {
    match (said.below.get(i), c.level_db.get(i)) {
        (Some(Some(bound)), _) => Reading::BelowFloor(bound.0),
        (_, Some(l)) if l.is_finite() => Reading::Level(f64::from(*l)),
        _ => Reading::NotMeasured,
    }
}

/// A frequency and the reading there.
fn read_at(a: &DistortionAt) -> (f64, Reading) {
    let r = match a.reading {
        DistortionReading::NotMeasured => Reading::NotMeasured,
        DistortionReading::BelowFloor { bound } => Reading::BelowFloor(bound.0),
        DistortionReading::Level { level } => Reading::Level(level.0),
    };
    (a.at.0, r)
}

/// A curve's highest valid point: (frequency, dB re fundamental).
fn highest(said: &CurveReadings) -> Option<(f64, f64)> {
    said.highest.map(|p| (p.freq.0, p.level.0))
}

/// dB re fundamental as percent.
pub fn percent(db: f64) -> f64 {
    100.0 * 10f64.powf(db / 20.0)
}

/// Percent of the fundamental as dB re it (the inverse of [`percent`]); NaN for a value
/// that is not a positive ratio.
pub fn db_of_percent(p: f64) -> f64 {
    if p > 0.0 {
        20.0 * (p / 100.0).log10()
    } else {
        f64::NAN
    }
}

/// `1.00 %`, `0.0316 %`: three significant digits.
pub fn percent_text(db: f64) -> String {
    let p = percent(db);
    if !p.is_finite() || p <= 0.0 {
        return format::NO_VALUE.to_string();
    }
    format!("{} %", format::fixed(p, percent_decimals(p)))
}

/// Decimals that show `p` percent with three significant digits.
fn percent_decimals(p: f64) -> usize {
    (2 - p.log10().floor() as i32).clamp(0, 6) as usize
}

/// A bound in `unit`, rounded up in its last digit: rounded down, a value just under the
/// bound would lie above what is printed.
fn bound_text(db: f64, unit: DistortionUnit) -> String {
    let up = |v: f64, decimals: usize| {
        let k = 10f64.powi(decimals as i32);
        (v * k).ceil() / k
    };
    match unit {
        DistortionUnit::Db => db_text(up(db, 1)),
        DistortionUnit::Percent => {
            let p = percent(db);
            let decimals = percent_decimals(p);
            format!("{} %", format::fixed(up(p, decimals), decimals))
        }
    }
}

/// `−40.1 dB`, `+1.5 dB`: a level re the fundamental is a difference, so it reads as every
/// level difference does ([`format::db_readout`]).
pub fn db_text(db: f64) -> String {
    format::db_readout(db)
}

/// A value in `unit`.
pub fn value_text(db: f64, unit: DistortionUnit) -> String {
    match unit {
        DistortionUnit::Db => db_text(db),
        DistortionUnit::Percent => percent_text(db),
    }
}

/// `−40.1 dB`, `< −66.0 dB` (within the noise: its bound), `—` (not measured).
pub fn reading_text(r: Reading, unit: DistortionUnit) -> String {
    match r {
        Reading::NotMeasured => format::NO_VALUE.to_string(),
        Reading::BelowFloor(b) => format!("< {}", bound_text(b, unit)),
        Reading::Level(v) => value_text(v, unit),
    }
}

/// Where one order of the measurement reads near the reference's own valid level.
#[derive(Clone, Debug, PartialEq)]
pub struct NearReference {
    pub order: u8,
    /// How near: less than this above it, dB.
    pub within_db: f64,
    /// Columns flagged.
    pub columns: usize,
    /// Lowest and highest flagged fundamental, Hz.
    pub span_hz: (f64, f64),
}

/// The floor of the impulse response's ETC, dB (`ac2_core::ir_view::FLOOR_DB`): a crosstalk
/// input of digital silence reads its level and floor here, which is no level in dB.
pub const CROSSTALK_SILENT_DB: f64 = -200.0;

/// A crosstalk input of digital silence, read under the margin `margin_db`.
pub fn crosstalk_silent(r: Reading, margin_db: f64) -> bool {
    matches!(r, Reading::BelowFloor(b) if b <= CROSSTALK_SILENT_DB + margin_db)
}

/// A crosstalk input's reading as [`reading_text`] says it, `—` for digital silence.
pub fn crosstalk_text(r: Reading, margin_db: f64, unit: DistortionUnit) -> String {
    if crosstalk_silent(r, margin_db) {
        format::NO_VALUE.to_string()
    } else {
        reading_text(r, unit)
    }
}

/// One crosstalk input of a sweep, summarised.
#[derive(Clone, Debug, PartialEq)]
pub struct CrosstalkSummary {
    /// The undriven input and its name at the run.
    pub input: u16,
    pub name: String,
    /// `(frequency, reading)` at 1 kHz.
    pub at: Vec<(f64, Reading)>,
    /// Highest valid point: (frequency, dB re the driven fundamental).
    pub max: Option<(f64, f64)>,
    /// Columns it reads within its noise, of the columns measured.
    pub below: usize,
    pub measured: usize,
    /// Lowest and highest frequency it reads within its noise at.
    pub below_span: Option<(f64, f64)>,
}

/// Short summary of a sweep: THD at a few frequencies, each order's highest point.
#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    /// `(frequency, THD reading)`.
    pub thd: Vec<(f64, Reading)>,
    /// `(order, highest valid point (frequency, dB))`.
    pub peaks: Vec<(u8, Option<(f64, f64)>)>,
    /// The reference input's own orders, as [`Summary::peaks`]; empty when the sweep has
    /// none.
    pub reference_peaks: Vec<(u8, Option<(f64, f64)>)>,
    /// Orders that read near the reference's own somewhere.
    pub near_reference: Vec<NearReference>,
    /// Each crosstalk input, in the run's order.
    pub crosstalk: Vec<CrosstalkSummary>,
}

/// THD at 100 Hz, 1 kHz and 10 kHz and every order's highest point, the reference's own,
/// and where the measurement comes near those: what the daemon `said` of `s`, by name.
pub fn summary(s: &SweepData, said: &SweepReadings) -> Summary {
    let peaks = |of: &[HarmonicCurve], said: &[CurveReadings]| {
        of.iter()
            .zip(said)
            .map(|(h, c)| (h.order, highest(c)))
            .collect()
    };
    Summary {
        thd: said.thd_at.iter().map(read_at).collect(),
        peaks: peaks(&s.harmonics, &said.harmonics),
        reference_peaks: peaks(
            s.reference_harmonics.as_deref().unwrap_or_default(),
            &said.reference_harmonics,
        ),
        near_reference: said
            .near_reference
            .iter()
            .map(|n| NearReference {
                order: n.order,
                within_db: n.within.0,
                columns: n.columns as usize,
                span_hz: (n.span.lo_hz.0, n.span.hi_hz.0),
            })
            .collect(),
        crosstalk: s
            .crosstalk
            .iter()
            .zip(&said.crosstalk)
            .map(|(x, r)| CrosstalkSummary {
                input: x.input,
                name: x.name.clone(),
                at: vec![read_at(&r.at)],
                max: highest(&r.curve),
                below: r.below as usize,
                measured: r.measured as usize,
                below_span: r.below_span.map(|b| (b.lo_hz.0, b.hi_hz.0)),
            })
            .collect(),
    }
}

/// `crosstalk pupu in 6`: a crosstalk input's legend row and summary name.
pub fn crosstalk_name(name: &str) -> String {
    format!("crosstalk {name}")
}

/// `xtalk pupu in 6`: its cursor row, short beside `H2` and `THD`.
pub fn crosstalk_row_name(name: &str) -> String {
    format!("xtalk {name}")
}

/// `H2`, …, `THD`.
pub fn order_name(order: u8) -> String {
    format!("H{order}")
}

/// `reference H2`: the reference input's own order.
pub fn reference_order_name(order: u8) -> String {
    format!("reference {}", order_name(order))
}

/// `H2 within 6 dB of reference H2 at 12 points, 100 Hz – 1.00 kHz`.
pub fn near_reference_text(n: &NearReference) -> String {
    let (lo, hi) = n.span_hz;
    let span = if lo == hi {
        format!("at {}", format::freq_readout(lo))
    } else {
        format!(
            "at {} points, {} – {}",
            n.columns,
            format::freq_readout(lo),
            format::freq_readout(hi)
        )
    };
    format!(
        "{} within {} dB of {} {span}",
        order_name(n.order),
        format::fixed(n.within_db, 0),
        reference_order_name(n.order)
    )
}

/// One sweep trace to draw.
#[derive(Clone, Copy, Debug)]
pub struct SweepView<'a> {
    pub data: &'a TraceData,
    /// Column frequencies of its grid.
    pub freqs: &'a [f64],
    /// The colour its fundamental is drawn in ([`crate::families`]).
    pub color: Color,
    /// The selected stored trace: marked in the legend, as on the transfer view.
    pub selected: bool,
}

impl SweepView<'_> {
    /// The run's stored trace, as a click on its legend rows selects it.
    pub fn key(&self) -> TraceKey {
        TraceKey::Stored(self.data.meta.id)
    }

    /// The fundamental at column `i` as drawn and read: the response with the run's display
    /// offset (a level shift to compare runs, as on the transfer view); NaN where it has no
    /// value. The orders are re the fundamental, so the offset leaves them as they are.
    pub fn level(&self, i: usize) -> f64 {
        self.data
            .mag_db
            .get(i)
            .map_or(f64::NAN, |v| f64::from(*v) + self.data.meta.edit.offset.0)
    }

    /// The run's legend name as [`Self::edited_name`], then the rigs whose clocks did not
    /// hold through it.
    pub fn legend_name(&self, name: String) -> String {
        let clocks = crate::cross_rig::clocks_lost_tag(&self.data.meta.clocks_lost);
        std::iter::once(self.edited_name(name))
            .chain(clocks)
            .collect::<Vec<_>>()
            .join(" · ")
    }

    /// `name` with the run's offset and smoothing when it has them (`Run 2 · offset +3.0 dB ·
    /// 1/6 oct`), as the transfer legend says them: a spread is never read as a level
    /// difference, nor a smoothed curve as the measured one.
    pub fn edited_name(&self, mut name: String) -> String {
        let edit = &self.data.meta.edit;
        if edit.offset.0 != 0.0 {
            name.push_str(&format!(" · offset {}", format::db_readout(edit.offset.0)));
        }
        if edit.smoothing.is_some() {
            name.push_str(&format!(" · {}", format::smoothing(edit.smoothing)));
        }
        name
    }
}

/// How a legend entry shows what it names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LegendMark {
    /// A swatch in the curve's colour.
    Line,
    /// A dashed sample: an order within the noise, drawn at its bound in its own colour.
    Dashed,
    /// A shaded sample: under the lowest order's floor.
    Shade,
    /// A dotted sample: the reference input's own orders, each in its order's colour.
    Dotted,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LegendEntry {
    pub name: String,
    pub color: Color,
    pub mark: LegendMark,
    /// The run a click on the row selects: the row's own, or the run whose picture the
    /// row explains.
    pub key: TraceKey,
    /// The row of the selected run itself.
    pub selected: bool,
}

/// What a value within the noise is known to be: `< floor+6 dB`. The legend's name of the
/// dashed lines.
pub fn below_floor(margin_db: f64) -> String {
    format!("< floor+{} dB", format::fixed(margin_db, 0))
}
/// Legend name of the shading under every order's floor.
pub const NOISE: &str = "noise";
/// Legend name of the dotted lines of the reference input's own orders: each is
/// [`reference_order_name`] in the cursor readout and the notes.
pub const REFERENCE: &str = "reference";

/// What showing or hiding the reference input's own orders says: `reference harmonics
/// hidden`.
pub fn reference_toast(shown: bool) -> String {
    let state = if shown { "shown" } else { "hidden" };
    format!("{REFERENCE} harmonics {state}")
}
