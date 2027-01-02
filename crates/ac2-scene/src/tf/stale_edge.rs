//! Where the stale part of a curve ends: a dashed line through every pane at its edge, in
//! the curve's colour, and the part's age beside it in the magnitude view. A dimmed line
//! alone reads as low coherence, which fades a curve as well.

use crate::canvas::{self, Canvas, anchor};
use crate::primitives::{Dash, HAlign, Rect, Stroke, VAlign};
use crate::stale::Part;
use crate::theme::Theme;
use crate::trace::{DisplayTrace, TfTrace};

/// Parts of one pause may differ in age by this much, s. An analysis stage's newest block ends
/// up to a hop before the pause, and a stage takes in no block the pause touches, so stages
/// stopped by one pause are never further apart than one block: 4096 samples at the slowest
/// stage's 4 kHz, about 1 s. Parts of two pauses are seconds apart (a pause counts from
/// about 4 s on).
const ONE_PAUSE_S: f64 = 1.0;

/// Parts this close on the frequency axis touch (a ratio, half a 1/12 octave): the edges of
/// neighbouring columns are worked out apart and differ by rounding, and between two stages
/// a column or two may hold no bin.
const TOUCH: f64 = 1.03;

/// `parts` with those of one pause that touch as one, `(lo, hi)` with the oldest one's tag.
fn joined(parts: &[Part]) -> Vec<(f64, f64, String)> {
    let mut out: Vec<Vec<Part>> = Vec::new();
    for p in parts {
        match out.last_mut() {
            Some(run)
                if run.last().is_some_and(|l| {
                    p.lo_hz <= l.hi_hz * TOUCH && l.age.within(p.age, ONE_PAUSE_S)
                }) =>
            {
                run.push(*p)
            }
            _ => out.push(vec![*p]),
        }
    }
    out.into_iter()
        .filter_map(|run| {
            let tag = crate::stale::oldest(run.iter())?.tag();
            Some((run.first()?.lo_hz, run.last()?.hi_hz, tag))
        })
        .collect()
}

/// The edges of one curve's stale parts in `plots` (the first the topmost): the selected
/// shown curve's, else the first of the pane's own with any, so the lines stay one
/// statement. A curve stale over its whole width has none.
pub(super) fn draw(
    c: &mut Canvas,
    plots: &[Rect],
    xm: &crate::axis::Mapping,
    traces: &[TfTrace<'_>],
    drawn: &[DisplayTrace],
    theme: &Theme,
) {
    let parted = || {
        traces.iter().filter_map(|t| {
            let d = drawn.iter().find(|d| d.key == t.key)?;
            (!d.stale.is_empty()).then_some((t, d))
        })
    };
    let Some((_, d)) = parted()
        .find(|(t, _)| t.selected)
        .or_else(|| parted().find(|(t, _)| !t.compared))
    else {
        return;
    };
    let stroke = Stroke {
        dash: Some(Dash {
            on: 4.0,
            off: 4.0,
            offset: 0.0,
        }),
        ..Stroke::solid(d.color, 1.0)
    };
    let Some(top) = plots.first() else { return };
    let inside = |x: f32| x > top.x + 0.5 && x < top.right() - 0.5;
    let parts = joined(&d.stale);
    for (i, (lo, hi, tag)) in parts.iter().enumerate() {
        // Two parts that touch share the line between them.
        let shared = i > 0 && *lo <= parts[i - 1].1 * TOUCH;
        let (lo, hi) = (xm.to_px(*lo), xm.to_px(*hi));
        let lines = [(!shared).then_some(lo), Some(hi)];
        for x in lines.into_iter().flatten().filter(|x| inside(*x)) {
            for p in plots {
                canvas::vline(&mut c.base, *p, x, stroke);
            }
        }
        // On the stale side of its edge, where the part is wide enough to hold it.
        let size = theme.small_font_size;
        let room = hi.min(top.right()) - lo.max(top.x);
        let at = if inside(hi) {
            Some((hi - 4.0, HAlign::Right))
        } else if inside(lo) {
            Some((lo + 4.0, HAlign::Left))
        } else {
            None
        };
        if let Some((x, side)) = at.filter(|_| canvas::text_width(tag, size) + 8.0 <= room) {
            c.base.labels.push(canvas::label(
                tag.clone(),
                [x, top.bottom() - 4.0],
                anchor(side, VAlign::Bottom),
                size,
                d.color,
            ));
        }
    }
}
