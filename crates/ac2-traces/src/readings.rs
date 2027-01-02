//! What a served sweep's distortion curves say, judged against their noise
//! ([`ac2_core::sweep::reading`]), and the peaks an impulse response's dB are relative to.

use ac2_core::ir_view::{peak_amplitude, peak_level};
use ac2_core::sweep::reading::{
    self, Columns, Highest, Limits, REFERENCE_BOUND_DB, Reading, harmonic_arrival_s, highest,
    lowest_floor, measured, near_reference, reading_at, sample_bound, within_noise,
};
use ac2_proto::model::{
    CrosstalkReadings, CurveReadings, DistortionAt, DistortionCurve, DistortionPeak,
    DistortionReading, FreqRange, HarmonicCurve, IrPeak, NearReference, SweepData, SweepReadings,
    TraceData, Unresolved,
};
use ac2_proto::units::{Db, Hz, Seconds};

/// Where a sweep's THD is read for its summary, Hz.
const THD_AT_HZ: [f64; 3] = [100.0, 1000.0, 10_000.0];
/// Where a crosstalk input's level is, Hz.
const CROSSTALK_AT_HZ: f64 = 1000.0;

/// Fills in what the sweep and the impulse response of `d` say, its columns at `freqs`.
pub fn read(d: &mut TraceData, freqs: &[f64]) {
    d.sweep_readings = d.sweep.as_ref().map(|s| Box::new(sweep(freqs, s)));
    let ir = (d.ir.as_ref().map(|i| &i.ir)).or(d.sweep.as_ref().map(|s| &s.ir));
    d.ir_peak = ir.map(|i| ir_peak(&i.linear, Some(&i.etc_db)));
}

/// What the curves of `s` say, their columns at `freqs`.
pub fn sweep(freqs: &[f64], s: &SweepData) -> SweepReadings {
    let by = Limits {
        margin_db: s.info.floor_margin.0,
        sample_db: DistortionCurve::SAMPLE_LIMIT_DB,
    };
    let of = |c: &DistortionCurve| columns(freqs, c, by);
    let orders = |h: &[HarmonicCurve]| -> Vec<(u8, Vec<Reading>)> {
        h.iter().map(|h| (h.order, of(&h.curve))).collect()
    };
    let coarse = |u: Option<&Unresolved>| -> Vec<(f64, f64)> {
        let ranges = u.map_or(&[][..], |u| &u.ranges);
        ranges.iter().map(|r| (r.lo_hz.0, r.hi_hz.0)).collect()
    };
    let unresolved = s.unresolved.as_ref();
    let harmonic_cells = coarse(unresolved.map(|u| &u.harmonics));
    // Crosstalk is read through the response's window.
    let response_cells = coarse(unresolved.map(|u| &u.response));
    let served = |r: &[Reading]| curve(freqs, r, by, &harmonic_cells);
    let harmonics = orders(&s.harmonics);
    let reference = orders(s.reference_harmonics.as_deref().unwrap_or_default());
    let thd = of(&s.thd);
    SweepReadings {
        harmonics: harmonics.iter().map(|(_, r)| served(r)).collect(),
        harmonic_arrivals: harmonics
            .iter()
            .map(|(k, _)| Seconds(harmonic_arrival_s(s.info.rate.0, *k)))
            .collect(),
        thd_at: THD_AT_HZ.map(|hz| at(freqs, &thd, hz)).to_vec(),
        thd: served(&thd),
        reference_harmonics: reference.iter().map(|(_, r)| served(r)).collect(),
        near_reference: harmonics
            .iter()
            .filter_map(|(order, h)| {
                let (_, r) = reference.iter().find(|(k, _)| k == order)?;
                let near = near_reference(freqs, h, r)?;
                Some(NearReference {
                    order: *order,
                    within: Db(REFERENCE_BOUND_DB),
                    columns: near.count as u32,
                    span: span(&near),
                })
            })
            .collect(),
        lowest_floor: lowest_floor(
            &s.harmonics
                .iter()
                .map(|h| h.curve.floor_db.as_slice())
                .collect::<Vec<_>>(),
            freqs.len(),
        ),
        crosstalk: s
            .crosstalk
            .iter()
            .map(|x| {
                let r = of(&x.curve);
                let below = within_noise(freqs, &r);
                CrosstalkReadings {
                    curve: curve(freqs, &r, by, &response_cells),
                    at: at(freqs, &r, CROSSTALK_AT_HZ),
                    measured: measured(&r) as u32,
                    below: below.as_ref().map_or(0, |b| b.count) as u32,
                    below_span: below.as_ref().map(span),
                }
            })
            .collect(),
    }
}

/// The peaks of an impulse response's samples and envelope.
pub fn ir_peak(linear: &[f32], etc_db: Option<&[f32]>) -> IrPeak {
    IrPeak {
        amplitude: peak_amplitude(linear),
        etc: etc_db.and_then(peak_level).map(Db),
    }
}

/// `c` read at each of `freqs`; a column it has no value for was not measured.
fn columns(freqs: &[f64], c: &DistortionCurve, by: Limits) -> Vec<Reading> {
    let value = |v: &[f32], i: usize| v.get(i).map_or(f64::NAN, |v| f64::from(*v));
    (0..freqs.len())
        .map(|i| reading::reading(value(&c.level_db, i), value(&c.floor_db, i), by))
        .collect()
}

/// What `r` says, its columns in the `unresolved` ranges finer than its window resolves.
fn curve(freqs: &[f64], r: &[Reading], by: Limits, unresolved: &[(f64, f64)]) -> CurveReadings {
    let top = highest(freqs, r, unresolved);
    CurveReadings {
        below: r.iter().map(|r| r.below().map(Db)).collect(),
        sample_bound: sample_bound(r, by).map(Db),
        highest: match top {
            Highest::At(f, l) => Some(DistortionPeak {
                freq: Hz(f),
                level: Db(l),
            }),
            Highest::Nowhere | Highest::Unresolved => None,
        },
        only_unresolved: top == Highest::Unresolved,
    }
}

fn at(freqs: &[f64], r: &[Reading], hz: f64) -> DistortionAt {
    DistortionAt {
        at: Hz(hz),
        reading: match reading_at(freqs, r, hz) {
            Reading::NotMeasured => DistortionReading::NotMeasured,
            Reading::Below(b) => DistortionReading::BelowFloor { bound: Db(b) },
            Reading::Level(l) => DistortionReading::Level { level: Db(l) },
        },
    }
}

fn span(c: &Columns) -> FreqRange {
    FreqRange {
        lo_hz: Hz(*c.span_hz.start()),
        hi_hz: Hz(*c.span_hz.end()),
    }
}
