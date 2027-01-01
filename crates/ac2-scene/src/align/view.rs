//! The alignment view of a transfer pane: the phase difference of the two systems as
//! measured and as aligned (top), how fully they add as measured and as aligned (bottom),
//! the band they were aligned in as a gentle hint in both, and the readout above. The
//! shared frequency cursor reads all four curves on the cursor values' plate.

use ac2_proto::model::{AlignBand, AlignCurves, AlignState};

use super::{Readout, readout};
use crate::axis::{self, Axis, Range};
use crate::banner::{BannerRow, Status};
use crate::canvas::{self, Canvas, Margins, PANE_GAP, anchor, cut_to, gapped, label};
use crate::format;
use crate::plate::{self, PlateBox};
use crate::primitives::{
    Anchor, Color, FillRect, HAlign, Polyline, Rect, Scene, Stroke, VAlign, Viewport,
};
use crate::theme::Theme;
use crate::view::{Style, ViewState};

/// The summation axis, dB: 0 is full addition, a −30 dB dip is as deep as a cancellation
/// needs to read as one.
const SUM_RANGE: Range = Range::new(-30.0, 3.0);

/// One alignment channel's newest frame, its systems named.
#[derive(Clone, Copy, Debug)]
pub struct Shown<'a> {
    /// The systems' names, A and B.
    pub a: &'a str,
    pub b: &'a str,
    pub band: AlignBand,
    pub state: &'a AlignState,
    pub curves: &'a AlignCurves,
    pub freqs: &'a [f64],
    /// The math trace's colour (the aligned curves); the as-measured ones are dim.
    pub color: Color,
}

/// What the view draws.
#[derive(Clone, Copy, Debug)]
pub enum Content<'a> {
    Shown(Shown<'a>),
    /// Nothing to draw: why (`No alignment in Sub's group — Alt+M aligns two transfer
    /// curves`).
    Empty(&'a str),
}

/// The two plots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlignPlot {
    Phase,
    Summation,
}

/// What the frequency cursor reads of the four curves, at their column nearest to it.
#[derive(Clone, Debug, PartialEq)]
pub struct AlignCursor {
    /// The column read, Hz.
    pub freq_hz: f64,
    /// `1.00 kHz`.
    pub freq: String,
    /// `as measured  +120°  −9.5 dB`: the phase difference and the summation.
    pub measured: String,
    /// `aligned  +3°  −0.1 dB`.
    pub aligned: String,
}

/// The cursor's reading of `curves` on `freqs` at `hz` on the frequency axis `axis`; `None` without a column.
pub fn cursor_reading(
    curves: &AlignCurves,
    freqs: &[f64],
    hz: f64,
    axis: &crate::axis::Mapping,
) -> Option<AlignCursor> {
    let i = crate::grid::nearest_on_axis(freqs.iter().copied().enumerate(), hz, axis)?;
    let at = |v: &[f32]| v.get(i).map_or(f64::NAN, |x| f64::from(*x));
    let row = |name: &str, phase: &[f32], sum: &[f32]| {
        format!(
            "{name}  {}  {}",
            format::phase_readout(at(phase)),
            format::db_readout(at(sum))
        )
    };
    Some(AlignCursor {
        freq_hz: freqs[i],
        freq: format::freq_readout(freqs[i]),
        measured: row(MEASURED, &curves.phase_before, &curves.sum_before),
        aligned: row(ALIGNED, &curves.phase_after, &curves.sum_after),
    })
}

/// The two curves of each plot, as the key and the cursor values name them.
const MEASURED: &str = "as measured";
const ALIGNED: &str = "aligned";

/// The view, as data plus the scene.
#[derive(Clone, Debug, PartialEq)]
pub struct AlignScene {
    pub scene: Scene,
    pub x_axis: Axis,
    pub plots: Vec<(AlignPlot, Rect)>,
    /// The readout as drawn; `None` while empty.
    pub readout: Option<Readout>,
    /// Plot titles as drawn.
    pub titles: Vec<String>,
    /// The empty view's text.
    pub empty: Option<String>,
    pub banners: Vec<BannerRow>,
    /// The frequency cursor's reading, when the cursor is on and curves are drawn.
    pub cursor: Option<AlignCursor>,
    /// The plate the cursor's reading is on.
    pub readout_box: Option<PlateBox>,
}

impl AlignScene {
    /// The plates the operator moves.
    pub fn plates(&self) -> Vec<PlateBox> {
        self.readout_box.into_iter().collect()
    }
}

fn band_hint(c: &mut Canvas, plot: Rect, x: &Axis, band: AlignBand, theme: &Theme) {
    let (x0, x1) = (x.mapping.to_px(band.lo_hz.0), x.mapping.to_px(band.hi_hz.0));
    let (l, r) = (x0.max(plot.x), x1.min(plot.right()));
    if r > l {
        c.base.rects.push(FillRect::clipped(
            Rect::new(l, plot.y, r - l, plot.h),
            theme.unresolved_shade,
            plot,
        ));
    }
    for e in [x0, x1] {
        if e > plot.x + 0.5 && e < plot.right() - 0.5 {
            c.base.polylines.push(Polyline::clipped(
                vec![[e, plot.y], [e, plot.bottom()]],
                theme.unresolved_edge,
                plot,
            ));
        }
    }
}

fn curve(c: &mut Canvas, plot: Rect, xs: &[f32], y: &Axis, v: &[f32], stroke: Stroke, wraps: bool) {
    let ys: Vec<f32> = v
        .iter()
        .map(|&d| {
            if d.is_finite() {
                y.mapping.to_px(f64::from(d))
            } else {
                f32::NAN
            }
        })
        .collect();
    // A wrapped phase jumping by more than half a turn is the wrap, not a slope.
    let (points, _) = gapped(xs, &ys, None, |p, i| wraps && (v[i] - v[p]).abs() > 180.0);
    if points.len() > 1 {
        c.data
            .polylines
            .push(Polyline::clipped(points, stroke, plot));
    }
}

/// The two swatches at a plot's top right: dim `as measured`, coloured `aligned`; where the key
/// starts, x.
fn key(c: &mut Canvas, plot: Rect, color: Color, theme: &Theme) -> f32 {
    let font = theme.small_font_size;
    let mut x = plot.right() - 8.0;
    let y = plot.y + 4.0 + font / 2.0;
    for (text, col) in [(ALIGNED, color), (MEASURED, theme.text_dim)] {
        let w = canvas::text_width(text, font);
        x -= w;
        c.overlay.labels.push(label(
            text,
            [x, y],
            anchor(HAlign::Left, VAlign::Center),
            font,
            theme.text,
        ));
        x -= 22.0;
        crate::tf::legend_swatch(&mut c.overlay, x, y, 16.0, col, false, Some(plot), theme);
        x -= 10.0;
    }
    x
}

/// The alignment view of `content` at `size`.
pub fn alignment_scene(
    content: &Content<'_>,
    status: &Status,
    view: &ViewState,
    theme: &Theme,
    size: Viewport,
) -> AlignScene {
    let style = Style {
        chrome: view.chrome,
        theme,
    };
    let mut c = Canvas::of(size, theme, view.naked());
    let m = Margins::of(view);
    let plot_x = m.left;
    let plot_w = (size.width - m.left - m.right).max(1.0);
    let strip = canvas::banner_strip(&mut c, status, plot_x, plot_w, size, view.naked(), theme);
    let x_axis = axis::freq_axis(view.freq.range(), plot_x, plot_x + plot_w);
    let mut top = strip.rect.bottom() + m.top;
    let (shown, empty) = match content {
        Content::Shown(s) => (Some(s), None),
        Content::Empty(why) => (None, Some((*why).to_string())),
    };
    let ro = shown.map(|s| readout(s.state, s.a, s.b, s.band, view.temperature_c));
    if let Some(r) = &ro {
        let big = theme.font_size;
        let small = theme.small_font_size;
        c.overlay.labels.push(label(
            cut_to(&r.headline, plot_w, big),
            [plot_x, top],
            Anchor::TOP_LEFT,
            big,
            if r.fit { theme.text } else { theme.text_dim },
        ));
        top += big * 1.45;
        // The headline is the alignment's answer, the picture's own value; the lines
        // under it qualify it and go with the caption.
        for line in r.lines.iter().filter(|_| view.chrome.caption()) {
            c.overlay.labels.push(label(
                cut_to(line, plot_w, small),
                [plot_x, top],
                Anchor::TOP_LEFT,
                small,
                theme.text_dim,
            ));
            top += small * 1.4;
        }
        top += 4.0;
    }
    let bottom = size.height - m.bottom;
    let h = ((bottom - top - PANE_GAP) / 2.0).max(1.0);
    let phase_plot = Rect::new(plot_x, top, plot_w, h);
    let sum_plot = Rect::new(plot_x, top + h + PANE_GAP, plot_w, h);
    let names = shown.map_or(("A".to_string(), "B".to_string()), |s| {
        (s.a.to_string(), s.b.to_string())
    });
    let titles = vec![
        format!("phase difference {} − {} (°)", names.0, names.1),
        "summation (dB, 0 = they add fully)".to_string(),
    ];
    let y_phase = axis::phase_axis(Range::new(-180.0, 180.0), phase_plot.bottom(), phase_plot.y);
    let y_sum = axis::linear_axis(SUM_RANGE, sum_plot.bottom(), sum_plot.y, "dB");
    canvas::pane_frame(
        &mut c, phase_plot, &x_axis, &y_phase, false, &titles[0], style,
    );
    canvas::pane_frame(&mut c, sum_plot, &x_axis, &y_sum, true, &titles[1], style);
    let zero = Stroke::solid(theme.text_dim, 1.0);
    canvas::hline(&mut c, phase_plot, y_phase.mapping.to_px(0.0), zero);
    canvas::hline(&mut c, sum_plot, y_sum.mapping.to_px(0.0), zero);
    if let Some(s) = shown {
        band_hint(&mut c, phase_plot, &x_axis, s.band, theme);
        band_hint(&mut c, sum_plot, &x_axis, s.band, theme);
        let xs: Vec<f32> = s.freqs.iter().map(|f| x_axis.mapping.to_px(*f)).collect();
        let dim = Stroke::solid(theme.text_dim, theme.trace_width);
        let bright = Stroke::solid(s.color, theme.trace_width * 1.5);
        let cv = s.curves;
        curve(
            &mut c,
            phase_plot,
            &xs,
            &y_phase,
            &cv.phase_before,
            dim,
            true,
        );
        curve(
            &mut c,
            phase_plot,
            &xs,
            &y_phase,
            &cv.phase_after,
            bright,
            true,
        );
        curve(&mut c, sum_plot, &xs, &y_sum, &cv.sum_before, dim, false);
        curve(&mut c, sum_plot, &xs, &y_sum, &cv.sum_after, bright, false);
    }
    // On the top plot's title line, right, as every plot's caption is: left of the key to
    // the two curves, which holds that line's right end.
    let key_left = match shown {
        Some(s) if view.chrome.labels() => key(&mut c, phase_plot, s.color, theme),
        _ => phase_plot.right(),
    };
    let title_end = phase_plot.x + 6.0 + canvas::text_width(&titles[0], theme.small_font_size);
    let line = Rect::new(
        phase_plot.x,
        phase_plot.y,
        (key_left - phase_plot.x).max(0.0),
        phase_plot.h,
    );
    crate::caption::draw(
        &mut c.base,
        &crate::caption::Caption::of_inputs(&status.inputs),
        line,
        title_end,
        view.chrome,
        theme,
    );
    let cursor = shown.and_then(|s| {
        let hz = view.cursor_hz.filter(|_| view.chrome.cursor())?;
        cursor_reading(s.curves, s.freqs, hz, &x_axis.mapping)
    });
    let readout_box = cursor.as_ref().zip(shown).map(|(cur, s)| {
        // Under the plate: the line runs behind it, never through its text.
        for p in [phase_plot, sum_plot] {
            canvas::upright(&mut c.data, p, &x_axis.mapping, cur.freq_hz, theme.cursor);
        }
        // The plate moves over both plots; placed by the scene it hangs under the key.
        let area = Rect::new(
            plot_x,
            phase_plot.y,
            plot_w,
            sum_plot.bottom() - phase_plot.y,
        );
        plate::readout(
            &mut c.overlay,
            &[
                (cur.freq.clone(), theme.text),
                (cur.measured.clone(), theme.text_dim),
                (cur.aligned.clone(), s.color),
            ],
            area,
            &[],
            &view.plates.readout,
            view.plate_hover,
            theme,
        )
    });
    // The reason nothing is drawn stands for the picture in a window, at every step;
    // drawn naked the pane is simply empty.
    if let Some(why) = &empty {
        let font = theme.font_size;
        c.overlay.labels.push(label(
            cut_to(why, plot_w - 12.0, font),
            [plot_x + plot_w / 2.0, phase_plot.bottom() + PANE_GAP / 2.0],
            anchor(HAlign::Center, VAlign::Center),
            font,
            theme.text_dim,
        ));
    }
    AlignScene {
        scene: c.into_scene(size),
        x_axis,
        plots: vec![
            (AlignPlot::Phase, phase_plot),
            (AlignPlot::Summation, sum_plot),
        ],
        readout: ro,
        titles,
        empty,
        banners: strip.rows,
        cursor,
        readout_box,
    }
}
