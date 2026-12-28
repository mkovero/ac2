//! Display truth of the transfer pane's impulse response (`docs/design/display-truth.md`):
//! a path of two known arrivals measured through the real daemon and drawn linear, in dB and
//! as an energy-time curve, every element that names a value of it — the cursor plate, the
//! mark, the arrivals listed and marked, the origin, the legend — read against the curve as
//! drawn, and the curve against the path's own taps.
//!
//! The rig: one output wired straight to the reference, and through two paths of a direct
//! sound and one echo to a measurement input each. The first path's direct sound is
//! inverted, so its peak is where nothing but the magnitude finds it.

use super::harness::{Cli, Driver, NAME, R};
use super::truth_spectrum::number_after;
use ac2_e2e::{Setup, SimDaemon, sim_daemon_with};
use ac2_proto::model::layout::EntryRef;
use ac2_proto::model::{
    GeneratorSettings, MeasConfig, MeasKind, MeasScope, PeakMode, Signal, TransferConfig,
};
use ac2_proto::units::{Dbfs, MeasId, Seconds};
use ac2_proto::{Command, DelaySetArgs};
use ac2_scene::axis::Range;
use ac2_scene::ir::IrScene;
use ac2_scene::primitives::Viewport;
use ac2_scene::theme::Theme;
use ac2_scene::view::{IrAxes, IrMode};
use ac2_ui::state::{AppState, PaneId, PaneKind, TransferView};
use std::sync::Arc;
use std::time::{Duration, Instant};

const SIZE: Viewport = Viewport::new(1600.0, 900.0);
/// Samples per millisecond.
const FS_MS: f64 = 48.0;
/// Speed of sound at the pane's 20 °C, m/s: 331.3·√(293.15 / 273.15).
const SOUND: f64 = 343.21;
/// Half of a readout's last place: a time (0.01 ms) and a level (0.1 dB), and an f32 pixel's.
const MS: f64 = 0.0051;
const DB: f64 = 0.051;

/// A path: its direct sound after `delay` samples, its echo `later` after that.
struct Path {
    delay: u32,
    direct: f64,
    later: u32,
    echo: f64,
}

/// The measured path: 2 ms to an inverted direct sound, its echo 3 ms later the right way up.
const NEAR: Path = Path {
    delay: 96,
    direct: -0.5,
    later: 144,
    echo: 0.2,
};
/// The path compared with it: half a millisecond more to a direct sound 6 dB lower.
const FAR: Path = Path {
    delay: 120,
    direct: 0.25,
    later: 72,
    echo: -0.1,
};

fn db(ratio: f64) -> f64 {
    20.0 * ratio.abs().log10()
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
    let taps = |p: &Path| {
        let mut fir = vec![0.0; p.later as usize + 1];
        fir[0] = p.direct as f32;
        fir[p.later as usize] = p.echo as f32;
        fir
    };
    let b = ac2_audio::FakeBackend::new(FakeConfig {
        drive: FakeDrive::Thread(Pace::Realtime),
        inputs: 3,
        outputs: 1,
        paths: vec![
            path(0, 0, vec![1.0], 0.0),
            path(1, NEAR.delay, taps(&NEAR), 1e-5),
            path(2, FAR.delay, taps(&FAR), 1e-5),
        ],
        ..FakeConfig::default()
    })?;
    Ok(Arc::new(b))
}

fn scene(d: &Driver, p: PaneId) -> IrScene {
    let now = ac2_ui::scenes::Now {
        instant: Instant::now(),
        wall: ac2_proto::units::WallNs(0),
    };
    ac2_ui::scenes::ir(&d.st, p, &d.keys, &Theme::dark(), SIZE, now)
}

/// The curves drawn, as `(ms, value)` read back through the axes, the lead (drawn over the
/// others) last.
pub(super) fn curves(sc: &IrScene) -> Vec<Vec<(f64, f64)>> {
    sc.scene
        .layers
        .iter()
        .flat_map(|l| &l.polylines)
        .filter(|l| l.clip == Some(sc.plot) && l.points.len() > 1000)
        .map(|l| {
            l.points
                .iter()
                .map(|p| {
                    (
                        sc.x_axis.mapping.from_px(p[0]),
                        sc.y_axis.mapping.from_px(p[1]),
                    )
                })
                .collect()
        })
        .collect()
}

/// The point of `curve` at `t` ms: a sample's, so within a fraction of one.
pub(super) fn at(curve: &[(f64, f64)], t: f64) -> R<f64> {
    let p = curve
        .iter()
        .min_by(|a, b| (a.0 - t).abs().total_cmp(&(b.0 - t).abs()))
        .ok_or("no curve")?;
    if (p.0 - t).abs() > 0.2 / FS_MS {
        return Err(format!("no point at {t} ms, the nearest at {}", p.0).into());
    }
    Ok(p.1)
}

fn axes(d: &mut Driver, p: PaneId) -> R<&mut IrAxes> {
    Ok(&mut d.st.layout.view_mut(p).ok_or("no pane")?.modes.ir)
}

fn turn_to(d: &mut Driver, p: PaneId, mode: IrMode) -> R {
    d.st.layout.view_mut(p).ok_or("no pane")?.modes.transfer = TransferView::Ir(mode);
    Ok(())
}

/// How far `mode`'s cursor text may be from the drawn value `v`.
fn read_tol(mode: IrMode, v: f64) -> f64 {
    match mode {
        // Three significant digits, and the pixel's rounding on a ±0.55 axis.
        IrMode::Linear => 0.0051 * v.abs() + 2e-6,
        IrMode::Log | IrMode::Etc => DB,
    }
}

/// The cursor plate of `sc`, asked at `t` ms, reads the lead's curve as drawn at the nearest
/// sample; where the curve runs along the axis' floor, that floor and nothing under it.
pub(super) fn cursor_reads(sc: &IrScene, mode: IrMode, t: f64) -> R {
    let c = sc.cursor.as_ref().ok_or("no cursor")?;
    assert!(
        (c.t_ms - t).abs() <= 0.5 / FS_MS + 1e-6,
        "{} at {t}",
        c.t_ms
    );
    let time = number_after(&c.time, "").ok_or("no time")?;
    assert!((time - c.t_ms).abs() <= MS, "{} at {}", c.time, c.t_ms);
    let drawn = at(curves(sc).last().ok_or("no curve")?, c.t_ms)?;
    let floor = sc.y_axis.mapping.range.lo;
    let on_floor = mode != IrMode::Linear && drawn <= floor + 0.01;
    // A sample under what a frame resolves of its peak (16 bits, −90 dB) is zero, which has
    // no level in dB; the curve runs along the axis' floor there.
    if on_floor && c.value == ac2_scene::format::NO_VALUE {
        return Ok(());
    }
    let unit = if mode == IrMode::Linear { " FS" } else { " dB" };
    assert!(c.value.ends_with(unit), "{mode:?}: {}", c.value);
    let read = number_after(c.value.trim_start_matches("< "), "").ok_or("no value")?;
    if on_floor {
        assert!((read - floor).abs() <= DB, "{mode:?}, {t} ms: {}", c.value);
    } else {
        assert!(
            (read - drawn).abs() <= read_tol(mode, drawn),
            "{mode:?}, {t} ms: {} drawn {drawn}",
            c.value
        );
    }
    Ok(())
}

/// The lead's cursor and mark, listed arrivals and their marks, against its curve in `mode`,
/// whose direct sound (`gain`) is at `direct` ms and echo at `echo` ms.
fn everything_reads_the_curve(d: &mut Driver, p: PaneId, mode: IrMode, at_ms: [f64; 2]) -> R {
    let [direct, echo] = at_ms;
    // On the arrivals, on their neighbours, where nothing arrives, and between samples.
    for t in [
        direct,
        echo,
        direct + 1.0 / FS_MS,
        echo - 1.0 / FS_MS,
        direct + 7.3 / FS_MS,
        echo + 0.7,
        direct - 0.6,
    ] {
        axes(d, p)?.cursor_ms = Some(t);
        let sc = scene(d, p);
        cursor_reads(&sc, mode, t)?;
    }

    // The echo against the mark on the direct sound: later, further, and lower.
    let a = axes(d, p)?;
    (a.cursor_ms, a.cursor_mark_ms) = (Some(echo), Some(direct));
    let sc = scene(d, p);
    let lead = curves(&sc).pop().ok_or("no curve")?;
    let m = sc.mark.as_ref().ok_or("no mark")?;
    let level = match mode {
        // The linear view's curve has a sign, its mark speaks of loudness.
        IrMode::Linear => db(at(&lead, echo)? / at(&lead, direct)?),
        _ => at(&lead, echo)? - at(&lead, direct)?,
    };
    let said = m.lines.join("\n");
    let parts: Vec<&str> = m.lines[1].split(" · ").collect();
    let read = |i: usize, after: &str| {
        parts
            .get(i)
            .and_then(|p| number_after(p, after))
            .ok_or(format!("mark {said}"))
    };
    let mark = number_after(&m.lines[0], "mark").ok_or("no mark time")?;
    assert!((mark - direct).abs() <= MS, "{said}");
    assert!((read(0, "Δ")? - (echo - direct)).abs() <= MS, "{said}");
    let path = (echo - direct) / 1000.0 * SOUND;
    assert!((read(1, "")? - path).abs() <= 0.0051, "{said}: {path} m");
    assert!((read(2, "")? - level).abs() <= DB, "{said}: {level} dB");
    axes(d, p)?.cursor_mark_ms = None;

    // The two arrivals lead the list, loudest first, each marked on its point of the curve.
    assert!(sc.peaks.len() >= 2, "{mode:?}: {:?}", sc.peaks);
    let list = sc.peaks_list.as_deref().ok_or("no list")?;
    let top = at(&lead, direct)?;
    for (row, t) in sc.peaks.iter().zip([direct, echo]) {
        assert!(
            (row.t_ms - t).abs() <= 0.5 / FS_MS,
            "{mode:?}: {}",
            row.text
        );
        assert!(list.contains(&row.text), "{list}");
        let mut cells = row.text.split("  ").skip(1);
        let mut cell = || cells.next().and_then(|c| number_after(c, ""));
        let (time, level) = cell().zip(cell()).ok_or(format!("row {}", row.text))?;
        assert!(
            (time - t).abs() <= 0.5 / FS_MS + MS,
            "{mode:?}: {}",
            row.text
        );
        let v = at(&lead, t)?;
        let drawn = match mode {
            IrMode::Linear => db(v / top),
            _ => v,
        };
        assert!(
            (level - drawn).abs() <= DB,
            "{mode:?}: {} drawn {drawn}",
            row.text
        );
        let m = row.mark.ok_or(format!("{mode:?}: {} unmarked", row.text))?;
        let (x, y) = (sc.x_axis.mapping.to_px(t), sc.y_axis.mapping.to_px(v));
        assert!(
            (m.x + m.w / 2.0 - x).abs() <= 0.1 && y >= m.y - 0.5 && y <= m.bottom() + 0.5,
            "{mode:?}: {} marked {m:?}, the curve at {x}, {y}",
            row.text
        );
    }
    Ok(())
}

/// The value `mode` draws for amplitude `v` where the lead's peak is `peak`.
fn shown(mode: IrMode, v: f64, peak: f64) -> f64 {
    match mode {
        IrMode::Linear => v,
        IrMode::Log | IrMode::Etc => db(v / peak),
    }
}

/// How far a drawn arrival may be from its tap: 2 % (0.17 dB), what the random stimulus
/// leaves of one sample's estimate after its averages, and in the energy-time curve what
/// the envelopes of the other arrival add there (2/π·n of it, 0.2 dB at the most).
fn truth_tol(mode: IrMode) -> f64 {
    match mode {
        IrMode::Linear => 0.01,
        IrMode::Log => 0.2,
        IrMode::Etc => 0.3,
    }
}

const MODES: [IrMode; 3] = [IrMode::Linear, IrMode::Log, IrMode::Etc];

fn transfer(cli: &Cli, name: &str, input: u16) -> R {
    cli.call(Command::MeasCreate {
        config: MeasConfig {
            scope: MeasScope::Session,
            name: name.into(),
            kind: MeasKind::Transfer {
                config: TransferConfig {
                    peak: PeakMode::Track,
                    ..TransferConfig::with_inputs(0, input)
                },
            },
            stimulus: None,
        },
    })?;
    Ok(())
}

fn set_delay(cli: &Cli, meas: MeasId, frames: u32) -> R {
    cli.call(Command::DelaySet(DelaySetArgs {
        meas,
        delay: Seconds(f64::from(frames) / FS_MS / 1000.0),
    }))?;
    Ok(())
}

#[test]
fn slow_two_arrivals_read_the_same_everywhere() -> R {
    let dev = device()?;
    let daemon: SimDaemon = sim_daemon_with(Setup::Empty, |c| c.backends = vec![Arc::clone(&dev)])?;
    let cli = Cli::connect(daemon.endpoints())?;
    let mut stream = ac2_ui::sim::demo_stream();
    stream.loopback = None;
    stream.input_channels = vec![0, 1, 2];
    cli.call(Command::StreamOpen { config: stream })?;
    transfer(&cli, "near", 1)?;
    transfer(&cli, "far", 2)?;
    let mut d = Driver::connect(daemon.client_config(NAME), &daemon.describe())?;
    d.synced()?;
    d.until("the transfers", |s| s.measurements().len() == 2)?;
    let id = |s: &AppState, n: &str| {
        s.measurements()
            .iter()
            .find(|m| m.config.name == n)
            .map(|m| m.id)
    };
    let near = id(&d.st, "near").ok_or("near")?;
    let far = id(&d.st, "far").ok_or("far")?;
    set_delay(&cli, near, NEAR.delay)?;
    set_delay(&cli, far, FAR.delay)?;
    let _lease = cli.lease(GeneratorSettings {
        signal: Signal::Pink,
        level: Dbfs(-20.0),
        band: None,
        outputs: vec![0],
    })?;
    cli.call(Command::MeasStart { meas: near })?;
    cli.call(Command::MeasStart { meas: far })?;
    let p = d.st.layout.focus;
    d.drop_meas(p, near);
    turn_to(&mut d, p, IrMode::Linear)?;

    // The inserted delay on the direct sound, then a millisecond short of it: the picture
    // moves by what the origin says, and nothing else of it does.
    for inserted in [NEAR.delay, NEAR.delay - 48] {
        set_delay(&cli, near, inserted)?;
        let direct = f64::from(NEAR.delay - inserted) / FS_MS;
        let echo = direct + f64::from(NEAR.later) / FS_MS;
        let deadline = Instant::now() + Duration::from_secs(20);
        turn_to(&mut d, p, IrMode::Linear)?;
        loop {
            d.pump();
            let sc = scene(&d, p);
            let drawn = curves(&sc).pop().and_then(|c| at(&c, direct).ok());
            if drawn.is_some_and(|v| (v - NEAR.direct).abs() < 0.05) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "no arrival at {direct} ms: {drawn:?}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(1000));
        d.pump();
        // The whole response, then the arrivals close up on a level axis 90 dB deep.
        for (zoom, level) in [
            (None, IrAxes::DEFAULT_LEVEL_DB),
            (Some(Range::new(-1.0, 6.0)), Range::new(-90.0, 3.0)),
        ] {
            for mode in MODES {
                turn_to(&mut d, p, mode)?;
                let a = axes(&mut d, p)?;
                (a.time_ms, a.level_db) = (zoom, level);
                let sc = scene(&d, p);
                let title = match mode {
                    IrMode::Linear => "Amplitude (FS)",
                    IrMode::Log => "dB re peak",
                    IrMode::Etc => "ETC dB re peak",
                };
                assert_eq!(sc.title, title);
                let ms = f64::from(inserted) / FS_MS;
                let origin = number_after(&sc.origin, "inserted delay").ok_or("no origin")?;
                let path = number_after(&sc.origin, "ms · ").ok_or("no path")?;
                assert!((origin - ms).abs() <= MS, "{}", sc.origin);
                assert!(
                    (path - ms / 1000.0 * SOUND).abs() <= 0.0051,
                    "{}",
                    sc.origin
                );
                let lead = curves(&sc).pop().ok_or("no curve")?;
                let peak = NEAR.direct;
                for (t, gain) in [(direct, NEAR.direct), (echo, NEAR.echo)] {
                    let (is, want) = (at(&lead, t)?, shown(mode, gain, peak));
                    assert!(
                        (is - want).abs() <= truth_tol(mode),
                        "{mode:?}, inserted {ms} ms: {t} ms drawn {is}, the path {want}"
                    );
                }
                // Between the arrivals the path is silent: no third one is drawn.
                let between = (direct + 1.0, echo - 1.0);
                let loudest = lead
                    .iter()
                    .filter(|q| q.0 > between.0 && q.0 < between.1)
                    .map(|q| {
                        if mode == IrMode::Linear {
                            db(q.1 / peak)
                        } else {
                            q.1
                        }
                    })
                    .fold(f64::NEG_INFINITY, f64::max);
                assert!(
                    loudest < -30.0,
                    "{mode:?}: {loudest} dB between the arrivals"
                );
                everything_reads_the_curve(&mut d, p, mode, [direct, echo])?;
            }
        }
    }

    // The far path captured and compared into the pane: later by the difference of the two
    // inserted delays, and in dB re the pane's own peak.
    set_delay(&cli, near, NEAR.delay)?;
    cli.call(Command::TraceCapture {
        meas: far,
        name: "kept".into(),
        slot: None,
    })?;
    d.until("the capture's IR", |s| {
        s.rig.traces.values().any(|(t, _)| t.ir.is_some())
    })?;
    let kept = *d.st.rig.traces.keys().next().ok_or("no trace")?;
    crate::common::draw_in(
        &mut d.st,
        PaneKind::Transfer,
        &[EntryRef::Trace { trace: kept }],
    );
    std::thread::sleep(Duration::from_millis(1200));
    d.pump();
    let later = f64::from(FAR.delay - NEAR.delay) / FS_MS;
    for mode in MODES {
        turn_to(&mut d, p, mode)?;
        let sc = scene(&d, p);
        let row = sc
            .legend
            .iter()
            .find(|e| e.name == "kept")
            .ok_or("no legend row")?;
        let dt = number_after(&row.text, "Δt").ok_or(format!("legend {}", row.text))?;
        assert!((dt - later).abs() <= MS, "{}", row.text);
        let both = curves(&sc);
        assert_eq!(both.len(), 2, "{mode:?}");
        let own = f64::from(FAR.later) / FS_MS;
        for (t, gain) in [(0.0, FAR.direct), (own, FAR.echo)] {
            let want = shown(mode, gain, NEAR.direct);
            let is = at(&both[0], later + t)?;
            assert!(
                (is - want).abs() <= truth_tol(mode),
                "{mode:?}: compared, {t} ms after its direct sound drawn {is}, its path {want}"
            );
        }
        // The plates stay the pane's own measurement's.
        let echo = f64::from(NEAR.later) / FS_MS;
        everything_reads_the_curve(&mut d, p, mode, [0.0, echo])?;
    }
    Ok(())
}

/// Arrivals 10, 20 and 50 ms after the inserted delay, each 8 dB under the direct sound,
/// drawn at the path's level at `rate`: the analysis window sees less of a late arrival than
/// of the direct sound, and what it misses must not show.
fn late_arrivals_read_their_level(rate: u32) -> R {
    use ac2_audio::fake::{FakeConfig, FakeDrive, FakePath, Pace};
    const DIRECT: f64 = 0.5;
    const ECHO: f64 = 0.2;
    const LATER_MS: [u32; 3] = [10, 20, 50];
    let per_ms = rate / 1000;
    let inserted = 2 * per_ms;
    // Paths into one input add: one tap each, as a filter this long would be all zeros.
    let path = |input, delay_frames, gain: f64| FakePath {
        output: 0,
        input,
        delay_frames,
        fir: vec![gain as f32],
        noise_rms: 1e-5,
        nonlinearity: Vec::new(),
        reverb: None,
        compressor: None,
    };
    let mut paths = vec![path(0, 0, 1.0), path(1, inserted, DIRECT)];
    paths.extend(LATER_MS.map(|ms| path(1, inserted + ms * per_ms, ECHO)));
    let dev: Arc<dyn ac2_audio::Backend> = Arc::new(ac2_audio::FakeBackend::new(FakeConfig {
        sample_rate: rate,
        drive: FakeDrive::Thread(Pace::Realtime),
        inputs: 2,
        outputs: 1,
        paths,
        ..FakeConfig::default()
    })?);
    let daemon: SimDaemon = sim_daemon_with(Setup::Empty, |c| c.backends = vec![Arc::clone(&dev)])?;
    let cli = Cli::connect(daemon.endpoints())?;
    let mut stream = ac2_ui::sim::demo_stream();
    stream.loopback = None;
    stream.input_channels = vec![0, 1];
    cli.call(Command::StreamOpen { config: stream })?;
    transfer(&cli, "late", 1)?;
    let mut d = Driver::connect(daemon.client_config(NAME), &daemon.describe())?;
    d.synced()?;
    d.until("the transfer", |s| s.measurements().len() == 1)?;
    let m = d.st.measurements()[0].id;
    set_delay(&cli, m, 96)?;
    let _lease = cli.lease(GeneratorSettings {
        signal: Signal::Pink,
        level: Dbfs(-20.0),
        band: None,
        outputs: vec![0],
    })?;
    cli.call(Command::MeasStart { meas: m })?;
    let p = d.st.layout.focus;
    d.drop_meas(p, m);
    turn_to(&mut d, p, IrMode::Linear)?;
    let end = Instant::now() + Duration::from_secs(4);
    while Instant::now() < end {
        d.pump();
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut wrong = Vec::new();
    for mode in MODES {
        turn_to(&mut d, p, mode)?;
        let sc = scene(&d, p);
        let c = curves(&sc).pop().ok_or("no curve")?;
        let level = |v: f64| if mode == IrMode::Linear { db(v) } else { v };
        let direct = level(at(&c, 0.0)?);
        for ms in LATER_MS {
            match at(&c, f64::from(ms)) {
                Ok(v) => {
                    let off = level(v) - direct - db(ECHO / DIRECT);
                    if off.abs() > 0.3 {
                        wrong.push(format!("{mode:?}: {ms} ms {off:+.2} dB"));
                    }
                }
                Err(e) => wrong.push(format!("{mode:?}: {e}")),
            }
        }
        let (lo, hi) = (c[0].0, c[c.len() - 1].0);
        if (lo + 42.7).abs() > 0.1 || (hi - 85.3).abs() > 0.1 {
            wrong.push(format!("{mode:?}: drawn from {lo:.1} to {hi:.1} ms"));
        }
    }
    assert!(wrong.is_empty(), "{rate} Hz: {wrong:#?}");
    Ok(())
}

#[test]
fn slow_late_arrivals_read_their_level_at_48k() -> R {
    late_arrivals_read_their_level(48_000)
}

#[test]
fn slow_late_arrivals_read_their_level_at_96k() -> R {
    late_arrivals_read_their_level(96_000)
}
