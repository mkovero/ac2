//! A simulated room over a measured one: a box with a speaker and a mic at known places, its
//! reflections worked out by hand from the mirror images of the speaker, and the marks the
//! simulation puts on the impulse response of a sweep captured at that mic.

use super::harness::R;
use super::truth_ir::{at, curves};
use super::truth_rig::{FS, Rig, cable, now};
use ac2_audio::fake::FakePath;
use ac2_proto::model::{
    EssSpec, LfHarmonics, Marker, MarkerKind, MeasKind, PlanSpec, Resolution, SimReceivers,
    SimRequest, SimSettings, SimStatus, Surface, SurfaceTag, SweepConfig, WalkKind, WalkPointSpec,
    ZoneSpec,
};
use ac2_proto::units::{Dbfs, Hz, Seconds};
use ac2_proto::{Command, ReplyBody, SimRunArgs, SweepRunArgs, WalkNewArgs};
use ac2_scene::axis::Range;
use ac2_scene::ir::IrScene;
use ac2_scene::primitives::Viewport;
use ac2_scene::theme::Theme;
use ac2_scene::view::{IrMode, SweepMode};
use ac2_ui::scenes::SweepPane;
use ac2_ui::state::{PaneId, PaneKind};

const SIZE: Viewport = Viewport::new(1600.0, 900.0);
/// The box, metres.
const ROOM: [f64; 3] = [10.0, 7.0, 3.5];
const SPEAKER: [f64; 3] = [1.0, 3.5, 2.0];
const MIC: [f64; 3] = [6.0, 2.0, 1.2];
/// Wood panel per octave band, 125 Hz … 8 kHz, as the simulator's table gives it: what a
/// reflection loses to the wall, and what the wall scatters out of it.
const ABSORBED: [f64; 7] = [0.28, 0.22, 0.17, 0.09, 0.10, 0.11, 0.11];
const SCATTERED: [f64; 7] = [0.05, 0.05, 0.10, 0.10, 0.15, 0.20, 0.25];
/// What air at 20 °C and 50 % takes per kilometre in each band, dB (ISO 9613-1).
const AIR: [f64; 7] = [0.445, 1.32, 2.73, 4.66, 9.9, 29.7, 105.0];
/// Samples from the output to the mic, the speaker's own delay and the system's.
const LATE: u32 = 240;

/// The speed of sound at 20 °C, m/s: `331.3·√(1 + 20/273.15)`.
fn speed() -> f64 {
    331.3 * (1.0 + 20.0 / 273.15f64).sqrt()
}

fn plan() -> PlanSpec {
    let [l, w, h] = ROOM;
    PlanSpec {
        name: "Box".into(),
        outline: vec![[0.0, 0.0], [l, 0.0], [l, w], [0.0, w]],
        ceiling: Some(h),
        zones: vec![ZoneSpec {
            name: "Floor".into(),
            outline: vec![[2.0, 1.0], [9.0, 1.0], [9.0, 6.0], [2.0, 6.0]],
            ear_height: 1.2,
            weight: None,
            seats: None,
        }],
        markers: vec![Marker {
            name: "Main".into(),
            kind: MarkerKind::Speaker,
            at: SPEAKER,
            heading_deg: None,
        }],
        surfaces: [
            Surface::Floor,
            Surface::Ceiling,
            Surface::Wall { edge: 0 },
            Surface::Wall { edge: 1 },
            Surface::Wall { edge: 2 },
            Surface::Wall { edge: 3 },
        ]
        .into_iter()
        .map(|surface| SurfaceTag {
            surface,
            material: "wood_panel".into(),
        })
        .collect(),
    }
}

/// How far the speaker's image is from the mic when it stands at `image`.
fn distance(image: [f64; 3]) -> f64 {
    (0..3)
        .map(|k| (image[k] - MIC[k]).powi(2))
        .sum::<f64>()
        .sqrt()
}

/// Every mirror image of the speaker after up to two reflections in a box: along each axis
/// the speaker itself, once mirrored in either wall, or twice (a room's length further on),
/// with how many reflections that took.
fn images() -> Vec<([f64; 3], usize)> {
    let along = |k: usize| {
        let (s, l) = (SPEAKER[k], ROOM[k]);
        [
            (s, 0),
            (-s, 1),
            (2.0 * l - s, 1),
            (s + 2.0 * l, 2),
            (s - 2.0 * l, 2),
        ]
    };
    let mut v = Vec::new();
    for (x, i) in along(0) {
        for (y, j) in along(1) {
            for (z, k) in along(2) {
                if (1..=2).contains(&(i + j + k)) {
                    v.push(([x, y, z], i + j + k));
                }
            }
        }
    }
    v
}

/// The reflection of image distance `d` after `n` walls, dB re the direct sound: spreading,
/// and what the air and each wall leave, summed over the bands.
fn level(d: f64, n: usize) -> f64 {
    let sum = |d: f64, n: i32| -> f64 {
        (0..7)
            .map(|b| {
                let wall = (1.0 - ABSORBED[b]) * (1.0 - SCATTERED[b]);
                wall.powi(n) * 10f64.powf(-AIR[b] * d / 1e4) / (d * d)
            })
            .sum()
    };
    10.0 * (sum(d, n as i32) / sum(distance(SPEAKER), 0)).log10()
}

fn scene(rig: &Rig, pane: PaneId) -> R<IrScene> {
    match ac2_ui::scenes::sweep(&rig.d.st, pane, &Theme::dark(), SIZE, now()) {
        SweepPane::Ir(s) => Ok(*s),
        _ => Err("not the impulse response".into()),
    }
}

#[test]
fn slow_a_simulations_marks_stand_where_the_mirror_images_put_them() -> R {
    let direct = distance(SPEAKER);
    let ms = |d: f64| (d - direct) / speed() * 1000.0;
    // The measured room is the box's floor alone: its reflection at half the direct sound.
    let floor = ms(distance([SPEAKER[0], SPEAKER[1], -SPEAKER[2]]));
    let later = (floor / 1000.0 * FS).round() as usize;
    let mut fir = vec![0.0; later + 1];
    (fir[0], fir[later]) = (1.0, 0.5);
    let heard = FakePath {
        fir,
        ..FakePath::loopback(0, 1, LATE)
    };
    let mut rig = Rig::new(2, vec![cable(0, 1.0), heard], 1e-6)?;
    rig.cli.call(Command::PlanSave { plan: plan() })?;
    let config = SweepConfig {
        reference_input: 0,
        measurement_inputs: vec![1],
        crosstalk_inputs: vec![],
        outputs: vec![0],
        levels: vec![Dbfs(-20.0)],
        sweep: EssSpec::with_fades(Hz(50.0), Hz(20_000.0), Seconds(1.0)),
        repeats: 1,
        gate: None,
        tail: None,
        lf_harmonics: LfHarmonics::Standard,
        resolution: Resolution::FortyEighth,
    };
    let meas = rig.measure("Sweep", MeasKind::Sweep { config }, false)?;
    let point = WalkPointSpec {
        label: "P1".into(),
        at: MIC,
    };
    let ReplyBody::Walk(w) = rig.cli.call(Command::WalkNew(WalkNewArgs {
        name: "Room".into(),
        plan: "Box".into(),
        kind: WalkKind::Sweep,
        meas: vec![meas],
        points: vec![point],
    }))?
    else {
        return Err("no walk".into());
    };
    let pane = rig.d.st.layout.focus;
    rig.d.st.layout.view_mut(pane).ok_or("no pane")?.kind = PaneKind::Distortion;
    rig.d.drop_meas(pane, meas);
    let lease = rig.cli.armed_meas_lease(meas)?;
    rig.cli.call(Command::SweepRun(SweepRunArgs {
        lease_token: lease.token(),
        meas,
        name: None,
    }))?;
    rig.d
        .until("the sweep stored", |s| !s.rig.traces.is_empty())?;
    rig.cli.call(Command::SimRun(SimRunArgs {
        request: SimRequest {
            plan: "Box".into(),
            sources: vec!["Main".into()],
            receivers: SimReceivers::Walk { walk: w.id },
            settings: SimSettings {
                image_order: 2,
                rays_per_band: 2000,
                budget: Seconds(20.0),
                seed: 1,
            },
        },
    }))?;
    rig.d.until("the simulation", |s| {
        let sim = s.daemon().and_then(|d| d.sim.as_ref());
        sim.is_some_and(|s| s.status == SimStatus::Done)
    })?;
    let m = &mut rig.d.st.layout.view_mut(pane).ok_or("no pane")?.modes;
    m.sweep = SweepMode::Ir(IrMode::Log);
    m.ir.time_ms = Some(Range::new(-2.0, 70.0));
    let sc = scene(&rig, pane)?;
    let sim = sc.sim.as_ref().ok_or("no marks")?;

    let mut want: Vec<(f64, f64)> = images()
        .into_iter()
        .map(|(i, n)| (ms(distance(i)), level(distance(i), n)))
        .collect();
    want.sort_by(|a, b| a.0.total_cmp(&b.0));
    assert_eq!(want.len(), 24, "6 once and 18 twice reflected");
    // Every one of them is over the marks' −30 dB.
    let lowest = want.iter().map(|w| w.1).fold(0.0, f64::min);
    assert!(lowest > -29.0, "{lowest}");
    let mut is: Vec<(f64, f64)> = sim.marks.iter().map(|m| (m.t_ms, m.level_db)).collect();
    is.sort_by(|a, b| a.0.total_cmp(&b.0));
    assert_eq!(is.len(), want.len(), "{is:?}\n{want:?}");
    for (is, want) in is.iter().zip(&want) {
        assert!(
            (is.0 - want.0).abs() < 1e-3 && (is.1 - want.1).abs() < 0.05,
            "a mark at {:.3} ms, {:.2} dB; the image {:.3} ms, {:.2} dB",
            is.0,
            is.1,
            want.0,
            want.1
        );
    }
    // The once reflected are named by the surface they bounced off.
    let [l, w, h] = ROOM;
    let [x, y, z] = SPEAKER;
    for (name, image) in [
        ("floor", [x, y, -z]),
        ("ceiling", [x, y, 2.0 * h - z]),
        ("wall 1", [x, -y, z]),
        ("wall 2", [2.0 * l - x, y, z]),
        ("wall 3", [x, 2.0 * w - y, z]),
        ("wall 4", [-x, y, z]),
    ] {
        let m = sim.marks.iter().find(|m| m.name == name);
        let m = m.ok_or_else(|| format!("no {name} in {:?}", sim.marks))?;
        let t = ms(distance(image));
        assert!((m.t_ms - t).abs() < 1e-3, "{name} at {}, {t}", m.t_ms);
    }
    // Each is drawn: a dashed upright at its time on the axis.
    let uprights: Vec<f32> = sc
        .scene
        .layers
        .iter()
        .flat_map(|l| &l.polylines)
        .filter(|l| l.stroke.dash.is_some_and(|d| d.on == 2.0 && d.off == 4.0))
        .filter(|l| l.points.len() == 2 && l.points[0][0] == l.points[1][0])
        .map(|l| l.points[0][0])
        .collect();
    for (t, _) in &want {
        let x = sc.x_axis.mapping.to_px(*t);
        assert!(
            uprights.iter().any(|u| (u - x).abs() < 0.1),
            "nothing drawn at {t:.3} ms"
        );
    }
    // The measured floor reflection stands under its mark: within a sample of it.
    rig.d
        .st
        .layout
        .view_mut(pane)
        .ok_or("no pane")?
        .modes
        .ir
        .time_ms = Some(Range::new(floor - 1.0, floor + 1.0));
    let sc = scene(&rig, pane)?;
    let curve = curves(&sc).pop().ok_or("no curve")?;
    let near = curve.iter().filter(|p| (p.0 - floor).abs() < 0.5);
    let top = near.max_by(|a, b| a.1.total_cmp(&b.1));
    let top = top.ok_or("no samples")?;
    assert!(
        (top.0 - floor).abs() <= 1000.0 / FS,
        "measured at {:.3} ms, marked at {floor:.3}",
        top.0
    );
    assert!((at(&curve, top.0)? - 20.0 * 0.5f64.log10()).abs() < 0.5);
    Ok(())
}

/// The limit the simulation states it holds above: Schroeder's `2000·√(T/V)`, `T` by Eyring
/// from the walls (the mean of the 500 Hz and 1 kHz bands), to the two digits it is written
/// in.
#[test]
fn the_simulations_limit_is_schroeders() -> R {
    let mut rig = Rig::new(2, vec![cable(0, 1.0)], 1e-6)?;
    rig.cli.call(Command::PlanSave { plan: plan() })?;
    rig.cli.call(Command::SimRun(SimRunArgs {
        request: SimRequest {
            plan: "Box".into(),
            sources: vec!["Main".into()],
            receivers: SimReceivers::Points {
                points: vec![WalkPointSpec {
                    label: "P1".into(),
                    at: MIC,
                }],
            },
            settings: SimSettings {
                image_order: 1,
                rays_per_band: 1000,
                budget: Seconds(20.0),
                seed: 1,
            },
        },
    }))?;
    rig.d.until("the simulation", |s| {
        let sim = s.daemon().and_then(|d| d.sim.as_ref());
        sim.is_some_and(|s| s.status == SimStatus::Done)
    })?;
    let sim = rig.d.st.daemon().and_then(|d| d.sim.clone());
    let text = ac2_scene::room::sim::validity_label(&sim.ok_or("no simulation")?);
    let text = text.ok_or("no limit stated")?;
    let [l, w, h] = ROOM;
    let volume = l * w * h;
    let surface = 2.0 * (l * w + l * h + w * h);
    let t = |a: f64| 24.0 * 10f64.ln() / speed() * volume / (-surface * (1.0 - a).ln());
    // The 500 Hz and 1 kHz bands; the air's part there is under 1 %.
    let f = 2000.0 * ((t(ABSORBED[2]) + t(ABSORBED[3])) / 2.0 / volume).sqrt();
    let is = super::truth_spectrum::number_after(&text, "below").ok_or("no number")?;
    assert!(text.ends_with(" Hz"), "{text}");
    assert!((is / f - 1.0).abs() < 0.04, "{text}: by hand {f:.1} Hz");
    Ok(())
}
