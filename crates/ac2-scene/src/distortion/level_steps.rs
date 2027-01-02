//! A level-steps run on the Sweep / distortion pane: the level played on the x axis (dBFS,
//! linear), the gain re the reference above, THD and THD+N re the fundamental below, a
//! curve set per measured input and frequency; or its table, the one the CLI prints. The
//! texts of a run (its table, progress, arming) come from here for both.

use std::fmt::Write as _;

use ac2_proto::model::{LevelStepRow, LevelStepsData, LevelStepsInput, StepLevel};

use super::*;
use crate::primitives::{Point, Points};

/// What a level-steps pane shows (G / Shift+G).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StepsLook {
    #[default]
    Curves,
    Table,
}

impl StepsLook {
    pub fn toggled(self) -> Self {
        match self {
            StepsLook::Curves => StepsLook::Table,
            StepsLook::Table => StepsLook::Curves,
        }
    }
}

/// An input with no sine at a step, as the harmonics plate says it.
pub const NO_SINE: &str = "not read: no sine on this input";

/// The row tail of a step where a sample of the input reached full scale.
pub const CLIPPED: &str = "CLIPPED";

/// Whether the step found the input's fundamental: an input with none is stored at the
/// analysis' floor, which is no level.
pub fn sine_read(r: &LevelStepRow) -> bool {
    r.measured.0 > ac2_proto::frame::HARMONIC_DB_MIN
}

/// A THD or THD+N cell: `−69.4 dB`, `< −90.0 dB`, `can't tell`.
pub fn figure(l: StepLevel) -> String {
    reading_of(l, DistortionUnit::Db)
}

/// A THD or THD+N reading in the pane's unit, as the sweep's cursor values read:
/// `−69.4 dB` / `0.034 %`, `< −90.0 dB` under its floor, `can't tell`.
pub fn reading_of(l: StepLevel, unit: DistortionUnit) -> String {
    match l {
        StepLevel::Db { value } => value_text(value.0, unit),
        StepLevel::BelowFloor { bound } => reading_text(Reading::BelowFloor(bound.0), unit),
        StepLevel::CantTell => "can't tell".into(),
    }
}

/// An input's block title: `in Input 2`, or another rig's input by its own name
/// (`pupu in 5`).
pub fn input_title(i: &LevelStepsInput) -> String {
    crate::not_measured::input_title(&i.name, i.remote)
}

/// What an input's gains span over the steps that read a sine, nothing more (no verdict).
pub fn gain_head(rows: &[LevelStepRow]) -> String {
    let gains: Vec<f64> = rows
        .iter()
        .filter(|r| sine_read(r))
        .map(|r| r.gain.0)
        .collect();
    let lo = gains.iter().copied().fold(f64::INFINITY, f64::min);
    let hi = gains.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let db = |v: f64| format::signed(v, 1);
    if rows.is_empty() {
        "no step read".into()
    } else if gains.is_empty() {
        format!("gain {}", format::NO_VALUE)
    } else if hi - lo <= 0.1 {
        format!(
            "gain {} dB at every level (within 0.1 dB)",
            db((lo + hi) / 2.0)
        )
    } else {
        format!("gain {} … {} dB", db(hi), db(lo))
    }
}

/// The bin-lock note of another rig's input, as the harmonics plate words it.
pub fn remote_note() -> String {
    format!(
        "bin lock does not apply: {}",
        crate::bin_lock::off_text(ac2_proto::model::LockOff::RemoteInput)
    )
}

/// One row of the table: its cells and, after them, `CLIPPED` or why no sine was read.
#[derive(Clone, Debug, PartialEq)]
pub struct StepsRow {
    pub cells: Vec<String>,
    pub tail: Option<&'static str>,
}

/// A measured input's block: its title and gain span, the remote note, a row per step.
#[derive(Clone, Debug, PartialEq)]
pub struct StepsBlock {
    pub title: String,
    pub note: Option<String>,
    pub rows: Vec<StepsRow>,
}

/// A run's table: its head (steps, frequencies played, dwell, band), the column names and
/// a block per measured input. `wide` adds the reference's level.
#[derive(Clone, Debug, PartialEq)]
pub struct StepsTable {
    pub head: String,
    pub header: Vec<String>,
    pub blocks: Vec<StepsBlock>,
}

/// The frequencies a run played, in play order, each once.
fn played(d: &LevelStepsData) -> Vec<f64> {
    d.info.steps.iter().fold(Vec::new(), |mut v, st| {
        if !v.contains(&st.freq.0) {
            v.push(st.freq.0);
        }
        v
    })
}

pub fn table(d: &LevelStepsData, wide: bool) -> StepsTable {
    let i = &d.info;
    let several = played(d).len() > 1;
    let mut header = Vec::new();
    if several {
        header.push("freq");
    }
    header.push("dBFS");
    if wide {
        header.push("ref dBFS");
    }
    header.extend(["out dBFS", "gain", "THD", "THD+N"]);
    let blocks = d
        .inputs
        .iter()
        .map(|input| StepsBlock {
            title: format!("{} · {}", input_title(input), gain_head(&input.rows)),
            note: input.remote.then(remote_note),
            rows: input
                .rows
                .iter()
                .zip(&i.steps)
                .map(|(r, s)| {
                    let read = sine_read(r);
                    let mut cells = Vec::new();
                    if several {
                        cells.push(format::freq_readout(s.freq.0));
                    }
                    cells.push(format::signed(s.level.0, 1));
                    if wide {
                        cells.push(format::signed(r.reference.0, 1));
                    }
                    if read {
                        cells.push(format::signed(r.measured.0, 1));
                        cells.push(format!("{} dB", format::signed(r.gain.0, 1)));
                    } else {
                        cells.extend([format::NO_VALUE.to_owned(), format::NO_VALUE.to_owned()]);
                    }
                    cells.push(figure(r.thd));
                    cells.push(figure(r.thd_n));
                    let tail = if r.clipped {
                        Some(CLIPPED)
                    } else {
                        (!read).then_some(NO_SINE)
                    };
                    StepsRow { cells, tail }
                })
                .collect(),
        })
        .collect();
    let head = format!(
        "{} of {} steps{} at {}, {:.1} s each, band {} – {}",
        i.steps.len(),
        i.planned,
        if d.incomplete() { " (incomplete)" } else { "" },
        played(d)
            .iter()
            .map(|f| format::freq_exact(*f))
            .collect::<Vec<_>>()
            .join(", "),
        i.dwell.0,
        format::freq_edge(i.band.lo_hz.0),
        format::freq_edge(i.band.hi_hz.0),
    );
    StepsTable {
        head,
        header: header.into_iter().map(str::to_owned).collect(),
        blocks,
    }
}

impl StepsTable {
    /// Each column's width in characters, the header's and every row's.
    pub fn widths(&self) -> Vec<usize> {
        (0..self.header.len())
            .map(|c| {
                std::iter::once(&self.header)
                    .chain(
                        self.blocks
                            .iter()
                            .flat_map(|b| b.rows.iter().map(|r| &r.cells)),
                    )
                    .map(|r| r.get(c).map_or(0, |v| v.chars().count()))
                    .max()
                    .unwrap_or(0)
            })
            .collect()
    }

    /// The blocks as text, columns right-aligned (the head line is the caller's).
    pub fn text(&self) -> String {
        let widths = self.widths();
        let line = |r: &[String], tail: Option<&str>| {
            let cells: Vec<String> = r
                .iter()
                .zip(&widths)
                .map(|(v, w)| format!("{v:>w$}", w = *w))
                .collect();
            let tail = tail.map_or_else(String::new, |t| format!("  {t}"));
            format!("  {}{tail}", cells.join("  ").trim_end())
        };
        let mut s = String::new();
        for b in &self.blocks {
            let _ = writeln!(s, "{}", b.title);
            if let Some(n) = &b.note {
                let _ = writeln!(s, "  {n}");
            }
            let _ = writeln!(s, "{}", line(&self.header, None));
            for r in &b.rows {
                let _ = writeln!(s, "{}", line(&r.cells, r.tail));
            }
        }
        s
    }
}

/// The pane title's progress while a run plays: `step 3 of 10`.
pub fn progress_text(step: u32, steps: u32) -> String {
    format!("step {step} of {steps}")
}

/// The toast at arm: `armed: a run of Line amp up to −6.0 dBFS · Enter plays it · Esc stops`.
pub fn armed_text(meas: &str, top: &str) -> String {
    format!("armed: a run of {meas} up to {top} · Enter plays it · Esc stops")
}

/// The toast once a run plays: what Esc does to it differs from a sweep's (finished steps
/// are kept).
pub fn started_text(name: &str, steps: usize, dwell_s: f64) -> String {
    format!(
        "level steps playing: {name} · {steps} steps of {} s · {}",
        format::fixed(dwell_s, 1),
        crate::stim_bar::RunStop::KeepsSteps.keys()
    )
}

/// What a level-steps pane with no run says (`key`: the key that arms one).
pub fn missing_text(meas: &str, key: &str) -> String {
    format!("{meas}: no run yet — {key} arms the level steps, Enter plays them")
}

/// The curve sets of a run: (input index, frequency) in play order, one colour each.
fn sets(d: &LevelStepsData) -> Vec<(usize, f64)> {
    let f = played(d);
    (0..d.inputs.len())
        .flat_map(|i| f.iter().map(move |hz| (i, *hz)))
        .collect()
}

fn set_name(d: &LevelStepsData, (i, hz): (usize, f64)) -> String {
    let input = input_title(&d.inputs[i]);
    if played(d).len() > 1 {
        format!("{input} · {}", format::freq_readout(hz))
    } else {
        input
    }
}

/// The THD+N curves: dashed, so a THD and a THD+N curve of one set tell apart.
fn thdn_stroke(color: Color, theme: &Theme) -> Stroke {
    Stroke {
        color,
        width: theme.trace_width,
        dash: Some(Dash {
            on: 5.0,
            off: 3.0,
            offset: 0.0,
        }),
    }
}

/// `lo … hi` padded to whole steps of `step` with a step's room on each side.
fn padded(vals: impl Iterator<Item = f64>, step: f64, fallback: Range) -> Range {
    let (lo, hi) = vals
        .filter(|v| v.is_finite())
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), v| {
            (a.min(v), b.max(v))
        });
    if lo.is_finite() {
        Range::new(
            (lo / step).floor() * step - step,
            (hi / step).ceil() * step + step,
        )
    } else {
        fallback
    }
}

/// The level played nearest `db` among the run's levels.
fn nearest_level(d: &LevelStepsData, db: f64) -> Option<f64> {
    d.info
        .steps
        .iter()
        .map(|s| s.level.0)
        .min_by(|a, b| (a - db).abs().total_cmp(&(b - db).abs()))
}

/// The cursor's line per curve set at level `db`: `gain −28.1 dB · THD −69.0 dB · THD+N
/// −66.2 dB`, or why it has none there.
fn cursor_rows(d: &LevelStepsData, db: f64, unit: DistortionUnit) -> Vec<(String, String)> {
    sets(d)
        .into_iter()
        .map(|(i, hz)| {
            let row = d
                .info
                .steps
                .iter()
                .zip(&d.inputs[i].rows)
                .find(|(s, _)| s.freq.0 == hz && s.level.0 == db);
            let text = match row {
                None => format::NO_VALUE.to_owned(),
                Some((_, r)) if !sine_read(r) => NO_SINE.to_owned(),
                Some((_, r)) => {
                    let clipped = if r.clipped { " · CLIPPED" } else { "" };
                    format!(
                        "gain {} dB · THD {} · THD+N {}{clipped}",
                        format::signed(r.gain.0, 1),
                        reading_of(r.thd, unit),
                        reading_of(r.thd_n, unit),
                    )
                }
            };
            (set_name(d, (i, hz)), text)
        })
        .collect()
}

/// The y of a THD or THD+N figure and whether it is a bound (drawn hollow at its bound).
fn figure_y(l: StepLevel, unit: DistortionUnit) -> Option<(f64, bool)> {
    match l {
        StepLevel::Db { value } => Some((y_value(value.0, unit), false)),
        StepLevel::BelowFloor { bound } => Some((y_value(bound.0, unit), true)),
        StepLevel::CantTell => None,
    }
}

/// Points joined in play order, a gap where a step has no value.
fn draw_series(c: &mut Canvas, pts: &[Option<([f32; 2], bool)>], stroke: Stroke, plot: Rect) {
    let mut run: Vec<[f32; 2]> = Vec::new();
    let flush = |run: &mut Vec<[f32; 2]>, c: &mut Canvas| {
        if run.len() > 1 {
            c.data
                .polylines
                .push(Polyline::clipped(std::mem::take(run), stroke, plot));
        }
        run.clear();
    };
    for p in pts {
        match p {
            Some((xy, _)) => run.push(*xy),
            None => flush(&mut run, c),
        }
    }
    flush(&mut run, c);
    c.data.points.push(Points {
        points: pts
            .iter()
            .flatten()
            .filter(|(_, bound)| !bound)
            .map(|(xy, _)| Point {
                pos: *xy,
                color: stroke.color,
            })
            .collect(),
        size_px: 6.0,
        blend: crate::primitives::Blend::Alpha,
        clip: Some(plot),
    });
    for (xy, _) in pts.iter().flatten().filter(|(_, bound)| *bound) {
        c.data.polylines.push(Polyline::clipped(
            crate::dynamics::plots::ring(*xy, 3.5),
            Stroke::solid(stroke.color, 1.2),
            plot,
        ));
    }
}

/// The pane's view of level-steps run `t` (its `level_steps` data): curves or table.
/// `cursor_db`: the level the cursor is on (snapped to the nearest level played); `None`
/// while it is off. Without a run the pane says `missing`.
#[allow(clippy::too_many_arguments)]
pub fn level_steps_scene(
    t: Option<SweepView<'_>>,
    look: StepsLook,
    cursor_db: Option<f64>,
    missing: &str,
    status: &Status,
    view: &ViewState,
    theme: &Theme,
    size: Viewport,
) -> DistortionScene {
    let mut c = Canvas::of(size, theme, view.naked());
    let m = Margins::of(view);
    let plot_w = (size.width - m.left - m.right).max(1.0);
    let strip = canvas::banner_strip(&mut c, status, m.left, plot_w, size, view.naked(), theme);
    let area = canvas::plot_area(m, size, strip.rect.bottom(), m.right);
    let run = t.and_then(|t| t.data.level_steps.as_deref().map(|d| (t, d)));
    let top_h = ((area.h - PANE_GAP) / 3.0).max(1.0);
    let fundamental = Rect::new(area.x, area.y, area.w, top_h);
    let plot = Rect::new(
        area.x,
        area.y + top_h + PANE_GAP,
        area.w,
        (area.h - top_h - PANE_GAP).max(1.0),
    );
    let unit = view.distortion.unit;
    let levels = padded(
        run.into_iter()
            .flat_map(|(_, d)| d.info.steps.iter().map(|s| s.level.0)),
        5.0,
        Range::new(-60.0, 0.0),
    );
    let x_axis = axis::linear_axis(levels, plot.x, plot.right(), "dBFS");
    let gain_range = padded(
        run.into_iter().flat_map(|(_, d)| {
            d.inputs
                .iter()
                .flat_map(|i| i.rows.iter().filter(|r| sine_read(r)).map(|r| r.gain.0))
        }),
        5.0,
        Range::new(-20.0, 5.0),
    );
    let y_fundamental = axis::linear_axis(gain_range, fundamental.bottom(), fundamental.y, "dB");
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
    let mut legend = Vec::new();
    let mut note = run.is_none().then(|| missing.to_owned());
    let mut cursor = None;
    let mut readout_box = None;
    let mut legend_box = None;
    let mut legend_shown = Vec::new();
    let mut legend_hits = Vec::new();
    let mut caption = String::new();
    if let (Some((t, d)), StepsLook::Table) = (run, look) {
        draw_table(&mut c, t, d, area, theme);
    } else {
        let style = Style {
            chrome: view.chrome,
            theme,
        };
        let fund_x = axis::linear_axis(levels, fundamental.x, fundamental.right(), "dBFS");
        canvas::pane_frame(
            &mut c,
            fundamental,
            &fund_x,
            &y_fundamental,
            false,
            GAIN_TITLE,
            style,
        );
        let title = match unit {
            DistortionUnit::Db => "dB re fundamental",
            DistortionUnit::Percent => "% of fundamental",
        };
        canvas::pane_frame(&mut c, plot, &x_axis, &y_axis, true, title, style);
        if let Some((t, d)) = run {
            let (xm, gm, ym) = (x_axis.mapping, y_fundamental.mapping, y_axis.mapping);
            for (k, (i, hz)) in sets(d).into_iter().enumerate() {
                let color = theme.trace_color(k + 1);
                let steps: Vec<(&ac2_proto::model::LevelStep, &LevelStepRow)> = d
                    .info
                    .steps
                    .iter()
                    .zip(&d.inputs[i].rows)
                    .filter(|(s, _)| s.freq.0 == hz)
                    .collect();
                let x = |s: &ac2_proto::model::LevelStep| xm.to_px(s.level.0);
                let gain: Vec<_> = steps
                    .iter()
                    .map(|(s, r)| sine_read(r).then(|| ([x(s), gm.to_px(r.gain.0)], false)))
                    .collect();
                draw_series(
                    &mut c,
                    &gain,
                    Stroke::solid(color, theme.trace_width),
                    fundamental,
                );
                for (f, stroke) in [
                    (
                        (|r: &LevelStepRow| r.thd) as fn(&LevelStepRow) -> StepLevel,
                        Stroke::solid(color, theme.trace_width),
                    ),
                    (|r: &LevelStepRow| r.thd_n, thdn_stroke(color, theme)),
                ] {
                    let pts: Vec<_> = steps
                        .iter()
                        .map(|(s, r)| {
                            let (y, bound) = figure_y(f(r), unit)?;
                            Some(([x(s), ym.to_px(y)], bound))
                        })
                        .collect();
                    draw_series(&mut c, &pts, stroke, plot);
                }
                legend.push(LegendEntry {
                    name: set_name(d, (i, hz)),
                    color,
                    mark: LegendMark::Line,
                    key: t.key(),
                    selected: t.selected,
                });
            }
            let sample = |name: &str, mark| LegendEntry {
                name: name.to_owned(),
                color: theme.text_dim,
                mark,
                key: t.key(),
                selected: false,
            };
            legend.push(sample("THD", LegendMark::Line));
            legend.push(sample("THD+N", LegendMark::Dashed));
            if view.chrome.caption() {
                let title_end =
                    fundamental.x + canvas::text_width(GAIN_TITLE, theme.small_font_size) + 6.0;
                caption = crate::caption::Caption {
                    inputs: t.edited_name(t.data.meta.edit.name.clone()),
                    details: Vec::new(),
                    tags: crate::cross_rig::clocks_lost_tag(&t.data.meta.clocks_lost)
                        .into_iter()
                        .collect(),
                }
                .fit(
                    crate::caption::room(fundamental, title_end),
                    theme.small_font_size,
                );
            }
            let legend_area = Rect::new(
                plot.x,
                plot.y + plates::LEGEND_TOP,
                plot.w,
                (plot.h - plates::LEGEND_TOP).max(1.0),
            );
            let l = plates::legend(&mut c.overlay, &legend, view, legend_area, plot, theme);
            (legend_shown, legend_box, legend_hits) = (l.shown, l.b, l.hits);
            crate::caption::place(&mut c.overlay, &caption, fundamental, view.chrome, theme);
            cursor = cursor_db
                .filter(|_| view.chrome.cursor())
                .and_then(|db| nearest_level(d, db))
                .map(|db| DistortionCursor {
                    freq_hz: db,
                    freq: format::dbfs(db),
                    rows: cursor_rows(d, db, unit),
                });
            readout_box = cursor.as_ref().map(|cur| {
                let px = xm.to_px(cur.freq_hz);
                canvas::vline(&mut c.overlay, plot, px, theme.cursor);
                canvas::vline(&mut c.overlay, fundamental, px, theme.cursor);
                let colors = std::iter::once(theme.text)
                    .chain((0..cur.rows.len()).map(|k| theme.trace_color(k + 1)));
                let lines: Vec<(String, Color)> = std::iter::once(cur.freq.clone())
                    .chain(cur.rows.iter().map(|(n, v)| crate::readout::row(&[n, v])))
                    .zip(colors)
                    .collect();
                crate::plate::readout(
                    &mut c.overlay,
                    &lines,
                    plot,
                    &legend_box.iter().map(|b| b.rect).collect::<Vec<_>>(),
                    &view.plates.readout,
                    view.plate_hover,
                    theme,
                )
            });
        }
    }
    if let Some(n) = note.take() {
        c.overlay.labels.push(label(
            n.clone(),
            [plot.x + plot.w / 2.0, plot.y + plot.h / 2.0],
            anchor(HAlign::Center, VAlign::Center),
            theme.font_size,
            theme.text_dim,
        ));
        note = Some(n);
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
        mark: None,
        mark_box: None,
        extremes: None,
        extremes_list: None,
        extremes_box: None,
        near_reference: Vec::new(),
        summary: Vec::new(),
        summary_box: None,
        unresolved_response: Vec::new(),
        unresolved_harmonics: Vec::new(),
        note,
        strip: strip.rect,
        banners: strip.rows,
    }
}

/// The title of the gain plot.
pub const GAIN_TITLE: &str = "gain dB re reference";

/// A table cell: its text, where it is anchored and how.
type Cell = (String, f32, HAlign);

/// The run's table over the whole plot area, a label per cell, columns right-aligned;
/// rows past the bottom are counted on a last line.
fn draw_table(c: &mut Canvas, t: SweepView<'_>, d: &LevelStepsData, area: Rect, theme: &Theme) {
    let tab = table(d, false);
    let font = theme.small_font_size;
    let row_h = font * 1.35;
    let gap = font;
    let widths: Vec<f32> = (0..tab.header.len())
        .map(|k| {
            std::iter::once(&tab.header)
                .chain(
                    tab.blocks
                        .iter()
                        .flat_map(|b| b.rows.iter().map(|r| &r.cells)),
                )
                .map(|r| r.get(k).map_or(0.0, |v| canvas::text_width(v, font)))
                .fold(0.0, f32::max)
        })
        .collect();
    let x0 = area.x + 8.0;
    let rights: Vec<f32> = widths
        .iter()
        .scan(x0 + gap, |x, w| {
            *x += w;
            let r = *x;
            *x += gap;
            Some(r)
        })
        .collect();
    let mut lines: Vec<(Vec<Cell>, Color)> = Vec::new();
    let whole = |s: String| vec![(s, x0, HAlign::Left)];
    lines.push((
        whole(format!("{}: {}", t.data.meta.edit.name, tab.head)),
        theme.text,
    ));
    if let Some(clocks) = crate::cross_rig::clocks_lost_tag(&t.data.meta.clocks_lost) {
        lines.push((whole(clocks), theme.text));
    }
    for b in &tab.blocks {
        lines.push((whole(b.title.clone()), theme.text));
        if let Some(n) = &b.note {
            lines.push((whole(format!("  {n}")), theme.text_dim));
        }
        let cells = |r: &[String], tail: Option<&str>| {
            let mut v: Vec<Cell> = r
                .iter()
                .zip(&rights)
                .map(|(s, x)| (s.clone(), *x, HAlign::Right))
                .collect();
            if let Some(tl) = tail {
                v.push((
                    tl.to_owned(),
                    rights.last().copied().unwrap_or(x0) + gap,
                    HAlign::Left,
                ));
            }
            v
        };
        lines.push((cells(&tab.header, None), theme.text_dim));
        for r in &b.rows {
            lines.push((cells(&r.cells, r.tail), theme.text));
        }
    }
    let fit = (((area.h - 4.0) / row_h).floor() as usize).max(1);
    let more = lines.len().saturating_sub(fit);
    let shown = if more > 0 { fit - 1 } else { lines.len() };
    for (k, (cells, color)) in lines.iter().take(shown).enumerate() {
        let y = area.y + 2.0 + row_h * k as f32;
        for (s, x, h) in cells {
            c.overlay.labels.push(label(
                s.clone(),
                [*x, y],
                anchor(*h, VAlign::Top),
                font,
                *color,
            ));
        }
    }
    if more > 0 {
        c.overlay.labels.push(label(
            format!(
                "… {} more rows: ac2 trace export \"{}\" --csv FILE has them all",
                lines.len() - shown,
                t.data.meta.edit.name
            ),
            [x0, area.y + 2.0 + row_h * shown as f32],
            anchor(HAlign::Left, VAlign::Top),
            font,
            theme.text_dim,
        ));
    }
}
