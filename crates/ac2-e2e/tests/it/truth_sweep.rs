//! Display truth of the sweep pane (`docs/design/display-truth.md`): a path of a known
//! distortion followed by a known comb, swept through the real daemon, and every element of
//! the pane that names a value of the run — the cursor plate, the mark, the peaks and dips,
//! the summary, the legend — read against the curves as drawn, in dB and in percent,
//! smoothed and offset. The curves themselves are read against the path's analytic answer.
//!
//! The rig: one output through a weak square law to the reference, through a square and a
//! cube and then a comb to the measurement input, and leaking into an undriven third.

use super::harness::{Cli, Driver, NAME, R};
use super::truth_ir::{at, cursor_reads, curves as ir_curves};
use super::truth_spectrum::number_after;
use ac2_e2e::{Setup, SimDaemon, sim_daemon_with};
use ac2_proto::Command;
use ac2_proto::model::{
    EssSpec, LfHarmonics, MeasConfig, MeasKind, MeasScope, Resolution, Smoothing,
    SmoothingFraction, SweepConfig,
};
use ac2_proto::units::{Db, Dbfs, Hz, Seconds, TraceId};
use ac2_scene::axis::{Mapping, Range};
use ac2_scene::distortion::{DistortionScene, crosstalk_color, harmonic_marks, order_color};
use ac2_scene::format;
use ac2_scene::ir::IrScene;
use ac2_scene::primitives::{Color, Rect, Viewport};
use ac2_scene::theme::Theme;
use ac2_scene::view::{DistortionUnit, IrMode, SweepMode};
use ac2_ui::scenes::SweepPane;
use ac2_ui::state::{PaneId, PaneKind};
use std::f64::consts::{PI, TAU};
use std::sync::Arc;
use std::time::Instant;

const SIZE: Viewport = Viewport::new(1600.0, 900.0);
const FS: f64 = 48_000.0;
/// The path's square and cube: a sine of peak `A` leaves them with a second harmonic of
/// `C2·A²/2`, a third of `C3·A³/4` and `¾·C3·A³` more fundamental. At −20 dBFS, re a full-scale sine (A = 0.1),
/// −40 and −50 dB re the fundamental.
const C2: f64 = 0.2;
const C3: f64 = 1.265;
/// The reference's own square: −60 dB at −20 dBFS.
const C2_REF: f64 = 0.02;
/// The comb after the distortion: a copy half as loud 0.5 ms later, dips of −6 dB at 1, 3,
/// 5, 7 kHz and peaks of +3.5 dB between.
const ECHO: f64 = 0.5;
const ECHO_FRAMES: usize = 24;
/// 2 ms to the measurement input.
const DELAY_FRAMES: u32 = 96;
/// What leaks into the undriven input, as late as the driven one's arrival (crosstalk is
/// read through that arrival's window): −50 dB.
const LEAK: f64 = 0.003_162;
/// The highest swept frequency: its third harmonic is at Nyquist, so nothing folds.
const TOP: f64 = 8000.0;
/// Points per octave of the run's grid.
const PPO: i32 = 48;
/// Half of a level's last place, and an f32 pixel's rounding.
const DB: f64 = 0.051;

/// The grid column `k` steps from 1 kHz.
fn column(k: i32) -> f64 {
    1000.0 * (f64::from(k) / f64::from(PPO)).exp2()
}

/// `|G|²` of the comb at `hz`.
fn comb(hz: f64) -> f64 {
    let w = TAU * hz * ECHO_FRAMES as f64 / FS;
    1.0 + ECHO * ECHO + 2.0 * ECHO * w.cos()
}

/// A curve of the pane.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Curve {
    Response,
    Order(u8),
    Thd,
    Crosstalk,
    ReferenceSecond,
}

/// `curve`'s power (re the reference, or re the fundamental) at `hz` for a sweep at `level`
/// dBFS; `None` where it cannot be measured, a harmonic past the sweep's top.
fn power(curve: Curve, hz: f64, level: f64) -> Option<f64> {
    let a2 = 10f64.powf(level / 10.0);
    let fund = (1.0 + 0.75 * C3 * a2).powi(2);
    match curve {
        Curve::Response => Some(fund * comb(hz)),
        Curve::Order(k) => {
            let f = f64::from(k) * hz;
            let own = match k {
                2 => C2 * C2 * a2 / 4.0,
                3 => (C3 * a2 / 4.0).powi(2),
                _ => return None,
            };
            (f <= TOP).then(|| own * comb(f) / (fund * comb(hz)))
        }
        Curve::Thd => {
            let (h2, h3) = (Curve::Order(2), Curve::Order(3));
            Some(power(h2, hz, level)? + power(h3, hz, level).unwrap_or(0.0))
        }
        Curve::Crosstalk => Some(LEAK * LEAK / (fund * comb(hz))),
        Curve::ReferenceSecond => (2.0 * hz <= TOP).then_some(C2_REF * C2_REF * a2 / 4.0),
    }
}

/// `curve` at column `k` under `smoothing`, dB: the power average over a Hann of full width
/// 1.5/b octaves, which is what a `1/b oct` label promises. The total is the sum of its
/// smoothed orders, so its average too.
fn analytic(curve: Curve, k: i32, level: f64, smoothing: Option<SmoothingFraction>) -> Option<f64> {
    if curve == Curve::Thd {
        let db = |c| analytic(c, k, level, smoothing);
        let p = |v: f64| 10f64.powf(v / 10.0);
        let h3 = db(Curve::Order(3)).map_or(0.0, p);
        return Some(10.0 * (p(db(Curve::Order(2))?) + h3).log10());
    }
    power(curve, column(k), level)?;
    let half = match smoothing {
        None => 0.0,
        Some(SmoothingFraction::Third) => 0.25,
        Some(SmoothingFraction::Sixth) => 0.125,
        Some(s) => panic!("no width for {s:?}"),
    };
    let (mut sum, mut weight) = (0.0, 0.0);
    for j in -PPO..=PPO {
        let oct = f64::from(j) / f64::from(PPO);
        let w = if j == 0 {
            1.0
        } else if oct.abs() < half {
            0.5 + 0.5 * (PI * oct / half).cos()
        } else {
            continue;
        };
        if let Some(p) = power(curve, column(k + j), level) {
            sum += w * p;
            weight += w;
        }
    }
    Some(10.0 * (sum / weight).log10())
}

fn device() -> R<Arc<dyn ac2_audio::Backend>> {
    use ac2_audio::fake::{FakeConfig, FakeDrive, FakePath, Pace};
    let path = |input, delay_frames, fir, nonlinearity| FakePath {
        output: 0,
        input,
        delay_frames,
        fir,
        noise_rms: 3e-6,
        nonlinearity,
        reverb: None,
    };
    let mut comb = vec![0.0; ECHO_FRAMES + 1];
    comb[0] = 1.0;
    comb[ECHO_FRAMES] = ECHO as f32;
    let b = ac2_audio::FakeBackend::new(FakeConfig {
        drive: FakeDrive::Thread(Pace::Realtime),
        inputs: 3,
        outputs: 1,
        paths: vec![
            path(0, 0, vec![1.0], vec![C2_REF]),
            path(1, DELAY_FRAMES, comb, vec![C2, C3]),
            path(2, DELAY_FRAMES, vec![LEAK as f32], Vec::new()),
        ],
        ..FakeConfig::default()
    })?;
    Ok(Arc::new(b))
}

fn pane(d: &Driver, p: PaneId) -> SweepPane {
    let now = ac2_ui::scenes::Now {
        instant: Instant::now(),
        wall: ac2_proto::units::WallNs(0),
    };
    ac2_ui::scenes::sweep(&d.st, p, &Theme::dark(), SIZE, now)
}

fn scene(d: &Driver, p: PaneId) -> R<DistortionScene> {
    match pane(d, p) {
        SweepPane::Distortion(s) => Ok(*s),
        _ => Err("not the response view".into()),
    }
}

fn ir_scene(d: &Driver, p: PaneId) -> R<IrScene> {
    match pane(d, p) {
        SweepPane::Ir(s) => Ok(*s),
        _ => Err("not the impulse response".into()),
    }
}

/// Under this, dB re the fundamental, an order the path does not make may read: noise passes
/// its bound of 6 dB over the mean floor at a column here and there.
const STRAY_DB: f64 = -70.0;

fn stray(c: Curve, db: f64) -> bool {
    matches!(c, Curve::Order(4 | 5)) && db < STRAY_DB
}

/// How a curve is stroked: a value, a bound it is under (dashed), or the reference's own.
#[derive(Clone, Copy, PartialEq)]
enum Stroke {
    Solid,
    Bound,
    Reference,
}

/// The curve of `color` drawn in `plot`, as `(x, value)` read back through `y`.
fn drawn(
    sc: &DistortionScene,
    plot: Rect,
    y: &Mapping,
    color: Color,
    how: Stroke,
) -> Vec<(f32, f64)> {
    let (alpha, dash) = match how {
        Stroke::Solid => (1.0, None),
        Stroke::Bound => (0.6, Some(4.0)),
        Stroke::Reference => (0.45, Some(1.5)),
    };
    sc.scene
        .layers
        .iter()
        .flat_map(|l| &l.polylines)
        // The marks are a few points each.
        .filter(|l| l.clip == Some(plot) && l.points.len() > 20)
        .filter(|l| {
            l.stroke.color == color.with_alpha(alpha) && l.stroke.dash.map(|d| d.on) == dash
        })
        .flat_map(|l| &l.points)
        .filter(|p| p[0].is_finite() && p[1].is_finite())
        .map(|p| (p[0], y.from_px(p[1])))
        .collect()
}

/// The value of `points` at `hz`, if the curve is drawn there.
fn value(sc: &DistortionScene, points: &[(f32, f64)], hz: f64) -> Option<f64> {
    let x = sc.x_axis.mapping.to_px(hz);
    points.iter().find(|p| (p.0 - x).abs() <= 0.1).map(|p| p.1)
}

/// One run under test: its trace, its level and how it is shown.
#[derive(Clone, Copy, Debug)]
struct Shown {
    trace: TraceId,
    level: f64,
    smoothing: Option<SmoothingFraction>,
    offset: f64,
}

/// The run's curves of `sc`, each with the name its cursor row has.
fn run_curves(d: &Driver, sc: &DistortionScene, run: Shown) -> R<Vec<(String, Curve, Color)>> {
    let theme = Theme::dark();
    let (data, _) = d.st.rig.traces.get(&run.trace).ok_or("the trace")?;
    let s = data.sweep.as_ref().ok_or("no sweep data")?;
    let mut v = vec![(
        "fund".to_owned(),
        Curve::Response,
        d.st.curve_colours(&theme).trace(run.trace),
    )];
    v.extend((2..=5).map(|k| (format!("H{k}"), Curve::Order(k), order_color(&theme, k))));
    v.push(("THD".into(), Curve::Thd, order_color(&theme, 0)));
    let leak = sc
        .cursor
        .iter()
        .flat_map(|c| &c.rows)
        .find(|r| r.0.starts_with("xtalk"))
        .ok_or("no crosstalk row")?;
    v.push((
        leak.0.clone(),
        Curve::Crosstalk,
        crosstalk_color(&theme, s, 0),
    ));
    v.push((
        "reference H2".into(),
        Curve::ReferenceSecond,
        order_color(&theme, 2),
    ));
    Ok(v)
}

fn plot_of(sc: &DistortionScene, c: Curve) -> (Rect, Mapping) {
    match c {
        Curve::Response => (sc.fundamental, sc.y_fundamental.mapping),
        _ => (sc.plot, sc.y_axis.mapping),
    }
}

fn stroke_of(c: Curve) -> Stroke {
    match c {
        Curve::ReferenceSecond => Stroke::Reference,
        _ => Stroke::Solid,
    }
}

/// The columns read: every octave part of the comb, its dips and peaks, up to where only
/// the second harmonic is in band and then only the response.
const COLUMNS: [i32; 10] = [-96, -48, -20, 0, 24, 48, 53, 76, 100, 120];

/// The drawn curves are the path's.
fn the_curves_are_the_paths(d: &mut Driver, p: PaneId, run: Shown) -> R {
    d.st.view.cursor_hz = Some(1000.0);
    let sc = scene(d, p)?;
    for (name, c, color) in run_curves(d, &sc, run)? {
        // The run's smoothing leaves its crosstalk as measured, so a smoothed run's
        // crosstalk has no smoothed path to be held against.
        if c == Curve::Crosstalk && run.smoothing.is_some() {
            continue;
        }
        let (plot, y) = plot_of(&sc, c);
        let points = drawn(&sc, plot, &y, color, stroke_of(c));
        let mut read = 0;
        for k in COLUMNS {
            let Some(want) = analytic(c, k, run.level, run.smoothing) else {
                assert!(
                    value(&sc, &points, column(k)).is_none_or(|v| stray(c, v)),
                    "{run:?}: {name} at {k}"
                );
                continue;
            };
            let want = want
                + if c == Curve::Response {
                    run.offset
                } else {
                    0.0
                };
            let is = value(&sc, &points, column(k)).ok_or(format!("no {name} at {k}"))?;
            let tol = if c == Curve::Response { 0.1 } else { 0.5 };
            assert!(
                (is - want).abs() <= tol,
                "{run:?}: {name} at {:.0} Hz drawn {is}, the path {want}",
                column(k)
            );
            read += 1;
        }
        // The orders the path does not make are drawn as bounds alone.
        assert_eq!(
            read == 0,
            matches!(c, Curve::Order(4 | 5)),
            "{name}: {read}"
        );
    }
    Ok(())
}

/// The cursor plate reads the curves as drawn, in the unit of the axis.
fn the_cursor_reads_the_curves(d: &mut Driver, p: PaneId, run: Shown, unit: DistortionUnit) -> R {
    let mut bounds = 0;
    for k in COLUMNS {
        // On a column, and between two where a pointer may put it.
        for off in [0.0, 0.3] {
            let hz = column(k) * (off / f64::from(PPO)).exp2();
            d.st.view.cursor_hz = Some(hz);
            let sc = scene(d, p)?;
            let cur = sc.cursor.as_ref().ok_or("no cursor")?;
            assert!(
                (cur.freq_hz / column(k) - 1.0).abs() < 1e-6,
                "{} at {hz}",
                cur.freq_hz
            );
            assert!(
                cur.freq.starts_with(&format::freq_readout(cur.freq_hz)),
                "{}",
                cur.freq
            );
            for (name, c, color) in run_curves(d, &sc, run)? {
                let (plot, y) = plot_of(&sc, c);
                let text = &cur
                    .rows
                    .iter()
                    .find(|r| r.0 == name)
                    .ok_or(format!("no row {name}"))?
                    .1;
                let own = if c == Curve::Response {
                    DistortionUnit::Db
                } else {
                    unit
                };
                let bound = text.starts_with('<');
                let how = if bound { Stroke::Bound } else { stroke_of(c) };
                let is = value(&sc, &drawn(&sc, plot, &y, color, how), cur.freq_hz);
                if text == format::NO_VALUE {
                    assert!(
                        is.is_none(),
                        "{run:?}: {name} at {hz:.0} Hz reads {text}, drawn {is:?}"
                    );
                    continue;
                }
                let suffix = if own == DistortionUnit::Db {
                    " dB"
                } else {
                    " %"
                };
                assert!(text.ends_with(suffix), "{name}: {text}");
                let read = number_after(text.trim_start_matches("< "), "").ok_or("no number")?;
                // A lone column is drawn as a tick half a column to each side of it.
                let level = match own {
                    DistortionUnit::Db => read,
                    DistortionUnit::Percent => 20.0 * (read / 100.0).log10(),
                };
                if is.is_none() && !bound && stray(c, level) {
                    continue;
                }
                let is = is.ok_or(format!("{name} at {hz:.0} Hz reads {text}, not drawn"))?;
                // Half the last place; a bound is rounded up by up to a whole one.
                let last = if own == DistortionUnit::Db {
                    DB
                } else {
                    0.0051 * is
                };
                let (under, over) = if bound {
                    (last / 50.0, 2.0 * last)
                } else {
                    (last, last)
                };
                assert!(
                    read >= is - under && read <= is + over,
                    "{run:?}, {unit:?}: {name} at {hz:.0} Hz reads {text}, drawn {is}"
                );
                bounds += usize::from(bound);
            }
        }
    }
    assert!(bounds > 0, "nothing within its noise read");
    Ok(())
}

/// The mark, the peaks and dips, the summary and the legend against the curves drawn in dB.
fn the_plates_read_the_curves(d: &mut Driver, p: PaneId, run: Shown) -> R {
    // From the dip at 1 kHz to the peak at 2 kHz.
    d.st.view.cursor_hz = Some(2000.0);
    d.st.view.cursor_mark_hz = Some(1000.0);
    let sc = scene(d, p)?;
    d.st.view.cursor_mark_hz = None;
    let all = run_curves(d, &sc, run)?;
    let points = |c: Curve| -> Vec<(f32, f64)> {
        let (plot, y) = plot_of(&sc, c);
        all.iter()
            .find(|x| x.1 == c)
            .map(|x| drawn(&sc, plot, &y, x.2, stroke_of(c)))
            .unwrap_or_default()
    };
    let response = points(Curve::Response);
    let level = |hz| value(&sc, &response, hz).ok_or(format!("no response at {hz}"));
    let m = sc.mark.as_ref().ok_or("no mark")?;
    let said = m.lines.join("\n");
    let step = number_after(&m.lines[1], "kHz · ").ok_or(format!("mark {said}"))?;
    let up = level(2000.0)? - level(1000.0)?;
    assert!((step - up).abs() <= DB, "{run:?}: {said}, drawn {up}");
    assert!(m.lines[1].contains("+1.00 kHz"), "{said}");

    let e = sc.extremes.as_ref().ok_or("no peaks")?;
    let list = sc.extremes_list.as_deref().ok_or("no list")?;
    assert!(!e.max.is_empty() && !e.min.is_empty(), "{e:?}");
    let mut marked = 0;
    for row in e.max.iter().chain(&e.min) {
        assert!(list.contains(&row.text), "{list}");
        let Some(m) = row.mark else { continue };
        marked += 1;
        let x = m.x + m.w / 2.0;
        let on = response
            .iter()
            .find(|q| (q.0 - x).abs() <= 0.1)
            .ok_or(format!("{} marked off the curve", row.text))?
            .1;
        let text = row.text.rsplit("  ").next().unwrap_or_default();
        let read = number_after(text, "").ok_or("no level")?;
        assert!((read - on).abs() <= DB, "{run:?}: {} drawn {on}", row.text);
        let y = sc.y_fundamental.mapping.to_px(on);
        assert!(
            y >= m.y - 0.5 && y <= m.bottom() + 0.5,
            "{}: {m:?}, {y}",
            row.text
        );
        let at = sc.x_axis.mapping.from_px(x);
        assert!(
            (row.freq_hz / at).log2().abs() <= 0.5 / 48.0 + 1e-3,
            "{}",
            row.text
        );
    }
    assert!(marked > 1, "{marked} marked");

    // The summary: the arrival, the total at its frequencies, each order's highest point.
    let head = sc.summary.first().ok_or("no summary")?;
    let arrival = number_after(head, "arrival").ok_or("no arrival")?;
    assert!((arrival - 2.0).abs() <= 0.0051, "{head}");
    let reference = number_after(head, "reference").ok_or("no reference level")?;
    assert!(reference.abs() <= DB, "{head}");
    let line = |start: &str| {
        let l = sc.summary.iter().find(|l| l.starts_with(start));
        l.ok_or(format!("no {start} in {:?}", sc.summary))
    };
    let thd = points(Curve::Thd);
    for (hz, text) in [(100.0, "100 Hz"), (1000.0, "1.00 kHz")] {
        let l = line(&format!("THD at {text:>9}"))?;
        let is = value(
            &sc,
            &thd,
            column((f64::log2(hz / 1000.0) * 48.0).round() as i32),
        );
        let is = is.ok_or("no THD")?;
        let read = number_after(l, text).ok_or(l.clone())?;
        assert!((read - is).abs() <= DB, "{run:?}: {l}, drawn {is}");
        let pc = number_after(l, "dB").ok_or(l.clone())?;
        assert!(
            (pc / (100.0 * 10f64.powf(is / 20.0)) - 1.0).abs() <= 0.0051,
            "{l}"
        );
    }
    for (start, c) in [
        ("max H2", Curve::Order(2)),
        ("max H3", Curve::Order(3)),
        ("max reference H2", Curve::ReferenceSecond),
    ] {
        let l = line(start)?;
        let top = points(c)
            .into_iter()
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .ok_or("no curve")?;
        let read = number_after(l, start).ok_or(l.clone())?;
        assert!((read - top.1).abs() <= DB, "{run:?}: {l}, drawn {top:?}");
        let hz = format::freq_readout(sc.x_axis.mapping.from_px(top.0));
        assert!(l.ends_with(&format!("at {hz}")), "{l}, drawn at {hz}");
    }
    for (order, c) in [("max H4", Curve::Order(4)), ("max H5", Curve::Order(5))] {
        let l = line(order)?;
        assert!(
            l.contains("everywhere") || number_after(l, order).is_some_and(|v| stray(c, v)),
            "{l}"
        );
    }

    // The legend names the run's processing on the run's row, and every curve drawn.
    let own = sc.legend.first().ok_or("no legend")?;
    let width = format::smoothing(run.smoothing.map(Smoothing::of));
    assert_eq!(
        own.name.contains("oct"),
        run.smoothing.is_some(),
        "{}",
        own.name
    );
    assert!(
        run.smoothing.is_none() || own.name.contains(&width),
        "{}",
        own.name
    );
    match number_after(&own.name, "offset") {
        Some(v) => assert!((v - run.offset).abs() <= DB, "{}", own.name),
        None => assert_eq!(run.offset, 0.0, "{}", own.name),
    }
    for (name, _, color) in &all {
        let is = |e: &&ac2_scene::distortion::LegendEntry| {
            e.color == *color
                && (name == "fund" || e.name.contains(name.trim_start_matches("xtalk ")))
        };
        assert!(
            name == "reference H2" || sc.legend.iter().any(|e| is(&e)),
            "{name} not in {:?}",
            sc.legend
        );
    }
    Ok(())
}

/// The sweep's impulse response in its three displays: the direct sound at the arrival the
/// origin names, the comb's copy where and as loud as it is, and the harmonics' marks on
/// their impulses.
fn the_impulse_response_is_the_paths(d: &mut Driver, p: PaneId, run: Shown) -> R {
    let later = ECHO_FRAMES as f64 / FS * 1000.0;
    for mode in [IrMode::Linear, IrMode::Log, IrMode::Etc] {
        let set = |d: &mut Driver, time: Range, cursor: f64| -> R {
            let m = &mut d.st.layout.view_mut(p).ok_or("no pane")?.modes;
            m.sweep = SweepMode::Ir(mode);
            // Every sample its own pixel, so that every sample is drawn.
            m.ir.time_ms = Some(time);
            m.ir.cursor_ms = Some(cursor);
            Ok(())
        };
        let near = Range::new(-1.0, 4.0);
        for t in [0.0, later, 0.1, 1.3, -0.4] {
            set(d, near, t)?;
            cursor_reads(&ir_scene(d, p)?, mode, t)?;
        }
        let sc = ir_scene(d, p)?;
        let arrival = number_after(&sc.origin, "at the arrival").ok_or("no origin")?;
        assert!((arrival - 2.0).abs() <= 0.0051, "{}", sc.origin);
        let lead = ir_curves(&sc).pop().ok_or("no curve")?;
        let (direct, echo) = (at(&lead, 0.0)?, at(&lead, later)?);
        let ratio = match mode {
            IrMode::Linear => 20.0 * (echo / direct).log10(),
            _ => echo - direct,
        };
        assert!(
            (ratio - 20.0 * ECHO.log10()).abs() <= 0.5,
            "{mode:?}: {direct}, {echo}"
        );
        if mode == IrMode::Linear {
            // A unit sample seen up to the sweep's top, and a little over it: the division
            // lets the sweep's last skirt through down to 30 dB under its band.
            let want = 2.0 * TOP / FS
                * power(Curve::Response, 2000.0, run.level)
                    .ok_or("no gain")?
                    .sqrt()
                / comb(2000.0).sqrt();
            assert!((0.98..1.1).contains(&(direct / want)), "{direct}, {want}");
        } else {
            assert!(
                direct.abs() < 0.01,
                "{mode:?}: the peak at {direct} dB re itself"
            );
        }
        // Each harmonic's mark on its impulse: the envelope's highest point around it, to
        // the width of a pulse of the sweep's band.
        if mode == IrMode::Etc {
            let (data, _) = d.st.rig.traces.get(&run.trace).ok_or("the trace")?;
            let marks = harmonic_marks(data.sweep.as_ref().ok_or("no sweep")?);
            for (t, name) in marks.into_iter().take(2) {
                set(d, Range::new(t - 2.0, t + 2.0), t)?;
                let sc = ir_scene(d, p)?;
                let x = sc.x_axis.mapping.to_px(t);
                let on = |l: &ac2_scene::primitives::Polyline| {
                    l.points.len() == 2
                        && l.stroke.dash.is_some()
                        && l.points.iter().all(|q| (q[0] - x).abs() < 0.1)
                };
                assert!(
                    sc.scene.layers.iter().flat_map(|l| &l.polylines).any(on),
                    "{name} not marked"
                );
                let top = ir_curves(&sc)
                    .pop()
                    .ok_or("no curve")?
                    .into_iter()
                    .filter(|q| (q.0 - t).abs() < 2.0)
                    .max_by(|a, b| a.1.total_cmp(&b.1))
                    .ok_or("no samples")?;
                assert!(
                    (top.0 - t).abs() <= 1000.0 / TOP,
                    "{name} marked at {t}, highest at {}",
                    top.0
                );
            }
        }
    }
    d.st.layout.view_mut(p).ok_or("no pane")?.modes.sweep = SweepMode::Response;
    Ok(())
}

/// The rig swept at each of `levels`; the pane shows the last one's run.
fn swept(levels: &[f64]) -> R<(SimDaemon, Cli, Driver, PaneId, Vec<Shown>)> {
    let dev = device()?;
    let daemon: SimDaemon = sim_daemon_with(Setup::Empty, |c| c.backends = vec![Arc::clone(&dev)])?;
    let cli = Cli::connect(daemon.endpoints())?;
    let mut stream = ac2_ui::sim::demo_stream();
    stream.loopback = None;
    stream.input_channels = vec![0, 1, 2];
    cli.call(Command::StreamOpen { config: stream })?;
    cli.call(Command::MeasCreate {
        config: MeasConfig {
            scope: MeasScope::Session,
            name: "truth".into(),
            kind: MeasKind::Sweep {
                config: SweepConfig {
                    reference_input: 0,
                    measurement_inputs: vec![1],
                    crosstalk_inputs: vec![2],
                    outputs: vec![0],
                    levels: levels.iter().map(|l| Dbfs(*l)).collect(),
                    sweep: EssSpec::with_fades(Hz(80.0), Hz(TOP), Seconds(1.0)),
                    repeats: 1,
                    gate: None,
                    tail: None,
                    lf_harmonics: LfHarmonics::Standard,
                    resolution: Resolution::FortyEighth,
                },
            },
            stimulus: None,
        },
    })?;
    let mut d = Driver::connect(daemon.client_config(NAME), &daemon.describe())?;
    d.synced()?;
    d.until("the sweep", |s| s.measurements().len() == 1)?;
    let meas = d.st.measurements()[0].id;
    let p = d.st.layout.focus;
    // A transfer pane would keep its kind and draw the sweep's response alone.
    d.st.layout.view_mut(p).ok_or("no pane")?.kind = PaneKind::Distortion;
    d.drop_meas(p, meas);
    let lease = cli.armed_meas_lease(meas)?;
    cli.call(Command::SweepRun(ac2_proto::SweepRunArgs {
        lease_token: lease.token(),
        meas,
        name: None,
    }))?;
    d.until("every run stored with its data", |s| {
        s.rig
            .traces
            .values()
            .filter(|(t, _)| t.sweep.is_some())
            .count()
            == levels.len()
    })?;
    // Traces are numbered as the levels were played.
    let mut ids: Vec<TraceId> = d.st.rig.traces.keys().copied().collect();
    ids.sort();
    let runs = ids
        .into_iter()
        .zip(levels)
        .map(|(trace, level)| Shown {
            trace,
            level: *level,
            smoothing: None,
            offset: 0.0,
        })
        .collect();
    d.st.layout.view_mut(p).ok_or("no pane")?.modes.sweep_peaks = true;
    Ok((daemon, cli, d, p, runs))
}

fn set_unit(d: &mut Driver, p: PaneId, unit: DistortionUnit) {
    d.send(ac2_ui::state::Msg::DistortionUnit { pane: p, unit });
}

#[test]
fn slow_a_distorting_comb_swept_reads_the_same_everywhere() -> R {
    let (_daemon, cli, mut d, p, runs) = swept(&[-20.0])?;
    let mut run = runs[0];
    the_impulse_response_is_the_paths(&mut d, p, run)?;
    for (smoothing, offset) in [
        (None, 0.0),
        (Some(SmoothingFraction::Sixth), 0.0),
        (Some(SmoothingFraction::Third), 3.0),
    ] {
        let mut edit = d.st.rig.traces[&run.trace].0.meta.edit.clone();
        edit.smoothing = smoothing.map(Smoothing::of);
        edit.offset = Db(offset);
        let want = edit.smoothing;
        cli.call(Command::TraceUpdate {
            trace: run.trace,
            edit,
        })?;
        d.until("the run served as edited", |s| {
            let e = &s.rig.traces[&run.trace].0.meta.edit;
            e.smoothing == want && e.offset.0 == offset
        })?;
        (run.smoothing, run.offset) = (smoothing, offset);
        set_unit(&mut d, p, DistortionUnit::Db);
        the_curves_are_the_paths(&mut d, p, run)?;
        the_plates_read_the_curves(&mut d, p, run)?;
        for unit in [DistortionUnit::Db, DistortionUnit::Percent] {
            set_unit(&mut d, p, unit);
            the_cursor_reads_the_curves(&mut d, p, run, unit)?;
        }
    }
    Ok(())
}

/// Two levels of one run: the louder drawn behind the pane's own, each with its own
/// distortion, the cursor and the plates the pane's own alone.
#[test]
fn slow_two_levels_swept_each_read_as_themselves() -> R {
    let (_daemon, _cli, mut d, p, runs) = swept(&[-20.0, -26.0])?;
    let [louder, own] = runs[..] else {
        return Err("not two runs".into());
    };
    assert_eq!(d.st.pane_sweep(p).map(|(t, _)| t.meta.id), Some(own.trace));
    the_curves_are_the_paths(&mut d, p, own)?;
    the_cursor_reads_the_curves(&mut d, p, own, DistortionUnit::Db)?;
    the_plates_read_the_curves(&mut d, p, own)?;

    let sc = scene(&d, p)?;
    let color = d.st.curve_colours(&Theme::dark()).trace(louder.trace);
    let row = sc
        .legend
        .iter()
        .find(|e| e.name.contains("cmp"))
        .ok_or("no legend row")?;
    assert_eq!(row.color, color, "{}", row.name);
    // All in the run's colour, its orders and total fainter and in that order.
    let rgb = |c: Color| [c.r, c.g, c.b];
    let lines: Vec<_> = sc.scene.layers[1]
        .polylines
        .iter()
        .filter(|l| l.points.len() > 20 && rgb(l.stroke.color) == rgb(color))
        .collect();
    let curves = [
        Curve::Order(2),
        Curve::Order(3),
        Curve::Thd,
        Curve::Response,
    ];
    assert_eq!(lines.len(), curves.len());
    for (l, c) in lines.into_iter().zip(curves) {
        let (plot, y) = plot_of(&sc, c);
        assert_eq!(l.clip, Some(plot), "{c:?}");
        let points: Vec<(f32, f64)> = l.points.iter().map(|q| (q[0], y.from_px(q[1]))).collect();
        for k in COLUMNS {
            let Some(want) = analytic(c, k, louder.level, None) else {
                continue;
            };
            let is = value(&sc, &points, column(k)).ok_or(format!("no {c:?} at {k}"))?;
            let tol = if c == Curve::Response { 0.1 } else { 0.5 };
            assert!(
                (is - want).abs() <= tol,
                "{c:?} at {k} drawn {is}, the path {want}"
            );
        }
    }
    Ok(())
}
