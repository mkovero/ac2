//! Which spike of the 3D view a pointer is on. Rows behind show through the gaps, so the
//! pick is the spike the pixel under the pointer shows; the view marks it while the
//! pointer is over the picture ([`Spectrograph3dScene::hover`]), and a click puts the
//! cursor on it. The cursor is then that cell's frame: it moves back with its row as newer
//! frames arrive.

use super::scene::Projector;
use super::*;

/// What a click needs of the picture it lands on: the projection and the rows' places.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PickFrame {
    pub view_proj: ViewProj,
    pub plot: Rect,
    /// How far the front row stood back, rows ([`DrawnRows::phase`]).
    pub phase: f32,
    /// The front row's absolute bucket number, wrapped ([`DrawnRows::newest_id`]): where in
    /// its cell each spike stands ([`spike_foot`]).
    pub newest_id: u32,
    /// The level range the heights span, as stored (the display offset taken off).
    pub range: [f64; 2],
    /// The spike target's resolution: how wide the spikes are drawn.
    pub tier: SkylineTier,
}

/// A pointer over the 3D picture: where, in plot pixels (the scene's logical pixels), and
/// how many display pixels make one of them (the spikes' width is set in display pixels).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pointer3d {
    pub pos: [f32; 2],
    pub px_per_pt: f32,
}

/// A picked cell: its column's centre frequency and its row's middle age, seconds before
/// the newest frame, and that moment as audio time (what the cursor holds,
/// [`crate::view::SpectrographView::cursor_at_s`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Picked {
    pub hz: f64,
    pub before_s: f64,
    pub at_s: f64,
    /// The cell: its column and how many rows back from the newest.
    pub cell: (usize, usize),
}

/// How near a spike the pointer must be, pixels: about a spike's width either side and
/// a little more, small enough not to reach the next column on a wide pane.
pub const PICK_PX: f32 = 6.0;

/// Spikes this near alike, pixels, are both under the pointer.
const TIE_PX: f32 = 1.0;

/// How far past a spike's edge its light reaches, spike target pixels: the renderer's box
/// filter takes in the half pixel around the pixel centre and widens the spike a quarter
/// pixel more.
const COVER_PAD: f32 = 0.75;

/// The spike of skyline `sk`, drawn by `f`, that the pointer `at` is on. The renderer
/// composites spikes by their maximum, the level (the colour) apart from the light, so the
/// pixel shows the highest spike covering it whatever stands in front: of the spikes
/// covering the pointer, the highest, then the brightest there (of one colour, the
/// brighter is the one seen), then the nearer the eye. Off every spike's body, the spike
/// nearest within [`PICK_PX`]: of spikes as near, the one whose tip is nearer the pointer
/// (a level is read at the tip), then the one nearer the eye. `None` off every spike.
pub fn pick(f: &PickFrame, sk: &Skyline, at: Pointer3d) -> Option<Picked> {
    pick_in(f, sk, at, true)
}

/// [`pick`], ruling out far blocks first ([`block_far`]) when `cull`: the same pick either
/// way, which the tests hold it to.
pub(super) fn pick_in(f: &PickFrame, sk: &Skyline, at: Pointer3d, cull: bool) -> Option<Picked> {
    let pos = at.pos;
    let (cols, rows) = (sk.cols(), sk.rows());
    let spans = f.range[1].partial_cmp(&f.range[0]) == Some(std::cmp::Ordering::Greater);
    if cols == 0 || rows == 0 || !spans {
        return None;
    }
    let pj = Projector::new(f.view_proj, f.plot);
    let look = Look::of(f, at.px_per_pt);
    // Covering the pointer: (level step, light, depth from the eye, column, row back).
    let mut on: Option<(u8, f32, f64, usize, usize)> = None;
    // Near it: (distance to the spike, to its tip, depth from the eye, column, row back).
    let mut near: Option<(f32, f32, f64, usize, usize)> = None;
    for j in 0..rows {
        let Some(row) = sk.row_back(j) else { continue };
        let row = &row[..cols.min(row.len())];
        for (b, block) in row.chunks(BLOCK).enumerate() {
            if cull && block_far(f, &pj, (cols, rows), (b * BLOCK, block, j), pos) {
                continue;
            }
            for (i, &v) in block.iter().enumerate() {
                let col = b * BLOCK + i;
                let Some((foot, tip)) = spike(f, cols, rows, col, j, v) else {
                    continue;
                };
                let (Some(a), Some(b)) = (pj.point(foot), pj.point(tip)) else {
                    continue;
                };
                let d = to_segment(pos, a, b);
                if d > PICK_PX {
                    continue;
                }
                let w = f.view_proj.clip(foot)[3];
                let next = [foot[0] + 2.0 * FLOOR_HALF_W / cols as f64, foot[1], foot[2]];
                if let Some(nb) = pj.point(next)
                    && d <= look.half_width(dist(a, nb)) + COVER_PAD / look.scale
                {
                    let n = level(f, v);
                    let light = look.light(n, foot, w, along(pos, a, b), dist(a, b));
                    // Two spikes in one step of the renderer's 8-bit level target show one colour.
                    let n = (n * 255.0).round() as u8;
                    let better = on.is_none_or(|(bn, bl, bw, _, _)| {
                        n > bn || (n == bn && (light > bl || (light == bl && w < bw)))
                    });
                    if better {
                        on = Some((n, light, w, col, j));
                    }
                }
                let t = dist(pos, b);
                let better = near.is_none_or(|(bd, bt, bw, _, _)| {
                    d < bd - TIE_PX
                        || (d <= bd + TIE_PX && (t < bt - TIE_PX || (t <= bt + TIE_PX && w < bw)))
                });
                if better {
                    near = Some((d, t, w, col, j));
                }
            }
        }
    }
    let (col, j) = match (on, near) {
        (Some((_, _, _, col, j)), _) | (None, Some((_, _, _, col, j))) => (col, j),
        (None, None) => return None,
    };
    let before_s = row_age(sk, j);
    Some(Picked {
        hz: col_hz(sk, col)?,
        before_s,
        at_s: sk.newest_end_s()? - before_s,
        cell: (col, j),
    })
}

/// Columns a pick tests together: every spike of a block stands inside one box, whose eight
/// corners are projected against the block's two points (foot and tip) a spike.
pub(super) const BLOCK: usize = 16;

/// Whether every spike of `block` (its first column `col0`, `j` rows back, in a skyline of
/// `cols` × `rows`) is surely farther than [`PICK_PX`] from `pos`. The spikes stand inside
/// the box over the block's cells (the scatter keeps each inside its cell) up to the
/// tallest; with the whole box before the eye its projection lies within its corners'
/// projected hull, so a pointer that far from the corners' bounds is that far from every
/// spike. A box reaching behind the eye is never ruled out. The pick walks every cell of a
/// grid of up to 768 × 576 while the pointer hovers, every frame: most blocks are ruled
/// out here, eight projections for a block whose spikes would take thirty-two.
pub(super) fn block_far(
    f: &PickFrame,
    pj: &Projector,
    (cols, rows): (usize, usize),
    (col0, block, j): (usize, &[f32], usize),
    pos: [f32; 2],
) -> bool {
    let top = block
        .iter()
        .filter(|v| v.is_finite())
        .fold(f32::NEG_INFINITY, |a, &v| a.max(v));
    if !top.is_finite() {
        return true;
    }
    let n = super::spike_height(f64::from(top), f.range[0], f.range[1]);
    if n <= 0.0 {
        return true;
    }
    let pitch = 2.0 * FLOOR_HALF_W / cols.max(1) as f64;
    let depth = FLOOR_DEPTH / rows.max(1) as f64;
    let z = j as f64 + f64::from(f.phase);
    let (x0, x1) = (
        -FLOOR_HALF_W + col0 as f64 * pitch,
        -FLOOR_HALF_W + (col0 + block.len()) as f64 * pitch,
    );
    let (z0, z1) = ((z - 0.5) * depth, (z + 0.5) * depth);
    let (mut lo, mut hi) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
    for x in [x0, x1] {
        for y in [0.0, MAX_HEIGHT * n] {
            for z in [z0, z1] {
                let Some(p) = pj.point([x, y, z]) else {
                    return false;
                };
                for a in 0..2 {
                    lo[a] = lo[a].min(p[a]);
                    hi[a] = hi[a].max(p[a]);
                }
            }
        }
    }
    // A pixel's slack over the f32 rounding of the corners.
    let reach = PICK_PX + 1.0;
    (0..2).any(|a| pos[a] < lo[a] - reach || pos[a] > hi[a] + reach)
}

/// The level `v` (as stored) of a spike as a share of the picture's level range, as its
/// colour shows it: saturated at the range top (the height carries the rest).
fn level(f: &PickFrame, v: f32) -> f32 {
    ((f64::from(v) - f.range[0]) / (f.range[1] - f.range[0])).clamp(0.0, 1.0) as f32
}

/// The renderer's spike look ([`LOOK`]) at the picture's tier and display density. The
/// look's widths are in the spike target's pixels: the display's at Full, half as many at
/// Lite; on a display of 2 pixels a point a spike is half as wide in plot pixels.
struct Look {
    /// How many spike target pixels to a plot pixel.
    scale: f32,
    /// Display pixels to a plot pixel (the tip's cap is set in display pixels).
    ppp: f32,
    width_px: [f32; 2],
    /// Clip depth of the floor's nearest corner, where the depth fade starts.
    nearest: f64,
}

impl Look {
    fn of(f: &PickFrame, px_per_pt: f32) -> Self {
        let (down, width_px) = match f.tier {
            SkylineTier::Full => (1.0, LOOK.width_px),
            SkylineTier::Lite | SkylineTier::Bare => (0.5, LITE_WIDTH_PX),
        };
        let (hw, d) = (FLOOR_HALF_W, FLOOR_DEPTH);
        let nearest = [[-hw, 0.0, 0.0], [hw, 0.0, 0.0], [-hw, 0.0, d], [hw, 0.0, d]]
            .into_iter()
            .map(|p| f.view_proj.clip(p)[3])
            .fold(f64::INFINITY, f64::min);
        let ppp = if px_per_pt.is_finite() && px_per_pt > 0.0 {
            px_per_pt
        } else {
            1.0
        };
        Self {
            scale: down * ppp,
            ppp,
            width_px,
            nearest,
        }
    }

    /// Half a spike's width, plot pixels, for a column pitch of `pitch` plot pixels.
    fn half_width(&self, pitch: f32) -> f32 {
        let w = (LOOK.width_share * pitch * self.scale).clamp(self.width_px[0], self.width_px[1]);
        w / self.scale / 2.0
    }

    /// The light of a spike at level `n` (a share of the range), foot `foot` at clip depth `w`,
    /// `along` pixels up its `len` pixels: a steep body, a bright cap at the tip, faded by
    /// age along the floor and by depth beyond the floor's nearest point.
    fn light(&self, n: f32, foot: V3, w: f64, along: f32, len: f32) -> f32 {
        let fade = (-LOOK.age_fade * (foot[2] / FLOOR_DEPTH) as f32).exp()
            * (-LOOK.eye_fade * (w - self.nearest).max(0.0) as f32).exp();
        let light = (LOOK.level_floor + (1.0 - LOOK.level_floor) * n) * fade;
        let t = (along / len.max(1e-4)).clamp(0.0, 1.0);
        let body = if (len - along) * self.ppp <= LOOK.tip_px {
            LOOK.tip_gain
        } else {
            LOOK.foot + (1.0 - LOOK.foot) * t.powf(LOOK.body_pow)
        };
        (body * light).min(1.0)
    }
}

/// The cell the cursor (`hz`, `before_s` seconds before the newest frame) is in: its
/// column and how many rows back from the newest. `None` outside the span or the ring.
pub fn cell_at(sk: &Skyline, hz: f64, before_s: f64) -> Option<(usize, usize)> {
    let (lo, hi) = sk.span_hz()?;
    let cols = sk.cols();
    if cols == 0 || !(lo..=hi).contains(&hz) || !before_s.is_finite() || before_s < 0.0 {
        return None;
    }
    let col = (((hz / lo).ln() / (hi / lo).ln() * cols as f64).floor() as usize).min(cols - 1);
    let row_s = sk.row_s();
    let newest = f64::from(sk.phase()) * row_s;
    let j = if before_s < newest || row_s <= 0.0 {
        0
    } else {
        ((before_s - newest) / row_s).floor() as usize + 1
    };
    (j < sk.rows()).then_some((col, j))
}

/// Centre frequency of column `col`, Hz (log-spaced columns).
pub fn col_hz(sk: &Skyline, col: usize) -> Option<f64> {
    let (lo, hi) = sk.span_hz()?;
    Some(lo * (hi / lo).powf((col as f64 + 0.5) / sk.cols().max(1) as f64))
}

/// Middle age of the row `j` rows back, seconds before the newest frame: the newest row
/// holds only the slots filled so far ([`Skyline::phase`]), each row behind a whole row.
pub fn row_age(sk: &Skyline, j: usize) -> f64 {
    let f = f64::from(sk.phase());
    let row_s = sk.row_s();
    if j == 0 {
        f * row_s / 2.0
    } else {
        (f + j as f64 - 0.5) * row_s
    }
}

/// The spike of the cell at column `col`, `j` rows back, level `v` (as stored), as the
/// renderer stands it: its foot on the floor and its tip. `None` for a cell without one
/// (no level, or at or under the range's floor).
pub(super) fn spike(
    f: &PickFrame,
    cols: usize,
    rows: usize,
    col: usize,
    j: usize,
    v: f32,
) -> Option<(V3, V3)> {
    if !v.is_finite() {
        return None;
    }
    let n = super::spike_height(f64::from(v), f.range[0], f.range[1]);
    if n <= 0.0 {
        return None;
    }
    let foot = spike_foot(cols, rows, (col, j), f64::from(f.phase), f.newest_id);
    Some((foot, [foot[0], MAX_HEIGHT * n, foot[2]]))
}

/// Distance from `p` to `q`, pixels.
fn dist(p: [f32; 2], q: [f32; 2]) -> f32 {
    (p[0] - q[0]).hypot(p[1] - q[1])
}

/// How far along the segment `a`–`b` the point nearest `p` is from `a`, pixels.
fn along(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let len = dist(a, b);
    if len <= 0.0 {
        return 0.0;
    }
    (((p[0] - a[0]) * (b[0] - a[0]) + (p[1] - a[1]) * (b[1] - a[1])) / len).clamp(0.0, len)
}

/// Distance from `p` to the segment `a`–`b`, pixels.
pub(super) fn to_segment(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len2 = dx * dx + dy * dy;
    let t = if len2 > 0.0 {
        (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let (x, y) = (a[0] + t * dx, a[1] + t * dy);
    ((p[0] - x).powi(2) + (p[1] - y).powi(2)).sqrt()
}
