//! Reducer tests of the Settings view: opening it at a page from the old dialogs' keys,
//! paging, each page's keys and the requests they make, and that the view owns the
//! keyboard (the stimulus is never touched by its keys; Shift+Esc still stops).

use super::*;
use crate::settings::{ConnLine, DisplayRow, Page};
use ac2_proto::GenCeilingArgs;
use ac2_proto::samples::OneGen;
use ac2_scene::primitives::Colormap;

fn settings(t: &T) -> &Settings {
    t.st.overlay.settings().expect("Settings open")
}

fn page(t: &T) -> Page {
    settings(t).page
}

fn ceiling_call(r: &[Request]) -> Option<(f64, bool)> {
    r.iter().find_map(|r| match r {
        Request::Call {
            cmd:
                Command::GenCeiling(GenCeilingArgs {
                    ceiling,
                    confirm_raise,
                }),
            ..
        } => Some((ceiling.0, *confirm_raise)),
        _ => None,
    })
}

/// The daemon state with the generator's ceiling and bound.
fn with_ceiling(ceiling: f64, bound: f64, armed: bool) -> State {
    let mut s = daemon_state();
    s.generator.ceiling = Dbfs(ceiling);
    s.generator.ceiling_bound = Dbfs(bound);
    s.generator.set_armed(armed);
    s
}

/// The palette names the spectrograph colours; taking one sets the colour map of the
/// spectrum pane's measurement, which the daemon keeps with it.
#[test]
fn spectrograph_colours_from_the_palette() {
    let mut t = T::new();
    let keys = t.keys.clone();
    t.key("Alt+2");
    let scope = t.focus_kind().scope();
    let mut p = crate::palette::Palette::default();
    p.type_text("magma");
    assert_eq!(
        p.entries(&keys, scope).first().map(|e| e.command),
        Some(CommandId::SpectrographMagma)
    );
    let colours = |t: &T| {
        let m = t.st.meas(MeasId(2)).expect("Sub");
        t.st.display_of(m).spectrograph_colours
    };
    assert_eq!(colours(&t), Colormap::Viridis);
    let r =
        t.st.apply(Msg::Command(CommandId::SpectrographMagma), &keys);
    t.answer(&r);
    assert_eq!(colours(&t), Colormap::Magma);
    assert_eq!(t.last_toast(), "Sub: spectrograph colours: magma");
    let r =
        t.st.apply(Msg::Command(CommandId::SpectrographColours), &keys);
    t.answer(&r);
    assert_eq!(t.last_toast(), "Sub: spectrograph colours: inferno");
    let r = t.st.apply(Msg::Command(CommandId::SpectrographGrey), &keys);
    t.answer(&r);
    assert_eq!(colours(&t), Colormap::Grey);
}

/// Shift+C is the next colour of what the focused pane shows: the selected measurement's
/// trace colour in the curve view, the colour map in the spectrograph and 3D views.
#[test]
fn shift_c_steps_the_colour_map_on_a_spectrograph() {
    use ac2_scene::view::SpectrumMode;
    let mut t = T::new();
    let keys = t.keys.clone();
    t.key("Alt+2");
    let pane = t.st.layout.focus;
    t.st.apply(Msg::SelectMeas(MeasId(1)), &keys);
    let colours = |t: &T| {
        let m = t.st.meas(MeasId(2)).expect("Sub");
        t.st.display_of(m).spectrograph_colours
    };
    let trace_colour = |r: &[Request]| {
        matches!(
            r,
            [Request::Call {
                cmd: Command::MeasColour {
                    meas: MeasId(1),
                    ..
                },
                ..
            }]
        )
    };
    let show = |t: &mut T, mode| {
        t.st.layout.view_mut(pane).expect("pane").modes.spectrum = mode;
    };
    show(&mut t, SpectrumMode::Spectrum);
    assert!(trace_colour(&t.key("Shift+C")));
    assert_eq!(colours(&t), Colormap::Viridis);
    show(&mut t, SpectrumMode::Spectrograph);
    let r = t.key("Shift+C");
    assert!(!trace_colour(&r));
    t.answer(&r);
    assert_eq!(colours(&t), Colormap::Magma);
    assert_eq!(t.last_toast(), "Sub: spectrograph colours: magma");
    let r = t.st.apply(Msg::Command(CommandId::PrevColour), &keys);
    t.answer(&r);
    assert_eq!(colours(&t), Colormap::Viridis);
    show(&mut t, SpectrumMode::Spectrograph3d);
    assert_eq!(t.st.scope(), crate::keys::Scope::Spectrograph3d);
    let r = t.key("Shift+C");
    t.answer(&r);
    assert_eq!(colours(&t), Colormap::Magma);
}

#[test]
fn the_old_dialog_keys_open_their_pages_and_ctrl_p_the_last_one() {
    let mut t = T::new();
    t.type_key("Shift+O", "O");
    assert_eq!(page(&t), Page::AudioIo);
    t.key("Escape");
    assert_eq!(t.st.overlay, Overlay::None);
    t.st.apply(Msg::Command(CommandId::InputSetup), &t.keys);
    assert_eq!(page(&t), Page::AudioIo);
    t.key("Escape");
    t.st.apply(Msg::Command(CommandId::Calibrations), &t.keys);
    assert_eq!(page(&t), Page::Calibration);
    t.key("Escape");
    // Ctrl+P opens the page last shown; Ctrl+PgDn / PgUp and Alt+digit move between pages.
    t.key("Ctrl+P");
    assert_eq!(page(&t), Page::Calibration);
    t.key("Ctrl+PageDown");
    assert_eq!(page(&t), Page::Leq);
    t.key("Ctrl+PageUp");
    t.key("Ctrl+PageUp");
    assert_eq!(page(&t), Page::AudioIo);
    t.key("Alt+6");
    assert_eq!(page(&t), Page::Connection);
    t.key("Alt+Right");
    assert_eq!(page(&t), Page::Rig);
    t.key("Alt+Right");
    assert_eq!(page(&t), Page::AudioIo, "wraps");
    t.key("Alt+Left");
    assert_eq!(page(&t), Page::Rig, "back, wrapping");
    t.key("Alt+1");
    t.key("Alt+7");
    assert_eq!(page(&t), Page::Rig, "the seventh page has its Alt digit");
    // Desktops take Ctrl+Tab: it steps no page.
    t.key("Ctrl+Tab");
    assert_eq!(page(&t), Page::Rig);
    // The mouse picks a page too; Ctrl+P again closes the view.
    t.st.apply(Msg::Settings(SettingsMsg::Page(Page::Display)), &t.keys);
    assert_eq!(page(&t), Page::Display);
    t.key("Ctrl+P");
    assert_eq!(t.st.overlay, Overlay::None);
}

#[test]
fn the_view_owns_the_keys_and_shift_esc_still_stops() {
    let mut t = T::new();
    t.pink_at(-20.0);
    t.key("Space");
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
    t.key("Ctrl+P");
    for k in ["Space", "Enter", "Up", "Down", "Shift+Up", "Left", "Right"] {
        let r = t.key(k);
        assert!(
            !r.iter().any(|x| matches!(
                x,
                Request::StimSettings(_) | Request::StimFire(_) | Request::StimStop
            )),
            "{k}: {r:?}"
        );
        assert_eq!(t.st.rig.stimulus.level, Dbfs(-20.0), "{k}");
    }
    assert!(t.st.overlay.settings().is_some());
    let r = t.key("Shift+Escape");
    assert!(r.iter().any(|x| matches!(x, Request::StimStop)), "{r:?}");
    assert!(
        t.st.overlay.settings().is_some(),
        "the stop leaves the view open"
    );
}

#[test]
fn lowering_the_max_level_goes_out_at_once_a_raise_needs_the_word() {
    let mut t = T::new();
    t.conn(mirror(with_ceiling(-30.0, -10.0, false)));
    t.st.apply(Msg::Command(CommandId::InputSetup), &t.keys);
    // The max level row is below the channels: ↑ from the first channel wraps to it.
    t.st.apply(Msg::Settings(SettingsMsg::Ceiling), &t.keys);
    assert!(settings(&t).on_ceiling);
    // Typed text goes to the row, R / M / S do not act.
    t.type_key("Minus", "-");
    t.text("40");
    let r = t.key("Enter");
    assert_eq!(ceiling_call(&r), Some((-40.0, false)));
    // Above the bound: refused here with where the bound comes from.
    t.text("-6");
    assert_eq!(ceiling_call(&t.key("Enter")), None);
    assert!(
        settings(&t)
            .ceiling
            .error
            .as_deref()
            .is_some_and(|e| e.contains("--max-level"))
    );
    // A refused value stays for correcting; Backspace takes it back.
    assert_eq!(settings(&t).ceiling.text, "-6");
    t.st.apply(Msg::Backspace, &t.keys);
    t.st.apply(Msg::Backspace, &t.keys);
    // A raise: the confirmation first; Esc keeps the level and the view.
    t.text("-20");
    assert_eq!(ceiling_call(&t.key("Enter")), None);
    assert!(settings(&t).ceiling.confirm.is_some());
    t.key("Escape");
    assert!(
        t.st.overlay.settings().is_some(),
        "Esc closed the confirmation only"
    );
    assert!(settings(&t).ceiling.confirm.is_none());
    t.text("-20");
    t.key("Enter");
    t.text("raise");
    let r = t.key("Enter");
    assert_eq!(ceiling_call(&r), Some((-20.0, true)));
    // Never while anything is armed.
    t.conn(mirror(with_ceiling(-30.0, -10.0, true)));
    t.text("-20");
    assert_eq!(ceiling_call(&t.key("Enter")), None);
    assert_eq!(
        settings(&t).ceiling.error.as_deref(),
        Some(ac2_scene::rig::RAISE_WHILE_LIVE)
    );
    // Lowering is never refused for that.
    for _ in 0..3 {
        t.st.apply(Msg::Backspace, &t.keys);
    }
    t.text("-35");
    assert_eq!(ceiling_call(&t.key("Enter")), Some((-35.0, false)));
}

/// A rig with no level stored starts at −50 dBFS: from there to the bound is one typed
/// value and the typed word on the Settings row, sent live (no restart).
#[test]
fn a_quiet_start_is_raised_to_the_bound_from_the_row() {
    let mut t = T::new();
    t.conn(mirror(with_ceiling(-50.0, -10.0, false)));
    t.st.apply(Msg::Command(CommandId::InputSetup), &t.keys);
    t.st.apply(Msg::Settings(SettingsMsg::Ceiling), &t.keys);
    t.type_key("Minus", "-");
    t.text("10");
    assert_eq!(ceiling_call(&t.key("Enter")), None);
    assert!(settings(&t).ceiling.confirm.is_some());
    t.text("raise");
    assert_eq!(ceiling_call(&t.key("Enter")), Some((-10.0, true)));
}

fn bound_call(r: &[Request]) -> Option<(f64, f64)> {
    r.iter().find_map(|r| match r {
        Request::Call {
            cmd:
                Command::GenCeilingBound(ac2_proto::GenCeilingBoundArgs {
                    ceiling_bound,
                    confirm,
                }),
            ..
        } => Some((ceiling_bound.0, confirm.0)),
        _ => None,
    })
}

/// The bound row under the max level: a typed level, the confirmation stating it, the
/// level typed again; what was typed goes to the daemon as typed, which refuses a mismatch
/// or a raise while a stimulus plays, and the refusal is shown.
#[test]
fn the_bound_is_typed_twice_and_the_daemon_decides() {
    let mut t = T::new();
    t.conn(mirror(with_ceiling(-30.0, -10.0, false)));
    t.st.apply(Msg::Command(CommandId::InputSetup), &t.keys);
    t.st.apply(Msg::Settings(SettingsMsg::Bound), &t.keys);
    assert!(settings(&t).on_ceiling && settings(&t).on_bound);
    assert!(settings(&t).bound.text.is_empty(), "nothing filled in");
    // Empty Enter says what to type.
    assert_eq!(bound_call(&t.key("Enter")), None);
    assert!(settings(&t).bound.error.is_some());
    t.type_key("Minus", "-");
    t.text("6");
    assert_eq!(bound_call(&t.key("Enter")), None);
    let g = t.st.daemon().expect("mirrored").generator.clone();
    let c = settings(&t).bound.confirm.clone().expect("asks");
    assert_eq!((c.from, c.to), (Dbfs(-10.0), Dbfs(-6.0)));
    let prompt = ac2_scene::rig::bound_prompt(&g, c.to);
    assert!(prompt.contains("−6.0 dBFS") && prompt.contains("every average restarts"));
    // Esc keeps the bound and the view.
    t.key("Escape");
    assert!(t.st.overlay.settings().is_some());
    assert!(settings(&t).bound.confirm.is_none());
    t.text("-6");
    t.key("Enter");
    t.text("-6");
    let r = t.key("Enter");
    assert_eq!(bound_call(&r), Some((-6.0, -6.0)));
    assert!(ceiling_call(&r).is_none(), "the max level stays");
    // The daemon's refusal is shown as said.
    let what = ac2_scene::rig::bound_changed(Dbfs(-10.0), Dbfs(-6.0));
    let why = "refused: stop the stimulus first: raising the bound reopens audio I/O";
    t.conn(ConnEvent::Reply {
        what: what.clone(),
        result: Err(why.into()),
    });
    assert_eq!(t.last_toast(), format!("{what}: {why}"));
    // Lowering below the max level asks the same, saying the max level goes down with it.
    t.text("-40");
    t.key("Enter");
    let c = settings(&t).bound.confirm.clone().expect("asks");
    assert!(ac2_scene::rig::bound_prompt(&g, c.to).contains("lowered to −40.0 dBFS"));
    t.text("-40");
    assert_eq!(bound_call(&t.key("Enter")), Some((-40.0, -40.0)));
}

#[test]
fn an_output_is_named_for_every_client_on_enter() {
    let mut t = T::new();
    open_outputs_row(&mut t);
    t.conn(ConnEvent::Devices(Ok(backends(true))));
    assert_eq!(dialog(&t).focus, Row::Output(0));
    t.type_key("N", "n");
    t.text("Main L");
    let r = t.key("Enter");
    let sent = r.iter().find_map(|r| match r {
        Request::Call {
            cmd: Command::StreamOutputs { outputs },
            what,
        } => Some((outputs.clone(), what.clone())),
        _ => None,
    });
    assert_eq!(
        sent,
        Some((
            vec![OutputSetup {
                channel: 0,
                label: Some("Main L".into())
            }],
            "output 1: named Main L (every client)".into()
        ))
    );
    // The mirror brings the label back: the row and the top bar's outputs say it.
    let mut s = daemon_state();
    s.outputs = vec![OutputSetup {
        channel: 0,
        label: Some("Main L".into()),
    }];
    t.conn(mirror(s));
    assert_eq!(dialog(&t).outputs[0].label(), "Main L");
    // ↓ drops an edit unsent; an empty label clears.
    t.type_key("N", "n");
    t.text("x");
    t.key("Down");
    assert_eq!(dialog(&t).edit, None);
    t.key("Up");
    t.type_key("N", "n");
    for _ in 0.."Main L".len() {
        t.st.apply(Msg::Backspace, &t.keys);
    }
    let r = t.key("Enter");
    assert!(r.iter().any(|r| matches!(r,
        Request::Call { cmd: Command::StreamOutputs { outputs }, .. }
            if outputs == &[OutputSetup { channel: 0, label: None }])));
}

#[test]
fn display_page_changes_apply_at_once_and_are_remembered() {
    let mut t = T::new();
    // The sweep view row sets the view of a sweep pane: one on screen.
    t.go(PaneKind::Distortion);
    t.key("Alt+1");
    t.key("Ctrl+P");
    t.st.apply(Msg::Settings(SettingsMsg::Page(Page::Display)), &t.keys);
    assert_eq!(page(&t), Page::Display);
    t.st.prefs_dirty = false;
    t.key("Right");
    assert_eq!(t.st.theme, ThemeName::Light);
    assert_eq!(t.st.prefs.theme, Some(ThemeName::Light));
    t.key("Down");
    t.key("Space");
    assert!(!t.st.prefs.key_hints);
    t.key("Down");
    assert_eq!(settings(&t).display, DisplayRow::WarningToasts);
    t.key("Right");
    assert!(!t.st.prefs.warning_toasts);
    t.key("Left");
    assert!(t.st.prefs.warning_toasts);
    t.key("Down");
    t.key("Right");
    assert_eq!(t.st.prefs.spl_hold_ms, Some(250));
    t.key("Down");
    assert_eq!(settings(&t).display, DisplayRow::EmberDecay);
    t.key("Right");
    assert!((t.st.prefs.ember_decay_s - 0.5).abs() < 1e-6);
    t.key("Left");
    assert!((t.st.prefs.ember_decay_s - 0.4).abs() < 1e-6);
    t.key("Down");
    assert_eq!(settings(&t).display, DisplayRow::EmberGlow);
    t.key("Right");
    assert_eq!(t.st.prefs.ember_glow, 1.5);
    t.key("Left");
    t.key("Left");
    assert_eq!(t.st.prefs.ember_glow, 0.75);
    t.st.prefs_dirty = false;
    let focus = t.focus_kind();
    t.key("Down");
    assert_eq!(settings(&t).display, DisplayRow::LeqStyle);
    t.key("Right");
    // The SPL pane's, the one the keys mean: there is one in the grid.
    let spl = t.st.lead(PaneKind::Spl).expect("an SPL pane");
    let leq = |t: &T| t.st.pane_modes(spl).leq;
    assert_eq!(leq(&t).style, ac2_scene::view::LeqStyle::Tiles);
    assert!(t.st.prefs_dirty);
    t.key("Down");
    t.key("Right");
    assert!(leq(&t).history);
    // A layout row leaves the pane's view and the focus as they were.
    assert_eq!(t.focus_kind(), focus);
    t.key("Down");
    assert_eq!(settings(&t).display, DisplayRow::LeqBars);
    assert!(t.st.prefs.bar_ease);
    t.key("Right");
    assert!(!t.st.prefs.bar_ease);
    t.key("Left");
    assert!(t.st.prefs.bar_ease);
    t.key("Down");
    assert_eq!(settings(&t).display, DisplayRow::LeqScale);
    assert!(t.st.prefs.shared_scale);
    t.key("Right");
    assert!(!t.st.prefs.shared_scale);
    assert_eq!(t.last_toast(), "Shared scale: each pane on its own");
    t.key("Left");
    assert!(t.st.prefs.shared_scale);
    t.key("Down");
    t.key("Right");
    assert_eq!(
        t.st.kind_modes(PaneKind::Spectrum).spectrum,
        ac2_scene::view::SpectrumMode::Spectrograph
    );
    t.key("Left");
    assert_eq!(
        t.st.kind_modes(PaneKind::Spectrum).spectrum,
        ac2_scene::view::SpectrumMode::Spectrum
    );
    t.key("Down");
    assert_eq!(settings(&t).display, DisplayRow::SpectrumGlide);
    assert!(t.st.prefs.spec_ease);
    t.st.prefs_dirty = false;
    t.key("Right");
    assert!(!t.st.prefs.spec_ease);
    assert!(t.st.prefs_dirty);
    t.key("Left");
    assert!(t.st.prefs.spec_ease);
    t.key("Down");
    assert_eq!(settings(&t).display, DisplayRow::Quality3d);
    t.key("Right");
    assert_eq!(
        t.st.prefs.quality_3d,
        ac2_scene::spectrograph_3d::Quality::Full
    );
    t.key("Left");
    assert_eq!(
        t.st.prefs.quality_3d,
        ac2_scene::spectrograph_3d::Quality::Auto
    );
    t.key("Down");
    assert_eq!(settings(&t).display, DisplayRow::SpikeCount3d);
    t.st.prefs_dirty = false;
    t.key("Right");
    assert_eq!(
        t.st.prefs.spike_count,
        ac2_scene::spectrograph_3d::SpikeCount::Half
    );
    assert!(t.st.prefs_dirty);
    t.key("Left");
    assert_eq!(
        t.st.prefs.spike_count,
        ac2_scene::spectrograph_3d::SpikeCount::Normal
    );
    t.key("Down");
    assert_eq!(settings(&t).display, DisplayRow::InvertDrag3d);
    assert!(t.st.prefs.invert_drag_3d);
    t.st.prefs_dirty = false;
    t.key("Right");
    assert!(!t.st.prefs.invert_drag_3d);
    assert!(t.st.prefs_dirty);
    t.key("Left");
    assert!(t.st.prefs.invert_drag_3d);
    t.key("Down");
    t.key("Right");
    assert_eq!(
        t.st.kind_modes(PaneKind::Distortion).sweep,
        ac2_scene::view::SweepMode::Ir(ac2_scene::view::IrMode::Linear)
    );
    t.key("Down");
    t.key("Right");
    assert_eq!(
        t.st.kind_modes(PaneKind::Distortion).distortion_unit,
        ac2_scene::view::DistortionUnit::Percent
    );
    t.key("Down");
    t.key("Right");
    assert_eq!(
        t.st.kind_modes(PaneKind::Transfer).coherence_placement,
        ac2_scene::view::CoherencePlacement::OverlayOnMagnitude
    );
    t.key("Down");
    assert_eq!(settings(&t).display, DisplayRow::ResolutionMarker);
    assert!(t.st.view.unresolved);
    t.key("Right");
    assert!(!t.st.view.unresolved && !t.st.prefs.resolution_marker);
    t.key("Left");
    assert!(t.st.view.unresolved && t.st.prefs.resolution_marker);
    t.key("Down");
    assert_eq!(settings(&t).display, DisplayRow::RangeBand);
    assert!(t.st.view.range_band);
    t.key("Right");
    assert!(!t.st.view.range_band && !t.st.prefs.range_band);
    t.key("Left");
    assert!(t.st.view.range_band && t.st.prefs.range_band);
    t.key("Down");
    assert_eq!(settings(&t).display, DisplayRow::SimHints);
    assert!(t.st.view.sim_hints);
    t.key("Right");
    assert!(!t.st.view.sim_hints && !t.st.prefs.sim_hints);
    t.key("Left");
    assert!(t.st.view.sim_hints && t.st.prefs.sim_hints);
    t.key("Down");
    assert_eq!(settings(&t).display, DisplayRow::PlateBackground);
    let solid = ac2_scene::plate::PlateBackground::Solid;
    assert_eq!(
        t.st.scene_theme().plate_alpha,
        ac2_scene::plate::SEE_THROUGH_ALPHA
    );
    t.st.prefs_dirty = false;
    t.key("Right");
    // Every plate of every pane: the one theme the scenes are drawn with.
    assert_eq!(t.st.prefs.plate_background, solid);
    assert_eq!(t.st.scene_theme().plate_alpha, 1.0);
    assert!(t.st.prefs_dirty);
    assert!(
        t.last_toast().starts_with("plate background solid"),
        "{}",
        t.last_toast()
    );
    t.key("Left");
    assert_eq!(
        t.st.scene_theme().plate_alpha,
        ac2_scene::plate::SEE_THROUGH_ALPHA
    );
    t.key("Down");
    assert_eq!(settings(&t).display, DisplayRow::CursorJump);
    assert_eq!(t.st.view.jump_prominence_db, 3.0);
    t.key("Right");
    assert_eq!(t.st.view.jump_prominence_db, 6.0);
    assert_eq!(t.st.prefs.jump_prominence_db, 6.0);
    t.key("Left");
    t.key("Left");
    assert_eq!(t.st.view.jump_prominence_db, 2.0);
    t.key("Right");
    t.key("Down");
    assert_eq!(settings(&t).display, DisplayRow::LevelAxes);
    let f = t.st.layout.focus;
    t.st.level_axes.pane_levels.insert(
        f,
        PaneLevels {
            transfer: ac2_scene::axis::Range { lo: -3.0, hi: 3.0 },
            ..PaneLevels::default()
        },
    );
    t.st.layout.view_mut(f).expect("pane").modes.ir.level_db =
        ac2_scene::axis::Range { lo: -40.0, hi: 0.0 };
    t.key("Enter");
    assert_eq!(t.st.pane_levels(f), PaneLevels::default());
    assert_eq!(
        t.st.pane_modes(f).ir.level_db,
        ac2_scene::view::IrAxes::DEFAULT_LEVEL_DB
    );
    assert!(t.st.prefs_dirty);
}

#[test]
fn recording_limit_is_this_apps_and_the_record_key_uses_it() {
    let mut t = T::new();
    t.key("Ctrl+P");
    t.key("Alt+4");
    assert_eq!(page(&t), Page::Recording);
    // Opening it asks the daemon where it records.
    t.text("90");
    t.key("Enter");
    assert_eq!(t.st.prefs.record_limit_min, Some(90));
    t.key("Escape");
    let r = t.st.apply(Msg::Command(CommandId::Record), &t.keys);
    let max = r.iter().find_map(|r| match r {
        Request::Call {
            cmd: Command::RecStart { request },
            ..
        } => Some(request.max_duration.0),
        _ => None,
    });
    assert_eq!(max, Some(5400.0));
}

#[test]
fn connection_page_asks_the_daemon_authorizes_and_revokes() {
    let mut t = T::new();
    t.key("Ctrl+P");
    let r = t.key("Alt+6");
    assert!(r.iter().any(|r| matches!(r, Request::ServerInfo)), "{r:?}");
    // Asked again while the page is shown.
    t.st.apply(
        Msg::Tick {
            now_s: 1.0,
            dt_s: 1.0,
        },
        &t.keys,
    );
    let r = t.st.apply(
        Msg::Tick {
            now_s: 2.5,
            dt_s: 1.5,
        },
        &t.keys,
    );
    assert!(r.iter().any(|r| matches!(r, Request::ServerInfo)), "{r:?}");
    let info = ac2_proto::samples::server_info();
    t.conn(ConnEvent::Server {
        what: None,
        result: Ok(Box::new(info.clone())),
    });
    let lines = settings(&t).connection.lines();
    assert_eq!(lines[7], ConnLine::Authorized("laptop".into()));
    // Enter on Reconnect; Enter on Connect… asks the app for the connect dialog.
    assert!(
        t.key("Enter")
            .iter()
            .any(|r| matches!(r, Request::Reconnect))
    );
    t.key("Down");
    t.key("Enter");
    assert!(t.st.want_connect_dialog);
    // The ac2d rows flip with the arrows, saved with the prefs.
    t.key("Down");
    assert!(t.st.prefs.daemon.start_local);
    t.key("Right");
    assert!(!t.st.prefs.daemon.start_local);
    assert!(t.st.prefs_dirty);
    t.key("Left");
    assert!(t.st.prefs.daemon.start_local);
    t.key("Down");
    if !crate::spawn::stop_forced() {
        t.key("Enter");
        assert!(!t.st.prefs.daemon.stop_on_quit);
    }
    // Delete twice revokes the focused client (past the network's three rows).
    for _ in 0..4 {
        t.key("Down");
    }
    assert!(t.key("Delete").is_empty());
    let r = t.key("Delete");
    assert!(r.iter().any(|r| matches!(r,
        Request::ServerCall { cmd: Command::AuthRevoke { name }, .. } if name == "laptop")));
    // A on a refused key (past the viewer and the admitted rig), a name and a role, Enter
    // authorizes it.
    for _ in 0..3 {
        t.key("Down");
    }
    t.type_key("A", "a");
    t.text("tablet viewer");
    let r = t.key("Enter");
    assert!(r.iter().any(|r| matches!(r,
        Request::ServerCall { cmd: Command::AuthAuthorize { name, .. }, .. } if name == "tablet")));
    // The answer to a change replaces the info; a failure leaves it and says why.
    t.conn(ConnEvent::Server {
        what: Some("client tablet authorized".into()),
        result: Err("invalid: client name \"tablet\" is already authorized".into()),
    });
    assert!(t.last_toast().contains("already authorized"));
    assert_eq!(settings(&t).connection.server, Some(Ok(info)));
}

/// The network of the rig's own daemon: Enter turns it off at once (the row said who it
/// cuts), on after a second Enter; a refusal is said on the page in the daemon's words; a
/// change made anywhere (`State.server`) asks for the info again at once.
#[test]
fn connection_page_switches_the_network() {
    let mut t = T::new();
    t.key("Ctrl+P");
    t.key("Alt+6");
    let info = ac2_proto::samples::server_info();
    t.conn(ConnEvent::Server {
        what: None,
        result: Ok(Box::new(info.clone())),
    });
    for _ in 0..4 {
        t.key("Down");
    }
    assert_eq!(settings(&t).connection.focused(), Some(ConnLine::Network));
    let r = t.key("Enter");
    assert!(
        r.iter().any(|r| matches!(
            r,
            Request::ServerCall {
                cmd: Command::ServerNetwork {
                    enabled: false,
                    bind: None,
                    port: None
                },
                ..
            }
        )),
        "{r:?}"
    );
    t.conn(ConnEvent::Server {
        what: Some("cannot turn the network off".into()),
        result: Err("Refused: the network is fixed by ac2d --listen tcp://eth0:47820".into()),
    });
    assert_eq!(
        settings(&t).connection.error.as_deref(),
        Some(
            "cannot turn the network off: Refused: the network is fixed by ac2d --listen tcp://eth0:47820"
        )
    );
    assert_eq!(settings(&t).connection.server, Some(Ok(info.clone())));

    // Off now: Enter asks, a second Enter turns it on.
    let mut off = ac2_proto::samples::server_info_off();
    off.interfaces = info.interfaces.clone();
    t.conn(ConnEvent::Server {
        what: Some("network turned off".into()),
        result: Ok(Box::new(off)),
    });
    assert_eq!(t.last_toast(), "network turned off");
    assert!(t.key("Enter").is_empty());
    let r = t.key("Enter");
    assert!(
        r.iter().any(|r| matches!(
            r,
            Request::ServerCall {
                cmd: Command::ServerNetwork { enabled: true, .. },
                ..
            }
        )),
        "{r:?}"
    );

    // Another client moved it: asked again before the 2 s poll is due.
    let mut st = t.st.daemon().expect("mirrored").clone();
    st.server.status = ac2_proto::model::NetStatusKind::Listening;
    t.conn(mirror(st));
    let r = t.st.apply(
        Msg::Tick {
            now_s: 0.1,
            dt_s: 0.1,
        },
        &t.keys,
    );
    assert!(r.iter().any(|r| matches!(r, Request::ServerInfo)), "{r:?}");
}

/// A rig reached over the network: its network is read, never switched from here.
#[test]
fn a_remote_rigs_network_has_no_switch() {
    let mut t = T::new();
    t.key("Ctrl+P");
    t.key("Alt+6");
    t.conn(ConnEvent::Server {
        what: None,
        result: Ok(Box::new(ac2_proto::samples::server_info_fixed())),
    });
    let p = &settings(&t).connection;
    assert!(!p.lines().contains(&ConnLine::Network));
    for _ in 0..8 {
        assert!(
            !t.key("Down")
                .iter()
                .chain(t.key("Enter").iter())
                .any(|r| matches!(r, Request::ServerCall { .. }))
        );
    }
}

/// One page holds the audio device and the channels; its title is the name every text uses.
#[test]
fn the_audio_and_channels_are_one_page() {
    assert_eq!(Page::ALL[0], Page::AudioIo);
    assert_eq!(Page::AudioIo.title(), crate::settings::AUDIO_IO);
    assert_eq!(Page::AudioIo.title(), "Audio I/O");
    let titles: Vec<&str> = Page::ALL.iter().map(|p| p.title()).collect();
    assert!(!titles.contains(&"Audio") && !titles.contains(&"Inputs & outputs"));
    // Palette lines are terse and never name a page by an old title.
    for c in CommandId::ALL {
        assert!(!c.title().contains("Inputs & outputs"), "{}", c.title());
    }
}

/// ↑/↓ walk the device rows, then the inputs, the outputs, the max level row, and wrap.
#[test]
fn up_down_walk_device_channels_then_the_max_level() {
    use crate::stream_dialog::Row;
    let mut t = T::new();
    t.conn(mirror(with_ceiling(-30.0, -10.0, false)));
    t.type_key("Shift+O", "O");
    t.conn(ConnEvent::Devices(Ok(backends(true))));
    let rows = settings(&t).stream.rows();
    let (ni, no) = (
        settings(&t).stream.inputs.len(),
        settings(&t).stream.outputs.len(),
    );
    assert!(ni > 0 && no > 0);
    let mut want = vec![Row::Backend, Row::Device, Row::OutputDevice];
    want.extend((0..ni).map(Row::Input));
    want.push(Row::AddRemote);
    want.extend((0..no).map(Row::Output));
    want.extend([Row::Rate, Row::Buffer]);
    assert_eq!(rows, want);
    // Shift+O lands on the input device.
    assert_eq!(settings(&t).stream.focus, Row::Device);
    assert!(!settings(&t).on_ceiling);
    use ac2_scene::stimulus::SignalRow;
    // The one row focused: the max level's, a stimulus signal row, else a stream row.
    let at = |t: &T| {
        let s = settings(t);
        (
            s.on_ceiling,
            s.signal.focus,
            (!s.on_ceiling && s.signal.at().is_none()).then_some(s.stream.focus),
        )
    };
    t.key("ArrowUp");
    assert_eq!(at(&t), (false, None, Some(Row::Backend)));
    let mut walked = vec![Row::Backend];
    for _ in 1..want.len() {
        t.key("ArrowDown");
        walked.extend(at(&t).2);
    }
    assert_eq!(walked, want);
    t.key("ArrowDown");
    assert_eq!(
        at(&t),
        (false, Some(SignalRow::Signal), None),
        "the signal row after the buffer"
    );
    use ac2_scene::stim_rows::StimRow;
    let app = |t: &T| settings(t).signal.app;
    t.key("ArrowDown");
    assert_eq!(
        app(&t),
        Some(StimRow::StopTransfers),
        "then this app's stop row"
    );
    t.key("ArrowDown");
    assert_eq!(app(&t), Some(StimRow::Level), "then the stimulus level");
    t.key("ArrowDown");
    assert_eq!(at(&t), (true, None, None), "then the max level row");
    assert!(!settings(&t).on_bound);
    assert_eq!(app(&t), None);
    t.key("ArrowDown");
    assert!(at(&t).0 && settings(&t).on_bound, "then the bound row");
    t.key("ArrowDown");
    assert_eq!(at(&t), (false, None, Some(Row::Backend)), "wraps");
    t.key("ArrowUp");
    assert!(
        at(&t).0 && settings(&t).on_bound,
        "↑ from the backend: the bound row"
    );
    t.key("ArrowUp");
    assert!(at(&t).0 && !settings(&t).on_bound, "then the max level row");
    t.key("ArrowUp");
    assert_eq!(app(&t), Some(StimRow::Level));
    t.key("ArrowUp");
    t.key("ArrowUp");
    assert_eq!(at(&t), (false, Some(SignalRow::Signal), None));
    t.key("ArrowUp");
    assert_eq!(at(&t), (false, None, Some(Row::Buffer)));
    // With a sine its frequency row stands between the signal row and the max level.
    t.key("ArrowDown");
    t.key("ArrowLeft");
    assert_eq!(t.st.rig.stimulus.generator, SignalKind::Sine);
    t.key("ArrowDown");
    assert_eq!(at(&t), (false, Some(SignalRow::Frequency), None));
    t.key("Tab");
    assert_eq!(app(&t), Some(StimRow::StopTransfers));
    t.key("Shift+Tab");
    assert_eq!(at(&t), (false, Some(SignalRow::Frequency), None));
    assert_eq!(page(&t), Page::AudioIo);
}

/// The commands that opened either old page open this one on their row.
#[test]
fn commands_open_the_page_on_their_row() {
    use crate::stream_dialog::Row;
    let mut t = T::new();
    t.st.apply(Msg::Command(CommandId::InputSetup), &t.keys);
    // The device's rows arrive after the page opens: the focus waits for them.
    assert_eq!(
        settings(&t).focus_want,
        Some(crate::settings::FocusWant::Inputs)
    );
    t.conn(ConnEvent::Devices(Ok(backends(true))));
    assert_eq!(page(&t), Page::AudioIo);
    assert_eq!(settings(&t).stream.focus, Row::Input(0));
    assert_eq!(settings(&t).focus_want, None);
    // Shift+O on the open view moves to the input device.
    t.key("Escape");
    t.type_key("Shift+O", "O");
    assert_eq!(page(&t), Page::AudioIo);
    assert_eq!(settings(&t).stream.focus, Row::Device);
    t.key("Escape");
    // The stimulus outputs' command opens the stimulus bar's menu, not the page.
    t.st.apply(Msg::Command(CommandId::StimulusOutputs), &t.keys);
    assert!(matches!(
        t.st.overlay,
        Overlay::Bar(BarEdit::Menu {
            menu: ac2_scene::stim_bar::BarMenu::Outputs,
            ..
        })
    ));
}

/// Shift+Tab goes back on every Settings page that Tab walks: the Recording, Display and
/// Connection pages (Rig: `state::tests::rig`).
#[test]
fn shift_tab_steps_back_on_the_settings_pages() {
    let mut t = T::new();
    t.key("Ctrl+P");
    t.st.apply(Msg::Settings(SettingsMsg::Page(Page::Display)), &t.keys);
    let first = settings(&t).display;
    t.key("Tab");
    t.key("Tab");
    assert_ne!(settings(&t).display, first);
    t.key("Shift+Tab");
    t.key("Shift+Tab");
    assert_eq!(settings(&t).display, first, "Display");

    t.st.apply(Msg::Settings(SettingsMsg::Page(Page::Recording)), &t.keys);
    let first = settings(&t).recording.focus;
    t.key("Tab");
    assert_ne!(settings(&t).recording.focus, first);
    t.key("Shift+Tab");
    assert_eq!(settings(&t).recording.focus, first, "Recording");

    t.key("Alt+6");
    assert_eq!(page(&t), Page::Connection);
    let first = settings(&t).connection.focused();
    t.key("Tab");
    assert_ne!(settings(&t).connection.focused(), first);
    t.key("Shift+Tab");
    assert_eq!(settings(&t).connection.focused(), first, "Connection");
}
