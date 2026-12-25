//! What peak tracking draws the same way on every plot that tracks: a peak's box and a
//! dip's triangle with their ranks, and the list of `max` and `min` rows on the peak
//! list's plate at the plot's bottom right.

use crate::canvas::{Canvas, anchor, label};
use crate::legend::INSET;
use crate::plate::{Metrics, PlateBox, PlateKind, PlatePlace};
use crate::primitives::{Color, HAlign, Polyline, Rect, Stroke, VAlign};
use crate::spectrum::peaks::Extreme;
use crate::theme::Theme;
use crate::view::ViewState;

/// Half the side of a peak's box, logical pixels: big enough to find on a busy curve,
/// small enough that marks a sixth of an octave apart, the closest the daemon leaves them,
/// do not touch on a wide pane.
pub(crate) const BOX_HALF: f32 = 4.0;

/// Half the width of a dip's triangle, logical pixels: as wide as a peak's box with its
/// stroke.
pub(crate) const TRIANGLE_HALF: f32 = 4.5;

/// The half-size of the mark of an extreme of kind `dir`.
pub(crate) fn half(dir: Extreme) -> f32 {
    match dir {
        Extreme::Max => BOX_HALF,
        Extreme::Min => TRIANGLE_HALF,
    }
}

/// The square of half-side `half` around the point (`x`, `y`) of a marked extreme, when
/// the point is on `plot` and `marks` (T) draws peak marks at all.
pub(crate) fn mark_rect(x: f32, y: f32, half: f32, plot: Rect, marks: bool) -> Option<Rect> {
    let inside = marks
        && x.is_finite()
        && y.is_finite()
        && x >= plot.x
        && x <= plot.right()
        && y >= plot.y
        && y <= plot.bottom();
    inside.then(|| Rect::new(x - half, y - half, 2.0 * half, 2.0 * half))
}

/// The mark of the extreme ranked `rank` in `m`, the same on every plot that tracks: a
/// peak is a box, a dip a triangle pointing down (the curve turns upward there), so a mark
/// reads as a peak or a dip without the list; the rank, beyond the mark away from the
/// curve, ties it to its row in the list.
pub(crate) fn mark(
    c: &mut Canvas,
    m: Rect,
    rank: usize,
    dir: Extreme,
    color: Color,
    plot: Rect,
    theme: &Theme,
) {
    let x = m.x + m.w / 2.0;
    let points = match dir {
        Extreme::Max => vec![
            [m.x, m.y],
            [m.right(), m.y],
            [m.right(), m.bottom()],
            [m.x, m.bottom()],
            [m.x, m.y],
        ],
        Extreme::Min => vec![
            [x, m.bottom()],
            [m.right(), m.y],
            [m.x, m.y],
            [x, m.bottom()],
        ],
    };
    c.overlay
        .polylines
        .push(Polyline::clipped(points, Stroke::solid(color, 1.5), plot));
    let font = theme.small_font_size;
    // Above a peak, under a dip; under a peak too when above would leave the plot (a
    // spectrograph's newest edge).
    let above = dir == Extreme::Max && m.y - 2.0 - font >= plot.y;
    let (ry, v) = if above {
        (m.y - 2.0, VAlign::Bottom)
    } else {
        (m.bottom() + 2.0, VAlign::Top)
    };
    let mut l = label(
        rank.to_string(),
        [x, ry],
        anchor(HAlign::Center, v),
        font,
        theme.text,
    );
    l.clip = Some(plot);
    c.overlay.labels.push(l);
}

/// The list as drawn: the curve's `name` when the rows could be read against another
/// curve's, then `max` and `min` (`None`: the view lists no dips), then `tail` (a
/// transfer's comb). Each group always has its heading and
/// [`TRACKED`](crate::spectrum::peaks::TRACKED) rows, a place without a peak reading no
/// value: peaks come and go with the signal, and a list that grew and shrank with them
/// would move every row under the eye that follows one.
pub(crate) fn list_text<R: AsRef<str>>(
    name: Option<&str>,
    max: &[R],
    min: Option<&[R]>,
    tail: Option<&str>,
) -> String {
    let mut lines: Vec<String> = Vec::new();
    lines.extend(name.map(str::to_owned));
    for (head, rows) in [("max", Some(max)), ("min", min)] {
        let Some(rows) = rows else { continue };
        lines.push(head.to_owned());
        for k in 0..crate::spectrum::peaks::TRACKED.max(rows.len()) {
            lines.push(match rows.get(k) {
                Some(r) => r.as_ref().to_owned(),
                None => format!("{}  {}", k + 1, crate::format::NO_VALUE),
            });
        }
    }
    lines.extend(tail.map(str::to_owned));
    lines.join("\n")
}

/// Draws the peak list on its plate ([`PlateKind::Peaks`], the pane's to move and size),
/// its rows right-aligned as every pane's: where the operator put it, else at the plot's
/// bottom-right corner (the cursor values hold the top right), beside any of `avoid` (the
/// legend, the cursor values, the mark) that is there.
pub(crate) fn list_plate(
    c: &mut Canvas,
    list: &str,
    plot: Rect,
    avoid: &[Rect],
    view: &ViewState,
    theme: &Theme,
) -> PlateBox {
    let place = &view.plates.peaks;
    let lines: Vec<(String, Color)> = list
        .split('\n')
        // A place without a peak keeps its row, dim: it is no reading.
        .map(|l| {
            let empty = l.ends_with(crate::format::NO_VALUE);
            (
                l.to_string(),
                if empty { theme.text_dim } else { theme.text },
            )
        })
        .collect();
    let lines = crate::plate::notes_that_fit(&lines, place.scale(), plot, theme);
    let texts: Vec<&str> = lines.iter().map(|l| l.0.as_str()).collect();
    let (w, h) = Metrics::new(theme, place.scale()).size(&texts);
    let s = crate::plate::fitted(place.scale(), plot, w, h);
    let m = Metrics::new(theme, s);
    let (w, h) = m.size(&texts);
    let rect = match place.at {
        Some(at) => PlatePlace::rect_at(at, plot, w, h),
        None => {
            let home = Rect::new(plot.right() - INSET - w, plot.bottom() - INSET - h, w, h);
            crate::plate::placed_clear(home, plot, avoid)
        }
    };
    let hover = view.plate_hover.filter(|h| h.kind == PlateKind::Peaks);
    crate::plate::draw_lines(
        &mut c.overlay,
        rect,
        &lines,
        HAlign::Right,
        m,
        true,
        hover,
        plot,
        theme,
    );
    PlateBox::new(PlateKind::Peaks, plot, rect, s)
}
