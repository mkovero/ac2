//! What a sweep's distortion curves say at each column and over the whole of them, judged
//! against the noise in each column's window.

use std::ops::RangeInclusive;

/// A measured harmonic less than this far above the reference input's own is flagged, dB.
/// Where the loopback shares the measured path's converters, their distortion is in both:
/// 6 dB above it, the converters' share adds at most 1 dB to the measured level (power sum,
/// 10·log10(1 + 10^−0.6)); closer, the system's own harmonic cannot be told from theirs.
pub const REFERENCE_BOUND_DB: f64 = 6.0;
/// How far from the frequency asked for a column may lie and still be read for it, octaves.
pub const NEAR_OCTAVES: f64 = 1.0 / 12.0;

/// What a distortion curve is judged by.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    /// How far above its noise floor a point must be to count, dB.
    pub margin_db: f64,
    /// What a sample resolves, dB re the fundamental: no bound is lower.
    pub sample_db: f64,
}

/// What a distortion curve says at one column.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Reading {
    /// Not measured there.
    NotMeasured,
    /// Within the noise: all that is known is that it lies under this bound, dB re the
    /// fundamental.
    Below(f64),
    /// Distortion, dB re the fundamental.
    Level(f64),
}

impl Reading {
    /// The bound, within the noise.
    pub fn below(self) -> Option<f64> {
        match self {
            Self::Below(b) => Some(b),
            _ => None,
        }
    }

    /// The level, where it counts.
    pub fn level(self) -> Option<f64> {
        match self {
            Self::Level(l) => Some(l),
            _ => None,
        }
    }
}

/// A column of level `level_db` over the noise `floor_db`, both dB re the fundamental.
///
/// A digital path has no noise: its floor is −∞, or the rounding residue in the gaps beside
/// the harmonic, and neither says what the samples resolve, so the bound is never under
/// [`Limits::sample_db`]. An input of digital silence is no path and keeps its own bound:
/// level and floor both read [`crate::ir_view::FLOOR_DB`], and it is told by that.
pub fn reading(level_db: f64, floor_db: f64, by: Limits) -> Reading {
    const SILENT_DB: f64 = crate::ir_view::FLOOR_DB;
    if level_db.is_nan() || level_db == f64::INFINITY {
        return Reading::NotMeasured;
    }
    if level_db == SILENT_DB && floor_db == SILENT_DB {
        return Reading::Below(floor_db + by.margin_db);
    }
    // Without a floor (NaN) what a sample resolves is the only bound.
    let bound = (floor_db + by.margin_db).max(by.sample_db);
    if level_db.is_finite() && level_db >= bound {
        Reading::Level(level_db)
    } else {
        Reading::Below(bound)
    }
}

/// The highest bound of the columns within their noise, where one of them reads under what a
/// sample resolves instead of its floor and the margin: "less than the margin above the noise
/// floor" is then not true of all of them, "under this bound" is.
pub fn sample_bound(readings: &[Reading], by: Limits) -> Option<f64> {
    let bounds = || readings.iter().filter_map(|r| r.below());
    bounds()
        .any(|b| b == by.sample_db)
        .then(|| bounds().fold(f64::NEG_INFINITY, f64::max))
}

/// Where a curve's level is highest.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Highest {
    /// No column has a level that counts.
    Nowhere,
    /// Only columns finer than the window resolves have one.
    Unresolved,
    /// At this frequency, this level.
    At(f64, f64),
}

/// The highest level that counts, of the columns outside the `unresolved` ranges (Hz, edges
/// included). The higher frequency of two alike. A column narrower than the window's cell
/// reads what leaks into the whole cell (the fundamental's skirt, the noise of its
/// neighbours), which is no level of the harmonic at that frequency.
pub fn highest(freqs: &[f64], readings: &[Reading], unresolved: &[(f64, f64)]) -> Highest {
    let levels = || {
        let all = freqs.iter().zip(readings);
        all.filter_map(|(f, r)| Some((*f, r.level()?)))
    };
    let resolved = |f: f64| !unresolved.iter().any(|(lo, hi)| (*lo..=*hi).contains(&f));
    match levels()
        .filter(|(f, _)| resolved(*f))
        .max_by(|a, b| a.1.total_cmp(&b.1))
    {
        Some((f, l)) => Highest::At(f, l),
        None if levels().next().is_some() => Highest::Unresolved,
        None => Highest::Nowhere,
    }
}

/// The reading at `hz`: of the nearest column, within [`NEAR_OCTAVES`] of it.
pub fn reading_at(freqs: &[f64], readings: &[Reading], hz: f64) -> Reading {
    let away = |f: f64| (f.ln() - hz.ln()).abs();
    freqs
        .iter()
        .zip(readings)
        .filter(|(f, _)| **f > 0.0)
        .min_by(|(a, _), (b, _)| away(**a).total_cmp(&away(**b)))
        .filter(|(f, _)| (*f / hz).log2().abs() <= NEAR_OCTAVES)
        .map_or(Reading::NotMeasured, |(_, r)| *r)
}

/// Some of a curve's columns.
#[derive(Debug, Clone, PartialEq)]
pub struct Columns {
    /// How many.
    pub count: usize,
    /// The lowest and the highest frequency of them.
    pub span_hz: RangeInclusive<f64>,
}

fn columns(freqs: impl Iterator<Item = f64>) -> Option<Columns> {
    freqs.fold(None, |c: Option<Columns>, f| {
        Some(c.map_or_else(
            || Columns {
                count: 1,
                span_hz: f..=f,
            },
            |c| Columns {
                count: c.count + 1,
                span_hz: *c.span_hz.start()..=f,
            },
        ))
    })
}

/// Where a harmonic counts and is less than [`REFERENCE_BOUND_DB`] above the reference
/// input's own of the same order, where that counts too; `None` for nowhere.
pub fn near_reference(
    freqs: &[f64],
    harmonic: &[Reading],
    reference: &[Reading],
) -> Option<Columns> {
    let near = |(h, r): (&Reading, &Reading)| {
        h.level()
            .zip(r.level())
            .is_some_and(|(h, r)| h < r + REFERENCE_BOUND_DB)
    };
    columns(
        freqs
            .iter()
            .zip(harmonic.iter().zip(reference))
            .filter(|(_, p)| near(*p))
            .map(|(f, _)| *f),
    )
}

/// The columns within their noise; `None` for none.
pub fn within_noise(freqs: &[f64], readings: &[Reading]) -> Option<Columns> {
    columns(
        freqs
            .iter()
            .zip(readings)
            .filter(|(_, r)| r.below().is_some())
            .map(|(f, _)| *f),
    )
}

/// The lowest of the `floors` per column, over `columns` columns: under it every curve is
/// within its noise. NaN where none has a finite one.
pub fn lowest_floor(floors: &[&[f32]], columns: usize) -> Vec<f32> {
    (0..columns)
        .map(|i| {
            floors
                .iter()
                .filter_map(|f| f.get(i).copied())
                .filter(|f| f.is_finite())
                .fold(f32::NAN, f32::min)
        })
        .collect()
}

/// How many columns were measured.
pub fn measured(readings: &[Reading]) -> usize {
    readings
        .iter()
        .filter(|r| **r != Reading::NotMeasured)
        .count()
}

/// When harmonic `order`'s impulse arrives, seconds re the linear response's: `−L·ln k` for a
/// sweep of rate constant `rate_s`. An exponential sweep reaches k times a frequency that much
/// later, so what it plays there now, the k-th harmonic was already at that much earlier.
pub fn harmonic_arrival_s(rate_s: f64, order: u8) -> f64 {
    -rate_s * f64::from(order).ln()
}

#[cfg(test)]
mod tests {
    use super::*;
    use Reading::{Below, Level, NotMeasured};

    const BY: Limits = Limits {
        margin_db: 6.0,
        sample_db: -144.4,
    };
    const NAN: f64 = f64::NAN;
    const INF: f64 = f64::INFINITY;

    #[test]
    fn a_level_counts_from_the_margin_above_its_floor() {
        assert_eq!(reading(-40.0, -70.0, BY), Level(-40.0));
        assert_eq!(reading(-64.0, -70.0, BY), Level(-64.0));
        assert_eq!(reading(-64.25, -70.0, BY), Below(-64.0));
        assert_eq!(reading(-f64::INFINITY, -70.0, BY), Below(-64.0));
        for level in [NAN, INF] {
            assert_eq!(reading(level, -70.0, BY), NotMeasured);
        }
    }

    #[test]
    fn no_bound_is_under_what_a_sample_resolves() {
        for floor in [-INF, -200.0, -150.5, NAN] {
            assert_eq!(reading(-150.0, floor, BY), Below(-144.4), "{floor}");
            assert_eq!(reading(-144.4, floor, BY), Level(-144.4), "{floor}");
        }
        assert_eq!(reading(-200.0, -200.0, BY), Below(-194.0), "silence");
    }

    #[test]
    fn the_lowest_floor_is_per_column_of_those_measured() {
        const N: f32 = f32::NAN;
        let low = lowest_floor(&[&[-90.0, N, N, f32::NEG_INFINITY], &[-95.0, -80.0, N]], 4);
        assert_eq!(low[..2], [-95.0, -80.0]);
        assert!(low[2].is_nan() && low[3].is_nan(), "{low:?}");
        assert!(lowest_floor(&[], 1)[0].is_nan());
        assert!(lowest_floor(&[], 0).is_empty());
    }

    #[test]
    fn the_sample_bound_is_the_highest_bound_where_one_is_the_samples() {
        assert_eq!(sample_bound(&[Below(-64.0), Level(-10.0)], BY), None);
        assert_eq!(sample_bound(&[Level(-144.4), NotMeasured], BY), None);
        assert_eq!(sample_bound(&[], BY), None);
        assert_eq!(
            sample_bound(&[Below(-144.4), Below(-120.0), Level(-10.0)], BY),
            Some(-120.0)
        );
    }

    #[test]
    fn the_highest_and_the_nearest_are_of_columns_that_say_so() {
        let f = [0.0, 100.0, 200.0, 400.0];
        let r = [Below(-1.0), Level(-50.0), Level(-40.0), Level(-40.0)];
        assert_eq!(highest(&f, &r, &[]), Highest::At(400.0, -40.0));
        assert_eq!(
            highest(&f, &[Below(-1.0), NotMeasured], &[(0.0, 500.0)]),
            Highest::Nowhere
        );
        assert_eq!(highest(&[], &[], &[]), Highest::Nowhere);
        // What the window does not resolve is no maximum, and said to be there.
        assert_eq!(
            highest(&f, &r, &[(150.0, 500.0)]),
            Highest::At(100.0, -50.0)
        );
        assert_eq!(
            highest(&f, &r, &[(50.0, 150.0), (150.0, 500.0)]),
            Highest::Unresolved
        );
        // A twelfth of an octave is a factor of 1.0595.
        assert_eq!(reading_at(&f, &r, 105.9), Level(-50.0));
        assert_eq!(reading_at(&f, &r, 106.0), NotMeasured);
        assert_eq!(reading_at(&f, &r, 200.0), Level(-40.0));
        for hz in [0.0, -1.0, NAN] {
            assert_eq!(reading_at(&f, &r, hz), NotMeasured, "{hz}");
        }
        assert_eq!(reading_at(&[], &[], 100.0), NotMeasured);
    }

    #[test]
    fn columns_are_counted_and_spanned() {
        let f = [100.0, 200.0, 300.0, 400.0];
        let h = [Level(-50.0), Level(-44.0), Below(-60.0), Level(-44.5)];
        let r = [Level(-50.0); 4];
        let near = Columns {
            count: 2,
            span_hz: 100.0..=400.0,
        };
        assert_eq!(near_reference(&f, &h, &r), Some(near));
        assert_eq!(near_reference(&f, &h, &[Below(-50.0); 4]), None);
        let one = Columns {
            count: 1,
            span_hz: 300.0..=300.0,
        };
        assert_eq!(within_noise(&f, &h), Some(one));
        assert_eq!(within_noise(&f, &r), None);
        assert_eq!(measured(&[NotMeasured, Below(0.0), Level(0.0)]), 2);
    }

    /// A sweep an octave per second long (L = 1/ln 2) plays 2f one second after f.
    #[test]
    fn harmonics_arrive_before_the_response() {
        let l = 1.0 / 2f64.ln();
        assert_eq!(harmonic_arrival_s(l, 2), -1.0);
        assert!((harmonic_arrival_s(l, 4) + 2.0).abs() < 1e-15);
        assert_eq!(harmonic_arrival_s(l, 1), 0.0);
    }
}
