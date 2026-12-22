//! Peaks and dips of the sweep's response (P): the fundamental of the pane's own run marked
//! and listed as the transfer view marks and lists its magnitude's ([`crate::tf::extremes`]),
//! dips included, since the response is a transfer function too. A stored run does not
//! change, so its marks are simply the most outstanding [`TRACKED`] of each; nothing is
//! tracked from frame to frame.

use super::*;
use crate::spectrum::peaks::{Extreme, TRACKED};
use crate::tf::TfExtremes;
use crate::tf::extremes::{self, Marking};

/// Finds and marks the response's peaks and dips in the fundamental's plot (`fundamental`,
/// mapped by `xm` / `fm`); one zoomed off the plot is listed, not marked, as on the transfer
/// view.
pub(super) fn extremes(
    c: &mut Canvas,
    t: &SweepView<'_>,
    fundamental: Rect,
    xm: &axis::Mapping,
    fm: &axis::Mapping,
    view: &ViewState,
    theme: &Theme,
) -> TfExtremes {
    let v = super::mark::values(t);
    let (mut max, mut min, comb) = extremes::find(t.freqs, &v, view.temperature_c);
    max.truncate(TRACKED);
    min.truncate(TRACKED);
    let at = Marking {
        freqs: t.freqs,
        plot: fundamental,
        xm,
        ym: fm,
        marks: view.chrome.peak_marks(),
        color: t.color,
    };
    TfExtremes {
        key: t.key(),
        name: t.data.meta.edit.name.clone(),
        max: extremes::rows(c, &max, Extreme::Max, &at, theme),
        min: extremes::rows(c, &min, Extreme::Min, &at, theme),
        comb,
    }
}
