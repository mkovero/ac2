//! The IR pane: a transfer measurement's impulse response under its transfer stream's
//! banners, with the IRs of the stored traces its magnitude view draws.

use std::sync::Arc;

use ac2_client::TopicFrame;
use ac2_proto::FrameData;
use ac2_proto::frame::ProtectionFlags;
use ac2_proto::topic::Stream;
use ac2_scene::ir::IrScene;
use ac2_scene::ir::overlay::{IrCurve, ir_overlay_scene};
use ac2_scene::primitives::Viewport;
use ac2_scene::theme::Theme;
use ac2_scene::trace::TraceKey;

use super::{
    Now, delay_banner, eq_curve_tags, eq_prediction_note, frame, freshness, math_status,
    meas_color, operands_clocks_lost, pane_tf, status, status_no_frame,
};
use crate::state::{AppState, PaneId, PaneKind};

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
    let idle = || status_no_frame(st, pane, now);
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
                stale: f.as_ref().and_then(ac2_scene::ir::overlay::stored_age),
                clocks_lost: ac2_scene::cross_rig::clocks_lost_tag(&d.meta.clocks_lost),
                selected: st.rig.selected_trace == Some(d.meta.id),
                tracks,
                without_latency: None,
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
        return missing_scene(note, &idle(), &view, style, size);
    };
    let tf = frame(st, m.id, Stream::Tf);
    let ir = frame(st, m.id, Stream::Ir);
    let shown: Vec<&TopicFrame> = [tf, ir].into_iter().flatten().collect();
    let mut status = status(st, &shown, Some(m), now);
    status.no_delay_estimate = delay_banner(st, pane);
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
                stale: f.meta.stale.and_then(|age| {
                    let captured = ir.frame.stamp.capture_wall_ns;
                    ac2_scene::stale::Age::live(age, captured, freshness(st, ir))
                }),
                clocks_lost: tf.and_then(|tf| operands_clocks_lost(st, &tf.frame.data)),
                selected: false,
                tracks,
                without_latency: st.delay(m.id).and_then(|d| {
                    ac2_scene::readout::inserted_without_latency(d, f.meta.inserted_delay)
                }),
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
        .map(|(x, r, ours)| ac2_scene::cross_rig::DelayBetween::new(x, r, &ours));
    if let Some(s) = ir_overlay_scene(&curves, &ctx, between.as_ref()) {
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
        &view,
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
