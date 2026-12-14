//! `meas noise`: a spectrum's level over the audio band, unweighted and A-weighted, in the
//! rows the app's harmonics plate shows while no sine is read.

use super::*;
use ac2_proto::frame::{NOISE_DB_MIN, NoTone, NoiseReading, SpecMeta, SpecNoise};
use ac2_proto::model::{LevelScale, SpecAveraging};
use ac2_scene::spectrum::harmonics::{no_tone_text, noise_rows};
use ac2_scene::spectrum::window_label;

use super::harmonics::Shown;

/// What a spectrum says while the generator fires a sine at it: the harmonics are read
/// instead of the band level.
pub(crate) const SINE_TEXT: &str =
    "not read: the generator fires a sine at this spectrum (ac2 meas harmonics reads it)";

/// The reading still settling: the average has not filled since it last restarted.
pub(crate) fn settling(n: &SpecNoise) -> bool {
    n.reading == NoiseReading::Settling
}

/// The head naming the spectrum and the analysis the levels are read through:
/// `Noise L · in 5 · FIFO 32 frames · Blackman-Harris window`.
fn head(s: &Shown, averaging: Option<SpecAveraging>, m: &SpecMeta) -> String {
    let mut cells = vec![s.name.clone(), format!("in {}", s.input)];
    cells.extend(averaging.map(format::spec_averaging));
    cells.push(window_label(m.window).to_owned());
    cells.join(" · ")
}

/// A level at the frame's floor, where an input of digital silence reads: no level in dB.
fn measured(v: f64) -> Option<f64> {
    (v > NOISE_DB_MIN).then_some(v)
}

/// The plate's rows of `n` in `scale`, a level at the floor shown as no value.
pub(crate) fn band_rows(n: &SpecNoise, scale: LevelScale) -> Vec<String> {
    let at_floor = match n.reading {
        NoiseReading::Read { level, a_weighted } => {
            [level, a_weighted].map(|v| measured(v).is_none().then_some(v))
        }
        NoiseReading::Settling => [None, None],
    };
    noise_rows(n, scale)
        .into_iter()
        .zip(at_floor)
        .map(|(r, floor)| {
            let shown = floor.map(|v| format::scaled_level(v, scale));
            match shown.as_deref().and_then(|v| r.text.strip_suffix(v)) {
                Some(name) => format!("{name}{}", format::NO_VALUE),
                None => r.text,
            }
        })
        .collect()
}

/// The plate's rows of `n` in `scale`; without a reading, `no_tone` when several sines
/// fire and none is read, else that a sine is read instead.
pub(crate) fn lines(
    n: Option<&SpecNoise>,
    no_tone: Option<NoTone>,
    scale: LevelScale,
) -> Vec<String> {
    match n {
        Some(n) => band_rows(n, scale),
        None => vec![no_tone.map_or(SINE_TEXT, no_tone_text).to_owned()],
    }
}

/// The figures of `n` as JSON: the band, both levels in `scale` (null while settling or at
/// the floor) and the plate's text.
pub(crate) fn json_of(
    n: Option<&SpecNoise>,
    no_tone: Option<NoTone>,
    scale: LevelScale,
) -> serde_json::Value {
    let text = lines(n, no_tone, scale);
    let Some(n) = n else {
        return json!({ "band": null, "level": null, "a_weighted": null, "scale": scale,
            "settling": false, "text": text });
    };
    let (level, a_weighted) = match n.reading {
        NoiseReading::Read { level, a_weighted } => (measured(level), measured(a_weighted)),
        NoiseReading::Settling => (None, None),
    };
    json!({
        "band": n.band,
        "level": level,
        "a_weighted": a_weighted,
        "scale": scale,
        "settling": settling(n),
        "text": text,
    })
}

/// The reading of a `spec` frame of `s` averaged by `averaging`: text lines under a head
/// naming it, and JSON; `None` for a frame of another kind.
pub(crate) fn reading(
    s: &Shown,
    averaging: Option<SpecAveraging>,
    tf: &TopicFrame,
) -> Option<(Vec<String>, serde_json::Value)> {
    let FrameData::Spec(f) = &tf.frame.data else {
        return None;
    };
    let n = f.meta.noise.as_deref();
    let mut lines = vec![head(s, averaging, &f.meta)];
    lines.extend(self::lines(n, f.meta.no_tone, f.meta.scale));
    let mut j = json_of(n, f.meta.no_tone, f.meta.scale);
    j["meas"] = json!(s.meas.0);
    j["name"] = json!(s.name);
    j["input"] = json!(s.input);
    j["seq"] = json!(tf.frame.stamp.seq);
    j["age_s"] = json!(tf.age);
    j["stale"] = json!(tf.stale);
    Some((lines, j))
}

/// The averaging of spectrum `m` as `st` holds it.
pub(crate) fn averaging_of(st: &ac2_proto::model::State, m: MeasId) -> Option<SpecAveraging> {
    st.measurements
        .iter()
        .find(|x| x.id == m)
        .and_then(|x| match &x.config.kind {
            MeasKind::Spectrum { config } => Some(config.averaging),
            _ => None,
        })
}

/// `meas noise --watch`: the reading of each new frame of spectrum `meas`, named as the
/// state names it now, until quit or `until`.
pub async fn noise(
    c: &Client,
    meas: MeasId,
    until: Option<Instant>,
    out: &mut Out<'_>,
) -> Result<(), CliError> {
    let topic = Topic::Data {
        meas,
        stream: Stream::Spec,
    };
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
            match reading(&s, averaging_of(st, meas), tf) {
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
    use ac2_proto::model::FreqRange;
    use ac2_proto::units::Hz;

    fn read() -> SpecNoise {
        SpecNoise {
            band: FreqRange {
                lo_hz: Hz(20.0),
                hi_hz: Hz(20_000.0),
            },
            reading: NoiseReading::Read {
                level: -107.84,
                a_weighted: -110.21,
            },
        }
    }

    #[test]
    fn the_plates_rows() {
        assert_eq!(
            lines(Some(&read()), None, LevelScale::Dbfs),
            ["20 Hz – 20 kHz  −107.8 dBFS", "A-weighted  −110.2 dBFS"]
        );
        assert_eq!(lines(None, None, LevelScale::Dbfs), [SINE_TEXT]);
        assert_eq!(
            lines(None, Some(NoTone::SeveralTones), LevelScale::Dbfs),
            [ac2_scene::spectrum::harmonics::SEVERAL_TONES_TEXT]
        );
    }

    #[test]
    fn json_carries_the_band_the_levels_and_the_text() {
        let j = json_of(Some(&read()), None, LevelScale::Dbfs);
        assert_eq!(j["band"]["lo_hz"], 20.0, "{j}");
        assert_eq!(j["band"]["hi_hz"], 20_000.0, "{j}");
        assert_eq!(j["level"], -107.84, "{j}");
        assert_eq!(j["a_weighted"], -110.21, "{j}");
        assert_eq!(j["scale"], "dbfs", "{j}");
        assert_eq!(j["settling"], false, "{j}");
        assert_eq!(j["text"].as_array().unwrap().len(), 2, "{j}");
        let mut n = read();
        n.reading = NoiseReading::Settling;
        let j = json_of(Some(&n), None, LevelScale::DbSpl);
        assert!(j["level"].is_null() && j["a_weighted"].is_null(), "{j}");
        assert_eq!(j["settling"], true, "{j}");
        assert_eq!(j["scale"], "db_spl", "{j}");
    }

    /// An input of digital silence reads at the frame's floor: no value, not −400 dBFS.
    #[test]
    fn a_silent_input_reads_no_value() {
        let mut n = read();
        n.reading = NoiseReading::Read {
            level: NOISE_DB_MIN,
            a_weighted: NOISE_DB_MIN,
        };
        assert_eq!(
            lines(Some(&n), None, LevelScale::Dbfs),
            ["20 Hz – 20 kHz  —", "A-weighted  —"]
        );
        let j = json_of(Some(&n), None, LevelScale::Dbfs);
        assert!(j["level"].is_null() && j["a_weighted"].is_null(), "{j}");
        assert_eq!(j["settling"], false, "{j}");
    }
}
