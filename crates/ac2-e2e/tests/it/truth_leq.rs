//! What the band meter and the history strips say about a tone of known level: the level in
//! its band, how that stands to a stated limit, and when on the strips a sound was heard.

use super::harness::{R, scene_texts};
use super::truth_rig::{Rig, cable, now, number, sine, weighting_db};
use ac2_proto::model::{
    BandLeqConfig, BandWindow, BandWindowId, HistorySpan, LeqWindow, MeasKind, SplConfig,
    TimeWeighting, Weighting,
};
use ac2_proto::units::{DbSpl, Hz, Seconds};
use ac2_proto::{Command, ReplyBody, SplBandHistoryGetArgs};
use ac2_scene::band_leq::BandLeqScene;
use ac2_scene::leq::{
    HistoryStrip, LeqHistory, StripReadout, StripSpan, history_strip, strip_readout,
};
use ac2_scene::primitives::{Rect, Viewport};
use ac2_scene::theme::Theme;
use ac2_scene::view::SplMode;
use ac2_ui::keys::CommandId;
use ac2_ui::state::{Msg, PaneId, StripMsg};
use std::time::{Duration, SystemTime};

/// Half a digit of a level written to 0.1 dB, and as much for the band filter at its middle.
const TOLERANCE_DB: f64 = 0.1;
const SIZE: Viewport = Viewport {
    width: 1280.0,
    height: 900.0,
};

fn energy(db: f64) -> f64 {
    10f64.powf(db / 10.0)
}

fn db(energy: f64) -> f64 {
    10.0 * energy.log10()
}

fn band_window(hz: f64, seconds: f64, weighting: Weighting, limit: Option<f64>) -> BandWindow {
    BandWindow {
        duration: Seconds(seconds),
        limit: limit.map(DbSpl),
        ..BandWindow::minutes(Hz(hz), 1, weighting)
    }
}

fn bands(windows: Vec<BandWindow>) -> Option<Box<BandLeqConfig>> {
    Some(Box::new(BandLeqConfig {
        windows,
        predicted: None,
        correction: Default::default(),
        transfer: None,
    }))
}

/// Pane `pane` stepped on (G) to the band meter.
fn to_bands(rig: &mut Rig, pane: PaneId) -> R {
    for _ in 0..8 {
        if rig.d.st.pane_modes(pane).spl == SplMode::Bands {
            return Ok(());
        }
        rig.d.key("G");
    }
    Err("no band view".into())
}

fn band_scene(rig: &Rig, pane: PaneId) -> R<BandLeqScene> {
    let s = ac2_ui::scenes::band_leq(&rig.d.st, pane, None, &Theme::dark(), SIZE, now());
    Ok(s.ok_or("no band meter")?)
}

/// What stands in and under column `col`: its texts.
fn column_texts(s: &BandLeqScene, col: Rect) -> Vec<String> {
    let middle = col.x + col.w / 2.0;
    s.scene
        .layers
        .iter()
        .flat_map(|l| &l.labels)
        .filter(|l| {
            (l.pos[0] - middle).abs() < 0.5 && l.pos[1] > col.y && l.pos[1] < col.bottom() + 60.0
        })
        .map(|l| l.text.clone())
        .collect()
}

/// A tone in the middle of the 63 Hz band, on for longer than every window: each window reads
/// the tone's level, weighted as the standard weights that frequency, and is judged against
/// its own limit. The level allowed for the next 4 s of a 12 s window is the one that, with
/// the 8 s that stay in it, makes the limit: `(12·L − 8·S) / 4` in energy. Ten dB over, no
/// level brings the window under before all of it is replaced.
#[test]
fn slow_a_band_window_reads_the_tone_in_its_band_against_its_limit() -> R {
    /// The exact middle of the band called 63 Hz (IEC 61260-1, base ten).
    const MIDDLE: f64 = 63.095_734;
    const WINDOW: f64 = 12.0;
    const HORIZON: f64 = 4.0;
    let (a, c) = weighting_db(MIDDLE);
    let level = [94.0, 94.0 + a, 94.0 + c];
    let limit = [level[0] - 1.0, level[1] + 1.0, level[2] + 10.0];
    let mut rig = Rig::new(2, vec![cable(0, 1.0), cable(1, 0.5)], 0.0)?;
    let mut config = SplConfig::on_input(1, Weighting::Z, TimeWeighting::Fast);
    config.leq.horizon = Seconds(HORIZON);
    config.bands = bands(vec![
        band_window(63.0, WINDOW, Weighting::Z, Some(limit[0])),
        band_window(63.0, WINDOW, Weighting::A, Some(limit[1])),
        band_window(63.0, WINDOW, Weighting::C, Some(limit[2])),
        band_window(63.0, 10.0, Weighting::Z, Some(84.0)),
        band_window(125.0, 10.0, Weighting::Z, None),
    ]);
    let id = rig.measure("FOH", MeasKind::Spl { config }, true)?;
    let pane = rig.show(id);
    let lease = rig.cli.lease(sine(1000.0, -20.0))?;
    rig.wait(Duration::from_millis(1000));
    rig.calibrate_mic(1, 94.0)?;
    rig.cli.block_on(lease.settings(sine(MIDDLE, -20.0)))?;
    // The longest window, the second it began in and the band filter's own time.
    rig.wait(Duration::from_millis(14_500));
    to_bands(&mut rig, pane)?;
    rig.wait(Duration::from_millis(1200));

    let s = band_scene(&rig, pane)?;
    let all = scene_texts(&s.scene);
    assert!(all.iter().any(|t| t.contains("dB SPL")), "{all:?}");
    let [z, a, c, ten] = s.columns.as_slice() else {
        return Err(format!("the rows: {all:?}").into());
    };
    for (row, (rect, what)) in [(z[0], "LZeq"), (a[0], "LAeq"), (c[0], "LCeq")]
        .into_iter()
        .enumerate()
    {
        let texts = column_texts(&s, rect);
        let read = number(&texts[0]).ok_or("no level")?;
        assert!(
            (read - level[row]).abs() <= TOLERANCE_DB,
            "{what} reads {read}, it is {:.2}",
            level[row]
        );
        let allowed =
            db((WINDOW * energy(limit[row]) - (WINDOW - HORIZON) * energy(level[row])) / HORIZON);
        // Over, the word stands where the level to stay under would.
        if row == 0 {
            assert_eq!(texts.last().map(String::as_str), Some("OVER"), "{texts:?}");
        } else {
            let said = texts
                .iter()
                .find_map(|t| number(t.strip_prefix("≤ ")?))
                .ok_or_else(|| format!("no level to stay under: {texts:?}"))?;
            // Rounded down: it is a ceiling.
            assert!(
                (said - (allowed - 0.05)).abs() <= 0.1,
                "{what} allows {said}, it is {allowed:.2}"
            );
        }
        // The bar, its limit and what is allowed stand at those levels on the row's scale.
        let (lo, hi) = s.ranges[row];
        let y = |v: f64| rect.bottom() - rect.h * ((v - lo) / (hi - lo)) as f32;
        let px = rect.h * (0.15 / (hi - lo)) as f32 + 0.5;
        let bar = s.scene.layers.iter().flat_map(|l| &l.rects).any(|r| {
            r.rect.x == rect.x && r.rect.w == rect.w && (r.rect.y - y(level[row])).abs() <= px
        });
        assert!(bar, "{what}: no bar to {:.2}", level[row]);
        for v in [limit[row], allowed] {
            let line = s.scene.layers.iter().flat_map(|l| &l.polylines).any(|p| {
                let [p, q] = p.points.as_slice() else {
                    return false;
                };
                let across = p[0].min(q[0]) < rect.x + rect.w * 0.3
                    && p[0].max(q[0]) > rect.x + rect.w * 0.7;
                p[1] == q[1] && across && (p[1] - y(v)).abs() <= px
            });
            assert!(line, "{what}: no line at {v:.2}");
        }
    }
    // Ten dB over: the whole window must go by, at the limit.
    let texts = column_texts(&s, ten[0]);
    assert!(texts.iter().any(|t| t == "10 s"), "{texts:?}");
    // An octave off, a filter of class 1 lets under −42 dB of the tone through.
    let texts = column_texts(&s, ten[1]);
    let leak = number(&texts[0]).ok_or("no level at 125 Hz")?;
    assert!(leak < 94.0 - 42.0, "125 Hz reads {leak}");
    assert!(
        all.iter()
            .any(|t| t.starts_with("63 Hz band LZeq 10 s 10.0 dB over its limit")),
        "{all:?}"
    );
    Ok(())
}

/// Wall time, s.
pub(super) fn wall() -> R<f64> {
    Ok(SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)?
        .as_secs_f64())
}

/// The strip's only line: each point's wall time (s) and level (dB), read off the axes.
pub(super) fn line(s: &HistoryStrip) -> R<Vec<(f64, f64)>> {
    let [l] = s.lines.as_slice() else {
        return Err(format!("{} lines", s.lines.len()).into());
    };
    let per_px = (s.to - s.from) / f64::from(s.plot.w);
    Ok(l.points
        .iter()
        .filter(|p| p[0].is_finite())
        .map(|p| {
            (
                s.from + f64::from(p[0] - s.plot.x) * per_px,
                s.y.mapping.from_px(p[1]),
            )
        })
        .collect())
}

/// When the line passes half way between the energies of `from` and `to` dB, first after `t`.
/// The second a step falls in holds a share of either: drawn at its middle, the line passes
/// half way within 0.09 s of the step whatever that share.
pub(super) fn passes(line: &[(f64, f64)], (from, to): (f64, f64), t: f64) -> R<f64> {
    let half = f64::midpoint(energy(from), energy(to));
    let up = to > from;
    line.windows(2)
        .filter(|p| p[1].0 > t)
        .find_map(|p| {
            let (a, b) = (energy(p[0].1), energy(p[1].1));
            let through = if up {
                a < half && b >= half
            } else {
                a > half && b <= half
            };
            through.then(|| p[0].0 + (half - a) / (b - a) * (p[1].0 - p[0].0))
        })
        .ok_or_else(|| format!("never from {from} to {to}: {line:?}").into())
}

/// The highest point of the line, the first of equals.
fn top(line: &[(f64, f64)]) -> (f64, f64) {
    line.iter().copied().fold(
        (0.0, f64::NEG_INFINITY),
        |a, p| if p.1 > a.1 { p } else { a },
    )
}

/// The command's way to the sound and the block it lands in, s: as the spectrograph is
/// allowed.
const WAY_S: f64 = 0.08;
const QUIET: f64 = 74.0;
const LOUD: f64 = 94.0;

/// A strip of one-second windows and what its cursor reads at a time.
struct Shown {
    what: &'static str,
    strip: HistoryStrip,
    line: Vec<(f64, f64)>,
}

impl Shown {
    /// The burst (0.2 s about `burst`: the second with most of it has its middle) and the steps up and down stand where they were.
    fn stands(&self, burst: f64, up: f64, down: f64) -> R {
        let what = self.what;
        let before: Vec<_> = self
            .line
            .iter()
            .copied()
            .filter(|p| p.0 < up - 1.6)
            .collect();
        let (at, _) = top(&before);
        for (event, off, within) in [
            ("burst", at - burst, 0.5),
            (
                "step up",
                passes(&self.line, (QUIET, LOUD), up - 1.6)? - up,
                0.09,
            ),
            (
                "step down",
                passes(&self.line, (LOUD, QUIET), down - 1.6)? - down,
                0.09,
            ),
        ] {
            println!("{what}: the {event} stands {off:+.2} s from where it was");
            assert!(
                off.abs() <= within + WAY_S,
                "{what}: the {event} stands {off:+.2} s from where it was"
            );
        }
        Ok(())
    }
}

/// A cursor at wall time `t` reads `level` and names the second it is in: written in whole
/// seconds, up to one before its start.
pub(super) fn cursor_reads(what: &str, r: Option<StripReadout>, t: f64, level: f64) -> R {
    let r = r.ok_or("nothing read")?;
    let text = &r.rows[0].text;
    let read = text
        .split("  ")
        .nth(1)
        .and_then(number)
        .ok_or_else(|| text.clone())?;
    assert!(
        (read - level).abs() <= TOLERANCE_DB,
        "{what} at {t}: {text}"
    );
    let second: f64 = r.time.rsplit(':').next().ok_or("no time")?.parse()?;
    let into = (t - second).rem_euclid(60.0);
    assert!(into < 2.0 + WAY_S, "{what}: {} read at {t}", r.time);
    Ok(())
}

/// A 0.2 s burst, and a tone stepped up and down 20 dB, on one-second windows: both strips
/// show the levels, and the sounds when they were. A span of the log drawn in steps of
/// several seconds shows the burst within half a step.
#[test]
fn slow_a_sound_stands_on_the_history_strips_when_it_was() -> R {
    let mut rig = Rig::new(2, vec![cable(0, 1.0), cable(1, 0.5)], 0.0)?;
    let mut config = SplConfig::on_input(1, Weighting::A, TimeWeighting::Fast);
    config.leq.windows = vec![LeqWindow {
        duration: Seconds(1.0),
        weighting: Weighting::A,
        limit: None,
        warn_margin: ac2_proto::units::Db(3.0),
        cue: None,
    }];
    let band = band_window(1000.0, 1.0, Weighting::Z, None);
    config.bands = bands(vec![band.clone()]);
    let leq = config.leq.clone();
    let mut as_leq = leq.clone();
    as_leq.windows[0].weighting = Weighting::Z;
    let id = rig.measure("FOH", MeasKind::Spl { config }, true)?;
    let pane = rig.show(id);
    if !rig.d.st.pane_modes(pane).leq.history {
        rig.d.send(Msg::Command(CommandId::SplLeqHistory));
    }
    let lease = rig.cli.lease(sine(1000.0, -20.0))?;
    rig.wait(Duration::from_millis(1000));
    rig.calibrate_mic(1, 94.0)?;
    let play = |rig: &Rig, level: f64| -> R<f64> {
        let from = wall()?;
        rig.cli.block_on(lease.settings(sine(1000.0, level)))?;
        Ok(f64::midpoint(from, wall()?))
    };
    let settled = play(&rig, -40.0)? + 1.2;
    rig.wait(Duration::from_millis(5000));
    let on = play(&rig, -20.0)?;
    rig.wait(Duration::from_millis(200));
    let burst = f64::midpoint(on, play(&rig, -40.0)?);
    rig.wait(Duration::from_millis(4000));
    let up = play(&rig, -20.0)?;
    rig.wait(Duration::from_millis(4000));
    let down = play(&rig, -40.0)?;
    rig.wait(Duration::from_millis(3300));

    let theme = Theme::dark();
    let leq_scene = |rig: &Rig| ac2_ui::scenes::leq(&rig.d.st, pane, &theme, SIZE, now());
    let strip = leq_scene(&rig).and_then(|s| s.history).ok_or("no strip")?;
    let mut shown = vec![Shown {
        what: "Leq",
        line: line(&strip)?
            .into_iter()
            .filter(|p| p.0 > settled)
            .collect(),
        strip,
    }];
    let cursors = [
        (up - 1.5, QUIET),
        (f64::midpoint(up, down), LOUD),
        (down + 1.5, QUIET),
    ];
    for (t, level) in cursors {
        rig.d.send(Msg::LeqStrip(pane, StripMsg::Cursor(t)));
        let r = leq_scene(&rig).and_then(|s| s.strip_readout);
        cursor_reads("Leq", r, t, level)?;
    }
    to_bands(&mut rig, pane)?;
    rig.wait(Duration::from_millis(1500));
    let strip = band_scene(&rig, pane)?.history.ok_or("no band strip")?;
    shown.push(Shown {
        what: "band",
        line: line(&strip)?
            .into_iter()
            .filter(|p| p.0 > settled)
            .collect(),
        strip,
    });
    for (t, level) in cursors {
        rig.d.send(Msg::LeqStrip(pane, StripMsg::Cursor(t)));
        let r = band_scene(&rig, pane)?.strip_readout;
        cursor_reads("band", r, t, level)?;
    }

    // The loudest second of all: 0.4 s ten dB over the tone, more than it with half of that in
    // a second.
    let on = play(&rig, -10.0)?;
    rig.wait(Duration::from_millis(400));
    let loudest = f64::midpoint(on, play(&rig, -40.0)?);
    rig.wait(Duration::from_millis(6000));
    // A long log is drawn in steps: the same seconds asked for so. Where in its step the
    // burst falls hangs on when the log began, so several are tried.
    let mut in_steps = Vec::new();
    for step_s in 2..=12 {
        let span = HistorySpan::Range {
            from: 0,
            to: 10_000,
            step_s,
        };
        let ReplyBody::SplHistory(h) = rig.cli.call(Command::SplHistoryGet { meas: id, span })?
        else {
            return Err("no history".into());
        };
        let args = SplBandHistoryGetArgs {
            meas: id,
            windows: vec![BandWindowId {
                band: band.band,
                duration: band.duration,
                weighting: band.weighting,
            }],
            span,
        };
        let ReplyBody::SplBandHistory(b) = rig.cli.call(Command::SplBandHistoryGet(args))? else {
            return Err("no band history".into());
        };
        for (what, points) in [
            ("Leq", LeqHistory::from_span(&h)),
            ("band", LeqHistory::from_band_span(&b, 0)),
        ] {
            let look = StripSpan {
                span: Some((settled - 20.0, wall()?)),
                utc_offset_s: 0,
            };
            let plot = Rect::new(0.0, 0.0, 1000.0, 200.0);
            // Both strips are of one-second windows, by their own weighting.
            let cfg = if what == "Leq" { &leq } else { &as_leq };
            let strip = history_strip(cfg, &points, true, plot, &theme, look);
            let (at, level) = top(&line(&strip)?);
            let off = at - loudest;
            println!(
                "{what} in steps of {step_s} s: the burst stands {off:+.2} s from where it was"
            );
            assert!(
                level > LOUD + 2.0,
                "{what}, {step_s} s: the burst reads {level}"
            );
            in_steps.push((what, f64::from(step_s), off));
            // The cursor on the drawn point reads it, and names the seconds it holds.
            let r = strip_readout(cfg, &points, true, at, 0).ok_or("nothing read")?;
            let read = r.rows[0].text.split("  ").nth(1).and_then(number);
            assert!(
                read.is_some_and(|v| (v - level).abs() <= TOLERANCE_DB),
                "{what}: {r:?}, drawn {level:.2}"
            );
            let (a, b) = r.time.split_once('–').ok_or("no step")?;
            let into = |t: &str| -> R<f64> {
                let s: f64 = t[6..8].parse()?;
                Ok((loudest - s + 30.0).rem_euclid(60.0) - 30.0)
            };
            assert!(
                into(a)? > -WAY_S && into(b)? < 1.0 + WAY_S,
                "{what}: {} at {loudest:.2}",
                r.time
            );
        }
    }
    for s in &shown {
        let (_, highest) = top(&s.line);
        assert!(
            (highest - LOUD).abs() <= TOLERANCE_DB,
            "{}: {highest}",
            s.what
        );
        assert!(s.strip.y.title == "dB SPL", "{}", s.strip.y.title);
    }
    for s in &shown {
        s.stands(burst, up, down)?;
    }
    for (what, step, off) in in_steps {
        assert!(
            off.abs() <= step / 2.0 + WAY_S,
            "{what} in steps of {step} s: the burst stands {off:+.2} s from where it was"
        );
    }
    Ok(())
}
