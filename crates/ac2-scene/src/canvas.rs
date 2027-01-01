//! Shared drawing helpers for the builders: layer stack, pane frames, gap-aware polylines.

use crate::axis::{Axis, TickKind};
use crate::banner::{self, BannerStrip, Status};
use crate::primitives::{
    Anchor, Color, FillRect, Grid, GridAxis, GridKind, GridLine, HAlign, Label, Layer, Polyline,
    Rect, Scene, Stroke, VAlign, Viewport,
};
use crate::theme::Theme;
use crate::view::{Style, ViewState};

/// Layer order: base (backgrounds, grids, axis labels) → data (traces) → overlay (cursor,
/// legend, readouts) → banners (in their own strip above the plots, drawn last).
///
/// The data layer holds the measurement and nothing else: what a picture drawn naked
/// ([`ViewState::naked`]) keeps of a canvas is that layer over the pane's ground.
#[derive(Debug, Default)]
pub(crate) struct Canvas {
    pub base: Layer,
    pub data: Layer,
    pub overlay: Layer,
    pub banners: Layer,
    /// Drawn naked: [`Self::into_scene`] keeps the ground and the data layer alone.
    pub naked: bool,
}

impl Canvas {
    pub fn new(size: Viewport, theme: &Theme) -> Self {
        let mut c = Self::default();
        c.base.rects.push(FillRect::new(
            Rect::new(0.0, 0.0, size.width, size.height),
            theme.background,
        ));
        c
    }

    /// [`Self::new`] for a picture drawn naked or not.
    pub fn of(size: Viewport, theme: &Theme, naked: bool) -> Self {
        Self {
            naked,
            ..Self::new(size, theme)
        }
    }

    /// Where a reading's number goes: over the picture in a window, where it is read like
    /// the picture's other words; drawn naked it is the measurement and goes with the data.
    pub fn readings(&mut self) -> &mut Layer {
        if self.naked {
            &mut self.data
        } else {
            &mut self.overlay
        }
    }

    /// The scene of the four layers; drawn naked, the ground (the canvas's first fill)
    /// under the data layer, and nothing of the other layers: whatever a builder drew
    /// there is read, not measured.
    pub fn into_scene(self, size: Viewport) -> Scene {
        let layers = if self.naked {
            let ground = Layer {
                rects: self.base.rects.into_iter().take(1).collect(),
                ..Layer::default()
            };
            vec![ground, self.data]
        } else {
            vec![self.base, self.data, self.overlay, self.banners]
        };
        Scene {
            viewport: size,
            layers,
        }
    }
}

/// Margins around a plot rectangle: room for y labels on the left and x labels below.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Margins {
    pub left: f32,
    pub right: f32,
    pub top: f32,
    pub bottom: f32,
}

pub(crate) const MARGINS: Margins = Margins {
    left: 48.0,
    right: 12.0,
    top: 8.0,
    bottom: 22.0,
};

/// Nothing around the plot: the picture alone on the stage ([`ViewState::naked`]).
pub(crate) const NO_MARGINS: Margins = Margins {
    left: 0.0,
    right: 0.0,
    top: 0.0,
    bottom: 0.0,
};

impl Margins {
    /// The margins of a plot drawn under `view`: none when nothing is drawn around it on
    /// the stage, since room kept for absent labels would only shrink the picture.
    pub(crate) fn of(view: &ViewState) -> Self {
        Self::naked(view.naked())
    }

    /// [`Self::of`] for a pane whose view carries the stage and step itself.
    pub(crate) fn naked(naked: bool) -> Self {
        if naked { NO_MARGINS } else { MARGINS }
    }
}

/// Gap between stacked panes.
pub(crate) const PANE_GAP: f32 = 10.0;

/// Lays out and draws the banner strip for `status`, rows centred over `x .. x + w`. A
/// picture drawn `naked` on the stage has none: it is the measurement alone, and whatever
/// a banner says is read elsewhere.
#[allow(clippy::too_many_arguments)]
pub(crate) fn banner_strip(
    c: &mut Canvas,
    status: &Status,
    x: f32,
    w: f32,
    size: Viewport,
    naked: bool,
    theme: &Theme,
) -> BannerStrip {
    let shown = if naked {
        Vec::new()
    } else {
        banner::banners(status)
    };
    let strip = banner::banner_strip(&shown, x, w, size);
    banner::draw_banners(&mut c.banners, &strip.rows, theme);
    strip
}

/// The plot rectangle of a single-pane view: inside the margins, below the banner strip
/// (`top` is the strip's bottom edge).
pub(crate) fn plot_area(m: Margins, size: Viewport, top: f32, right: f32) -> Rect {
    Rect::new(
        m.left,
        top + m.top,
        (size.width - m.left - right).max(1.0),
        (size.height - top - m.top - m.bottom).max(1.0),
    )
}

pub(crate) fn label(
    text: impl Into<String>,
    pos: [f32; 2],
    anchor: Anchor,
    size: f32,
    color: Color,
) -> Label {
    Label::new(text, pos, anchor, size, color)
}

pub(crate) const fn anchor(h: HAlign, v: VAlign) -> Anchor {
    Anchor { h, v }
}

/// `text`, a reading written with `unit` (`−12.3 dBTP`), without it: what a picture drawn
/// naked keeps of it. Only that unit, after a space, goes; a reading written without it
/// (`—`, `−∞`, `< 20`) is kept whole.
pub(crate) fn without_unit<'a>(text: &'a str, unit: &str) -> &'a str {
    text.strip_suffix(unit)
        .and_then(|t| t.strip_suffix(' '))
        .filter(|t| !t.is_empty())
        .unwrap_or(text)
}

/// Generous width of a single-line label: no font metrics here, so 0.62 em per character
/// (wider than the bundled font's average advance), used to keep text blocks apart.
pub(crate) fn text_width(text: &str, size: f32) -> f32 {
    text.chars().count() as f32 * 0.62 * size
}

/// `text` cut to `width` with an ellipsis (no font metrics: [`text_width`]'s generous
/// advance per character).
pub(crate) fn cut_to(text: &str, width: f32, font: f32) -> String {
    if text_width(text, font) <= width {
        return text.to_string();
    }
    let n = (width / text_width("x", font)).floor() as usize;
    let mut s: String = text.chars().take(n.saturating_sub(1)).collect();
    s.push('…');
    s
}

/// Plot background, grid from both axes' ticks, y labels left of the plot, x labels below
/// it when `x_labels`, and the y-axis title inside the top-left corner; `chrome` leaves out
/// the grid, or the grid, the labels and the title.
pub(crate) fn pane_frame(
    c: &mut Canvas,
    plot: Rect,
    x: &Axis,
    y: &Axis,
    x_labels: bool,
    title: &str,
    style: Style,
) {
    let at = [plot.x + 6.0, plot.y + 4.0];
    pane_frame_at(c, plot, x, y, x_labels, title, at, style);
}

/// A level axis's gutter `gutter` in the gentle plot hints' grey, `shade` (0 to 1) of it:
/// the axis just moved to follow the content. No accent and nothing near the clip colours:
/// the axis numbers are the truth, the shade only says they just changed.
pub(crate) fn follow_shade(c: &mut Canvas, gutter: Rect, shade: f32, theme: &Theme) {
    if shade > 0.0 && gutter.w > 0.0 && gutter.h > 0.0 {
        c.base.rects.push(FillRect::new(
            gutter,
            theme.unresolved_shade.with_alpha(shade.min(1.0)),
        ));
    }
}

/// [`pane_frame`] with the title's top-left at `title_at`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn pane_frame_at(
    c: &mut Canvas,
    plot: Rect,
    x: &Axis,
    y: &Axis,
    x_labels: bool,
    title: &str,
    title_at: [f32; 2],
    style: Style,
) {
    let Style { chrome, theme } = style;
    c.base
        .rects
        .push(FillRect::new(plot, theme.plot_background));
    if chrome.grid() {
        grid(c, plot, x, y, theme);
    }
    if !chrome.labels() {
        return;
    }
    for t in &y.ticks {
        if let Some(text) = &t.label {
            c.base.labels.push(label(
                text.clone(),
                [plot.x - 5.0, t.pos],
                anchor(HAlign::Right, VAlign::Center),
                theme.small_font_size,
                theme.axis_text,
            ));
        }
    }
    if x_labels {
        for t in &x.ticks {
            if let Some(text) = &t.label {
                c.base.labels.push(label(
                    text.clone(),
                    [t.pos, plot.bottom() + 4.0],
                    anchor(HAlign::Center, VAlign::Top),
                    theme.small_font_size,
                    theme.axis_text,
                ));
            }
        }
    }
    c.base.labels.push(label(
        title,
        title_at,
        Anchor::TOP_LEFT,
        theme.small_font_size,
        theme.text_dim,
    ));
}

/// Grid lines at both axes' ticks.
fn grid(c: &mut Canvas, plot: Rect, x: &Axis, y: &Axis, theme: &Theme) {
    let mut lines = Vec::new();
    for (axis, ga) in [(x, GridAxis::X), (y, GridAxis::Y)] {
        for t in &axis.ticks {
            if !t.pos.is_finite() {
                continue;
            }
            lines.push(GridLine {
                axis: ga,
                pos: t.pos,
                kind: match t.kind {
                    TickKind::Major => GridKind::Major,
                    TickKind::Minor => GridKind::Minor,
                },
            });
        }
    }
    c.base.grids.push(Grid {
        rect: plot,
        lines,
        major: theme.grid_major,
        minor: theme.grid_minor,
    });
}

/// A horizontal reference line (0 dB, 0°) when `y` is inside the plot.
pub(crate) fn hline(c: &mut Canvas, plot: Rect, y: f32, stroke: Stroke) {
    if y.is_finite() && y >= plot.y && y <= plot.bottom() {
        c.base.polylines.push(Polyline::clipped(
            vec![[plot.x, y], [plot.right(), y]],
            stroke,
            plot,
        ));
    }
}

/// A vertical line across `plot` at `x` when inside it.
pub(crate) fn vline(layer: &mut Layer, plot: Rect, x: f32, stroke: Stroke) {
    if x.is_finite() && x >= plot.x && x <= plot.right() {
        layer.polylines.push(Polyline::clipped(
            vec![[x, plot.y], [x, plot.bottom()]],
            stroke,
            plot,
        ));
    }
}

/// A cursor's or a mark's line across `plot` at `v` on its axis `xm`, where the point it
/// reads stands; none off the axis.
pub(crate) fn upright(
    layer: &mut Layer,
    plot: Rect,
    xm: &crate::axis::Mapping,
    v: f64,
    stroke: Stroke,
) {
    if let Some(x) = xm.edge_px(xm.to_px(v)) {
        vline(layer, plot, x, stroke);
    }
}

/// The cursor mark's line: the cursor's colour, dashed so the two never read as one
/// another.
pub(crate) fn mark_stroke(theme: &Theme) -> Stroke {
    Stroke {
        dash: Some(crate::primitives::Dash {
            on: 4.0,
            off: 3.0,
            offset: 0.0,
        }),
        ..theme.cursor
    }
}

/// Points with gaps: a non-finite coordinate becomes one NaN break point (runs collapse);
/// `split(prev, cur)` can request an extra break between two finite neighbours (wrapped
/// phase jumps). Leading and trailing breaks are dropped. `alpha` (if given) follows the
/// points one-to-one.
pub(crate) fn gapped(
    xs: &[f32],
    ys: &[f32],
    alpha: Option<&[f32]>,
    split: impl Fn(usize, usize) -> bool,
) -> (Vec<[f32; 2]>, Vec<f32>) {
    let mut pts: Vec<[f32; 2]> = Vec::with_capacity(xs.len());
    let mut al: Vec<f32> = Vec::new();
    let mut last: Option<usize> = None;
    let push_break = |pts: &mut Vec<[f32; 2]>, al: &mut Vec<f32>| {
        if pts.last().is_some_and(|p| p[0].is_finite()) {
            pts.push([f32::NAN, f32::NAN]);
            if alpha.is_some() {
                al.push(0.0);
            }
        }
    };
    for i in 0..xs.len().min(ys.len()) {
        let ok = xs[i].is_finite() && ys[i].is_finite();
        if !ok {
            push_break(&mut pts, &mut al);
            last = None;
            continue;
        }
        if let Some(p) = last
            && split(p, i)
        {
            push_break(&mut pts, &mut al);
        }
        pts.push([xs[i], ys[i]]);
        if let Some(a) = alpha {
            al.push(a.get(i).copied().unwrap_or(1.0));
        }
        last = Some(i);
    }
    if pts.last().is_some_and(|p| !p[0].is_finite()) {
        pts.pop();
        if alpha.is_some() {
            al.pop();
        }
    }
    (pts, al)
}

/// Index range of columns worth drawing for an x range: those inside plus one neighbour on
/// each side so lines run to the plot edge.
pub(crate) fn visible_columns(freqs: &[f64], lo: f64, hi: f64) -> std::ops::Range<usize> {
    let first = freqs.iter().position(|f| *f >= lo).unwrap_or(freqs.len());
    let last = freqs.iter().rposition(|f| *f <= hi).map_or(0, |i| i + 1);
    let a = first.saturating_sub(1);
    let b = (last + 1).min(freqs.len());
    if a < b { a..b } else { 0..0 }
}

/// Fewest columns [`column_px`] remembers a run of: a band grid's few dozen logarithms
/// cost less than comparing and keeping them.
const PX_CACHE_MIN: usize = 1024;
/// Most runs [`column_px`] remembers: one per frequency axis and grid on screen.
const PX_CACHE: usize = 16;

/// Pixel x of each of `freqs` on `xm` ([`Mapping::to_px`]), shared: a curve redrawn every
/// display frame keeps its grid and its axis, and a 65 536-point FFT grid is 32 769
/// logarithms. A remembered run is given only for the same axis and the same frequencies,
/// value for value, so it is what computing it again would give.
pub(crate) fn column_px(freqs: &[f64], xm: &crate::axis::Mapping) -> std::sync::Arc<[f32]> {
    struct Run {
        xm: crate::axis::Mapping,
        freqs: Vec<f64>,
        px: std::sync::Arc<[f32]>,
    }
    static CACHE: std::sync::Mutex<Vec<Run>> = std::sync::Mutex::new(Vec::new());
    let px = || freqs.iter().map(|f| xm.to_px(*f)).collect();
    if freqs.len() < PX_CACHE_MIN {
        return px();
    }
    let mut cache = CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(r) = cache.iter().find(|r| r.xm == *xm && r.freqs == freqs) {
        return std::sync::Arc::clone(&r.px);
    }
    if cache.len() >= PX_CACHE {
        cache.remove(0);
    }
    let px: std::sync::Arc<[f32]> = px();
    cache.push(Run {
        xm: *xm,
        freqs: freqs.to_vec(),
        px: std::sync::Arc::clone(&px),
    });
    px
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Generous box around a label's text (no font metrics here): 0.62 em per character,
    /// 1.25 em per line.
    pub fn label_box(l: &Label) -> Rect {
        let lines: Vec<&str> = l.text.split('\n').collect();
        let w = lines
            .iter()
            .map(|s| text_width(s, l.size))
            .fold(0.0, f32::max);
        let h = lines.len() as f32 * 1.25 * l.size;
        let x = match l.anchor.h {
            HAlign::Left => l.pos[0],
            HAlign::Center => l.pos[0] - w / 2.0,
            HAlign::Right => l.pos[0] - w,
        };
        let y = match l.anchor.v {
            VAlign::Top => l.pos[1],
            VAlign::Center => l.pos[1] - h / 2.0,
            VAlign::Baseline => l.pos[1] - 0.95 * l.size,
            VAlign::Bottom => l.pos[1] - h,
        };
        Rect::new(x, y, w, h)
    }

    pub fn intersects(a: Rect, b: Rect) -> bool {
        a.x < b.right() && b.x < a.right() && a.y < b.bottom() && b.y < a.bottom()
    }

    /// No banner row overlaps any `areas` rect or any label outside the banner layer (axis
    /// labels, titles, legend, cursor readout).
    pub fn assert_banners_clear(scene: &Scene, rows: &[banner::BannerRow], areas: &[Rect]) {
        assert!(!rows.is_empty(), "test needs banners up");
        let (banners, rest) = scene.layers.split_last().expect("layers");
        assert_eq!(banners.rects.len(), rows.len());
        for r in rows {
            for a in areas {
                assert!(
                    !intersects(r.rect, *a),
                    "banner {:?} over area {a:?}",
                    r.text
                );
            }
            for l in rest.iter().flat_map(|layer| &layer.labels) {
                assert!(
                    !intersects(r.rect, label_box(l)),
                    "banner {:?} over label {:?}",
                    r.text,
                    l.text
                );
            }
        }
    }

    /// Runs of finite points in a gapped polyline.
    pub fn segments(points: &[[f32; 2]]) -> Vec<Vec<[f32; 2]>> {
        let mut out = vec![];
        let mut cur = vec![];
        for p in points {
            if p[0].is_finite() && p[1].is_finite() {
                cur.push(*p);
            } else if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
        }
        if !cur.is_empty() {
            out.push(cur);
        }
        out
    }

    #[test]
    fn nan_runs_collapse_to_one_break() {
        let xs = [0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
        let ys = [f32::NAN, 1.0, f32::NAN, f32::NAN, 4.0, 5.0, f32::NAN];
        let al = [0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7];
        let (p, a) = gapped(&xs, &ys, Some(&al), |_, _| false);
        assert_eq!(p.len(), 4);
        assert_eq!(a.len(), 4);
        assert!(p[1][0].is_nan());
        assert_eq!(
            segments(&p),
            vec![vec![[1.0, 1.0]], vec![[4.0, 4.0], [5.0, 5.0]]]
        );
        assert_eq!(a, vec![0.2, 0.0, 0.5, 0.6]);
    }

    #[test]
    fn split_inserts_break() {
        let xs = [0.0, 1.0, 2.0];
        let ys = [0.0, 1.0, 2.0];
        let (p, a) = gapped(&xs, &ys, None, |a, _| a == 1);
        assert_eq!(segments(&p).len(), 2);
        assert!(a.is_empty());
    }

    #[test]
    fn visible_range() {
        let f = [10.0, 20.0, 40.0, 80.0, 160.0];
        assert_eq!(visible_columns(&f, 25.0, 100.0), 1..5);
        assert_eq!(visible_columns(&f, 20.0, 40.0), 0..4);
        // Sparse columns either side of the range still give the crossing segment.
        assert_eq!(visible_columns(&[10.0, 10_000.0], 100.0, 200.0), 0..2);
        assert_eq!(visible_columns(&[], 100.0, 200.0), 0..0);
    }

    /// A remembered run of column pixels is the one computed, on each axis and grid asked.
    #[test]
    fn column_px_is_the_mapping_of_each_column() {
        use crate::axis::{Mapping, Range, Scale};
        let grid = |step: f64| -> Vec<f64> { (0..2048).map(|i| f64::from(i) * step).collect() };
        let axes = [
            Mapping::new(Range::new(20.0, 20_000.0), Scale::Log, 40.0, 900.0),
            Mapping::new(Range::new(20.0, 20_000.0), Scale::Log, 40.0, 700.0),
            Mapping::new(Range::new(100.0, 5_000.0), Scale::Log, 40.0, 900.0),
        ];
        for _ in 0..2 {
            for f in [grid(11.71875), grid(23.4375)] {
                for xm in &axes {
                    let want: Vec<f32> = f.iter().map(|v| xm.to_px(*v)).collect();
                    let got = column_px(&f, xm);
                    assert_eq!(got.len(), want.len());
                    // Column 0 is 0 Hz: no pixel on a log axis, NaN both ways.
                    assert!(
                        got.iter()
                            .zip(&want)
                            .all(|(a, b)| a.to_bits() == b.to_bits())
                    );
                }
            }
        }
        let xm = &axes[0];
        assert_eq!(
            &*column_px(&[100.0, 1000.0], xm),
            [xm.to_px(100.0), xm.to_px(1000.0)]
        );
    }
}
