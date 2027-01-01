//! Arrivals on the IR view: the highest local maxima of the shown curve's level marked and
//! listed as every tracking plot marks and lists peaks (P), the cursor's jumps between
//! them (←/→), and the cursor's mark read against the cursor in time, path and level.
//! The direct sound and each reflection are a maximum of the level standing out of the
//! decay around it; a notch of an impulse response is a zero crossing, which says nothing,
//! so the view has no dips.

use ac2_proto::frame::IrFrame;

use crate::axis::{Mapping, Range};
use crate::canvas::Canvas;
use crate::cursor_jump::{self, Step};
use crate::format;
use crate::primitives::{Color, Rect};
use crate::spectrum::peaks::{Extreme, PROMINENCE_DB, Peak, TRACKED, find_extremes_linear};
use crate::theme::Theme;
use crate::view::{IrAxes, IrMode};

use super::{extent, ir_values, times_ms};

/// Marks one shown span holds side by side: arrivals closer than this fraction of the
/// shown time are one. A frequency plot keeps marks a sixth of an octave apart, sixty across
/// its ten octaves; an impulse response's time axis has no octaves, so the same density
/// is taken from the span shown: zooming in parts what was one arrival into the reflections
/// it was made of, as zooming a frequency plot shows finer detail.
pub const MARKS_ACROSS: f64 = 60.0;

/// The level of every sample as the view reads arrivals, dB re the peak: the ETC in the
/// ETC view, else the magnitude |h| (the linear view's curve has a sign; how loud an
/// arrival is does not).
pub fn levels(frame: &IrFrame, mode: IrMode) -> Option<Vec<f64>> {
    match mode {
        IrMode::Etc => ir_values(frame, IrMode::Etc),
        IrMode::Linear | IrMode::Log => ir_values(frame, IrMode::Log),
    }
}

/// How far apart, ms, two arrivals in `shown` must be to be two ([`MARKS_ACROSS`]).
pub fn spacing_ms(shown: Range) -> f64 {
    (shown.hi - shown.lo).abs() / MARKS_ACROSS
}

/// Every arrival of `frame` in `shown` (ms re t = 0) standing out of the curve around it by
/// `prominence_db`, loudest first; each [`Peak::freq_hz`] is its time, ms. Only the shown
/// samples count: a peak only of a curve off screen is not one the view shows.
pub fn arrivals(frame: &IrFrame, mode: IrMode, shown: Range, prominence_db: f64) -> Vec<Peak> {
    let Some(v) = levels(frame, mode) else {
        return Vec::new();
    };
    let t = times_ms(frame);
    let n = t.len().min(v.len());
    let lo = t[..n].partition_point(|t| *t < shown.lo);
    let hi = t[..n].partition_point(|t| *t <= shown.hi);
    if lo >= hi {
        return Vec::new();
    }
    // The shown samples and the one just beyond each edge, where the response has one: an
    // edge sample is an arrival only if it beats the curve going on off view.
    let (a, b) = (lo.saturating_sub(1), (hi + 1).min(n));
    // A sample with no level is silence: lower than any arrival beside it.
    let v: Vec<f64> = v[a..b]
        .iter()
        .map(|v| if v.is_nan() { f64::NEG_INFINITY } else { *v })
        .collect();
    find_extremes_linear(
        &t[a..b],
        &v,
        lo - a..hi - a,
        Extreme::Max,
        spacing_ms(shown),
        prominence_db,
    )
}

/// Where the cursor at `from_ms` jumps on the IR: the next arrival later (`Step::Up`) or
/// earlier in `shown` standing out by `prominence_db`, on its sample (the cursor snaps to
/// one, so the next press goes on from there).
pub fn jump(
    frame: &IrFrame,
    mode: IrMode,
    shown: Range,
    from_ms: Option<f64>,
    step: Step,
    prominence_db: f64,
) -> Option<f64> {
    let e = extent(frame);
    let mut at: Vec<f64> = arrivals(frame, mode, shown, prominence_db)
        .iter()
        .filter_map(|p| e.snap(p.freq_hz))
        .collect();
    at.sort_by(f64::total_cmp);
    at.dedup();
    cursor_jump::step_to(&at, from_ms, step)
}

/// The toast when a jump on the IR finds nothing: `no later peak in view stands out by 3 dB`.
pub fn none_text(step: Step, prominence_db: f64) -> String {
    let way = match step {
        Step::Up => "later",
        Step::Down => "earlier",
    };
    format!(
        "no {way} peak in view {}",
        cursor_jump::prominence_text(prominence_db)
    )
}

/// A marked arrival: where it is, what its row in the list says, and its mark.
#[derive(Clone, Debug, PartialEq)]
pub struct IrPeakRow {
    /// Its time, ms re t = 0.
    pub t_ms: f64,
    /// Its level, dB re the peak ([`levels`]).
    pub level_db: f64,
    /// `1  12.34 ms  −6.0 dB`; `< −60.0 dB` at or under the level axis's lower edge.
    pub text: String,
    /// The box its mark is drawn in; `None` off the plot and at *traces only*.
    pub mark: Option<Rect>,
}

impl AsRef<str> for IrPeakRow {
    fn as_ref(&self) -> &str {
        &self.text
    }
}

/// What the IR scene draws the arrivals with.
pub(super) struct Marking<'a> {
    pub frame: &'a IrFrame,
    pub mode: IrMode,
    pub shown: Range,
    pub xm: &'a Mapping,
    pub ym: &'a Mapping,
    pub plot: Rect,
    pub floor: f64,
    pub marks: bool,
    pub color: Color,
}

/// Finds and marks the loudest [`TRACKED`] arrivals shown, each at the point of the curve
/// the view draws there (the linear view's signed sample, the dB views' level on the floor
/// where it is under it), ranked as the list ranks them.
pub(super) fn mark_arrivals(c: &mut Canvas, m: &Marking<'_>, theme: &Theme) -> Vec<IrPeakRow> {
    let e = extent(m.frame);
    let drawn = ir_values(m.frame, m.mode).unwrap_or_default();
    let mut found = arrivals(m.frame, m.mode, m.shown, PROMINENCE_DB);
    found.truncate(TRACKED);
    found
        .iter()
        .enumerate()
        .map(|(k, p)| {
            // On its own sample's point; the time listed is the one fitted between samples.
            let i = e.nearest(p.freq_hz);
            let y = i
                .and_then(|i| drawn.get(i).copied())
                .map(|v| match m.mode {
                    IrMode::Linear => v,
                    _ if v.is_nan() => m.floor,
                    _ => v.max(m.floor),
                })
                .unwrap_or(f64::NAN);
            let half = crate::peak_marks::BOX_HALF;
            let mark = crate::peak_marks::mark_rect(
                i.map_or(f32::NAN, |i| m.xm.to_px(e.time_of(i))),
                m.ym.to_px(y),
                half,
                m.plot,
                m.marks,
            );
            if let Some(r) = mark {
                crate::peak_marks::mark(c, r, k + 1, Extreme::Max, m.color, m.plot, theme);
            }
            IrPeakRow {
                t_ms: p.freq_hz,
                level_db: p.level,
                text: format!(
                    "{}  {}  {}",
                    k + 1,
                    format::ir_time(p.freq_hz, e.dt_ms),
                    match m.mode {
                        IrMode::Linear => format::ratio_readout(p.level),
                        _ => super::level_text(m.frame, m.mode, m.floor, p.level),
                    }
                ),
                mark,
            }
        })
        .collect()
}

/// The list as drawn: `max` and its [`TRACKED`] rows, a place without an arrival dim.
pub(super) fn list_text(rows: &[IrPeakRow]) -> String {
    crate::peak_marks::list_text::<IrPeakRow>(None, rows, None, None)
}

/// The cursor read against its mark on the IR.
#[derive(Clone, Debug, PartialEq)]
pub struct IrMark {
    /// The sample the mark reads, ms re t = 0.
    pub t_ms: f64,
    /// `mark 1.25 ms`, then `Δ +2.50 ms · +0.86 m @ 20 °C · −6.0 dB`: how much later the
    /// cursor is, the extra path that time is in air, and how much louder.
    pub lines: Vec<String>,
}

/// The cursor (`axes.cursor_ms`) read against its mark (`axes.cursor_mark_ms`) on `frame`,
/// each at its nearest sample, levels as [`levels`] reads them; `None` without both.
pub fn mark(frame: &IrFrame, mode: IrMode, axes: &IrAxes, temp_c: f64) -> Option<IrMark> {
    let (m, c) = axes.cursor_mark_ms.zip(axes.cursor_ms)?;
    let e = extent(frame);
    let (im, ic) = (e.nearest(m)?, e.nearest(c)?);
    let lv = levels(frame, mode).unwrap_or_default();
    let level = |i: usize| lv.get(i).copied().unwrap_or(f64::NAN);
    let (tm, tc) = (e.time_of(im), e.time_of(ic));
    let lines = vec![
        format!("mark {}", format::ir_time(tm, e.dt_ms)),
        format!(
            "Δ {} · {}",
            crate::readout::time_delta(tc - tm, e.dt_ms, temp_c),
            format::db_readout(level(ic) - level(im))
        ),
    ];
    Some(IrMark { t_ms: tm, lines })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::banner::Status;
    use crate::ir::IrCtx;
    use crate::ir::overlay::{IrCurve, ir_overlay_scene};
    use crate::primitives::Viewport;
    use crate::trace::TraceKey;
    use crate::view::{IrView, PlotChrome, Style, ViewState};
    use ac2_proto::frame::IrMeta;
    use ac2_proto::units::{Hz, MeasId, Seconds};

    /// 10 kHz, 41 samples from −0.5 ms: the direct sound (0.5 FS) at t = 0 and a
    /// reflection 12 dB under it (0.125 FS) at 2 ms, silence between.
    fn frame() -> IrFrame {
        let mut linear = vec![0.0f32; 41];
        linear[5] = 0.5;
        linear[25] = -0.125;
        IrFrame {
            meas: MeasId(1),
            meta: IrMeta {
                peak: ac2_traces::readings::ir_peak(&linear, None),
                sample_rate_hz: Hz(10_000.0),
                t0: Seconds(-0.0005),
                dt: Seconds(0.0001),
                inserted_delay: Seconds(0.01),
                stale: None,
            },
            linear,
            etc: None,
        }
    }

    const ALL: Range = Range::new(-0.5, 3.5);

    #[test]
    fn arrivals_are_the_direct_sound_and_its_reflection_loudest_first() {
        let a = arrivals(&frame(), IrMode::Linear, ALL, PROMINENCE_DB);
        assert_eq!(a.len(), 2);
        assert!(a[0].freq_hz.abs() < 1e-9 && a[0].level.abs() < 1e-9);
        assert!((a[1].freq_hz - 2.0).abs() < 1e-9);
        assert!((a[1].level + 12.04).abs() < 0.01);
        // Off screen it is no arrival of the view.
        let a = arrivals(&frame(), IrMode::Log, Range::new(1.0, 3.5), PROMINENCE_DB);
        assert_eq!(a.len(), 1);
    }

    /// [`frame`] with the direct sound's flanks: 0.25 FS 0.1 ms after it, 0.1 FS before
    /// and after those.
    fn flanked() -> IrFrame {
        let mut f = frame();
        f.linear[4] = 0.1;
        f.linear[6] = 0.25;
        f.linear[7] = 0.1;
        f
    }

    fn at(frame: &IrFrame, shown: Range) -> Vec<f64> {
        let mut t: Vec<f64> = arrivals(frame, IrMode::Log, shown, PROMINENCE_DB)
            .iter()
            .map(|p| (p.freq_hz * 10.0).round() / 10.0)
            .collect();
        t.sort_by(f64::total_cmp);
        t
    }

    /// The direct sound on the first or last shown sample, the response lower off view: an
    /// arrival. A view edge with the response still rising into it beyond: none there.
    #[test]
    fn an_arrival_on_a_view_edge_is_judged_on_the_sample_beyond() {
        let f = flanked();
        // Its first sample (t = 0) the direct sound, 0.1 FS at −0.1 ms off view.
        assert_eq!(at(&f, Range::new(-0.05, 3.5)), vec![0.0, 2.0]);
        // Its last sample the direct sound, 0.25 FS at 0.1 ms off view.
        assert_eq!(at(&f, Range::new(-0.5, 0.05)), vec![0.0]);
        // Starting on its falling flank (0.25 FS), the direct sound off view before it.
        assert_eq!(at(&f, Range::new(0.05, 3.5)), vec![2.0]);
        // Ending on its rising flank (0.1 FS), the direct sound off view after it.
        assert!(at(&f, Range::new(-0.5, -0.05)).is_empty());
    }

    /// The response's own first and last samples have nothing beyond them to beat.
    #[test]
    fn the_responses_own_ends_may_be_arrivals() {
        let mut f = frame();
        f.linear = vec![0.0; 41];
        f.linear[0] = 0.5;
        f.linear[1] = 0.1;
        f.linear[39] = 0.05;
        f.linear[40] = 0.25;
        assert_eq!(at(&f, ALL), vec![-0.5, 3.5]);
    }

    #[test]
    fn the_cursor_steps_from_arrival_to_arrival_in_time() {
        let f = frame();
        let j = |from, step| jump(&f, IrMode::Log, ALL, from, step, 3.0);
        assert_eq!(j(None, Step::Up), Some(0.0));
        assert_eq!(j(Some(0.0), Step::Up), Some(2.0));
        assert_eq!(j(Some(2.0), Step::Up), None);
        assert_eq!(j(Some(2.0), Step::Down), Some(0.0));
        // From before t = 0, the first arrival is still ahead.
        assert_eq!(j(Some(-0.3), Step::Up), Some(0.0));
        assert_eq!(
            none_text(Step::Up, 3.0),
            "no later peak in view stands out by 3 dB"
        );
    }

    #[test]
    fn the_mark_reads_time_path_and_level_to_the_cursor() {
        let axes = IrAxes {
            cursor_ms: Some(2.0),
            cursor_mark_ms: Some(0.0),
            ..IrAxes::default()
        };
        let m = mark(&frame(), IrMode::Linear, &axes, 20.0).expect("mark");
        assert_eq!(m.t_ms, 0.0);
        // 2 ms at 343.21 m/s: 0.69 m; 0.125 / 0.5: −12.04 dB.
        assert_eq!(
            m.lines,
            ["mark 0.0 ms", "Δ +2.0 ms · +0.69 m @ 20 °C · −12.0 dB"]
        );
        let none = IrAxes {
            cursor_mark_ms: None,
            ..axes
        };
        assert!(mark(&frame(), IrMode::Linear, &none, 20.0).is_none());
    }

    fn scene(tracks: bool, chrome: PlotChrome, axes: IrAxes) -> crate::ir::IrScene {
        scene_of(frame(), tracks, chrome, axes)
    }

    fn scene_of(f: IrFrame, tracks: bool, chrome: PlotChrome, axes: IrAxes) -> crate::ir::IrScene {
        let view = ViewState {
            ir: IrView {
                mode: IrMode::Log,
                axes,
            },
            ..ViewState::default()
        };
        let curve = IrCurve {
            key: TraceKey::Live(MeasId(1)),
            name: "Main".into(),
            tags: Vec::new(),
            frame: Some(&f),
            color: Color::WHITE,
            freshness: None,
            stale: None,
            clocks_lost: None,
            selected: false,
            tracks,
            without_latency: None,
        };
        ir_overlay_scene(
            &[curve],
            &IrCtx {
                status: &Status::default(),
                view: &view,
                axes: &view.ir.axes,
                style: Style {
                    chrome,
                    theme: &Theme::dark(),
                },
                size: Viewport::new(800.0, 300.0),
            },
            None,
        )
        .expect("scene")
    }

    #[test]
    fn each_arrivals_mark_stands_on_its_sample() {
        let s = scene_of(flanked(), true, PlotChrome::Full, IrAxes::default());
        let xm = s.x_axis.mapping;
        for (p, t) in s.peaks.iter().zip([0.0, 2.0]) {
            let m = p.mark.expect("marked");
            assert!((m.x + m.w / 2.0 - xm.to_px(t)).abs() < 1e-3, "{}", p.text);
        }
        // Fitted between samples, the time listed is not the sample's.
        assert!(s.peaks[0].t_ms > 0.01, "{}", s.peaks[0].t_ms);
    }

    #[test]
    fn tracking_marks_and_lists_arrivals_in_fixed_rows() {
        let s = scene(true, PlotChrome::Full, IrAxes::default());
        assert_eq!(s.peaks.len(), 2);
        assert!(s.peaks.iter().all(|p| p.mark.is_some()));
        let list = s.peaks_list.expect("list");
        let rows: Vec<&str> = list.lines().collect();
        // The heading and five places, whatever the IR holds.
        assert_eq!(rows.len(), 1 + TRACKED);
        assert_eq!(rows[0], "max");
        assert_eq!(rows[2], "2  2.0 ms  −12.0 dB");
        assert_eq!(rows[3], "3  —");
        assert!(s.peaks_box.is_some());
        // Not tracking: nothing marked or listed.
        let s = scene(false, PlotChrome::Full, IrAxes::default());
        assert!(s.peaks.is_empty() && s.peaks_list.is_none());
    }

    /// An arrival under the axis is drawn on its floor: its row gives no level there, as the
    /// cursor gives none.
    #[test]
    fn an_arrival_under_the_axis_floor_is_listed_as_under_it() {
        let axes = |lo| IrAxes {
            level_db: Range::new(lo, 5.0),
            ..IrAxes::default()
        };
        let row = |lo| {
            scene(true, PlotChrome::Full, axes(lo)).peaks[1]
                .text
                .clone()
        };
        assert_eq!(row(-10.0), "2  2.0 ms  < −10.0 dB");
        assert_eq!(row(-20.0), "2  2.0 ms  −12.0 dB");
    }

    #[test]
    fn traces_only_hides_marks_list_and_mark() {
        let axes = IrAxes {
            cursor_ms: Some(2.0),
            cursor_mark_ms: Some(0.0),
            ..IrAxes::default()
        };
        let s = scene(true, PlotChrome::Full, axes);
        assert!(s.mark_box.is_some() && s.mark.is_some());
        let s = scene(true, PlotChrome::Bare, axes);
        assert!(s.peaks.iter().all(|p| p.mark.is_none()));
        assert!(s.peaks_list.is_none() && s.mark.is_none() && s.mark_box.is_none());
    }
}
