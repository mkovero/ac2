//! A spatial walk's average over positions of known levels: the power average, and the band
//! its positions range over.

use super::harness::{R, scene_texts};
use super::truth_rig::{FS, Rig, cable, drawn_at, now, number, pink};
use ac2_audio::fake::FakePath;
use ac2_proto::model::{
    DepthPolicy, GeneratorSettings, MeasKind, PointState, Signal, TfAveraging, TransferConfig,
    WalkKind, WalkPointSpec,
};
use ac2_proto::units::Seconds;
use ac2_proto::{Command, ReplyBody, WalkCaptureArgs, WalkNewArgs};
use ac2_scene::primitives::Viewport;
use ac2_scene::tf::TfPaneKind;
use ac2_scene::theme::Theme;
use ac2_scene::trace::{DisplayTrace, TraceKey};
use ac2_ui::state::TransferView;
use std::time::Duration;

const SIZE: Viewport = Viewport::new(1600.0, 900.0);
const TOLERANCE_DB: f64 = 0.1;

/// The level at rank `p` of `levels`, sorted, linear between ranks `0 … n − 1`.
fn percentile(levels: &[f64], p: f64) -> f64 {
    let mut v = levels.to_vec();
    v.sort_by(f64::total_cmp);
    let at = p * (v.len() - 1) as f64;
    let i = (at.floor() as usize).min(v.len() - 2);
    v[i] + (at - i as f64) * (v[i + 1] - v[i])
}

/// A mic at every point at once, each hearing its own level and arrival, its delay left for
/// the walk's tracking to find or `typed` right before.
fn walked(levels: &[f64], range: &str, band: (f64, f64), typed: bool) -> R {
    let n = levels.len();
    let mut paths = vec![cable(0, 1.0)];
    for (i, l) in levels.iter().enumerate() {
        paths.push(FakePath {
            delay_frames: 32 + 40 * i as u32,
            ..cable(i as u16 + 1, 10f64.powf(l / 20.0) as f32)
        });
    }
    let mut rig = Rig::new(n as u16 + 1, paths, 1e-6)?;
    let _lease = rig.cli.lease(pink())?;
    let mut meas = Vec::new();
    for i in 0..n {
        let delay = if typed { 40 * i as u32 } else { 0 };
        meas.push(rig.transfer(&format!("Mic {}", i + 1), i as u16 + 1, delay)?);
    }
    rig.cli.call(Command::PlanSave {
        plan: ac2_proto::samples::plan(),
    })?;
    let points = (0..n)
        .map(|i| WalkPointSpec {
            label: format!("P{}", i + 1),
            at: [4.0 + 1.5 * i as f64, 12.0, 1.2],
        })
        .collect();
    let ReplyBody::Walk(w) = rig.cli.call(Command::WalkNew(WalkNewArgs {
        name: "Mains".into(),
        plan: "Hall".into(),
        kind: WalkKind::LiveTransfer,
        meas,
        points,
    }))?
    else {
        return Err("no walk".into());
    };
    rig.wait(Duration::from_millis(5000));
    let r = rig
        .cli
        .call(Command::WalkCapture(WalkCaptureArgs { walk: w.id }))?;
    let ReplyBody::Walk(w) = r else {
        return Err("no walk".into());
    };
    let average = w.average.ok_or("no average")?;
    rig.d.until("the average", |s| s.meas(average).is_some())?;
    let pane = rig.show(average);
    let view = rig.d.st.layout.view_mut(pane).ok_or("no pane")?;
    view.modes.transfer = TransferView::Magnitude;
    rig.wait(Duration::from_millis(1500));

    let power = levels.iter().map(|l| 10f64.powf(l / 10.0)).sum::<f64>() / n as f64;
    let want = 10.0 * power.log10();
    for hz in [200.0, 1000.0, 5000.0, FS / 4.0] {
        rig.d.st.view.cursor_hz = Some(hz);
        let s = ac2_ui::scenes::transfer(&rig.d.st, pane, &Theme::dark(), SIZE, now());
        let c = s.cursor.as_ref().ok_or("no cursor")?;
        let row = c.rows.first().ok_or("no row")?;
        let is = number(&row.magnitude).ok_or("no level")?;
        assert!(
            (is - want).abs() <= TOLERANCE_DB,
            "{hz} Hz: {} reads {}, the positions average {want:.2}",
            row.name,
            row.magnitude
        );
        let m = s.panes.iter().find(|p| p.kind == TfPaneKind::Magnitude);
        let y = m.ok_or("no magnitude")?.y_axis.mapping;
        let x = s.x_axis.mapping.to_px(c.freq_hz);
        let (_, bands) = drawn_at(&s.scene, &y, x);
        let [(lo, hi)] = bands.as_slice() else {
            return Err(format!("{hz} Hz: one band: {bands:?}").into());
        };
        assert!(
            (lo - band.0).abs() <= TOLERANCE_DB && (hi - band.1).abs() <= TOLERANCE_DB,
            "{hz} Hz: band {lo:.2} … {hi:.2}, the positions {band:?}"
        );
        let texts = scene_texts(&s.scene);
        let legend = s.legend.iter().any(|l| l.tags.iter().any(|t| t == range));
        assert!(legend, "no {range} in {texts:?}");
    }
    Ok(())
}

#[test]
fn slow_a_walk_of_four_reads_its_power_average_and_whole_range() -> R {
    let levels = [0.0, -3.0, -9.0, -14.0];
    walked(&levels, "range of 4 positions", (-14.0, 0.0), false)
}

/// From six positions on the band leaves out the stray seats: the 10th to the 90th
/// percentile.
#[test]
fn slow_a_walk_of_seven_reads_its_percentiles() -> R {
    let levels = [0.0, -2.0, -3.0, -5.0, -6.0, -8.0, -20.0];
    let band = (percentile(&levels, 0.1), percentile(&levels, 0.9));
    walked(&levels, "10–90 % of 7 positions", band, false)
}

/// A delay typed right before the walk is the arrival, not an offset added to it: doubled, it
/// would leave the highs low.
#[test]
fn slow_a_walk_with_typed_delays_reads_the_same() -> R {
    let levels = [0.0, -3.0, -9.0, -14.0];
    walked(&levels, "range of 4 positions", (-14.0, 0.0), true)
}

/// One position of a walk with one mic: what the sound goes through on its way there.
struct Place {
    /// Gain of the direct sound.
    gain: f64,
    /// A second arrival one sample later, re the direct sound: a slow fall towards the top.
    tilt: f64,
    /// Samples later than the reference.
    late: u32,
}

/// The places in walking order: near, far, nearer again, farthest.
const PLACES: [Place; 4] = [
    Place {
        gain: 1.0,
        tilt: 0.3,
        late: 240,
    },
    Place {
        gain: 0.5,
        tilt: 0.0,
        late: 1500,
    },
    Place {
        gain: 0.7,
        tilt: 0.5,
        late: 90,
    },
    Place {
        gain: 0.25,
        tilt: 0.2,
        late: 2900,
    },
];

impl Place {
    /// `|H|²` at `hz`: `g²·|1 + a·e^{−jω}|²`.
    fn power(&self, hz: f64) -> f64 {
        let w = std::f64::consts::TAU * hz / FS;
        self.gain * self.gain * (1.0 + self.tilt * self.tilt + 2.0 * self.tilt * w.cos())
    }
}

/// White noise at −20 dBFS RMS of a full-scale sine, played by the speaker as heard at
/// place `k`.
fn at_place(k: usize) -> GeneratorSettings {
    GeneratorSettings {
        signal: Signal::White,
        outputs: vec![k as u16],
        ..pink()
    }
}

fn wall() -> u64 {
    now().wall.0
}

/// One mic carried from place to place, captured at each. A place is an output of the device,
/// wired to the reference and to the mic: playing on another is standing somewhere else.
/// Every place's own curve is its path's `|H|`, its delay its path's, its coherence what the
/// noise at the mic leaves; the average is the power mean, the band their lowest and highest;
/// the capture's time is when it was taken and its position the point it was taken at.
fn one_mic(noise_rms: f64) -> R {
    let mut paths = Vec::new();
    for (k, p) in PLACES.iter().enumerate() {
        let k = k as u16;
        paths.push(FakePath::loopback(k, 0, 32));
        paths.push(FakePath {
            fir: vec![p.gain as f32, (p.gain * p.tilt) as f32],
            // The paths into an input each add noise, whichever of them sounds.
            noise_rms: if k == 0 { noise_rms as f32 } else { 0.0 },
            ..FakePath::loopback(k, 1, 32 + p.late)
        });
    }
    let mut rig = Rig::wired(2, PLACES.len() as u16, paths, 1e-6)?;
    let config = TransferConfig {
        averaging: TfAveraging::Fifo { blocks: 32 },
        depth: DepthPolicy::FastLf {
            max_settle_s: Seconds(1.0),
        },
        ..TransferConfig::with_inputs(0, 1)
    };
    let meas = rig.measure("Mic", MeasKind::Transfer { config }, true)?;
    let plan = ac2_proto::samples::plan();
    rig.cli.call(Command::PlanSave { plan })?;
    let spec = |k: usize| WalkPointSpec {
        label: format!("P{}", k + 1),
        at: [4.0 + 1.5 * k as f64, 12.0 + k as f64, 1.2],
    };
    let ReplyBody::Walk(mut w) = rig.cli.call(Command::WalkNew(WalkNewArgs {
        name: "Mains".into(),
        plan: "Hall".into(),
        kind: WalkKind::LiveTransfer,
        meas: vec![meas],
        points: (0..PLACES.len()).map(spec).collect(),
    }))?
    else {
        return Err("no walk".into());
    };
    let mut taken = Vec::new();
    for k in 0..PLACES.len() {
        assert_eq!(w.step, Some(k as u16));
        let _lease = rig.cli.lease(at_place(k))?;
        rig.wait(Duration::from_millis(7000));
        let from = wall();
        let r = rig
            .cli
            .call(Command::WalkCapture(WalkCaptureArgs { walk: w.id }))?;
        taken.push((from, wall()));
        let ReplyBody::Walk(next) = r else {
            return Err("no walk".into());
        };
        w = next;
    }
    let average = w.average.ok_or("no average")?;
    rig.d.until("the average", |s| s.meas(average).is_some())?;
    rig.d.until("the captures", |s| s.rig.traces.len() == 4)?;
    let mic_pane = rig.show(meas);
    let average_pane = rig.show(average);
    for p in [mic_pane, average_pane] {
        let v = rig.d.st.layout.view_mut(p).ok_or("no pane")?;
        v.modes.transfer = TransferView::Magnitude;
    }
    rig.wait(Duration::from_millis(1500));

    let traces = w.captured_traces();
    for (k, id) in traces.iter().enumerate() {
        let row = rig.d.st.trace_list();
        let t = row.iter().find(|t| t.id == *id).ok_or("not listed")?;
        let label = format!("P{}", k + 1);
        // The point's own time and the trace's.
        let PointState::Captured { context, .. } = &w.points[k].state else {
            return Err("not captured".into());
        };
        let (from, to) = taken[k];
        for at in [context.at.0, t.created_at.0] {
            assert!((from..=to).contains(&at), "{label}: {at} in {from} … {to}");
        }
        let p = t.position.as_ref().ok_or("no position")?;
        assert_eq!((&p.label, p.at), (&label, spec(k).at));
        assert_eq!(t.edit.name, format!("{label} · Mic"));
        assert!(!t.captured_unsettled, "{label} unsettled");
        let late = t.delay.0 * FS;
        let want = f64::from(PLACES[k].late);
        // A tilt's second arrival draws the found peak towards it by less than a sample.
        assert!(
            (late - want).abs() < 1.0,
            "{label}: {late} late, not {want}"
        );
    }

    // At a coherence of a half one column of 32 blocks scatters by over a decibel: the levels
    // are read without the noise, the coherence with it.
    let quiet = [250.0, 1000.0, 4000.0, 9000.0, 15000.0];
    let levels: &[f64] = if noise_rms == 0.0 { &quiet } else { &[] };
    for &hz in levels {
        rig.d.st.view.cursor_hz = Some(hz);
        let s = ac2_ui::scenes::transfer(&rig.d.st, mic_pane, &Theme::dark(), SIZE, now());
        let c = s.cursor.as_ref().ok_or("no cursor")?;
        let powers: Vec<f64> = PLACES.iter().map(|p| p.power(c.freq_hz)).collect();
        for (k, id) in traces.iter().enumerate() {
            let row = c.rows.iter().find(|r| r.key == TraceKey::Stored(*id));
            let row = row.ok_or_else(|| format!("P{}: no row in {:?}", k + 1, c.rows))?;
            let is = number(&row.magnitude).ok_or("no level")?;
            let want = 10.0 * powers[k].log10();
            assert!(
                (is - want).abs() <= TOLERANCE_DB,
                "{hz} Hz: {} reads {}, its path {want:.2}",
                row.name,
                row.magnitude
            );
        }
        let s = ac2_ui::scenes::transfer(&rig.d.st, average_pane, &Theme::dark(), SIZE, now());
        let c = s.cursor.as_ref().ok_or("no cursor")?;
        let row = c.rows.first().ok_or("no row")?;
        let is = number(&row.magnitude).ok_or("no level")?;
        let want = 10.0 * (powers.iter().sum::<f64>() / powers.len() as f64).log10();
        assert!(
            (is - want).abs() <= TOLERANCE_DB,
            "{hz} Hz: {} reads {}, the places average {want:.2}",
            row.name,
            row.magnitude
        );
        let m = s.panes.iter().find(|p| p.kind == TfPaneKind::Magnitude);
        let y = m.ok_or("no magnitude")?.y_axis.mapping;
        let (_, bands) = drawn_at(&s.scene, &y, s.x_axis.mapping.to_px(c.freq_hz));
        let [(lo, hi)] = bands.as_slice() else {
            return Err(format!("{hz} Hz: one band: {bands:?}").into());
        };
        let db = |p: f64| 10.0 * p.log10();
        let least = db(powers.iter().copied().fold(f64::INFINITY, f64::min));
        let most = db(powers.iter().copied().fold(0.0, f64::max));
        assert!(
            (lo - least).abs() <= TOLERANCE_DB && (hi - most).abs() <= TOLERANCE_DB,
            "{hz} Hz: band {lo:.2} … {hi:.2}, the places {least:.2} … {most:.2}"
        );
    }

    // White noise of 10^(−20/10)/2 mean square played, `noise_rms²` more at the mic:
    // γ² = |H|²·P / (|H|²·P + N), the mean over the columns of an octave and a half.
    let played = 10f64.powf(-20.0 / 10.0) / 2.0;
    let gamma2 = |p: &Place, hz: f64| {
        let s = p.power(hz) * played;
        s / (s + noise_rms * noise_rms)
    };
    let columns = |t: &DisplayTrace| -> Vec<(f64, f64)> {
        let c = t.freqs.iter().zip(&t.coherence);
        c.map(|(f, c)| (*f, *c))
            .filter(|(f, c)| (4000.0..12000.0).contains(f) && c.is_finite())
            .collect()
    };
    let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
    let s = ac2_ui::scenes::transfer(&rig.d.st, mic_pane, &Theme::dark(), SIZE, now());
    let a = ac2_ui::scenes::transfer(&rig.d.st, average_pane, &Theme::dark(), SIZE, now());
    let mut want_all = Vec::new();
    // At a half, 32 blocks scatter a column by 0.09, the mean over the columns by 0.01, and
    // read it up to 0.02 high.
    const SCATTER: f64 = 0.05;
    for (k, id) in traces.iter().enumerate() {
        let t = s.traces.iter().find(|t| t.key == TraceKey::Stored(*id));
        let c = columns(t.ok_or("not drawn")?);
        assert!(c.len() > 50, "{} columns", c.len());
        let is = mean(&c.iter().map(|c| c.1).collect::<Vec<_>>());
        let want = mean(
            &c.iter()
                .map(|c| gamma2(&PLACES[k], c.0))
                .collect::<Vec<_>>(),
        );
        eprintln!("P{}: coherence {is:.3}, its noise leaves {want:.3}", k + 1);
        assert!(
            (is - want).abs() < SCATTER,
            "P{}: {is:.3}, {want:.3}",
            k + 1
        );
        want_all.push(want);
    }
    let c = columns(a.traces.first().ok_or("no average drawn")?);
    let is = mean(&c.iter().map(|c| c.1).collect::<Vec<_>>());
    let want = mean(&want_all);
    eprintln!("average: coherence {is:.3}, the places' mean {want:.3}");
    assert!((is - want).abs() < SCATTER, "average: {is:.3}, {want:.3}");
    Ok(())
}

#[test]
fn slow_one_mic_carried_from_place_to_place_reads_each_place_and_their_average() -> R {
    one_mic(0.0)
}

/// Noise at the mic as loud as a place's own sound: the coherence falls with distance.
#[test]
fn slow_one_mic_in_noise_shows_the_coherence_each_place_has() -> R {
    one_mic(0.02)
}
