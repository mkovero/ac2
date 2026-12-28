//! The Meters view's bars: the peak bars and the LUFS block, each run of one scale after its
//! own scale column ([`super::scale_cols`]), with their readouts under them
//! (docs/design/programme-meter.md §6.2, §6.3).

use crate::canvas::{Canvas, anchor, cut_to, label, text_width};
use crate::meter::HOT_PEAK_DBFS;
use crate::primitives::{
    Band, BandPoint, Color, Dash, FillRect, HAlign, Polyline, Rect, Stroke, VAlign,
};
use crate::theme::Theme;
use crate::view::Style;

use super::bars::{LUFS_LOW, LUFS_SPAN, on_lufs_span};
use super::scale_cols::{ColumnScale, columns};
use super::{
    Ballistic, ProgrammeBar, ProgrammeInput, ProgrammePane, SourceBar, floor_text, lufs_fill,
};

/// Text rows under a bar: its reading, the true peak where the reading is not already it,
/// the max, the flags, the note; a source bar's reading, max and floor row.
fn rows(bar: &ProgrammeBar, ballistic: Ballistic) -> usize {
    match bar {
        ProgrammeBar::Peak { input, note } => {
            3 + usize::from(input.reads(ballistic) != Ballistic::TruePeak)
                + usize::from(note.is_some())
        }
        // Its reading, its max, and the floor row, kept whatever the reading so no bar
        // moves when the mark comes and goes.
        ProgrammeBar::Source(_) => 3,
    }
}

/// The LUFS scale's ticks for a bar `bar_h` high: every 3 LU when the bar is at least ten
/// label rows high, else every 9 LU; the target's always. The rule follows the bar's
/// height only, so labels never come and go with values.
fn lufs_ticks(target: f64, bar_h: f32, small: f32) -> Vec<f64> {
    let step = if bar_h >= 10.0 * 1.3 * small {
        3.0
    } else {
        9.0
    };
    let n = (LUFS_SPAN / step).round() as usize;
    (0..=n)
        .map(|k| target + LUFS_LOW + k as f64 * step)
        .collect()
}

/// Whether a peak scale's labels thin to every 30 dB on a bar `bar_h` high: it has no label
/// row per 10 dB, and a short pane's labels never overprint; by height only.
fn coarse(bar_h: f32, small: f32) -> bool {
    bar_h < 6.0 * 1.3 * small
}

/// Halfway from the level green to the text colour: lighter on a dark theme, darker on a
/// light one, so the part of a bar above the target reads as a tip of the same bar.
pub(crate) fn above_target(theme: &Theme) -> Color {
    let (a, b) = (theme.level_ok, theme.text);
    let m = |x: f32, y: f32| 0.5 * (x + y);
    Color::rgba(m(a.r, b.r), m(a.g, b.g), m(a.b, b.b), a.a)
}

/// The bars side by side, each with its label over it and its readouts under it: the peak
/// bars, each run of one scale after its scale column, then the LUFS block after its LUFS
/// column. Each column has its unit at its head, the one the numbers under its bars read:
/// `dBTP`, `dBFS`, `dBu`, `dB SPL`, `LUFS`.
pub(super) fn bars(c: &mut Canvas, p: &ProgrammePane, area: Rect, style: Style) {
    let theme = style.theme;
    let n = p.bars.len().max(1);
    let fs = theme.font_size;
    let small = theme.small_font_size;
    let line = 1.3 * small;
    // The columns keep their width at every T step, their numbers gone at *traces only*,
    // so the bars never widen.
    let columns = columns(p);
    let col_w = (area.w - p.scale_cols_w(small)) / n as f32;
    let n_peak = p
        .bars
        .iter()
        .filter(|b| matches!(b, ProgrammeBar::Peak { .. }))
        .count();
    let rows = p
        .bars
        .iter()
        .map(|b| rows(b, p.ballistic))
        .fold(4, usize::max);
    let under = rows as f32 * line + 4.0;
    let top = area.y + 1.4 * fs;
    let bar_h = (area.bottom() - under - top).max(8.0);
    let y_of = |fill: f32| top + bar_h * (1.0 - fill);
    let target = p.loudness_target;
    let lufs = lufs_ticks(target, bar_h, small);
    if style.chrome.labels() {
        let mut ticks: Vec<(String, f32, f32)> = Vec::new();
        let mut x = area.x;
        for col in &columns {
            let w = col.width(small);
            // The bars before it stand between the columns before it and this one.
            let x_text = x + col.first as f32 * col_w + w - 4.0;
            x += w;
            let head = match col.scale {
                ColumnScale::Peak { scale, unit } => {
                    ticks.extend(
                        scale
                            .ticks(coarse(bar_h, small))
                            .into_iter()
                            .map(|t| (t.text, x_text, y_of(t.fill))),
                    );
                    unit
                }
                ColumnScale::Lufs => {
                    ticks.extend(lufs.iter().map(|&v| {
                        let n = crate::format::fixed(v, 0);
                        let t = if v == target && style.chrome.grid() {
                            format!("target {n}")
                        } else {
                            n
                        };
                        (t, x_text, y_of(lufs_fill(Some(v), target)))
                    }));
                    "LUFS"
                }
            };
            ticks.push((head.into(), x_text, area.y));
        }
        for (t, x, y) in ticks {
            let v = if y == area.y {
                VAlign::Top
            } else {
                VAlign::Center
            };
            c.overlay.labels.push(label(
                t,
                [x, y],
                anchor(HAlign::Right, v),
                small,
                theme.text_dim,
            ));
        }
    }
    for (k, bar) in p.bars.iter().enumerate() {
        let before = columns.iter().take_while(|c| c.first <= k);
        let x0 = area.x + k as f32 * col_w + before.clone().map(|c| c.width(small)).sum::<f32>();
        let bw = (col_w * 0.45).clamp(6.0, 40.0);
        let bx = x0 + (col_w - bw) / 2.0;
        let cx = x0 + col_w / 2.0;
        let name = match bar {
            ProgrammeBar::Peak { input, .. } => &input.label,
            ProgrammeBar::Source(s) => &s.name,
        };
        c.overlay.labels.push(label(
            cut_to(name, col_w - 4.0, fs),
            [cx, area.y],
            anchor(HAlign::Center, VAlign::Top),
            fs,
            theme.text,
        ));
        c.base.rects.push(FillRect::new(
            Rect::new(bx, top, bw, bar_h),
            theme.plot_background,
        ));
        let grid: Vec<f32> = match before.last().map(|c| c.scale) {
            Some(ColumnScale::Peak { scale, .. }) => {
                scale.ticks(false).iter().map(|t| y_of(t.fill)).collect()
            }
            Some(ColumnScale::Lufs) => lufs
                .iter()
                .map(|&v| y_of(lufs_fill(Some(v), target)))
                .collect(),
            None => vec![],
        };
        if style.chrome.grid() {
            for y in grid {
                c.base
                    .polylines
                    .push(Polyline::new(vec![[bx, y], [bx + bw, y]], theme.grid_minor));
            }
        }
        // Every readout sits at a place fixed by the column, never by its own text: the
        // values right-aligned at one edge (the unit stays put, the digits grow left), the
        // words and the flags from the other, CLIP at the right. A centred readout would
        // shift with every digit the value gains or loses.
        //
        // Neighbouring columns face each other with a right-aligned value and a left-aligned
        // word; squeezed together they read as one line ("−11.8 dBTP max"). A squeezed block
        // writes its row words once, in its first column, as a table writes a row heading.
        let spl = |scale: ColumnScale| match scale {
            ColumnScale::Peak { scale, .. } => matches!(scale, super::Scale::DbSpl { .. }),
            ColumnScale::Lufs => false,
        };
        let template = if columns.iter().any(|c| spl(c.scale)) {
            "max 120.0 dB SPL"
        } else {
            "max −120.0 dBTP"
        };
        let full = text_width(template, small);
        let squeezed = full + text_width(GUTTER, small) > col_w;
        let word = !squeezed || k == 0 || k == n_peak;
        let block = full.min(col_w - 4.0);
        let cols = Columns {
            xl: cx - block / 2.0,
            xr: cx + block / 2.0,
            block,
            value_w: if word {
                block - text_width("max ", small)
            } else {
                block
            },
            word,
            cx,
            col_w,
            line,
            small,
        };
        let y = top + bar_h + 4.0;
        match bar {
            ProgrammeBar::Peak { input, note } => {
                peak_bar(c, input, bx, bw, &y_of, theme);
                peak_text(c, input, note.as_deref(), p.ballistic, &cols, y, theme);
            }
            ProgrammeBar::Source(s) => {
                source_bar(c, s, target, bx, bw, &y_of, theme);
                source_text(c, s, target, &cols, y, theme);
            }
        }
    }
}

/// The least room between two neighbouring columns' readouts.
const GUTTER: &str = "m";

/// What a column's text is: a word, a reading written with its unit, or a figure that is
/// no reading (the floor a bar reads under), set in tabular digits like the readings.
#[derive(Clone, Copy)]
enum Text<'a> {
    Word,
    Value(&'a str),
    Note,
}

/// A bar column's text places.
struct Columns {
    xl: f32,
    xr: f32,
    block: f32,
    /// The room of a reading that shares its row with the row word.
    value_w: f32,
    /// This column writes the row words ("max"); a squeezed block's later columns leave
    /// them to its first.
    word: bool,
    cx: f32,
    col_w: f32,
    line: f32,
    small: f32,
}

/// Whether reading `t` has room for its `unit` in `w`: by the width of an everyday reading
/// at least (`−11.8`, `103.0`), so the unit does not come and go as a digit does.
fn unit_fits(t: &str, unit: &str, w: f32, small: f32) -> bool {
    let everyday = text_width("−11.8 ", small) + text_width(unit, small);
    text_width(t, small).max(everyday) <= w
}

impl Columns {
    /// Writes `t` (cut to `w`) at `x`, `y`. Drawn naked only a reading stays, its number
    /// without the unit it was written with. A reading is never cut: one without room for
    /// its unit is its number alone, the unit at the head of its scale column.
    #[allow(clippy::too_many_arguments)]
    fn put(
        &self,
        c: &mut Canvas,
        t: &str,
        w: Option<f32>,
        x: f32,
        h: HAlign,
        color: Color,
        y: f32,
        kind: Text<'_>,
    ) {
        let t = match (c.naked, kind) {
            (false, _) => t,
            (true, Text::Value(unit)) => crate::canvas::without_unit(t, unit),
            (true, Text::Word | Text::Note) => return,
        };
        let t = match w {
            Some(w) => match kind {
                Text::Value(unit) if !unit_fits(t, unit, w, self.small) => {
                    crate::canvas::without_unit(t, unit).to_owned()
                }
                Text::Value(_) => t.to_owned(),
                Text::Word | Text::Note => cut_to(t, w, self.small),
            },
            None => t.to_owned(),
        };
        let l = label(t, [x, y], anchor(h, VAlign::Top), self.small, color);
        let l = if matches!(kind, Text::Word) {
            l
        } else {
            l.tabular()
        };
        if c.naked {
            c.data.labels.push(l);
        } else {
            c.overlay.labels.push(l);
        }
    }

    fn flag_color(clipped: bool, theme: &Theme) -> Color {
        if clipped {
            theme.banner_fault.background
        } else {
            theme.banner_warning.background
        }
    }
}

fn peak_bar(
    c: &mut Canvas,
    input: &ProgrammeInput,
    bx: f32,
    bw: f32,
    y_of: &dyn Fn(f32) -> f32,
    theme: &Theme,
) {
    let bar_h = y_of(0.0) - y_of(1.0);
    let fill = input.bar_fill();
    if fill > 0.0 {
        c.data.rects.push(FillRect::new(
            Rect::new(bx, y_of(fill), bw, bar_h * fill),
            bar_color(input, theme),
        ));
    }
    if input.flying_peak.is_some() {
        let y = y_of(input.flying_peak_fill());
        c.data
            .rects
            .push(FillRect::new(Rect::new(bx, y - 1.0, bw, 2.0), theme.text));
    }
}

fn peak_text(
    c: &mut Canvas,
    input: &ProgrammeInput,
    note: Option<&str>,
    ballistic: Ballistic,
    k: &Columns,
    mut y: f32,
    theme: &Theme,
) {
    k.put(
        c,
        &input.ppm_text(ballistic),
        Some(k.block),
        k.xr,
        HAlign::Right,
        theme.text,
        y,
        Text::Value(input.unit(ballistic)),
    );
    y += k.line;
    // A true-peak bar already reads the dBTP number; a second line would repeat it.
    if input.reads(ballistic) != Ballistic::TruePeak {
        k.put(
            c,
            &input.true_peak_text(),
            Some(k.block),
            k.xr,
            HAlign::Right,
            theme.text_dim,
            y,
            Text::Value("dBTP"),
        );
        y += k.line;
    }
    if k.word {
        k.put(
            c,
            "max",
            None,
            k.xl,
            HAlign::Left,
            theme.text_dim,
            y,
            Text::Word,
        );
    }
    let max = input.max_text(ballistic);
    let max = max.strip_prefix("max ").unwrap_or(&max);
    k.put(
        c,
        max,
        Some(k.value_w),
        k.xr,
        HAlign::Right,
        theme.text_dim,
        y,
        Text::Value(input.unit(ballistic)),
    );
    y += k.line;
    let flag_color = Columns::flag_color(input.clipped, theme);
    let overs = input.overs_text();
    if !overs.is_empty() {
        let room = k.block - text_width("CLIP ", k.small);
        k.put(
            c,
            &overs,
            Some(room),
            k.xl,
            HAlign::Left,
            flag_color,
            y,
            Text::Word,
        );
    }
    if input.clipped {
        k.put(
            c,
            input.clip_text(),
            None,
            k.xr,
            HAlign::Right,
            flag_color,
            y,
            Text::Word,
        );
    }
    y += k.line;
    if let Some(n) = note {
        k.put(
            c,
            n,
            Some(k.col_w - 4.0),
            k.cx,
            HAlign::Center,
            theme.text_dim,
            y,
            Text::Word,
        );
    }
}

/// A source's bar: green below the target, the lighter green above it (zones by position,
/// never yellow or red: a programme on target is above it half the time, which is no
/// fault), the dashed target line (a setting; the dash tells it from a reading), and the
/// max since the reset as a pair of ticks outside both edges. No flying peak: Tech 3341
/// defines a maximum for M and S and no falling hold.
#[allow(clippy::too_many_arguments)]
fn source_bar(
    c: &mut Canvas,
    s: &SourceBar,
    target: f64,
    bx: f32,
    bw: f32,
    y_of: &dyn Fn(f32) -> f32,
    theme: &Theme,
) {
    let bar_h = y_of(0.0) - y_of(1.0);
    let fill = lufs_fill(s.reading, target);
    let at_target = lufs_fill(Some(target), target);
    let low = fill.min(at_target);
    if low > 0.0 {
        c.data.rects.push(FillRect::new(
            Rect::new(bx, y_of(low), bw, bar_h * low),
            theme.level_ok,
        ));
    }
    if fill > at_target {
        c.data.rects.push(FillRect::new(
            Rect::new(bx, y_of(fill), bw, bar_h * (fill - at_target)),
            above_target(theme),
        ));
    }
    // The target line, the floor's arrow and the max ticks are marks read against the
    // bar, not the reading: over the data, never drawn naked.
    let ty = y_of(at_target);
    c.overlay.polylines.push(Polyline::new(
        vec![[bx - TICK_W - 1.0, ty], [bx + bw + TICK_W + 1.0, ty]],
        Stroke {
            color: theme.text,
            width: 1.0,
            dash: Some(TARGET_DASH),
        },
    ));
    if s.below_floor(target) {
        // Pointing down at the foot of the empty bar: the reading lies under it.
        let (cx, foot) = (bx + bw / 2.0, y_of(0.0) - 2.0);
        let half = (FLOOR_MARK_W / 2.0).min(bw / 2.0);
        let top = foot - 0.75 * FLOOR_MARK_W;
        c.overlay.bands.push(Band {
            points: vec![
                BandPoint {
                    x: cx - half,
                    y0: top,
                    y1: top,
                },
                BandPoint {
                    x: cx,
                    y0: top,
                    y1: foot,
                },
                BandPoint {
                    x: cx + half,
                    y0: top,
                    y1: top,
                },
            ],
            color: theme.text_dim,
            clip: None,
        });
    }
    if let Some(m) = s.max.filter(|&m| on_lufs_span(m, target)) {
        let y = y_of(lufs_fill(Some(m), target));
        for x in [bx - TICK_W - 1.0, bx + bw + 1.0] {
            c.overlay.rects.push(FillRect::new(
                Rect::new(x, y - 1.0, TICK_W, 2.0),
                theme.text_dim,
            ));
        }
    }
}

/// The below-the-floor mark's width, logical pixels.
pub(crate) const FLOOR_MARK_W: f32 = 8.0;
/// The max-since-reset ticks' width, logical pixels.
pub(crate) const TICK_W: f32 = 4.0;
/// The target line's dash.
pub(crate) const TARGET_DASH: Dash = Dash {
    on: 4.0,
    off: 3.0,
    offset: 0.0,
};

/// A source's reading, its max, and under the floor the floor's word.
fn source_text(c: &mut Canvas, s: &SourceBar, target: f64, k: &Columns, mut y: f32, theme: &Theme) {
    k.put(
        c,
        &s.reading_text(),
        Some(k.value_w),
        k.xr,
        HAlign::Right,
        theme.text,
        y,
        Text::Value("LUFS"),
    );
    y += k.line;
    if k.word {
        k.put(
            c,
            "max",
            None,
            k.xl,
            HAlign::Left,
            theme.text_dim,
            y,
            Text::Word,
        );
    }
    k.put(
        c,
        &s.max_value_text(),
        Some(k.value_w),
        k.xr,
        HAlign::Right,
        theme.text_dim,
        y,
        Text::Value("LUFS"),
    );
    y += k.line;
    if s.below_floor(target) {
        k.put(
            c,
            &floor_text(target),
            Some(k.col_w - 4.0),
            k.xr,
            HAlign::Right,
            theme.text_dim,
            y,
            Text::Note,
        );
    }
}

fn bar_color(input: &ProgrammeInput, theme: &Theme) -> Color {
    match input.ppm {
        _ if input.clipped => theme.banner_fault.background,
        Some(v) if f64::from(v) >= HOT_PEAK_DBFS => theme.banner_warning.background,
        _ => theme.level_ok,
    }
}

#[cfg(test)]
mod tick_tests {
    use super::super::Scale;
    use super::coarse;

    #[test]
    fn a_short_bar_thins_its_peak_labels() {
        let ticks = |scale: Scale, bar_h| -> Vec<String> {
            let t = scale.ticks(coarse(bar_h, 10.0));
            t.into_iter().map(|t| t.text).collect()
        };
        assert_eq!(ticks(Scale::Dbfs, 200.0).len(), 7);
        assert_eq!(ticks(Scale::Dbfs, 40.0), ["0", "−30", "−60"]);
        let line = Scale::Dbu { fs_dbu: 13.0 };
        let all = ["+10", "0", "−10", "−20", "−30", "−40"];
        assert_eq!(ticks(line, 200.0), all);
        assert_eq!(ticks(line, 40.0), ["0", "−30"]);
        let mic = Scale::DbSpl { fs_db_spl: 117.0 };
        let all = ["120", "110", "100", "90", "80", "70"];
        assert_eq!(ticks(mic, 200.0), all);
        assert_eq!(ticks(mic, 40.0), ["120", "90"]);
    }
}
