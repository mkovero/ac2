//! A pane's display settings are its own: the phase view, the coherence placement, the
//! distortion unit, the impulse-response axes, the Leq windows and the legend change on the
//! pane the command acts on alone, a split takes them along, and they travel with the
//! layout (to the daemon and ui.toml); the frequency axis stays one for all panes and
//! travels with the layout too.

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
/// layout goes back out unchanged: the frequency axis it carries is the one on screen.
#[test]
fn a_layouts_display_settings_come_on_screen_and_go_back_out() {
    let mut l = three_transfer(2);
    let freq = wire::AxisSpan {
        lo: 40.0,
        hi: 12_000.0,
    };
    for (i, p) in l.panes_mut().into_iter().enumerate() {
        p.display.freq_hz = freq;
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
    assert_eq!(
        t.st.nav.target,
        FreqRange {
            lo: 40.0,
            hi: 12_000.0
        }
    );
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
    answer_layout_calls(&mut t, &r);
    // A frequency zoom is every pane's: the layout goes out with the new axis in each.
    let r = t.key("I");
    let calls = layout_calls(&r);
    assert_eq!(calls.len(), 1, "{r:?}");
    let sent = calls[0].1.clone().expect("a layout");
    let axes: Vec<wire::AxisSpan> = sent.panes().iter().map(|p| p.display.freq_hz).collect();
    assert!(axes.iter().all(|a| *a == axes[0]), "{axes:?}");
    assert!(axes[0].hi - axes[0].lo < freq.hi - freq.lo, "{axes:?}");
}

/// What the panes show and how they draw it comes back on the next start, the frequency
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
