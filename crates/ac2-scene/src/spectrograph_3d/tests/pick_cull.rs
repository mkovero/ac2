//! The pick's block cull ([`block_far`]) changes no pick: the culled and the plain walk
//! agree over every spike count's grid, every phase, wrapped row numbers, rows and cells
//! without data, spikes from none to past the height cap, cameras that look steeply, roll
//! or stand inside the box, a plot one pixel wide, and pointers near tips and off the plot;
//! and a block it rules out has no spike within reach.

use super::*;
use crate::spectrograph_3d::pick::{BLOCK, block_far, pick_in, spike, to_segment};
use crate::spectrograph_3d::scene::Projector;

const RANGE: [f64; 2] = [-80.0, 0.0];

/// A 1 s history (30 slots, so 31 ring rows at one slot a row): some slots empty, the rest
/// cycling bins through no level, the range bottom, under it, inside, over the top, the
/// height cap and past it, in runs a few bins long so whole columns take each.
fn history() -> SpectrographHistory {
    let mut h = SpectrographHistory::new(1);
    let mut f = Feed::new(&log_bins());
    let top = RANGE[0] + HEIGHT_CAP * (RANGE[1] - RANGE[0]);
    let levels = [
        f64::NAN,
        RANGE[0],
        RANGE[0] - 20.0,
        -40.0,
        10.0,
        top,
        top + 100.0,
    ];
    for slot in 0..h.slots() as u64 {
        if slot % 7 == 3 {
            continue;
        }
        let l: Vec<f32> = (0..f.edges.len())
            .map(|i| levels[(i / 5 + slot as usize * 3) % levels.len()] as f32)
            .collect();
        f.push_with(&mut h, slot, &l, None);
    }
    h
}

/// The cameras: as the view stands, over the lake (the mirror's stage), steep and turned,
/// rolled in the screen, and so close that the box reaches behind the eye.
fn cameras(aspect: f64) -> Vec<(&'static str, ViewProj)> {
    let default = Pose::from(SpectrumCamera::DEFAULT);
    let steep = Pose {
        yaw_deg: 35.0,
        pitch_deg: 80.0,
        zoom_step: 0.0,
    };
    let roll = |vp: ViewProj, deg: f64| {
        let (s, c) = deg.to_radians().sin_cos();
        let [x, y, z, w] = vp.m;
        let m = [
            std::array::from_fn(|j| c * x[j] - s * y[j]),
            std::array::from_fn(|j| s * x[j] + c * y[j]),
            z,
            w,
        ];
        ViewProj { m, ..vp }
    };
    let floor = view_proj(default, aspect, Stage::Floor);
    vec![
        ("default", floor),
        ("lake", view_proj(default, aspect, Stage::Lake)),
        ("steep", view_proj(steep, aspect, Stage::Floor)),
        ("rolled", roll(floor, 25.0)),
        (
            "close",
            crate::spectrograph_3d::camera::view_proj_at(default, 0.35, aspect, 0.0, Stage::Floor),
        ),
    ]
}

/// Pointers: a lattice over and past the plot, and around sampled spikes' tips at
/// [`PICK_PX`] ± 1.
fn pointers(f: &PickFrame, sk: &Skyline) -> Vec<[f32; 2]> {
    let p = f.plot;
    let mut out = Vec::new();
    for i in 0..5 {
        for j in 0..4 {
            out.push([
                p.x - 0.2 * p.w + 1.4 * p.w * i as f32 / 4.0,
                p.y - 0.2 * p.h + 1.4 * p.h * j as f32 / 3.0,
            ]);
        }
    }
    let pj = Projector::new(f.view_proj, f.plot);
    let (cols, rows) = (sk.cols(), sk.rows());
    let cells = [(cols / 3, 0), (cols / 2 + 1, 1), (cols - 1, rows / 2)];
    for (col, j) in cells {
        let Some(row) = sk.row_back(j) else { continue };
        let Some((_, top)) = spike(f, cols, rows, col, j, row[col]) else {
            continue;
        };
        let Some(t) = pj.point(top) else { continue };
        for d in [PICK_PX - 1.0, PICK_PX + 1.0] {
            out.extend([[t[0] + d, t[1]], [t[0], t[1] - d]]);
        }
        out.push(t);
    }
    out
}

/// Every block `block_far` rules out for `pos` has no spike within [`PICK_PX`] of it.
fn ruled_out_blocks_are_far(f: &PickFrame, sk: &Skyline, pos: [f32; 2], what: &str) {
    let pj = Projector::new(f.view_proj, f.plot);
    let (cols, rows) = (sk.cols(), sk.rows());
    for j in 0..rows {
        let Some(row) = sk.row_back(j) else { continue };
        for (b, block) in row[..cols].chunks(BLOCK).enumerate() {
            if !block_far(f, &pj, (cols, rows), (b * BLOCK, block, j), pos) {
                continue;
            }
            for (i, &v) in block.iter().enumerate() {
                let col = b * BLOCK + i;
                let Some((foot, tip)) = spike(f, cols, rows, col, j, v) else {
                    continue;
                };
                if let (Some(a), Some(t)) = (pj.point(foot), pj.point(tip)) {
                    let d = to_segment(pos, a, t);
                    assert!(d > PICK_PX, "{what}: ({col}, {j}) at {d} px of {pos:?}");
                }
            }
        }
    }
}

#[test]
fn the_cull_changes_no_pick() {
    use SpikeCount as C;
    let h = history();
    let grids = [
        (SkylineTier::Full, C::X16, 768),
        (SkylineTier::Full, C::X8, 543),
        (SkylineTier::Full, C::X4, 384),
        (SkylineTier::Full, C::X2, 272),
        (SkylineTier::Full, C::Half, 136),
        (SkylineTier::Full, C::Quarter, 96),
        (SkylineTier::Lite, C::X4, 256),
    ];
    let plots = [
        Rect::new(0.0, 0.0, 800.0, 500.0),
        Rect::new(10.0, 10.0, 1.0, 300.0),
    ];
    let phases = [0.0, 0.01, 0.5, 0.99];
    let ids = [0, u32::MAX];
    let (mut n, mut picked) = (0, 0);
    for (tier, count, cols) in grids {
        let mut sk = Skyline::default();
        sk.update(&h, full_range(), tier, count);
        assert_eq!(sk.cols(), cols, "{count:?}");
        assert!(sk.ring().iter().any(Option::is_none), "rows without data");
        for plot in plots {
            for (cam, vp) in cameras(f64::from(plot.w / plot.h)) {
                // Each phase with each row number across the cameras.
                let i = n;
                n += 1;
                let f = PickFrame {
                    view_proj: vp,
                    plot,
                    phase: phases[i % phases.len()],
                    newest_id: ids[(i / phases.len()) % ids.len()],
                    range: RANGE,
                    tier,
                };
                for pos in pointers(&f, &sk) {
                    let what = format!("{count:?} {tier:?} {cam} plot {} wide", plot.w);
                    let at = Pointer3d {
                        pos,
                        px_per_pt: 1.0,
                    };
                    let culled = pick_in(&f, &sk, at, true);
                    assert_eq!(culled, pick_in(&f, &sk, at, false), "{what} at {pos:?}");
                    picked += usize::from(culled.is_some());
                    ruled_out_blocks_are_far(&f, &sk, pos, &what);
                }
            }
        }
    }
    // The pointers reach spikes, not only empty field.
    assert!(picked > 50, "{picked} picks");
}
