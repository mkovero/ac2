//! The Dynamics pane's scene: the caption, the Steps grid and the Table (the two views that
//! compare A with B), the readout and legend plates; Envelopes and Release are in `plots`.

use std::collections::BTreeSet;

use super::*;
use crate::banner::Status;
use crate::canvas::{self, Canvas, Margins, anchor, label};
use crate::distortion::{LegendEntry, LegendMark};
use crate::plate::PlateBox;
use crate::primitives::{
    FillPolygon, FillRect, HAlign, Polyline, Rect, Scene, Stroke, VAlign, Viewport,
};
use crate::theme::Theme;
use crate::trace::TraceKey;
use crate::view::ViewState;

/// What the pane holds and where the pointer is.
#[derive(Clone, Debug)]
pub struct DynamicsFrame<'a> {
    pub curves: &'a [DynCurve<'a>],
    pub modes: DynamicsModes,
    /// The pointer over the pane, pane pixels.
    pub pointer: Option<[f32; 2]>,
    /// What the pane says when it holds no curve.
    pub missing: &'a str,
}

/// The pane as drawn, with everything the UI and the tests read back.
#[derive(Clone, Debug)]
pub struct DynamicsScene {
    pub scene: Scene,
    /// Above the plot: `VCA L · Run 1 − VCA R · Run 1 · GR end · −8 dBFS · 1 s`.
    pub caption: String,
    /// `programmes differ`, `rests differ`, or why nothing is drawn.
    pub note: Option<String>,
    /// Curves A and B (indices into the frame's curves).
    pub a: Option<usize>,
    pub b: Option<usize>,
    /// The pick in force.
    pub pick: Option<DynamicsStepPick>,
    /// Steps: each cell and the step it is, for a click.
    pub cells: Vec<(Rect, DynamicsStepPick)>,
    /// Steps: each cell's text, rows from the loudest level, as drawn.
    pub cell_texts: Vec<Vec<String>>,
    /// Table: its rows as drawn, the heading first.
    pub table: Vec<Vec<String>>,
    /// The readout plate's lines.
    pub readout: Vec<String>,
    pub readout_box: Option<PlateBox>,
    /// Each curve's verdict as `ac2 dynamics run` prints it ([`verdict`]), `<curve>:
    /// <verdict>`, on its plate; empty at traces only (T).
    pub verdicts: Vec<String>,
    pub verdicts_box: Option<PlateBox>,
    pub legend: Vec<LegendEntry>,
    pub legend_box: Option<crate::legend::LegendBox>,
    pub legend_hits: Vec<crate::legend::LegendHit>,
    /// The plots of Envelopes and Release (top first).
    pub plots: Vec<Rect>,
}

impl DynamicsScene {
    /// Its plates, each dragged and placed as on every pane: the legend, the cursor values.
    pub fn plates(&self) -> Vec<PlateBox> {
        self.legend_box
            .as_ref()
            .map(|b| b.plate)
            .into_iter()
            .chain(self.readout_box)
            .chain(self.verdicts_box)
            .collect()
    }
}

/// The step each curve shows of the pick (Envelopes fetches these), `None` where it has no
/// such step.
pub fn curve_steps(frame: &DynamicsFrame<'_>) -> Vec<Option<u32>> {
    let (a, _) = resolve(&frame.modes, &ids(frame.curves));
    let Some(p) = a.and_then(|a| pick(&frame.modes, frame.curves[a].info())) else {
        return vec![None; frame.curves.len()];
    };
    frame
        .curves
        .iter()
        .map(|c| step_of(c.info(), p).map(|s| s as u32))
        .collect()
}

pub(super) fn ids(curves: &[DynCurve<'_>]) -> Vec<CurveId> {
    curves.iter().map(|c| c.id).collect()
}

const CAPTION_H: f32 = 20.0;

pub fn dynamics_scene(
    frame: &DynamicsFrame<'_>,
    status: &Status,
    view: &ViewState,
    theme: &Theme,
    size: Viewport,
) -> DynamicsScene {
    let naked = view.naked();
    let mut c = Canvas::of(size, theme, naked);
    let m = Margins::of(view);
    let right = m.right;
    let plot_w = (size.width - m.left - right).max(1.0);
    let strip = canvas::banner_strip(&mut c, status, m.left, plot_w, size, naked, theme);
    // Outside the stage the plot keeps its place at every step; on it, no caption means no
    // band for one.
    let caption_h = if naked { 0.0 } else { CAPTION_H };
    let area = canvas::plot_area(m, size, strip.rect.bottom() + caption_h, right);
    let style = crate::view::Style {
        chrome: view.chrome,
        theme,
    };
    let curves = frame.curves;
    let (a, b) = resolve(&frame.modes, &ids(curves));
    let pick = a.and_then(|a| pick(&frame.modes, curves[a].info()));
    let mut out = DynamicsScene {
        scene: Scene {
            viewport: size,
            layers: Vec::new(),
        },
        caption: String::new(),
        note: None,
        a,
        b,
        pick,
        cells: Vec::new(),
        cell_texts: Vec::new(),
        table: Vec::new(),
        readout: Vec::new(),
        readout_box: None,
        verdicts: Vec::new(),
        verdicts_box: None,
        legend: Vec::new(),
        legend_box: None,
        legend_hits: Vec::new(),
        plots: Vec::new(),
    };
    let (Some(ai), Some(p)) = (a, pick) else {
        out.note = Some(frame.missing.to_string());
        // The reason nothing is drawn stands for the picture in a window, at every step;
        // drawn naked the pane is simply empty.
        c.base.labels.push(label(
            frame.missing,
            [area.x + area.w / 2.0, area.y + area.h / 2.0],
            anchor(HAlign::Center, VAlign::Center),
            theme.font_size,
            theme.text_dim,
        ));
        out.scene = c.into_scene(size);
        return out;
    };
    // B compares only where the programmes match; Envelopes and Release draw every curve.
    let m = b.map(|b| programmes(curves[ai].info(), curves[b].info()));
    let compared = b.filter(|_| m != Some(Match::Differ));
    out.note = match m {
        Some(Match::Differ) => Some(PROGRAMMES_DIFFER.to_string()),
        Some(Match::RestsDiffer) => Some(RESTS_DIFFER.to_string()),
        _ => None,
    };
    // Table and Steps fill the plot with numbers: at its automatic place the verdicts' plate
    // has a band of its own under them. Where that would leave them no room the numbers stay
    // and the plate goes, as neither can be read through the other.
    let mut verdicts: Vec<(String, Color)> = if view.chrome.plates() {
        curves
            .iter()
            .map(|k| (format!("{}: {}", k.name, k.verdict()), k.color))
            .collect()
    } else {
        Vec::new()
    };
    let least = match frame.modes.view {
        DynamicsView::Table => Some(ROW_H * if compared.is_some() { 4.0 } else { 2.0 }),
        DynamicsView::Steps => Some(HEAD_H + ROW_H * levels(curves[ai].info()).len() as f32),
        DynamicsView::Envelopes | DynamicsView::Release => None,
    };
    let mut numbers = area;
    let mut band = None;
    if let Some(least) = least
        && !verdicts.is_empty()
        && let Some((w, h)) = crate::distortion::plates::summary_band(&verdicts, area, view, theme)
    {
        if area.h - h >= least {
            numbers.h -= h;
            band = Some(Rect::new(area.x, numbers.bottom(), w, h));
        } else {
            verdicts.clear();
        }
    }
    let lines: Vec<(String, Color)> = match frame.modes.view {
        DynamicsView::Steps => steps(&mut c, &mut out, frame, (ai, compared), p, numbers, theme),
        DynamicsView::Table => table(&mut c, &mut out, frame, ai, compared, numbers, theme),
        DynamicsView::Envelopes => super::plots::envelopes(&mut c, &mut out, frame, p, area, style),
        DynamicsView::Release => super::plots::release(&mut c, &mut out, frame, ai, p, area, style),
    };
    let sides = match compared {
        Some(b) => format!("{} − {}", curves[ai].name, curves[b].name),
        None => curves[ai].name.clone(),
    };
    let what = match frame.modes.view {
        DynamicsView::Steps => format!("{sides} · {}", metric_name(frame.modes.metric)),
        DynamicsView::Table => sides,
        DynamicsView::Envelopes if frame.modes.thd => "THD envelopes".to_string(),
        DynamicsView::Envelopes => "gain-reduction envelopes".to_string(),
        DynamicsView::Release if frame.modes.all_levels => {
            format!("{} · every level", curves[ai].name)
        }
        DynamicsView::Release => "release against burst length".to_string(),
    };
    let pick = pick_text(p);
    // The note (programmes that differ) says the comparison is not one: a tag, kept at any
    // width; the pick goes before what is shown.
    let caption = crate::caption::Caption {
        inputs: status.inputs.clone(),
        details: vec![crate::caption::line(&[&what, &pick]), what],
        tags: out
            .note
            .iter()
            .cloned()
            .chain(clocks_tag(&match frame.modes.view {
                DynamicsView::Steps | DynamicsView::Table => {
                    let pair = std::iter::once(ai).chain(compared);
                    pair.map(|i| &curves[i]).collect::<Vec<_>>()
                }
                DynamicsView::Release if !frame.modes.all_levels => curves.iter().collect(),
                DynamicsView::Release => vec![&curves[ai]],
                DynamicsView::Envelopes => curves.iter().collect(),
            }))
            .collect(),
    };
    // As drawn: traces only (T) draws none.
    out.caption = if view.chrome.caption() {
        caption.full()
    } else {
        String::new()
    };
    // At the right of the top line as every caption, on the band above the grid or the
    // plots rather than over their cells.
    let line = Rect::new(area.x, area.y - CAPTION_H, area.w, area.h);
    crate::caption::draw(&mut c.base, &caption, line, area.x, view.chrome, theme);
    if !out.legend.is_empty() {
        let lg =
            crate::distortion::plates::legend(&mut c.overlay, &out.legend, view, area, area, theme);
        out.legend_box = lg.b;
        out.legend_hits = lg.hits;
    }
    // The pick's values on the cursor values' plate, at the top right as on every pane;
    // traces only (T) hides it with every plate. Off the Steps grid's cells
    // where the plot has room beside or under them: a cell under the plate is a value
    // the operator cannot read, and the plate reads one cell only. A grid filling the
    // plot leaves no such room, and the plate stays top right.
    if !lines.is_empty() && view.chrome.plates() {
        let cells = out.cells.iter().map(|c| c.0).reduce(|u, r| {
            let (x, y) = (u.x.min(r.x), u.y.min(r.y));
            Rect::new(
                x,
                y,
                u.right().max(r.right()) - x,
                u.bottom().max(r.bottom()) - y,
            )
        });
        let avoid: Vec<Rect> = out
            .legend_box
            .iter()
            .map(|b| b.rect)
            .chain(cells)
            .chain(band)
            .collect();
        out.readout = lines.iter().map(|l| l.0.clone()).collect();
        out.readout_box = Some(crate::plate::readout(
            &mut c.overlay,
            &lines,
            area,
            &avoid,
            &view.plates.readout,
            view.plate_hover,
            theme,
        ));
    }
    if !verdicts.is_empty() {
        // Clear of the plates and, where the plot has room, of the Steps grid's cells.
        let avoid: Vec<Rect> = out
            .legend_box
            .iter()
            .map(|b| b.rect)
            .chain(out.readout_box.map(|b| b.rect))
            .chain(out.cells.iter().map(|c| c.0))
            .collect();
        out.verdicts = verdicts.iter().map(|l| l.0.clone()).collect();
        out.verdicts_box = Some(crate::distortion::plates::summary_plate(
            &mut c.overlay,
            crate::plate::PlateKind::Verdict,
            &verdicts,
            area,
            0.0,
            &avoid,
            view,
            theme,
        ));
    }
    out.scene = c.into_scene(size);
    out
}

/// What the caption says of the `shown` curves whose runs' clocks did not hold: which curve
/// it is where another one's held; of several among more, how many, as each one's legend row
/// says it.
fn clocks_tag(shown: &[&DynCurve<'_>]) -> Option<String> {
    let lost: Vec<&&DynCurve<'_>> = (shown.iter())
        .filter(|c| !c.clocks_lost.is_empty())
        .collect();
    let rigs: BTreeSet<&String> = lost.iter().flat_map(|c| c.clocks_lost).collect();
    let rigs: Vec<String> = rigs.into_iter().cloned().collect();
    let tag = crate::cross_rig::clocks_lost_tag(&rigs)?;
    Some(match lost[..] {
        _ if lost.len() == shown.len() => tag,
        [one] => format!("{}: {tag}", one.name),
        _ => format!("{} of {} curves: {tag}", lost.len(), shown.len()),
    })
}

/// A curve's legend row, with the rigs whose clocks did not hold through its run.
pub(super) fn legend_row(c: &DynCurve<'_>, name: String, color: Color) -> LegendEntry {
    let clocks = crate::cross_rig::clocks_lost_tag(c.clocks_lost);
    let name = std::iter::once(name)
        .chain(clocks)
        .collect::<Vec<_>>()
        .join(" · ");
    LegendEntry {
        name,
        color,
        mark: LegendMark::Line,
        key: TraceKey::Stored(c.id.trace),
        selected: false,
    }
}

/// Metric `m` of `c` at step `k`; `None` past its steps.
fn value_at(c: &DynCurve<'_>, k: usize, m: DynamicsMetric) -> Option<Value> {
    Some(value(c.rows().get(k)?, m))
}

/// A − B (or A) of metric `m` at step `k`, as a cell shows it, the number apart from its unit
/// (`None` for a word, which a cell drawn naked does not show), and whether it is beyond the
/// tolerance (never where either curve's baseline is flagged).
fn cell(
    a: &DynCurve<'_>,
    b: Option<&DynCurve<'_>>,
    k: usize,
    m: DynamicsMetric,
) -> (String, Option<String>, bool) {
    let Some(va) = value_at(a, k, m) else {
        return (NO_SUCH_STEP.to_string(), None, false);
    };
    let Some(b) = b else {
        return (value_text(va, m), value_parts(va, m).map(|p| p.0), false);
    };
    let Some(vb) = value_at(b, k, m) else {
        return (NO_SUCH_STEP.to_string(), None, false);
    };
    if a.flagged(k) || b.flagged(k) {
        return (CANT_COMPARE.to_string(), None, false);
    }
    let info = a.info();
    let period = f64::from(info.period) / info.sample_rate_hz.0;
    let d = diff(va, vb, period);
    let beyond = matches!(d, Diff::Num(_, _, true));
    (diff_text(d), diff_parts(d).map(|p| p.0), beyond)
}

/// The readout of step `k`: the pick, A and B, every metric of both and their difference,
/// and each curve's baseline.
fn step_readout(
    a: &DynCurve<'_>,
    b: Option<&DynCurve<'_>>,
    k: usize,
    theme: &Theme,
) -> Vec<(String, Color)> {
    let mut lines = Vec::new();
    let Some(s) = a.info().steps.get(k) else {
        return lines;
    };
    lines.push((
        format!(
            "{} · step {} of {}",
            pick_text(DynamicsStepPick {
                level: s.level,
                burst: s.burst
            }),
            k + 1,
            a.info().steps.len()
        ),
        theme.text,
    ));
    lines.push((format!("A {}", a.name), a.color));
    if let Some(b) = b {
        lines.push((format!("B {}", b.name), b.color));
    }
    for m in DynamicsMetric::ALL {
        let Some(va) = value_at(a, k, m) else { break };
        let va = value_text(va, m);
        let line = match b.and_then(|b| value_at(b, k, m)) {
            Some(vb) => {
                let (d, _, _) = cell(a, b, k, m);
                format!("{}  {va} · {} · Δ {d}", metric_name(m), value_text(vb, m))
            }
            None => format!("{}  {va}", metric_name(m)),
        };
        lines.push((line, theme.text));
    }
    if let Some(x) = a.judged().get(k) {
        lines.push((format!("A {}", baseline_text(x.baseline)), theme.text_dim));
    }
    if let Some(x) = b.and_then(|b| b.judged().get(k)) {
        lines.push((format!("B {}", baseline_text(x.baseline)), theme.text_dim));
    }
    lines
}

const HEAD_W: f32 = 76.0;
const HEAD_H: f32 = 20.0;
const MAX_CELL_H: f32 = 48.0;

#[allow(clippy::too_many_arguments)]
fn steps(
    c: &mut Canvas,
    out: &mut DynamicsScene,
    frame: &DynamicsFrame<'_>,
    (ai, bi): (usize, Option<usize>),
    p: DynamicsStepPick,
    area: Rect,
    theme: &Theme,
) -> Vec<(String, Color)> {
    let a = &frame.curves[ai];
    let b = bi.map(|b| &frame.curves[b]);
    let info = a.info();
    let lv: Vec<f64> = levels(info).into_iter().rev().collect();
    let ln = lengths(info);
    if lv.is_empty() || ln.is_empty() {
        return Vec::new();
    }
    let grid = Rect::new(
        area.x + HEAD_W,
        area.y + HEAD_H,
        (area.w - HEAD_W).max(1.0),
        (area.h - HEAD_H).max(1.0),
    );
    let cw = grid.w / ln.len() as f32;
    let picked = step_of(info, p);
    let n = lv.len() as f32;
    let ch = (grid.h / n).min(MAX_CELL_H);
    c.base
        .rects
        .push(FillRect::new(grid, theme.plot_background));
    for (j, l) in ln.iter().enumerate() {
        c.base.labels.push(label(
            length_text(*l),
            [grid.x + (j as f32 + 0.5) * cw, area.y + HEAD_H / 2.0],
            anchor(HAlign::Center, VAlign::Center),
            theme.small_font_size,
            theme.axis_text,
        ));
    }
    let mut hovered = None;
    for (i, l) in lv.iter().enumerate() {
        let y = grid.y + i as f32 * ch;
        c.base.labels.push(label(
            level_text(*l),
            [grid.x - 6.0, y + ch / 2.0],
            anchor(HAlign::Right, VAlign::Center),
            theme.small_font_size,
            theme.axis_text,
        ));
        let mut texts = Vec::new();
        for (j, d) in ln.iter().enumerate() {
            let r = Rect::new(grid.x + j as f32 * cw, y, cw, ch);
            let sp = DynamicsStepPick {
                level: ac2_proto::units::Dbfs(*l),
                burst: ac2_proto::units::Seconds(*d),
            };
            let k = step_of(info, sp);
            let (text, number, beyond) = match k {
                Some(k) => cell(a, b, k, frame.modes.metric),
                None => (NO_SUCH_STEP.to_string(), None, false),
            };
            if beyond {
                c.data
                    .rects
                    .push(FillRect::clipped(r, theme.unresolved_shade, area));
                c.data.polylines.push(Polyline::clipped(
                    outline(r, 2.0),
                    theme.unresolved_edge,
                    area,
                ));
            }
            if let Some(k) = k
                && (a.flagged(k) || b.is_some_and(|b| b.flagged(k)))
            {
                hatch(c, r, theme);
            }
            if k.is_some() && k == picked {
                c.overlay
                    .polylines
                    .push(Polyline::clipped(outline(r, 1.0), theme.cursor, area));
            }
            if frame.pointer.is_some_and(|q| contains(r, q)) {
                hovered = k;
            }
            // Drawn naked a cell keeps its number, not its unit or a word in its place.
            let shown = if c.naked {
                number.as_deref()
            } else {
                Some(text.as_str())
            };
            c.data.labels.extend(shown.map(|t| {
                label(
                    canvas::cut_to(t, cw - 4.0, theme.small_font_size),
                    [r.x + r.w / 2.0, r.y + r.h / 2.0],
                    anchor(HAlign::Center, VAlign::Center),
                    theme.small_font_size,
                    theme.text,
                )
                .tabular()
            }));
            out.cells.push((r, sp));
            texts.push(text);
        }
        out.cell_texts.push(texts);
    }
    // Cell lines.
    for j in 0..=ln.len() {
        let x = grid.x + j as f32 * cw;
        c.base.polylines.push(Polyline::new(
            vec![[x, grid.y], [x, grid.y + ch * lv.len() as f32]],
            theme.grid_minor,
        ));
    }
    for i in 0..=lv.len() {
        let y = grid.y + i as f32 * ch;
        c.base.polylines.push(Polyline::new(
            vec![[grid.x, y], [grid.right(), y]],
            theme.grid_minor,
        ));
    }
    match hovered.or(picked) {
        Some(k) => step_readout(a, b, k, theme),
        None => vec![(NO_SUCH_STEP.to_string(), theme.text_dim)],
    }
}

pub(super) fn contains(r: Rect, p: [f32; 2]) -> bool {
    p[0] >= r.x && p[0] < r.right() && p[1] >= r.y && p[1] < r.bottom()
}

pub(super) fn outline(r: Rect, inset: f32) -> Vec<[f32; 2]> {
    let (x0, y0, x1, y1) = (
        r.x + inset,
        r.y + inset,
        r.right() - inset,
        r.bottom() - inset,
    );
    vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1], [x0, y0]]
}

/// The hatched corner of a step whose baseline is flagged: a small triangle at the top right
/// with diagonal strokes, readable without colour.
fn hatch(c: &mut Canvas, r: Rect, theme: &Theme) {
    let s = (r.h * 0.45).min(14.0);
    let (x1, y0) = (r.right(), r.y);
    c.data.polygons.push(FillPolygon {
        points: vec![[x1 - s, y0], [x1, y0], [x1, y0 + s]],
        color: theme.unresolved_shade,
        clip: Some(r),
    });
    for k in 1..=3 {
        let d = s * k as f32 / 4.0;
        c.data.polylines.push(Polyline::clipped(
            vec![[x1 - d, y0], [x1, y0 + d]],
            Stroke::solid(theme.text_dim, 1.0),
            r,
        ));
    }
}

const ROW_H: f32 = 18.0;
/// `−20.0 dBFS · 100 ms` at the small font.
const STEP_COL_W: f32 = 120.0;
/// `A − B`.
const SIDE_COL_W: f32 = 44.0;

fn table(
    c: &mut Canvas,
    out: &mut DynamicsScene,
    frame: &DynamicsFrame<'_>,
    ai: usize,
    bi: Option<usize>,
    area: Rect,
    theme: &Theme,
) -> Vec<(String, Color)> {
    let a = &frame.curves[ai];
    let b = bi.map(|b| &frame.curves[b]);
    let info = a.info();
    let mut heading = vec!["step".to_string(), String::new()];
    heading.extend(
        DynamicsMetric::ALL
            .iter()
            .map(|m| metric_heading(*m).to_string()),
    );
    let mut rows = vec![(heading, theme.axis_text, None)];
    let mut numbers: Vec<Vec<Option<String>>> = vec![Vec::new()];
    for (k, s) in info.steps.iter().enumerate() {
        let step = pick_text(DynamicsStepPick {
            level: s.level,
            burst: s.burst,
        });
        // Each metric's text and, apart, its number alone (none for a word).
        let values = |cv: &DynCurve<'_>| -> Vec<(String, Option<String>)> {
            DynamicsMetric::ALL
                .iter()
                .map(|m| match value_at(cv, k, *m) {
                    Some(v) => (value_text(v, *m), value_parts(v, *m).map(|p| p.0)),
                    None => (NO_SUCH_STEP.to_string(), None),
                })
                .collect()
        };
        let row = |name: String, side: &str, cells: Vec<(String, Option<String>)>| {
            let (texts, numbers): (Vec<String>, Vec<Option<String>>) = cells.into_iter().unzip();
            let mut r = vec![name, side.to_string()];
            r.extend(texts);
            let mut n = vec![None, None];
            n.extend(numbers);
            (r, n)
        };
        let flag = a.flagged(k);
        let (ra, na) = row(step.clone(), "A", values(a));
        rows.push((ra, a.color, Some((k, flag))));
        numbers.push(na);
        if let Some(b) = b {
            let (rb, nb) = row(String::new(), "B", values(b));
            rows.push((rb, b.color, None));
            numbers.push(nb);
            let diffs = DynamicsMetric::ALL
                .iter()
                .map(|m| {
                    let (t, n, _) = cell(a, Some(b), k, *m);
                    (t, n)
                })
                .collect();
            let (rd, nd) = row(String::new(), "A − B", diffs);
            rows.push((rd, theme.text, None));
            numbers.push(nd);
        }
    }
    // The picked step's rows stay in view: the table starts so they fit.
    let fit = ((area.h / ROW_H) as usize).max(2);
    let per = if b.is_some() { 3 } else { 1 };
    let picked = out.pick.and_then(|p| step_of(info, p)).unwrap_or(0);
    let first = (picked * per + 1 + per).saturating_sub(fit - 1);
    // The step and side columns are as wide as their texts; the metrics share the rest.
    let cols = rows[0].0.len();
    let step_w = STEP_COL_W.min(area.w / 4.0);
    let side_w = SIDE_COL_W;
    let col_w = ((area.w - step_w - side_w) / (cols - 2) as f32).max(40.0);
    let x_of = |j: usize| match j {
        0 => (area.x, step_w),
        1 => (area.x + step_w, side_w),
        _ => (area.x + step_w + side_w + (j - 2) as f32 * col_w, col_w),
    };
    c.base
        .rects
        .push(FillRect::new(area, theme.plot_background));
    // Drawn naked the table keeps its rows' numbers: no heading, step or side names.
    let head = usize::from(!c.naked);
    let shown = rows[..head]
        .iter()
        .zip(&numbers)
        .chain(rows.iter().zip(&numbers).skip(1 + first).take(fit - head));
    for (n, ((r, color, step), nums)) in shown.enumerate() {
        let y = area.y + n as f32 * ROW_H;
        if let Some((k, flag)) = step {
            if *flag {
                hatch(c, Rect::new(area.x, y, step_w + side_w, ROW_H), theme);
            }
            if Some(*k) == out.pick.and_then(|p| step_of(info, p)) {
                c.base.rects.push(FillRect::clipped(
                    Rect::new(area.x, y, area.w, ROW_H * per as f32),
                    theme.unresolved_shade,
                    area,
                ));
            }
        }
        for (j, t) in r.iter().enumerate() {
            let t = match (c.naked, nums.get(j)) {
                (false, _) => t.as_str(),
                (true, Some(Some(n))) => n.as_str(),
                (true, _) => continue,
            };
            let (x, w) = x_of(j);
            let mut l = label(
                canvas::cut_to(t, w - 4.0, theme.small_font_size),
                [x + w - 4.0, y + ROW_H / 2.0],
                anchor(HAlign::Right, VAlign::Center),
                theme.small_font_size,
                if j < 2 { *color } else { theme.text },
            )
            .tabular();
            l.clip = Some(area);
            c.data.labels.push(l);
        }
    }
    out.table = rows.into_iter().map(|r| r.0).collect();
    Vec::new()
}
