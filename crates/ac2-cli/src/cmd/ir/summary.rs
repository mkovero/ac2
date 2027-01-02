//! The summary of a stored sweep trace, printed when its run is done: THD, each order's
//! highest point, the reference's own, its crosstalk inputs, the room parameters.

use ac2_proto::model::{CurveReadings, HarmonicCurve, SweepInputKind, TraceData, TraceSource};
use ac2_scene::distortion::{self, Reading};
use ac2_scene::room::{BandSet, room_table};
use serde_json::json;

use crate::output::Out;

fn reading_json(r: Reading) -> serde_json::Value {
    match r {
        Reading::NotMeasured => json!({ "measured": false }),
        Reading::BelowFloor(b) => json!({ "below_floor": true, "bound_db": b }),
        Reading::Level(v) => json!({ "db": v, "percent": distortion::percent(v) }),
    }
}

/// A crosstalk input's reading as JSON: one of digital silence has no bound in dB to state.
fn crosstalk_json(r: Reading, margin_db: f64) -> serde_json::Value {
    if distortion::crosstalk_silent(r, margin_db) {
        json!({ "below_floor": true, "bound_db": null })
    } else {
        reading_json(r)
    }
}

/// An order's highest point as JSON; for one that is nowhere above what a sample resolves,
/// the bound it is under; `only_unresolved` for one above its noise only where the window
/// does not resolve it.
fn max_json(
    order: u8,
    peak: Option<(f64, f64)>,
    curves: &[HarmonicCurve],
    said: &[CurveReadings],
) -> serde_json::Value {
    let mut v = json!({
        "order": order,
        "hz": peak.map(|x| x.0),
        "db": peak.map(|x| x.1),
    });
    let curve = curves.iter().zip(said).find(|(h, _)| h.order == order);
    let bound = curve.and_then(|(_, c)| c.sample_bound);
    if curve.is_some_and(|(_, c)| c.only_unresolved) {
        v["only_unresolved"] = json!(true);
    } else if let (None, Some(b)) = (peak, bound) {
        v["below_floor"] = json!(true);
        v["bound_db"] = json!(b.0);
    }
    v
}

/// The summary of a stored sweep: THD at 100 Hz / 1 kHz / 10 kHz, each order's highest
/// valid point, the arrival and the reference level.
pub fn print_summary(out: &mut Out<'_>, data: &TraceData) {
    let (Some(s), Some(said)) = (&data.sweep, &data.sweep_readings) else {
        return;
    };
    let sum = distortion::summary(s, said);
    if out.json {
        let j = json!({
            "event": "done",
            "trace": data.meta.id,
            "name": data.meta.edit.name,
            "arrival_ms": s.info.arrival.0 * 1000.0,
            "reference_db": s.info.reference_level.0,
            "repeats": s.info.repeats,
            "clipped": s.info.clipped,
            "thd": sum.thd.iter().map(|(f, r)| {
                let mut v = reading_json(*r);
                v["hz"] = json!(f);
                v
            }).collect::<Vec<_>>(),
            "max": sum.peaks.iter().map(|(k, p)| {
                max_json(*k, *p, &s.harmonics, &said.harmonics)
            }).collect::<Vec<_>>(),
            "reference_max": sum.reference_peaks.iter().map(|(k, p)| {
                max_json(*k, *p, s.reference_harmonics.as_deref().unwrap_or_default(), &said.reference_harmonics)
            }).collect::<Vec<_>>(),
            "near_reference": sum.near_reference.iter().map(|n| json!({
                "order": n.order,
                "points": n.columns,
                "lo_hz": n.span_hz.0,
                "hi_hz": n.span_hz.1,
            })).collect::<Vec<_>>(),
            "crosstalk": sum.crosstalk.iter().map(|x| json!({
                "input": x.input,
                "name": x.name,
                "at": x.at.iter().map(|(f, r)| {
                    let mut v = crosstalk_json(*r, s.info.floor_margin.0);
                    v["hz"] = json!(f);
                    v
                }).collect::<Vec<_>>(),
                "max": x.max.map(|(hz, db)| json!({ "hz": hz, "db": db })),
                "below_floor": json!({
                    "points": x.below,
                    "of": x.measured,
                    "lo_hz": x.below_span.map(|s| s.0),
                    "hi_hz": x.below_span.map(|s| s.1),
                }),
            })).collect::<Vec<_>>(),
            "room": s.room,
        });
        let _ = out.json_line(&j);
        return;
    }
    let text = distortion::summary_text(s, said);
    let mut t = format!(
        "DONE   trace {} {:?}: {}\n",
        data.meta.id, data.meta.edit.name, text.head
    );
    for l in text.readings.iter().chain(&text.near_reference) {
        t.push_str(&format!("  {l}\n"));
    }
    // A line input's decay is an electrical path's, not a room's: its table is there when
    // asked for, not in every summary.
    let line = matches!(
        data.meta.source,
        TraceSource::Sweep {
            input_kind: SweepInputKind::Line,
            ..
        }
    );
    match &s.room {
        Some(_) if line => t.push_str(&format!(
            "  room parameters: ac2 ir metrics {}\n",
            data.meta.id
        )),
        Some(r) => {
            for l in room_table(r, BandSet::Octave).text().lines() {
                t.push_str(&format!("  {l}\n"));
            }
        }
        None => {}
    }
    let _ = std::fmt::Write::write_fmt(
        &mut t,
        format_args!(
            "  every curve: ac2 trace export {} --csv FILE\n  \
             one-third octaves: ac2 ir metrics {} --third",
            data.meta.id, data.meta.id
        ),
    );
    let _ = writeln!(out.w, "{t}");
}
