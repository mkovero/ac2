//! Assembles `ac2-scene` inputs from the mirrored state, the latest frames and the
//! operator's display choices, and calls the builders. Bookkeeping only: which frames go to
//! which pane, names, colours, freshness. Every displayed number is made by `ac2-scene`.

use std::sync::Arc;
use std::time::Instant;

use ac2_client::TopicFrame;
use ac2_proto::FrameData;
use ac2_proto::frame::ProtectionFlags;
use ac2_proto::model::{MeasKind, Measurement, PhaseBasis};
use ac2_proto::topic::{Stream, Topic};
use ac2_proto::units::{MeasId, WallNs};
use ac2_scene::banner::{Status, no_delay_estimate};
use ac2_scene::distortion::{DistortionScene, SweepView, distortion_scene, sweep_ir_scene};
use ac2_scene::grid::{GridColumns, columns};
use ac2_scene::ir::IrScene;
use ac2_scene::ir::overlay::{IrCurve, ir_overlay_scene};
use ac2_scene::math::MathStatus;
use ac2_scene::primitives::Viewport;
use ac2_scene::tf::{TfScene, transfer_scene};
use ac2_scene::theme::Theme;
use ac2_scene::time::{ClockOffset, Freshness};
use ac2_scene::trace::{TfTrace, TimeBase, TraceKey};

use crate::state::{AppState, PaneId, PaneKind};

mod alignment;
mod dynamics;
mod programme;
mod sim;
mod spectrum_pane;
mod spl_meters;
mod walk;
pub use alignment::{alignment, is_alignment, pane_alignment};
pub use dynamics::dynamics;
pub use programme::programme;
#[cfg(test)]
pub(crate) use spectrum_pane::with_spectrum;
pub use spectrum_pane::{
    PaneSkylines, spectrograph, spectrograph_3d, spectrum, spectrum_jump, spectrum_scale,
};
pub use spl_meters::{
    LocalZone, SplPaneScene, StripPlace, band_leq, has_band_meter, leq, leq_keyed, leq_meter,
    meter_leq, refresh_spl_scales, spl, spl_pane, spl_placeholder,
};
pub use walk::{walk, walk_controls};

/// Inputs that come from the clock, passed in so the assembly stays testable.
#[derive(Clone, Copy, Debug)]
pub struct Now {
    pub instant: Instant,
    pub wall: WallNs,
}

/// The frame of `meas`'s `stream`, if received.
pub fn frame(st: &AppState, meas: MeasId, stream: Stream) -> Option<&TopicFrame> {
    st.rig
        .data
        .as_ref()?
        .latest
        .get(&Topic::Data { meas, stream })
}

/// The newest frame of each of measurement `meas`'s `n` analysis stages held
/// (`bins/<meas>/<stage>`), beside its `tf`: what its curve draws where a stage's bins are
/// finer than its grid ([`ac2_scene::tf::bins`]).
pub fn stage_frames(
    st: &AppState,
    meas: MeasId,
    n: usize,
) -> Vec<Option<ac2_scene::tf::bins::StageFrame<'_>>> {
    let latest = st.rig.data.as_ref().map(|d| &d.latest);
    (0..n)
        .map(|b| {
            let stage = u8::try_from(b).ok()?;
            let f = latest?.get(&Topic::Bins { meas, stage })?;
            match &f.frame.data {
                FrameData::Bins(frame) => Some(ac2_scene::tf::bins::StageFrame {
                    stamp: &f.frame.stamp,
                    frame,
                }),
                _ => None,
            }
        })
        .collect()
}

/// Freshness of a received frame: its age, or STALE when the client says so (no new frame
/// within the stream's threshold — 3 s for the once-a-second Leq and band streams, 1 s
/// otherwise — or the daemon not responding), or stopped when its measurement no longer runs (no frame is due).
pub fn freshness(st: &AppState, tf: &TopicFrame) -> Freshness {
    let since = tf.since_new.as_secs_f64();
    let age = tf.age.unwrap_or(since);
    if stopped(st, tf) {
        return Freshness::Stopped {
            age_s: age.max(since),
        };
    }
    // Late because the audio stopped: the AUDIO STOPPED banner explains it.
    if tf.stale && st.daemon().is_some_and(|s| s.stream.stopped.is_some()) {
        return Freshness::AudioStopped {
            age_s: age.max(since),
        };
    }
    // The client's flag already applies each stream's own threshold (a once-a-second frame
    // is 3 s, the rest 1 s); judging the age again here with the general 1 s would dim a Leq
    // view for a moment whenever a frame arrived a little after its second.
    if tf.stale {
        Freshness::Stale {
            age_s: age.max(since),
        }
    } else {
        Freshness::Fresh { age_s: age }
    }
}

/// The frame's measurement is listed and not running: its last frame is its final result.
/// Read as this app has the measurement, as the pane drawing the frame does: a stop the
/// daemon has answered is committed before the mirror catches up with it.
fn stopped(st: &AppState, tf: &TopicFrame) -> bool {
    let Topic::Data { meas, .. } = tf.topic else {
        return false;
    };
    st.meas(meas).is_some_and(|m| !m.running)
}

/// Banner inputs for a pane showing `shown` frames.
pub fn status(
    st: &AppState,
    shown: &[&TopicFrame],
    tf_meas: Option<&Measurement>,
    now: Now,
) -> Status {
    let daemon_silence_s = st
        .rig
        .mirror
        .as_ref()
        .and_then(|m| m.last_ka)
        .map_or(0.0, |t| {
            now.instant.saturating_duration_since(t).as_secs_f64()
        });
    // A stopped measurement raises no fault: nothing is due from it, and its last frame's
    // protection flags describe a signal that is no longer measured.
    let live: Vec<&TopicFrame> = shown.iter().copied().filter(|f| !stopped(st, f)).collect();
    let protection = live.iter().fold(ProtectionFlags::NONE, |a, f| {
        a.with(f.frame.stamp.protection)
    });
    // The newest frame and its own stream's threshold: a once-a-second band or Leq frame is
    // not late at 1.5 s, and judging it on the general 1 s would flash STALE between frames.
    let newest = live
        .iter()
        .map(|f| {
            let after = ac2_client::data::stale_after(&f.topic).as_secs_f64();
            (freshness(st, f).age_s(), after)
        })
        .min_by(|a, b| a.0.total_cmp(&b.0));
    let frame_age_s = newest.map(|n| n.0);
    // Each measurement the pane shows, once, in the order shown.
    let mut inputs: Vec<String> = Vec::new();
    let metas = shown
        .iter()
        .filter_map(|f| match f.topic {
            Topic::Data { meas, .. } => st.meas(meas),
            _ => None,
        })
        .chain(tf_meas);
    for m in metas {
        let t = st.meas_inputs_text(m);
        if !t.is_empty() && !inputs.contains(&t) {
            inputs.push(t);
        }
    }
    Status {
        // The stage view (full screen, one pane) is read from across a room: the curves
        // and their numbers, no wiring.
        inputs: if st.stage_view() {
            String::new()
        } else {
            inputs.join("; ")
        },
        daemon_silence_s,
        protection,
        frame_age_s,
        stale_after_s: newest.map(|n| n.1),
        timing: st.rig.mirror.as_ref().and_then(|m| m.timing),
        clock_drift_ppm: st
            .daemon()
            .and_then(|d| d.timing.drift)
            .filter(|d| d.warning)
            .map(|d| d.ppm),
        audio_stopped: audio_stopped(st, now.wall),
        no_delay_estimate: tf_meas
            .and_then(|m| no_delay_estimate(m, st.rig.delay(m.id), st.rig.delay_finding(m.id))),
        math: None,
        log_not_saved: log_not_saved(st, now.wall),
        file_damaged: st
            .daemon()
            .and_then(|d| ac2_scene::autosave::damage_text(&d.rig.damaged_files)),
        drive: st.drive(),
        advice: None,
        between_rigs: tf_meas
            .and_then(|m| {
                let (x, r, ours) = st.cross_rig(m.id)?;
                Some(ac2_scene::cross_rig::pane_banners(
                    &m.config.name,
                    x,
                    r,
                    &ours,
                    &st.find_delay_key(),
                ))
            })
            .unwrap_or_default(),
    }
}

/// The LOG NOT SAVED banner's text while the daemon cannot write an SPL meter's log.
pub fn log_not_saved(
    st: &AppState,
    client_now: WallNs,
) -> Option<ac2_scene::autosave::LogFailureText> {
    let d = st.daemon()?;
    ac2_scene::autosave::log_failure_text(
        &d.autosave.log_failures,
        |m| {
            d.measurements
                .iter()
                .find(|x| x.id == m)
                .map(|x| x.config.name.clone())
        },
        client_now,
        clock_offset(st),
    )
}

/// The daemon's offset estimate as the scene takes it.
fn clock_offset(st: &AppState) -> ClockOffset {
    ClockOffset(
        st.rig
            .mirror
            .as_ref()
            .and_then(|v| v.clock_offset_ns)
            .map_or(0, |o| {
                o.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64
            }),
    )
}

/// What the AUDIO STOPPED banner and the top bar say while the open stream's audio is
/// stopped and the daemon reopens it; `None` while it runs.
pub fn audio_stopped(
    st: &AppState,
    client_now: WallNs,
) -> Option<ac2_scene::audio::AudioStoppedText> {
    let stopped = st.daemon()?.stream.stopped.as_ref()?;
    Some(ac2_scene::audio::audio_stopped_text(
        stopped,
        daemon_wall(st, client_now),
        |t| st.local_zone.offset_s(t),
    ))
}

/// `client_now` on the daemon's clock.
pub fn daemon_wall(st: &AppState, client_now: WallNs) -> WallNs {
    let t = ac2_scene::time::daemon_now(client_now, clock_offset(st));
    WallNs(t.clamp(0, i128::from(u64::MAX)) as u64)
}

/// What a math trace's frame combined, operands named as the lists name them; `None`
/// for any other frame.
/// A prediction's legend tag: what its curve already contains of the set
/// (`assumes none of it in`, `change since rev 4`, `EQ 1 in · no change`).
fn eq_prediction_note(st: &AppState, m: &Measurement) -> Option<String> {
    let MeasKind::Math { config } = &m.config.kind else {
        return None;
    };
    let (meas, set, curve) = ac2_scene::eq::prediction(&config.expr)?;
    let set = st.meas(meas)?.eq.iter().find(|s| s.id == set)?;
    let basis = ac2_scene::eq::curve_basis(set, curve, |id| {
        st.rig.traces.get(&id).map(|(t, _)| &t.meta)
    });
    Some(ac2_scene::eq::basis_tag(&set.body.name, basis))
}

/// An EQ set's filter curve's tags (`bypassed`, `in console (rev 4)`); `None` for any other
/// trace.
fn eq_curve_tags(st: &AppState, meta: &ac2_proto::model::TraceMeta) -> Option<String> {
    let ac2_proto::model::TraceSource::Eq { meas, set, .. } = meta.source else {
        return None;
    };
    let set = st.meas(meas)?.eq.iter().find(|s| s.id == set)?;
    let tags = ac2_scene::eq::set_tags(set);
    (!tags.is_empty()).then(|| tags.join(" · "))
}

fn math_status(st: &AppState, m: &Measurement, frame: &FrameData) -> Option<MathStatus> {
    let MeasKind::Math { config } = &m.config.kind else {
        return None;
    };
    let state = match frame {
        FrameData::Tf(f) => f.meta.math.as_deref(),
        FrameData::Spec(f) => f.meta.math.as_deref(),
        FrameData::Rta(f) => f.meta.math.as_deref(),
        _ => None,
    }?;
    Some(
        MathStatus::new(config, state, |o| st.operand_name(o))
            .with_arrival(
                config,
                state,
                |o| st.operand_delay(o),
                st.view.temperature_c,
            )
            .with_unsettled(st.unsettled_operands(&config.expr.operands())),
    )
}

/// The banner status of the math trace `focus` shows, unless it is stopped (its last
/// frame is history).
fn shown_math(
    st: &AppState,
    focus: Option<&Measurement>,
    frames: &[(MeasId, &TopicFrame)],
) -> Option<(String, MathStatus)> {
    let m = focus?;
    let (_, f) = frames
        .iter()
        .find(|(id, f)| *id == m.id && !stopped(st, f))?;
    Some((m.config.name.clone(), math_status(st, m, &f.frame.data)?))
}

/// The TF measurement the IR keys and the delay banner follow: the one the transfer pane
/// worked in last shows; while that is a sweep (its runs drawn, no live curve), the live
/// one another transfer pane shows.
pub fn focus_tf(st: &AppState) -> Option<&Measurement> {
    let live = |m: &&Measurement| m.config.kind.publishes_tf();
    st.shown_of_kind(PaneKind::Transfer)
        .filter(live)
        .or_else(|| {
            st.layout
                .panes()
                .into_iter()
                .filter(|id| st.layout.kind(*id) == PaneKind::Transfer)
                .find_map(|id| st.pane_meas(id).filter(live))
        })
}

/// The measurement with a live transfer curve transfer pane `pane` shows (`None` while it
/// shows a sweep's runs).
fn pane_tf(st: &AppState, pane: PaneId) -> Option<&Measurement> {
    st.pane_meas(pane).filter(|m| m.config.kind.publishes_tf())
}

/// The colour of measurement `id`'s live curve (or math result) in every pane: its colour
/// family's ([`ac2_scene::families`]), so it keeps its colour whichever measurement a pane
/// leads with.
pub fn meas_color(st: &AppState, theme: &Theme, id: MeasId) -> ac2_scene::primitives::Color {
    st.curve_colours(theme).meas(id)
}

/// Measurements in list order with the one pane `p` shows first (its legend row and
/// caption lead).
fn pane_order(st: &AppState, p: PaneId) -> Vec<(usize, &Measurement)> {
    let shown = st.pane_meas(p).map(|m| m.id);
    let mut v: Vec<(usize, &Measurement)> = st.measurements().into_iter().enumerate().collect();
    v.sort_by_key(|(_, m)| Some(m.id) != shown);
    v
}

struct LiveTf<'a> {
    meas: &'a Measurement,
    tf: &'a TopicFrame,
    cols: Arc<GridColumns>,
}

/// The transfer view: the group of the measurement the pane shows — its live curve, the
/// math traces made on it, its shown stored traces — and the curves compared (C), tagged
/// so. Other groups wait until theirs is the pane's measurement; Imported until moved under
/// a measurement.
pub fn transfer(st: &AppState, pane: PaneId, theme: &Theme, size: Viewport, now: Now) -> TfScene {
    with_transfer(st, pane, theme, |traces, live| {
        let shown: Vec<&TopicFrame> = live.iter().map(|l| l.tf).collect();
        let focus = pane_tf(st, pane);
        let mut status = status(st, &shown, focus, now);
        // The shown math trace's operands.
        let frames: Vec<(MeasId, &TopicFrame)> = live.iter().map(|l| (l.meas.id, l.tf)).collect();
        status.math = shown_math(st, focus, &frames);
        // Headroom advice is about the measurement the pane shows, from live levels; a stored
        // stored trace or math trace has no stimulus to change.
        status.advice = focus
            .filter(|m| matches!(m.config.kind, MeasKind::Transfer { .. }))
            .and_then(|m| st.advice_of(m.id));
        // Under the stack's top pane, which says it for the column. Faults (clipping,
        // STALE, audio stopped) stay in every pane: each must be seen wherever one looks.
        if st.stacked_under(pane) {
            status.no_delay_estimate = None;
            status.advice = None;
        }
        transfer_scene(
            traces,
            &st.rig.folded.tf_display,
            &status,
            &st.view_for(pane),
            theme,
            size,
        )
    })
}

/// Where the cursor jumps in transfer pane `pane` ([`ac2_scene::tf::jump`]): along the
/// curve it draws as it draws it.
pub fn transfer_jump(
    st: &AppState,
    pane: PaneId,
    shown: ac2_scene::axis::Range,
    kind: ac2_scene::cursor_jump::Landmark,
    step: ac2_scene::cursor_jump::Step,
) -> Option<f64> {
    let theme = st.scene_theme();
    with_transfer(st, pane, &theme, |traces, _| {
        ac2_scene::tf::jump(
            traces,
            &st.rig.folded.tf_display,
            &st.view_for(pane),
            st.plot_px.get(&pane).copied().unwrap_or(0.0),
            shown,
            kind,
            step,
        )
    })
}

/// Calls `f` with the transfer pane's curves in legend order and the live frames they
/// come from.
fn with_transfer<R>(
    st: &AppState,
    pane: PaneId,
    theme: &Theme,
    f: impl FnOnce(&[TfTrace<'_>], &[LiveTf<'_>]) -> R,
) -> R {
    let grids = st.rig.data.as_ref().map(|d| &d.grids);
    let colours = st.curve_colours(theme);
    let pane_shows = st.pane_meas(pane);
    let mut live = Vec::new();
    for (_, m) in pane_order(st, pane) {
        // The pane's group (its measurement and the math traces made on it), and what is
        // compared. A hidden measurement keeps its colour: showing it again brings back the
        // same curve.
        if !(st.live_on_pane(PaneKind::Transfer, m, pane_shows)
            || st.live_compared_on(PaneKind::Transfer, m, pane))
        {
            continue;
        }
        let Some(tf) = frame(st, m.id, Stream::Tf) else {
            continue;
        };
        let Some(grid) = tf
            .frame
            .stamp
            .grid_id
            .and_then(|g| grids.and_then(|gs| gs.get(&g)))
        else {
            continue;
        };
        live.push(LiveTf {
            meas: m,
            tf,
            cols: columns(grid),
        });
    }
    let mut stored: Vec<(&Arc<ac2_proto::model::TraceData>, Arc<GridColumns>)> = st
        .rig
        .traces
        .values()
        .filter(|(t, _)| {
            st.on_pane(PaneKind::Transfer, &t.meta, pane_shows)
                || st.trace_compared_on(PaneKind::Transfer, &t.meta, pane)
        })
        .map(|(t, g)| (t, columns(g)))
        .collect();
    stored.sort_by_key(|(t, _)| (t.meta.edit.order, t.meta.id));

    // The legend groups a measurement's curves: its live curve, its stored traces, the
    // math traces made on it, group by group in the tree's order.
    let ms = st.measurements();
    // The group of the measurement the pane shows leads, as its curve does.
    let groups = ac2_scene::meas_list::group_order(&ms);
    let lead = pane_tf(st, pane).map(|m| match &m.config.kind {
        ac2_proto::model::MeasKind::Math { config } => config.owner,
        _ => ac2_proto::model::TraceOwner::Meas { meas: m.id },
    });
    let rank = |g: ac2_proto::model::TraceOwner| {
        if Some(g) == lead {
            0
        } else {
            1 + groups.iter().position(|x| *x == g).unwrap_or(groups.len())
        }
    };
    // The pane's measurement's mode (P) says whether the pane tracks peaks and dips, on
    // the curve it follows.
    let tracks = pane_tf(st, pane).is_some_and(|m| st.rig.peak_of(m).tracks());
    let min_max = st.pane_modes(pane).min_max;
    let mut ranks: Vec<usize> = Vec::new();
    let mut traces: Vec<TfTrace<'_>> = Vec::new();
    for l in &live {
        ranks.push(rank(match &l.meas.config.kind {
            ac2_proto::model::MeasKind::Math { config } => config.owner,
            _ => ac2_proto::model::TraceOwner::Meas { meas: l.meas.id },
        }));
        let FrameData::Tf(f) = &l.tf.frame.data else {
            continue;
        };
        let mut t = TfTrace::live(
            f,
            &l.tf.frame.stamp,
            &l.cols.freqs,
            l.meas.config.name.clone(),
            colours.meas(l.meas.id),
            freshness(st, l.tf),
        );
        t.offset_db = st.meas_offset(l.meas.id);
        t.polarity = l.meas.polarity;
        t.blank_below = st.rig.blank_below(l.meas.id);
        t.note = eq_prediction_note(st, l.meas)
            .or_else(|| math_status(st, l.meas, &l.tf.frame.data).map(|a| a.tag()));
        t.compared = st.live_compared_on(PaneKind::Transfer, l.meas, pane);
        t.tracks = tracks;
        if st.rig.peak_of(l.meas).holds() {
            t.hold = st.rig.folded.peaks.get(&l.meas.id).map(|p| p.2.values());
        }
        if min_max {
            t.min_max = st.rig.folded.min_max.get(&l.meas.id).map(|m| &m.band);
        }
        if let Some(layout) = f.meta.bins.as_deref() {
            t.bins = Some(ac2_scene::tf::bins::BinSource {
                layout,
                tf_meta: &f.meta,
                tf_stamp: &l.tf.frame.stamp,
                stages: stage_frames(st, l.meas.id, layout.stages.len()),
                running: l.meas.running,
                holds: st.rig.peak_of(l.meas).holds(),
            });
        }
        if let Some((x, r, ours)) = st.cross_rig(l.meas.id) {
            t.faint_phase = ac2_scene::cross_rig::faint_phase(x).is_some();
            t.delay_between = Some((ours, ac2_scene::between_rigs::name_of(r, x.rig)));
        }
        // A ratio or cascade of operands without a shared time base has each operand's
        // own alignment in its phase, not a time base of this stream.
        if f.meta
            .math
            .as_ref()
            .is_some_and(|m| m.phase == PhaseBasis::OwnAlignments)
        {
            t.time_base = TimeBase::Independent;
        }
        traces.push(t);
    }
    // A stored curve keeps no mask of its own: the pane's measurement's blanks it, as a
    // capture is compared against what the pane shows.
    let stored_mask = pane_tf(st, pane).and_then(|m| st.rig.blank_below(m.id));
    for (data, cols) in &stored {
        ranks.push(rank(ac2_scene::meas_list::group_of(&data.meta, &ms)));
        let mut t = TfTrace::stored(data, &cols.freqs, colours.trace(data.meta.id));
        t.blank_below = stored_mask;
        t.selected = st.rig.selected_trace == Some(data.meta.id);
        t.tracks = tracks;
        if let Some(tags) = eq_curve_tags(st, &data.meta) {
            t.note = Some(tags);
        }
        t.compared = st.trace_compared_on(PaneKind::Transfer, &data.meta, pane);
        // A capture from an earlier epoch is not in this epoch's time base (decision 8a).
        if let (Some(epoch), Some(cur)) = (
            data.meta.source.shared_epoch(),
            st.rig.mirror.as_ref().and_then(|m| m.stream_epoch),
        ) && epoch != cur
        {
            t.time_base = TimeBase::Independent;
        }
        traces.push(t);
    }
    let mut order: Vec<usize> = (0..traces.len()).collect();
    order.sort_by_key(|i| (ranks.get(*i).copied().unwrap_or(usize::MAX), *i));
    let mut slots: Vec<Option<TfTrace<'_>>> = traces.into_iter().map(Some).collect();
    let traces: Vec<TfTrace<'_>> = order.iter().filter_map(|i| slots[*i].take()).collect();
    f(&traces, &live)
}

/// The IR of the transfer measurement pane `pane` shows, under the banners of its transfer
/// stream (protection flags, audio stopped, daemon silence), tagged as its transfer curve
/// is: a stopped measurement keeps its last IR, tagged `stopped`, as its response is kept.
/// Over it, the IR of every stored trace the pane's magnitude view draws, in the same order
/// and colours, with a legend of them (a trace without an IR listed `no IR`); the cursor
/// reads the selected curve, else the first. With no IR at all, an empty plot that says why.
pub fn ir(
    st: &AppState,
    pane: PaneId,
    keymap: &crate::keys::Keymap,
    theme: &Theme,
    size: Viewport,
    now: Now,
) -> IrScene {
    use ac2_scene::ir::{IrMissing, missing_scene, missing_text};
    let view = st.view_for(pane);
    let style = ac2_scene::view::Style {
        chrome: view.chrome,
        theme,
    };
    // A stored trace is no live stream: none of the measurement's banners apply to it.
    let idle = || status(st, &[], None, now);
    let stored = stored_irs(st, pane);
    // The pane's measurement's mode (P) says whether its arrivals are marked, on whichever
    // curve the view leads with, as the magnitude view tracks its followed curve.
    let tracks = st
        .pane_meas(pane)
        .is_some_and(|m| st.rig.peak_of(m).tracks());
    let stored_curves = |theme: &Theme| -> Vec<IrCurve<'_>> {
        let colours = st.curve_colours(theme);
        stored
            .iter()
            .map(|(d, f)| IrCurve {
                key: TraceKey::Stored(d.meta.id),
                name: d.meta.edit.name.clone(),
                // As the magnitude view's row: compared first, then what the trace is.
                tags: st
                    .trace_compared_on(PaneKind::Transfer, &d.meta, pane)
                    .then(|| ac2_scene::trace::COMPARED.to_owned())
                    .into_iter()
                    .chain(eq_curve_tags(st, &d.meta))
                    .collect(),
                frame: f.as_ref(),
                color: colours.trace(d.meta.id),
                freshness: None,
                selected: st.rig.selected_trace == Some(d.meta.id),
                tracks,
            })
            .collect()
    };
    let Some(m) = st.pane_meas(pane) else {
        if let Some(s) = ir_overlay_scene(
            &stored_curves(theme),
            &ac2_scene::ir::IrCtx {
                status: &idle(),
                view: &view,
                axes: &view.ir.axes,
                style,
                size,
            },
            None,
        ) {
            return s;
        }
        // The pane's hint box, when one is up in its centre, already says what to do; and
        // without a daemon there is nothing to make a measurement on (the plot stays
        // empty, as the magnitude view's does).
        let said = !st.connected()
            || st
                .empty_hint(pane, keymap)
                .is_some_and(|h| h.place == crate::state::HintPlace::Centre);
        let note = if said {
            String::new()
        } else {
            ac2_scene::missing::missing_text(
                "",
                ac2_scene::missing::Missing::NoMeasurement { kind: "transfer" },
                &keymap.reach(crate::keys::CommandId::NewMeasurement),
            )
        };
        return missing_scene(note, &idle(), &view.ir.axes, style, size);
    };
    let tf = frame(st, m.id, Stream::Tf);
    let ir = frame(st, m.id, Stream::Ir);
    let shown: Vec<&TopicFrame> = [tf, ir].into_iter().flatten().collect();
    let status = status(st, &shown, Some(m), now);
    // A stopped measurement's last IR is its final result, as its last response is: it
    // stays drawn, and its freshness tags it stopped.
    let live = ir
        .filter(|_| !st.meas_hidden(m))
        .and_then(|ir| match &ir.frame.data {
            FrameData::Ir(f) => Some(IrCurve {
                key: TraceKey::Live(m.id),
                name: m.config.name.clone(),
                tags: eq_prediction_note(st, m)
                    .or_else(|| {
                        tf.and_then(|tf| math_status(st, m, &tf.frame.data))
                            .map(|a| a.tag())
                    })
                    .into_iter()
                    .collect(),
                frame: Some(f),
                color: meas_color(st, theme, m.id),
                freshness: Some(freshness(st, ir)),
                selected: false,
                tracks,
            }),
            _ => None,
        });
    let has_live = live.is_some();
    let curves: Vec<IrCurve<'_>> = live.into_iter().chain(stored_curves(theme)).collect();
    // The measurement's banners say what its live curve is; a view of stored IRs alone
    // has none.
    let shown_status = if has_live { status.clone() } else { idle() };
    let ctx = ac2_scene::ir::IrCtx {
        status: &shown_status,
        view: &view,
        axes: &view.ir.axes,
        style,
        size,
    };
    let between = st
        .cross_rig(m.id)
        .filter(|_| has_live)
        .map(|(x, r, ours)| (ours, ac2_scene::between_rigs::name_of(r, x.rig)));
    if let Some(s) = ir_overlay_scene(
        &curves,
        &ctx,
        between.as_ref().map(|(a, b)| (a.as_str(), b.as_str())),
    ) {
        return s;
    }
    let hidden = st.meas_hidden(m);
    let why = if hidden {
        IrMissing::Hidden
    } else if !m.running {
        IrMissing::Stopped
    } else if status.audio_stopped.is_some() {
        IrMissing::AudioStopped
    } else if status.protection.contains(ProtectionFlags::NO_REFERENCE) {
        IrMissing::NoReference(status.drive.clone())
    } else if status.protection.contains(ProtectionFlags::NO_SIGNAL) {
        IrMissing::NoSignal
    } else {
        IrMissing::NotYet
    };
    let (command, scope) = if hidden {
        (
            crate::keys::CommandId::ToggleSelected,
            crate::keys::Scope::Global,
        )
    } else {
        (crate::keys::CommandId::StartStop, crate::keys::Scope::Ir)
    };
    let start = keymap
        .first_chord(command, scope)
        .map_or_else(|| "the palette".to_owned(), |c| c.label());
    missing_scene(
        missing_text(&m.config.name, why, &start),
        &status,
        &view.ir.axes,
        style,
        size,
    )
}

/// The stored traces the transfer pane `pane`'s magnitude view draws, in its legend's order
/// (the lead's group first, then group by group in the tree's order; within a group by
/// order), each with its IR as a frame when it was captured with one.
pub(crate) fn stored_irs(
    st: &AppState,
    pane: PaneId,
) -> Vec<(
    &Arc<ac2_proto::model::TraceData>,
    Option<ac2_proto::frame::IrFrame>,
)> {
    let shows = st.pane_meas(pane);
    let ms = st.measurements();
    let groups = ac2_scene::meas_list::group_order(&ms);
    let lead = pane_tf(st, pane).map(|m| match &m.config.kind {
        ac2_proto::model::MeasKind::Math { config } => config.owner,
        _ => ac2_proto::model::TraceOwner::Meas { meas: m.id },
    });
    let rank = |g: ac2_proto::model::TraceOwner| {
        if Some(g) == lead {
            0
        } else {
            1 + groups.iter().position(|x| *x == g).unwrap_or(groups.len())
        }
    };
    let mut v: Vec<_> = st
        .rig
        .traces
        .values()
        .map(|(t, _)| t)
        .filter(|t| {
            st.on_pane(PaneKind::Transfer, &t.meta, shows)
                || st.trace_compared_on(PaneKind::Transfer, &t.meta, pane)
        })
        .collect();
    v.sort_by_key(|t| {
        (
            rank(ac2_scene::meas_list::group_of(&t.meta, &ms)),
            t.meta.edit.order,
            t.meta.id,
        )
    });
    v.into_iter()
        .map(|t| (t, ac2_scene::ir::stored_frame(t)))
        .collect()
}

/// What the sweep pane draws.
#[derive(Debug)]
pub enum SweepPane {
    Distortion(Box<DistortionScene>),
    Ir(Box<IrScene>),
    Room(Box<ac2_scene::room::RoomScene>),
}

impl SweepPane {
    pub fn scene(self) -> ac2_scene::Scene {
        match self {
            SweepPane::Distortion(s) => s.scene,
            SweepPane::Ir(s) => s.scene,
            SweepPane::Room(s) => s.scene,
        }
    }

    /// The frequency axis, for navigation (the IR view has a time axis).
    pub fn x_axis(&self) -> Option<ac2_scene::axis::Mapping> {
        match self {
            SweepPane::Distortion(s) => Some(s.x_axis.mapping),
            SweepPane::Ir(_) | SweepPane::Room(_) => None,
        }
    }

    /// The distortion axis, for zooming about the pointer: linear in dB, or the percent
    /// of the fundamental on a log scale over the same ratios.
    pub fn y_level(&self) -> Option<ac2_scene::axis::Mapping> {
        match self {
            SweepPane::Distortion(s) => Some(s.y_axis.mapping),
            _ => None,
        }
    }

    /// The plates the operator moves, the legend's among them, and where each shown legend
    /// row is (the response view's; the other views have none).
    pub fn plates(
        &self,
    ) -> (
        Vec<ac2_scene::plate::PlateBox>,
        Option<ac2_scene::legend::LegendBox>,
        Vec<ac2_scene::legend::LegendHit>,
    ) {
        match self {
            SweepPane::Distortion(s) => (s.plates(), s.legend_box.clone(), s.legend_hits.clone()),
            SweepPane::Ir(s) => (s.plates(), None, Vec::new()),
            SweepPane::Room(_) => Default::default(),
        }
    }

    /// The IR view's time and value axes, for navigation.
    pub fn ir_axes(&self) -> Option<(ac2_scene::axis::Mapping, ac2_scene::axis::Mapping)> {
        match self {
            SweepPane::Ir(s) => Some((s.x_axis.mapping, s.y_axis.mapping)),
            _ => None,
        }
    }
}

/// The sweep pane: the distortion, impulse response or room parameters of the run of its
/// sweep measurement it shows ([`AppState::pane_sweep`]); the distortion view draws the
/// runs compared (C) over it. Never another measurement's run otherwise.
pub fn sweep(st: &AppState, pane: PaneId, theme: &Theme, size: Viewport, now: Now) -> SweepPane {
    let status = status(st, &[], None, now);
    let shown = st.pane_sweep(pane);
    let pv = st.view_for(pane);
    if st.pane_modes(pane).sweep == ac2_scene::view::SweepMode::Room {
        use ac2_scene::room::RoomShown;
        let walk = st.pane_walk_room(pane);
        let (room, name) = match walk {
            Some(w) => (w.room.as_ref().map(RoomShown::Walk), Some(w.name.as_str())),
            None => (
                shown
                    .and_then(|(d, _)| d.sweep.as_ref()?.room.as_ref())
                    .map(RoomShown::Run),
                shown.map(|(d, _)| d.meta.edit.name.as_str()),
            ),
        };
        let simulated = pv
            .sim_shown()
            .then(|| sim::room(st, walk, shown.map(|(d, _)| &d.meta)))
            .flatten();
        return SweepPane::Room(Box::new(ac2_scene::room::room_scene_with_sim(
            room,
            name,
            simulated,
            &st.new_sweep_key(),
            &status,
            theme,
            size,
        )));
    }
    if st.pane_modes(pane).sweep.ir().is_some()
        && let Some((d, _)) = shown
    {
        let color = st.curve_colours(theme).trace(d.meta.id);
        if let Some(mut s) = sweep_ir_scene(d, color, &status, &pv, theme, size) {
            if pv.sim_shown() {
                sim::reflections(st, &d.meta, &mut s, theme);
            }
            return SweepPane::Ir(Box::new(s));
        }
    }
    let freqs = shown.map(|(_, g)| g.centres()).unwrap_or_default();
    let colours = st.curve_colours(theme);
    let selected = |d: &ac2_proto::model::TraceData| st.rig.selected_trace == Some(d.meta.id);
    let view = shown.map(|(d, _)| SweepView {
        data: d,
        freqs: &freqs,
        color: colours.trace(d.meta.id),
        selected: selected(d),
    });
    let others = st.compared_sweeps(pane);
    let other_freqs: Vec<Vec<f64>> = others.iter().map(|(_, g)| g.centres()).collect();
    let compared: Vec<SweepView<'_>> = others
        .iter()
        .zip(&other_freqs)
        .map(|((d, _), freqs)| SweepView {
            data: d,
            freqs,
            color: colours.trace(d.meta.id),
            selected: selected(d),
        })
        .collect();
    // The pane's own sweep and the keys that play a run of it; with no sweep measurement
    // on it, what the room view says there.
    let missing = match st.pane_meas(pane) {
        Some(m) => {
            let arm = crate::keys::RESERVED
                .iter()
                .find(|(_, c)| *c == crate::keys::CommandId::StimulusArm)
                .map_or_else(|| "the palette".to_owned(), |(chord, _)| chord.label());
            ac2_scene::missing::missing_text(
                &m.config.name,
                ac2_scene::missing::Missing::NoRun,
                &arm,
            )
        }
        None => ac2_scene::room::no_sweep_results(&st.new_sweep_key()),
    };
    SweepPane::Distortion(Box::new(distortion_scene(
        view, &compared, &missing, &status, &pv, theme, size,
    )))
}

/// Where the cursor jumps in sweep pane `pane` ([`ac2_scene::distortion::jump`]): along
/// the fundamental of the run it draws.
pub fn sweep_jump(
    st: &AppState,
    pane: PaneId,
    shown: ac2_scene::axis::Range,
    kind: ac2_scene::cursor_jump::Landmark,
    step: ac2_scene::cursor_jump::Step,
) -> Option<f64> {
    let (d, g) = st.pane_sweep(pane)?;
    let freqs = g.centres();
    let t = SweepView {
        data: d,
        freqs: &freqs,
        color: ac2_scene::Color::TRANSPARENT,
        selected: false,
    };
    ac2_scene::distortion::jump(&t, &st.view_for(pane), shown, kind, step)
}
