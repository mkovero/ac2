//! The Programme pane: its bars and chip from `ac2_scene::programme`, the embers of its
//! pair's ring placed by `ac2_plot::embers` in the goniometer's square.

use ac2_scene::primitives::Viewport;
use ac2_scene::programme::{ProgrammeScene, missing_text, programme_scene};
use ac2_scene::theme::Theme;
use ac2_scene::view::Style;

use crate::state::{AppState, PaneId};

/// The scene of Programme pane `pane` at `size`, with its loudness plate's box for the
/// mouse; `None` when the pane is not one.
pub fn programme(
    st: &AppState,
    pane: PaneId,
    theme: &Theme,
    size: Viewport,
) -> Option<ProgrammeScene> {
    let (mut p, missing) = st.programme_pane(pane)?;
    let metered = st.layout.view(pane)?.meters?;
    let view = st.view_for(pane);
    p.plate = view.plates.loudness;
    p.plate_hover = view.plate_hover;
    let style = Style {
        chrome: view.chrome,
        theme,
    };
    let missing = (!missing.is_empty()).then(|| missing_text(&missing));
    let mut s = programme_scene(&p, style, view.stage, size, missing.as_deref());
    if let (Some(square), Some(pair)) = (s.gonio, metered.pair())
        && let Some(ring) = st.rig.programme.rings.get(&pair)
    {
        let points = ac2_plot::embers::ember_points(ring, st.now_s, st.ember_cooling(), square);
        if let Some(base) = s.scene.layers.first_mut() {
            base.points.push(points);
        }
    }
    Some(s)
}
