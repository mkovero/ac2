//! Bench-style test: how long a rebuild of the heaviest views takes and how many line
//! points it hands the renderer. Prints figures and never fails on them; meaningful in an
//! optimized build:
//!
//! ```text
//! cargo test -p ac2-scene --release --test build_bench -- --nocapture
//! ```

use std::sync::Arc;
use std::time::{Duration, Instant};

use ac2_proto::GridDef;
use ac2_proto::frame::{LeqFlags, LeqFrame, LeqMeta, ValidityMask};
use ac2_proto::model::*;
use ac2_proto::units::*;
use ac2_scene::banner::Status;
use ac2_scene::leq::{LeqHistory, LeqView, leq_scene, leq_tiles};
use ac2_scene::primitives::{Scene, Viewport};
use ac2_scene::tf::transfer_scene;
use ac2_scene::theme::Theme;
use ac2_scene::time::Freshness;
use ac2_scene::trace::{DisplayCache, TfTrace, TimeBase, TraceKey};
use ac2_scene::view::{LeqLayout, LeqStyle, ViewState};

const SIZE: Viewport = Viewport::new(1280.0, 800.0);

fn median(mut v: Vec<Duration>) -> Duration {
    v.sort();
    v[v.len() / 2]
}

fn line_points(s: &Scene) -> usize {
    s.layers
        .iter()
        .flat_map(|l| &l.polylines)
        .map(|p| p.points.len())
        .sum()
}

fn time(n: usize, mut f: impl FnMut()) -> Duration {
    median(
        (0..n)
            .map(|_| {
                let t0 = Instant::now();
                f();
                t0.elapsed()
            })
            .collect(),
    )
}

fn leq_window(minutes: f64, limit: f64) -> LeqWindow {
    LeqWindow {
        cue: None,
        duration: Seconds(minutes * 60.0),
        weighting: Weighting::A,
        limit: Some(DbSpl(limit)),
        warn_margin: Db(3.0),
    }
}

fn leq_frame(levels: &[f32]) -> LeqFrame {
    let n = levels.len();
    LeqFrame {
        meas: MeasId(4),
        meta: LeqMeta {
            scale: LevelScale::DbSpl,
            cal: CalStatus::Uncalibrated,
            mic_curve: false,
            horizon: Seconds(60.0),
            logged: 3600,
            run: None,
            lcpeak: None,
            lafmax: None,
            position: None,
        },
        leq: levels.to_vec(),
        elapsed: vec![3600.0; n],
        measured: vec![3600.0; n],
        allowed: vec![f32::NAN; n],
        recover: vec![f32::NAN; n],
        least: levels.to_vec(),
        over_in: vec![f32::NAN; n],
        flags: levels
            .iter()
            .map(|l| {
                let f = LeqFlags::LIMIT.with(LeqFlags::JUDGED);
                if *l > 98.0 { f.with(LeqFlags::OVER) } else { f }
            })
            .collect(),
    }
}

#[test]
fn leq_view_with_four_hours_of_four_windows() {
    let cfg = LeqConfig {
        windows: vec![
            leq_window(5.0, 102.0),
            leq_window(15.0, 100.0),
            leq_window(30.0, 99.0),
            leq_window(60.0, 98.0),
        ],
        horizon: Seconds(60.0),
        peaks: Default::default(),
    };
    let mut h = LeqHistory::default();
    let level = |k: u32, w: usize| 95.0 + 4.0 * ((f64::from(k) * 0.01 + w as f64).sin() as f32);
    let n = 4 * 3600;
    for k in 0..n {
        let levels: Vec<f32> = (0..4).map(|w| level(k, w)).collect();
        h.push(&cfg, &leq_frame(&levels), f64::from(k));
    }
    let f = leq_frame(&[95.0; 4]);
    let theme = Theme::dark();
    let view = |h: &LeqHistory| {
        let v = LeqView {
            meter: "FOH SPL".into(),
            cal: "not calibrated".into(),
            cfg: &cfg,
            tiles: leq_tiles(&cfg, &f),
            history: Some(h),
            stale: None,
            scale: LevelScale::DbSpl,
            layout: LeqLayout {
                style: LeqStyle::Columns,
                history: true,
            },
            run: None,
            stage: false,
            chrome: ac2_scene::view::PlotChrome::Full,
            strip: Default::default(),
            shared: None,
        };
        leq_scene(&v, &Status::default(), &theme, SIZE)
    };
    let s = view(&h);
    let points = line_points(&s.scene);
    // A new frame each time: the strip is laid out again.
    let mut k = n;
    let fresh = time(20, || {
        let levels: Vec<f32> = (0..4).map(|w| level(k, w)).collect();
        h.push(&cfg, &leq_frame(&levels), f64::from(k));
        k += 1;
        std::hint::black_box(view(&h));
    });
    // The same history: a rebuild for another reason (a key, the stale clock).
    let same = time(50, || {
        std::hint::black_box(view(&h));
    });
    eprintln!(
        "leq 4 windows x 4 h @{}x{}: {points} line points; build with a new frame {fresh:?}, \
         rebuild without one {same:?}",
        SIZE.width, SIZE.height
    );
}

fn grid() -> GridDef {
    GridDef::Log {
        ppo: 48,
        k_min: -240,
        k_max: 200,
    }
}

fn stored(id: u32, freqs: &[f64]) -> TraceData {
    let n = freqs.len();
    TraceData {
        sweep_readings: None,
        ir_peak: None,
        phase_turns: None,
        peaks: Vec::new(),
        group_delay_s: None,
        meta: TraceMeta {
            id: TraceId(id),
            edit: TraceEdit {
                owner: ac2_proto::model::TraceOwner::Imported,
                name: format!("t{id}"),
                colour: Rgb { r: 1, g: 2, b: 3 },
                visible: true,
                locked: false,
                order: id,
                offset: Db(0.0),
                polarity: Polarity::Normal,
                delay_nudge: Seconds(0.0),
                slot: None,
                smoothing: None,
            },
            kind: TraceKind::Transfer,
            source: TraceSource::Captured {
                meas: MeasId(1),
                meas_name: "live".into(),
                epoch: StreamEpoch(1),
                at_sample: SampleIndex(0),
            },
            grid_id: grid().id(),
            delay: Seconds(0.0),
            depth: None,
            lf_window: None,
            spectrum: None,
            cal: CalState::Uncalibrated,
            mic: None,
            mic_curve: None,
            created_at: WallNs(0),
            eq_in: Vec::new(),
            position: None,
            captured_unsettled: false,
            stale: None,
            superseded: false,
            crosstalk_mic_rev: 0,
            clocks_lost: Vec::new(),
        },
        mag_db: (0..n)
            .map(|i| ((i as f32) * 0.05 + id as f32).sin() * 6.0)
            .collect(),
        phase_deg: Some(
            (0..n)
                .map(|i| ((i as f32) * (3.0 + id as f32)) % 360.0 - 180.0)
                .collect(),
        ),
        coherence: Some(
            (0..n)
                .map(|i| 0.5 + 0.5 * ((i as f32) * 0.1).cos())
                .collect(),
        ),
        sweep: None,
        dynamics: None,
        level_steps: None,
        ir: None,
    }
}

#[test]
fn transfer_view_with_a_live_trace_and_eight_stored() {
    let freqs = grid().centres();
    let n = freqs.len();
    let traces_data: Vec<Arc<TraceData>> = (1..=8).map(|i| Arc::new(stored(i, &freqs))).collect();
    let mag = vec![0.0f32; n];
    let phase = vec![10.0f32; n];
    let coh = vec![0.9f32; n];
    let validity = vec![ValidityMask::NONE; n];
    let theme = Theme::dark();
    let view = ViewState::default();
    let live = TfTrace {
        hold: None,
        min_max: None,
        tracks: false,
        peaks: None,
        bins: None,
        blank_below: None,
        range: None,
        faint_phase: false,
        delay_between: None,
        without_latency: None,
        key: TraceKey::Live(MeasId(1)),
        name: "live".into(),
        color: theme.trace_color(0),
        freqs: &freqs,
        mag_db: &mag,
        phase_deg: Some(&phase),
        coherence: Some(&coh),
        validity: Some(&validity),
        group_delay_s: None,
        phase_turns: None,
        offset_db: 0.0,
        polarity: Polarity::Normal,
        nudge: Seconds(0.0),
        delay_nudge: Seconds(0.0),
        time_base: TimeBase::Shared {
            epoch: StreamEpoch(1),
            delay: Seconds(0.001),
        },
        freshness: Some(Freshness::from_age(0.1)),
        smoothing: None,
        note: None,
        stored: None,
        selected: false,
        compared: false,
        mic_range: None,
        settling: None,
        stale: Vec::new(),
        unresolved: None,
    };
    let traces: Vec<TfTrace<'_>> = std::iter::once(live)
        .chain(
            traces_data
                .iter()
                .map(|d| TfTrace::stored(d, &freqs, theme.trace_color(1))),
        )
        .collect();
    let cache = DisplayCache::default();
    let s = transfer_scene(&traces, &cache, &Status::default(), &view, &theme, SIZE);
    let points = line_points(&s.scene);
    let cold = time(20, || {
        std::hint::black_box(transfer_scene(
            &traces,
            &DisplayCache::default(),
            &Status::default(),
            &view,
            &theme,
            SIZE,
        ));
    });
    let kept = time(20, || {
        std::hint::black_box(transfer_scene(
            &traces,
            &cache,
            &Status::default(),
            &view,
            &theme,
            SIZE,
        ));
    });
    eprintln!(
        "transfer 1 live + 8 stored x {n} columns: {points} line points; build working out \
         every stored trace {cold:?}, with them kept {kept:?}"
    );
}

/// The 3D spectrograph at 1080p over a full 30 s history of a 1/96-octave spectrum, as a
/// gliding view rebuilds it every display frame: the skyline's fold of a new frame, the
/// scene, and the colour families the pane's curves take (made per picture, or kept).
#[test]
fn spectrograph_3d_view_with_a_full_history() {
    use ac2_proto::model::layout::SpectrumCamera;
    use ac2_scene::families::{Families, curve_colours};
    use ac2_scene::primitives::{Colormap, SkylineTier};
    use ac2_scene::spectrograph::{SpectrographFrame, SpectrographHistory};
    use ac2_scene::spectrograph_3d::{Pose, Skyline, Spectrograph3dInput, spectrograph_3d_scene};
    const FULL_HD: Viewport = Viewport::new(1920.0, 1080.0);
    let g = GridDef::LogBins {
        fs: Hz(48_000.0),
        n: 16_384,
        ppo: 96,
    };
    let edges = g.edges();
    let mut h = SpectrographHistory::new(30);
    let slot_ns = 1_000_000_000 / 30;
    let t0 = 1_790_000_000 * 1_000_000_000u64;
    let level = |i: u64| -> Vec<f32> {
        (0..edges.len())
            .map(|c| -60.0 + 30.0 * (((c as u64 * 7 + i * 13) % 97) as f32 / 97.0))
            .collect()
    };
    let mut seq = 0;
    let mut push = |h: &mut SpectrographHistory, i: u64| {
        seq += 1;
        let l = level(i);
        h.push(&SpectrographFrame {
            times: &[],
            seq,
            at_ns: t0 + i * slot_ns + slot_ns / 2,
            grid: g.id(),
            edges: &edges,
            scale: LevelScale::Dbfs,
            quantity: ac2_scene::spectrum::Quantity::Tone,
            level: &l,
            validity: None,
        });
    };
    let slots = h.slots() as u64;
    for i in 0..slots {
        push(&mut h, i);
    }
    let full = ac2_scene::axis::Range::new(20.0, 20_000.0);
    let mut sky = Skyline::default();
    let rebuild = time(20, || {
        sky = Skyline::default();
        sky.update(
            &h,
            full,
            SkylineTier::Full,
            ac2_scene::spectrograph_3d::SpikeCount::Normal,
        );
    });
    let mut i = slots;
    let fold = time(20, || {
        push(&mut h, i);
        sky.update(
            &h,
            full,
            SkylineTier::Full,
            ac2_scene::spectrograph_3d::SpikeCount::Normal,
        );
        i += 1;
    });
    let between = time(50, || {
        sky.update(
            &h,
            full,
            SkylineTier::Full,
            ac2_scene::spectrograph_3d::SpikeCount::Normal,
        );
    });
    let theme = Theme::dark();
    let view = ViewState::default();
    let input = |lead_slots: f64| Spectrograph3dInput {
        key: TraceKey::Live(MeasId(1)),
        history: &h,
        skyline: &sky,
        name: "Main L".into(),
        range: ac2_scene::axis::Range::new(-80.0, 0.0),
        offset_db: 0.0,
        freshness: None,
        colours: Colormap::Ice,
        camera: Pose::from(SpectrumCamera::DEFAULT),
        tier: SkylineTier::Full,
        tier_forced: false,
        axes: 1.0,
        axis_s: h.axis_s(lead_slots),
        mirror: None,
    };
    let scene = time(50, || {
        std::hint::black_box(spectrograph_3d_scene(
            &[],
            &Status::default(),
            Ok(&input(1.5)),
            &view,
            &theme,
            FULL_HD,
        ));
    });
    let bare = time(50, || {
        let mut i = input(1.5);
        i.axes = 0.0;
        std::hint::black_box(spectrograph_3d_scene(
            &[],
            &Status::default(),
            Ok(&i),
            &view,
            &theme,
            FULL_HD,
        ));
    });
    let meas = [
        ac2_proto::samples::eq_measurement(),
        ac2_proto::samples::sweep_measurement(),
        ac2_proto::samples::math_measurement(),
    ];
    let refs: Vec<&Measurement> = meas.iter().collect();
    let made = time(20, || {
        std::hint::black_box(curve_colours(&Families::of(&theme), &refs, &[]));
    });
    let fams = Families::of(&theme);
    let kept = time(50, || {
        std::hint::black_box(curve_colours(&fams, &refs, &[]));
    });
    eprintln!(
        "3D spectrograph 1920x1080, {} slots, {} columns x {} rows: skyline rebuild \
         {rebuild:?}, fold of a frame {fold:?}, update between frames {between:?}; scene with axes {scene:?}, bare {bare:?}; \
         curve colours making the families {made:?}, with them kept {kept:?}",
        h.slots(),
        sky.cols(),
        sky.rows(),
    );
    // The tightest step, with the pointer hovering mid-picture: the pick walks the grid
    // every frame.
    let tightest = ac2_scene::spectrograph_3d::SpikeCount::X16;
    let mut sky16 = Skyline::default();
    let rebuild_16 = time(5, || {
        sky16 = Skyline::default();
        sky16.update(&h, full, SkylineTier::Full, tightest);
    });
    let input16 = || Spectrograph3dInput {
        skyline: &sky16,
        ..input(1.5)
    };
    let hover = ViewState {
        pointer_3d: Some(ac2_scene::spectrograph_3d::Pointer3d {
            pos: [960.0, 600.0],
            px_per_pt: 1.0,
        }),
        ..ViewState::default()
    };
    let still = time(20, || {
        std::hint::black_box(spectrograph_3d_scene(
            &[],
            &Status::default(),
            Ok(&input16()),
            &view,
            &theme,
            FULL_HD,
        ));
    });
    let hovered = time(20, || {
        std::hint::black_box(spectrograph_3d_scene(
            &[],
            &Status::default(),
            Ok(&input16()),
            &hover,
            &theme,
            FULL_HD,
        ));
    });
    eprintln!(
        "3D spectrograph at 16x, {} columns x {} rows: skyline rebuild {rebuild_16:?}; \
         scene {still:?}, with the pointer hovering {hovered:?}",
        sky16.cols(),
        sky16.rows(),
    );
}
