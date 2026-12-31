//! `ac2 levels [set|reset]`: the programme meters and loudness of the open stream, their
//! settings and their holds.
//!
//! In `--json`, −∞ is the string `"-inf"` (as `spl_log` writes it): JSON has no infinity,
//! and `null` keeps each field's own meaning (not yet, gated, none), so silence and
//! *waiting for programme* stay distinct.

use ac2_scene::remote_inputs::StreamInputNames;
use std::time::{Duration, Instant};

use ac2_client::{Client, expect_body};
use ac2_proto::cal;
use ac2_proto::frame::{
    ClipFlags, FrameData, LevelAbsence, LoudnessSource, LoudnessSourceMeta, QuietSide,
    RemoteLevelState, SourceLoudness, StreamLevelsFrame,
};
use ac2_proto::model::{Ballistic, LevelsSettings, MeterFace, Rig, State, remote_slot};
use ac2_proto::topic::Topic;
use ac2_proto::units::WallNs;
use ac2_proto::{Command, ReplyBody, Subscription};
use ac2_scene::programme::{absence_text, rig_word};
use serde_json::json;

use super::osc::rig_edit;
use super::{connect, state};
use crate::CliError;
use crate::args::*;
use crate::output::{Out, kind_word, local_offset_s, table};

/// How long one meter frame may take to arrive (they come thirty times a second).
const WAIT: Duration = Duration::from_secs(3);

pub(crate) async fn run(
    cli: &Cli,
    cmd: Option<&LevelsCmd>,
    out: &mut Out<'_>,
) -> Result<(), CliError> {
    match cmd {
        None => show(cli, out).await,
        Some(LevelsCmd::Set {
            ballistic,
            window,
            over_threshold,
            gate,
            loudness_target,
        }) => {
            let c = connect(cli, false).await?;
            let (ballistic, window, over, gate, target) = (
                ballistic.map(Ballistic::from),
                window.map(|w| w.0),
                over_threshold.map(|t| t.0),
                gate.map(|g| g.0),
                loudness_target.map(|t| t.0),
            );
            let rig = rig_edit(&c, out, |base| Command::LevelsSet {
                base,
                ballistic,
                correlation_window: window,
                over_threshold: over,
                correlation_gate: gate,
                loudness_target: target,
            })
            .await?;
            out.emit(&rig, || settings_text(&rig.levels))?;
            Ok(())
        }
        Some(LevelsCmd::Reset { inputs }) => {
            let c = connect(cli, false).await?;
            let st = super::inputs::state_if(&c, super::inputs::any_remote(inputs)).await?;
            let channels = inputs
                .iter()
                .map(|i| super::inputs::resolve(i, st.as_ref()))
                .collect::<Result<Vec<u16>, _>>()?;
            let r = c
                .call(Command::LevelsReset {
                    channels: channels.clone(),
                })
                .await?;
            let rev = expect_body!("levels.reset", r, ReplyBody::Ack { rev } => rev)?;
            out.emit(&json!({ "rev": rev, "channels": channels }), || {
                if channels.is_empty() {
                    "max holds, overs and loudness cleared on every input".to_owned()
                } else {
                    let named: Vec<String> = inputs.iter().map(ToString::to_string).collect();
                    format!(
                        "max holds, overs and loudness cleared on input {}",
                        named.join(",")
                    )
                }
            })?;
            Ok(())
        }
    }
}

/// One meter frame of the open stream as tables: a row per input, a row per pair, a row
/// per loudness source.
async fn show(cli: &Cli, out: &mut Out<'_>) -> Result<(), CliError> {
    let c = connect(cli, false).await?;
    let st = state(&c).await?;
    if st.stream.open.is_none() {
        return Err(CliError::Usage(
            "no stream is open: ac2 stream open meters the inputs".into(),
        ));
    }
    let (f, captured_at) = one_frame(&c, st.rig.levels.ballistic).await?;
    let rows = inputs_json(&st, &f);
    let pairs: Vec<serde_json::Value> = f
        .meta
        .pairs
        .iter()
        .zip(&f.pair_levels)
        .map(|(p, l)| {
            json!({
                "left": u32::from(p.left) + 1,
                "right": u32::from(p.right) + 1,
                "correlation": l.correlation,
                "quiet": l.quiet,
                "window": st.rig.levels.correlation_window,
            })
        })
        .collect();
    let loudness: Vec<serde_json::Value> = f
        .meta
        .sources
        .iter()
        .zip(&f.loudness)
        .map(|(m, l)| loudness_json(m, l))
        .collect();
    out.emit(
        &json!({
            "settings": st.rig.levels,
            "inputs": rows,
            "pairs": pairs,
            "loudness": loudness,
        }),
        || {
            let mut s = inputs_table(&st, &f);
            if !f.meta.pairs.is_empty() {
                let mut p = table(&["pair", "correlation", "window"]);
                for (pair, pl) in f.meta.pairs.iter().zip(&f.pair_levels) {
                    p.add_row([
                        format!(
                            "{} · {}",
                            StreamInputNames::of(&st).name(pair.left),
                            StreamInputNames::of(&st).name(pair.right)
                        ),
                        correlation_text(pl.correlation, pl.quiet),
                        st.rig.levels.correlation_window.text().to_owned(),
                    ]);
                }
                s.push('\n');
                s.push_str(&p.to_string());
            }
            if !f.meta.sources.is_empty() {
                s.push('\n');
                s.push_str(&loudness_table(
                    &f.meta.sources,
                    &f.loudness,
                    f.meta.ballistic,
                    captured_at,
                    &StreamInputNames::of(&st),
                ));
            }
            s
        },
    )?;
    Ok(())
}

/// What column `i` of a meter frame is.
enum Column<'a> {
    /// An input of this rig, read under the ballistic it reads.
    Local { ch: u16, reads: Ballistic },
    /// Another rig's input: its meters, max and overs as that rig holds them.
    Live {
        input: RemoteName<'a>,
        reads: Ballistic,
        face: MeterFace,
    },
    /// Another rig's input with no level, and why.
    Absent {
        input: RemoteName<'a>,
        reason: LevelAbsence,
    },
}

/// A remote input as the open stream names it: its rig (when still named) and that rig's
/// input.
struct RemoteName<'a> {
    rig: Option<&'a str>,
    channel: Option<u16>,
}

impl RemoteName<'_> {
    fn rig(&self) -> &str {
        rig_word(self.rig)
    }

    /// `ketunkolo in 3`.
    fn text(&self) -> String {
        match self.channel {
            Some(c) => ac2_scene::remote_inputs::remote_name(self.rig(), c, None),
            None => self.rig().to_owned(),
        }
    }
}

fn column<'a>(st: &'a State, f: &StreamLevelsFrame, ch: u16) -> Column<'a> {
    let Some(r) = f.meta.remote.iter().find(|r| r.channel == ch) else {
        return Column::Local {
            ch,
            reads: ballistic_of(st, f, ch),
        };
    };
    let named = st.stream.open.as_ref().and_then(|o| {
        o.config
            .remote_inputs
            .iter()
            .find(|i| i.stream_channel() == ch)
    });
    let input = RemoteName {
        rig: named.map(|i| i.rig_name.as_str()),
        channel: named.map(|i| i.channel),
    };
    match r.state {
        RemoteLevelState::Live { reads, face } => Column::Live {
            input,
            reads: reads.ballistic(),
            face,
        },
        RemoteLevelState::Absent { reason } => Column::Absent { input, reason },
    }
}

fn clipped(k: ClipFlags) -> bool {
    k.contains(ClipFlags::CLIP) || k.contains(ClipFlags::HELD)
}

/// A row per input of the frame. Another rig's input says whose it is and, absent, why:
/// its overs and clip are then none, not a zero that reads as a clean count.
fn inputs_json(st: &State, f: &StreamLevelsFrame) -> Vec<serde_json::Value> {
    f.meta
        .channels
        .iter()
        .enumerate()
        .map(|(i, &ch)| match column(st, f, ch) {
            Column::Local { ch, reads } => json!({
                "input": u32::from(ch) + 1,
                "kind": cal::stream_input(st, ch).kind().map(kind_word),
                "ballistic": reads,
                "ppm": level_json(f.ppm[i]),
                "true_peak": level_json(f.true_peak[i]),
                "max": level_json(f.max[i]),
                "overs": f.overs[i],
                "clip": clipped(f.clip[i]),
            }),
            Column::Live { input, reads, face } => json!({
                "remote": { "rig": input.rig, "input": input.channel.map(|c| u32::from(c) + 1) },
                "state": "live",
                "ballistic": reads,
                "face": face,
                "ppm": level_json(f.ppm[i]),
                "true_peak": level_json(f.true_peak[i]),
                "max": level_json(f.max[i]),
                "overs": f.overs[i],
                "clip": clipped(f.clip[i]),
                "max_overs_of": input.rig,
            }),
            Column::Absent { input, reason } => json!({
                "remote": { "rig": input.rig, "input": input.channel.map(|c| u32::from(c) + 1) },
                "state": "absent",
                "reason": reason,
                "ballistic": null,
                "ppm": null,
                "true_peak": null,
                "max": null,
                "overs": null,
                "clip": null,
            }),
        })
        .collect()
}

/// The input table, a line under it for each remote input: whose max and overs, or why
/// there is no level.
fn inputs_table(st: &State, f: &StreamLevelsFrame) -> String {
    let mut t = table(&[
        "in",
        "kind",
        "ballistic",
        "ppm",
        "true peak",
        "max",
        "overs",
        "CLIP",
    ]);
    let names = StreamInputNames::of(st);
    let mut notes = Vec::new();
    for (i, &ch) in f.meta.channels.iter().enumerate() {
        let clip = if clipped(f.clip[i]) { "CLIP" } else { "" }.to_owned();
        let row = match column(st, f, ch) {
            Column::Local { ch, reads } => [
                names.name(ch),
                cal::stream_input(st, ch)
                    .kind()
                    .map_or(ac2_scene::format::NO_VALUE, kind_word)
                    .to_owned(),
                reads.word().to_owned(),
                digital_text(f.ppm[i], reads.unit()),
                digital_text(f.true_peak[i], "dBTP"),
                digital_text(f.max[i], reads.unit()),
                f.overs[i].to_string(),
                clip,
            ],
            Column::Live { input, reads, .. } => {
                notes.push(format!("{}: {}'s max / overs", input.text(), input.rig()));
                [
                    input.text(),
                    "remote".to_owned(),
                    reads.word().to_owned(),
                    digital_text(f.ppm[i], reads.unit()),
                    digital_text(f.true_peak[i], "dBTP"),
                    digital_text(f.max[i], reads.unit()),
                    f.overs[i].to_string(),
                    clip,
                ]
            }
            Column::Absent { input, reason } => {
                notes.push(format!(
                    "{}: no level from {}: {}",
                    input.text(),
                    input.rig(),
                    absence_text(reason)
                ));
                [
                    input.text(),
                    "remote".to_owned(),
                    "—".to_owned(),
                    "—".to_owned(),
                    "—".to_owned(),
                    "—".to_owned(),
                    "—".to_owned(),
                    String::new(),
                ]
            }
        };
        t.add_row(row);
    }
    let mut s = t.to_string();
    for n in notes {
        s.push('\n');
        s.push_str(&n);
    }
    s
}

/// The ballistic input `ch` reads: the rig's, or the true peak where VU is chosen but not
/// offered (not a line input with a line calibration) and under a loudness ballistic (the
/// loudness is the source's, in the loudness table; an input's own column is its peak).
fn ballistic_of(st: &State, f: &StreamLevelsFrame, ch: u16) -> Ballistic {
    let device = st.stream.open.as_ref().map(|o| &o.input_device);
    match (f.meta.ballistic, device) {
        (b, _) if b.is_loudness() => Ballistic::TruePeak,
        (Ballistic::Vu, Some(d)) if !cal::offers_vu(&st.inputs, &st.line_calibrations, d, ch) => {
            Ballistic::TruePeak
        }
        (b, _) => b,
    }
}

/// The loudness table: one row per source, the readouts as the Programme pane words them.
/// Under a loudness ballistic the window the bars read is marked, since the input table above
/// it then reads each input's true peak.
fn loudness_table(
    sources: &[LoudnessSourceMeta],
    loudness: &[SourceLoudness],
    ballistic: Ballistic,
    captured_at: WallNs,
    names: &StreamInputNames<'_>,
) -> String {
    let (mom, short) = window_heads(ballistic);
    let mut t = table(&[
        "source",
        mom,
        short,
        "Int",
        "LRA",
        "max Mom",
        "max Short",
        "TP max",
        "since",
    ]);
    for (m, l) in sources.iter().zip(loudness) {
        t.add_row([
            source_name(&m.source, names),
            lufs_text(l.momentary.0),
            lufs_text(l.short_term.0),
            l.integrated
                .map_or_else(|| WAITING.to_owned(), |v| lufs_text(v.0)),
            range_text(l),
            lufs_text(l.max_momentary.0),
            lufs_text(l.max_short_term.0),
            digital_text(l.max_true_peak.0, "dBTP"),
            ac2_scene::time::local_clock(m.since, captured_at, local_offset_s),
        ]);
    }
    t.to_string()
}

/// The loudness table's Mom and Short column heads, the one the bars read marked.
fn window_heads(ballistic: Ballistic) -> (&'static str, &'static str) {
    match ballistic {
        Ballistic::Momentary => ("Mom (bars)", "Short"),
        Ballistic::ShortTerm => ("Mom", "Short (bars)"),
        Ballistic::TruePeak | Ballistic::Type1 | Ballistic::Type2 | Ballistic::Vu => {
            ("Mom", "Short")
        }
    }
}

/// What an integrated loudness or a range reads before a block passes its gate.
const WAITING: &str = "— (waiting for programme)";

/// Tech 3342 asks for 60 s of programme before a range is more than a first impression.
const RANGE_SETTLED_S: f64 = 60.0;

fn range_text(l: &SourceLoudness) -> String {
    match l.range {
        None => WAITING.to_owned(),
        Some(r) if l.duration.0 < RANGE_SETTLED_S => format!("{:.1} LU (settling)", r.0),
        Some(r) => format!("{:.1} LU", r.0),
    }
}

/// `1+2` for a pair, `3 mono` for one input (named as the input rows), `1 + ketunkolo in
/// 2` for a pair with another rig's input.
fn source_name(s: &LoudnessSource, names: &StreamInputNames<'_>) -> String {
    match *s {
        LoudnessSource::Pair { left, right } => match (remote_slot(left), remote_slot(right)) {
            (None, None) => format!("{}+{}", names.name(left), names.name(right)),
            _ => format!("{} + {}", names.name(left), names.name(right)),
        },
        LoudnessSource::Input { channel } => format!("{} mono", names.name(channel)),
    }
}

fn loudness_json(m: &LoudnessSourceMeta, l: &SourceLoudness) -> serde_json::Value {
    let source = match m.source {
        LoudnessSource::Pair { left, right } => json!({
            "type": "pair",
            "left": u32::from(left) + 1,
            "right": u32::from(right) + 1,
        }),
        LoudnessSource::Input { channel } => json!({
            "type": "input",
            "input": u32::from(channel) + 1,
        }),
    };
    json!({
        "source": source,
        "momentary": level_json(l.momentary.0),
        "short_term": level_json(l.short_term.0),
        "integrated": l.integrated.map(|v| level_json(v.0)),
        "range": l.range.map(|v| level_json(v.0)),
        "max_momentary": level_json(l.max_momentary.0),
        "max_short_term": level_json(l.max_short_term.0),
        "max_true_peak": level_json(l.max_true_peak.0),
        "duration": l.duration.0,
        "since": m.since,
    })
}

/// A level as JSON: a number, or the strings `"-inf"` / `"inf"` / `"nan"`, which JSON
/// numbers cannot carry.
pub(crate) fn level_json<T: Into<f64> + serde::Serialize + Copy>(v: T) -> serde_json::Value {
    let x: f64 = v.into();
    if x.is_finite() {
        json!(v)
    } else if x == f64::NEG_INFINITY {
        json!("-inf")
    } else if x.is_nan() {
        json!("nan")
    } else {
        json!("inf")
    }
}

/// The newest stream meter frame metered under `ballistic`, the rig's as just read, and its
/// capture time (daemon clock). A frame metered before a ballistic change reaches the meter
/// reads the old type, so it would contradict the settings printed beside it.
async fn one_frame(
    c: &Client,
    ballistic: Ballistic,
) -> Result<(StreamLevelsFrame, WallNs), CliError> {
    c.subscribe(Subscription::InputMeters)?;
    let end = Instant::now() + WAIT;
    let mut got = None;
    let mut refusal = crate::refused::Refusal::default();
    while Instant::now() < end {
        let Some(latest) = refusal.take(c.latest())? else {
            tokio::time::sleep(Duration::from_millis(50)).await;
            continue;
        };
        if let Some(l) = latest.get(&Topic::StreamLevels)
            && let FrameData::StreamLevels(f) = &l.frame.data
            && f.meta.ballistic == ballistic
        {
            got = Some((f.clone(), l.frame.stamp.capture_wall_ns));
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let _ = c.unsubscribe(Subscription::InputMeters);
    got.ok_or_else(|| {
        refusal.or(CliError::Usage(format!(
            "no meter frame in {} s: is the audio running? (ac2 stream status)",
            WAIT.as_secs()
        )))
    })
}

/// A digital level, signed: `−3.1 dBFS`, `+0.5 dBTP`, `—`.
fn digital_text(v: impl Into<f64>, unit: &str) -> String {
    let v: f64 = v.into();
    if v.is_finite() {
        format!("{} {unit}", ac2_scene::format::signed(v, 1))
    } else {
        ac2_scene::format::NO_VALUE.to_owned()
    }
}

/// `−23.0 LUFS`, `—`.
fn lufs_text(v: f64) -> String {
    if v.is_finite() {
        format!("{} LUFS", ac2_scene::format::fixed(v, 1))
    } else {
        ac2_scene::format::NO_VALUE.to_owned()
    }
}

/// `+0.87`, or which side is quiet.
pub(crate) fn correlation_text(r: Option<f32>, quiet: Option<QuietSide>) -> String {
    match (r, quiet) {
        (Some(r), _) => ac2_scene::format::signed(f64::from(r), 2),
        (None, Some(QuietSide::Left)) => "left quiet".to_owned(),
        (None, Some(QuietSide::Right)) => "right quiet".to_owned(),
        (None, Some(QuietSide::Both)) => "both quiet".to_owned(),
        (None, None) => "—".to_owned(),
    }
}

/// The settings as `levels set` and `rig status` say them.
pub(crate) fn settings_text(l: &LevelsSettings) -> String {
    format!(
        "programme meters: {}; correlation over {}; over above {}; gate {}; \
         loudness target {}",
        l.ballistic.word(),
        l.correlation_window.text(),
        digital_text(l.over_threshold.0, "dBTP"),
        digital_text(l.correlation_gate.0, "dBFS"),
        lufs_text(l.loudness_target.0)
    )
}

/// The programme-meter line of `rig status`.
pub(crate) fn status_text(rig: &Rig) -> String {
    format!("{}\n", settings_text(&rig.levels))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ac2_proto::samples;

    fn frame(ballistic: Ballistic, channels: Vec<u16>) -> StreamLevelsFrame {
        let mut f = samples::frames()
            .into_iter()
            .find_map(|f| match f.data {
                FrameData::StreamLevels(l) => Some(l),
                _ => None,
            })
            .expect("a stream meter frame");
        f.meta.ballistic = ballistic;
        f.meta.channels = channels;
        f
    }

    /// Input 2 a mic, 5 a line input with a line calibration on the open device, 6 a line
    /// input without one: the peak detectors read as chosen, VU only where offered, and
    /// under either loudness ballistic every input's own column is its true peak (the
    /// loudness is the source's), a mic's included.
    #[test]
    fn an_inputs_column_is_its_true_peak_under_a_loudness_ballistic() {
        let st = samples::state();
        let device = &st.stream.open.as_ref().expect("open").input_device;
        assert!(cal::offers_vu(&st.inputs, &st.line_calibrations, device, 4));
        assert!(!cal::offers_vu(
            &st.inputs,
            &st.line_calibrations,
            device,
            5
        ));
        let chans = [1, 4, 5];
        let tp = Ballistic::TruePeak;
        for (b, want) in [
            (Ballistic::TruePeak, [tp; 3]),
            (Ballistic::Type1, [Ballistic::Type1; 3]),
            (Ballistic::Type2, [Ballistic::Type2; 3]),
            (Ballistic::Vu, [tp, Ballistic::Vu, tp]),
            (Ballistic::Momentary, [tp; 3]),
            (Ballistic::ShortTerm, [tp; 3]),
        ] {
            let f = frame(b, chans.to_vec());
            let got = chans.map(|ch| ballistic_of(&st, &f, ch));
            assert_eq!(got, want, "{b:?}");
        }
    }

    /// Outputs opened as sources read `out N`, as in every other table, not by the number
    /// their stream channel has.
    #[test]
    fn an_output_source_reads_as_its_output() {
        let out = |n: u16| ac2_proto::model::OUT_BASE + n - 1;
        let f = frame(Ballistic::TruePeak, vec![1, out(5), out(6)]);
        let t = inputs_table(&samples::state(), &f);
        assert!(t.contains("out 5") && t.contains("out 6"), "{t}");
        assert!(!t.contains("1638"), "{t}");
    }

    /// The window the bars read is marked in the loudness table; no mark under a peak
    /// ballistic.
    #[test]
    fn the_loudness_table_marks_the_bars_window() {
        let f = frame(Ballistic::ShortTerm, vec![0, 1, 2]);
        let at = WallNs(1_790_000_000_000_000_000);
        let none = StreamInputNames::new(&[], None);
        let t = loudness_table(
            &f.meta.sources,
            &f.loudness,
            Ballistic::ShortTerm,
            at,
            &none,
        );
        assert!(
            t.contains("Short (bars)") && !t.contains("Mom (bars)"),
            "{t}"
        );
        let t = loudness_table(
            &f.meta.sources,
            &f.loudness,
            Ballistic::Momentary,
            at,
            &none,
        );
        assert!(
            t.contains("Mom (bars)") && !t.contains("Short (bars)"),
            "{t}"
        );
        for b in Ballistic::PEAK {
            assert!(
                !loudness_table(&f.meta.sources, &f.loudness, b, at, &none).contains("(bars)"),
                "{b:?}"
            );
        }
    }

    /// The sample frame's remote columns: slot 0 live, its rig on VU, slot 1 absent. The live
    /// one is named by its rig's reading and says whose max and overs; the absent one has no
    /// overs and no clip, only why, in both the JSON and the table.
    #[test]
    fn a_remote_row_reads_as_its_rigs_or_says_why_not() {
        use ac2_proto::model::{REMOTE_BASE, RemoteInput};
        use ac2_proto::units::RigId;
        let mut st = samples::state();
        if let Some(o) = st.stream.open.as_mut() {
            o.config.remote_inputs = vec![RemoteInput {
                slot: 0,
                rig: RigId(7),
                rig_name: "ketunkolo".into(),
                channel: 2,
            }];
        }
        // This rig on Type I: a remote row reads its own rig's choice regardless.
        let f = frame(
            Ballistic::Type1,
            vec![0, 1, 2, REMOTE_BASE, REMOTE_BASE + 1],
        );
        let rows = inputs_json(&st, &f);
        let live = &rows[3];
        assert_eq!(live["state"], "live", "{live}");
        assert_eq!(live["ballistic"], "vu", "{live}");
        assert_eq!(live["remote"]["rig"], "ketunkolo", "{live}");
        assert_eq!(live["remote"]["input"], 3, "{live}");
        assert_eq!(live["max_overs_of"], "ketunkolo", "{live}");
        assert_eq!(live["overs"], 2, "{live}");
        assert_eq!(live["face"]["type"], "dbu", "{live}");
        let absent = &rows[4];
        assert_eq!(absent["state"], "absent", "{absent}");
        assert_eq!(absent["reason"], "no_stream", "{absent}");
        assert!(absent["remote"]["rig"].is_null(), "{absent}");
        for k in ["overs", "clip", "max", "ppm", "ballistic"] {
            assert!(absent[k].is_null(), "{k}: {absent}");
        }

        let t = inputs_table(&st, &f);
        let line = |who: &str| {
            t.lines()
                .find(|l| l.contains(who) && l.contains("remote"))
                .unwrap_or_else(|| panic!("{who}: {t}"))
                .to_owned()
        };
        let l = line("ketunkolo in 3");
        assert!(
            l.contains("VU") && l.contains("dBFS") && !l.contains("Type I"),
            "{l}"
        );
        let a = line("the other rig");
        assert!(!a.contains('0') && !a.contains("CLIP"), "{a}");
        assert!(t.contains("ketunkolo in 3: ketunkolo's max / overs"), "{t}");
        assert!(
            t.contains("the other rig: no level from the other rig: no stream open there"),
            "{t}"
        );
    }

    /// Every negative level carries the typographic minus and a digital one its sign, as the
    /// Programme pane writes them; a loudness is unsigned above zero there too.
    #[test]
    fn levels_are_written_as_the_pane_writes_them() {
        assert_eq!(digital_text(-3.12_f32, "dBFS"), "−3.1 dBFS");
        assert_eq!(digital_text(0.52, "dBTP"), "+0.5 dBTP");
        assert_eq!(digital_text(-0.01, "dBTP"), "0.0 dBTP");
        assert_eq!(digital_text(f64::NEG_INFINITY, "dBFS"), "—");
        assert_eq!(lufs_text(-23.04), "−23.0 LUFS");
        assert_eq!(lufs_text(1.0), "1.0 LUFS");
        assert_eq!(correlation_text(Some(-0.42), None), "−0.42");
        assert_eq!(correlation_text(Some(0.874), None), "+0.87");
        let f = frame(Ballistic::TruePeak, vec![0, 1, 2]);
        let st = samples::state();
        let t = inputs_table(&st, &f);
        assert!(t.contains('−') && !t.contains(" -"), "{t}");
    }

    #[test]
    fn the_settings_line_names_the_loudness_target() {
        let l = LevelsSettings {
            ballistic: Ballistic::ShortTerm,
            ..LevelsSettings::default()
        };
        let t = settings_text(&l);
        assert!(!t.contains(" -"), "{t}");
        assert!(t.starts_with("programme meters: Short loudness;"), "{t}");
        assert!(
            t.ends_with("; over above 0.0 dBTP; gate −60.0 dBFS; loudness target −23.0 LUFS"),
            "{t}"
        );
    }
}
