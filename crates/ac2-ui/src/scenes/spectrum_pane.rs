//! The spectrum pane: its scale, its traces and banner, and the spectrograph under it.

use std::sync::Arc;

use ac2_client::TopicFrame;
use ac2_proto::FrameData;
use ac2_proto::frame::{OperandState, OperandStatus};
use ac2_proto::model::layout::EntryRef;
use ac2_proto::model::{LevelScale, Measurement, Operand, TraceKind};
use ac2_proto::topic::HoldKind;
use ac2_proto::units::MeasId;
use ac2_scene::banner::Status;
use ac2_scene::grid::{GridColumns, columns};
use ac2_scene::primitives::SkylineTier;
use ac2_scene::primitives::Viewport;
use ac2_scene::spectrograph::{
    SpectrographHistory, SpectrographInput, SpectrographScene, spectrograph_scene,
};
use ac2_scene::spectrograph_3d::{
    Mirror3dInput, Skyline, Spectrograph3dInput, Spectrograph3dScene, spectrograph_3d_scene,
};
use ac2_scene::spectrum::peaks::Marks;
use ac2_scene::spectrum::{Quantity, SpectrumScene, SpectrumTrace, spectrum_scene};
use ac2_scene::stale::Part;
use ac2_scene::theme::Theme;
use ac2_scene::time::Freshness;
use ac2_scene::trace::TraceKey;

use crate::state::{AppState, PaneId, PaneKind};

use super::{Now, band, frame, freshness, held, math_status, pane_order, shown_math, status};

/// The scale spectrum pane `pane` shows its curves in: dB SPL when every curve it draws
/// (its group's, live and stored, and those compared) is calibrated, else dBFS. Picks which
/// of the pane's two level ranges applies.
pub fn spectrum_scale(st: &AppState, pane: PaneId) -> LevelScale {
    let kind = PaneKind::Spectrum;
    let shown = st.pane_meas(pane);
    let mut scales = Vec::new();
    for m in st.measurements() {
        if !(st.live_on_pane(kind, m, shown) || st.live_compared_on(kind, m, pane)) {
            continue;
        }
        let Some(stream) = crate::state::spectrum_stream(m) else {
            continue;
        };
        match frame(st, m.id, stream).map(|tf| &tf.frame.data) {
            Some(FrameData::Spec(f)) => scales.push(f.meta.scale),
            Some(FrameData::Rta(f)) => scales.push(f.meta.scale),
            _ => {}
        }
    }
    for (t, _) in st.rig.traces.values() {
        if !(st.on_pane(kind, &t.meta, shown) || st.trace_compared_on(kind, &t.meta, pane)) {
            continue;
        }
        match t.meta.kind {
            TraceKind::Spectrum { scale, .. } | TraceKind::Rta { scale, .. } => scales.push(scale),
            _ => {}
        }
    }
    if !scales.is_empty() && scales.iter().all(|s| *s == LevelScale::DbSpl) {
        LevelScale::DbSpl
    } else {
        LevelScale::Dbfs
    }
}

/// The spectrum / RTA view.
pub fn spectrum(
    st: &AppState,
    pane: PaneId,
    theme: &Theme,
    size: Viewport,
    now: Now,
) -> SpectrumScene {
    with_spectrum(st, pane, theme, now, |traces, status, view| {
        spectrum_scene(traces, status, view, theme, size)
    })
}

/// Where the cursor jumps in spectrum pane `pane` ([`ac2_scene::spectrum::jump`]): along
/// the curve it draws as it draws it.
pub fn spectrum_jump(
    st: &AppState,
    pane: PaneId,
    shown: ac2_scene::axis::Range,
    kind: ac2_scene::cursor_jump::Landmark,
    step: ac2_scene::cursor_jump::Step,
) -> Option<f64> {
    let theme = st.scene_theme();
    with_spectrum(st, pane, &theme, crate::view::now(), |traces, _, view| {
        ac2_scene::spectrum::jump(traces, view, shown, kind, step)
    })
}

/// The spectrum pane with the spectrograph of the pane's measurement under it.
pub fn spectrograph(
    st: &AppState,
    pane: PaneId,
    theme: &Theme,
    size: Viewport,
    now: Now,
) -> SpectrographScene {
    let missing = st.spectrograph_missing(pane);
    let shown = st
        .pane_meas(pane)
        .filter(|_| missing.is_none())
        .and_then(|m| Some((m, crate::state::spectrum_stream(m)?)));
    let display = shown.map(|(m, _)| st.display_of(m)).unwrap_or_default();
    let empty = SpectrographHistory::new(display.spectrograph_span_s);
    let input = shown.map(|(m, stream)| {
        let history = st
            .rig
            .folded
            .spectrographs
            .get(&m.id)
            .filter(|h| h.span_s() == display.spectrograph_span_s)
            .unwrap_or(&empty);
        let scale = history.scale().unwrap_or_else(|| spectrum_scale(st, pane));
        SpectrographInput {
            key: TraceKey::Live(m.id),
            history,
            name: m.config.name.clone(),
            range: st.view_for(pane).spectrum.range(scale),
            offset_db: st.meas_offset(m.id),
            freshness: frame(st, m.id, stream).map(|tf| freshness(st, tf)),
            colours: display.spectrograph_colours,
            lead_slots: st.scroll_lead(pane, now.instant),
        }
    });
    with_spectrum(st, pane, theme, now, |traces, status, view| {
        let sg = input.as_ref().ok_or(missing.as_deref().unwrap_or_default());
        spectrograph_scene(traces, status, sg, view, theme, size)
    })
}

/// The skylines a pane's 3D spectrograph is made of, kept across frames so a new frame only
/// folds in: its measurement's, and the mirrored one's with whose history it is
/// ([`AppState::lake_mirror`]).
#[derive(Debug, Default)]
pub struct PaneSkylines {
    pub own: Skyline,
    pub mirror: Option<(MeasId, Skyline)>,
}

/// The spectrum pane's 3D spectrograph of its measurement, and below the floor the one
/// compared into it if any ([`AppState::lake_mirror`]): `skylines` (kept by the caller
/// across frames) are brought up to their histories first.
/// `tier` is how it is drawn and whether Settings forced it; `motion` how much its axis
/// decorations show and the audio time its time axis stands at
/// ([`AppState::scroll_axis_s`]; an export: 1 and `None`, the rows at their places).
#[allow(clippy::too_many_arguments)]
pub fn spectrograph_3d(
    st: &AppState,
    pane: PaneId,
    skylines: &mut PaneSkylines,
    tier: (SkylineTier, bool),
    (axes, axis_s): (f32, Option<f64>),
    theme: &Theme,
    size: Viewport,
    now: Now,
) -> Spectrograph3dScene {
    let missing = st.spectrograph_missing(pane);
    let shown = st
        .pane_meas(pane)
        .filter(|_| missing.is_none())
        .and_then(|m| Some((m, crate::state::spectrum_stream(m)?)));
    let display = shown.map(|(m, _)| st.display_of(m)).unwrap_or_default();
    let empty = SpectrographHistory::new(display.spectrograph_span_s);
    let view = st.view_for(pane);
    let history = shown
        .and_then(|(m, _)| st.rig.folded.spectrographs.get(&m.id))
        .filter(|h| h.span_s() == display.spectrograph_span_s)
        .unwrap_or(&empty);
    let freq = ac2_scene::axis::Range::new(view.freq.lo, view.freq.hi);
    let count = st.prefs.spike_count;
    skylines.own.update(history, freq, tier.0, count);
    // Another measurement's history is another skyline: a fold would keep the old one's
    // rows wherever the two agree on slots and revision.
    let lower = shown.and_then(|_| st.lake_mirror(pane));
    let lower = lower.and_then(|m| Some((m, st.rig.folded.spectrographs.get(&m.id)?)));
    match lower {
        Some((m, h)) => {
            if skylines.mirror.as_ref().is_none_or(|(id, _)| *id != m.id) {
                skylines.mirror = Some((m.id, Skyline::default()));
            }
            if let Some((_, sk)) = skylines.mirror.as_mut() {
                sk.update(h, freq, tier.0, count);
            }
        }
        None => skylines.mirror = None,
    }
    let skyline = &skylines.own;
    let mirror = lower
        .zip(skylines.mirror.as_ref())
        .map(|((m, h), (_, sk))| Mirror3dInput {
            key: TraceKey::Live(m.id),
            history: h,
            skyline: sk,
            name: m.config.name.clone(),
            offset_db: st.meas_offset(m.id),
        });
    let input = shown.map(|(m, stream)| {
        let scale = history.scale().unwrap_or_else(|| spectrum_scale(st, pane));
        Spectrograph3dInput {
            key: TraceKey::Live(m.id),
            history,
            skyline,
            name: m.config.name.clone(),
            range: view.spectrum.range(scale),
            offset_db: st.meas_offset(m.id),
            freshness: frame(st, m.id, stream).map(|tf| freshness(st, tf)),
            colours: display.spectrograph_colours,
            camera: st.drawn_camera(pane),
            tier: tier.0,
            tier_forced: tier.1,
            axes,
            axis_s,
            mirror,
        }
    });
    with_spectrum(st, pane, theme, now, |traces, status, view| {
        let sg = input.as_ref().ok_or(missing.as_deref().unwrap_or_default());
        spectrograph_3d_scene(traces, status, sg, view, theme, size)
    })
}

/// Calls `f` with the spectrum pane's traces, its banner status and the view on the level
/// range of the scale its curves are in. The pane draws its measurement's group — its live
/// curve, the math traces made on it, its shown stored spectra and band sets — and the
/// curves compared into that measurement (C), tagged so; never another measurement's
/// otherwise, nor an imported trace. Its own group comes first (live, then stored), then
/// the compared curves in compare order: the order they stack in, top first. Each draws
/// with its own measurement's style and peak hold (a stored one with its owner's).
pub(crate) fn with_spectrum<R>(
    st: &AppState,
    pane: PaneId,
    theme: &Theme,
    now: Now,
    f: impl FnOnce(&[SpectrumTrace<'_>], &Status, &ac2_scene::ViewState) -> R,
) -> R {
    let grids = st.rig.data.as_ref().map(|d| &d.grids);
    struct Col<'a> {
        meas: &'a Measurement,
        tf: &'a TopicFrame,
        cols: Arc<GridColumns>,
    }
    let colours = st.curve_colours(theme);
    let kind = PaneKind::Spectrum;
    let shown = st.pane_meas(pane);
    let min_max = st.pane_modes(pane).min_max;
    let mut cols = Vec::new();
    for (_, m) in pane_order(st, pane) {
        if !(st.live_on_pane(kind, m, shown) || st.live_compared_on(kind, m, pane)) {
            continue;
        }
        let Some(stream) = crate::state::spectrum_stream(m) else {
            continue;
        };
        let Some(tf) = frame(st, m.id, stream) else {
            continue;
        };
        let Some(g) = tf
            .frame
            .stamp
            .grid_id
            .and_then(|g| grids.and_then(|gs| gs.get(&g)))
        else {
            continue;
        };
        cols.push(Col {
            meas: m,
            tf,
            cols: columns(g),
        });
    }
    let notes: Vec<Option<String>> = cols
        .iter()
        .map(|c| {
            let applied = match &c.tf.frame.data {
                FrameData::Spec(f) => f.meta.mic_curve,
                FrameData::Rta(f) => f.meta.mic_curve,
                _ => false,
            };
            crate::state::meas_input(&c.meas.config.kind).and_then(|i| st.curve_note(i, applied))
        })
        .collect();
    // Where each live curve's glide to its newest frame has got to: fresh values only, so
    // nothing moves on screen that is not being measured.
    let drawn: Vec<Option<Vec<f32>>> = cols
        .iter()
        .map(|c| {
            if !st.prefs.spec_ease || !matches!(freshness(st, c.tf), Freshness::Fresh { .. }) {
                return None;
            }
            st.rig
                .folded
                .spec_glide
                .get(&c.tf.topic)?
                .drawn(&c.tf.frame, now.instant)
        })
        .collect();
    let marks = marks_shown(st, pane).map(|id| {
        // With no peak marked yet (a quiet input, a frame without them) the list still
        // shows, its rows empty: P on reads the same whatever the signal.
        let peaks = cols
            .iter()
            .find(|c| c.meas.id == id)
            .and_then(|c| match &c.tf.frame.data {
                FrameData::Spec(f) => Some(Marks::of(f.meta.peaks.as_deref()?, &f.level)),
                FrameData::Rta(f) => Some(Marks::of(f.meta.peaks.as_deref()?, &f.level)),
                _ => None,
            });
        (id, peaks.unwrap_or_default())
    });
    let mut traces = Vec::new();
    for ((c, note), drawn) in cols.iter().zip(&notes).zip(&drawn) {
        let name = c.meas.config.name.clone();
        let color = colours.meas(c.meas.id);
        let meta = ac2_scene::spectrum::LiveMeta {
            captured: c.tf.frame.stamp.capture_wall_ns,
            curve: note.as_deref(),
            freqs: &c.cols.freqs,
            edges: &c.cols.edges,
            name,
            color,
            freshness: freshness(st, c.tf),
        };
        let mut t = match &c.tf.frame.data {
            FrameData::Spec(f) => SpectrumTrace::spectrum(f, meta),
            FrameData::Rta(f) => SpectrumTrace::rta(f, meta),
            _ => continue,
        };
        t.drawn = drawn.as_deref();
        let display = st.display_of(c.meas);
        t.style = display.style;
        if display.peak.holds() {
            t.peak = held(st, c.meas, c.tf, HoldKind::Peak).map(|h| h.hi.as_slice());
        }
        if min_max {
            t.min_max = band(st, c.meas, c.tf);
        }
        t.tracked = marks
            .as_ref()
            .filter(|(id, _)| *id == c.meas.id)
            .map(|(_, m)| m.tracked());
        // Its own offset, compared into another measurement's pane too.
        t.offset_db = st.meas_offset(c.meas.id);
        // A math trace's caption is its expression and what it means.
        if let Some(m) = math_status(st, c.meas, &c.tf.frame.data) {
            t.caption = m.tag();
            t.stale = operands_stale(st, &c.tf.frame.data);
            t.clocks_lost = super::operands_clocks_lost(st, &c.tf.frame.data);
            // Operands of one weighting only: the result is in it too.
            if let FrameData::Rta(f) = &c.tf.frame.data {
                let w = ac2_scene::spectrum::rta_weighting(f.meta.weighting);
                t.weighting = m.has_value().then_some(w);
                if m.has_value() {
                    t.caption.push_str(&format!(" · {w}"));
                }
            }
        }
        if t.quantity.is_narrow() {
            t.bin_hz = c.cols.bin_hz;
        }
        t.compared = st.live_compared_on(kind, c.meas, pane);
        if t.compared {
            t.layer = st.compare_layer(pane, EntryRef::Live { meas: c.meas.id });
        }
        traces.push(t);
    }
    // Stored spectra / RTA bands, drawn under the live ones' axis rules.
    struct Stored<'a> {
        data: &'a ac2_proto::model::TraceData,
        scale: LevelScale,
        quantity: Quantity,
        grid: &'a ac2_proto::GridDef,
        cols: Arc<GridColumns>,
    }
    let stored: Vec<Stored<'_>> = st
        .rig
        .traces
        .values()
        .filter(|(t, _)| {
            st.on_pane(kind, &t.meta, shown) || st.trace_compared_on(kind, &t.meta, pane)
        })
        .filter_map(|(t, g)| {
            // A captured level difference stays one, imported again too.
            let difference = t.meta.level_difference();
            let (scale, q) = match t.meta.kind {
                TraceKind::Spectrum { scale, .. } if difference => (
                    scale,
                    Quantity::Difference(t.meta.edit.smoothing.map(|s| s.fraction)),
                ),
                TraceKind::Rta { scale, .. } if difference => (scale, Quantity::BandDifference),
                TraceKind::Spectrum { scale, level } => (
                    scale,
                    // Served smoothed at its setting (`ac2_traces::smooth`).
                    Quantity::narrow(
                        level,
                        t.meta.edit.smoothing.map(|s| s.fraction),
                        !captured_tones(&t.meta).is_empty(),
                    ),
                ),
                TraceKind::Rta { scale, .. } => (scale, Quantity::Band),
                _ => return None,
            };
            Some(Stored {
                data: t.as_ref(),
                scale,
                quantity: q,
                grid: g,
                cols: columns(g),
            })
        })
        .collect();
    for Stored {
        data,
        scale,
        quantity,
        grid,
        cols,
    } in &stored
    {
        let compared = st.trace_compared_on(kind, &data.meta, pane);
        traces.push(SpectrumTrace {
            mic_range: None,
            key: TraceKey::Stored(data.meta.id),
            name: data.meta.edit.name.clone(),
            color: colours.trace(data.meta.id),
            freqs: &cols.freqs,
            edges: &cols.edges,
            level: &data.mag_db,
            drawn: None,
            validity: None,
            peak: None,
            min_max: None,
            tracked: None,
            scale: *scale,
            quantity: *quantity,
            bin_hz: match quantity {
                Quantity::Band | Quantity::BandDifference => None,
                _ => cols.bin_hz,
            },
            caption: ac2_scene::spectrum::stored_caption(&data.meta, grid),
            weighting: match data.meta.kind {
                TraceKind::Rta { weighting, .. } => {
                    Some(ac2_scene::spectrum::rta_weighting(weighting))
                }
                _ => None,
            },
            freshness: None,
            stale: (data.meta.stale.as_deref())
                .map(ac2_scene::stale::stored)
                .unwrap_or_default(),
            clocks_lost: ac2_scene::cross_rig::clocks_lost_tag(&data.meta.clocks_lost),
            offset_db: data.meta.edit.offset.0,
            selected: st.rig.selected_trace == Some(data.meta.id),
            compared,
            bands: None,
            harmonics: None,
            captured_tones: captured_tones(&data.meta),
            no_tone: None,
            noise: None,
            style: st.trace_display(&data.meta).style,
            layer: if compared {
                st.compare_layer(
                    pane,
                    EntryRef::Trace {
                        trace: data.meta.id,
                    },
                )
            } else {
                0
            },
        });
    }
    // Stable: the own group keeps live before stored.
    traces.sort_by_key(|t| t.layer);
    let drawn_frames: Vec<&TopicFrame> = cols.iter().map(|c| c.tf).collect();
    let mut status = status(st, &drawn_frames, None, now);
    let frames: Vec<(MeasId, &TopicFrame)> = cols.iter().map(|c| (c.meas.id, c.tf)).collect();
    status.math = shown_math(st, shown, &frames);
    // Before its first frame the pane still names what it measures.
    if status.inputs.is_empty()
        && !st.stage_view()
        && let Some(m) = st.pane_meas(pane)
    {
        status.inputs = st.meas_inputs_text(m);
    }
    // The pane draws on the level range of the scale its curves are in.
    let mut view = st.view_for(pane);
    view.spectrum.level = view.spectrum.range(spectrum_scale(st, pane));
    f(&traces, &status, &view)
}

/// The measurement whose peaks spectrum pane `pane` marks: the one it shows, or without a
/// curve of that the first live one, while its mode (P) tracks. One curve's: five marks per
/// curve on several curves crowd the plot, and a list of fifteen rows is no longer read at a
/// glance.
pub(crate) fn marks_shown(st: &AppState, pane: PaneId) -> Option<MeasId> {
    let kind = PaneKind::Spectrum;
    let shown = st.pane_meas(pane);
    let grids = st.rig.data.as_ref().map(|d| &d.grids)?;
    let drawn: Vec<&Measurement> = pane_order(st, pane)
        .into_iter()
        .map(|(_, m)| m)
        .filter(|m| st.live_on_pane(kind, m, shown) || st.live_compared_on(kind, m, pane))
        .filter(|m| {
            crate::state::spectrum_stream(m)
                .and_then(|stream| frame(st, m.id, stream)?.frame.stamp.grid_id)
                .is_some_and(|g| grids.contains_key(&g))
        })
        .collect();
    let own = shown.and_then(|s| drawn.iter().find(|m| m.id == s.id));
    let m = own.or_else(|| drawn.first())?;
    st.rig.peak_of(m).tracks().then_some(m.id)
}

/// The tones a stored spectrum was captured with, kept out of its smoothing.
fn captured_tones(t: &ac2_proto::model::TraceMeta) -> &[ac2_proto::model::CapturedTone] {
    t.spectrum.as_ref().map_or(&[], |s| &s.tones)
}

/// The stale parts of the stored curves in a math's result: a level filtered by a response
/// that is old in part is old there too, as its capture then states.
fn operands_stale(st: &AppState, data: &FrameData) -> Vec<Part> {
    let math = match data {
        FrameData::Spec(f) => f.meta.math.as_deref(),
        FrameData::Rta(f) => f.meta.math.as_deref(),
        _ => None,
    };
    let of = |o: &OperandState| match o.operand {
        Operand::Trace { trace } if o.status == OperandStatus::Included => {
            (st.daemon()?.traces.iter()).find(|t| t.id == trace)
        }
        _ => None,
    };
    math.into_iter()
        .flat_map(|m| m.operands.iter().filter_map(of))
        .filter_map(|t| t.stale.as_deref())
        .flat_map(ac2_scene::stale::stored)
        .collect()
}
