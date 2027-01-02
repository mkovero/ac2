//! Drawing the tiles and the history strip into the scene.

use super::*;
use crate::plate::{self, PlateBox, PlateKind};
use crate::view::Style;

/// Columns of a grid of `n` tiles in `w × h` that makes the tiles largest at about 2:1.
pub(super) fn columns(n: usize, w: f32, h: f32) -> usize {
    (1..=n.max(1))
        .max_by(|&a, &b| {
            let score = |c: usize| {
                let rows = n.div_ceil(c) as f32;
                let (tw, th) = (w / c as f32, h / rows);
                (tw / 2.0).min(th)
            };
            score(a).total_cmp(&score(b))
        })
        .unwrap_or(1)
}

/// A window's name as shown: `30 min` when every window shares the weighting the caption
/// names once (`LAeq`), else the full `LAeq 30 min`.
fn shown_name<'a>(name: &'a str, shared: Option<&str>) -> &'a str {
    shared
        .and_then(|w| name.strip_prefix(w))
        .and_then(|rest| rest.strip_prefix(' '))
        .unwrap_or(name)
}

/// The small lines at the bottom of a tile: on course first, then the limit (not past
/// [`PlotChrome::Full`]), the filling and the gaps (a peak limit: what its value is).
pub(super) fn tile_below(t: &LeqTile, chrome: PlotChrome) -> Vec<String> {
    let mut below: Vec<String> = t.course.iter().cloned().collect();
    below.extend(t.limit.iter().filter(|_| chrome.limit_text()).cloned());
    below.extend(t.held.iter().cloned());
    match (&t.filling, &t.incomplete) {
        (Some(f), Some(i)) => below.push(format!("{f} · {i}")),
        (Some(f), None) => below.push(f.clone()),
        (None, Some(i)) => below.push(i.clone()),
        (None, None) => {}
    }
    below
}

/// One tile: the name and state on top; in the middle, large, what to do (`stay ≤ 101.5 dB SPL (A)`,
/// or how long it cools down); under it, at a fixed place low in the body and smaller than
/// the name, the window's value — on stage the instruction is acted on, the value only
/// explains it, and a meter's number shown above the tiles must stay the big one; below,
/// the course, limit and progress, in room for `lines_below` of them.
pub(super) fn draw_tile(
    c: &mut Canvas,
    t: &LeqTile,
    r: Rect,
    stale: bool,
    shared: Option<&str>,
    lines_below: usize,
    style: Style,
) {
    let Style { chrome, theme } = style;
    let (bg, fg) = tile_colors(t.state, theme);
    c.base.rects.push(FillRect::new(r, bg));
    let fg = if stale && t.state != TileState::Over && t.state != TileState::Near {
        theme.text_dim
    } else {
        fg
    };
    let pad = (r.h * 0.06).clamp(4.0, 14.0);
    let head = (r.h * 0.11).clamp(11.0, 30.0);
    let small = (r.h * 0.075).clamp(9.0, 20.0);
    let width = (r.w - 2.0 * pad).max(1.0);
    let clip = Some(r);
    let mut push = |text: String, pos: [f32; 2], h: HAlign, v: VAlign, size: f32| {
        let mut l = label(text, pos, anchor(h, v), size, fg);
        l.clip = clip;
        c.overlay.labels.push(l);
    };
    push(
        shown_name(&t.name, shared).to_string(),
        [r.x + pad, r.y + pad],
        HAlign::Left,
        VAlign::Top,
        head,
    );
    if let Some(s) = t.state_word(chrome) {
        push(
            s.to_owned(),
            [r.right() - pad, r.y + pad],
            HAlign::Right,
            VAlign::Top,
            head,
        );
    }
    let below = tile_below(t, chrome);
    let lines = below.len() as f32;
    for (k, text) in below.into_iter().enumerate().rev() {
        let row = lines - 1.0 - k as f32;
        push(
            text,
            [r.x + r.w / 2.0, r.bottom() - pad - row * small * 1.3],
            HAlign::Center,
            VAlign::Bottom,
            small,
        );
    }
    let body_top = r.y + pad + head * 1.3;
    let body_bottom = r.bottom() - pad - lines_below as f32 * small * 1.3;
    let [_, instruction, _] = columns::detail_lines(t, chrome);
    // Every tile shares the shares of its body, so tiles of one grid show their values at
    // one size and place whether or not they have an instruction above them. The
    // instruction stays within [`TILE_INSTRUCTION_EM`] of the header's size and the value
    // under the name's, so a meter's number above the tiles keeps the eye.
    let avail = (body_bottom - body_top).max(1.0);
    let instr = (avail * 0.5 / 1.25)
        .min(head * TILE_INSTRUCTION_EM)
        .max(1.0);
    let value_h = (avail * 0.35 / 1.25)
        .min(instr * columns::VALUE_RATIO)
        .min(head * columns::NAME_RATIO);
    let unit_ratio = 0.55;
    let value_w =
        canvas::text_width(&t.value, 1.0) + 0.1 + canvas::text_width(&t.weighted_unit, unit_ratio);
    let value_size = value_h.min(width / value_w.max(1e-3)).max(8.0);
    let unit_size = value_size * unit_ratio;
    let cx = r.x + r.w / 2.0;
    let value_top = (body_bottom - value_size * 1.25).max(body_top);
    let shrunk = |w: &[String]| columns::fitting_shrunk(w, width, instr, small);
    if let Some((text, size)) =
        shrunk(columns::named(t, &instruction)).or_else(|| shrunk(&instruction))
    {
        let y = body_top + ((value_top - body_top) - size * 1.25).max(0.0) / 2.0;
        push(text, [cx, y], HAlign::Center, VAlign::Top, size);
    }
    let base = value_top + 0.95 * value_size;
    let vw = canvas::text_width(&t.value, value_size);
    let uw = canvas::text_width(&t.weighted_unit, unit_size);
    let gap = value_size * 0.1;
    let x0 = cx - (vw + gap + uw) / 2.0 + vw;
    let mut value = label(
        t.value.clone(),
        [x0, base],
        anchor(HAlign::Right, VAlign::Baseline),
        value_size,
        fg,
    );
    value.clip = clip;
    c.readings().labels.push(value);
    let mut unit = label(
        t.weighted_unit.clone(),
        [x0 + gap, base],
        anchor(HAlign::Left, VAlign::Baseline),
        unit_size,
        fg,
    );
    unit.clip = clip;
    c.overlay.labels.push(unit);
}

/// Splits a history strip off the bottom of `area`: what is left above it, and its plot.
/// The strip takes a third of a tall pane; one too short or too narrow for it (`None`) is
/// all windows.
pub(crate) fn split_strip(area: Rect, naked: bool, pad: f32) -> Option<(Rect, Rect)> {
    if area.h < 300.0 || area.w < 300.0 {
        return None;
    }
    let hh = (area.h * 0.34).min(260.0);
    // The strip's margins hold its axis labels; bare on the stage it has none.
    let m = canvas::Margins::naked(naked);
    let inset = if naked { 0.0 } else { m.left - pad };
    Some((
        Rect::new(area.x, area.y, area.w, area.h - hh - pad),
        Rect::new(
            area.x + inset,
            area.bottom() - hh + m.top,
            area.w - inset,
            hh - m.top - m.bottom,
        ),
    ))
}

/// A strip as drawn, with what its caption, cursor and the cursor's plate say.
pub(crate) struct DrawnStrip {
    pub(crate) strip: HistoryStrip,
    pub(crate) caption: Option<String>,
    pub(crate) readout: Option<StripReadout>,
    pub(crate) readout_box: Option<PlateBox>,
}

/// What a strip is drawn from.
pub(crate) struct StripOf<'a> {
    pub(crate) windows: &'a [StripWindow],
    /// Its length while live, s.
    pub(crate) live_s: f64,
    /// The history received.
    pub(crate) history: &'a LeqHistory,
    pub(crate) view: &'a LeqStripView<'a>,
    /// The weighting the names leave to the pane's caption.
    pub(crate) shared: Option<&'a str>,
    /// Said after the last window's name in the legend.
    pub(crate) note: Option<&'a str>,
    /// The caption is cut to what the legend leaves of the strip's width.
    pub(crate) fitted: bool,
    /// The pane under its banners, where the plate may be put.
    pub(crate) pane: Rect,
}

/// Draws a strip in `plot`: its lines and limits, its caption while it looks back, and its
/// cursor with what it reads.
pub(crate) fn draw_strip(
    c: &mut Canvas,
    of: &StripOf<'_>,
    plot: Rect,
    chrome: crate::view::PlotChrome,
    theme: &Theme,
) -> DrawnStrip {
    let view = of.view;
    let pts = view.points.unwrap_or(of.history);
    let s = history::strip_of(of.windows, of.live_s, pts, plot, theme, view.span);
    let legend_end = draw_history(c, &s, of, chrome, theme);
    let off = view.span.utc_offset_s;
    let mut caption = None;
    if view.span.span.is_some() && chrome.caption() {
        let text = history_caption(s.from, s.to, off, view.live_key.as_deref(), view.loading);
        let text = if of.fitted {
            let room = s.plot.right() - 6.0 - legend_end;
            crate::spl::cut(&text, room.max(0.0), theme.small_font_size)
        } else {
            text
        };
        history_note(c, &s, &text, theme);
        caption = Some(text);
    }
    if let Some(why) = view.unread.as_ref().filter(|_| chrome.caption()) {
        // Under the legend, where a narrow strip has its whole width for it.
        let room = (s.plot.w - 12.0).max(0.0);
        let text = crate::spl::cut(&history::history_unread(why), room, theme.small_font_size);
        c.overlay.labels.push(label(
            text,
            [s.plot.x + 6.0, s.plot.y + 4.0 + 1.4 * theme.small_font_size],
            anchor(HAlign::Left, VAlign::Top),
            theme.small_font_size,
            theme.text,
        ));
    }
    let (mut readout, mut readout_box) = (None, None);
    if chrome.cursor()
        && let Some(t) = view.cursor.filter(|t| *t >= s.from && *t <= s.to)
    {
        // The line stays where the cursor was put, also over a gap in the log, where there
        // is nothing to read.
        readout = history::readout_of(of.windows, pts, t, off);
        readout_box = history_cursor(c, &s, t, readout.as_ref(), view, of.pane, theme);
    }
    DrawnStrip {
        strip: s,
        caption,
        readout,
        readout_box,
    }
}

/// The strip's grid, lines and legend; where the legend ends, px.
fn draw_history(
    c: &mut Canvas,
    s: &HistoryStrip,
    of: &StripOf<'_>,
    chrome: crate::view::PlotChrome,
    theme: &Theme,
) -> f32 {
    canvas::pane_frame(
        c,
        s.plot,
        &s.x,
        &s.y,
        true,
        &s.y.title,
        Style { chrome, theme },
    );
    for l in &s.lines {
        let limit = Stroke {
            color: l.color,
            width: 1.2,
            dash: Some(Dash {
                on: 6.0,
                off: 4.0,
                offset: 0.0,
            }),
        };
        if let Some(y) = l.limit_y {
            canvas::hline(c, s.plot, y, limit);
        }
        if l.limits.len() > 1 {
            c.data
                .polylines
                .push(Polyline::clipped(l.limits.clone(), limit, s.plot));
        }
        if l.points.len() > 1 {
            c.data.polylines.push(Polyline::clipped(
                l.points.clone(),
                Stroke::solid(l.color, theme.trace_width),
                s.plot,
            ));
        }
        for run in &l.over {
            c.data.polylines.push(Polyline::clipped(
                run.clone(),
                Stroke::solid(theme.banner_fault.background, theme.trace_width * 2.5),
                s.plot,
            ));
        }
    }
    // Legend: each window's name in its colour, along the top of the strip, after the
    // axis's unit.
    let mut x = s.plot.x + 6.0 + canvas::text_width(&s.y.title, theme.small_font_size) + 12.0;
    for (i, l) in s.lines.iter().enumerate() {
        let mut name = shown_name(&l.name, of.shared).to_string();
        if let Some(note) = of.note.filter(|_| i + 1 == s.lines.len()) {
            name.push_str(&format!(" · {note}"));
        }
        let name_w = canvas::text_width(&name, theme.small_font_size);
        c.overlay.labels.push(label(
            name,
            [x, s.plot.y + 4.0],
            anchor(HAlign::Left, VAlign::Top),
            theme.small_font_size,
            l.color,
        ));
        x += name_w + 12.0;
    }
    x
}

/// The caption of a strip looking back, along its top right in the dim text.
fn history_note(c: &mut Canvas, s: &HistoryStrip, text: &str, theme: &Theme) {
    c.overlay.labels.push(label(
        text.to_string(),
        [s.plot.right() - 6.0, s.plot.y + 4.0],
        anchor(HAlign::Right, VAlign::Top),
        theme.small_font_size,
        theme.text_dim,
    ));
}

/// The cursor at daemon wall time `t` over the strip: its line in the cursor's colour, as
/// every plot draws one, and what it reads (`r`: the time, then a row per window in its
/// colour, red where over) on the cursor values' plate. Placed by the scene, the plate
/// hangs from the strip's right edge under its caption; dragged, it sits where it was
/// dropped in `area` (the pane under its banners). Its box, for the mouse; `None` with
/// nothing read there.
fn history_cursor(
    c: &mut Canvas,
    s: &HistoryStrip,
    t: f64,
    r: Option<&StripReadout>,
    view: &LeqStripView<'_>,
    area: Rect,
    theme: &Theme,
) -> Option<PlateBox> {
    let span = (s.to - s.from).max(1e-9);
    let x = s.plot.x + ((t - s.from) / span) as f32 * s.plot.w;
    canvas::vline(&mut c.overlay, s.plot, x, theme.cursor);
    let r = r?;
    let lines: Vec<(String, Color)> = std::iter::once((r.time.clone(), theme.text))
        .chain(r.rows.iter().map(|row| {
            let color = if row.over {
                theme.banner_fault.background
            } else {
                theme.trace_color(row.window)
            };
            (row.text.clone(), color)
        }))
        .collect();
    // The last layer: a layer's labels draw over its fills, so on the overlay the strip's
    // legend and caption would show through a plate standing over them.
    Some(plate::lines_plate(
        &mut c.banners,
        PlateKind::Readout,
        &lines,
        plate::readout_hang(s.plot),
        &[],
        &view.plate,
        view.plate_hover,
        area,
        theme,
    ))
}
