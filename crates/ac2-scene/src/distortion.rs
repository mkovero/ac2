//! Sweep results: the fundamental's response over the harmonic distortion of each order and
//! the total (THD), in dB re the fundamental or in percent, each order drawn at the
//! bound its own noise sets where it is within the noise (`docs/design/sweep-distortion.md`, "Display"); the
//! readouts the CLI prints come from here too.
//!
//! A distortion value is shown only where the daemon's analysis says it is one: measured and
//! at least `info.floor_margin` above the noise in its window ([`DistortionCurve::valid`]).
//! Anywhere else it reads "<" that bound (floor + margin), never a number that is really
//! noise. Harmonic `k` measured at `k·f` is drawn at the fundamental `f`.

use ac2_proto::model::{
    CurveReadings, DistortionCurve, HarmonicCurve, SweepData, SweepReadings, TraceData,
};

use crate::axis::{self, Axis, Range};
use crate::banner::{BannerRow, Status};
use crate::canvas::{self, Canvas, Margins, PANE_GAP, anchor, gapped, label, visible_columns};
use crate::format;
use crate::grid::nearest_on_axis;
use crate::plate::PlateStack;
use crate::primitives::{
    Band, BandPoint, Color, Dash, HAlign, Polyline, Rect, Scene, Stroke, VAlign, Viewport,
};
use crate::theme::Theme;
use crate::view::Style;
use crate::view::{DistortionUnit, ViewState};

pub mod level_steps;
mod mark;
mod peaks;
pub(crate) mod plates;
mod reading;
mod summary_text;
mod sweep_ir;
pub use level_steps::{StepsLook, level_steps_scene};
pub use mark::jump;
pub use reading::*;
pub use summary_text::{SummaryText, summary_text};
pub use sweep_ir::{harmonic_marks, ir_frame, sweep_ir_scene};

/// Cursor readout of the distortion view.
#[derive(Clone, Debug, PartialEq)]
pub struct DistortionCursor {
    pub freq_hz: f64,
    pub freq: String,
    /// `(name, value)`: the fundamental, every order, THD, then the reference's own orders
    /// when drawn.
    pub rows: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DistortionScene {
    pub scene: Scene,
    /// Fundamental response.
    pub fundamental: Rect,
    /// Distortion.
    pub plot: Rect,
    pub x_axis: Axis,
    pub y_fundamental: Axis,
    pub y_axis: Axis,
    /// The legend's rows, on the legend plate as on the transfer view: the run (its
    /// fundamental's colour), its orders and THD, the compared runs, the reference's dotted
    /// mark when its orders are drawn, then the two floor marks.
    pub legend: Vec<LegendEntry>,
    /// The legend's shown rows as drawn (cut to the plate's width; the rest scroll).
    pub legend_shown: Vec<String>,
    /// Where the legend went (`None`: hidden or nothing to name): the UI moves, resizes and
    /// scrolls it.
    pub legend_box: Option<crate::legend::LegendBox>,
    /// Where each shown legend row is, for a click to select its run.
    pub legend_hits: Vec<crate::legend::LegendHit>,
    /// The caption as drawn beside the fundamental's axis title: the inputs, the window,
    /// CLIPPED ([`crate::caption`]); empty when nothing fits.
    pub caption: String,
    pub cursor: Option<DistortionCursor>,
    /// The plate of the cursor's values.
    pub readout_box: Option<crate::plate::PlateBox>,
    /// The cursor read against its mark ([`ViewState::cursor_mark_hz`]) on the
    /// fundamental's curve; `None` without a mark, or while the cursor is off or hidden.
    pub mark: Option<crate::readout::MarkReadout>,
    /// The mark's plate, in a bottom corner of the fundamental's plot unless dragged.
    pub mark_box: Option<crate::plate::PlateBox>,
    /// The response's peaks and dips (P), marked on the fundamental; `None` unless asked.
    pub extremes: Option<crate::tf::TfExtremes>,
    /// Their list as drawn, and its plate at the distortion plot's bottom right: the
    /// fundamental's plot is a third of the pane, too low for the list's fixed rows.
    pub extremes_list: Option<String>,
    pub extremes_box: Option<crate::plate::PlateBox>,
    /// Where an order reads near the reference's own
    /// ([`near_reference_text`]), one line each, along the bottom of the distortion plot
    /// at its full length (a plate cuts a line to its width, and this one says which
    /// readings not to trust); shown whether or not the reference's lines are, and with the
    /// readings: none at traces only (T).
    pub near_reference: Vec<String>,
    /// The run's summary as `ac2 sweep run` prints it (its head, then a line per reading),
    /// on its plate; empty without a run of its own, or at traces only (T).
    pub summary: Vec<String>,
    pub summary_box: Option<crate::plate::PlateBox>,
    /// Ranges the sweep's response does not resolve at its grid (shaded in the fundamental's
    /// pane) and those its harmonics do not (shaded in the distortion pane); empty when the
    /// marker is off or the trace does not say.
    pub unresolved_response: Vec<crate::unresolved::RangeMark>,
    pub unresolved_harmonics: Vec<crate::unresolved::RangeMark>,
    /// Why nothing is drawn, when that is the case.
    pub note: Option<String>,
    pub strip: Rect,
    pub banners: Vec<BannerRow>,
}

impl DistortionScene {
    /// The plates the operator moves, in drawing order (the last on top).
    pub fn plates(&self) -> Vec<crate::plate::PlateBox> {
        self.legend_box
            .as_ref()
            .map(|b| b.plate)
            .into_iter()
            .chain(self.readout_box)
            .chain(self.mark_box)
            .chain(self.extremes_box)
            .chain(self.summary_box)
            .collect()
    }
}

/// Axis title of the fundamental's response.
const FUNDAMENTAL_TITLE: &str = "Fundamental dB";

/// The fundamental's row in the cursor values.
pub const FUNDAMENTAL: &str = "fund";

/// Colour of harmonic order `k` (and THD as order 0).
pub fn order_color(theme: &Theme, order: u8) -> Color {
    if order == 0 {
        theme.text
    } else {
        theme.trace_color(usize::from(order))
    }
}

/// Colour of crosstalk input `j` (0-based) of `s`: the next trace colours after its highest
/// order's, so no crosstalk curve shares an order's colour.
pub fn crosstalk_color(theme: &Theme, s: &SweepData, j: usize) -> Color {
    let top = s.harmonics.iter().map(|h| h.order).max().unwrap_or(1);
    theme.trace_color(usize::from(top) + 1 + j)
}

/// y value drawn for a level in dB re fundamental.
fn y_value(db: f64, unit: DistortionUnit) -> f64 {
    match unit {
        DistortionUnit::Db => db,
        DistortionUnit::Percent => percent(db),
    }
}

/// The sweep's caption: its `inputs`, the repeats × duration that set its noise floor and
/// the window that shapes every curve (a narrow pane drops the repeats first, then the
/// window), and CLIPPED and clocks that did not hold, state tags that stay at every width:
/// they say the result is, or may be, wrong.
fn caption_of(inputs: &str, s: &SweepData, clocks_lost: &[String]) -> crate::caption::Caption {
    let i = &s.info;
    let runs = format!("{} × {} s", i.repeats, format::fixed(i.duration.0, 2));
    let window = format!(
        "window {} + {}",
        format::ms(i.window_pre.0, 0),
        format::ms(i.window_post.0, 0)
    );
    crate::caption::Caption {
        inputs: inputs.to_owned(),
        details: vec![crate::caption::line(&[&runs, &window]), window],
        tags: i
            .clipped
            .then(|| "CLIPPED".to_owned())
            .into_iter()
            .chain(crate::cross_rig::clocks_lost_tag(clocks_lost))
            .collect(),
    }
}

/// An order within the noise, drawn at its floor: thin, dashed, its colour faded.
fn floor_stroke(color: Color, theme: &Theme) -> Stroke {
    Stroke {
        color: color.with_alpha(0.6),
        width: theme.trace_width * 0.75,
        dash: Some(Dash {
            on: 4.0,
            off: 3.0,
            offset: 0.0,
        }),
    }
}

/// The reference input's own order: dotted and fainter than a floor line, so it reads as
/// context behind the measurement rather than as one.
fn reference_stroke(color: Color, theme: &Theme) -> Stroke {
    Stroke {
        color: color.with_alpha(0.45),
        width: theme.trace_width * 0.75,
        dash: Some(Dash {
            on: 1.5,
            off: 3.0,
            offset: 0.0,
        }),
    }
}

/// Shading under the lowest order's floor.
fn noise_color(theme: &Theme) -> Color {
    theme.text_dim.with_alpha(0.25)
}

/// Polyline through the runs of finite `ys`, broken between runs. A run of one column is
/// drawn across that column's cell (half-way to each neighbour): the value stands for the
/// band around the column, and a lone point would otherwise be a dot in a small pane.
fn runs(xs: &[f32], ys: &[f32]) -> Vec<[f32; 2]> {
    let n = xs.len().min(ys.len());
    let ok = |i: usize| xs[i].is_finite() && ys[i].is_finite();
    let mut out: Vec<[f32; 2]> = Vec::new();
    let mut i = 0;
    while i < n {
        if !ok(i) {
            i += 1;
            continue;
        }
        let start = i;
        while i < n && ok(i) {
            i += 1;
        }
        if !out.is_empty() {
            out.push([f32::NAN, f32::NAN]);
        }
        if i - start == 1 {
            let x = xs[start];
            let left = (start > 0).then(|| (x - xs[start - 1]) / 2.0);
            let right = (start + 1 < xs.len()).then(|| (xs[start + 1] - x) / 2.0);
            let (l, r) = match (left, right) {
                (Some(l), Some(r)) => (l, r),
                (Some(l), None) => (l, l),
                (None, Some(r)) => (r, r),
                (None, None) => (1.0, 1.0),
            };
            let (l, r) = (
                if l.is_finite() { l } else { 1.0 },
                if r.is_finite() { r } else { 1.0 },
            );
            out.push([x - l, ys[start]]);
            out.push([x + r, ys[start]]);
        } else {
            out.extend((start..i).map(|k| [xs[k], ys[k]]));
        }
    }
    out
}

/// A sweep trace's curves with what the daemon said of them.
fn read(d: &TraceData) -> Option<(&SweepData, &SweepReadings)> {
    Some((d.sweep.as_ref()?, d.sweep_readings.as_deref()?))
}

/// A compared run's legend name: `Run 2 · cmp`.
pub fn compared_name(name: &str) -> String {
    format!("{name} · {}", crate::trace::COMPARED)
}

/// A compared run's legend row, in the run's own colour.
fn compared_entry(v: &SweepView<'_>) -> LegendEntry {
    LegendEntry {
        name: v.legend_name(compared_name(&v.data.meta.edit.name)),
        color: v.color,
        mark: LegendMark::Line,
        key: v.key(),
        selected: v.selected,
    }
}

/// A compared run (C) over the pane's own: its fundamental in the upper pane, and its
/// orders and THD where they are valid, all in the run's own colour — the order colours
/// belong to the pane's run, and a compared run's floors would be clutter read as levels.
#[allow(clippy::too_many_arguments)]
fn draw_compared(
    c: &mut Canvas,
    v: &SweepView<'_>,
    s: &SweepData,
    said: &SweepReadings,
    plot: Rect,
    fundamental: Rect,
    xm: &axis::Mapping,
    ym: &axis::Mapping,
    fm: &axis::Mapping,
    unit: DistortionUnit,
    theme: &Theme,
) {
    let cols = visible_columns(v.freqs, xm.range.lo, xm.range.hi);
    let xs: Vec<f32> = v.freqs[cols.clone()].iter().map(|f| xm.to_px(*f)).collect();
    let curves = s
        .harmonics
        .iter()
        .zip(&said.harmonics)
        .map(|(h, r)| (h.order, &h.curve, r))
        .chain(std::iter::once((0u8, &s.thd, &said.thd)));
    for (order, curve, said) in curves {
        let ys: Vec<f32> = cols
            .clone()
            .map(|i| match reading(curve, said, i) {
                Reading::Level(l) => ym.to_px(y_value(l, unit)),
                _ => f32::NAN,
            })
            .collect();
        let points = runs(&xs, &ys);
        if !points.is_empty() {
            let width = if order == 0 { 1.2 } else { 0.8 } * theme.trace_width;
            c.data.polylines.push(Polyline::clipped(
                points,
                Stroke::solid(v.color.with_alpha(0.8), width),
                plot,
            ));
        }
    }
    let ys: Vec<f32> = cols.map(|i| fm.to_px(v.level(i))).collect();
    let (points, _) = gapped(&xs, &ys, None, |_, _| false);
    if !points.is_empty() {
        c.data.polylines.push(Polyline::clipped(
            points,
            Stroke::solid(v.color, theme.trace_width),
            fundamental,
        ));
    }
}

/// The distortion view of `t`: the fundamental's magnitude above, the distortion below.
/// `compared` runs (C) are drawn over it in their own colours, tagged `cmp` in the legend.
/// Without a run of its own the pane says `missing`: whose run it waits for and what
/// starts one ([`crate::missing`]).
pub fn distortion_scene(
    t: Option<SweepView<'_>>,
    compared: &[SweepView<'_>],
    missing: &str,
    status: &Status,
    view: &ViewState,
    theme: &Theme,
    size: Viewport,
) -> DistortionScene {
    let mut c = Canvas::of(size, theme, view.naked());
    let m = Margins::of(view);
    let right = crate::freq_column::right(m.right, view);
    let plot_w = (size.width - m.left - right).max(1.0);
    let strip = canvas::banner_strip(&mut c, status, m.left, plot_w, size, view.naked(), theme);
    let area = canvas::plot_area(m, size, strip.rect.bottom(), right);
    // Fundamental : distortion heights 1 : 2.
    let top_h = ((area.h - PANE_GAP) / 3.0).max(1.0);
    let fundamental = Rect::new(area.x, area.y, area.w, top_h);
    let plot = Rect::new(
        area.x,
        area.y + top_h + PANE_GAP,
        area.w,
        (area.h - top_h - PANE_GAP).max(1.0),
    );
    let unit = view.distortion.unit;
    let x_axis = axis::freq_axis(view.freq.range(), plot.x, plot.right());
    let xm = x_axis.mapping;
    let sweep = t.and_then(|t| {
        let (s, said) = read(t.data)?;
        Some((t, s, said))
    });
    let (unresolved_response, unresolved_harmonics) =
        unresolved_marks(sweep.map(|(t, s, _)| (t, s)), view);

    let compared: Vec<(&SweepView<'_>, &SweepData, &SweepReadings)> = compared
        .iter()
        .filter_map(|v| {
            let (s, said) = read(v.data)?;
            Some((v, s, said))
        })
        .collect();
    // Fundamental: its own range, 40 dB under its maximum (the pane's run's, else the
    // highest compared one's).
    let fund_max = sweep
        .map(|(t, _, _)| t)
        .into_iter()
        .chain(compared.iter().map(|(v, _, _)| **v))
        .flat_map(|t| (0..t.data.mag_db.len()).map(move |i| t.level(i)))
        .filter(|v| v.is_finite())
        .fold(f64::NAN, f64::max);
    let fund_range = if fund_max.is_finite() {
        let hi = (fund_max / 5.0).ceil() * 5.0 + 5.0;
        Range::new(hi - 45.0, hi)
    } else {
        Range::new(-40.0, 5.0)
    };
    let y_fundamental = axis::linear_axis(fund_range, fundamental.bottom(), fundamental.y, "dB");
    let fund_x = axis::freq_axis(view.freq.range(), fundamental.x, fundamental.right());
    canvas::pane_frame(
        &mut c,
        fundamental,
        &fund_x,
        &y_fundamental,
        false,
        FUNDAMENTAL_TITLE,
        Style {
            chrome: view.chrome,
            theme,
        },
    );
    crate::unresolved::draw(
        &mut c,
        fundamental,
        &fund_x.mapping,
        &unresolved_response,
        theme,
    );

    let margin = sweep.map_or(6.0, |(_, s, _)| s.info.floor_margin.0);
    // Percent on a log axis over the same ratios as the dB view: equal ratios keep equal
    // distances, so 0.01 % and 10 % are both readable and the picture does not change shape
    // when the unit does.
    let title = match unit {
        DistortionUnit::Db => "dB re fundamental",
        DistortionUnit::Percent => "% of fundamental",
    };
    let range_db = view.distortion.range_db;
    let y_axis = match unit {
        DistortionUnit::Db => axis::linear_axis(range_db, plot.bottom(), plot.y, "dB"),
        DistortionUnit::Percent => axis::percent_axis(
            Range::new(percent(range_db.lo), percent(range_db.hi)),
            plot.bottom(),
            plot.y,
            "%",
        ),
    };
    canvas::pane_frame(
        &mut c,
        plot,
        &x_axis,
        &y_axis,
        true,
        title,
        Style {
            chrome: view.chrome,
            theme,
        },
    );
    crate::unresolved::draw(&mut c, plot, &xm, &unresolved_harmonics, theme);
    let ym = y_axis.mapping;

    let mut legend = Vec::new();
    let mut caption = String::new();
    // They qualify the readings; traces only (T) shows no readings, so they go with the
    // axis labels and the cursor's values.
    let near_reference: Vec<String> = sweep
        .filter(|_| view.chrome.labels())
        .map(|(_, s, said)| summary(s, said).near_reference)
        .unwrap_or_default()
        .iter()
        .map(near_reference_text)
        .collect();
    // The reference input's own orders, those the measurement has, when shown.
    let reference: Vec<(&HarmonicCurve, &CurveReadings)> = sweep
        .filter(|_| view.distortion.reference)
        .and_then(|(_, s, said)| {
            let r = s.reference_harmonics.as_deref()?;
            Some(
                r.iter()
                    .zip(&said.reference_harmonics)
                    .filter(|(r, _)| s.harmonics.iter().any(|h| h.order == r.order))
                    .collect(),
            )
        })
        .unwrap_or_default();
    let note = match sweep {
        None => Some(missing.to_string()),
        Some(_) => None,
    };
    // Under the pane's own run, so that one stays on top.
    for (v, s, said) in &compared {
        draw_compared(
            &mut c,
            v,
            s,
            said,
            plot,
            fundamental,
            &xm,
            &ym,
            &y_fundamental.mapping,
            unit,
            theme,
        );
    }
    if let Some((t, s, said)) = sweep {
        // Right of the axis title, with a gap; never over it.
        let room = fundamental.w
            - 12.0
            - canvas::text_width(FUNDAMENTAL_TITLE, theme.small_font_size)
            - 18.0;
        if view.chrome.caption() {
            caption = caption_of(&status.inputs, s, &t.data.meta.clocks_lost)
                .fit(room, theme.small_font_size);
        }
        let cols = visible_columns(t.freqs, xm.range.lo, xm.range.hi);
        let xs: Vec<f32> = t.freqs[cols.clone()].iter().map(|f| xm.to_px(*f)).collect();

        // Under the lowest order's floor every order is within the noise: shaded from the
        // bottom of the plot up.
        let points: Vec<BandPoint> = cols
            .clone()
            .zip(&xs)
            .map(|(i, x)| {
                let f = said.lowest_floor.get(i).map_or(f64::NAN, |v| f64::from(*v));
                let y = ym.to_px(y_value(f, unit)).clamp(plot.y, plot.bottom());
                BandPoint {
                    x: *x,
                    y0: if f.is_finite() {
                        plot.bottom()
                    } else {
                        f32::NAN
                    },
                    y1: y,
                }
            })
            .collect();
        c.data.bands.push(Band {
            points,
            color: noise_color(theme),
            clip: Some(plot),
        });
        // Behind the measurement's own: only where the reference's order is valid (its
        // floor would be noise drawn as context).
        for (r, said) in &reference {
            let ys: Vec<f32> = cols
                .clone()
                .map(|i| match reading(&r.curve, said, i) {
                    Reading::Level(v) => ym.to_px(y_value(v, unit)),
                    _ => f32::NAN,
                })
                .collect();
            let points = runs(&xs, &ys);
            if !points.is_empty() {
                c.data.polylines.push(Polyline::clipped(
                    points,
                    reference_stroke(order_color(theme, r.order), theme),
                    plot,
                ));
            }
        }
        // The orders, THD drawn heavier, then each crosstalk input in its own colour: a
        // curve re the fundamental as an order is, so it reads and floors as one.
        let curves: Vec<(String, Color, f32, &DistortionCurve, &CurveReadings)> = s
            .harmonics
            .iter()
            .zip(&said.harmonics)
            .map(|(h, r)| {
                let color = order_color(theme, h.order);
                (order_name(h.order), color, theme.trace_width, &h.curve, r)
            })
            .chain(std::iter::once((
                "THD".to_string(),
                order_color(theme, 0),
                theme.trace_width * 1.4,
                &s.thd,
                &said.thd,
            )))
            .chain(
                s.crosstalk
                    .iter()
                    .zip(&said.crosstalk)
                    .enumerate()
                    .map(|(j, (x, r))| {
                        let color = crosstalk_color(theme, s, j);
                        (
                            crosstalk_name(&x.name),
                            color,
                            theme.trace_width,
                            &x.curve,
                            &r.curve,
                        )
                    }),
            )
            .collect();
        legend.push(LegendEntry {
            name: t.legend_name(t.data.meta.edit.name.clone()),
            color: t.color,
            mark: LegendMark::Line,
            key: t.key(),
            selected: t.selected,
        });
        for &(ref name, color, width, curve, said) in &curves {
            let readings: Vec<Reading> = cols.clone().map(|i| reading(curve, said, i)).collect();
            // Where the order is within the noise, the bound the readout says it is under,
            // dashed; where it is valid, its level, solid.
            let floor_ys: Vec<f32> = readings
                .iter()
                .map(|r| match r {
                    Reading::BelowFloor(f) => ym.to_px(y_value(*f, unit)),
                    _ => f32::NAN,
                })
                .collect();
            let points = runs(&xs, &floor_ys);
            if !points.is_empty() {
                c.data
                    .polylines
                    .push(Polyline::clipped(points, floor_stroke(color, theme), plot));
            }
            let ys: Vec<f32> = readings
                .iter()
                .map(|r| match r {
                    Reading::Level(v) => ym.to_px(y_value(*v, unit)),
                    _ => f32::NAN,
                })
                .collect();
            let points = runs(&xs, &ys);
            if !points.is_empty() {
                c.data
                    .polylines
                    .push(Polyline::clipped(points, Stroke::solid(color, width), plot));
            }
            legend.push(LegendEntry {
                name: name.clone(),
                color,
                mark: LegendMark::Line,
                key: t.key(),
                selected: false,
            });
        }
        legend.extend(compared.iter().map(|(v, _, _)| compared_entry(v)));
        // What the dotted, dashed and shaded parts of the run's picture are: rows of the
        // run's, so a click on one selects it as its other rows do.
        let sample = |name: &str, mark| LegendEntry {
            name: name.to_string(),
            color: theme.text_dim,
            mark,
            key: t.key(),
            selected: false,
        };
        if !reference.is_empty() {
            legend.push(sample(REFERENCE, LegendMark::Dotted));
        }
        legend.push(sample(&below_floor(margin), LegendMark::Dashed));
        legend.push(sample(NOISE, LegendMark::Shade));
        // Fundamental magnitude.
        let fm = y_fundamental.mapping;
        let ys: Vec<f32> = cols.clone().map(|i| fm.to_px(t.level(i))).collect();
        let (points, _) = gapped(&xs, &ys, None, |_, _| false);
        if !points.is_empty() {
            c.data.polylines.push(Polyline::clipped(
                points,
                Stroke::solid(t.color, theme.trace_width),
                fundamental,
            ));
        }
    }

    if sweep.is_none() {
        legend.extend(compared.iter().map(|(v, _, _)| compared_entry(v)));
    }
    // On its plate, under the axis title at the distortion plot's top left unless dragged.
    let legend_area = Rect::new(
        plot.x,
        plot.y + plates::LEGEND_TOP,
        plot.w,
        (plot.h - plates::LEGEND_TOP).max(1.0),
    );
    let plates::SweepLegend {
        shown: legend_shown,
        b: legend_box,
        hits: legend_hits,
    } = plates::legend(&mut c.overlay, &legend, view, legend_area, plot, theme);
    crate::caption::place(&mut c.overlay, &caption, fundamental, view.chrome, theme);

    let cursor_hz = view.cursor_hz.filter(|_| view.chrome.cursor());
    // Each value in its curve's colour, as the transfer view's cursor values are.
    let mut row_colors = vec![theme.text];
    let cursor = cursor_hz.zip(sweep).and_then(|(hz, (t, s, said))| {
        let i = nearest_on_axis(t.freqs.iter().copied().enumerate(), hz, &xm)?;
        let f = t.freqs[i];
        let mut rows = vec![(FUNDAMENTAL.to_string(), format::ratio_readout(t.level(i)))];
        row_colors.push(t.color);
        for (h, r) in s.harmonics.iter().zip(&said.harmonics) {
            rows.push((
                order_name(h.order),
                reading_text(reading(&h.curve, r, i), unit),
            ));
            row_colors.push(order_color(theme, h.order));
        }
        rows.push((
            "THD".to_string(),
            reading_text(reading(&s.thd, &said.thd, i), unit),
        ));
        row_colors.push(order_color(theme, 0));
        for (j, (x, r)) in s.crosstalk.iter().zip(&said.crosstalk).enumerate() {
            rows.push((
                crosstalk_row_name(&x.name),
                crosstalk_text(reading(&x.curve, &r.curve, i), margin, unit),
            ));
            row_colors.push(crosstalk_color(theme, s, j));
        }
        for (r, said) in &reference {
            rows.push((
                reference_order_name(r.order),
                reading_text(reading(&r.curve, said, i), unit),
            ));
            row_colors.push(theme.text_dim);
        }
        // The harmonics' note first: the plate reads mostly harmonics.
        let freq = match crate::unresolved::at(&unresolved_harmonics, f)
            .or_else(|| crate::unresolved::at(&unresolved_response, f))
        {
            Some(m) => format!("{} · {}", format::freq_readout(f), m.note),
            None => format::freq_readout(f),
        };
        Some(DistortionCursor {
            freq_hz: f,
            freq,
            rows,
        })
    });
    let mut plates = PlateStack::new(legend_box.as_ref(), view, theme);
    let readout_box = cursor.as_ref().map(|cur| {
        for p in [plot, fundamental] {
            canvas::upright(&mut c.overlay, p, &xm, cur.freq_hz, theme.cursor);
        }
        let lines: Vec<(String, Color)> = std::iter::once(cur.freq.clone())
            .chain(cur.rows.iter().map(|(n, v)| crate::readout::row(&[n, v])))
            .zip(row_colors.iter().copied())
            .collect();
        plates.readout(&mut c.overlay, &lines, plot)
    });
    let mark = cursor
        .as_ref()
        .zip(sweep)
        .and_then(|(_, (t, _, _))| mark::readout(&t, !compared.is_empty(), view, &xm));
    let mark_box = mark.as_ref().map(|m| {
        for p in [plot, fundamental] {
            canvas::upright(
                &mut c.overlay,
                p,
                &xm,
                m.freq_hz,
                canvas::mark_stroke(theme),
            );
        }
        plates.mark(&mut c.overlay, &m.lines, plot)
    });
    let extremes = sweep.filter(|_| view.distortion.peaks).map(|(t, _, _)| {
        peaks::extremes(
            &mut c,
            &t,
            fundamental,
            &xm,
            &y_fundamental.mapping,
            view,
            theme,
        )
    });
    // The list goes with the readings: traces only (T) hides it, as on the transfer view.
    let (extremes_list, extremes_box) = extremes
        .as_ref()
        .filter(|_| view.chrome.peak_marks())
        .map(|e| {
            let text = crate::tf::extremes::list_text(e, !compared.is_empty());
            let b = plates.peaks(&mut c, &text, plot);
            (text, b)
        })
        .unzip();
    // Bottom up from the plot's lower edge, clear of the frequency labels under it.
    let row_h = theme.small_font_size * 1.25 + 2.0;
    let summary: Vec<String> = sweep
        .filter(|_| view.chrome.plates())
        .map(|(_, s, said)| {
            let text = summary_text(s, said);
            std::iter::once(text.head).chain(text.readings).collect()
        })
        .unwrap_or_default();
    let summary_box = (!summary.is_empty()).then(|| {
        let foot = row_h * near_reference.len() as f32;
        let lines: Vec<(String, Color)> = summary.iter().map(|l| (l.clone(), theme.text)).collect();
        plates::summary_plate(
            &mut c.overlay,
            crate::plate::PlateKind::Summary,
            &lines,
            plot,
            foot,
            &plates.rects(),
            view,
            theme,
        )
    });
    for (k, line) in near_reference.iter().rev().enumerate() {
        c.overlay.labels.push(label(
            line.clone(),
            [plot.x + 6.0, plot.bottom() - 4.0 - row_h * k as f32],
            anchor(HAlign::Left, VAlign::Bottom),
            theme.small_font_size,
            theme.text_dim,
        ));
    }
    // The reason nothing is drawn stands for the picture in a window, at every step;
    // drawn naked the pane is simply empty.
    if let Some(n) = &note {
        c.overlay.labels.push(label(
            n.clone(),
            [plot.x + plot.w / 2.0, plot.y + plot.h / 2.0],
            anchor(HAlign::Center, VAlign::Center),
            theme.font_size,
            theme.text_dim,
        ));
    }
    DistortionScene {
        scene: c.into_scene(size),
        fundamental,
        plot,
        x_axis,
        y_fundamental,
        y_axis,
        legend,
        legend_shown,
        legend_box,
        legend_hits,
        caption,
        cursor,
        readout_box,
        mark,
        mark_box,
        extremes,
        extremes_list,
        extremes_box,
        near_reference,
        summary,
        summary_box,
        unresolved_response,
        unresolved_harmonics,
        note,
        strip: strip.rect,
        banners: strip.rows,
    }
}

/// The valid-resolution marks of a sweep's response and of its harmonics.
fn unresolved_marks(
    sweep: Option<(SweepView<'_>, &SweepData)>,
    view: &ViewState,
) -> (
    Vec<crate::unresolved::RangeMark>,
    Vec<crate::unresolved::RangeMark>,
) {
    use crate::unresolved::{Source, marks};
    let Some((t, Some(u))) = sweep.map(|(t, s)| (t, s.unresolved.as_ref())) else {
        return (Vec::new(), Vec::new());
    };
    let Some(&first) = t.freqs.first() else {
        return (Vec::new(), Vec::new());
    };
    if !view.marks() {
        return (Vec::new(), Vec::new());
    }
    (
        marks(Source::Interpolated(&u.response), first, None),
        marks(Source::Interpolated(&u.harmonics), first, Some("harmonics")),
    )
}

#[cfg(test)]
pub(crate) mod tests;
