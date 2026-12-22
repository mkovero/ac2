//! Stored traces, the measurement and trace lists.

use super::*;

/// A on the selected measurement hides its curve (its list row says `hidden`, dimmed; the
/// transfer pane's title says so and its legend loses it), and Backspace asks before it is
/// deleted, naming it and what goes.
#[test]
fn measurement_hidden_and_delete_confirm() {
    if !have_gpu("measurement_hidden_and_delete_confirm") {
        return;
    }
    let rig = Rig::start();
    let mut h = harness(options());
    step_until(&mut h, "live frames", live);
    // On the transfer pane first: its row then only selects, the panes staying as they are.
    drop_on_kind(&mut h, PaneKind::Transfer, MeasId(2));
    // Past the first measurement's live curve row to the next measurement.
    h.key_press(Key::Tab);
    h.key_press(Key::Tab);
    step_until(&mut h, "delay tower", |a| {
        a.state.rig.selected == Some(MeasId(2))
    });
    h.key_press(Key::A);
    // The rig answers no command: it hides the curve as the daemon would on the app's call.
    rig.set_visible(MeasId(2), false);
    step_until(&mut h, "delay tower hidden", |a| {
        a.state.meas(MeasId(2)).is_some_and(|m| !m.visible)
    });
    let caption = h
        .state()
        .state
        .pane_caption(crate::common::pane(&h.state().state, PaneKind::Transfer));
    assert!(
        caption
            .as_deref()
            .is_some_and(|c| c.starts_with("Delay tower hidden · ")),
        "{caption:?}"
    );
    h.state_mut().state.toasts.list.clear();
    h.step();
    snapshot(&mut h, "measurement_hidden");
    h.key_press(Key::Backspace);
    step_until(
        &mut h,
        "the confirmation",
        |a| matches!(&a.state.overlay, Overlay::Delete(p) if p.target == ac2_ui::state::DeleteTarget::Meas(MeasId(2))),
    );
    h.step();
    snapshot(&mut h, "measurement_delete_confirm");
    h.key_press(Key::Escape);
    step_until(&mut h, "kept", |a| {
        a.state.overlay == Overlay::None && a.state.measurements().len() == 4
    });
}

/// A stored trace found in the palette with its rig folded and its row below the window's
/// edge: the row is unfolded and scrolled into view.
#[test]
fn a_trace_found_in_the_palette_is_scrolled_to() {
    use ac2_scene::meas_list::TreeKey;
    use ac2_ui::state::Msg;
    const LOW: f32 = 300.0;
    if !have_gpu("a_trace_found_in_the_palette_is_scrolled_to") {
        return;
    }
    let _rig = Rig::scene("eq");
    let mut h = harness(options());
    h.set_size(egui::vec2(SIZE.x, LOW));
    let listed = |a: &App| {
        let rows = a.state.palette_rows();
        rows.into_iter()
            .find(|r| matches!(r.key, TreeKey::Trace(_)))
    };
    step_until(&mut h, "the trace", |a| listed(a).is_some());
    let trace = listed(h.state()).expect("a trace");
    let row = |h: &Harness<'_, App>| {
        h.query_all_by_label_contains(&trace.name)
            .map(|n| n.rect())
            .find(|r| r.max.x < SIZE.x / 2.0)
    };
    let below = row(&h).expect("listed");
    assert!(below.max.y > LOW, "below the edge: {below:?}");
    let rig = h.state().state.active();
    h.state_mut().dispatch(Msg::FoldRig(rig));
    step(&mut h);
    assert!(row(&h).is_none(), "folded");
    let key = trace.key;
    h.state_mut().dispatch(Msg::FindRow { rig, key });
    // The scroll is animated.
    for _ in 0..60 {
        step(&mut h);
    }
    let r = row(&h).expect("unfolded");
    assert!(r.min.y > 0.0 && r.max.y <= LOW, "in view: {r:?}");
}
