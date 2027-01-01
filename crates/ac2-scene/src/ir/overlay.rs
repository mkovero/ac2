//! The transfer pane's IR views over several curves: the live IR of the pane's measurement
//! and the IR of every stored trace the pane shows, each in its own colour, with a legend
//! of the same rows and order as the magnitude view's. A shown trace captured without an
//! IR keeps its row, tagged `no IR`, so nothing the magnitude view lists goes missing here
//! unsaid. Every curve is on the lead curve's time axis (ms re the lead's inserted delay,
//! whatever its sample rate): another curve inserted later is drawn that much later, and
//! its row says by how much (`Δt +0.50 ms`). In dB, every curve is re the lead's peak.

use ac2_proto::frame::IrFrame;

use ac2_proto::model::StaleAge;

use super::{Extra, IrCtx, IrScene, draw};
use crate::primitives::Color;
use crate::stale::Age;
use crate::tf::LegendEntry;
use crate::time::Freshness;
use crate::trace::TraceKey;

/// The tag of a shown curve that has no impulse response to draw.
pub const NO_IR: &str = "no IR";

/// One curve of the view: a live measurement's (`Live`) or a stored trace's.
#[derive(Clone, Debug)]
pub struct IrCurve<'a> {
    pub key: TraceKey,
    pub name: String,
    /// Tags before the freshness one (`cmp` for a curve compared into the pane).
    pub tags: Vec<String>,
    /// The impulse response; `None` for a trace captured without one.
    pub frame: Option<&'a IrFrame>,
    pub color: Color,
    /// A live curve's: its tag (`stopped`, `STALE 3.2 s`) and whether it is dimmed.
    pub freshness: Option<Freshness>,
    /// Its average is from before a pause of the signal: how old. One state for the whole
    /// impulse response, which has one average of its own.
    pub stale: Option<Age>,
    /// The rigs whose clocks did not hold through a recording it comes from, as a tag
    /// ([`crate::cross_rig::clocks_lost_tag`]).
    pub clocks_lost: Option<String>,
    pub selected: bool,
    /// Its measurement's peak mode tracks (P): as the lead, its arrivals are marked.
    pub tracks: bool,
    /// Its inserted delay without the stated device latency, said beside time zero while it
    /// leads ([`crate::readout::inserted_without_latency`]).
    pub without_latency: Option<String>,
}

/// The age of a stored trace's impulse response ([`super::stored_frame`]) at its capture,
/// when it was stale then.
pub fn stored_age(f: &IrFrame) -> Option<Age> {
    match f.meta.stale? {
        StaleAge::AtCapture { age } => Some(Age::AtCapture(age.0)),
        StaleAge::Since { .. } => None,
    }
}

impl IrCurve<'_> {
    fn state(&self) -> impl Iterator<Item = String> + use<> {
        let late = self.freshness.and_then(|f| f.tag());
        let old = self.stale.map(Age::tag);
        late.into_iter().chain(self.clocks_lost.clone()).chain(old)
    }

    fn dim(&self) -> bool {
        self.stale.is_some() || self.freshness.is_some_and(|f| f.is_stale())
    }

    /// Its legend row; `lead_delay`: the lead curve's inserted delay, against which a
    /// later or earlier time base is said as the magnitude view says one (`Δt +0.50 ms`).
    fn entry(&self, lead_delay: Option<f64>) -> LegendEntry {
        let mut tags = self.tags.clone();
        match (self.frame, lead_delay) {
            (None, _) => tags.push(NO_IR.to_owned()),
            (Some(f), Some(lead)) => {
                let d = f.meta.inserted_delay.0 - lead;
                // Below a tenth of a sample at 192 kHz, the same time base.
                if d.abs() > 5e-7 {
                    tags.push(format!("Δt {}", crate::tf::signed_ms(d)));
                }
            }
            (Some(_), None) => {}
        }
        tags.extend(self.state());
        let mut text = self.name.clone();
        for t in &tags {
            text.push_str(" · ");
            text.push_str(t);
        }
        LegendEntry {
            key: self.key,
            name: self.name.clone(),
            tags,
            text,
            stale: self.frame.is_none() || self.dim(),
            selected: self.selected,
        }
    }
}

/// The IR view of `curves`, in legend order. The lead, whose IR the cursor reads and whose
/// inserted delay is time zero, is the selected curve with an IR, else the first with one.
/// `None` when no curve has an IR. One curve alone draws without a legend, as before.
pub fn ir_overlay_scene(
    curves: &[IrCurve<'_>],
    ctx: &IrCtx,
    between: Option<&crate::cross_rig::DelayBetween>,
) -> Option<IrScene> {
    let lead = curves
        .iter()
        .position(|c| c.selected && c.frame.is_some())
        .or_else(|| curves.iter().position(|c| c.frame.is_some()))?;
    let l = &curves[lead];
    let frame = l.frame?;
    let tag = match l.key {
        TraceKey::Stored(_) => Some(l.name.clone()),
        TraceKey::Live(_) => None,
    };
    let said: Vec<String> = tag.into_iter().chain(l.state()).collect();
    let tag = (!said.is_empty()).then(|| said.join(" · "));
    let mut extra = if curves.len() > 1 {
        Extra {
            origin: None,
            lines: curves
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != lead)
                .filter_map(|(_, c)| Some((c.frame?, c.color, c.dim())))
                .collect(),
            legend: curves
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    let lead_delay = (i != lead).then_some(frame.meta.inserted_delay.0);
                    (c.entry(lead_delay), c.color)
                })
                .collect(),
            tracks: false,
            without_latency: None,
        }
    } else {
        Extra::default()
    };
    extra.tracks = l.tracks;
    extra.without_latency = l.without_latency.clone();
    Some(draw(frame, l.color, l.dim(), tag, ctx, between, &extra))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::banner::Status;
    use crate::ir::{ir_values_re, peak_ref};
    use crate::primitives::{Color, Viewport};
    use crate::theme::Theme;
    use crate::view::{IrAxes, IrMode, IrView, PlotChrome, Style, ViewState};
    use ac2_proto::frame::IrMeta;
    use ac2_proto::units::{Hz, MeasId, Seconds, TraceId};

    const RED: Color = Color::rgb(1.0, 0.0, 0.0);
    const BLUE: Color = Color::rgb(0.0, 0.0, 1.0);
    const GREEN: Color = Color::rgb(0.0, 1.0, 0.0);

    /// An impulse of `peak` at t = 0 between −0.5 and +1.5 ms at `rate`.
    fn frame(rate: f64, peak: f32) -> IrFrame {
        frame_at(rate, peak, 0.01)
    }

    /// [`frame`] with `delay` s inserted.
    fn frame_at(rate: f64, peak: f32, delay: f64) -> IrFrame {
        let dt = 1.0 / rate;
        let n = (0.002 / dt).round() as usize + 1;
        let at = (0.0005 / dt).round() as usize;
        let mut linear = vec![0.0f32; n];
        linear[at] = peak;
        IrFrame {
            meas: MeasId(1),
            meta: IrMeta {
                peak: ac2_traces::readings::ir_peak(&linear, None),
                sample_rate_hz: Hz(rate),
                t0: Seconds(-(at as f64) * dt),
                dt: Seconds(dt),
                inserted_delay: Seconds(delay),
                stale: None,
            },
            linear,
            etc: None,
        }
    }

    fn scene(curves: &[IrCurve<'_>], cursor_ms: Option<f64>) -> Option<IrScene> {
        scene_in(curves, cursor_ms, IrMode::Linear)
    }

    fn scene_in(curves: &[IrCurve<'_>], cursor_ms: Option<f64>, mode: IrMode) -> Option<IrScene> {
        let view = ViewState {
            ir: IrView {
                mode,
                ..IrView::default()
            },
            ..ViewState::default()
        };
        let axes = IrAxes {
            cursor_ms,
            ..IrAxes::default()
        };
        ir_overlay_scene(
            curves,
            &IrCtx {
                status: &Status::default(),
                view: &view,
                axes: &axes,
                style: Style {
                    chrome: PlotChrome::Full,
                    theme: &Theme::dark(),
                },
                size: Viewport::new(800.0, 300.0),
            },
            None,
        )
    }

    fn curve<'a>(key: TraceKey, name: &str, f: Option<&'a IrFrame>, color: Color) -> IrCurve<'a> {
        IrCurve {
            key,
            name: name.into(),
            tags: Vec::new(),
            frame: f,
            color,
            freshness: None,
            stale: None,
            clocks_lost: None,
            selected: false,
            tracks: false,
            without_latency: None,
        }
    }

    /// An average from before a pause: its row says how old and its line is dimmed, live or
    /// as captured.
    #[test]
    fn a_stale_impulse_response_is_dimmed_with_its_age() {
        let f = frame(48_000.0, 0.5);
        let mut live = curve(TraceKey::Live(MeasId(1)), "TF 1", Some(&f), RED);
        live.freshness = Some(Freshness::Fresh { age_s: 0.1 });
        live.stale = Some(Age::Now(12.2));
        let mut kept = curve(TraceKey::Stored(TraceId(4)), "TF 1 S1", Some(&f), BLUE);
        kept.stale = Some(Age::AtCapture(6.0));
        let s = scene(&[live, kept], None).expect("drawn");
        let texts: Vec<&str> = s.legend.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(
            texts,
            ["TF 1 · STALE 12 s", "TF 1 S1 · stale 6.0 s at capture"]
        );
        assert!(s.legend.iter().all(|e| e.stale));
        let dim = Theme::dark().stale_alpha;
        for l in &s.scene.layers[1].polylines {
            assert!((l.stroke.color.a - dim).abs() < 1e-6, "{:?}", l.stroke);
        }
    }

    /// The live curve stopped, a capture of it at another rate and one captured without an
    /// IR: three lines' worth of rows, in order, the last tagged and dimmed; two lines
    /// under the lead's, each in its colour, on one time axis.
    #[test]
    fn stored_irs_draw_over_the_live_one_with_a_legend() {
        let live = frame(48_000.0, 0.5);
        let kept = frame(96_000.0, 0.25);
        let mut l = curve(TraceKey::Live(MeasId(1)), "TF 1", Some(&live), RED);
        l.freshness = Some(Freshness::Stopped { age_s: 3.0 });
        let mut s1 = curve(TraceKey::Stored(TraceId(4)), "TF 1 S1", Some(&kept), BLUE);
        s1.tags = vec![crate::trace::COMPARED.to_owned()];
        let none = curve(TraceKey::Stored(TraceId(5)), "old", None, GREEN);
        let s = scene(&[l, s1, none], None).expect("drawn");

        let texts: Vec<&str> = s.legend.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(texts, ["TF 1 · stopped", "TF 1 S1 · cmp", "old · no IR"]);
        assert!(s.legend[2].stale && !s.legend[1].stale);
        assert!(s.legend_box.is_some());
        assert_eq!(s.legend_hits.len(), 3);

        let lines = &s.scene.layers[1].polylines;
        let colors: Vec<Color> = lines.iter().map(|p| p.stroke.color).collect();
        assert!(colors.contains(&RED) && colors.contains(&BLUE));
        assert!(!colors.contains(&GREEN));
        // Both impulses at t = 0 land on the same pixel column whatever their rate.
        let peak_x = |c: Color| {
            let p = lines.iter().find(|p| p.stroke.color == c).expect("present");
            let top = p
                .points
                .iter()
                .min_by(|a, b| a[1].total_cmp(&b[1]))
                .expect("present");
            top[0]
        };
        assert!((peak_x(RED) - peak_x(BLUE)).abs() < 0.5);
    }

    /// Two time bases: a capture at 12.50 ms drawn with the live IR at 13.00 ms (another
    /// rate) peaks 0.5 ms before it, and its row says so; dB are re the lead's peak.
    #[test]
    fn another_inserted_delay_keeps_its_arrival_difference() {
        let live = frame_at(48_000.0, 0.5, 0.013);
        let kept = frame_at(96_000.0, 0.25, 0.0125);
        let l = curve(TraceKey::Live(MeasId(1)), "TF 1", Some(&live), RED);
        let s1 = curve(TraceKey::Stored(TraceId(4)), "TF 1 S1", Some(&kept), BLUE);
        let s = scene(&[l, s1], None).expect("drawn");
        let texts: Vec<&str> = s.legend.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(texts, ["TF 1", "TF 1 S1 · Δt −0.50 ms"]);
        let lines = &s.scene.layers[1].polylines;
        let peak_x = |c: Color| {
            let p = lines.iter().find(|p| p.stroke.color == c).expect("present");
            p.points
                .iter()
                .min_by(|a, b| a[1].total_cmp(&b[1]))
                .expect("present")[0]
        };
        let px_per_ms = (s.x_axis.mapping.to_px(1.0) - s.x_axis.mapping.to_px(0.0)) as f64;
        let gap_ms = f64::from(peak_x(RED) - peak_x(BLUE)) / px_per_ms;
        assert!((gap_ms - 0.5).abs() < 0.03, "{gap_ms}");

        // The log view: the capture's peak is 6 dB under the live one's.
        let v = ir_values_re(&kept, IrMode::Log, peak_ref(&live, IrMode::Log)).expect("values");
        let top = v.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        assert!((top + 6.02).abs() < 0.01, "{top}");
    }

    /// A curve louder than the lead is never clipped: in dB the top rises to fit it (by
    /// whole steps of the default headroom), and the automatic amplitude fits it too.
    #[test]
    fn a_louder_curve_raises_the_top() {
        let live = frame_at(48_000.0, 0.25, 0.013);
        let loud = frame_at(96_000.0, 0.5, 0.0125);
        let l = curve(TraceKey::Live(MeasId(1)), "TF 1", Some(&live), RED);
        let s1 = curve(TraceKey::Stored(TraceId(4)), "TF 1 S1", Some(&loud), BLUE);
        let s = scene(&[l.clone(), s1.clone()], None).expect("drawn");
        assert!(
            s.y_axis.mapping.range.hi >= 0.55,
            "{:?}",
            s.y_axis.mapping.range
        );
        let s = scene_in(&[l, s1], None, IrMode::Log).expect("drawn");
        // +6.02 dB and the 3 dB over it, up to the next 3 dB step.
        assert_eq!(s.y_axis.mapping.range.hi, 12.0);
        // A range the operator chose stands, louder curve or not.
        let chosen = IrAxes {
            level_db: crate::axis::Range::new(-40.0, 0.0),
            ..IrAxes::default()
        };
        let r = crate::ir::drawn_y_range(&live, [&loud], IrMode::Log, &chosen);
        assert_eq!(r, crate::axis::Range::new(-40.0, 0.0));
        let chosen = IrAxes {
            amplitude: Some(crate::axis::Range::new(-0.1, 0.1)),
            ..IrAxes::default()
        };
        let r = crate::ir::drawn_y_range(&live, [&loud], IrMode::Linear, &chosen);
        assert_eq!(r, crate::axis::Range::new(-0.1, 0.1));
    }

    /// The cursor reads the selected curve; time zero and the tag are that curve's.
    #[test]
    fn the_cursor_reads_the_selected_curve() {
        let live = frame(48_000.0, 0.5);
        let kept = frame(48_000.0, 0.25);
        let l = curve(TraceKey::Live(MeasId(1)), "TF 1", Some(&live), RED);
        let mut s1 = curve(TraceKey::Stored(TraceId(4)), "TF 1 S1", Some(&kept), BLUE);
        let first = scene(&[l.clone(), s1.clone()], Some(0.0)).expect("present");
        assert_eq!(first.cursor.expect("present").value, "+0.500 FS");
        s1.selected = true;
        let sel = scene(&[l, s1], Some(0.0)).expect("present");
        assert_eq!(sel.cursor.expect("present").value, "+0.250 FS");
        assert_eq!(sel.tag.as_deref(), Some("TF 1 S1"));
        assert!(sel.legend[1].selected);
    }

    /// One curve draws as it always has, without a legend; no IR at all draws nothing.
    #[test]
    fn one_curve_has_no_legend_and_none_without_an_ir() {
        let live = frame(48_000.0, 0.5);
        let one = scene(
            &[curve(TraceKey::Live(MeasId(1)), "TF 1", Some(&live), RED)],
            None,
        )
        .expect("present");
        assert!(one.legend.is_empty() && one.legend_box.is_none());
        assert!(
            scene(
                &[curve(TraceKey::Stored(TraceId(5)), "old", None, GREEN)],
                None
            )
            .is_none()
        );
    }
}
