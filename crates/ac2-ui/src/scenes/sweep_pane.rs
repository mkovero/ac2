//! The sweep pane: a sweep measurement's distortion, IR or room view, and the cursor's jumps
//! along it.

use ac2_proto::model::Operand;
use ac2_scene::distortion::{
    DistortionScene, SweepView, distortion_scene, level_steps_scene, sweep_ir_scene,
};
use ac2_scene::ir::IrScene;
use ac2_scene::primitives::Viewport;
use ac2_scene::theme::Theme;

use super::{Now, sim, status_no_frame};
use crate::state::{AppState, PaneId};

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
    let status = status_no_frame(st, pane, now);
    if st.pane_steps_meas(pane).is_some() {
        return steps(st, pane, &status, theme, size);
    }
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
        let traces = match walk {
            Some(w) => w.captured_traces(),
            None => shown.iter().map(|(d, _)| d.meta.id).collect(),
        };
        let traces = traces.into_iter().map(|trace| Operand::Trace { trace });
        let lost = st.daemon().map(|d| d.clocks_lost_in(traces));
        let clocks = ac2_scene::cross_rig::clocks_lost_tag(&lost.unwrap_or_default());
        let name = name.map(|n| {
            let said = std::iter::once(n).chain(clocks.as_deref());
            said.collect::<Vec<_>>().join(" · ")
        });
        return SweepPane::Room(Box::new(ac2_scene::room::room_scene_with_sim(
            room,
            name.as_deref(),
            simulated,
            &st.new_sweep_key(),
            &status,
            pv.naked(),
            theme,
            size,
        )));
    }
    if st.pane_modes(pane).sweep.ir().is_some()
        && let Some((d, _)) = shown
    {
        let color = st.curve_colours(theme).trace(d.meta.id);
        if let Some(mut s) = sweep_ir_scene(d, color, &status, &pv, theme, size) {
            // Simulated reflections are marks, not the measurement: none drawn naked.
            if pv.sim_shown() && !pv.naked() {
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
    let lead = st.pane_meas(pane);
    let missing = match (lead, lead.and_then(|m| st.run_missing(m.id))) {
        (Some(m), Some(run)) => ac2_scene::missing::missing_text(&m.config.name, run, ""),
        (Some(m), None) => {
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
        (None, _) => ac2_scene::room::no_sweep_results(&st.new_sweep_key()),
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

/// A Sweep / distortion pane showing a level-steps measurement: the run of it the pane shows
/// ([`AppState::pane_steps`]) against level, as curves or as its table.
fn steps(
    st: &AppState,
    pane: PaneId,
    status: &ac2_scene::banner::Status,
    theme: &Theme,
    size: Viewport,
) -> SweepPane {
    let shown = st.pane_steps(pane);
    let v = st.steps_panes.get(&pane).copied().unwrap_or_default();
    let colours = st.curve_colours(theme);
    let view = shown.map(|d| SweepView {
        data: d,
        freqs: &[],
        color: colours.trace(d.meta.id),
        selected: st.rig.selected_trace == Some(d.meta.id),
    });
    SweepPane::Distortion(Box::new(level_steps_scene(
        view,
        v.look,
        v.cursor,
        &st.steps_missing(pane),
        status,
        &st.view_for(pane),
        theme,
        size,
    )))
}
