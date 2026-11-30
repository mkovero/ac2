//! Drawing the spectrum scene: the axes, each curve as bars or a line, peak hold, the
//! valid-resolution marker, the legend, the cursor and the tracked peaks.

use super::*;
use crate::view::Style;

pub fn spectrum_scene(
    traces: &[SpectrumTrace<'_>],
    status: &Status,
    view: &ViewState,
    theme: &Theme,
    size: Viewport,
) -> SpectrumScene {
    let right = crate::freq_column::right(MARGINS.right, view);
    spectrum_scene_in(traces, status, view, theme, size, right, None)
}

/// [`spectrum_scene`] with `right` logical pixels right of the plot: room for what a
/// composed view draws beside a plot under it, so the two frequency axes line up; and
/// `history`, the spectrograph's cursor line under it, on the cursor values' plate (one
/// cursor, one plate).
pub(crate) fn spectrum_scene_in(
    traces: &[SpectrumTrace<'_>],
    status: &Status,
    view: &ViewState,
    theme: &Theme,
    size: Viewport,
    right: f32,
    history: Option<&str>,
) -> SpectrumScene {
    let mut c = Canvas::new(size, theme);
    let plot_w = (size.width - MARGINS.left - right).max(1.0);
    let strip = canvas::banner_strip(&mut c, status, MARGINS.left, plot_w, size, theme);
    let font = theme.small_font_size;
    let plot = canvas::plot_area(size, strip.rect.bottom(), right);
    let full_caption = traces.first().map_or(String::new(), |t| t.caption.clone());
    // The unit (left) and the caption (right) share the plot's top line. The caption takes
    // its longest form that leaves the unit its compact form room (`dB SPL/bin`: a bin level
    // is no band level, which the bare scale would no longer say), then the unit its longest
    // form beside it: the two never overlap, and what the axis means goes last.
    let (forms, unit_help) = unit_forms(traces);
    let compact = forms
        .len()
        .checked_sub(2)
        .and_then(|i| forms.get(i))
        .or(forms.last())
        .map_or(0.0, |f| text_width(f, font));
    let shortest = forms.last().map_or(0.0, |f| text_width(f, font));
    let room_beside = |caption: &str| {
        plot.w
            - 12.0
            - if caption.is_empty() {
                0.0
            } else {
                text_width(caption, font) + 12.0
            }
    };
    let caption_forms = caption_forms(&full_caption);
    let caption = caption_forms
        .iter()
        .find(|c| room_beside(c) >= compact)
        .or_else(|| caption_forms.iter().find(|c| room_beside(c) >= shortest))
        .cloned()
        .unwrap_or_default();
    let room = room_beside(&caption);
    let unit = forms
        .iter()
        .find(|f| text_width(f, font) <= room)
        .or(forms.last())
        .cloned()
        .unwrap_or_default();
    let x_axis = axis::freq_axis(view.freq.range(), plot.x, plot.right());
    let y_axis = axis::linear_axis(view.spectrum.level, plot.bottom(), plot.y, &unit);
    canvas::pane_frame(
        &mut c,
        plot,
        &x_axis,
        &y_axis,
        true,
        &unit,
        Style {
            chrome: view.chrome,
            theme,
        },
    );
    canvas::follow_shade(
        &mut c,
        Rect::new(0.0, plot.y, plot.x, plot.h),
        view.spectrum.follow_shade,
        theme,
    );
    c.base.labels.push(label(
        caption.clone(),
        [plot.right() - 6.0, plot.y + 4.0],
        anchor(HAlign::Right, VAlign::Top),
        theme.small_font_size,
        theme.text_dim,
    ));
    let (xm, ym) = (x_axis.mapping, y_axis.mapping);
    let marked = marked_bands(traces, view);
    let stitches = marked.map_or_else(Vec::new, |(b, _)| crate::stitch::stitches(b));
    let mut unresolved = marked.map_or_else(Vec::new, |(b, first)| {
        crate::unresolved::marks(crate::unresolved::Source::Steps(&b.unresolved), first, None)
    });
    unresolved.extend(super::mic_marks(traces, view));
    crate::unresolved::draw(&mut c, plot, &xm, &unresolved, theme);
    let foot = crate::stitch::draw(&mut c, plot, &xm, &stitches, true, theme);

    // Later shapes draw over earlier ones, and `traces` lists the pane's own group first,
    // then the compared ones in compare order: drawn last to first, the pane's own curves
    // come out on top and the first compared above the second.
    // One buffer for every curve's pixel heights: a narrowband curve has tens of thousands
    // of columns, drawn again on every display frame while it moves.
    let mut ys: Vec<f32> = Vec::new();
    for t in traces.iter().rev() {
        let dim = if t.is_stale() { theme.stale_alpha } else { 1.0 };
        let color = t.color.with_alpha(dim);
        let back = super::layer_alpha(t.layer);
        let n = t.freqs.len().min(t.level.len());
        let cols = visible_columns(&t.freqs[..n], xm.range.lo, xm.range.hi);
        // Bars are band power (RTA). A narrowband bin is a tone level, and thousands of bins
        // share a pixel at the top of a log axis: drawn as bars, a single-bin tone becomes a
        // sub-pixel sliver. A tone trace asked for bars gets the max-per-pixel line, which
        // keeps a tone a spike.
        let style = match t.style {
            SpectrumStyle::Bars if t.quantity.is_narrow() => SpectrumStyle::Line,
            s => s,
        };
        if let Some(mm) = t.min_max.and_then(|m| m.edges(n, t.offset_db)) {
            // A layer's bands go under its lines and over its bars, which read through it.
            let fill = color.with_alpha(theme.fill_alpha * back);
            c.data.bands.extend(match style {
                SpectrumStyle::Bars => crate::min_max::stepped(
                    t.edges.get(cols.clone()).unwrap_or_default(),
                    &mm[cols.clone()],
                    (&xm, &ym),
                    fill,
                    plot,
                ),
                SpectrumStyle::Line | SpectrumStyle::Fill => crate::min_max::band(
                    &canvas::column_px(&t.freqs[cols.clone()], &xm),
                    &mm[cols.clone()],
                    &ym,
                    fill,
                    plot,
                ),
            });
        }
        match style {
            SpectrumStyle::Bars => {
                for i in cols.clone() {
                    let v = t.drawn_value(i);
                    let Some(&(e0, e1)) = t.edges.get(i) else {
                        continue;
                    };
                    let y = ym.to_px(v).max(plot.y);
                    if !y.is_finite() || y >= plot.bottom() {
                        continue;
                    }
                    let (x0, x1) = (xm.to_px(e0.max(xm.range.lo * 1e-3)), xm.to_px(e1));
                    // A one-pixel gap between bars when they are wide enough to show it.
                    let gap = if x1 - x0 > 4.0 { 1.0 } else { 0.0 };
                    c.data.rects.push(FillRect::clipped(
                        Rect::new(
                            x0 + gap / 2.0,
                            y,
                            (x1 - x0 - gap).max(0.5),
                            plot.bottom() - y,
                        ),
                        color.with_alpha(theme.bar_alpha * back),
                        plot,
                    ));
                }
            }
            SpectrumStyle::Line | SpectrumStyle::Fill => {
                let xs = canvas::column_px(&t.freqs[cols.clone()], &xm);
                ys.clear();
                ys.extend(cols.clone().map(|i| ym.to_px(t.drawn_value(i))));
                let (xs, ys) = max_per_pixel(&xs, &ys);
                let (points, _) = gapped(&xs, &ys, None, |_, _| false);
                if style == SpectrumStyle::Fill && !points.is_empty() {
                    // The area under the same thinned points as the line, so a tone stays a
                    // spike and a gap in the line (a NaN break) is a gap in the fill.
                    c.data.bands.push(Band {
                        points: points
                            .iter()
                            .map(|&[x, y]| BandPoint {
                                x,
                                y0: y,
                                y1: plot.bottom(),
                            })
                            .collect(),
                        color: color.with_alpha(theme.fill_alpha * back),
                        clip: Some(plot),
                    });
                }
                if !points.is_empty() {
                    c.data.polylines.push(Polyline::clipped(
                        points,
                        Stroke::solid(
                            color,
                            theme.trace_width
                                * if t.selected {
                                    crate::tf::SELECTED_WIDTH
                                } else {
                                    1.0
                                },
                        ),
                        plot,
                    ));
                }
            }
        }
        if t.peak.is_some() {
            let pc = color.with_alpha(theme.peak_alpha);
            let points = match style {
                // A cap across each band.
                SpectrumStyle::Bars => {
                    let mut pts = Vec::new();
                    for i in cols.clone() {
                        let (Some(p), Some(&(e0, e1))) = (t.peak_value(i), t.edges.get(i)) else {
                            continue;
                        };
                        let y = ym.to_px(p);
                        if !y.is_finite() {
                            continue;
                        }
                        if !pts.is_empty() {
                            pts.push([f32::NAN, f32::NAN]);
                        }
                        pts.push([xm.to_px(e0.max(xm.range.lo * 1e-3)), y]);
                        pts.push([xm.to_px(e1), y]);
                    }
                    pts
                }
                SpectrumStyle::Line | SpectrumStyle::Fill => {
                    let xs = canvas::column_px(&t.freqs[cols.clone()], &xm);
                    ys.clear();
                    ys.extend(
                        cols.clone()
                            .map(|i| t.peak_value(i).map_or(f32::NAN, |p| ym.to_px(p))),
                    );
                    let (xs, ys) = max_per_pixel(&xs, &ys);
                    gapped(&xs, &ys, None, |_, _| false).0
                }
            };
            if !points.is_empty() {
                c.data.polylines.push(Polyline::clipped(
                    points,
                    Stroke {
                        color: pc,
                        width: (theme.trace_width * 0.75).max(1.0),
                        dash: (style != SpectrumStyle::Bars).then_some(Dash {
                            on: 4.0,
                            off: 3.0,
                            offset: 0.0,
                        }),
                    },
                    plot,
                ));
            }
        }
    }

    let cursor_hz = view.cursor_hz.filter(|_| view.chrome.cursor());
    let cursor = cursor_hz.and_then(|hz| {
        // The line and the frequency stay where the cursor was put, as on the spectrograph
        // beside it; each curve reads the column whose band holds that frequency.
        traces.first()?;
        let f = hz;
        let rows = traces
            .iter()
            .filter_map(|t| {
                let j = column_at(t.freqs, t.edges, hz)?;
                let v = t.value(j);
                let s = level_noted(v, t.scale, t.quantity);
                // An offset trace reads its displayed (offset) level, and says so.
                let name = if t.offset_db != 0.0 {
                    offset_note(&t.name, t.offset_db)
                } else {
                    t.name.clone()
                };
                Some((name, s))
            })
            .collect();
        let mut freq = format::freq_readout(f);
        if let Some((b, _)) = marked
            && let Some(w) = crate::stitch::windows_at(b, f)
        {
            freq = format!("{freq} · {w}");
        }
        if let Some(note) = crate::unresolved::note_at(&unresolved, f) {
            freq = format!("{freq} · {note}");
        }
        Some(SpectrumCursor {
            freq_hz: f,
            freq,
            rows,
        })
    });
    // On its plate, under the unit at the plot's top left unless dragged.
    let legend_area = Rect::new(
        plot.x,
        plot.y + LEGEND_TOP,
        plot.w,
        (plot.h - LEGEND_TOP).max(1.0),
    );
    let SpectrumLegend {
        entries: legend,
        shown: legend_shown,
        b: legend_box,
        hits: legend_hits,
    } = legend_of(&mut c.overlay, traces, view, legend_area, plot, theme);
    // The readouts stack down the plot's right side from here: the cursor's, then the
    // peak list under it (at the top when the cursor values were dragged elsewhere).
    let mut readout_y = plot.y + 22.0;
    let mark = cursor.as_ref().and_then(|_| mark::readout(traces, view));
    let mut readout_box = None;
    // Without a curve to read, the history's line under it still has the cursor's plate.
    let at = cursor
        .as_ref()
        .map(|cur| (cur.freq_hz, cur.freq.clone()))
        .or_else(|| {
            cursor_hz
                .filter(|_| history.is_some())
                .map(|hz| (hz, format::freq_readout(hz)))
        });
    if let Some((hz, freq)) = at {
        canvas::vline(&mut c.overlay, plot, xm.to_px(hz), theme.cursor);
        let mut lines = vec![freq];
        if let Some(cur) = &cursor {
            lines.extend(cur.rows.iter().map(|(n, v)| crate::readout::row(&[n, v])));
        }
        lines.extend(history.map(str::to_string));
        if let Some(m) = &mark {
            let x = xm.to_px(m.freq_hz);
            canvas::vline(&mut c.overlay, plot, x, canvas::mark_stroke(theme));
            lines.extend(m.lines.iter().cloned());
        }
        // Under the unit and the caption at the plot's top.
        let (b, under) = readout_plate(&mut c.overlay, lines, plot, plot.y + 22.0, view, theme);
        readout_y = under.unwrap_or(readout_y);
        readout_box = Some(b);
    }
    let marks_on = view.chrome.peak_marks();
    let peaks = tracked_peaks(traces, &xm, Some(&ym), plot, marks_on, true);
    for (t, p) in traces.iter().filter(|t| t.tracked.is_some()).zip(&peaks) {
        let color = t
            .color
            .with_alpha(if t.is_stale() { theme.stale_alpha } else { 1.0 });
        for (k, r) in p.rows.iter().enumerate() {
            let Some(m) = r.mark else { continue };
            c.overlay.polylines.push(Polyline::clipped(
                vec![
                    [m.x, m.y],
                    [m.right(), m.y],
                    [m.right(), m.bottom()],
                    [m.x, m.bottom()],
                    [m.x, m.y],
                ],
                Stroke::solid(color, 1.5),
                plot,
            ));
            // The rank ties a mark to its row in the list.
            c.overlay.labels.push(label(
                (k + 1).to_string(),
                [m.x + m.w / 2.0, m.y - 2.0],
                anchor(HAlign::Center, VAlign::Bottom),
                font,
                theme.text,
            ));
        }
        // A dip is no box: the triangle's point says the curve turns upward there, so a
        // mark is read as a peak or a dip without the list.
        for (k, r) in p.dips.iter().enumerate() {
            if let Some(m) = r.mark {
                crate::peak_marks::triangle(
                    &mut c,
                    m,
                    k + 1,
                    peaks::Extreme::Min,
                    color,
                    plot,
                    theme,
                );
            }
        }
    }
    let listed: Vec<(&SpectrumTrace<'_>, &SpectrumPeaks)> = traces
        .iter()
        .filter(|t| t.tracked.is_some())
        .zip(&peaks)
        .collect();
    let peak_list = (marks_on && !listed.is_empty()).then(|| list_text(&listed, true));
    let peaks_box = peak_list
        .as_ref()
        .map(|list| peak_plate(&mut c, list, plot, readout_y, readout_box, view, theme));
    // Placed last, so it knows every plate it has to stand clear of.
    let avoid: Vec<crate::plate::PlateBox> = readout_box
        .into_iter()
        .chain(peaks_box)
        .chain(legend_box.as_ref().map(|b| b.plate))
        .collect();
    let (harmonics, harmonic_list, harmonics_box) = harmonics::draw(
        &mut c,
        traces,
        &xm,
        Some(&ym),
        plot,
        foot,
        &avoid,
        view,
        theme,
    );

    SpectrumScene {
        scene: c.into_scene(size),
        plot,
        x_axis,
        y_axis,
        unit_rect: Rect::new(
            plot.x + 6.0,
            plot.y + 4.0,
            text_width(&unit, font),
            font * 1.25,
        ),
        unit,
        unit_help,
        caption,
        cursor,
        readout_box,
        mark,
        peaks,
        peak_list,
        peaks_box,
        harmonics,
        harmonic_list,
        harmonics_box,
        legend,
        legend_shown,
        legend_box,
        legend_hits,
        strip: strip.rect,
        banners: strip.rows,
        stitches,
        unresolved,
    }
}

/// Above the legend's plate placed by the scene: the unit's line at the plot's top.
pub(crate) const LEGEND_TOP: f32 = 18.0;

/// The gap left between the cursor values' plate and the peak list under it, in ems.
const GAP_EM: f32 = 0.5;

/// Draws the cursor values `lines` on their plate. Placed by the scene, it hangs from the
/// plot's right edge with its text's top at `top`; dragged, it sits where it was dropped.
/// Its box, and where a plate placed under it starts (`None` when dragged).
pub(crate) fn readout_plate(
    layer: &mut crate::primitives::Layer,
    lines: Vec<String>,
    plot: Rect,
    top: f32,
    view: &ViewState,
    theme: &Theme,
) -> (crate::plate::PlateBox, Option<f32>) {
    let place = &view.plates.readout;
    let s = place.scale();
    let m = crate::plate::Metrics::new(theme, s);
    let (w, h) = m.size(&lines);
    let rect = match place.at {
        Some(at) => crate::plate::PlatePlace::rect_at(at, plot, w, h),
        None => Rect::new(plot.right() - crate::legend::INSET - w, top - m.pad_y, w, h),
    };
    let under = place
        .at
        .is_none()
        .then(|| rect.bottom() + GAP_EM * theme.small_font_size);
    let hover = view
        .plate_hover
        .filter(|h| h.kind == crate::plate::PlateKind::Readout);
    let lines: Vec<(String, Color)> = lines.into_iter().map(|l| (l, theme.text)).collect();
    crate::plate::draw_lines(
        layer,
        rect,
        &lines,
        HAlign::Right,
        m,
        true,
        hover,
        plot,
        theme,
    );
    (
        crate::plate::PlateBox::new(crate::plate::PlateKind::Readout, plot, rect, s),
        under,
    )
}

/// Draws the peak list `list` on its plate. Placed by the scene, it hangs from the plot's
/// right edge with its text's top at `top` (under the cursor values while those are where
/// the scene puts them); were it to cover cursor values dragged there (`readout`), it goes
/// to the bottom-right corner instead. Dragged, it sits where it was dropped.
pub(crate) fn peak_plate(
    c: &mut Canvas,
    list: &str,
    plot: Rect,
    top: f32,
    readout: Option<crate::plate::PlateBox>,
    view: &ViewState,
    theme: &Theme,
) -> crate::plate::PlateBox {
    crate::peak_marks::list_plate(
        c,
        list,
        plot,
        HAlign::Right,
        |w, h, m| {
            let x = plot.right() - crate::legend::INSET - w;
            let under = Rect::new(x, top - m.pad_y, w, h);
            let covers = readout.is_some_and(|r| {
                under.x < r.rect.right()
                    && r.rect.x < under.right()
                    && under.y < r.rect.bottom()
                    && r.rect.y < under.bottom()
            });
            if covers {
                Rect::new(x, plot.bottom() - crate::legend::INSET - h, w, h)
            } else {
                under
            }
        },
        view,
        theme,
    )
}

/// Half the side of a peak's box, logical pixels: big enough to find on a busy curve,
/// small enough that marks a [`peaks::SPACING_OCT`] apart do not touch on a wide pane.
pub(crate) const MARK_HALF: f32 = 4.0;

/// The peak list of `listed` (each curve with its peaks and dips): `max` and, while the
/// view lists `dips`, `min`, a row per place.
pub(crate) fn list_text(listed: &[(&SpectrumTrace<'_>, &SpectrumPeaks)], dips: bool) -> String {
    let several = listed.len() > 1;
    listed
        .iter()
        .map(|(t, p)| {
            // A curve's name heads its rows when the list could be read against another
            // curve's, or its levels are spread by an offset.
            let name = (several || t.offset_db != 0.0).then_some(p.name.as_str());
            crate::peak_marks::list_text(name, &p.rows, dips.then_some(&p.dips[..]), None)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Each tracked curve's peaks and dips, in [`SpectrumTrace::tracked`] order: a row per
/// mark with its displayed level (offset included, as the cursor reads) and its mark
/// where it is on the plot (a peak's box, a dip's triangle), while `marks` (T) draws peak
/// marks at all; no mark without a level axis `ym` (a spectrograph marks them itself, and
/// only the peaks: `dips` off).
pub(crate) fn tracked_peaks(
    traces: &[SpectrumTrace<'_>],
    xm: &crate::axis::Mapping,
    ym: Option<&crate::axis::Mapping>,
    plot: Rect,
    marks: bool,
    dips: bool,
) -> Vec<SpectrumPeaks> {
    traces
        .iter()
        .filter_map(|t| {
            let tracked = t.tracked?;
            let rows_of = |found: &[peaks::Peak], half: f32| -> Vec<PeakRow> {
                found
                    .iter()
                    .enumerate()
                    .map(|(k, p)| {
                        let level = p.level + t.offset_db;
                        let (x, y) = (xm.to_px(p.freq_hz), ym.map_or(f32::NAN, |m| m.to_px(level)));
                        PeakRow {
                            freq_hz: p.freq_hz,
                            level,
                            text: crate::readout::row(&[
                                (k + 1).to_string(),
                                format::freq_readout(p.freq_hz),
                                level_noted(level, t.scale, t.quantity),
                            ]),
                            mark: crate::peak_marks::mark_rect(x, y, half, plot, marks),
                        }
                    })
                    .collect()
            };
            let rows = rows_of(tracked.max, MARK_HALF);
            let dip_rows = if dips {
                rows_of(tracked.min, crate::peak_marks::TRIANGLE_HALF)
            } else {
                Vec::new()
            };
            let name = if t.offset_db != 0.0 {
                offset_note(&t.name, t.offset_db)
            } else {
                t.name.clone()
            };
            Some(SpectrumPeaks {
                name,
                rows,
                dips: dip_rows,
            })
        })
        .collect()
}
