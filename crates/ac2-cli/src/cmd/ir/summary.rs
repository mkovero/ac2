//! The summary of a stored sweep trace, printed when its run is done: THD, each order's
//! highest point, the reference's own, its crosstalk inputs, the room parameters.

use ac2_proto::model::{SweepInputKind, TraceData, TraceSource};
use ac2_scene::distortion::{self, Reading};
use ac2_scene::room::{BandSet, room_table};
use ac2_scene::view::DistortionUnit;
use serde_json::json;

use crate::output::Out;

fn reading_json(r: Reading) -> serde_json::Value {
    match r {
        Reading::NotMeasured => json!({ "measured": false }),
        Reading::BelowFloor(f) => json!({ "below_floor": true, "floor_db": f }),
        Reading::Level(v) => json!({ "db": v, "percent": distortion::percent(v) }),
    }
}

/// A crosstalk input of digital silence reads level and floor at the ETC's floor: below its
/// floor, but with no floor in dB to state.
fn silent(r: Reading) -> bool {
    matches!(r, Reading::BelowFloor(f) if f <= ac2_core::ir_view::FLOOR_DB)
}

/// A crosstalk input's reading as JSON: one of digital silence names no floor.
fn crosstalk_json(r: Reading) -> serde_json::Value {
    if silent(r) {
        json!({ "below_floor": true, "floor_db": null })
    } else {
        reading_json(r)
    }
}

/// The summary of a stored sweep: THD at 100 Hz / 1 kHz / 10 kHz, each order's highest
/// valid point, the arrival and the reference level.
pub fn print_summary(out: &mut Out<'_>, data: &TraceData, freqs: &[f64]) {
    let Some(s) = &data.sweep else {
        return;
    };
    let sum = distortion::summary(s, freqs);
    let unit = DistortionUnit::Db;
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
            "max": sum.peaks.iter().map(|(k, p)| json!({
                "order": k,
                "hz": p.map(|x| x.0),
                "db": p.map(|x| x.1),
            })).collect::<Vec<_>>(),
            "reference_max": sum.reference_peaks.iter().map(|(k, p)| json!({
                "order": k,
                "hz": p.map(|x| x.0),
                "db": p.map(|x| x.1),
            })).collect::<Vec<_>>(),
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
                    let mut v = crosstalk_json(*r);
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
    let mut t = format!(
        "DONE   trace {} {:?}: arrival {} · reference {} · {} × {} s{}\n",
        data.meta.id,
        data.meta.edit.name,
        ac2_scene::format::delay(s.info.arrival.0),
        ac2_scene::format::db_readout(s.info.reference_level.0),
        s.info.repeats,
        ac2_scene::format::fixed(s.info.duration.0, 2),
        if s.info.clipped {
            " · CLIPPED: lower the level"
        } else {
            ""
        }
    );
    for (f, r) in &sum.thd {
        let _ = std::fmt::Write::write_fmt(
            &mut t,
            format_args!(
                "  THD at {:>9}  {:>12}  {}\n",
                ac2_scene::format::freq_readout(*f),
                distortion::reading_text(*r, unit),
                match r {
                    Reading::Level(v) => distortion::percent_text(*v),
                    _ => String::new(),
                }
            ),
        );
    }
    for (k, p) in &sum.peaks {
        let line = match p {
            Some((f, v)) => format!(
                "  max {:<3}         {:>12}  {} at {}\n",
                distortion::order_name(*k),
                distortion::db_text(*v),
                distortion::percent_text(*v),
                ac2_scene::format::freq_readout(*f)
            ),
            None => format!(
                "  max {:<3}         below the noise floor everywhere\n",
                distortion::order_name(*k)
            ),
        };
        t.push_str(&line);
    }
    for (k, p) in &sum.reference_peaks {
        let name = distortion::reference_order_name(*k);
        let line = match p {
            Some((f, v)) => format!(
                "  max {name:<12}{:>12}  {} at {}\n",
                distortion::db_text(*v),
                distortion::percent_text(*v),
                ac2_scene::format::freq_readout(*f)
            ),
            None => format!("  max {name:<12} below the noise floor everywhere\n"),
        };
        t.push_str(&line);
    }
    for x in &sum.crosstalk {
        t.push_str(&crosstalk_lines(x, unit));
    }
    for n in &sum.near_reference {
        t.push_str(&format!(
            "  {}: the loopback's own distortion may be in it\n",
            distortion::near_reference_text(n)
        ));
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

/// A crosstalk input's summary lines: its reading at 1 kHz and its highest point, then where
/// it reads below its noise floor.
fn crosstalk_lines(x: &distortion::CrosstalkSummary, unit: DistortionUnit) -> String {
    let name = distortion::crosstalk_name(&x.name);
    let mut t = String::new();
    for (f, r) in &x.at {
        let highest = match x.max {
            Some((hz, db)) => format!(
                " · highest {} at {}",
                distortion::db_text(db),
                ac2_scene::format::freq_readout(hz)
            ),
            None => " · below the noise floor everywhere".to_string(),
        };
        t.push_str(&format!(
            "  {name:<21} at {}  {}{highest}\n",
            ac2_scene::format::freq_readout(*f),
            if silent(*r) {
                ac2_scene::format::NO_VALUE.to_owned()
            } else {
                distortion::reading_text(*r, unit)
            },
        ));
    }
    if let (Some((lo, hi)), true) = (x.below_span, x.below > 0) {
        t.push_str(&format!(
            "  {name:<21} below the noise floor at {} of {} points ({} – {})\n",
            x.below,
            x.measured,
            ac2_scene::format::freq_readout(lo),
            ac2_scene::format::freq_readout(hi)
        ));
    }
    t
}
