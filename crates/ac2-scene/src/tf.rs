//! Transfer-function view: magnitude, phase and coherence panes sharing one log-frequency
//! axis, with legend, comparison cursor, delay readout and the banner strip above them.
//! Coherence has its own pane by default or is overlaid on the magnitude pane
//! ([`CoherencePlacement`], [`CoherenceOverlay`]).

use crate::axis::{self, Axis, Range, Steps};
use crate::banner::{BannerRow, Status};
use crate::canvas::{self, Canvas, MARGINS, Margins, PANE_GAP, anchor, label, visible_columns};
use crate::format;
use crate::legend::{LegendBox, RowStyle};
use crate::primitives::{
    Color, Dash, FillRect, HAlign, Layer, Polyline, Rect, Scene, Stroke, VAlign, Viewport,
};
use crate::readout::{self, CursorReadout};
use crate::theme::Theme;
use crate::trace::{
    DisplayCache, DisplayTrace, PhaseReference, PhaseRelation, TfTrace, TraceKey, display_traces,
    group_delay_span,
};
use crate::view::Style;
use crate::view::{CoherencePlacement, PhaseView, TfView, ViewState};
use line::{bin_points, trace_line};

/// Relative heights of the panes.
const WEIGHT_MAGNITUDE: f32 = 3.0;
const WEIGHT_PHASE: f32 = 2.0;
const WEIGHT_COHERENCE: f32 = 1.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TfPaneKind {
    Magnitude,
    Phase,
    Coherence,
}

/// One placed pane.
#[derive(Clone, Debug, PartialEq)]
pub struct TfPane {
    pub kind: TfPaneKind,
    pub plot: Rect,
    pub y_axis: Axis,
    pub title: String,
}

/// Legend line of one trace.
#[derive(Clone, Debug, PartialEq)]
pub struct LegendEntry {
    pub key: TraceKey,
    pub name: String,
    /// Short flags: `ref`, `indep.`, `inv`, `+3.0 dB`, `Δt +1.50 ms`, `+0.25 ms from arrival`,
    /// `STALE 3.2 s`.
    pub tags: Vec<String>,
    /// `name · tag · tag`, as drawn.
    pub text: String,
    pub stale: bool,
    /// The selected stored trace: marked in the legend (a bar before a thicker swatch) and
    /// drawn with a thicker line.
    pub selected: bool,
}

/// Line width of the selected trace, times the theme's trace width.
pub(crate) const SELECTED_WIDTH: f32 = 2.0;

/// Draws one legend entry's swatch (a thicker one, and a bar in the text colour before it,
/// for the selected trace) with its swatch's left edge at `x`, centred on `y`. The bar is
/// drawn, not a glyph: the plot font has no arrow-like marks.
#[allow(clippy::too_many_arguments)]
pub(crate) fn legend_swatch(
    layer: &mut Layer,
    x: f32,
    y: f32,
    w: f32,
    color: crate::primitives::Color,
    selected: bool,
    clip: Option<Rect>,
    theme: &Theme,
) {
    let h = if selected { 3.0 * SELECTED_WIDTH } else { 3.0 };
    layer.rects.push(FillRect {
        rect: Rect::new(x, y - h / 2.0, w, h),
        color,
        clip,
    });
    if selected {
        layer.rects.push(FillRect {
            rect: Rect::new(x - 5.0, y - 5.0, 2.0, 10.0),
            color: theme.text,
            clip,
        });
    }
}

/// Everything the transfer view shows, as data plus the scene.
#[derive(Clone, Debug, PartialEq)]
pub struct TfScene {
    pub scene: Scene,
    pub x_axis: Axis,
    pub panes: Vec<TfPane>,
    pub reference: Option<PhaseReference>,
    pub traces: Vec<DisplayTrace>,
    pub legend: Vec<LegendEntry>,
    /// Where the legend went (`None`: hidden or nothing to list): the UI moves, resizes and
    /// scrolls it by this.
    pub legend_box: Option<LegendBox>,
    /// Where each shown legend row is, for a click to select its curve.
    pub legend_hits: Vec<crate::legend::LegendHit>,
    pub cursor: Option<CursorReadout>,
    /// The cursor values' plate.
    pub readout_box: Option<crate::plate::PlateBox>,
    /// The cursor read against its mark ([`ViewState::cursor_mark_hz`]) on the tracked
    /// curve; `None` without a mark, or while the cursor is off or hidden.
    pub mark: Option<readout::MarkReadout>,
    /// The mark's plate, in a bottom corner of the magnitude view unless dragged.
    pub mark_box: Option<crate::plate::PlateBox>,
    /// Peak tracking's peaks and dips of the tracked curve; `None` unless its measurement's
    /// peak mode tracks ([`TfTrace::tracks`]) and the magnitude is shown.
    pub extremes: Option<TfExtremes>,
    /// Their list as drawn; `None` also at traces only (T), which hides every peak mark.
    pub extremes_list: Option<String>,
    /// The list's plate ([`crate::plate::PlateKind::Peaks`]), in a bottom corner of the
    /// magnitude view unless dragged.
    pub extremes_box: Option<crate::plate::PlateBox>,
    /// Reference trace's delay: `ref m1 12.34 ms · 4.24 m @ 20 °C`.
    pub delay: Option<String>,
    /// Present when coherence is drawn over the magnitude pane.
    pub coherence_overlay: Option<CoherenceOverlay>,
    /// Banner strip above the panes; zero height when no banner is up.
    pub strip: Rect,
    pub banners: Vec<BannerRow>,
    /// Ranges the marked curve does not resolve at its grid (the selected curve, else the
    /// first of the pane's own), shaded in every pane; empty when the marker is off.
    pub unresolved: Vec<crate::unresolved::RangeMark>,
    /// The curves as drawn where a stage's own bins replace the grid, with where; `None`
    /// when every curve is drawn on its grid ([`bins`]).
    pub bins: Option<bins::Spliced>,
}

impl TfScene {
    /// The plates the operator moves, in drawing order (the last on top).
    pub fn plates(&self) -> Vec<crate::plate::PlateBox> {
        self.legend_box
            .iter()
            .map(|b| b.plate)
            .chain(self.readout_box)
            .chain(self.mark_box)
            .chain(self.extremes_box)
            .collect()
    }
}

/// The valid-resolution marks of the selected shown curve that knows its ranges, else of
/// the first of the pane's own (not compared) that does: one curve's, so the shading
/// stays one statement.
fn unresolved_marks(
    traces: &[TfTrace<'_>],
    shown: &[DisplayTrace],
    view: &ViewState,
) -> Vec<crate::unresolved::RangeMark> {
    if !view.marks() {
        return Vec::new();
    }
    bins::marked(traces, shown)
        .and_then(|i| {
            let t = &traces[i];
            let src = t.unresolved?;
            Some(crate::unresolved::marks(
                src,
                t.freqs.first().copied()?,
                None,
            ))
        })
        .unwrap_or_default()
        .into_iter()
        .chain(mic_marks(traces, shown))
        .chain(settling_marks(traces, shown))
        .collect()
}

/// Where the selected shown curve is still averaging, else the first of the pane's own
/// curves that is: one curve's, as for the valid-resolution marks.
fn settling_marks(
    traces: &[TfTrace<'_>],
    shown: &[DisplayTrace],
) -> Vec<crate::unresolved::RangeMark> {
    let known = || {
        traces
            .iter()
            .filter(|t| t.settling.is_some() && shown.iter().any(|d| d.key == t.key))
    };
    known()
        .find(|t| t.selected)
        .or_else(|| known().find(|t| !t.compared))
        .and_then(|t| {
            Some(crate::unresolved::settling_marks(
                t.settling?,
                t.freqs.first().copied()?,
                t.freqs.last().copied()?,
            ))
        })
        .unwrap_or_default()
}

/// Where the selected shown curve's mic curve ends, else the first of the pane's own
/// corrected curves': one curve's, as for the valid-resolution marks.
fn mic_marks(traces: &[TfTrace<'_>], shown: &[DisplayTrace]) -> Vec<crate::unresolved::RangeMark> {
    let known = || {
        traces
            .iter()
            .filter(|t| t.mic_range.is_some() && shown.iter().any(|d| d.key == t.key))
    };
    known()
        .find(|t| t.selected)
        .or_else(|| known().find(|t| !t.compared))
        .and_then(|t| {
            Some(crate::unresolved::mic_marks(
                t.mic_range?,
                t.freqs.first().copied()?,
                t.freqs.last().copied()?,
            ))
        })
        .unwrap_or_default()
}

/// `nudge_s`: a stored trace's delay from its arrival (its display nudge); `stepped_s`: a
/// live curve's delay from its measured arrival, already in its columns and not part of
/// `Δ`. Either is tagged the same way: `+0.10 ms from arrival`.
fn legend_entry(
    t: &DisplayTrace,
    nudge_s: f64,
    stepped_s: f64,
    selected: bool,
    compared: bool,
) -> LegendEntry {
    // A compared curve is not of the pane's group: said first, before what it is.
    let mut tags: Vec<String> = compared
        .then(|| crate::trace::COMPARED.to_owned())
        .into_iter()
        .chain(t.note.iter().cloned())
        .collect();
    match t.relation {
        PhaseRelation::Reference => tags.push("ref".to_string()),
        PhaseRelation::Independent => tags.push("indep.".to_string()),
        PhaseRelation::Relative => {
            // Arrival relative to the reference = Δ + nudge (Δ already removed the nudge).
            tags.push(format!("Δt {}", signed_ms(t.shift_s + nudge_s)));
        }
    }
    tags.extend(format::from_arrival(nudge_s + stepped_s));
    if t.inverted {
        tags.push("inv".to_string());
    }
    if t.offset_db != 0.0 {
        tags.push(format::db_readout(t.offset_db));
    }
    if t.smoothing.is_some() {
        tags.push(format::smoothing(t.smoothing));
    }
    if let Some(tag) = t.freshness.and_then(|f| f.tag()) {
        tags.push(tag);
    }
    let mut text = t.name.clone();
    for tag in &tags {
        text.push_str(" · ");
        text.push_str(tag);
    }
    LegendEntry {
        key: t.key,
        name: t.name.clone(),
        tags,
        text,
        stale: t.is_stale(),
        selected,
    }
}

/// A curve's legend tag while another curve of its pane is smoothed and it is not.
pub const UNSMOOTHED: &str = "unsmoothed";

/// What a coherence mask at `below` leaves out of a curve: `γ² < 0.50 hidden`.
fn mask_text(below: f32) -> String {
    format!(
        "γ² < {} hidden",
        format::coherence_readout(f64::from(below))
    )
}

/// The one mask on every curve that has a coherence to mask by; `None` without a mask, or
/// where the curves' masks differ and each row says its own.
fn common_mask(traces: &[TfTrace<'_>]) -> Option<f32> {
    let mut masks = traces
        .iter()
        .filter(|t| t.coherence.is_some())
        .map(|t| t.blank_below);
    let first = masks.next()?;
    masks.all(|m| m == first).then_some(first)?
}

/// What the transfer pane's title says about smoothing of the trace its keys act on:
/// `smoothing 1/6 oct`, `smoothing off`.
pub fn smoothing_caption(s: Option<ac2_proto::model::Smoothing>) -> String {
    format!("smoothing {}", format::smoothing(s))
}

/// The span the shown traces' group delay is fitted over: `1/12 oct`, or `1/12–1/6 oct`
/// when their smoothing gives them different spans.
fn group_delay_span_text(shown: &[DisplayTrace]) -> String {
    let spans = shown.iter().map(|t| group_delay_span(t.smoothing));
    let narrowest = spans.clone().max().unwrap_or(group_delay_span(None));
    let widest = spans.min().unwrap_or(narrowest);
    if narrowest == widest {
        format!("1/{widest} oct")
    } else {
        format!("1/{narrowest}–1/{widest} oct")
    }
}

pub(crate) fn signed_ms(s: f64) -> String {
    format!("{} ms", format::signed(s * 1000.0, 2))
}

fn trace_stroke(t: &DisplayTrace, selected: bool, theme: &Theme) -> Stroke {
    let a = if t.is_stale() { theme.stale_alpha } else { 1.0 };
    let w = if selected { SELECTED_WIDTH } else { 1.0 };
    let dash = t.dashed.then_some(Dash {
        on: 6.0,
        off: 4.0,
        offset: 0.0,
    });
    Stroke {
        dash,
        ..Stroke::solid(t.color.with_alpha(a), theme.trace_width * w)
    }
}

/// Coherence overlaid on the magnitude pane: γ² 0…1 maps linearly onto `band`, the top
/// [`OVERLAY_FRACTION`] of the pane, so it stays clear of the 0 dB region where most
/// magnitude traces sit. Its axis is drawn in the right margin, outside the plot, where the
/// legend and cursor values cannot collide with it.
#[derive(Clone, Debug, PartialEq)]
pub struct CoherenceOverlay {
    pub band: Rect,
    pub axis: Axis,
}

/// Share of the magnitude pane height given to the overlaid coherence.
pub const OVERLAY_FRACTION: f32 = 0.3;
/// Gap between the pane's top border and γ² = 1 (in the overlay and the coherence pane), so
/// a fully coherent trace does not merge into the border line.
pub const OVERLAY_INSET: f32 = 4.0;
/// Right margin when the overlay axis needs room for `0.5`.
const OVERLAY_MARGIN_RIGHT: f32 = 30.0;
/// Opacity of the overlaid coherence trace, so it does not read as a magnitude trace of the
/// same colour.
pub const OVERLAY_ALPHA: f32 = 0.6;

/// What the transfer picture keeps right of its plots on its own: room for the overlaid
/// coherence axis when it is drawn.
pub(crate) fn right_margin(view: &ViewState) -> f32 {
    if view.naked() {
        // No overlay axis is labelled on the bare stage.
        0.0
    } else if overlaid(view) {
        OVERLAY_MARGIN_RIGHT
    } else {
        MARGINS.right
    }
}

fn overlaid(view: &ViewState) -> bool {
    view.tf.show_coherence
        && view.tf.show_magnitude
        && view.tf.coherence_placement == CoherencePlacement::OverlayOnMagnitude
}

/// Pane rectangles for the enabled panes, top to bottom, below `top`.
fn layout(view: &ViewState, size: Viewport, top: f32, right: f32) -> Vec<(TfPaneKind, Rect)> {
    let mut kinds = Vec::new();
    if view.tf.show_magnitude {
        kinds.push((TfPaneKind::Magnitude, WEIGHT_MAGNITUDE));
    }
    if view.tf.show_phase {
        kinds.push((TfPaneKind::Phase, WEIGHT_PHASE));
    }
    if view.tf.show_coherence && !overlaid(view) {
        kinds.push((TfPaneKind::Coherence, WEIGHT_COHERENCE));
    }
    let m = Margins::of(view);
    let x = m.left;
    let w = (size.width - m.left - right).max(1.0);
    let gaps = PANE_GAP * kinds.len().saturating_sub(1) as f32;
    let h = (size.height - top - m.top - m.bottom - gaps).max(1.0);
    let total: f32 = kinds.iter().map(|k| k.1).sum();
    let mut y = top + m.top;
    kinds
        .into_iter()
        .map(|(k, wgt)| {
            let ph = h * wgt / total;
            let r = Rect::new(x, y, w, ph);
            y += ph + PANE_GAP;
            (k, r)
        })
        .collect()
}

/// Right-margin axis of the overlaid coherence and a dashed line at γ² = 0.
fn overlay_frame(c: &mut Canvas, plot: Rect, o: &CoherenceOverlay, style: Style) {
    let Style { chrome, theme } = style;
    // The band's floor is drawn as a grid line, so it goes with the grid.
    if chrome.grid() {
        overlay_floor(c, plot, o, theme);
    }
    if !chrome.labels() {
        return;
    }
    for t in &o.axis.ticks {
        if let Some(text) = &t.label {
            c.base.labels.push(label(
                text.clone(),
                [plot.right() + 4.0, t.pos],
                anchor(HAlign::Left, VAlign::Center),
                theme.small_font_size,
                theme.axis_text,
            ));
        }
    }
    c.base.labels.push(label(
        o.axis.title.clone(),
        [plot.right() + 4.0, o.band.bottom() + 8.0],
        anchor(HAlign::Left, VAlign::Top),
        theme.small_font_size,
        theme.text_dim,
    ));
}

fn overlay_floor(c: &mut Canvas, plot: Rect, o: &CoherenceOverlay, theme: &Theme) {
    let floor = Stroke {
        dash: Some(Dash {
            on: 3.0,
            off: 3.0,
            offset: 0.0,
        }),
        ..theme.grid_major
    };
    canvas::hline(c, plot, o.band.bottom(), floor);
}

/// How much of its own opacity a faint phase keeps: clearly behind the magnitude's
/// weight, still readable over the grid.
pub const FAINT_PHASE_ALPHA: f32 = 0.3;

/// Builds the transfer view.
pub fn transfer_scene(
    traces: &[TfTrace<'_>],
    cache: &DisplayCache,
    status: &Status,
    view: &ViewState,
    theme: &Theme,
    size: Viewport,
) -> TfScene {
    let mut c = Canvas::of(size, theme, view.naked());
    let (reference, shown) =
        display_traces(traces, cache, view.tf.phase_reference, &view.tf.coherence);
    let selected = traces.iter().find(|t| t.selected).map(|t| t.key);
    let overlay = overlaid(view);
    let right = if view.naked() {
        0.0
    } else {
        crate::freq_column::right(right_margin(view), view)
    };
    let m = Margins::of(view);
    let plot_x = m.left;
    let plot_w = (size.width - m.left - right).max(1.0);
    let strip = canvas::banner_strip(&mut c, status, plot_x, plot_w, size, view.naked(), theme);
    let panes_at = layout(view, size, strip.rect.bottom(), right);
    // Tick steps follow the pane heights of the default (coherence-pane) layout in both
    // placements, so toggling the overlay changes no axis labels.
    let pane_view = ViewState {
        tf: TfView {
            coherence_placement: CoherencePlacement::Pane,
            ..view.tf
        },
        ..*view
    };
    let density_of: Vec<(TfPaneKind, f32)> = layout(&pane_view, size, strip.rect.bottom(), m.right)
        .into_iter()
        .map(|(k, r)| (k, r.h))
        .collect();
    let x_axis = axis::freq_axis(view.freq.range(), plot_x, plot_x + plot_w);
    let xm = x_axis.mapping;
    let last = panes_at.len().saturating_sub(1);
    let mut marks = unresolved_marks(traces, &shown, view);
    let spliced = bins::splice(traces, &shown, view, f64::from(plot_w));
    let drawn: &[DisplayTrace] = spliced.as_ref().map_or(&shown, |s| &s.traces);

    let mut panes = Vec::new();
    let mut coherence_overlay = None;
    for (pi, (kind, plot)) in panes_at.iter().copied().enumerate() {
        let density = density_of
            .iter()
            .find(|(k, _)| *k == kind)
            .map_or(plot.h, |(_, h)| *h);
        let y = |range: Range, title: &str, steps: Steps| {
            axis::axis_with_density(range, plot.bottom(), plot.y, title, steps, density)
        };
        let (y_axis, title) = match kind {
            TfPaneKind::Magnitude => (
                y(view.tf.magnitude_db, "dB", Steps::Decimal),
                "Magnitude dB".to_string(),
            ),
            TfPaneKind::Phase => match view.tf.phase {
                PhaseView::Wrapped => (
                    y(Range::new(-180.0, 180.0), "°", Steps::Degrees),
                    "Phase °".to_string(),
                ),
                PhaseView::Unwrapped { range } => (
                    y(range, "°", Steps::Degrees),
                    "Phase ° (unwrapped)".to_string(),
                ),
                PhaseView::GroupDelay { range_ms } => (
                    y(range_ms, "ms", Steps::Decimal),
                    format!("Group delay ms · {}", group_delay_span_text(&shown)),
                ),
            },
            // γ² = 1 (a fully coherent path) sits the overlay's inset below the top edge:
            // on the edge the curve merges into the border line and the pane reads empty.
            // The tick step is chosen over the whole pane height, so the inset costs no
            // ticks (0.5 stays labelled).
            TfPaneKind::Coherence => (
                axis::axis_with_density(
                    Range::new(0.0, 1.0),
                    plot.bottom(),
                    plot.y + OVERLAY_INSET,
                    "γ²",
                    Steps::Decimal,
                    plot.h,
                ),
                "Coherence γ²".to_string(),
            ),
        };
        let band = (overlay && kind == TfPaneKind::Magnitude).then(|| {
            let band = Rect::new(
                plot.x,
                plot.y + OVERLAY_INSET,
                plot.w,
                (plot.h * OVERLAY_FRACTION - OVERLAY_INSET).max(1.0),
            );
            CoherenceOverlay {
                band,
                axis: axis::linear_axis(Range::new(0.0, 1.0), band.bottom(), band.y, "γ²"),
            }
        });
        // The title (and, below, the legend) sits under the overlay band so the coherence
        // curve never runs through text.
        let title_at = [
            plot.x + 6.0,
            band.as_ref().map_or(plot.y, |o| o.band.bottom()) + 4.0,
        ];
        canvas::pane_frame_at(
            &mut c,
            plot,
            &x_axis,
            &y_axis,
            pi == last,
            &title,
            title_at,
            Style {
                chrome: view.chrome,
                theme,
            },
        );
        if pi == 0 {
            // On the title's line, as every plot's caption is on its top line.
            let line = Rect::new(plot.x, title_at[1] - 4.0, plot.w, plot.h);
            let title_end = title_at[0] + canvas::text_width(&title, theme.small_font_size);
            let caption = crate::caption::Caption::of_inputs(&status.inputs);
            crate::caption::draw(&mut c.base, &caption, line, title_end, view.chrome, theme);
        }
        crate::unresolved::draw(&mut c, plot, &xm, &marks, theme);
        let ym = y_axis.mapping;
        if kind == TfPaneKind::Magnitude && view.range_band_shown() {
            for (i, (t, d)) in traces.iter().zip(&shown).enumerate() {
                if let Some(band) = t.range.and_then(|r| r.band) {
                    let mut edges = crate::range_band::edges(band, d.offset_db, t.blank_below);
                    if let Some(s) = &spliced {
                        bins::band_outside(&d.freqs, &mut edges, &s.traces[i], &s.spans[i]);
                    }
                    let cols = visible_columns(&d.freqs, xm.range.lo, xm.range.hi);
                    crate::range_band::draw(
                        &mut c,
                        plot,
                        (&xm, &ym),
                        &d.freqs,
                        &edges,
                        cols,
                        theme,
                    );
                }
            }
        }
        if kind != TfPaneKind::Coherence {
            canvas::hline(&mut c, plot, ym.to_px(0.0), theme.zero_line);
        }
        if let Some(o) = &band {
            overlay_frame(
                &mut c,
                plot,
                o,
                Style {
                    chrome: view.chrome,
                    theme,
                },
            );
        }

        for (i, t) in drawn.iter().enumerate() {
            let cols = visible_columns(&t.freqs, xm.range.lo, xm.range.hi);
            let xs: Vec<f32> = t.freqs[cols.clone()].iter().map(|f| xm.to_px(*f)).collect();
            let values: &[f64] = match kind {
                TfPaneKind::Magnitude => &t.magnitude_db,
                TfPaneKind::Phase => match view.tf.phase {
                    PhaseView::Wrapped => &t.phase_wrapped_deg,
                    PhaseView::Unwrapped { .. } => &t.phase_unwrapped_deg,
                    PhaseView::GroupDelay { .. } => &t.group_delay_s,
                },
                TfPaneKind::Coherence => &t.coherence,
            };
            let scale = match (kind, view.tf.phase) {
                (TfPaneKind::Phase, PhaseView::GroupDelay { .. }) => 1000.0,
                _ => 1.0,
            };
            // The coherence trace itself is never faded by coherence.
            let alpha = (kind != TfPaneKind::Coherence && view.tf.coherence.alpha)
                .then(|| &t.alpha[cols.clone()]);
            let wrapped = kind == TfPaneKind::Phase && view.tf.phase == PhaseView::Wrapped;
            let mut stroke = trace_stroke(t, selected == Some(t.key), theme);
            // A held cross-rig result's phase is drawn faint: its magnitude stands, but its
            // time base is not known to hold across the stop.
            if kind == TfPaneKind::Phase && traces.iter().any(|s| s.key == t.key && s.faint_phase) {
                stroke.color = stroke.color.with_alpha(FAINT_PHASE_ALPHA);
            }
            let joined = t.joined.get(cols.clone()).unwrap_or_default();
            // The band is kept on the curve's own columns: a curve spliced from analysis
            // stages is on others, and draws none.
            let min_max = (kind == TfPaneKind::Magnitude && spliced.is_none())
                .then(|| traces.get(i).and_then(|s| s.min_max))
                .flatten()
                .and_then(|m| m.edges(t.freqs.len(), t.offset_db));
            if let Some(mm) = min_max {
                // Under the curves (a layer's bands go under its lines), never faded by
                // coherence: it is where the curve has been, as the hold is.
                c.data.bands.extend(crate::min_max::band(
                    &xs,
                    mm.slice(cols.clone()),
                    &ym,
                    stroke.color.with_alpha(theme.fill_alpha),
                    plot,
                ));
            }
            c.data.polylines.extend(trace_line(
                &xs,
                &values[cols.clone()],
                |v| ym.to_px(v * scale),
                alpha,
                joined,
                wrapped,
                stroke,
                plot,
            ));
            c.data.points.extend(bin_points(
                &xs,
                &values[cols.clone()],
                |v| ym.to_px(v * scale),
                alpha,
                joined,
                stroke,
                plot,
            ));
            if let (TfPaneKind::Magnitude, Some(hold)) = (kind, &t.hold_db) {
                // Over the live curve, fainter, as a spectrum's hold is; never faded by
                // coherence: it is where the curve has been, not how sure it is now.
                c.data.polylines.extend(trace_line(
                    &xs,
                    &hold[cols.clone()],
                    |v| ym.to_px(v),
                    None,
                    joined,
                    false,
                    Stroke::solid(stroke.color.with_alpha(theme.peak_alpha), theme.trace_width),
                    plot,
                ));
            }
            if let Some(o) = &band {
                let om = o.axis.mapping;
                let stroke = Stroke {
                    color: stroke.color.with_alpha(OVERLAY_ALPHA),
                    ..stroke
                };
                c.data.polylines.extend(trace_line(
                    &xs,
                    &t.coherence[cols.clone()],
                    |v| om.to_px(v),
                    None,
                    joined,
                    false,
                    stroke,
                    plot,
                ));
            }
        }
        if band.is_some() {
            coherence_overlay = band;
        }
        panes.push(TfPane {
            kind,
            plot,
            y_axis,
            title,
        });
    }

    // Legend and cursor values, top-left / top-right of the first pane.
    let nudges: Vec<(f64, f64, bool)> = traces
        .iter()
        .map(|t| (t.nudge.0, t.delay_nudge.0, t.compared))
        .collect();
    // After the panes are drawn: a blend is never drawn, only said by the cursor, with the
    // marker off too, since it is why a grid column is read among drawn bins.
    if let Some(s) = &spliced {
        marks.extend(bins::blend_marks(traces, s, bins::marked(traces, &shown)));
    }
    let forced = bins::forced(traces, view.tf.phase);
    let mask = common_mask(traces);
    // Curves of one pane at different smoothings read differently at a narrow peak: each
    // says its own then, the unsmoothed ones too. An EQ set's filter curve is computed,
    // not measured, and takes no smoothing.
    let measured = || shown.iter().filter(|t| !t.dashed);
    let mixed =
        measured().any(|t| t.smoothing.is_some()) && measured().any(|t| t.smoothing.is_none());
    let legend: Vec<LegendEntry> = shown
        .iter()
        .zip(&nudges)
        .zip(traces)
        .enumerate()
        .map(|(i, ((t, (n, s, c)), src))| {
            let mut e = legend_entry(t, *n, *s, selected == Some(t.key), *c);
            let said = e.tags.len();
            if mixed && !t.dashed && t.smoothing.is_none() {
                e.tags.push(UNSMOOTHED.to_owned());
            }
            let spans = spliced.as_ref().and_then(|s| s.spans.get(i));
            let tags = bins::legend_tags(
                src,
                spans.map_or(&[][..], Vec::as_slice),
                forced,
                view.range_band_shown(),
            );
            if view.range_band
                && let Some(r) = src.range
            {
                e.tags.push(crate::range_band::legend_text(r.spread));
            }
            // Bins kept on the grid for a hold or a band name it already.
            let extents = crate::trace::extent_tags(t.hold_db.is_some(), src.min_max.is_some())
                .filter(|x| !tags.iter().any(|tag| tag.contains(x)))
                .map(str::to_owned)
                .collect::<Vec<_>>();
            // First of these: the row's end is what a small pane cuts.
            if mask.is_none() && src.coherence.is_some() {
                e.tags.extend(src.blank_below.map(mask_text));
            }
            e.tags.extend(tags);
            e.tags.extend(extents);
            for tag in &e.tags[said..] {
                e.text = format!("{} · {tag}", e.text);
            }
            e
        })
        .collect();
    let mut cursor = view
        .cursor_hz
        .filter(|_| view.chrome.cursor())
        .and_then(|hz| readout::cursor_readout(drawn, hz, view.tf.phase));
    if let Some(cr) = cursor.as_mut() {
        // The form of what the cursor reads, on the curve it snapped to: a bin or a column.
        let at = view.cursor_hz.and_then(|hz| {
            drawn
                .iter()
                .enumerate()
                .find_map(|(i, d)| d.nearest_estimate(hz).map(|c| (i, c)))
        });
        if let Some(form) =
            at.and_then(|(i, c)| bins::form_note(traces, spliced.as_ref(), i, c, cr.freq_hz))
        {
            cr.freq = format!("{} · {form}", cr.freq);
        }
        if let Some(note) = crate::unresolved::note_at(&marks, cr.freq_hz) {
            cr.freq = format!("{} · {note}", cr.freq);
        }
    }
    let delay = reference.as_ref().map(|r| {
        let name = shown
            .iter()
            .find(|t| t.key == r.key)
            .map_or(String::new(), |t| t.name.clone());
        // Across two rigs the delay includes the unmeasured clock offset between them: no
        // distance can be read from it.
        let between = traces
            .iter()
            .find(|t| t.key == r.key)
            .and_then(|t| t.delay_between.as_ref());
        match between {
            Some((ours, theirs)) => format!(
                "ref {name} {}",
                crate::cross_rig::delay_basis(r.delay.0, ours, theirs)
            ),
            None => format!(
                "ref {name} {}",
                readout::delay_readout(r.delay.0, view.temperature_c)
            ),
        }
    });
    let mut legend_box = None;
    let mut legend_hits = Vec::new();
    let mut readout_box = None;
    let mut readout_area = None;
    if let Some(&(_, top)) = panes_at.first() {
        // The text starts under the pane title, which in overlay mode sits under the
        // coherence band.
        let block = coherence_overlay
            .as_ref()
            .map_or(top.y, |o: &CoherenceOverlay| o.band.bottom());
        let area_top = block + 16.0;
        let area = Rect::new(top.x, area_top, top.w, (top.bottom() - area_top).max(1.0));
        let notes: Vec<String> = delay.iter().cloned().chain(mask.map(mask_text)).collect();
        let styles: Vec<RowStyle> = legend
            .iter()
            .zip(&shown)
            .map(|(e, t)| RowStyle {
                color: trace_stroke(t, e.selected, theme).color,
                dim: e.stale,
                selected: e.selected,
            })
            .collect();
        let (placed, hits) = crate::legend::legend_plate(
            &mut c.overlay,
            &legend,
            &styles,
            &notes,
            view,
            area,
            top,
            theme,
        );
        legend_hits = hits;
        if let Some(cr) = &cursor {
            // At the top right as on every pane, the legend keeping only names: the
            // frequency, then each curve's values in its colour.
            let lines: Vec<(String, Color)> = std::iter::once((cr.freq.clone(), theme.text))
                .chain(cr.rows.iter().filter_map(|r| {
                    let t = drawn.iter().find(|t| t.key == r.key)?;
                    let text = readout::row(&[&r.name, &r.magnitude, &r.phase, &r.coherence]);
                    Some((text, trace_stroke(t, false, theme).color))
                }))
                .collect();
            let plate_area = Rect::new(top.x, block, top.w, (top.bottom() - block).max(1.0));
            readout_area = Some(plate_area);
            readout_box = Some(crate::plate::readout(
                &mut c.overlay,
                &lines,
                plate_area,
                &placed.iter().map(|b| b.rect).collect::<Vec<_>>(),
                &view.plates.readout,
                view.plate_hover,
                theme,
            ));
            // Under the plates: the line runs behind the legend, never through its text.
            for (_, plot) in &panes_at {
                canvas::vline(&mut c.data, *plot, xm.to_px(cr.freq_hz), theme.cursor);
            }
        }
        legend_box = placed;
    }
    let mag = panes.iter().find(|p| p.kind == TfPaneKind::Magnitude);
    let mark = cursor
        .as_ref()
        .and_then(|_| mark::readout(traces, drawn, view));
    let mark_box = mark.as_ref().and_then(|m| {
        let plots: Vec<Rect> = panes_at.iter().map(|(_, r)| *r).collect();
        mark::line(&mut c, &plots, xm.to_px(m.freq_hz), theme);
        let area = readout_area.or_else(|| mag.map(|p| p.plot))?;
        let avoid: Vec<Rect> = legend_box
            .iter()
            .map(|b| b.rect)
            .chain(readout_box.map(|b| b.rect))
            .collect();
        Some(crate::plate::mark(
            &mut c.overlay,
            &m.lines,
            area,
            readout_box.as_ref().map(|b| (b, &view.plates.readout)),
            &avoid,
            &view.plates.mark,
            view.plate_hover,
            theme,
        ))
    });
    // The curve the pane follows says whether its peaks and dips are tracked (its
    // measurement's peak mode).
    let tracks = extremes::tracked(traces).is_some_and(|i| traces[i].tracks);
    let extremes = match mag.filter(|_| tracks) {
        Some(p) => extremes::extremes(
            &mut c,
            traces,
            &shown,
            cache,
            p.plot,
            &xm,
            &p.y_axis.mapping,
            view.chrome.peak_marks(),
            view.temperature_c,
            theme,
        ),
        None => {
            if !tracks {
                cache.clear_extremes();
            }
            None
        }
    };
    let (extremes_list, extremes_box) = extremes
        .as_ref()
        .filter(|_| view.chrome.peak_marks())
        .zip(mag)
        .map(|(e, p)| {
            let text = extremes::list_text(e, shown.len() > 1);
            let avoid: Vec<Rect> = legend_box
                .iter()
                .map(|b| b.rect)
                .chain(readout_box.map(|b| b.rect))
                .chain(mark_box.map(|b| b.rect))
                .collect();
            let b = crate::peak_marks::list_plate(&mut c, &text, p.plot, &avoid, view, theme);
            (text, b)
        })
        .unzip();

    TfScene {
        scene: c.into_scene(size),
        x_axis,
        panes,
        reference,
        traces: shown,
        legend,
        legend_box,
        legend_hits,
        cursor,
        readout_box,
        mark,
        mark_box,
        extremes,
        extremes_list,
        extremes_box,
        delay,
        coherence_overlay,
        strip: strip.rect,
        banners: strip.rows,
        unresolved: marks,
        bins: spliced,
    }
}

pub mod bins;
pub(crate) mod extremes;
mod line;
mod mark;
pub use extremes::{Comb, TfExtremes};
pub use mark::jump;

#[cfg(test)]
pub(crate) mod tests;
