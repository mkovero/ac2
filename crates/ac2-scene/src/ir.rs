//! Impulse-response pane: linear, log (|h| in dB re peak) or ETC, on a time axis whose
//! origin is the inserted delay.
//!
//! The IR frame's point `i` is at `t0 + i·dt` seconds relative to the inserted delay, so
//! t = 0 is where the delay finder put the arrival; the absolute time is `t + inserted`.
//! The log and ETC views are normalised to their own peak (0 dB = strongest point), which
//! is display scaling, not a level claim. A stored transfer trace captured with an IR
//! ([`stored_ir_scene`]) is drawn the same way, time zero at its delay.

use ac2_proto::frame::IrFrame;
use ac2_proto::model::TraceData;

use crate::axis::{self, Axis, Range};
use crate::banner::{BannerRow, Status};
use crate::canvas::{self, Canvas, anchor, gapped, label};
use crate::format;
use crate::primitives::{Color, HAlign, Polyline, Rect, Scene, Stroke, VAlign, Viewport};
use crate::readout;
use crate::theme::Theme;
use crate::time::Freshness;
use crate::view::{IR_AMPLITUDE_BOUNDS, IrAxes, IrExtent, IrMode, Style, ViewState, level};

#[derive(Clone, Debug, PartialEq)]
pub struct IrScene {
    pub scene: Scene,
    pub plot: Rect,
    pub x_axis: Axis,
    pub y_axis: Axis,
    pub title: String,
    /// The caption as drawn beside the title: the inputs, then
    /// `t = 0 at inserted delay 12.34 ms · 4.24 m @ 20 °C` ([`crate::caption`]).
    pub origin: String,
    /// Why nothing is drawn, when that is the case.
    pub note: Option<String>,
    /// The curve's freshness as its transfer curve's legend says it (`stopped`,
    /// `STALE 3.2 s`, `audio stopped`), or a stored trace's name, drawn after the origin.
    pub tag: Option<String>,
    /// Banner strip above the plot; zero height when no banner is up.
    pub strip: Rect,
    pub banners: Vec<BannerRow>,
    /// Room parameters drawn under the plot (a sweep trace's IR), if any.
    pub room: Option<crate::room::RoomTable>,
    /// The cursor's reading, when the cursor is on.
    pub cursor: Option<IrCursor>,
    /// The plate the cursor's reading is on.
    pub readout_box: Option<crate::plate::PlateBox>,
    /// The cursor read against its mark, when both are set and the cursor is drawn.
    pub mark: Option<peaks::IrMark>,
    /// The mark's plate.
    pub mark_box: Option<crate::plate::PlateBox>,
    /// The marked arrivals, loudest first, while the measurement's peak mode tracks (P).
    pub peaks: Vec<peaks::IrPeakRow>,
    /// The peak list as drawn on its plate.
    pub peaks_list: Option<String>,
    /// The peak list's plate.
    pub peaks_box: Option<crate::plate::PlateBox>,
    /// Simulated reflections marked over a sweep's measured response
    /// ([`crate::room::sim_marks`]); `None` when none are drawn.
    pub sim: Option<crate::room::sim_marks::SimMarks>,
    /// The legend's rows when the view draws several curves ([`overlay::ir_overlay_scene`]),
    /// as drawn; empty with one curve.
    pub legend: Vec<crate::tf::LegendEntry>,
    /// The legend plate, when drawn.
    pub legend_box: Option<crate::legend::LegendBox>,
    /// Where each shown legend row is, for a click to select its curve.
    pub legend_hits: Vec<crate::legend::LegendHit>,
}

impl IrScene {
    /// The plates the operator moves.
    pub fn plates(&self) -> Vec<crate::plate::PlateBox> {
        self.readout_box
            .into_iter()
            .chain(self.legend_box.as_ref().map(|b| b.plate))
            .chain(self.mark_box)
            .chain(self.peaks_box)
            .collect()
    }
}

pub mod overlay;
pub mod peaks;

/// What the IR cursor reads: the sample nearest its time, as the view draws it.
#[derive(Clone, Debug, PartialEq)]
pub struct IrCursor {
    /// The sample's time, ms re t = 0.
    pub t_ms: f64,
    /// `1.25 ms`.
    pub time: String,
    /// `+0.500 FS` (linear), `−12.3 dB` (log, ETC).
    pub value: String,
}

impl IrCursor {
    /// What it reads, in a line: `1.25 ms · +0.500 FS`.
    pub fn text(&self) -> String {
        format!("{} · {}", self.time, self.value)
    }

    /// Its lines on the cursor values' plate, as every pane's: where it is (the time) on
    /// top, then the value.
    pub fn lines(&self) -> [String; 2] {
        [self.time.clone(), self.value.clone()]
    }
}

/// Time of every point, ms re the inserted delay.
pub fn times_ms(frame: &IrFrame) -> Vec<f64> {
    let (t0, dt) = (frame.meta.t0.0, frame.meta.dt.0);
    (0..frame.linear.len())
        .map(|i| (t0 + i as f64 * dt) * 1000.0)
        .collect()
}

/// Where `frame` lies in time: the extent its time axis is navigated within.
pub fn extent(frame: &IrFrame) -> IrExtent {
    IrExtent::of(frame.meta.t0.0, frame.meta.dt.0, frame.linear.len())
}

/// The value axis's title in `mode`.
pub fn title(mode: IrMode) -> &'static str {
    match mode {
        IrMode::Linear => "Amplitude (FS)",
        IrMode::Log => "dB re peak",
        IrMode::Etc => "ETC dB re peak",
    }
}

/// The level `mode`'s dB are relative to for `frame`: its peak amplitude (log view) or its
/// ETC peak in dB (ETC view); `None` in the linear view or with no such peak.
pub fn peak_ref(frame: &IrFrame, mode: IrMode) -> Option<f64> {
    let peak = &frame.meta.peak;
    match mode {
        IrMode::Linear => None,
        IrMode::Log => peak.amplitude,
        IrMode::Etc => peak.etc.map(|e| e.0),
    }
}

/// Values drawn for `mode`: amplitude (FS) or dB re the peak; `None` when the mode has no
/// data. A zero sample has no level: NaN in the log view.
pub fn ir_values(frame: &IrFrame, mode: IrMode) -> Option<Vec<f64>> {
    ir_values_re(frame, mode, peak_ref(frame, mode))
}

/// [`ir_values`] with the dB relative to `re` ([`peak_ref`] of another curve): curves over
/// one another in dB are drawn re one peak, so their levels compare.
pub fn ir_values_re(frame: &IrFrame, mode: IrMode, re: Option<f64>) -> Option<Vec<f64>> {
    match mode {
        IrMode::Linear => Some(frame.linear.iter().map(|x| f64::from(*x)).collect()),
        IrMode::Log => {
            let peak = re?;
            let level = |x: &f32| level_re(f64::from(x.abs()), peak);
            Some(frame.linear.iter().map(level).collect())
        }
        IrMode::Etc => {
            let etc = frame.etc.as_ref()?;
            let peak = re?;
            Some(etc.iter().map(|x| f64::from(*x) - peak).collect())
        }
    }
}

/// Amplitude `a` in dB re `peak`; NaN for silence, which has no level. The unit the log view
/// draws in: which curve's peak it is re, the view chooses.
fn level_re(a: f64, peak: f64) -> f64 {
    if a > 0.0 && a.is_finite() {
        20.0 * (a / peak).log10()
    } else {
        f64::NAN
    }
}

/// A level of `mode`, dB re the peak, as read on an axis from `bottom`: `−12.0 dB`, `< −60.0 dB`
/// at or under what the axis or the frame reaches. The dB views draw a level under the axis on
/// its floor, so the curve says no more there than that. The envelope is held at [`format::MEASURED_DB_MIN`] re full scale, so re a peak
/// under full scale its lowest value stands higher by the peak's level.
fn level_text(frame: &IrFrame, mode: IrMode, bottom: f64, db: f64) -> String {
    let least = format::MEASURED_DB_MIN;
    let floor = match (mode, peak_ref(frame, mode)) {
        (IrMode::Etc, Some(peak)) => least.max(least - peak),
        _ => least,
    };
    format::over_floor(db, floor.max(bottom), format::db_readout)
}

/// The linear view's amplitude range when none was chosen: symmetric, 10 % over the peak,
/// so both polarities of the arrival show at the same scale.
pub fn auto_amplitude(frame: &IrFrame) -> Range {
    let lim = frame.meta.peak.amplitude.map_or(1.0, |peak| peak * 1.1);
    Range::new(-lim, lim)
}

/// The value axis's range in `mode` with `axes`.
pub fn y_range(frame: &IrFrame, mode: IrMode, axes: &IrAxes) -> Range {
    match mode {
        IrMode::Linear => axes
            .amplitude
            .filter(Range::is_valid)
            .map_or_else(|| auto_amplitude(frame), |r| IR_AMPLITUDE_BOUNDS.clamp(r)),
        IrMode::Log | IrMode::Etc => level::clamp(axes.level_db),
    }
}

/// The value axis's range in `mode` with `axes` when `others` are drawn over `frame`:
/// what drawing and navigation both use. A range the operator chose stands. Otherwise
/// the automatic amplitude fits every curve, and in dB re the lead's peak, where a louder
/// curve would run off the top, the default range's top rises to fit it, by whole steps
/// of the headroom that range keeps.
pub fn drawn_y_range<'a>(
    frame: &IrFrame,
    others: impl IntoIterator<Item = &'a IrFrame>,
    mode: IrMode,
    axes: &IrAxes,
) -> Range {
    match mode {
        IrMode::Linear => match axes.amplitude.filter(Range::is_valid) {
            // Kept in a file or sent by another client: drawn within what navigation reaches.
            Some(r) => IR_AMPLITUDE_BOUNDS.clamp(r),
            None => others.into_iter().fold(auto_amplitude(frame), |r, f| {
                let o = auto_amplitude(f);
                Range::new(r.lo.min(o.lo), r.hi.max(o.hi))
            }),
        },
        IrMode::Log | IrMode::Etc => {
            let r = level::clamp(axes.level_db);
            if r != IrAxes::DEFAULT_LEVEL_DB {
                return r;
            }
            let Some(re) = peak_ref(frame, mode) else {
                return r;
            };
            // Each other curve is loudest at its own peak.
            let loudest = others
                .into_iter()
                .filter_map(|f| {
                    let peak = peak_ref(f, mode)?;
                    Some(match mode {
                        IrMode::Etc => peak - re,
                        IrMode::Linear | IrMode::Log => level_re(peak, re),
                    })
                })
                .fold(f64::NEG_INFINITY, f64::max);
            let step = IrAxes::DEFAULT_LEVEL_DB.hi;
            if loudest.is_finite() && loudest + step > r.hi {
                Range::new(r.lo, ((loudest + step) / step).ceil() * step)
            } else {
                r
            }
        }
    }
}

/// The time axis's range with `axes`: the chosen one, else the whole IR. A chosen range
/// that misses the IR altogether (kept from another measurement, or from a rate whose IR
/// is longer) would show an empty plot with nothing to zoom back from: the whole IR shows
/// instead, and the kept range stays as it is until the operator moves the axis.
pub fn time_range(frame: &IrFrame, axes: &IrAxes) -> Range {
    let full = extent(frame).full;
    axes.time_ms
        .filter(|r| r.is_valid() && r.lo < full.hi && r.hi > full.lo)
        .unwrap_or(full)
}

/// The cursor's reading at `axes.cursor_ms`, at the nearest sample of the values `mode`
/// draws on the value axis `y` ([`drawn_y_range`]).
pub fn cursor_reading(frame: &IrFrame, mode: IrMode, axes: &IrAxes, y: Range) -> Option<IrCursor> {
    let t = axes.cursor_ms?;
    let e = extent(frame);
    let i = e.nearest(t)?;
    let t_ms = e.time_of(i);
    let v = ir_values(frame, mode)
        .and_then(|v| v.get(i).copied())
        .unwrap_or(f64::NAN);
    let value = match mode {
        IrMode::Linear => format::amplitude_readout(v),
        IrMode::Log | IrMode::Etc => level_text(frame, mode, y.lo, v),
    };
    Some(IrCursor {
        t_ms,
        time: format::ir_time(t_ms, e.dt_ms),
        value,
    })
}

/// What an IR pane draws around its curve: the banners, the view (its mode) on `axes` (the
/// IR pane's or the sweep view's), the style and the pane's size.
#[derive(Clone, Copy, Debug)]
pub struct IrCtx<'a> {
    pub status: &'a Status,
    pub view: &'a ViewState,
    pub axes: &'a IrAxes,
    pub style: Style<'a>,
    pub size: Viewport,
}

/// The IR `frame` in the view's mode on the context's axes.
pub fn ir_scene(
    frame: &IrFrame,
    color: Color,
    freshness: Option<Freshness>,
    ctx: &IrCtx,
) -> IrScene {
    let tag = freshness.and_then(|f| f.tag());
    let dim = freshness.is_some_and(|f| f.is_stale());
    draw(frame, color, dim, tag, ctx, None, &Extra::default())
}

/// [`ir_scene`] of a sweep's stored response: `origin` is what its caption says time zero
/// is, with `tag` after it.
pub(crate) fn sweep_ir_scene(
    frame: &IrFrame,
    color: Color,
    origin: String,
    tag: Option<String>,
    ctx: &IrCtx,
) -> IrScene {
    let extra = Extra {
        origin: Some(origin),
        ..Extra::default()
    };
    draw(frame, color, false, tag, ctx, None, &extra)
}

/// [`ir_scene`] of a transfer function across two rigs: its inserted delay includes what
/// lies between them unmeasured, so time zero says that instead of a distance.
pub fn ir_scene_between(
    frame: &IrFrame,
    color: Color,
    freshness: Option<Freshness>,
    ctx: &IrCtx,
    between: &crate::cross_rig::DelayBetween,
) -> IrScene {
    let tag = freshness.and_then(|f| f.tag());
    draw(
        frame,
        color,
        freshness.is_some_and(|f| f.is_stale()),
        tag,
        ctx,
        Some(between),
        &Extra::default(),
    )
}

/// A stored transfer trace's impulse response as an IR frame: the samples it was captured
/// with, time zero at its `delay` (the inserted delay at capture).
pub fn stored_frame(d: &TraceData) -> Option<IrFrame> {
    let s = d.ir.as_ref()?;
    Some(IrFrame {
        meas: ac2_proto::units::MeasId(0),
        meta: ac2_proto::frame::IrMeta {
            sample_rate_hz: s.sample_rate_hz,
            t0: s.ir.t0,
            dt: s.ir.dt,
            inserted_delay: d.meta.delay,
            peak: d.ir_peak?,
            stale: d
                .meta
                .stale
                .as_ref()
                .and_then(|s| s.ir)
                .map(|age| ac2_proto::model::StaleAge::AtCapture { age }),
        },
        linear: s.ir.linear.clone(),
        etc: Some(s.ir.etc_db.clone()),
    })
}

/// A stored transfer trace's impulse response in the transfer IR view: drawn in the trace's
/// colour and tagged with its name, as its row in the transfer legend names it. `None` for
/// a trace captured without one.
pub fn stored_ir_scene(d: &TraceData, color: Color, ctx: &IrCtx) -> Option<IrScene> {
    let frame = stored_frame(d)?;
    let age = overlay::stored_age(&frame);
    let name = d.meta.edit.name.clone();
    let tag = std::iter::once(name)
        .chain(crate::cross_rig::clocks_lost_tag(&d.meta.clocks_lost))
        .chain(age.map(crate::stale::Age::tag))
        .collect::<Vec<_>>()
        .join(" · ");
    let dim = age.is_some();
    Some(draw(
        &frame,
        color,
        dim,
        Some(tag),
        ctx,
        None,
        &Extra::default(),
    ))
}

/// Points above which an IR line is drawn [`per_pixel`]: a live IR (6144 points at 48 kHz,
/// 12288 at 96 kHz) is drawn through every sample, a long stored or imported one through its pixel extremes.
const THIN_ABOVE: usize = 16_384;

/// The polyline through `xs`/`ys` (pixels, `xs` ascending) with at most two points per pixel
/// column: each column's lowest and highest point in their order. A long IR (an imported
/// file of 10⁵ samples) draws as the same envelope a full-rate line would, with one vertex
/// per pixel edge instead of one per sample. A NaN (a gap) is kept as it is.
fn per_pixel(xs: &[f32], ys: &[f32]) -> (Vec<f32>, Vec<f32>) {
    let (mut ox, mut oy) = (Vec::new(), Vec::new());
    let mut i = 0;
    while i < xs.len() {
        let col = xs[i].floor();
        let mut j = i;
        let (mut lo, mut hi): (Option<usize>, Option<usize>) = (None, None);
        while j < xs.len() && xs[j].floor() == col && !ys[j].is_nan() {
            if lo.is_none_or(|k| ys[j] < ys[k]) {
                lo = Some(j);
            }
            if hi.is_none_or(|k| ys[j] > ys[k]) {
                hi = Some(j);
            }
            j += 1;
        }
        let mut pick: Vec<usize> = [lo, hi].into_iter().flatten().collect();
        pick.sort_unstable();
        pick.dedup();
        for k in pick {
            ox.push(xs[k]);
            oy.push(ys[k]);
        }
        if j == i {
            // A NaN (or an x that is NaN): a gap, kept.
            ox.push(xs[i]);
            oy.push(ys[i]);
            j += 1;
        }
        i = j;
    }
    (ox, oy)
}

/// What a view of several curves draws beside its lead's: their lines, each in its colour
/// (dimmed when stale), and the legend naming every curve, the lead's among them.
#[derive(Default)]
struct Extra<'a> {
    lines: Vec<(&'a IrFrame, Color, bool)>,
    legend: Vec<(crate::tf::LegendEntry, Color)>,
    /// The lead's measurement tracks peaks (P): its arrivals are marked and listed.
    tracks: bool,
    /// The lead's inserted delay without the stated device latency.
    without_latency: Option<String>,
    /// What time zero is, where it is not the inserted delay.
    origin: Option<String>,
}

#[allow(clippy::too_many_arguments)]
fn draw(
    frame: &IrFrame,
    color: Color,
    dim: bool,
    tag: Option<String>,
    ctx: &IrCtx,
    between: Option<&crate::cross_rig::DelayBetween>,
    extra: &Extra<'_>,
) -> IrScene {
    let &IrCtx {
        status,
        view,
        axes,
        style: Style { chrome, theme },
        size,
    } = ctx;
    let mode = view.ir.mode;
    let mut c = Canvas::of(size, theme, view.naked());
    let m = canvas::Margins::of(view);
    let plot_w = (size.width - m.left - m.right).max(1.0);
    let strip = canvas::banner_strip(&mut c, status, m.left, plot_w, size, view.naked(), theme);
    let plot = canvas::plot_area(m, size, strip.rect.bottom(), m.right);
    let t = times_ms(frame);
    let trange = time_range(frame, axes);
    let x_axis = axis::linear_axis(trange, plot.x, plot.right(), "ms");
    let values = ir_values(frame, mode);
    let yrange = drawn_y_range(frame, extra.lines.iter().map(|(f, ..)| *f), mode, axes);
    let title = title(mode).to_string();
    let y_unit = if mode == IrMode::Linear { "FS" } else { "dB" };
    let y_axis = axis::linear_axis(yrange, plot.bottom(), plot.y, y_unit);
    canvas::pane_frame(
        &mut c,
        plot,
        &x_axis,
        &y_axis,
        true,
        &title,
        Style { chrome, theme },
    );
    let (xm, ym) = (x_axis.mapping, y_axis.mapping);
    if mode == IrMode::Linear {
        canvas::hline(&mut c, plot, ym.to_px(0.0), theme.zero_line);
    }
    // t = 0: where the inserted delay puts the arrival.
    canvas::vline(&mut c.base, plot, xm.to_px(0.0), theme.zero_line);
    let delay = frame.meta.inserted_delay.0;
    let origin = extra.origin.clone().unwrap_or_else(|| {
        format!(
            "t = 0 at inserted delay {}",
            match between {
                Some(b) => b.basis(delay),
                None => readout::delay_readout(delay, view.temperature_c),
            }
        )
    });
    // The caption: the inputs, then where t = 0 is (the time axis reads from it) and the
    // curve's state, both tags a narrow plot keeps whole: the inputs are cut first.
    let caption = crate::caption::Caption {
        inputs: status.inputs.clone(),
        details: Vec::new(),
        tags: std::iter::once(origin.clone())
            .chain(extra.without_latency.clone())
            .chain(tag.clone())
            .collect(),
    };
    let title_end = plot.x + 6.0 + canvas::text_width(&title, theme.small_font_size) + 4.0;
    let room = crate::caption::room(plot, title_end);
    let fitted = caption.fit(room, theme.small_font_size);
    // Where not even the origin fits beside the title, the caption takes the row under it
    // rather than lose what t = 0 is; the plates the scene places then hang below that
    // row, not over it.
    let (origin, below) = if !chrome.caption() {
        (String::new(), 0.0)
    } else if fitted.contains(origin.as_str()) {
        crate::caption::place(&mut c.base, &fitted, plot, chrome, theme);
        (fitted, 0.0)
    } else {
        let drop = 1.4 * theme.small_font_size;
        let row = Rect::new(plot.x, plot.y + drop, plot.w, plot.h);
        // On its own row there is no title to keep clear of: the plot's whole width left of
        // the caption's inset from the right edge. Where even that is too narrow for the
        // origin with its path, it says the delay alone rather than go.
        let room = crate::caption::room(row, plot.x - 12.0);
        let mut shown = caption.fit(room, theme.small_font_size);
        if !shown.contains(origin.as_str()) {
            let short = crate::caption::Caption {
                tags: std::iter::once(format!("t = 0 at {}", format::delay(delay)))
                    .chain(tag.clone())
                    .collect(),
                ..caption
            };
            shown = short.fit(room, theme.small_font_size);
        }
        crate::caption::place(&mut c.base, &shown, row, chrome, theme);
        (shown, drop)
    };
    // The plates' room: the plot under the caption row when the caption took one.
    let plates_area = Rect::new(plot.x, plot.y + below, plot.w, (plot.h - below).max(1.0));
    let note = match &values {
        None if mode == IrMode::Etc && frame.etc.is_none() => {
            Some("ETC not published for this measurement".to_string())
        }
        None => Some("no impulse energy".to_string()),
        Some(_) => None,
    };
    // Another curve's samples on the lead's time axis: shifted by how much later its own
    // inserted delay is, so arrivals keep their real difference; in dB re the lead's peak,
    // so levels compare; under the lead's line, in its own colour.
    let re = peak_ref(frame, mode);
    let lead_delay = frame.meta.inserted_delay.0;
    for (f, col, stale) in &extra.lines {
        let Some(v) = ir_values_re(f, mode, re) else {
            continue;
        };
        let shift_ms = (f.meta.inserted_delay.0 - lead_delay) * 1000.0;
        let xs: Vec<f32> = times_ms(f)
            .iter()
            .map(|x| xm.to_px(*x + shift_ms))
            .collect();
        let ys: Vec<f32> = v
            .iter()
            .map(|y| match mode {
                IrMode::Linear => ym.to_px(*y),
                _ if y.is_nan() => ym.to_px(yrange.lo),
                _ => ym.to_px(y.max(yrange.lo)),
            })
            .collect();
        let (xs, ys) = if xs.len() > THIN_ABOVE {
            per_pixel(&xs, &ys)
        } else {
            (xs, ys)
        };
        let (points, _) = gapped(&xs, &ys, None, |_, _| false);
        let dim = if *stale { theme.stale_alpha } else { 1.0 };
        c.data.polylines.push(Polyline::clipped(
            points,
            Stroke::solid(col.with_alpha(dim), (theme.trace_width * 0.75).max(1.0)),
            plot,
        ));
    }
    if let Some(v) = &values {
        let xs: Vec<f32> = t.iter().map(|x| xm.to_px(*x)).collect();
        // Log views: points below the axis sit on its floor instead of vanishing, so the
        // decay stays a connected line.
        let floor = yrange.lo;
        let ys: Vec<f32> = v
            .iter()
            .map(|y| {
                if mode != IrMode::Linear && y.is_nan() {
                    ym.to_px(floor)
                } else if mode != IrMode::Linear {
                    ym.to_px(y.max(floor))
                } else {
                    ym.to_px(*y)
                }
            })
            .collect();
        let (xs, ys) = if xs.len() > THIN_ABOVE {
            per_pixel(&xs, &ys)
        } else {
            (xs, ys)
        };
        let (points, _) = gapped(&xs, &ys, None, |_, _| false);
        let dim = if dim { theme.stale_alpha } else { 1.0 };
        c.data.polylines.push(Polyline::clipped(
            points,
            Stroke::solid(color.with_alpha(dim), (theme.trace_width * 0.75).max(1.0)),
            plot,
        ));
    }
    let cursor = values
        .as_ref()
        .filter(|_| chrome.cursor())
        .and_then(|_| cursor_reading(frame, mode, axes, yrange));
    let (legend_box, legend_hits) = if extra.legend.is_empty() {
        (None, Vec::new())
    } else {
        let entries: Vec<crate::tf::LegendEntry> =
            extra.legend.iter().map(|(e, _)| e.clone()).collect();
        let styles: Vec<crate::legend::RowStyle> = extra
            .legend
            .iter()
            .map(|(e, col)| crate::legend::RowStyle {
                color: *col,
                dim: e.stale,
                selected: e.selected,
            })
            .collect();
        let top = plates_area.y + crate::distortion::plates::LEGEND_TOP;
        let area = Rect::new(plot.x, top, plot.w, (plot.bottom() - top).max(1.0));
        crate::legend::legend_plate(
            &mut c.overlay,
            &entries,
            &styles,
            &[],
            view,
            area,
            plot,
            theme,
        )
    };
    let readout_box = cursor.as_ref().map(|cur| {
        // Under the plate: the line runs behind it, never through its text.
        canvas::vline(&mut c.data, plot, xm.to_px(cur.t_ms), theme.cursor);
        let lines: Vec<(String, Color)> =
            cur.lines().into_iter().map(|l| (l, theme.text)).collect();
        crate::plate::readout(
            &mut c.overlay,
            &lines,
            plates_area,
            &legend_box.iter().map(|b| b.rect).collect::<Vec<_>>(),
            &view.plates.readout,
            view.plate_hover,
            theme,
        )
    });
    let avoid = |boxes: &[Option<Rect>]| -> Vec<Rect> {
        legend_box
            .iter()
            .map(|b| b.rect)
            .chain(boxes.iter().flatten().copied())
            .collect()
    };
    let mark = cursor
        .as_ref()
        .and_then(|_| peaks::mark(frame, mode, axes, view.temperature_c));
    let mark_box = mark.as_ref().map(|m| {
        canvas::vline(
            &mut c.data,
            plot,
            xm.to_px(m.t_ms),
            canvas::mark_stroke(theme),
        );
        crate::plate::mark(
            &mut c.overlay,
            &m.lines,
            plates_area,
            readout_box.as_ref().map(|b| (b, &view.plates.readout)),
            &avoid(&[readout_box.map(|b| b.rect)]),
            &view.plates.mark,
            view.plate_hover,
            theme,
        )
    });
    let peak_rows = if extra.tracks && values.is_some() {
        peaks::mark_arrivals(
            &mut c,
            &peaks::Marking {
                frame,
                mode,
                shown: trange,
                xm: &xm,
                ym: &ym,
                plot,
                floor: yrange.lo,
                marks: chrome.peak_marks(),
                color,
            },
            theme,
        )
    } else {
        Vec::new()
    };
    let (peaks_list, peaks_box) = if extra.tracks && values.is_some() && chrome.peak_marks() {
        let text = peaks::list_text(&peak_rows);
        let b = crate::peak_marks::list_plate(
            &mut c,
            &text,
            plates_area,
            &avoid(&[readout_box.map(|b| b.rect), mark_box.map(|b| b.rect)]),
            view,
            theme,
        );
        (Some(text), Some(b))
    } else {
        (None, None)
    };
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
    IrScene {
        scene: c.into_scene(size),
        plot,
        x_axis,
        y_axis,
        title,
        origin,
        note,
        tag,
        strip: strip.rect,
        banners: strip.rows,
        room: None,
        cursor,
        readout_box,
        mark,
        mark_box,
        peaks: peak_rows,
        peaks_list,
        peaks_box,
        sim: None,
        legend: extra.legend.iter().map(|(e, _)| e.clone()).collect(),
        legend_box,
        legend_hits,
    }
}

/// `note` as it fits `width`: one line at the pane's font, else at the small font, else
/// broken after its name (`: ` or ` — `) into two lines, each cut with `…` if need be.
pub fn note_lines(note: &str, width: f32, theme: &Theme) -> (Vec<String>, f32) {
    let fits = |t: &str, size: f32| canvas::text_width(t, size) <= width;
    if fits(note, theme.font_size) {
        return (vec![note.to_string()], theme.font_size);
    }
    let size = theme.small_font_size;
    if fits(note, size) {
        return (vec![note.to_string()], size);
    }
    let cut = |t: &str| {
        if fits(t, size) {
            return t.to_string();
        }
        let mut out = t.to_string();
        while !out.is_empty() && !fits(&format!("{out}…"), size) {
            out.pop();
        }
        format!("{}…", out.trim_end())
    };
    let split = note
        .split_once(" — ")
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .or_else(|| {
            note.split_once(": ")
                .map(|(a, b)| (format!("{a}:"), b.to_string()))
        });
    match split {
        Some((a, b)) => (vec![cut(&a), cut(&b)], size),
        None => (vec![cut(note)], size),
    }
}

/// Why the IR pane has no picture of its transfer measurement's impulse response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IrMissing {
    /// The measurement was stopped before its first IR frame arrived (its last IR stays
    /// drawn, tagged stopped).
    Stopped,
    /// The stream's audio stopped.
    AudioStopped,
    /// Its transfer stream says the reference carries nothing, with this app's stimulus
    /// doing this.
    NoReference(crate::stimulus::Drive),
    /// Its transfer stream says the measurement input is below its floor.
    NoSignal,
    /// Running, nothing wrong known: the first frame is on its way.
    NotYet,
    /// Its curves are hidden in this app (it keeps measuring).
    Hidden,
}

/// The empty IR pane's text for measurement `name`; `key` brings the IR back: the key that
/// starts a stopped measurement, or shows a hidden one.
pub fn missing_text(name: &str, why: IrMissing, key: &str) -> String {
    match why {
        IrMissing::Stopped => format!("{name} stopped — {key} starts it"),
        IrMissing::Hidden => format!("{name} hidden — {key} shows it"),
        IrMissing::AudioStopped => format!("{name}: the audio stopped — the IR returns with it"),
        IrMissing::NoReference(d) => crate::stimulus::no_reference_note(&d),
        IrMissing::NoSignal => "no signal: the measurement input is below its floor".into(),
        IrMissing::NotYet => format!("{name}: no IR frame yet"),
    }
}

/// The IR pane without an IR to draw: the banners of its transfer measurement and an empty
/// plot that says why (`note`). Laid out as [`ir_scene`] lays out the IR, so the plot does
/// not move when one arrives.
pub fn missing_scene(
    note: String,
    status: &Status,
    view: &ViewState,
    style: Style,
    size: Viewport,
) -> IrScene {
    let Style { chrome, theme } = style;
    let mut c = Canvas::of(size, theme, view.naked());
    let m = canvas::Margins::of(view);
    let plot_w = (size.width - m.left - m.right).max(1.0);
    let strip = canvas::banner_strip(&mut c, status, m.left, plot_w, size, view.naked(), theme);
    let plot = canvas::plot_area(m, size, strip.rect.bottom(), m.right);
    let trange = view
        .ir
        .axes
        .time_ms
        .filter(Range::is_valid)
        .unwrap_or(Range::new(-1.0, 10.0));
    let x_axis = axis::linear_axis(trange, plot.x, plot.right(), "ms");
    let y_axis = axis::linear_axis(Range::new(-1.0, 1.0), plot.bottom(), plot.y, "FS");
    canvas::pane_frame(
        &mut c,
        plot,
        &x_axis,
        &y_axis,
        true,
        "",
        Style { chrome, theme },
    );
    let (lines, font) = note_lines(&note, plot.w - 12.0, theme);
    let pitch = font * 1.4;
    let top = plot.y + plot.h / 2.0 - pitch * (lines.len() as f32 - 1.0) / 2.0;
    // The reason stands for the picture in a window, at every step; drawn naked the pane
    // is simply empty.
    for (i, line) in lines.into_iter().enumerate() {
        c.overlay.labels.push(crate::primitives::Label {
            clip: Some(plot),
            ..label(
                line,
                [plot.x + plot.w / 2.0, top + pitch * i as f32],
                anchor(HAlign::Center, VAlign::Center),
                font,
                theme.text_dim,
            )
        });
    }
    IrScene {
        scene: c.into_scene(size),
        plot,
        x_axis,
        y_axis,
        title: String::new(),
        origin: String::new(),
        note: Some(note),
        tag: None,
        strip: strip.rect,
        banners: strip.rows,
        room: None,
        cursor: None,
        readout_box: None,
        mark: None,
        mark_box: None,
        peaks: Vec::new(),
        peaks_list: None,
        peaks_box: None,
        sim: None,
        legend: Vec::new(),
        legend_box: None,
        legend_hits: Vec::new(),
    }
}

#[cfg(test)]
pub(crate) mod tests;
