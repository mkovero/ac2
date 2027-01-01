//! The cursor read against the drawn line, pixel by pixel across the plot and zoomed in:
//! transfer, spectrum, RTA and sweep. What the plate says is the height of the line where
//! the cursor's own line stands, read back through the axis.

use super::harness::R;
use super::truth_rig::{Rig, cable, now, number, pink};
use ac2_audio::fake::FakePath;
use ac2_proto::model::{
    BandFraction, EssSpec, LfHarmonics, MeasKind, Resolution, RtaConfig, SpecAveraging,
    SpectrumConfig, SpectrumStyle, SweepConfig,
};
use ac2_proto::units::{Dbfs, Hz, Seconds};
use ac2_scene::axis::Mapping;
use ac2_scene::distortion::order_color;
use ac2_scene::primitives::{Color, Rect, Scene, Viewport};
use ac2_scene::tf::TfPaneKind;
use ac2_scene::theme::Theme;
use ac2_scene::view::FreqRange;
use ac2_ui::scenes::SweepPane;
use ac2_ui::state::{PaneId, TransferView};
use std::time::Duration;

const SIZE: Viewport = Viewport::new(1600.0, 900.0);
/// Half a digit of a level written to 0.1 dB, and an f32 pixel's share.
const DB: f64 = 0.052;
/// The whole axis, two octaves, and the narrowest span but a little.
const ZOOMS: [(f64, f64); 3] = [(20.0, 20_000.0), (700.0, 2800.0), (950.0, 1080.0)];

/// A comb of 0.5 ms at 0.9 over the direct sound: a line with slopes all over the axis.
fn comb() -> FakePath {
    let mut fir = vec![0.0; 25];
    (fir[0], fir[24]) = (1.0, 0.9);
    FakePath {
        fir,
        ..FakePath::loopback(0, 1, 32)
    }
}

/// The frequencies under pixels all over the plot of `x`.
fn pixels(x: &Mapping) -> Vec<f64> {
    let (lo, hi) = (x.px_lo + 2.0, x.px_hi - 2.0);
    (0..60)
        .map(|k| (lo + (hi - lo) * k as f32 / 59.0).round())
        .map(|px| x.from_px(px))
        .collect()
}

/// Where the cursor's upright stands.
fn upright(s: &Scene) -> R<f32> {
    let stroke = Theme::dark().cursor;
    let lines = s.layers.iter().flat_map(|l| &l.polylines);
    lines
        .filter(|l| l.stroke == stroke && l.points.len() == 2)
        .find(|l| l.points[0][0] == l.points[1][0])
        .map(|l| l.points[0][0])
        .ok_or_else(|| "no cursor drawn".into())
}

/// The vertices of the longest curve in `plot` (of `color`, when given), as `(x, value)`.
fn vertices(s: &Scene, plot: Rect, y: &Mapping, color: Option<Color>) -> Vec<(f32, f64)> {
    let lines = s.layers.iter().flat_map(|l| &l.polylines);
    lines
        .filter(|l| l.clip == Some(plot) && l.points.len() > 2)
        .filter(|l| color.is_none_or(|c| l.stroke.color == c && l.stroke.dash.is_none()))
        .max_by_key(|l| l.points.len())
        .map(|l| {
            let ok = l
                .points
                .iter()
                .filter(|p| p[0].is_finite() && p[1].is_finite());
            ok.map(|p| (p[0], y.from_px(p[1]))).collect()
        })
        .unwrap_or_default()
}

/// The line's height at `x`, straight between its vertices.
fn between(v: &[(f32, f64)], x: f32) -> Option<f64> {
    v.windows(2).find(|w| w[0].0 <= x && x <= w[1].0).map(|w| {
        let t = f64::from((x - w[0].0) / (w[1].0 - w[0].0).max(1e-6));
        w[0].1 + t * (w[1].1 - w[0].1)
    })
}

/// How far readings were from the line, over one zoom.
#[derive(Default)]
struct Seen {
    read: usize,
    /// Farthest from the measured point nearest the cursor's upright, dB.
    point: f64,
    /// Farthest from the straight line between points at the upright, dB, and where.
    line: (f64, f64),
}

impl Seen {
    /// `read` at a cursor whose upright is at `x` in `plot`: the line's point there, and the
    /// height the line is drawn at.
    fn check(
        &mut self,
        what: &str,
        hz: f64,
        read: f64,
        v: &[(f32, f64)],
        (plot, x): (Rect, f32),
    ) -> R {
        let mut near: Vec<(f32, f64)> = v.to_vec();
        near.sort_by(|a, b| (a.0 - x).abs().total_cmp(&(b.0 - x).abs()));
        let first = near.first().ok_or_else(|| format!("{what}: no line"))?;
        let gap = (first.0 - x).abs();
        assert!(
            gap < 2.0,
            "{what}: upright {x}, the nearest point {first:?}"
        );
        // Under the upright, or as near as the nearest to a pixel's rounding.
        let off = near
            .iter()
            .take_while(|p| (p.0 - x).abs() <= (gap + 0.6).max(1.1))
            .map(|p| (p.1 - read).abs())
            .fold(f64::INFINITY, f64::min);
        assert!(
            off <= DB,
            "{what} at {hz:.2} Hz reads {read}, the line's point there {first:?}, cursor {x}"
        );
        self.read += 1;
        self.point = self.point.max(off);
        // The height of the line right where the upright crosses it; a point less than two
        // pixels outside the plot has its upright on the plot's edge.
        let l = match first.0 {
            p if p < plot.x || p > plot.x + plot.w => first.1,
            _ => between(v, x).ok_or_else(|| format!("{what}: no line at {x}"))?,
        };
        if (l - read).abs() > self.line.0 {
            self.line = ((l - read).abs(), hz);
        }
        assert!(
            (l - read).abs() <= DB,
            "{what} at {hz:.2} Hz reads {read}, the line at the upright ({x}) is at {l:.2}"
        );
        Ok(())
    }

    fn say(&self, what: &str, zoom: (f64, f64)) {
        eprintln!(
            "{what} {zoom:?}: {} read, off the point by {:.3} dB, off the line between points \
             by {:.2} dB at {:.1} Hz",
            self.read, self.point, self.line.0, self.line.1
        );
        assert!(self.read >= 30, "{what} {zoom:?}: only {} read", self.read);
    }
}

/// The farthest a cursor put at `hz` moves to a 48th-octave column, in 96ths: half a
/// column, and a whole one at the axis's edge, where the nearer one can lie outside.
fn most(x: &Mapping, hz: f64) -> f64 {
    let edge = (hz / x.range.lo).log2().min((x.range.hi / hz).log2());
    if edge * 96.0 < 1.0 { 2.01 } else { 1.01 }
}

fn zoom(rig: &mut Rig, (lo, hi): (f64, f64)) {
    rig.d.st.view.freq = FreqRange { lo, hi };
    rig.d.st.view.cursor_hz = Some((lo * hi).sqrt());
}

/// The spectrum pane's cursor at every pixel and zoom.
fn spectrum_reads_its_line(rig: &mut Rig, pane: PaneId, what: &str) -> R {
    let scene = |rig: &Rig| ac2_ui::scenes::spectrum(&rig.d.st, pane, &Theme::dark(), SIZE, now());
    for z in ZOOMS {
        zoom(rig, z);
        let mut seen = Seen::default();
        for hz in pixels(&scene(rig).x_axis.mapping) {
            rig.d.st.view.cursor_hz = Some(hz);
            let s = scene(rig);
            let c = s.cursor.as_ref().ok_or("no cursor")?;
            let Some(read) = c.rows.first().and_then(|r| number(&r.1)) else {
                continue;
            };
            let x = upright(&s.scene)?;
            let v = vertices(&s.scene, s.plot, &s.y_axis.mapping, None);
            seen.check(what, hz, read, &v, (s.plot, x))?;
        }
        seen.say(what, z);
    }
    Ok(())
}

#[test]
fn slow_the_cursor_reads_the_line_of_a_transfer_a_spectrum_and_an_rta() -> R {
    let mut rig = Rig::new(2, vec![cable(0, 1.0), comb()], 1e-5)?;
    let _lease = rig.cli.lease(pink())?;
    rig.wait(Duration::from_millis(500));
    let averaging = SpecAveraging::Fifo { frames: 8 };
    let tf = rig.transfer("Transfer", 1, 0)?;
    let tf = rig.show(tf);
    let mut config = SpectrumConfig::on_input(1);
    config.averaging = averaging;
    let spec = rig.measure("Spectrum", MeasKind::Spectrum { config }, true)?;
    let spec = rig.show(spec);
    let mut panes = Vec::new();
    for (name, style) in [
        ("RTA line", SpectrumStyle::Line),
        ("RTA bars", SpectrumStyle::Bars),
    ] {
        let mut config = RtaConfig::on_input(1, BandFraction::Third);
        config.averaging = averaging;
        config.display.style = style;
        let id = rig.measure(name, MeasKind::Rta { config }, true)?;
        panes.push((name, rig.show(id)));
    }
    rig.wait(Duration::from_millis(4000));

    spectrum_reads_its_line(&mut rig, spec, "spectrum")?;

    // The bars' tops, over the band under the cursor.
    for z in ZOOMS {
        for &(name, pane) in &panes {
            zoom(&mut rig, z);
            let scene =
                |rig: &Rig| ac2_ui::scenes::spectrum(&rig.d.st, pane, &Theme::dark(), SIZE, now());
            let mut seen = Seen::default();
            for hz in pixels(&scene(&rig).x_axis.mapping) {
                rig.d.st.view.cursor_hz = Some(hz);
                let s = scene(&rig);
                let c = s.cursor.as_ref().ok_or("no cursor")?;
                let Some(read) = c.rows.first().and_then(|r| number(&r.1)) else {
                    continue;
                };
                let x = upright(&s.scene)?;
                let y = &s.y_axis.mapping;
                if name == "RTA line" {
                    let v = vertices(&s.scene, s.plot, y, None);
                    seen.check(name, hz, read, &v, (s.plot, x))?;
                    continue;
                }
                let rects = s.scene.layers.iter().flat_map(|l| &l.rects).map(|r| r.rect);
                let tops: Vec<f64> = rects
                    .filter(|r| (r.y + r.h - y.px_lo).abs() < 0.5 && r.h < s.plot.h - 1.0)
                    .filter(|r| r.w > 5.0 && r.x - 1.5 <= x && x <= r.x + r.w + 1.5)
                    .map(|r| y.from_px(r.y))
                    .collect();
                // A band under the axis has no bar.
                assert!(
                    tops.iter().any(|t| (t - read).abs() <= DB)
                        || (read < y.range.lo && tops.is_empty()),
                    "{name} at {hz:.2} Hz reads {read}, the bars there {tops:?}"
                );
                seen.read += 1;
            }
            seen.say(name, z);
        }
    }

    rig.d
        .st
        .layout
        .view_mut(tf)
        .ok_or("no pane")?
        .modes
        .transfer = TransferView::Magnitude;
    let scene = |rig: &Rig| ac2_ui::scenes::transfer(&rig.d.st, tf, &Theme::dark(), SIZE, now());
    for z in ZOOMS {
        zoom(&mut rig, z);
        let mut seen = Seen::default();
        for hz in pixels(&scene(&rig).x_axis.mapping) {
            rig.d.st.view.cursor_hz = Some(hz);
            let s = scene(&rig);
            let c = s.cursor.as_ref().ok_or("no cursor")?;
            let Some(read) = c.rows.first().and_then(|r| number(&r.magnitude)) else {
                continue;
            };
            // It moves to the nearest measured column, half a 48th of an octave at most.
            let moved = (c.freq_hz / hz).log2().abs() * 96.0;
            // Lower down the measured columns are its bins, farther apart.
            assert!(
                moved <= most(&s.x_axis.mapping, hz) || hz < 250.0,
                "put at {hz}, reads {}",
                c.freq_hz
            );
            let x = upright(&s.scene)?;
            let own = s.x_axis.mapping.to_px(c.freq_hz);
            assert!((x - own).abs() < 2.0, "reads {own}, drawn at {x}");
            let pane = s.panes.iter().find(|p| p.kind == TfPaneKind::Magnitude);
            let pane = pane.ok_or("no magnitude")?;
            let v = vertices(&s.scene, pane.plot, &pane.y_axis.mapping, None);
            seen.check("transfer", hz, read, &v, (pane.plot, x))?;
        }
        seen.say("transfer", z);
    }
    Ok(())
}

#[test]
fn slow_the_cursor_reads_the_line_of_a_sweep() -> R {
    let path = FakePath {
        nonlinearity: vec![0.2],
        ..comb()
    };
    let mut rig = Rig::new(2, vec![cable(0, 1.0), path], 1e-6)?;
    let (pane, trace) = rig.sweep(SweepConfig {
        reference_input: 0,
        measurement_inputs: vec![1],
        crosstalk_inputs: vec![],
        outputs: vec![0],
        levels: vec![Dbfs(-20.0)],
        sweep: EssSpec::with_fades(Hz(20.0), Hz(20_000.0), Seconds(2.0)),
        repeats: 1,
        gate: None,
        tail: None,
        lf_harmonics: LfHarmonics::Standard,
        resolution: Resolution::FortyEighth,
    })?;
    let theme = Theme::dark();
    let scene = |rig: &Rig| match ac2_ui::scenes::sweep(&rig.d.st, pane, &theme, SIZE, now()) {
        SweepPane::Distortion(s) => Ok(*s),
        _ => Err("not the response view"),
    };
    let first = rig.d.st.curve_colours(&theme).trace(trace);
    for z in ZOOMS {
        for (name, color) in [("fund", first), ("H2", order_color(&theme, 2))] {
            zoom(&mut rig, z);
            let mut seen = Seen::default();
            for hz in pixels(&scene(&rig)?.x_axis.mapping) {
                rig.d.st.view.cursor_hz = Some(hz);
                let s = scene(&rig)?;
                let c = s.cursor.as_ref().ok_or("no cursor")?;
                let text = c.rows.iter().find(|r| r.0 == name).map(|r| &r.1);
                let text = text.ok_or("no row")?;
                // A bound is drawn as a line of its own.
                let Some(read) = number(text).filter(|_| !text.starts_with('<')) else {
                    continue;
                };
                let moved = (c.freq_hz / hz).log2().abs() * 96.0;
                assert!(
                    moved <= most(&s.x_axis.mapping, hz) || hz < 21.0,
                    "put at {hz}, reads {}",
                    c.freq_hz
                );
                let x = upright(&s.scene)?;
                let own = s.x_axis.mapping.to_px(c.freq_hz);
                assert!((x - own).abs() < 2.0, "reads {own}, drawn at {x}");
                let (plot, y) = if name == "fund" {
                    (s.fundamental, &s.y_fundamental.mapping)
                } else {
                    (s.plot, &s.y_axis.mapping)
                };
                let v = vertices(&s.scene, plot, y, Some(color));
                seen.check(name, hz, read, &v, (plot, x))?;
            }
            seen.say(name, z);
        }
    }
    Ok(())
}
