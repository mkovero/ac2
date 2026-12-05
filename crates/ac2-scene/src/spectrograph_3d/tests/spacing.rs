//! Spike spacing: the grid at each step, and a pick through it.

use super::points::{chrome, scene_posed};
use super::*;
use crate::spectrograph_3d::pick::spike;
use crate::spectrograph_3d::scene::Projector;

#[test]
fn each_step_scales_columns_and_rows_alike_and_normal_is_the_present_grid() {
    assert_eq!(SpikeSpacing::default(), SpikeSpacing::Normal);
    for (tier, base) in [
        (SkylineTier::Full, (192, 96)),
        (SkylineTier::Lite, (128, 48)),
        (SkylineTier::Bare, (128, 48)),
    ] {
        assert_eq!(grid(tier, SpikeSpacing::Normal), base, "{tier:?}");
        let n = |s| {
            let (c, r) = grid(tier, s);
            c * r
        };
        let normal = n(SpikeSpacing::Normal) as f64;
        let most = SpikeSpacing::tightest(tier);
        for (s, ratio) in [
            (SpikeSpacing::X16, 16.0_f64),
            (SpikeSpacing::X8, 8.0),
            (SpikeSpacing::X4, 4.0),
            (SpikeSpacing::X2, 2.0),
            (SpikeSpacing::Half, 0.5),
            (SpikeSpacing::Quarter, 0.25),
        ] {
            let (c, r) = grid(tier, s);
            // Both axes alike: the cell keeps its shape.
            let (kc, kr) = (c as f64 / base.0 as f64, r as f64 / base.1 as f64);
            assert!((kc - kr).abs() < 0.02, "{tier:?} {s:?}: {c}×{r}");
            // Past the tier's tightest, the tier's tightest.
            let ratio = ratio.min(most.density().powi(2));
            assert!(
                (n(s) as f64 / normal - ratio).abs() < 0.02 * ratio,
                "{tier:?} {s:?}"
            );
        }
    }
    // The steps as tuned are untouched; the two tighter ones are full's alone.
    assert_eq!(grid(SkylineTier::Full, SpikeSpacing::X4), (384, 192));
    assert_eq!(grid(SkylineTier::Full, SpikeSpacing::X8), (543, 272));
    assert_eq!(grid(SkylineTier::Full, SpikeSpacing::X16), (768, 384));
    for tier in [SkylineTier::Lite, SkylineTier::Bare] {
        for s in [SpikeSpacing::X16, SpikeSpacing::X8] {
            assert_eq!(grid(tier, s), (256, 96), "{tier:?} {s:?}");
            assert_eq!(s.on(tier), SpikeSpacing::X4);
        }
    }
    // Held at the ends.
    assert_eq!(SpikeSpacing::X16.step(-1), SpikeSpacing::X16);
    assert_eq!(SpikeSpacing::Quarter.step(1), SpikeSpacing::Quarter);
    assert_eq!(SpikeSpacing::X4.step(-1), SpikeSpacing::X8);
    assert_eq!(SpikeSpacing::Normal.step(1), SpikeSpacing::Half);
    assert_eq!(SpikeSpacing::Normal.step(-1), SpikeSpacing::X2);
    assert_eq!(SpikeSpacing::Normal.step(-9), SpikeSpacing::X16);
    assert_eq!(SpikeSpacing::Normal.step(9), SpikeSpacing::Quarter);
}

/// Full's tighter steps over each history span: whole slots a row, the 10 s history at one
/// slot a row from 8× on; columns at the grid's while the span holds more rows.
#[test]
fn the_tighter_steps_per_span_and_where_time_stops_them() {
    let full = SkylineTier::Full;
    let at = |span_s: u32| GridAt {
        slots: crate::spectrograph::slots(span_s),
        span_rows: Some(957),
    };
    // (span, k at 4×, 8×, 16×)
    for (span, ks) in [
        (10, [2, 1, 1]),
        (30, [5, 3, 2]),
        (60, [9, 7, 5]),
        (120, [19, 13, 9]),
    ] {
        for (s, k) in [SpikeSpacing::X4, SpikeSpacing::X8, SpikeSpacing::X16]
            .into_iter()
            .zip(ks)
        {
            let f = fit(full, s, at(span));
            assert_eq!(f.k, k, "{span} s {s:?}");
            assert_eq!(f.cols, grid(full, s).0, "{span} s {s:?}");
            assert_eq!(f.rows, ring_rows(at(span).slots, k));
            // Every ring a texture a downlevel GPU takes, every count a u32.
            assert!(f.cols <= 2048 && f.rows <= 2048, "{span} s {s:?}: {f:?}");
        }
        assert_eq!(
            held(SpikeSpacing::X8, full, Some(at(span))),
            None,
            "{span} s"
        );
    }
    assert_eq!(
        held(SpikeSpacing::X16, full, Some(at(10))),
        Some(Held::Time { k: 1 })
    );
    for span in [30, 60, 120] {
        assert_eq!(held(SpikeSpacing::X16, full, Some(at(span))), None);
    }
    // The most spikes any span draws: 768 × 451 at 30 s.
    let most = [10, 30, 60, 120]
        .map(|s| fit(full, SpikeSpacing::X16, at(s)))
        .map(|f| f.cols * f.rows);
    assert_eq!(most.iter().max(), Some(&(768 * 451)));
}

/// Past 4× the columns stop at the spectrograph's rows within the span, never under 4×'s;
/// a step that then draws as a looser one names the loosest that draws the same.
#[test]
fn the_tighter_steps_stop_at_the_spectrographs_rows() {
    let full = SkylineTier::Full;
    let at = |rows| {
        Some(GridAt {
            slots: 3600,
            span_rows: Some(rows),
        })
    };
    // Six octaves (576 rows): 8× fits, 16× stops at the rows.
    assert_eq!(columns(full, SpikeSpacing::X8, Some(576)), 543);
    assert_eq!(columns(full, SpikeSpacing::X16, Some(576)), 576);
    assert_eq!(
        held(SpikeSpacing::X16, full, at(576)),
        None,
        "finer in time"
    );
    // Under 4×'s columns: 4×'s, finer in time only.
    assert_eq!(columns(full, SpikeSpacing::X8, Some(200)), 384);
    assert_eq!(columns(full, SpikeSpacing::X16, Some(200)), 384);
    assert_eq!(held(SpikeSpacing::X8, full, at(200)), Some(Held::Frequency));
    // Steps up to 4× are never held to the rows.
    assert_eq!(columns(full, SpikeSpacing::X4, Some(10)), 384);
    assert_eq!(columns(full, SpikeSpacing::X2, Some(10)), 272);
    // Unknown rows: the grid's.
    assert_eq!(columns(full, SpikeSpacing::X16, None), 768);
    // A 10 s history zoomed to a few octaves: 8× and 16× 8× is finer than 4× in time only,
    // and 16× draws as 8×.
    let short = |rows| {
        Some(GridAt {
            slots: 300,
            span_rows: Some(rows),
        })
    };
    assert_eq!(
        held(SpikeSpacing::X16, full, short(300)),
        Some(Held::Same(SpikeSpacing::X8))
    );
    assert_eq!(
        held(SpikeSpacing::X8, full, short(300)),
        Some(Held::Frequency),
        "k 2 → 1"
    );
    // The lighter tiers stop at 4× whatever the place.
    for tier in [SkylineTier::Lite, SkylineTier::Bare] {
        for s in [SpikeSpacing::X16, SpikeSpacing::X8] {
            assert_eq!(held(s, tier, None), Some(Held::Tier(SpikeSpacing::X4)));
        }
        assert_eq!(held(SpikeSpacing::X4, tier, None), None);
    }
    // Nothing to say without a place, or of the loosest.
    assert_eq!(held(SpikeSpacing::X16, full, None), None);
    assert_eq!(held(SpikeSpacing::Quarter, full, at(10)), None);
}

/// The skyline itself draws the held grid: a span of a few octaves stops 16×'s columns at
/// 4×'s, and the rows the history's.
#[test]
fn a_skyline_at_16x_over_a_narrow_span_stops_at_the_rows() {
    let mut h = SpectrographHistory::new(30);
    let mut f = Feed::new(&log_bins());
    for slot in 0..h.slots() as u64 {
        let l: Vec<f32> = f.edges.iter().map(|_| -30.0).collect();
        f.push_with(&mut h, slot, &l, None);
    }
    let mut s = Skyline::default();
    s.update(&h, full_range(), SkylineTier::Full, SpikeSpacing::X16);
    let rows = span_rows(&h, full_range()).expect("rows");
    assert!(rows > 768, "{rows}");
    assert_eq!((s.cols(), s.bucket_slots(), s.rows()), (768, 2, 451));
    let narrow = Range::new(1000.0, 4000.0);
    let rows = span_rows(&h, narrow).expect("rows");
    assert!((190..=192).contains(&rows), "two octaves: {rows}");
    s.update(&h, narrow, SkylineTier::Full, SpikeSpacing::X16);
    assert_eq!(s.cols(), 384);
    s.update(&h, narrow, SkylineTier::Lite, SpikeSpacing::X16);
    assert_eq!((s.cols(), s.bucket_slots()), (256, 9));
}

#[test]
fn a_skyline_rebuilds_on_a_new_step_and_a_pick_reads_its_cell() {
    let mut h = SpectrographHistory::new(30);
    let mut f = Feed::new(&log_bins());
    for slot in 0..h.slots() as u64 {
        let l: Vec<f32> = f.edges.iter().map(|_| -30.0).collect();
        f.push_with(&mut h, slot, &l, None);
    }
    let mut s = Skyline::default();
    s.update(&h, full_range(), SkylineTier::Full, SpikeSpacing::Normal);
    let normal = (s.cols(), s.rows(), s.bucket_slots());
    for step in [SpikeSpacing::X16, SpikeSpacing::X4, SpikeSpacing::Quarter] {
        s.update(&h, full_range(), SkylineTier::Full, step);
        assert!(same(&s, &rebuilt_at(&h, step)), "{step:?}: a rebuild");
        assert_ne!((s.cols(), s.rows(), s.bucket_slots()), normal, "{step:?}");
        // A click on a front-row tip picks that cell at this step too.
        let b = (h.clone(), s.clone());
        let pose = Pose::from(SpectrumCamera::DEFAULT);
        let sc = scene_posed(
            &b,
            None,
            &chrome(PlotChrome::Full),
            1.0,
            (pose, 0.0, SkylineTier::Full),
        );
        let fr = sc.pick.expect("a picture");
        let col = cell_at(&s, 1000.0, 0.0).expect("in the span").0;
        let v = s.row_back(0).expect("a row")[col];
        let (_, top) = spike(&fr, s.cols(), s.rows(), col, 0, v).expect("a spike");
        let at = Projector::new(fr.view_proj, fr.plot)
            .point(top)
            .expect("before the eye");
        let p = pick(
            &fr,
            &s,
            Pointer3d {
                pos: at,
                px_per_pt: 1.0,
            },
        )
        .expect("a pick");
        if step == SpikeSpacing::X16 {
            // 768 columns on this small pane stand closer than a spike is wide: the tips
            // of equal neighbours overlap, and the pixel shows either.
            assert_eq!(p.cell.1, 0, "{step:?}");
            assert!(
                p.cell.0.abs_diff(col) <= 1,
                "{step:?}: {:?} for {col}",
                p.cell
            );
        } else {
            assert_eq!(p.cell, (col, 0), "{step:?}");
        }
    }
    s.update(&h, full_range(), SkylineTier::Full, SpikeSpacing::Normal);
    assert_eq!((s.cols(), s.rows(), s.bucket_slots()), normal);
}

fn rebuilt_at(h: &SpectrographHistory, step: SpikeSpacing) -> Skyline {
    let mut s = Skyline::default();
    s.update(h, full_range(), SkylineTier::Full, step);
    s
}
