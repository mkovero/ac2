//! `meas harmonics`: a spectrum's reading of the generator's sine, in the rows of the app's
//! harmonics plate.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use super::*;
use ac2_proto::frame::{HarmonicReading, NoTone, SpecHarmonics, ThdnReading, ThdnUnreadable};
use ac2_proto::grid::GridId;
use ac2_proto::model::{LevelScale, Measurement, State};
use ac2_scene::distortion::percent;
use ac2_scene::spectrum::harmonics::{NO_SINE_TEXT, fit_note, no_tone_text, plate_rows};

/// The spectrum a reading is of, as it is named now.
#[derive(Debug, Clone)]
pub(crate) struct Shown {
    pub meas: MeasId,
    pub name: String,
    /// Its input, as the CLI names stream channels.
    pub input: String,
}

impl Shown {
    /// `m` as `st` names it; `None` unless it is a spectrum.
    pub(crate) fn of(st: &State, m: &Measurement) -> Option<Self> {
        let MeasKind::Spectrum { config } = &m.config.kind else {
            return None;
        };
        Some(Self {
            meas: m.id,
            name: m.config.name.clone(),
            input: StreamInputNames::of(st).name(config.input),
        })
    }
}

/// The highest frequency a spectrum at `rate` reaches, for a grid not yet known: how many
/// harmonic rows a reading without levels keeps in place.
pub(crate) fn half_rate(rate: Option<u32>) -> f64 {
    rate.map_or(f64::INFINITY, |r| f64::from(r) / 2.0)
}

/// The plate's rows of `h` (and the fit's note), its fundamental in `scale`; without a
/// reading, why not: `no_tone` when sines fire but none is read, else that the generator
/// fires no sine.
pub(crate) fn lines(
    h: Option<&SpecHarmonics>,
    no_tone: Option<NoTone>,
    scale: LevelScale,
    top_hz: f64,
    smoothed: bool,
) -> Vec<String> {
    let Some(h) = h else {
        return vec![no_tone.map_or(NO_SINE_TEXT, no_tone_text).to_owned()];
    };
    let mut out: Vec<String> = plate_rows(h, scale, top_hz, smoothed)
        .into_iter()
        .map(|r| r.text)
        .collect();
    out.extend(fit_note(h));
    out
}

/// The numbers of `h` as JSON: the wire's reading (Hz, dB re the fundamental, the
/// fundamental in `scale`), THD and THD+N also as percent, and the plate's text.
pub(crate) fn json_of(
    h: Option<&SpecHarmonics>,
    no_tone: Option<NoTone>,
    scale: LevelScale,
    top_hz: f64,
    smoothed: bool,
) -> serde_json::Value {
    let text = lines(h, no_tone, scale, top_hz, smoothed);
    let Some(h) = h else {
        return json!({ "harmonics": null, "text": text });
    };
    let thd = match &h.reading {
        HarmonicReading::Read { thd, .. } => thd.map(|t| percent(t.0)),
        _ => None,
    };
    let thd_n = match h.thd_n {
        ThdnReading::Read {
            ratio, below: None, ..
        } => Some(percent(ratio.0)),
        _ => None,
    };
    json!({
        "scale": scale,
        "harmonics": h,
        "thd_percent": thd,
        "thd_n_percent": thd_n,
        "text": text,
    })
}

/// A reading still settling: its harmonics or its THD+N.
pub(crate) fn settling(h: &SpecHarmonics) -> bool {
    matches!(h.reading, HarmonicReading::Settling)
        || matches!(
            h.thd_n,
            ThdnReading::Unreadable {
                reason: ThdnUnreadable::Settling
            }
        )
}

/// The reading of a `spec` frame of `s`, its spectrum reaching `top_hz`: text lines under
/// a head naming it, and JSON; `None` for a frame of another kind.
pub(crate) fn reading(
    s: &Shown,
    tf: &TopicFrame,
    top_hz: f64,
) -> Option<(Vec<String>, serde_json::Value)> {
    let FrameData::Spec(f) = &tf.frame.data else {
        return None;
    };
    let h = f.meta.harmonics.as_deref();
    let smoothed = f.meta.smoothing.is_some();
    let mut lines = vec![format!(
        "{} · in {} · age {}",
        s.name,
        s.input,
        age_text(tf)
    )];
    let why = f.meta.no_tone;
    lines.extend(self::lines(h, why, f.meta.scale, top_hz, smoothed));
    let mut j = json_of(h, why, f.meta.scale, top_hz, smoothed);
    j["meas"] = json!(s.meas.0);
    j["name"] = json!(s.name);
    j["input"] = json!(s.input);
    j["seq"] = json!(tf.frame.stamp.seq);
    j["age_s"] = json!(tf.age);
    j["stale"] = json!(tf.stale);
    Some((lines, j))
}

/// The highest column of each grid seen, fetched once per grid in the background (the
/// live view draws without waiting on the daemon); `None` while it is asked.
type Tops = Arc<Mutex<HashMap<GridId, Option<f64>>>>;

/// The highest column of grid `g`, asking the daemon for it the first time.
fn top_of(tops: &Tops, c: &Client, g: GridId) -> Option<f64> {
    let mut map = tops.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(top) = map.get(&g) {
        return *top;
    }
    map.insert(g, None);
    let (c, tops) = (c.clone(), Arc::clone(tops));
    tokio::spawn(async move {
        if let Ok(def) = c.grid(g).await {
            let top = def.centres().last().copied();
            tops.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(g, top);
        }
    });
    None
}

/// `meas harmonics --watch`: the reading of each new frame of spectrum `meas`, named as
/// the state names it now, until quit or `until`.
pub async fn harmonics(
    c: &Client,
    meas: MeasId,
    until: Option<Instant>,
    out: &mut Out<'_>,
) -> Result<(), CliError> {
    let topic = Topic::Data {
        meas,
        stream: Stream::Spec,
    };
    let tops = Tops::default();
    let asker = c.clone();
    live_until(
        c,
        out,
        &[Subscription::Topic(topic)],
        until,
        |view, latest| {
            let mut lines = Vec::new();
            if !latest.responding {
                lines.push(NOT_RESPONDING.to_owned());
            }
            let key = now_secs_key(latest, &topic);
            let waiting = |mut lines: Vec<String>, what: &str| {
                lines.push(format!("{what}: waiting for a frame …"));
                View {
                    lines,
                    json: json!({ "topic": topic.to_string(), "frame": null }),
                    key: key.clone(),
                }
            };
            let Some(st) = view.state.as_deref() else {
                return waiting(lines, &format!("measurement {}", meas.0));
            };
            let Some(s) = st
                .measurements
                .iter()
                .find(|m| m.id == meas)
                .and_then(|m| Shown::of(st, m))
            else {
                lines.push(format!("measurement {} is gone", meas.0));
                return View {
                    lines,
                    json: json!({ "meas": meas.0, "gone": true }),
                    key,
                };
            };
            let Some(tf) = latest.get(&topic) else {
                return waiting(lines, &s.name);
            };
            let top = tf
                .frame
                .stamp
                .grid_id
                .and_then(|g| top_of(&tops, &asker, g))
                .unwrap_or_else(|| half_rate(rate(st)));
            match reading(&s, tf, top) {
                Some((l, json)) => {
                    lines.extend(l);
                    View { lines, json, key }
                }
                None => waiting(lines, &s.name),
            }
        },
    )
    .await
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::float_cmp)]
    use super::*;
    use ac2_proto::frame::{HarmonicLevel, HarmonicUnreadable};
    use ac2_proto::model::FreqRange;
    use ac2_proto::units::{Db, Hz};

    fn read() -> SpecHarmonics {
        SpecHarmonics {
            f0: Hz(1000.0),
            on_bin: true,
            band: FreqRange {
                lo_hz: Hz(20.0),
                hi_hz: Hz(20_000.0),
            },
            reading: HarmonicReading::Read {
                fundamental: -20.0,
                harmonics: vec![
                    HarmonicLevel {
                        order: 2,
                        level: Db(-80.0),
                        floor: Db(-120.0),
                        resolved: true,
                        below: None,
                    },
                    HarmonicLevel {
                        order: 3,
                        level: Db(-130.0),
                        floor: Db(-125.0),
                        resolved: false,
                        below: Some(Db(-125.0)),
                    },
                ],
                thd: Some(Db(-80.0)),
                thd_bound: None,
            },
            lobe_kept: true,
            louder: Vec::new(),
            thd_n: ThdnReading::Read {
                ratio: Db(-60.0),
                below: None,
                f_fit: Hz(1000.0),
                f_fit_sigma: Hz(0.001),
                close_in: 0.1,
            },
        }
    }

    #[test]
    fn the_plates_rows_then_the_fit() {
        let h = read();
        let l = lines(Some(&h), None, LevelScale::Dbfs, 24_000.0, false);
        assert_eq!(l.len(), 7, "{l:#?}");
        assert!(l[0].starts_with("sine 1"), "{l:#?}");
        assert!(l[0].ends_with("on bin"), "{l:#?}");
        assert!(l[1].contains("dBFS"), "{l:#?}");
        assert!(l[2].starts_with("H2") && l[2].contains("80.0"), "{l:#?}");
        assert!(l[3].starts_with("H3") && l[3].contains('<'), "{l:#?}");
        assert!(
            l[4].starts_with("THD ") && l[4].contains("0.0100 %"),
            "{l:#?}"
        );
        assert!(
            l[5].starts_with("THD+N") && l[5].contains("0.100 %"),
            "{l:#?}"
        );
        assert!(l[5].contains("20 Hz"), "the band: {l:#?}");
        assert!(l[6].starts_with("sine fitted at 1000.0000 Hz"), "{l:#?}");
        // Smoothed, the head says the levels are not the curve's.
        let s = lines(Some(&h), None, LevelScale::Dbfs, 24_000.0, true);
        assert!(s[0].ends_with("levels unsmoothed"), "{s:#?}");
    }

    #[test]
    fn json_carries_the_numbers_and_the_text() {
        let h = read();
        let j = json_of(Some(&h), None, LevelScale::DbSpl, 24_000.0, false);
        assert_eq!(j["scale"], "db_spl", "{j}");
        assert_eq!(j["harmonics"]["f0"], 1000.0, "{j}");
        assert_eq!(j["harmonics"]["reading"]["fundamental"], -20.0, "{j}");
        assert_eq!(j["harmonics"]["reading"]["harmonics"][0]["level"], -80.0);
        assert_eq!(j["harmonics"]["thd_n"]["ratio"], -60.0, "{j}");
        assert!(
            (j["thd_percent"].as_f64().unwrap() - 0.01).abs() < 1e-12,
            "{j}"
        );
        assert!(
            (j["thd_n_percent"].as_f64().unwrap() - 0.1).abs() < 1e-12,
            "{j}"
        );
        assert_eq!(j["text"].as_array().unwrap().len(), 7, "{j}");
        // Under what a sample resolves there is no percentage, as the row has none.
        let mut h = read();
        if let ThdnReading::Read { ratio, below, .. } = &mut h.thd_n {
            *ratio = Db(-150.0);
            *below = Some(Db(-144.4));
        }
        let j = json_of(Some(&h), None, LevelScale::DbSpl, 24_000.0, false);
        assert!(j["thd_n_percent"].is_null(), "{j}");
        assert!(
            j["text"][5]
                .as_str()
                .unwrap()
                .contains("< \u{2212}144.4 dB"),
            "{j}"
        );
    }

    #[test]
    fn unreadable_says_why_and_no_sine_says_so() {
        let mut h = read();
        h.reading = HarmonicReading::Unreadable {
            reason: HarmonicUnreadable::NoFundamental,
        };
        let l = lines(Some(&h), None, LevelScale::Dbfs, 2500.0, false);
        assert!(l[0].ends_with("not read: no sine on this input"), "{l:#?}");
        assert!(!settling(&h));
        h.reading = HarmonicReading::Settling;
        assert!(settling(&h));
        assert_eq!(
            lines(None, None, LevelScale::Dbfs, 2500.0, false),
            [NO_SINE_TEXT]
        );
        assert_eq!(
            lines(
                None,
                Some(NoTone::SeveralTones),
                LevelScale::Dbfs,
                2500.0,
                false
            ),
            [ac2_scene::spectrum::harmonics::SEVERAL_TONES_TEXT]
        );
        let j = json_of(None, None, LevelScale::Dbfs, 2500.0, false);
        assert!(j["harmonics"].is_null(), "{j}");
    }
}
