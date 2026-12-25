//! Peaks and dips of the sweep's response (P): the fundamental of the pane's own run marked
//! and listed as the transfer view marks and lists its magnitude's ([`crate::tf::extremes`]),
//! dips included, since the response is a transfer function too. They come with the stored
//! run when P asks for them.

use super::*;
use crate::spectrum::peaks::Extreme;
use crate::tf::TfExtremes;
use crate::tf::extremes::{self, Found, Marking};

/// Marks and lists the response's peaks and dips in the fundamental's plot (`fundamental`,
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
    // The response is drawn whole: no coherence mask cuts it.
    let served = t.data.peaks.iter().find(|p| p.blank_below.is_none());
    let found = Found::of(
        served.map(|p| &p.peaks),
        |i| v.get(i).copied(),
        view.temperature_c,
    );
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
        max: extremes::rows(c, &found.max, Extreme::Max, &at, theme),
        min: extremes::rows(c, &found.min, Extreme::Min, &at, theme),
        comb: found.comb,
    }
}
