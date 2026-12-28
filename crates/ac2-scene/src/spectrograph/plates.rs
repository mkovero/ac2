//! The plates and marks a spectrograph shown alone draws over its history: the tracked
//! peaks on its newest edge, the cursor's reading and the legend.

use super::*;

/// The tracked peaks (P) of curve `key` on a spectrograph shown alone: no level axis to
/// put them on, so each is a peak's box at its frequency at the plot's top edge, listed on the peak list's plate as every pane lists them;
/// traces only (T) hides marks and list. Its peaks, the list and its plate.
#[allow(clippy::too_many_arguments)]
pub(super) fn tracked_marks(
    c: &mut Canvas,
    traces: &[SpectrumTrace<'_>],
    key: crate::trace::TraceKey,
    view: &ViewState,
    plot: Rect,
    xm: &crate::axis::Mapping,
    avoid: &[Rect],
    theme: &Theme,
) -> (
    Vec<crate::spectrum::SpectrumPeaks>,
    Option<String>,
    Option<crate::plate::PlateBox>,
) {
    let Some(t) = traces.iter().find(|t| t.key == key && t.tracked.is_some()) else {
        return (Vec::new(), None, None);
    };
    let peaks =
        crate::spectrum::tracked_peaks(std::slice::from_ref(t), xm, None, plot, false, false);
    let Some(p) = peaks.first() else {
        return (peaks, None, None);
    };
    if !view.chrome.peak_marks() {
        return (peaks, None, None);
    }
    let half = crate::peak_marks::BOX_HALF;
    for (k, r) in p.rows.iter().enumerate() {
        let x = xm.to_px(r.freq_hz);
        if !(x.is_finite() && x >= plot.x && x <= plot.right()) {
            continue;
        }
        let m = Rect::new(x - half, plot.y + 1.0, 2.0 * half, 2.0 * half);
        let peak = crate::spectrum::peaks::Extreme::Max;
        crate::peak_marks::mark(c, m, k + 1, peak, theme.text, plot, theme);
    }
    let list = crate::spectrum::list_text(&[(t, p)], false);
    let b = crate::peak_marks::list_plate(c, &list, plot, avoid, view, theme);
    (peaks, Some(list), Some(b))
}

/// The cursor on the history of `s`: put (`cursor_hz`, the view's `cursor_at_s`) within
/// the `span` shown, it reads the picture in the pixel it stands on. Its age counts from
/// the picture's top edge, where its line is drawn.
pub(super) fn history_cursor(
    s: &SpectrographInput<'_>,
    cursor_hz: Option<f64>,
    view: &ViewState,
    span: u32,
    xm: &crate::axis::Mapping,
) -> Option<SpectrographCursor> {
    let hz = cursor_hz?;
    let at_s = view.spectrum.spectrograph.cursor_at_s?;
    let before = (s.history.axis_s(s.lead_slots)? - at_s).max(0.0);
    if before > f64::from(span) {
        return None;
    }
    let x = xm.to_px(hz);
    let v = s
        .history
        .value_under(hz, (xm.from_px(x - 0.5), xm.from_px(x + 0.5)), at_s)
        .map_or(f64::NAN, |v| f64::from(v) + s.offset_db);
    Some(SpectrographCursor {
        freq_hz: hz,
        before_s: before,
        lines: cursor_lines(hz, before, &s.history.level_noted(v, at_s)),
    })
}

/// A history cursor's lines on the cursor values' plate, as the 2D and 3D views both read
/// it: where it is (the frequency) on top as every cursor has it, then a row of how long
/// ago and the `level` there (`4.2 s ago  −23.5 dBFS (tone)`).
pub(crate) fn cursor_lines(hz: f64, before_s: f64, level: &str) -> Vec<String> {
    vec![
        format::freq_readout(hz),
        crate::readout::row(&[format!("{} ago", format::age(before_s)).as_str(), level]),
    ]
}

/// Whether a spectrograph's legend plate names curve `key`: drawn at this step, not
/// hidden, and the curve is among `traces`.
pub(crate) fn legend_shows(
    traces: &[SpectrumTrace<'_>],
    key: crate::trace::TraceKey,
    view: &ViewState,
) -> bool {
    view.chrome.legend() && !view.legend.hidden && traces.iter().any(|t| t.key == key)
}

/// The legend plate of a spectrograph shown alone, in `plot`, over the curves it draws
/// (`keys`, found in `traces`, in that order, each with a tag of its own the view adds):
/// their names and tags as the spectrum's legend has them, moved, scaled and hidden as
/// every legend is. `None` without any of them.
pub(crate) fn legend_over(
    layer: &mut crate::primitives::Layer,
    traces: &[SpectrumTrace<'_>],
    keys: &[(crate::trace::TraceKey, Option<&str>)],
    view: &ViewState,
    plot: Rect,
    theme: &Theme,
) -> Option<crate::spectrum::SpectrumLegend> {
    let drawn: Vec<(SpectrumTrace<'_>, Option<&str>)> = keys
        .iter()
        .filter_map(|(k, tag)| Some((traces.iter().find(|t| t.key == *k)?.clone(), *tag)))
        .collect();
    if drawn.is_empty() {
        return None;
    }
    let entries = drawn
        .iter()
        .map(|(t, tag)| {
            let mut e = crate::spectrum::legend_entry(t);
            if let Some(tag) = tag {
                e.tags.push((*tag).to_string());
                e.text.push_str(" · ");
                e.text.push_str(tag);
            }
            e
        })
        .collect();
    let drawn: Vec<SpectrumTrace<'_>> = drawn.into_iter().map(|(t, _)| t).collect();
    Some(crate::spectrum::legend_with(
        layer, &drawn, entries, view, plot, plot, theme,
    ))
}
