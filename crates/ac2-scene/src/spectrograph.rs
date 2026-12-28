//! Spectrograph: the level of a spectrum / RTA measurement over frequency and time, as a
//! colour field under the spectrum, frequency on the spectrum's own axis (it follows zoom
//! and pan) and the newest frame at the top.
//!
//! The history is display state kept by the UI between frames ([`history`]): a sound stands
//! at the time it was made, so the newest rows are a strip under the top edge that the
//! spectra still to come will fill.
//!
//! The picture scrolls on the display's clock, not frame by frame
//! ([`crate::scroll_clock`]): [`SpectrographHistory::lead_slots`] is how far past
//! their places the slots are drawn at a moment between frames.
//!
//! The renderer keeps the history's columns on the GPU and uploads only the slots a new
//! frame wrote ([`crate::primitives::Heatmap`]); zoom, pan and the level range change the
//! drawing, not the texture.

use crate::axis::{self, Axis, Range, TickKind};
use crate::banner::Status;
use crate::canvas::{self, Canvas, Margins, anchor, label};
use crate::format;
use crate::primitives::{
    HAlign, Heatmap, HeatmapAxes, HeatmapColumn, HeatmapId, Polyline, Rect, Scene, VAlign, Viewport,
};
use crate::spectrum::{SpectrumTrace, offset_note};
use crate::theme::Theme;
use crate::time::Freshness;
use crate::view::Style;
use crate::view::{SpectrumMode, ViewState};

mod history;
mod plates;
pub use history::{
    LEAD_SLOTS, MAX_ROWS, MAX_SLOTS, ROWS_PER_OCTAVE, RowMap, SLOTS_PER_S, SpectrographFrame,
    SpectrographHistory, slots,
};
pub(crate) use plates::{cursor_lines, legend_over, legend_shows};
use plates::{history_cursor, tracked_marks};

/// What the spectrograph shows: the history of the pane's measurement and how to read it.
#[derive(Clone, Debug)]
pub struct SpectrographInput<'a> {
    /// The measurement's live curve: its legend row's, and the one whose
    /// tracked peaks (P) are marked on the newest row.
    pub key: crate::trace::TraceKey,
    pub history: &'a SpectrographHistory,
    pub name: String,
    /// The level range the colours span (the pane's level axis for the history's scale).
    pub range: Range,
    /// The measurement's display offset, dB, added to its levels as on its curve.
    pub offset_db: f64,
    pub freshness: Option<Freshness>,
    /// The measurement's colour map ([`ac2_proto::model::SpectrumDisplay`]).
    pub colours: crate::primitives::Colormap,
    /// How far past the newest slot the time axis stands
    /// ([`SpectrographHistory::lead_slots`]); 0 draws the slots at their places.
    pub lead_slots: f64,
}

/// Cursor values in the spectrograph.
#[derive(Clone, Debug, PartialEq)]
pub struct SpectrographCursor {
    pub freq_hz: f64,
    /// How long before the top edge it stands, s.
    pub before_s: f64,
    /// Its lines on the cursor values' plate ([`cursor_lines`]): the frequency, then
    /// `4.2 s ago  −23.5 dBFS (tone)`.
    pub lines: Vec<String>,
}

/// The time axis as drawn: where on it a moment stands.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TimeScale {
    /// Pixels to seconds before the top edge.
    pub mapping: axis::Mapping,
    /// The audio time of the top edge, s.
    pub top_s: f64,
}

impl TimeScale {
    /// The audio time, s, drawn at pixel `y`.
    pub fn at_s(&self, y: f32) -> f64 {
        self.top_s - self.mapping.from_px(y).max(0.0)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SpectrographScene {
    /// The whole picture.
    pub scene: Scene,
    /// Banners above the spectrograph.
    pub banners: Vec<crate::banner::BannerRow>,
    /// The spectrograph's plot rectangle.
    pub plot: Rect,
    /// Frequency, as the spectrum's (same pixels).
    pub x_axis: Axis,
    /// Seconds before the top edge, 0 there.
    pub time_axis: Axis,
    /// The time axis for whoever turns a place in the picture into a time.
    pub times: Option<TimeScale>,
    /// The colour bar and its level axis.
    pub bar: Rect,
    pub bar_axis: Axis,
    /// Above the plot: `Main L · last 30 s · dBFS`, ` · stopped` when it is.
    pub caption: String,
    pub cursor: Option<SpectrographCursor>,
    /// The cursor values' plate.
    pub readout_box: Option<crate::plate::PlateBox>,
    /// Shown in the plot instead of a picture (nothing measured yet).
    pub message: Option<String>,
    /// Where the marked multi-resolution spectrum's windows change, drawn across the
    /// history too: its rows above a line update more often than those below.
    pub stitches: Vec<crate::stitch::Stitch>,
    /// The legend's rows as drawn: the measurement's curve, named and tagged as in the
    /// spectrum's legend.
    pub legend_shown: Vec<String>,
    /// The legend's plate; `None` when hidden or without a curve.
    pub legend_box: Option<crate::legend::LegendBox>,
    /// Where its row is: a click there selects the measurement.
    pub legend_hits: Vec<crate::legend::LegendHit>,
    /// The measurement's tracked peaks (P), each marked at its frequency on the newest row
    /// with its rank; empty while its peak mode does not track.
    pub peaks: Vec<crate::spectrum::SpectrumPeaks>,
    /// Their list as drawn; `None` without one, or at traces only (T).
    pub peak_list: Option<String>,
    /// The peak list's plate.
    pub peaks_box: Option<crate::plate::PlateBox>,
    /// The harmonics plate's text: what the measurement's spectrum reads of the generator's
    /// sine, as the spectrum view writes it (no marks: there is no level axis to put them
    /// on). `None` without a reading and at traces only.
    pub harmonic_list: Option<String>,
    /// The harmonics plate.
    pub harmonics_box: Option<crate::plate::PlateBox>,
    /// What the fit found of the sine, for the harmonics plate's hover.
    pub harmonics_note: Option<String>,
}

impl SpectrographScene {
    /// The plates the operator moves.
    pub fn plates(&self) -> Vec<crate::plate::PlateBox> {
        self.legend_box
            .as_ref()
            .map(|b| b.plate)
            .into_iter()
            .chain(self.readout_box)
            .chain(self.peaks_box)
            .chain(self.harmonics_box)
            .collect()
    }
}

/// The caption's last words when a layout names the 3D view on a GPU without it.
pub const NO_3D: &str = "3D needs a faster GPU";

const BAR_GAP: f32 = 8.0;
const BAR_W: f32 = 10.0;
/// Right of the plots: the colour bar and its labels.
pub const RIGHT_MARGIN: f32 = BAR_GAP + BAR_W + 4.0 + 34.0;
/// Above the spectrograph plot: its caption.
const CAPTION_H: f32 = 16.0;
/// Entries of the colour bar: the colormap's own resolution.
const BAR_STEPS: usize = 256;

const HISTORY_ID: HeatmapId = HeatmapId(1);
pub(crate) const BAR_ID: HeatmapId = HeatmapId(2);

/// The spectrum pane in its spectrograph view: the banners and the spectrograph of `sg`,
/// its caption carrying the calibration the spectrum's would; the curves of `traces` (as
/// [`crate::spectrum::spectrum_scene`] takes them) give its legend, peaks and harmonics. A
/// colour bar with the level range right of it. `Err` (the pane has no measurement to draw a history of: none, or its own hidden or
/// stopped before a frame) draws an empty plot with that text, which says why and what
/// brings one ([`crate::missing`]).
///
/// Asked for [`SpectrumMode::Spectrograph3d`], the GPU has no 3D view (the UI draws that
/// one itself otherwise): the flat spectrograph, its caption ending in [`NO_3D`].
pub fn spectrograph_scene(
    traces: &[SpectrumTrace<'_>],
    status: &Status,
    sg: Result<&SpectrographInput<'_>, &str>,
    view: &ViewState,
    theme: &Theme,
    size: Viewport,
) -> SpectrographScene {
    let (sg, missing) = (sg.ok(), sg.err());
    let chrome = view.chrome;
    let cursor_hz = view.cursor_hz.filter(|_| chrome.cursor());
    let no_3d = view.spectrum.mode == SpectrumMode::Spectrograph3d;
    // The colour bar sits right of the plots; a column neighbour may reserve more. The
    // picture alone on the stage has no bar: its colours are read as a picture there.
    let m = Margins::of(view);
    let naked = view.naked();
    let right = if naked {
        0.0
    } else {
        crate::freq_column::right(RIGHT_MARGIN, view)
    };
    let span = sg.map_or(ac2_proto::model::SpectrumDisplay::DEFAULT_SPAN_S, |s| {
        s.history.span_s()
    });
    let mut c0 = Canvas::of(size, theme, naked);
    let plot_w = (size.width - m.left - right).max(1.0);
    let strip = canvas::banner_strip(&mut c0, status, m.left, plot_w, size, naked, theme);
    let top = strip.rect.bottom() + m.top;
    let (mut layers, banners) = (c0.into_scene(size).layers, strip.rows);
    let mut c = Canvas {
        naked,
        ..Canvas::default()
    };
    // Outside the stage the plot keeps its place at every step, so the picture's scale
    // does not move with T; on it, no caption means no band for one.
    let caption_h = if naked { 0.0 } else { CAPTION_H };
    let plot = Rect::new(
        m.left,
        top + caption_h,
        (size.width - m.left - right).max(1.0),
        (size.height - top - caption_h - m.bottom).max(1.0),
    );
    let x_axis = axis::freq_axis(view.freq.range(), plot.x, plot.right());
    let cursor = sg.and_then(|s| history_cursor(s, cursor_hz, view, span, &x_axis.mapping));
    let colormap = sg.map_or_else(Default::default, |s| s.colours);
    let mut time_axis = axis::linear_axis(
        Range::new(0.0, f64::from(span)),
        plot.y,
        plot.bottom(),
        "s ago",
    );
    for t in &mut time_axis.ticks {
        if let Some(l) = &mut t.label {
            l.push_str(" s");
        }
    }
    // Only the major lines over the colours: the minor ones would hatch them.
    let major = |a: &Axis| Axis {
        ticks: a
            .ticks
            .iter()
            .filter(|t| t.kind == TickKind::Major)
            .cloned()
            .collect(),
        ..a.clone()
    };
    canvas::pane_frame(
        &mut c,
        plot,
        &major(&x_axis),
        &major(&time_axis),
        true,
        "",
        Style { chrome, theme },
    );

    let range = sg.map_or(view.spectrum.level, |s| s.range);
    let bar = Rect::new(plot.right() + BAR_GAP, plot.y, BAR_W, plot.h);
    let unit = sg
        .and_then(|s| s.history.unit())
        .map_or(String::new(), str::to_string);
    let bar_axis = axis::linear_axis(range, bar.bottom(), bar.y, &unit);
    crate::canvas::follow_shade(
        &mut c,
        Rect::new(
            bar.right(),
            bar.y,
            (size.width - bar.right()).max(0.0),
            bar.h,
        ),
        view.spectrum.follow_shade,
        theme,
    );
    if range.is_valid() && !naked {
        let values: HeatmapColumn = (0..BAR_STEPS)
            .map(|i| (range.lo + range.span() * (i as f64 + 0.5) / BAR_STEPS as f64) as f32)
            .collect();
        c.base.heatmaps.push(Heatmap {
            id: BAR_ID,
            rect: bar,
            clip: None,
            columns: 1,
            rows: BAR_STEPS as u32,
            axes: HeatmapAxes::TimeAcross,
            scroll: 0,
            lead: 0.0,
            range: [range.lo as f32, range.hi as f32],
            colormap,
            opacity: 1.0,
            data: vec![Some(values)],
        });
        for t in bar_axis.ticks.iter().filter(|_| chrome.labels()) {
            if let Some(text) = &t.label {
                c.base.labels.push(label(
                    text.clone(),
                    [bar.right() + 4.0, t.pos],
                    anchor(HAlign::Left, VAlign::Center),
                    theme.small_font_size,
                    theme.axis_text,
                ));
            }
        }
    }

    let mut cap = crate::caption::Caption::default();
    let mut message = None;
    let xm = x_axis.mapping;
    let tm = time_axis.mapping;
    match sg {
        None => message = missing.map(str::to_string),
        Some(s) => {
            // The inputs and the span the time axis covers; the legend names the curve, and
            // without one (hidden) the caption does, ahead of its inputs. An offset
            // measurement says so: its colours are of the offset level.
            let offset = if s.offset_db == 0.0 {
                String::new()
            } else {
                offset_note("", s.offset_db)
            };
            let named = legend_shows(traces, s.key, view);
            cap.inputs = if named {
                status.inputs.clone()
            } else {
                crate::caption::line(&[s.name.as_str(), status.inputs.as_str()])
            };
            let span = format!("last {span} s");
            let unit = s.history.unit_noted().unwrap_or_default();
            cap.details = vec![crate::caption::line(&[
                offset.trim_start_matches(" · "),
                &span,
                &unit,
            ])];
            // The legend tags the curve; without one (hidden), the caption does.
            let tag = match s.freshness {
                Some(f) if !named => f.tag(),
                Some(f) if f.is_stopped() => f.tag(),
                _ => None,
            };
            cap.tags.extend(tag);
            match s.history.rows() {
                Some(rows) if !s.history.is_empty() && range.is_valid() => {
                    let x0 = xm.to_px(rows.lo_hz());
                    let x1 = xm.to_px(rows.hi_hz());
                    let off = s.offset_db;
                    // Under the grid's lines in a window; drawn naked it is the data.
                    let under = if naked { &mut c.data } else { &mut c.base };
                    under.heatmaps.push(Heatmap {
                        id: HISTORY_ID,
                        rect: Rect::new(x0, plot.y, (x1 - x0).max(1.0), plot.h),
                        clip: Some(plot),
                        columns: s.history.slots() as u32,
                        rows: rows.rows() as u32,
                        axes: HeatmapAxes::TimeUp,
                        scroll: s.history.scroll(),
                        lead: s.lead_slots as f32,
                        // The colours are those of the displayed (offset) level.
                        range: [(range.lo - off) as f32, (range.hi - off) as f32],
                        colormap,
                        opacity: if s.freshness.is_some_and(|f| f.is_stale()) {
                            theme.stale_alpha
                        } else {
                            1.0
                        },
                        data: s.history.ring().to_vec(),
                    });
                }
                _ => {
                    message = Some(crate::missing::missing_text(
                        &s.name,
                        crate::missing::Missing::NotYet {
                            what: "frames",
                            after: None,
                        },
                        "",
                    ))
                }
            }
        }
    }
    // The caption also says what the spectrum's would: the window and the calibration of
    // the pane's first curve, shortened as the spectrum shortens it, before its own
    // details go.
    if let Some(own) = cap.details.first().cloned()
        && let Some(cal) = traces.first().map(|t| t.caption.as_str())
        && !cal.is_empty()
    {
        let mut forms: Vec<String> = crate::spectrum::caption_forms(cal)
            .iter()
            .filter(|f| !f.is_empty())
            .map(|f| crate::caption::line(&[own.as_str(), f]))
            .collect();
        forms.push(own);
        cap.details = forms;
    }
    // The note stays at every width: it tells why the layout's 3D view is flat.
    if no_3d {
        cap.tags.push(NO_3D.to_string());
    }
    let caption = if chrome.caption() {
        cap.full()
    } else {
        String::new()
    };
    // At the right of the plot's top line as every caption, on the band above the history
    // rather than over it: dim text over the colours would not read.
    let line = Rect::new(plot.x, plot.y - CAPTION_H, plot.w, plot.h);
    crate::caption::draw(&mut c.base, &cap, line, plot.x, chrome, theme);
    // The reason nothing is drawn stands for the picture in a window, at every step;
    // drawn naked the pane is simply empty.
    if let Some(m) = &message {
        c.overlay.labels.push(label(
            m.clone(),
            [plot.x + plot.w / 2.0, plot.y + plot.h / 2.0],
            anchor(HAlign::Center, VAlign::Center),
            theme.small_font_size,
            theme.text_dim,
        ));
    }
    let stitches = crate::spectrum::marked_bands(traces, view)
        .map_or_else(Vec::new, |(b, _)| crate::stitch::stitches(b));
    let foot = crate::stitch::draw(&mut c, plot, &xm, &stitches, theme);
    if let Some(hz) = cursor_hz {
        canvas::vline(&mut c.overlay, plot, xm.to_px(hz), theme.cursor);
    }
    if let Some(cur) = &cursor {
        let y = tm.to_px(cur.before_s);
        if y.is_finite() && y >= plot.y && y <= plot.bottom() {
            c.overlay.polylines.push(Polyline::clipped(
                vec![[plot.x, y], [plot.right(), y]],
                theme.cursor,
                plot,
            ));
        }
    }
    // The legend plate over the one curve drawn, over the cursor's lines, as the plates
    // are on every view.
    let keys: Vec<_> = sg.map(|s| (s.key, None)).into_iter().collect();
    let legend = legend_over(&mut c.overlay, traces, &keys, view, plot, theme);
    let legend_rect: Vec<Rect> = legend
        .as_ref()
        .and_then(|l| l.b.as_ref())
        .map(|b| b.rect)
        .into_iter()
        .collect();
    // The cursor values' plate as every pane's, at the plot's top right.
    let mut readout_box = None;
    if let Some(cur) = &cursor {
        let lines: Vec<(String, crate::primitives::Color)> =
            cur.lines.iter().map(|l| (l.clone(), theme.text)).collect();
        let b = crate::plate::readout(
            &mut c.overlay,
            &lines,
            plot,
            &legend_rect,
            &view.plates.readout,
            view.plate_hover,
            theme,
        );
        readout_box = Some(b);
    }
    let (peaks, peak_list, peaks_box) = match sg {
        Some(s) if message.is_none() => tracked_marks(
            &mut c,
            traces,
            s.key,
            view,
            plot,
            &xm,
            &legend_rect
                .iter()
                .copied()
                .chain(readout_box.map(|b| b.rect))
                .collect::<Vec<_>>(),
            theme,
        ),
        _ => (Vec::new(), None, None),
    };
    let (harmonic_list, harmonics_box, harmonics_note) = match sg {
        Some(s) if message.is_none() => {
            let own: Vec<SpectrumTrace<'_>> =
                traces.iter().filter(|t| t.key == s.key).cloned().collect();
            let avoid: Vec<crate::plate::PlateBox> = readout_box
                .into_iter()
                .chain(peaks_box)
                .chain(legend.as_ref().and_then(|l| l.b.as_ref()).map(|b| b.plate))
                .collect();
            let (read, list, b) = crate::spectrum::harmonics::draw(
                &mut c, &own, &xm, None, plot, foot, &avoid, view, theme,
            );
            (list, b, crate::spectrum::harmonics::fit_notes(&read))
        }
        _ => (None, None, None),
    };
    let own = c.into_scene(size).layers;
    if naked {
        // The ground of the banners' canvas under this one's data.
        layers.truncate(1);
        layers.extend(own.into_iter().skip(1));
    } else {
        layers.extend(own.into_iter().take(3));
    }
    SpectrographScene {
        scene: Scene {
            viewport: size,
            layers,
        },
        banners,
        plot,
        x_axis,
        times: sg
            .and_then(|s| s.history.axis_s(s.lead_slots))
            .map(|top_s| TimeScale { mapping: tm, top_s }),
        time_axis,
        bar,
        bar_axis,
        caption,
        cursor,
        readout_box,
        message,
        stitches,
        legend_shown: legend.as_ref().map_or_else(Vec::new, |l| l.shown.clone()),
        legend_box: legend.as_ref().and_then(|l| l.b.clone()),
        legend_hits: legend.as_ref().map_or_else(Vec::new, |l| l.hits.clone()),
        peaks,
        peak_list,
        peaks_box,
        harmonic_list,
        harmonics_box,
        harmonics_note,
    }
}

#[cfg(test)]
pub(crate) mod tests;
