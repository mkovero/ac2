//! What the Programme pane says about tones on declared pairs: the peak and its hold, the
//! loudness of the pair, how its sides correlate, and a calibrated input's own unit.

use super::harness::{R, scene_texts};
use super::truth_rig::{Rig, cable, number, sine};
use ac2_audio::fake::FakePath;
use ac2_proto::Command;
use ac2_proto::model::{Ballistic, CorrelationWindow, CurveChoice, InputKind, InputSetup, Pair};
use ac2_scene::pane_edit::Edge;
use ac2_scene::primitives::Viewport;
use ac2_scene::theme::Theme;
use ac2_ui::state::{DragItem, DragMsg, DropTarget, Msg, PaneId};
use std::time::Duration;

/// Half a digit, and as much for the interpolator's ripple and the K filter at 1 kHz.
const TOLERANCE_DB: f64 = 0.1;
/// A sine's peak over its RMS, dB.
const CREST_DB: f64 = 3.0103;

fn line(channel: u16) -> InputSetup {
    InputSetup {
        channel,
        kind: InputKind::Line,
        pair: None,
    }
}

fn pair(left: u16, name: &str) -> Pair {
    Pair {
        left,
        right: left + 1,
        name: Some(name.into()),
    }
}

/// Input `channel`'s row (a pair's by its left side) dragged to the edge of the focused pane:
/// a Programme pane of its own. A pair opens on its goniometer; G turns it to the meters.
fn show(rig: &mut Rig, channel: u16) -> PaneId {
    let pane = rig.d.st.layout.focus;
    let edge = Some(Edge::Right);
    for m in [
        DragMsg::Start(DragItem::Input(channel)),
        DragMsg::Over(Some(DropTarget { pane, edge })),
        DragMsg::Drop,
    ] {
        rig.d.send(Msg::RowDrag(m));
    }
    rig.d.st.layout.focus
}

fn texts(rig: &Rig, pane: PaneId) -> R<Vec<String>> {
    let size = Viewport::new(900.0, 450.0);
    let s = ac2_ui::scenes::programme(&rig.d.st, pane, &Theme::dark(), size);
    Ok(scene_texts(&s.ok_or("no Programme pane")?.scene))
}

/// The `n`-th text after the caption `name`.
fn after<'a>(texts: &'a [String], name: &str, n: usize) -> R<&'a str> {
    let i = texts.iter().position(|t| t == name);
    let i = i.ok_or_else(|| format!("no {name} in {texts:?}"))?;
    texts
        .get(i + n)
        .map(String::as_str)
        .ok_or_else(|| format!("nothing after {name}").into())
}

/// `text` is `want` in `unit`.
#[track_caller]
fn reads(what: &str, text: &str, want: f64, unit: &str) {
    assert!(
        number(text).is_some_and(|v| (v - want).abs() <= TOLERANCE_DB)
            && text.ends_with(&format!(" {unit}")),
        "{what} reads {text}, it is {want:.2} {unit}"
    );
}

/// The loudness of the pair as the plate writes it at `name`.
#[track_caller]
fn loudness(texts: &[String], name: &str, want: f64) -> R {
    let v = number(after(texts, name, 1)?);
    assert!(
        v.is_some_and(|v| (v - want).abs() <= TOLERANCE_DB),
        "{name} reads {v:?}, it is {want:.2} LUFS"
    );
    Ok(())
}

/// One tone on three pairs: in phase with the right side 6 dB down, polarity reversed, and
/// a quarter period apart. A sine peaks at its level in dBFS. BS.1770 puts a 997 Hz tone at
/// 0 dBFS in one channel at −3.01 LUFS and adds the channels' powers, whatever their phase.
/// The correlation of two sines is the cosine of the angle between them.
#[test]
fn slow_a_pair_reads_its_peaks_loudness_and_correlation() -> R {
    let mut rig = Rig::new(
        7,
        vec![
            cable(0, 1.0),
            cable(1, 1.0),
            cable(2, 0.5),
            cable(3, 1.0),
            cable(4, -1.0),
            cable(5, 1.0),
            // 12 samples more than the left side's: a quarter period of 1 kHz.
            FakePath::loopback(0, 6, 32 + 12),
        ],
        0.0,
    )?;
    let pairs = [
        (pair(1, "Main"), 0.5, 1.0),
        (pair(3, "Flip"), 1.0, -1.0),
        (pair(5, "Wide"), 1.0, 0.0),
    ];
    rig.cli.call(Command::StreamInputs {
        inputs: (1..7).map(line).collect(),
        pairs: pairs.iter().map(|(p, ..)| p.clone()).collect(),
    })?;
    rig.d.until("the pairs", |s| {
        s.daemon().is_some_and(|x| x.pairs.len() == 3)
    })?;
    let lease = rig.cli.lease(sine(1000.0, -20.0))?;
    let mut panes = Vec::new();
    for (p, gain, correlation) in &pairs {
        let pane = show(&mut rig, p.left);
        let name = p.name.clone().ok_or("a name")?;
        assert_eq!(
            rig.d.st.pane_title(pane),
            format!("goniometer · {name} · 1 s")
        );
        rig.d.key("G");
        assert_eq!(
            rig.d.st.pane_title(pane),
            format!("true peak · {name} · 1 s")
        );
        panes.push((pane, name, *gain, *correlation));
    }
    // The tone on before the loudness starts: every block then holds it whole.
    rig.wait(Duration::from_millis(1500));
    rig.cli.call(Command::LevelsReset { channels: vec![] })?;
    // Past the 3 s of the short-term window.
    rig.wait(Duration::from_millis(3800));
    for (pane, name, gain, correlation) in &panes {
        let t = texts(&rig, *pane)?;
        let right = -20.0 + 20.0 * f64::log10(*gain);
        for (side, want) in [("L", -20.0), ("R", right)] {
            let side = format!("{name} {side}");
            reads(&side, after(&t, &side, 1)?, want, "dBTP");
        }
        let want = -20.0 - 3.01 + 10.0 * (1.0 + gain * gain).log10();
        for what in ["Int", "Mom", "Short", "max Mom", "max Short"] {
            loudness(&t, what, want)?;
        }
        // The pair's highest side.
        loudness(&t, "TP max", -20.0)?;
        assert_eq!(after(&t, "Int", 2)?, "LUFS");
        assert_eq!(after(&t, "TP max", 2)?, "dBTP");
        let c = after(&t, "correlation", 1)?;
        assert!(
            number(c).is_some_and(|v| (v - correlation).abs() <= 0.01),
            "{name} correlates {correlation}, shown {c}"
        );
    }

    // The tone falls: the bars and the momentary loudness follow, the holds stay. The right
    // side of the first pair is then under the −60 dBFS gate, and the left is not: no number
    // is said of their correlation.
    let base = rig.d.st.daemon().ok_or("the daemon")?.rig.rev;
    rig.cli.call(Command::LevelsSet {
        base,
        ballistic: None,
        correlation_window: Some(CorrelationWindow::Short),
        over_threshold: None,
        correlation_gate: None,
        loudness_target: None,
    })?;
    rig.cli.block_on(lease.settings(sine(1000.0, -57.0)))?;
    // The 0.3 s correlator falls 14.5 dB a second, and has 34 to fall.
    rig.wait(Duration::from_millis(4000));
    let (pane, name, ..) = &panes[0];
    let t = texts(&rig, *pane)?;
    assert_eq!(
        rig.d.st.pane_title(*pane),
        format!("true peak · {name} · 0.3 s")
    );
    reads("Main L", after(&t, "Main L", 1)?, -57.0, "dBTP");
    reads("the max of Main L", after(&t, "max", 1)?, -20.0, "dBTP");
    loudness(&t, "Mom", -57.0 - 3.01 + 0.97)?;
    loudness(&t, "max Mom", -20.0 - 3.01 + 0.97)?;
    loudness(&t, "TP max", -20.0)?;
    assert_eq!(after(&t, "correlation", 1)?, "right quiet");
    let c = texts(&rig, panes[1].0)?;
    assert_eq!(after(&c, "correlation", 1)?, "−1.00");
    Ok(())
}

/// A line input told its tone is 1.2277 V reads it as +4 dBu, a mic input told its tone is
/// 94 dB SPL as that: the peak reading of a mic is the sine's crest above it. Both move by
/// what the tone moves, under every peak ballistic: a steady tone holds each detector at its
/// peak, and 0 VU is +4 dBu on one. The mic has no volt for a VU and says so with its true
/// peak.
#[test]
fn slow_calibrated_inputs_read_in_their_own_unit() -> R {
    let mut rig = Rig::new(3, vec![cable(0, 1.0), cable(1, 0.5), cable(2, 0.25)], 0.0)?;
    let lease = rig.cli.lease(sine(1000.0, -20.0))?;
    rig.wait(Duration::from_millis(1000));
    rig.calibrate_mic(2, 94.0)?;
    let mic = InputSetup {
        channel: 2,
        kind: InputKind::Mic {
            mic: Some("Truth mic".into()),
            curve: CurveChoice::Off,
        },
        pair: None,
    };
    rig.cli.call(Command::StreamInputs {
        inputs: vec![line(1), mic],
        pairs: Vec::new(),
    })?;
    rig.calibrate_line(1, 0.774_597 * 10f64.powf(4.0 / 20.0))?;
    rig.wait(Duration::from_millis(500));
    let (a, b) = (show(&mut rig, 1), show(&mut rig, 2));
    for (step, dbfs) in [(0.0, -20.0), (6.0, -14.0)] {
        rig.cli.block_on(lease.settings(sine(1000.0, dbfs)))?;
        for ballistic in Ballistic::PEAK {
            let base = rig.d.st.daemon().ok_or("the daemon")?.rig.rev;
            rig.cli.call(Command::LevelsSet {
                base,
                ballistic: Some(ballistic),
                correlation_window: None,
                over_threshold: None,
                correlation_gate: None,
                loudness_target: None,
            })?;
            rig.wait(Duration::from_millis(1500));
            for (pane, name, want, unit) in [
                (a, "Input 2", 4.0 + step, "dBu"),
                (b, "Truth mic", 94.0 + CREST_DB + step, "dB SPL"),
            ] {
                let fallback = ballistic == Ballistic::Vu && unit != "dBu";
                let word = if fallback {
                    Ballistic::TruePeak.word()
                } else {
                    ballistic.word()
                };
                let title = rig.d.st.pane_title(pane);
                assert!(title.starts_with(word), "{name} is titled {title}");
                let t = texts(&rig, pane)?;
                // The scale is headed by the unit; beside the number a narrow bar cuts it.
                assert!(t.iter().any(|x| x == unit), "no {unit} scale: {t:?}");
                let said = after(&t, name, 1)?;
                assert!(
                    number(said).is_some_and(|v| (v - want).abs() <= TOLERANCE_DB),
                    "{name}, {word}, reads {said}, it is {want:.2} {unit}"
                );
            }
        }
    }
    Ok(())
}
