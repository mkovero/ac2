//! Display truth of the transfer pane under smoothing (`docs/design/display-truth.md`): a
//! known comb measured through the real daemon, and every element of the pane that names a
//! value of it — the cursor plate, the tracked peaks and dips with their marks, the legend —
//! read against the curve as drawn, for magnitude, phase and coherence. The curve itself is
//! read against the comb's analytic power average at the smoothing the legend names.
//!
//! The rig: one output wired straight to the reference, and through a direct path plus one
//! echo to the measurement input, with white noise there so that coherence is not flat.

use super::harness::{Cli, Driver, NAME, R};
use super::truth_spectrum::number_after;
use ac2_e2e::{Setup, SimDaemon, sim_daemon_with};
use ac2_proto::model::{
    DepthPolicy, GeneratorSettings, MeasConfig, MeasKind, MeasScope, PeakMode, Resolution, Signal,
    Smoothing, SmoothingFraction, TfAveraging, TransferConfig,
};
use ac2_proto::topic::{Stream, Topic};
use ac2_proto::units::{Dbfs, MeasId, Seconds};
use ac2_proto::{Command, FrameData};
use ac2_scene::format;
use ac2_scene::primitives::Viewport;
use ac2_scene::tf::{TfPaneKind, TfScene};
use ac2_scene::theme::Theme;
use ac2_scene::trace::TraceKey;
use ac2_scene::view::PhaseView;
use ac2_ui::state::{AppState, Msg, PaneId, TransferView};
use std::f64::consts::{PI, TAU};
use std::sync::Arc;
use std::time::Instant;

const SIZE: Viewport = Viewport::new(1600.0, 900.0);
const FS: f64 = 48_000.0;
/// The echo: 1 ms late at 0.8 of the direct sound, so peaks of +5.1 dB on the whole
/// kilohertz and dips of −14 dB half-way between.
const ECHO: f64 = 0.8;
const ECHO_FRAMES: usize = 48;
/// The direct path's delay: the wrapped phase crosses ±180° every 4.8 kHz.
const DELAY_FRAMES: u32 = 10;
/// RMS of the white noise on the measurement input: lowers coherence in the dips and at the
/// top, where the pink stimulus has little in a bin.
const NOISE_RMS: f32 = 2.5e-3;
/// Points per octave of the measurement's grid.
const PPO: i32 = 48;
/// Blocks the full-rate stage averages. The random stimulus weights a column's bins unevenly,
/// so across a slope of the comb a column scatters even at full coherence, as 1/√blocks:
/// with 32, standard deviations of 0.10 dB on the steepest column read outside the dips
/// (5.7 kHz) and 0.19 dB in the dips, over 8000 independent averages of the engine alone.
const BLOCKS: u32 = 32;
/// About five of those standard deviations.
const TOLERANCE_DB: f64 = 0.5;
const DIP_TOLERANCE_DB: f64 = 1.0;

/// The grid column `k` steps from 1 kHz.
fn column(k: i32) -> f64 {
    1000.0 * (f64::from(k) / f64::from(PPO)).exp2()
}

/// `|H|²` of the comb on the column at `hz`: of the mean of H over the bins it holds, whose
/// centre lies up to half a bin off the column's (0.15 dB on the comb's slope at 5.7 kHz).
fn power(hz: f64) -> f64 {
    // 4096-point windows, at the full rate from about 1 kHz and at a quarter of it below.
    let bin = if hz < 999.0 { FS / 4.0 } else { FS } / 4096.0;
    let edge = (0.5 / f64::from(PPO)).exp2();
    let bins = (hz / edge / bin).ceil() as u32..=(hz * edge / bin).floor() as u32;
    let n = bins.clone().count() as f64;
    let (re, im) = bins.fold((0.0, 0.0), |(re, im), k| {
        let w = TAU * f64::from(k) * bin * ECHO_FRAMES as f64 / FS;
        (re + 1.0 + ECHO * w.cos(), im - ECHO * w.sin())
    });
    (re * re + im * im) / (n * n)
}

/// The comb's level at column `k` under `smoothing`, dB: the power average over a Hann of
/// full width 1.5/b octaves, which is what a `1/b oct` label promises.
fn analytic(k: i32, smoothing: Option<SmoothingFraction>) -> f64 {
    let half = smoothing.map_or(0.0, |s| {
        0.75 / f64::from(match s {
            SmoothingFraction::Third => 3u8,
            SmoothingFraction::Sixth => 6,
            SmoothingFraction::Twelfth => 12,
            SmoothingFraction::TwentyFourth => 24,
            SmoothingFraction::FortyEighth => 48,
        })
    });
    let (mut sum, mut weight) = (0.0, 0.0);
    for j in -PPO..=PPO {
        let oct = f64::from(j) / f64::from(PPO);
        let w = if j == 0 {
            1.0
        } else if oct.abs() < half {
            0.5 + 0.5 * (PI * oct / half).cos()
        } else {
            0.0
        };
        sum += w * power(column(k + j));
        weight += w;
    }
    10.0 * (sum / weight).log10()
}

fn device() -> R<Arc<dyn ac2_audio::Backend>> {
    use ac2_audio::fake::{FakeConfig, FakeDrive, FakePath, Pace};
    let path = |input, delay_frames, fir, noise_rms| FakePath {
        output: 0,
        input,
        delay_frames,
        fir,
        noise_rms,
        nonlinearity: Vec::new(),
        reverb: None,
        compressor: None,
    };
    let mut comb = vec![0.0; ECHO_FRAMES + 1];
    comb[0] = 1.0;
    comb[ECHO_FRAMES] = ECHO as f32;
    let b = ac2_audio::FakeBackend::new(FakeConfig {
        drive: FakeDrive::Thread(Pace::Realtime),
        inputs: 2,
        outputs: 1,
        paths: vec![
            path(0, 0, vec![1.0], 0.0),
            path(1, DELAY_FRAMES, comb, NOISE_RMS),
        ],
        ..FakeConfig::default()
    })?;
    Ok(Arc::new(b))
}

fn scene(s: &AppState, p: PaneId) -> TfScene {
    let now = ac2_ui::scenes::Now {
        instant: Instant::now(),
        wall: ac2_proto::units::WallNs(0),
    };
    ac2_ui::scenes::transfer(s, p, &Theme::dark(), SIZE, now)
}

/// Turns the pane to `view`: magnitude, phase or coherence, each alone in it.
fn turn_to(s: &mut AppState, p: PaneId, view: TransferView) -> R {
    s.layout.view_mut(p).ok_or("no pane")?.modes.transfer = view;
    Ok(())
}

/// The points of the curve drawn in the pane of `kind` as `(x, value)`, read back through
/// the axis it is drawn against: for coherence laid over the magnitude, the overlay's own.
fn curve(sc: &TfScene, kind: TfPaneKind) -> R<Vec<(f32, f64)>> {
    let own = sc.panes.iter().find(|p| p.kind == kind);
    let (plot, mapping, overlaid) = match (own, &sc.coherence_overlay) {
        (Some(p), _) => (p.plot, p.y_axis.mapping, false),
        (None, Some(o)) if kind == TfPaneKind::Coherence => {
            let mag = sc
                .panes
                .iter()
                .find(|p| p.kind == TfPaneKind::Magnitude)
                .ok_or("no magnitude pane")?;
            (mag.plot, o.axis.mapping, true)
        }
        _ => return Err(format!("no {kind:?} pane").into()),
    };
    // Grid, cursor and marks are a few points each; the overlaid coherence is drawn after
    // the magnitude it lies over.
    let mut lines = sc
        .scene
        .layers
        .iter()
        .flat_map(|l| &l.polylines)
        .filter(|l| l.clip == Some(plot) && l.points.len() > 100);
    let line = if overlaid { lines.nth(1) } else { lines.next() };
    Ok(line
        .ok_or(format!("no {kind:?} curve"))?
        .points
        .iter()
        .filter(|p| p[0].is_finite() && p[1].is_finite())
        .map(|p| (p[0], mapping.from_px(p[1])))
        .collect())
}

/// The drawn curve's value on the column at `hz`.
fn at(sc: &TfScene, points: &[(f32, f64)], hz: f64) -> R<f64> {
    let x = sc.x_axis.mapping.to_px(hz);
    points
        .iter()
        .find(|p| (p.0 - x).abs() <= 0.1)
        .map(|p| p.1)
        .ok_or(format!("no point of the curve at {hz} Hz").into())
}

/// The cursor plate on columns all over the axis, and between columns where a pointer may put it,
/// reads the curves as drawn: only its rounding is between them. `coherence_on` is the view
/// that draws the coherence: its own, or the magnitude's when laid over it.
fn cursor_reads_the_curves(d: &mut Driver, p: PaneId, coherence_on: TransferView, what: &str) -> R {
    let phase = d.st.view_for(p).tf.phase;
    // Half of each text's last place, and what an f32 pixel adds to it.
    let (last, turn) = match phase {
        PhaseView::GroupDelay { .. } => (0.0051, f64::INFINITY),
        PhaseView::Unwrapped { .. } => (0.51, f64::INFINITY),
        PhaseView::Wrapped => (0.51, 360.0),
    };
    for k in (-188..=192).step_by(19) {
        for off in [0.0, 0.3] {
            let hz = column(k) * (off / f64::from(PPO)).exp2();
            d.st.view.cursor_hz = Some(hz);
            for (view, kind) in [
                (TransferView::Magnitude, TfPaneKind::Magnitude),
                (TransferView::Phase, TfPaneKind::Phase),
                (coherence_on, TfPaneKind::Coherence),
            ] {
                turn_to(&mut d.st, p, view)?;
                let sc = scene(&d.st, p);
                let c = sc.cursor.as_ref().ok_or("no cursor")?;
                assert!(
                    (c.freq_hz / column(k) - 1.0).abs() < 1e-6,
                    "{what}: a cursor at {hz} reads {}",
                    c.freq_hz
                );
                let row = c.rows.first().ok_or("no cursor row")?;
                let (text, tol) = match kind {
                    TfPaneKind::Magnitude => (&row.magnitude, 0.051),
                    TfPaneKind::Phase => (&row.phase, last),
                    TfPaneKind::Coherence => (&row.coherence, 0.0051),
                };
                let drawn = at(&sc, &curve(&sc, kind)?, c.freq_hz)?;
                let read = number_after(text, "").ok_or(format!("{kind:?} reads {text}"))?;
                let mut off = (read - drawn).abs();
                if kind == TfPaneKind::Phase && turn.is_finite() {
                    // −180° and +180° are one phase.
                    off = off.min((turn - off).abs());
                }
                assert!(
                    off <= tol,
                    "{what}, {phase:?}: {kind:?} at {hz:.1} Hz reads {text}, drawn {drawn}"
                );
            }
        }
    }
    Ok(())
}

/// The truth of one transfer under `smoothing`.
fn comb_reads_the_same_everywhere(smoothing: Option<SmoothingFraction>) -> R {
    let dev = device()?;
    let daemon: SimDaemon = sim_daemon_with(Setup::Empty, |c| c.backends = vec![Arc::clone(&dev)])?;
    let cli = Cli::connect(daemon.endpoints())?;
    let mut stream = ac2_ui::sim::demo_stream();
    stream.loopback = None;
    cli.call(Command::StreamOpen { config: stream })?;
    cli.call(Command::MeasCreate {
        config: MeasConfig {
            scope: MeasScope::Session,
            name: "truth".into(),
            kind: MeasKind::Transfer {
                config: TransferConfig {
                    resolution: Resolution::FortyEighth.into(),
                    smoothing: smoothing.map(Smoothing::of),
                    peak: PeakMode::Track,
                    averaging: TfAveraging::Fifo { blocks: BLOCKS },
                    // The low stages would take many seconds to match that depth; the
                    // columns read there lie on gentle slopes or have the dips' tolerance.
                    depth: DepthPolicy::FastLf {
                        max_settle_s: Seconds(1.0),
                    },
                    ..TransferConfig::with_inputs(0, 1)
                },
            },
            stimulus: None,
        },
    })?;
    let mut d = Driver::connect(daemon.client_config(NAME), &daemon.describe())?;
    d.synced()?;
    d.until("the transfer", |s| s.measurements().len() == 1)?;
    let id = d.st.measurements()[0].id;
    let _lease = cli.lease(GeneratorSettings {
        signal: Signal::Pink,
        level: Dbfs(-20.0),
        band: None,
        outputs: vec![0],
    })?;
    cli.call(Command::MeasStart { meas: id })?;
    let p = d.st.layout.focus;
    d.drop_meas(p, id);
    d.st.view.cursor_hz = Some(1000.0);
    let what = format!("smoothing {smoothing:?}");
    let topic = Topic::Data {
        meas: id,
        stream: Stream::Tf,
    };
    // Every stage holds all its blocks: the averaging the tolerances stand on.
    let averaged = |s: &AppState| {
        let frame = s.rig.data.as_ref().and_then(|d| d.latest.get(&topic));
        frame.is_some_and(|f| matches!(&f.frame.data, FrameData::Tf(tf) if tf.meta.filled >= 1.0))
    };
    let ready = |s: &AppState| {
        if !averaged(s) {
            return false;
        }
        let sc = scene(s, p);
        sc.extremes.is_some()
            && curve(&sc, TfPaneKind::Magnitude).is_ok_and(|c| at(&sc, &c, column(-192)).is_ok())
    };
    d.until("the comb drawn", ready)?;

    let sc = scene(&d.st, p);
    let drawn = curve(&sc, TfPaneKind::Magnitude)?;
    // The curve is what its label says: the comb's power average at that width, from the dip
    // at 500 Hz over the peak at 1 kHz to where a wide average has filled the comb in.
    for k in [-PPO, -24, 0, 28, 63, 96, 120] {
        let (is, want) = (at(&sc, &drawn, column(k))?, analytic(k, smoothing));
        // Down in a dip the signal is weakest against the noise and the estimate scatters.
        let tol = if want < -8.0 {
            DIP_TOLERANCE_DB
        } else {
            TOLERANCE_DB
        };
        assert!(
            (is - want).abs() <= tol,
            "{what}: {:.0} Hz drawn {is}, analytic {want}",
            column(k)
        );
    }
    // The legend names the width the curve was made with.
    let legend = sc.legend.first().ok_or("no legend")?;
    let label = format::smoothing(smoothing.map(Smoothing::of));
    match smoothing {
        Some(_) => assert!(legend.tags.contains(&label), "{what}: {}", legend.text),
        None => assert!(!legend.text.contains("oct"), "{what}: {}", legend.text),
    }

    // Each tracked peak and dip: its level in the list is the curve's at its mark, and the
    // mark stands on a point of the curve.
    let mag = sc
        .panes
        .iter()
        .find(|q| q.kind == TfPaneKind::Magnitude)
        .ok_or("no magnitude pane")?;
    let e = sc.extremes.as_ref().ok_or("no extremes")?;
    assert!(!e.max.is_empty() && !e.min.is_empty(), "{what}: {e:?}");
    let mut marked = 0;
    for row in e.max.iter().chain(&e.min) {
        let Some(m) = row.mark else {
            // Off the plot — left of the frequency axis, or past the level axis, which
            // follows the curve in steps — it is only listed.
            let x = sc.x_axis.mapping.to_px(row.freq_hz);
            let y = mag.y_axis.mapping.to_px(row.level);
            let inside =
                x > mag.plot.x && x < mag.plot.right() && y > mag.plot.y && y < mag.plot.bottom();
            assert!(!inside, "{what}: {} unmarked", row.text);
            continue;
        };
        marked += 1;
        let x = m.x + m.w / 2.0;
        let on = drawn
            .iter()
            .find(|q| (q.0 - x).abs() <= 0.1)
            .ok_or(format!("{what}: {} marked off the curve", row.text))?
            .1;
        assert!(
            (row.level - on).abs() <= 0.01,
            "{what}: {} vs curve {on}",
            row.text
        );
        let y = mag.y_axis.mapping.to_px(on);
        assert!(
            y >= m.y - 0.5 && y <= m.bottom() + 0.5,
            "{what}: {} mark {m:?} vs curve y {y}",
            row.text
        );
        let text = row.text.rsplit("  ").next().unwrap_or_default();
        let read = number_after(text, "").ok_or(format!("row {}", row.text))?;
        assert!((read - on).abs() <= 0.051, "{what}: {} vs {on}", row.text);
    }

    assert!(marked > 0, "{what}: nothing marked");

    // Coherence is worth reading only where it moves.
    turn_to(&mut d.st, p, TransferView::Coherence)?;
    let low = curve(&scene(&d.st, p), TfPaneKind::Coherence)?
        .iter()
        .map(|q| q.1)
        .fold(1.0, f64::min);
    assert!(low < 0.95, "{what}: coherence never under {low}");

    // Every phase view, then coherence laid over the magnitude.
    for _ in 0..3 {
        cursor_reads_the_curves(&mut d, p, TransferView::Coherence, &what)?;
        d.key("Shift+P");
        // A group delay is received once a pane draws it.
        turn_to(&mut d.st, p, TransferView::Phase)?;
        d.until("the phase view drawn", |s| {
            curve(&scene(s, p), TfPaneKind::Phase).is_ok()
        })?;
    }
    d.send(Msg::Command(ac2_ui::keys::CommandId::CoherencePlacement));
    turn_to(&mut d.st, p, TransferView::Magnitude)?;
    assert!(scene(&d.st, p).coherence_overlay.is_some());
    cursor_reads_the_curves(&mut d, p, TransferView::Magnitude, &what)?;
    a_capture_is_marked_as_it_is_drawn(&cli, &mut d, p, id, &what)
}

/// The curve captured and selected takes the marks: each on the capture's own columns at
/// its own level, and its phase unwrapped without a jump.
fn a_capture_is_marked_as_it_is_drawn(
    cli: &Cli,
    d: &mut Driver,
    p: PaneId,
    meas: MeasId,
    what: &str,
) -> R {
    cli.call(Command::TraceCapture {
        meas,
        name: "kept".into(),
        slot: None,
    })?;
    d.until("the capture", |s| !s.rig.traces.is_empty())?;
    let id = *d.st.rig.traces.keys().next().ok_or("no capture")?;
    let key = TraceKey::Stored(id);
    d.send(Msg::SelectTrace(id));
    d.until("the capture marked", |s| {
        let e = scene(s, p).extremes;
        e.is_some_and(|e| e.key == key && !e.max.is_empty() && !e.min.is_empty())
    })?;
    // Wrapped again after the three phase views: one step to unwrapped.
    d.key("Shift+P");
    let phase = d.st.view_for(p).tf.phase;
    assert!(matches!(phase, PhaseView::Unwrapped { .. }), "{phase:?}");
    let sc = scene(&d.st, p);
    let drawn = sc
        .traces
        .iter()
        .find(|t| t.key == key)
        .ok_or("the capture is not drawn")?;
    let e = sc.extremes.as_ref().ok_or("no extremes")?;
    for row in e.max.iter().chain(&e.min) {
        assert!(
            drawn.magnitude_db.contains(&row.level),
            "{what}: {} is no level of the capture",
            row.text
        );
    }
    assert!(e.comb.is_some() || what.contains("Third"), "{what}: {e:?}");
    let u = &drawn.phase_unwrapped_deg;
    let steps: Vec<f64> = u.windows(2).map(|w| (w[1] - w[0]).abs()).collect();
    let read = steps.iter().filter(|s| s.is_finite()).count();
    assert!(read > 300, "{what}: {read} steps");
    assert!(
        steps.iter().all(|s| s.is_nan() || *s <= 180.0 + 1e-6),
        "{what}: a jump in the unwrapped phase"
    );
    // 0.2 ms and the echo's: the phase has turned well past once by the top.
    let last = u.iter().rev().find(|v| v.is_finite()).ok_or("no phase")?;
    assert!(*last < -360.0, "{what}: unwrapped to {last}");
    Ok(())
}

#[test]
fn a_comb_unsmoothed_reads_the_same_everywhere() -> R {
    comb_reads_the_same_everywhere(None)
}

#[test]
fn a_comb_smoothed_a_third_reads_the_same_everywhere() -> R {
    comb_reads_the_same_everywhere(Some(SmoothingFraction::Third))
}

#[test]
fn a_comb_smoothed_a_sixth_reads_the_same_everywhere() -> R {
    comb_reads_the_same_everywhere(Some(SmoothingFraction::Sixth))
}

#[test]
fn a_comb_smoothed_a_24th_reads_the_same_everywhere() -> R {
    comb_reads_the_same_everywhere(Some(SmoothingFraction::TwentyFourth))
}
