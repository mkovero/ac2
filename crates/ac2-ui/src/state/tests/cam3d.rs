//! Reducer tests of the 3D spectrograph's camera: G reaches the view, the frequency axis's
//! keys orbit, tilt and dolly the camera instead of moving the axis, and a drag stores one
//! camera on release.

use super::*;
use ac2_proto::model::layout::SpectrumCamera;
use ac2_scene::view::SpectrumMode;

/// The spectrum pane focused, on the 3D spectrograph.
fn on_3d() -> T {
    let mut t = T::new();
    t.key("Alt+2");
    t.st.rig.folded.spectrographs.insert(
        MeasId(2),
        ac2_scene::spectrograph::SpectrographHistory::new(30),
    );
    for _ in 0..2 {
        t.key("G");
    }
    assert_eq!(
        t.st.kind_modes(PaneKind::Spectrum).spectrum,
        SpectrumMode::Spectrograph3d
    );
    t
}

fn camera(t: &T) -> SpectrumCamera {
    t.st.layout.focused().modes.spectrum_camera
}

fn tick(t: &mut T, dt_s: f64) {
    t.st.apply(Msg::Tick { now_s: 0.0, dt_s }, &t.keys);
}

#[test]
fn g_walks_three_views_and_back() {
    let mut t = on_3d();
    assert_eq!(t.st.cam3d_target(), Some(t.st.layout.focus));
    t.key("G");
    assert_eq!(
        t.st.kind_modes(PaneKind::Spectrum).spectrum,
        SpectrumMode::Spectrum
    );
    assert_eq!(t.st.cam3d_target(), None);
    t.key("Shift+G");
    assert_eq!(
        t.st.kind_modes(PaneKind::Spectrum).spectrum,
        SpectrumMode::Spectrograph3d
    );
}

/// A GPU without the 3D view (a Pi's V3D): G walks two views, and a layout that names
/// the 3D one has the spectrograph's keys, not the camera's.
#[test]
fn without_the_3d_view_g_skips_it() {
    let mut t = on_3d();
    t.st.auto_tier = None;
    assert_eq!(t.st.cam3d_target(), None);
    assert_eq!(t.st.scope(), crate::keys::Scope::Spectrum);
    let cam = camera(&t);
    t.key("ArrowLeft");
    assert_eq!(camera(&t), cam, "no camera to move");
    // From the flat drawing of the layout's 3D view, as from the spectrograph.
    t.key("G");
    let mode = |t: &T| t.st.kind_modes(PaneKind::Spectrum).spectrum;
    assert_eq!(mode(&t), SpectrumMode::Spectrum);
    for want in [SpectrumMode::Spectrograph, SpectrumMode::Spectrum] {
        t.key("G");
        assert_eq!(mode(&t), want);
    }
    for want in [SpectrumMode::Spectrograph, SpectrumMode::Spectrum] {
        t.key("Shift+G");
        assert_eq!(mode(&t), want);
    }
    // Settings cannot force it: the quality stays, the toast says why.
    let q = t.st.prefs.quality_3d;
    t.st.step_quality_3d(1);
    assert_eq!(t.st.prefs.quality_3d, q);
    assert_eq!(t.last_toast(), "3D quality: unavailable on this GPU");
}

#[test]
fn keys_move_the_camera_not_the_frequency_axis() {
    let mut t = on_3d();
    let freq = t.st.view.freq;
    let d = SpectrumCamera::DEFAULT;
    t.key("ArrowLeft");
    assert_eq!(camera(&t).yaw_deg, d.yaw_deg - 15);
    t.key("ArrowRight");
    t.key("ArrowRight");
    assert_eq!(camera(&t).yaw_deg, d.yaw_deg + 15);
    t.key("PageUp");
    assert_eq!(camera(&t).pitch_deg, d.pitch_deg + 5);
    t.key("PageDown");
    t.key("PageDown");
    assert_eq!(camera(&t).pitch_deg, d.pitch_deg - 5);
    t.key("I");
    assert_eq!(camera(&t).zoom_step, 2);
    t.key("O");
    t.key("O");
    assert_eq!(camera(&t).zoom_step, -2);
    for _ in 0..40 {
        tick(&mut t, 0.1);
    }
    assert_eq!(t.st.view.freq, freq, "the frequency axis stays put");
    // The drawn camera settled on the stored one.
    let drawn = t.st.drawn_camera(t.st.layout.focus);
    assert_eq!(drawn.snapped(), camera(&t));
    t.key("Home");
    assert_eq!(camera(&t), d);
}

#[test]
fn camera_limits_hold() {
    let mut t = on_3d();
    for _ in 0..20 {
        t.key("ArrowRight");
        t.key("PageUp");
        t.key("I");
    }
    let c = camera(&t);
    assert_eq!(c.yaw_deg, SpectrumCamera::YAW_MAX_DEG);
    assert_eq!(c.pitch_deg, *SpectrumCamera::PITCH_DEG.end());
    assert_eq!(c.zoom_step, *SpectrumCamera::ZOOM_STEPS.end());
    assert!(c.check().is_ok());
}

#[test]
fn cursor_steps_are_inert_compare_opens_and_the_cursor_toggles() {
    let mut t = on_3d();
    let freq = t.st.view.freq;
    for c in [CommandId::CursorLeft, CommandId::CursorRight] {
        t.st.apply(Msg::Command(c), &t.keys);
    }
    // No notch to step to: Shift on the side arrows is free in the 3D view.
    for k in ["Shift+ArrowLeft", "Shift+ArrowRight"] {
        assert!(t.key(k).is_empty(), "{k}");
    }
    // C picks what hangs mirrored below the floor, as it picks what 2D draws behind.
    t.key("C");
    assert!(
        matches!(t.st.overlay, Overlay::Choose(_)),
        "{:?}",
        t.st.overlay
    );
    t.key("Escape");
    assert_eq!(camera(&t), SpectrumCamera::DEFAULT);
    assert_eq!(t.st.view.freq, freq);
    assert_eq!(t.st.view.cursor_hz, None);
    assert_eq!(
        t.st.kind_modes(PaneKind::Spectrum).spectrum,
        SpectrumMode::Spectrograph3d
    );
    // A click on a spike puts the cursor on its cell; Shift+T takes it off, time and all.
    let pane = t.st.layout.focus;
    t.st.apply(
        Msg::SpectrographCursor {
            hz: 1000.0,
            before_s: 4.0,
        },
        &t.keys,
    );
    assert_eq!(t.st.view.cursor_hz, Some(1000.0));
    t.key("Shift+T");
    assert_eq!(t.st.view.cursor_hz, None);
    assert_eq!(t.st.view.spectrum.spectrograph.cursor_at_s, None);
    assert_eq!(t.st.layout.focus, pane);
    assert_eq!(camera(&t), SpectrumCamera::DEFAULT);
}

#[test]
fn a_drag_stores_one_camera_on_release() {
    let mut t = on_3d();
    let pane = t.st.layout.focus;
    t.st.apply(
        Msg::Cam3d(pane, Cam3dMsg::Drag { dx: 50.0, dy: 0.0 }),
        &t.keys,
    );
    t.st.apply(
        Msg::Cam3d(pane, Cam3dMsg::Drag { dx: 0.0, dy: 50.0 }),
        &t.keys,
    );
    assert_eq!(
        camera(&t),
        SpectrumCamera::DEFAULT,
        "stored only on release"
    );
    let drawn = t.st.drawn_camera(pane);
    // The eye orbits with the pointer: a drag right turns the floor towards the right; a
    // drag down looks from higher (vertical drag inverted, the default).
    assert!(drawn.yaw_deg < 0.0 && drawn.pitch_deg > 8.0, "{drawn:?}");
    t.st.apply(Msg::Cam3d(pane, Cam3dMsg::Release), &t.keys);
    assert_eq!(camera(&t), drawn.snapped());
    assert_ne!(camera(&t), SpectrumCamera::DEFAULT);
    t.st.apply(Msg::Cam3d(pane, Cam3dMsg::Dolly { steps: 3 }), &t.keys);
    assert_eq!(camera(&t).zoom_step, 3);
    // Esc closes things; it never resets the camera.
    let before = camera(&t);
    t.key("Escape");
    assert_eq!(camera(&t), before);
}

#[test]
fn invert_vertical_drag_off_tilts_up_with_a_drag_up() {
    let pitch = |invert: bool, dy: f64| {
        let mut t = on_3d();
        t.st.prefs.invert_drag_3d = invert;
        let pane = t.st.layout.focus;
        let before = t.st.drawn_camera(pane).pitch_deg;
        t.st.apply(Msg::Cam3d(pane, Cam3dMsg::Drag { dx: 0.0, dy }), &t.keys);
        t.st.drawn_camera(pane).pitch_deg - before
    };
    assert!(pitch(true, 30.0) > 0.0);
    assert!(pitch(true, -30.0) < 0.0);
    assert!(pitch(false, -30.0) > 0.0);
    assert!(pitch(false, 30.0) < 0.0);
}

#[test]
fn mouse_on_a_2d_pane_is_ignored() {
    let mut t = T::new();
    t.key("Alt+2");
    let pane = t.st.layout.focus;
    t.st.apply(
        Msg::Cam3d(pane, Cam3dMsg::Drag { dx: 50.0, dy: 0.0 }),
        &t.keys,
    );
    t.st.apply(Msg::Cam3d(pane, Cam3dMsg::Release), &t.keys);
    assert_eq!(camera(&t), SpectrumCamera::DEFAULT);
}

fn at(t: &mut T, now_s: f64) {
    t.st.apply(Msg::Tick { now_s, dt_s: 0.0 }, &t.keys);
}

/// The axes come on demand: hidden at rest, shown while hovered, held a few seconds after a
/// touch, a camera key or a level-range change, and the UI keeps drawing only while they
/// fade.
#[test]
fn the_axes_show_on_hover_and_after_an_interaction() {
    use ac2_scene::spectrograph_3d::{AXES_FADE_IN_S, AXES_FADE_OUT_S, AXES_HOLD_S};
    let mut t = on_3d();
    let p = t.st.layout.focus;
    at(&mut t, 10.0);
    assert_eq!(t.st.axes3d_alpha(p), 0.0);
    assert!(!t.st.animating());
    assert_eq!(t.st.axes3d_wait(), None);

    t.st.apply(Msg::Cam3d(p, Cam3dMsg::Hover(true)), &t.keys);
    assert!(t.st.animating(), "fading in");
    at(&mut t, 10.0 + AXES_FADE_IN_S);
    assert_eq!(t.st.axes3d_alpha(p), 1.0);
    assert!(!t.st.animating(), "shown and still: no redraws");
    t.st.apply(Msg::Cam3d(p, Cam3dMsg::Hover(false)), &t.keys);
    at(&mut t, 11.0 + AXES_FADE_OUT_S);
    assert_eq!(t.st.axes3d_alpha(p), 0.0);

    // A touch holds them, waking once for the fade.
    at(&mut t, 20.0);
    t.st.apply(Msg::Cam3d(p, Cam3dMsg::Touch), &t.keys);
    at(&mut t, 21.0);
    assert_eq!(t.st.axes3d_alpha(p), 1.0);
    assert!(!t.st.animating());
    let wait = t.st.axes3d_wait().expect("fades later");
    assert!((wait - (AXES_HOLD_S - 1.0)).abs() < 1e-9);
    at(&mut t, 20.0 + AXES_HOLD_S + AXES_FADE_OUT_S / 2.0);
    assert!(t.st.animating(), "fading out");
    at(&mut t, 20.0 + AXES_HOLD_S + AXES_FADE_OUT_S);
    assert_eq!(t.st.axes3d_alpha(p), 0.0);
    assert_eq!(t.st.axes3d_wait(), None);

    // A camera key and a level-range change show them too.
    let mut now = 100.0;
    for key in ["ArrowLeft", "PageUp", "I", "Home", "Ctrl+ArrowUp"] {
        at(&mut t, now);
        assert_eq!(t.st.axes3d_alpha(p), 0.0, "{key}");
        t.key(key);
        at(&mut t, now + 1.0);
        assert_eq!(t.st.axes3d_alpha(p), 1.0, "{key}");
        now += 10.0;
    }
    // So does the mouse's dolly.
    at(&mut t, now);
    t.st.apply(Msg::Cam3d(p, Cam3dMsg::Dolly { steps: -1 }), &t.keys);
    at(&mut t, now + 1.0);
    assert_eq!(t.st.axes3d_alpha(p), 1.0);
}

#[test]
fn the_pointer_over_the_view_reaches_its_scene_until_it_leaves_or_drags() {
    use ac2_scene::spectrograph_3d::Pointer3d;
    let mut t = on_3d();
    let p = t.st.layout.focus;
    let at = Pointer3d {
        pos: [200.0, 150.0],
        px_per_pt: 1.5,
    };
    t.st.apply(Msg::Cam3d(p, Cam3dMsg::Hover(true)), &t.keys);
    let wait = t.st.axes3d_wait();
    t.st.apply(Msg::Cam3d(p, Cam3dMsg::Point(Some(at))), &t.keys);
    assert_eq!(t.st.view_for(p).pointer_3d, Some(at));
    // Moving over the view is no interaction: the axes do not hold for it.
    assert_eq!(t.st.axes3d_wait(), wait);
    t.st.apply(Msg::Cam3d(p, Cam3dMsg::Drag { dx: 4.0, dy: 0.0 }), &t.keys);
    assert_eq!(t.st.view_for(p).pointer_3d, None, "a drag orbits");
    t.st.apply(Msg::Cam3d(p, Cam3dMsg::Point(Some(at))), &t.keys);
    t.st.apply(Msg::Cam3d(p, Cam3dMsg::Hover(false)), &t.keys);
    assert_eq!(t.st.view_for(p).pointer_3d, None, "gone");
}

/// K and Shift+K step the spike spacing in the 3D view, held at the ends, remembered in the prefs
/// and named in a toast; outside it they do nothing.
#[test]
fn k_steps_the_spike_spacing_in_3d_only() {
    use ac2_scene::spectrograph_3d::SpikeSpacing as S;
    let mut t = on_3d();
    assert_eq!(t.st.prefs.spike_spacing, S::Normal);
    t.st.prefs_dirty = false;
    t.key("Shift+K");
    assert_eq!(t.st.prefs.spike_spacing, S::X2);
    assert!(t.st.prefs_dirty);
    assert_eq!(
        t.last_toast(),
        "3D spike spacing: 2× the spikes, more GPU time"
    );
    for _ in 0..5 {
        t.key("Shift+K");
    }
    assert_eq!(t.st.prefs.spike_spacing, S::X16, "held at the tight end");
    assert_eq!(
        t.last_toast(),
        "3D spike spacing: 16× the spikes, more GPU time"
    );
    t.st.prefs_dirty = false;
    let cam = camera(&t);
    t.key("K");
    assert_eq!(t.st.prefs.spike_spacing, S::X8);
    for _ in 0..7 {
        t.key("K");
    }
    assert_eq!(t.st.prefs.spike_spacing, S::Quarter);
    assert!(t.st.prefs_dirty);
    assert_eq!(t.last_toast(), "3D spike spacing: ¼ the spikes");
    // The camera is untouched.
    assert_eq!(camera(&t), cam);
    // Back on the 2D spectrum, the keys are not the spacing's.
    t.key("G");
    assert_eq!(t.st.cam3d_target(), None);
    t.key("Shift+K");
    t.key("K");
    assert_eq!(t.st.prefs.spike_spacing, S::Quarter);
    // Nor on a GPU without the 3D view.
    t.key("Shift+G");
    t.st.auto_tier = None;
    t.key("Shift+K");
    assert_eq!(t.st.prefs.spike_spacing, S::Quarter);
}

/// A step that draws no tighter where it is drawn says so: the lighter tiers stop at 4×,
/// and on a 10 s history a row is already one slot at 8×, so 16× is finer in frequency
/// only.
#[test]
fn a_step_held_back_says_so_in_its_toast() {
    use ac2_scene::primitives::SkylineTier;
    use ac2_scene::spectrograph_3d::{GridAt, SpikeSpacing as S};
    let mut t = on_3d();
    assert_eq!(
        t.st.spike_at(),
        Some(GridAt {
            slots: 900,
            span_rows: None
        })
    );
    t.st.prefs.spike_spacing = S::X8;
    t.st.auto_tier = Some(SkylineTier::Lite);
    t.key("Shift+K");
    assert_eq!(t.st.prefs.spike_spacing, S::X16);
    assert_eq!(
        t.last_toast(),
        "3D spike spacing: 16× the spikes: drawn as 4×, the most lite quality draws"
    );
    t.st.auto_tier = Some(SkylineTier::Full);
    t.st.rig.folded.spectrographs.insert(
        MeasId(2),
        ac2_scene::spectrograph::SpectrographHistory::new(10),
    );
    for _ in 0..3 {
        t.key("Shift+B");
    }
    assert_eq!(t.st.spike_at().map(|a| a.slots), Some(300));
    t.key("K");
    t.key("Shift+K");
    assert_eq!(
        t.last_toast(),
        "3D spike spacing: 16× the spikes, more GPU time; finer in frequency only, a row is \
         already one history slot"
    );
}

/// The smoothing presets and Off act on the 3D view's measurement (its next rows come
/// smoothed); K stays the spike spacing there and G steps the view, the smoothing kept.
#[test]
fn the_smoothing_presets_reach_the_3d_view() {
    let mut t = on_3d();
    let smoothing = |t: &T| {
        let m =
            t.st.pane_meas(t.st.layout.focus)
                .expect("the pane's measurement");
        match &m.config.kind {
            MeasKind::Spectrum { config } => config.smoothing,
            k => panic!("{k:?}"),
        }
    };
    let keys = t.keys.clone();
    let r = t.st.apply(Msg::Command(CommandId::Smooth6), &keys);
    t.answer(&r);
    assert_eq!(smoothing(&t), Some(SmoothingFraction::Sixth));
    let r = t.st.apply(Msg::Command(CommandId::SmoothCoarser), &keys);
    t.answer(&r);
    assert_eq!(smoothing(&t), Some(SmoothingFraction::Third));
    // K is the spike spacing here, not the smoothing.
    let r = t.key("K");
    t.answer(&r);
    assert_eq!(smoothing(&t), Some(SmoothingFraction::Third));
    // G leaves the 3D view and comes back; the smoothing stays.
    for _ in 0..3 {
        let r = t.key("G");
        t.answer(&r);
    }
    assert_eq!(
        t.st.kind_modes(PaneKind::Spectrum).spectrum,
        SpectrumMode::Spectrograph3d
    );
    assert_eq!(smoothing(&t), Some(SmoothingFraction::Third));
    let r = t.st.apply(Msg::Command(CommandId::SmoothOff), &keys);
    t.answer(&r);
    assert_eq!(smoothing(&t), None);
}
