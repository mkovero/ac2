//! A pane's display settings are its own: the phase view, the coherence placement, the
//! distortion unit, the impulse-response axes, the Leq windows and the legend change on the
//! pane the command acts on alone, a split takes them along, and they travel with the
//! layout (to the daemon and ui.toml). The frequency axis stays one for all panes and is
//! the app's own: kept in ui.toml, never in a layout.

use super::meas_layout::*;
use super::*;
use ac2_proto::model::layout as wire;
use ac2_scene::view::{CoherencePlacement, DistortionUnit, FreqRange, LeqStyle, PhaseView};

/// The focused pane split (N): the new pane, which takes the focus.
fn split(t: &mut T) -> PaneId {
    let before = t.st.layout.focus;
    t.st.apply(Msg::Command(CommandId::SplitPane), &t.keys);
    let new = t.st.layout.focus;
    assert_ne!(new, before, "the pane split");
    new
}

/// `step` on the focused pane changes the setting `get` reads on that pane alone, and the
/// change is to be saved; a pane split off it starts with its setting, and `step` there
/// changes the new pane alone.
fn own<V: PartialEq + std::fmt::Debug>(
    t: &mut T,
    step: impl Fn(&mut T),
    get: impl Fn(&PaneModes) -> V,
) {
    let a = t.st.layout.focus;
    let others = |t: &T, but: PaneId| -> Vec<(PaneId, V)> {
        t.st.layout
            .panes()
            .into_iter()
            .filter(|p| *p != but)
            .map(|p| (p, get(&t.st.pane_modes(p))))
            .collect()
    };
    let rest = others(t, a);
    let before = get(&t.st.pane_modes(a));
    t.st.prefs_dirty = false;
    step(t);
    let after = get(&t.st.pane_modes(a));
    assert_ne!(after, before, "the focused pane's changed");
    assert_eq!(others(t, a), rest, "the other panes' kept");
    assert!(t.st.prefs_dirty, "to be saved");
    let b = split(t);
    assert_eq!(get(&t.st.pane_modes(b)), after, "the split takes it along");
    let rest = others(t, b);
    step(t);
    assert_ne!(get(&t.st.pane_modes(b)), after, "the new pane's changed");
    assert_eq!(others(t, b), rest, "the pane it came from kept its");
}

fn command(c: CommandId) -> impl Fn(&mut T) {
    move |t: &mut T| {
        t.st.apply(Msg::Command(c), &t.keys);
    }
}

#[test]
fn the_phase_view_is_the_panes() {
    let mut t = T::new();
    t.key("Alt+1");
    own(&mut t, command(CommandId::PhaseView), |m| m.phase);
    // The pane draws its own.
    let a = t.st.layout.panes()[0];
    assert_eq!(t.st.view_for(a).tf.phase, t.st.pane_modes(a).phase);
    assert_ne!(t.st.view_for(a).tf.phase, PhaseView::Wrapped);
}

#[test]
fn the_coherence_placement_is_the_panes() {
    let mut t = T::new();
    t.key("Alt+1");
    own(&mut t, command(CommandId::CoherencePlacement), |m| {
        m.coherence_placement
    });
    let a = t.st.layout.panes()[0];
    assert_eq!(
        t.st.view_for(a).tf.coherence_placement,
        CoherencePlacement::OverlayOnMagnitude
    );
    assert!(t.st.view_for(a).tf.show_coherence);
}

#[test]
fn the_legend_shown_or_hidden_is_the_panes() {
    let mut t = T::new();
    t.key("Alt+1");
    own(&mut t, command(CommandId::LegendHide), |m| m.legend_hidden);
    let a = t.st.layout.panes()[0];
    assert!(t.st.view_for(a).legend.hidden);
}

#[test]
fn the_distortion_unit_is_the_panes() {
    let mut t = T::new();
    t.key("Alt+2");
    t.show(PaneKind::Distortion);
    own(&mut t, command(CommandId::DistortionUnit), |m| {
        m.distortion_unit
    });
    // The title's toggle sets the unit of its own pane, which need not be focused.
    let b = t.st.layout.focus;
    let a = t.pane(PaneKind::Distortion);
    let a = if a == b {
        t.st.layout
            .panes()
            .into_iter()
            .find(|p| *p != b && t.st.layout.kind(*p) == PaneKind::Distortion)
            .expect("the other distortion pane")
    } else {
        a
    };
    let kept = t.st.pane_modes(b).distortion_unit;
    t.st.apply(
        Msg::DistortionUnit {
            pane: a,
            unit: DistortionUnit::Db,
        },
        &t.keys,
    );
    assert_eq!(t.st.pane_modes(a).distortion_unit, DistortionUnit::Db);
    assert_eq!(t.st.pane_modes(b).distortion_unit, kept);
    assert_eq!(t.st.layout.focus, b);
}

#[test]
fn the_leq_windows_are_the_panes() {
    let mut t = T::new();
    t.key("Alt+4");
    own(&mut t, command(CommandId::SplLeqStyle), |m| m.leq.style);
    own(&mut t, command(CommandId::SplLeqHistory), |m| m.leq.history);
    assert_eq!(t.st.pane_modes(PaneId(4)).leq.style, LeqStyle::Tiles);
}

#[test]
fn the_impulse_response_axes_are_the_panes() {
    let mut t = T::new();
    t.conn(super::ir_nav_tests::ir_event(1));
    t.key("Alt+3");
    own(&mut t, |t| drop(t.key("I")), |m| m.ir.time_ms);
    own(&mut t, |t| drop(t.key("Ctrl+I")), |m| m.ir.amplitude);
    // The mouse on a pane's picture is that pane's, and focuses it.
    let b = t.st.layout.focus;
    let a = t.ir_pane();
    assert_ne!(a, b);
    let kept = t.st.pane_modes(b).ir;
    t.st.apply(Msg::IrNav(a, IrNavMsg::Pan { ms: 0.1 }), &t.keys);
    assert_eq!(t.st.layout.focus, a);
    assert_eq!(t.st.pane_modes(b).ir, kept);
}

/// Panes of a layout with display settings of their own come on screen with them, and the
/// layout goes back out unchanged.
#[test]
fn a_layouts_display_settings_come_on_screen_and_go_back_out() {
    let mut l = three_transfer(2);
    for (i, p) in l.panes_mut().into_iter().enumerate() {
        if i == 0 {
            p.display.phase_view = wire::PhaseView::GroupDelay;
            p.display.coherence_placement = wire::CoherencePlacement::OverlayOnMagnitude;
            p.display.legend_hidden = true;
            p.display.ir_axes.level_db = wire::AxisSpan { lo: -80.0, hi: 0.0 };
        }
    }
    let mut s = rig();
    s.measurements[1].layout = Some(l.clone());
    let mut t = T::fresh();
    t.connect(s);
    select(&mut t, 2);
    assert_eq!(t.st.pane_layout(), l);
    let order = t.st.layout.root.reading_order();
    let (first, second) = (order[0], order[1]);
    assert_eq!(t.st.pane_modes(first).phase, PhaseView::GROUP_DELAY);
    assert_eq!(t.st.pane_modes(second).phase, PhaseView::Wrapped);
    assert!(t.st.pane_modes(first).legend_hidden);
    assert!(!t.st.pane_modes(second).legend_hidden);
    // Shift+P on the second pane: the layout goes out with that pane's view alone changed.
    t.st.apply(Msg::FocusPane(second), &t.keys);
    let r = t.key("Shift+P");
    let calls = layout_calls(&r);
    assert_eq!(calls.len(), 1, "{r:?}");
    let sent = calls[0].1.clone().expect("a layout");
    let mut want = l.clone();
    want.panes_mut()[1].display.phase_view = wire::PhaseView::Unwrapped;
    assert_eq!(sent, want);
}

/// A frequency zoom or pan, by key, wheel or drag, is the app's alone: no layout goes to the
/// daemon (a wheel tick each would be a call and a broadcast each), the preferences are to
/// be saved, and selecting another measurement with panes of its own keeps the range.
#[test]
fn a_frequency_zoom_stays_in_the_app() {
    let mut s = rig();
    s.measurements.push(meas(4, "TF 2", transfer()));
    s.measurements[3].layout = Some(three_transfer(4));
    let mut t = T::fresh();
    t.connect(s);
    select(&mut t, 2);
    let home = t.st.nav.target;
    t.st.prefs_dirty = false;
    let mut r = t.key("I");
    r.extend(t.st.apply(
        Msg::Zoom {
            about_hz: 1_000.0,
            factor: 1.5,
        },
        &t.keys,
    ));
    r.extend(t.st.apply(Msg::Pan { octaves: 0.5 }, &t.keys));
    r.extend(t.st.apply(
        Msg::Tick {
            now_s: 0.5,
            dt_s: 0.016,
        },
        &t.keys,
    ));
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    let zoomed = t.st.nav.target;
    assert_ne!(zoomed, home);
    assert!(t.st.prefs_dirty, "the range is kept for the next start");
    let r = select(&mut t, 4);
    assert_eq!(t.st.pane_layout(), three_transfer(4), "its panes came");
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    assert_eq!(t.st.nav.target, zoomed);
}

/// A range kept from a 96 kHz session comes back on a 48 kHz rig cut at 24 kHz, its bottom
/// kept; one under 24 kHz comes back as it was.
#[test]
fn a_kept_range_above_the_rigs_nyquist_is_cut() {
    let start = |freq: FreqRange| {
        let mut t = T::fresh();
        t.st.set_prefs(crate::prefs::UiPrefs {
            layout: crate::prefs::LayoutPrefs {
                freq,
                ..Default::default()
            },
            ..Default::default()
        });
        assert_eq!(t.st.nav.target, freq);
        t.connect(rig());
        // Saved as kept: the next start on a faster rig shows it whole.
        assert_eq!(t.st.layout_prefs().freq, freq);
        t.st.nav.target
    };
    let high = FreqRange {
        lo: 100.0,
        hi: 48_000.0,
    };
    assert_eq!(
        start(high),
        FreqRange {
            lo: 100.0,
            hi: 24_000.0
        }
    );
    let low = FreqRange {
        lo: 100.0,
        hi: 10_000.0,
    };
    assert_eq!(start(low), low);
}

/// What the panes show and how they draw it comes back on the next start, and the frequency
/// axis with it.
#[test]
fn the_display_settings_come_back_on_the_next_start() {
    let mut t = T::new();
    t.key("Alt+1");
    t.st.apply(Msg::Command(CommandId::PhaseView), &t.keys);
    t.key("Alt+4");
    t.st.apply(Msg::Command(CommandId::SplLeqStyle), &t.keys);
    t.key("Alt+1");
    t.key("I");
    let prefs = crate::prefs::UiPrefs {
        layout: t.st.layout_prefs(),
        ..Default::default()
    };
    let prefs = crate::prefs::UiPrefs::from_toml(&prefs.to_toml()).expect("parse");
    let mut u = T::new();
    u.st.set_prefs(prefs);
    for p in t.st.layout.panes() {
        assert_eq!(u.st.pane_modes(p), t.st.pane_modes(p), "pane {p:?}");
    }
    assert_eq!(u.st.nav.target, t.st.nav.target);
    assert_ne!(u.st.nav.target, FreqRange::default());
}

/// The wheel and drags on an IR picture's axes (and on a level axis) are many a second:
/// the layout goes out once, when they rest, as a dragged split's does. Another client's
/// layout meanwhile does not move the axes under the pointer.
#[test]
fn an_axis_gesture_stores_the_layout_once_it_rests() {
    let mut t = T::fresh();
    t.connect(rig());
    select(&mut t, 2);
    t.conn(super::ir_nav_tests::ir_event(2));
    let pane = t.st.layout.focus;
    t.st.layout.view_mut(pane).expect("the pane").modes.transfer =
        TransferView::Ir(ac2_scene::view::IrMode::Linear);
    assert!(
        t.st.layout.view(pane).is_some_and(|v| v.shows_ir()),
        "an IR view"
    );
    let start = t.st.now_s;
    let tick = |t: &mut T, now_s: f64| t.st.apply(Msg::Tick { now_s, dt_s: 0.016 }, &t.keys);
    let mut r = Vec::new();
    for i in 0..5 {
        r.extend(t.st.apply(
            Msg::IrNav(
                pane,
                IrNavMsg::Zoom {
                    about_ms: 0.0,
                    factor: 1.2,
                },
            ),
            &t.keys,
        ));
        r.extend(t.st.apply(Msg::IrNav(pane, IrNavMsg::Pan { ms: 0.01 }), &t.keys));
        r.extend(t.st.apply(Msg::IrNav(pane, IrNavMsg::ValuePan { by: 0.01 }), &t.keys));
        r.extend(tick(&mut t, start + 0.05 * f64::from(i)));
    }
    assert!(layout_calls(&r).is_empty(), "not while it moves: {r:?}");
    let moved = t.st.pane_modes(pane).ir;
    assert!(moved.time_ms.is_some());
    // Another client stores the layout with other axes meanwhile: the gesture's stand.
    let mut theirs = t.st.pane_layout();
    for p in theirs.panes_mut() {
        p.display.ir_axes.time_ms = Some(wire::AxisSpan { lo: 5.0, hi: 9.0 });
    }
    let mut s = rig();
    s.measurements[1].layout = Some(theirs);
    let r = t.conn(mirror(s));
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    assert_eq!(
        t.st.pane_modes(pane).ir,
        moved,
        "the axes stay under the pointer"
    );
    let r = tick(&mut t, start + 1.0);
    let calls = layout_calls(&r);
    assert_eq!(calls.len(), 1, "once it rests: {r:?}");
    let sent = calls[0].1.clone().expect("a layout");
    assert_eq!(sent, t.st.pane_layout());
    assert!(layout_calls(&tick(&mut t, start + 2.0)).is_empty());
}

/// On a transfer stack the coherence placement is the magnitude pane's, where the overlay
/// is drawn: the key on the stack's phase or coherence pane sets it there, and the Display
/// setting reads that pane whichever of the stack was focused last.
#[test]
fn the_coherence_placement_of_a_stack_is_its_magnitude_panes() {
    let mut t = T::fresh();
    t.connect(rig());
    select(&mut t, 2);
    let order = t.st.layout.root.reading_order();
    let (magnitude, coherence) = (order[0], order[2]);
    assert_eq!(t.st.pane_modes(coherence).transfer, TransferView::Coherence);
    t.st.apply(Msg::FocusPane(coherence), &t.keys);
    t.st.apply(Msg::Command(CommandId::CoherencePlacement), &t.keys);
    assert_eq!(
        t.st.pane_modes(magnitude).coherence_placement,
        CoherencePlacement::OverlayOnMagnitude
    );
    assert_eq!(
        t.st.pane_modes(coherence).coherence_placement,
        CoherencePlacement::Pane
    );
    assert!(
        t.st.view_for(magnitude).tf.show_coherence,
        "drawn over the magnitude"
    );
    assert_eq!(
        t.st.coherence_placement(),
        CoherencePlacement::OverlayOnMagnitude,
        "the setting reads the magnitude pane"
    );
    t.st.apply(Msg::FocusPane(order[1]), &t.keys);
    t.st.apply(Msg::Command(CommandId::CoherencePlacement), &t.keys);
    assert_eq!(t.st.coherence_placement(), CoherencePlacement::Pane);
}

/// The IR view of one curve draws no legend: its legend commands say so rather than do
/// nothing, and leave the pane's legend settings alone.
#[test]
fn the_legend_commands_of_a_one_curve_ir_view_say_there_is_none() {
    let mut t = T::fresh();
    t.connect(rig());
    select(&mut t, 2);
    t.conn(super::ir_nav_tests::ir_event(2));
    let pane = t.st.layout.focus;
    t.st.layout.view_mut(pane).expect("the pane").modes.transfer =
        TransferView::Ir(ac2_scene::view::IrMode::Linear);
    assert!(t.st.ir_draws_one_curve(pane));
    let before = t.st.pane_modes(pane);
    for c in [CommandId::LegendHide, CommandId::LegendBottomLeft] {
        t.st.apply(Msg::Command(c), &t.keys);
        assert!(
            t.last_toast()
                .starts_with("legend: the IR view of one curve"),
            "{}",
            t.last_toast()
        );
    }
    assert_eq!(t.st.pane_modes(pane), before);
    // In the magnitude view the legend is there to hide.
    t.st.layout.view_mut(pane).expect("the pane").modes.transfer = TransferView::Magnitude;
    assert!(!t.st.ir_draws_one_curve(pane));
    t.st.apply(Msg::Command(CommandId::LegendHide), &t.keys);
    assert!(t.st.pane_modes(pane).legend_hidden);
}

/// Measurement 2's IR picture zoomed by the wheel, not yet rested: the pane and the time
/// the gesture began.
fn ir_zoomed(t: &mut T) -> (PaneId, f64) {
    t.connect(rig());
    select(t, 2);
    t.conn(super::ir_nav_tests::ir_event(2));
    let pane = t.st.layout.focus;
    t.st.layout.view_mut(pane).expect("the pane").modes.transfer =
        TransferView::Ir(ac2_scene::view::IrMode::Linear);
    let start = t.st.now_s;
    let mut r = Vec::new();
    for i in 0..3 {
        r.extend(t.st.apply(
            Msg::IrNav(
                pane,
                IrNavMsg::Zoom {
                    about_ms: 0.0,
                    factor: 1.2,
                },
            ),
            &t.keys,
        ));
        r.extend(t.st.apply(Msg::IrNav(pane, IrNavMsg::Pan { ms: 0.01 }), &t.keys));
        r.extend(t.st.apply(
            Msg::Tick {
                now_s: start + 0.05 * f64::from(i),
                dt_s: 0.016,
            },
            &t.keys,
        ));
    }
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    assert!(t.st.pane_modes(pane).ir.time_ms.is_some());
    (pane, start)
}

/// Another client splits the panes while this app's wheel gesture goes on: once it rests,
/// the panes show their split with the gesture's axes on top, and that is stored.
#[test]
fn another_clients_split_during_a_gesture_survives_with_its_axes() {
    let mut t = T::fresh();
    let (pane, start) = ir_zoomed(&mut t);
    let moved = t.st.pane_modes(pane).ir;
    let before = t.st.pane_layout();
    let ours = before.panes()[0].clone();
    let mut theirs_pane = ours.clone();
    theirs_pane.display.ir_axes = Default::default();
    theirs_pane.transfer_view = wire::TransferView::Magnitude;
    let mut theirs = PaneLayout::Split {
        axis: wire::SplitAxis::Row,
        ratio: 0.3,
        a: Box::new(PaneLayout::Pane {
            pane: Box::new(theirs_pane.clone()),
        }),
        b: Box::new(before.clone()),
    };
    // Their copy of the panes is from before the gesture.
    if let PaneLayout::Split { b, .. } = &mut theirs {
        for p in b.panes_mut() {
            p.display.ir_axes = Default::default();
        }
    }
    let mut s = rig();
    s.measurements[1].layout = Some(theirs.clone());
    let r = t.conn(mirror(s));
    assert!(layout_calls(&r).is_empty(), "{r:?}");
    assert_eq!(t.st.pane_modes(pane).ir, moved, "still under the pointer");
    let r = t.st.apply(
        Msg::Tick {
            now_s: start + 1.0,
            dt_s: 0.016,
        },
        &t.keys,
    );
    let calls = layout_calls(&r);
    assert_eq!(calls.len(), 1, "{r:?}");
    let sent = calls[0].1.clone().expect("a layout");
    assert_eq!(sent, t.st.pane_layout(), "shown as stored");
    assert_eq!(sent.panes().len(), before.panes().len() + 1, "their split");
    let PaneLayout::Split { ratio, .. } = &sent else {
        panic!("{sent:?}")
    };
    assert!((ratio - 0.3).abs() < 1e-6);
    // Their new pane is as they made it; the gesture's pane has its axes.
    assert_eq!(sent.panes()[0].display.ir_axes, theirs_pane.display.ir_axes);
    assert_eq!(sent.panes()[1].display.ir_axes, ours.display.ir_axes);
    assert!(sent.panes()[1].display.ir_axes.time_ms.is_some());
}

/// Panes replaced while a gesture waits to rest (here by another layout shown) still
/// store the gesture's layout on its measurement.
#[test]
fn a_gesture_still_stores_after_its_panes_are_replaced() {
    let mut t = T::fresh();
    let (_, start) = ir_zoomed(&mut t);
    let gestured = t.st.pane_layout();
    assert!(gestured.panes()[0].display.ir_axes.time_ms.is_some());
    t.st.show_layout(&three_spectrum(3));
    let r = t.st.apply(
        Msg::Tick {
            now_s: start + 1.0,
            dt_s: 0.016,
        },
        &t.keys,
    );
    let calls = layout_calls(&r);
    assert_eq!(calls, vec![(MeasId(2), Some(gestured))], "{r:?}");
}
