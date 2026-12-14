//! Reducer tests of the windows' keyboard: an open window owns ↑/↓, ←/→, the page keys,
//! Enter and Esc, and none of them reaches the stimulus; the stop chord stops from anywhere.

use super::*;
use crate::keys::STOP_ANYWHERE;
use ac2_proto::samples::OneGen;

/// Requests that touch the generator.
fn stimulus_requests(r: &[Request]) -> Vec<&Request> {
    r.iter()
        .filter(|x| {
            matches!(
                x,
                Request::StimArm { .. }
                    | Request::StimSettings(_)
                    | Request::StimFire(_)
                    | Request::StimStop
                    | Request::Sweep { .. }
            )
        })
        .collect()
}

/// Pink noise at −20 dBFS, playing.
fn firing(t: &mut T) {
    t.pink_at(-20.0);
    t.key("Space");
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
    t.key("Enter");
    t.conn(ConnEvent::Stimulus(StimEvent::Fired(taken())));
    super::stim_live::mirror_shown(t, true);
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Firing);
}

/// The generator fired is still playing, whether the bar shows it or, focus moved by the
/// window's own keys, another measurement's.
fn still_firing(t: &T) -> bool {
    t.st.rig.stimulus.phase == StimPhase::Firing
        || t.st
            .rig
            .due
            .gens
            .parked
            .values()
            .any(|k| k.phase == StimPhase::Firing)
}

/// The windows, each with how it opens on a daemon that has what it needs.
#[derive(Clone, Copy, Debug)]
enum Window {
    Help,
    Palette,
    Prompt,
    DelayPick,
    Form,
    Sweep,
    Stream,
    NewMeas,
    Calibrations,
    Electrical,
    Acoustic,
    Leq,
    NewLog,
    DeleteTrace,
    DeleteMeas,
}

const WINDOWS: [Window; 15] = [
    Window::Help,
    Window::Palette,
    Window::Prompt,
    Window::DelayPick,
    Window::Form,
    Window::Sweep,
    Window::Stream,
    Window::NewMeas,
    Window::Calibrations,
    Window::Electrical,
    Window::Acoustic,
    Window::Leq,
    Window::NewLog,
    Window::DeleteTrace,
    Window::DeleteMeas,
];

/// A connected daemon with a calibrated mic, an SPL meter with Leq data and a stored trace,
/// playing pink noise; then `w` opened.
fn with_window(w: Window) -> T {
    let mut t = T::new();
    let mut s = mm1_state(CurveChoice::Curve {
        label: "0°".into()
    });
    s.measurements.push(meas(4, "FOH SPL", spl_meter()));
    for c in &mut s.mics[0].curves {
        c.stated_sensitivity = Some(15.0);
    }
    s.traces = vec![stored(10, Some(1), 2)];
    t.conn(mirror(s));
    t.conn(leq_data(1, 100, 80.0, ac2_proto::frame::LeqFlags::NONE));
    firing(&mut t);
    let cmd = |t: &mut T, c: CommandId| {
        t.st.apply(Msg::Command(c), &t.keys);
    };
    match w {
        Window::Help => {
            t.key("H");
        }
        Window::Palette => {
            t.key("Ctrl+K");
        }
        Window::Prompt => {
            t.st.apply(Msg::Command(CommandId::InputMics), &t.keys.clone());
        }
        Window::DelayPick => {
            t.key("X");
            found(&mut t, DelayPick::FirstArrival, ambiguous());
        }
        Window::Form => cmd(&mut t, CommandId::NewTransfer),
        Window::Sweep => {
            t.type_key("Shift+S", "S");
        }
        Window::Stream => {
            open_dialog(&mut t, backends(true));
            super::stim_live::mirror_shown(&mut t, true);
        }
        Window::NewMeas => cmd(&mut t, CommandId::NewMeasurement),
        Window::Calibrations => cmd(&mut t, CommandId::Calibrations),
        Window::Electrical => {
            cmd(&mut t, CommandId::Calibrations);
            t.type_key("E", "e");
            assert!(cal_view(&t).electrical.is_some());
        }
        Window::Acoustic => {
            cmd(&mut t, CommandId::Calibrations);
            t.type_key("C", "c");
            assert!(cal_view(&t).acoustic.is_some());
        }
        Window::Leq => {
            t.type_key("Shift+L", "L");
        }
        Window::NewLog => {
            t.key("Alt+4");
            cmd(&mut t, CommandId::SplNewLog);
        }
        Window::DeleteTrace => {
            t.key("V");
            t.key("Delete");
        }
        Window::DeleteMeas => {
            t.key("Backspace");
        }
    }
    let open = matches!(
        (w, &t.st.overlay),
        (Window::Help, Overlay::Help)
            | (Window::Palette, Overlay::Palette(_))
            | (Window::Prompt, Overlay::Prompt(_))
            | (Window::DelayPick, Overlay::DelayPick(_))
            | (Window::Form | Window::Sweep, Overlay::Form(_))
            | (Window::NewMeas, Overlay::Choose(_))
            | (
                Window::Stream
                    | Window::Calibrations
                    | Window::Electrical
                    | Window::Acoustic
                    | Window::Leq,
                Overlay::Settings(_)
            )
            | (Window::NewLog, Overlay::NewLog(_))
    ) || match (w, &t.st.overlay) {
        (Window::DeleteTrace, Overlay::Delete(p)) => {
            matches!(p.target, crate::state::DeleteTarget::Trace(_))
        }
        (Window::DeleteMeas, Overlay::Delete(p)) => {
            matches!(p.target, crate::state::DeleteTarget::Meas(_))
        }
        _ => false,
    };
    assert!(open, "{w:?} did not open: {:?}", t.st.overlay);
    t
}

#[test]
fn a_window_owns_the_arrows_and_esc_closes_it_without_touching_the_stimulus() {
    for w in WINDOWS {
        let mut t = with_window(w);
        let level = t.st.rig.stimulus.level;
        for k in [
            "Up",
            "Down",
            "Shift+Up",
            "Shift+Down",
            "Left",
            "Right",
            "PageUp",
            "PageDown",
            "Home",
            "End",
        ] {
            let r = t.key(k);
            assert!(stimulus_requests(&r).is_empty(), "{w:?} {k}: {r:?}");
            assert_eq!(t.st.rig.stimulus.level, level, "{w:?} {k}");
            assert!(still_firing(&t), "{w:?} {k}");
        }
        assert_ne!(t.st.overlay, Overlay::None, "{w:?}: the keys closed it");
        let r = t.key("Esc");
        assert!(stimulus_requests(&r).is_empty(), "{w:?} Esc: {r:?}");
        assert!(still_firing(&t), "{w:?}");
        // A dialog over a view closes back to the view; the next Esc closes the view.
        if matches!(w, Window::Electrical | Window::Acoustic) {
            assert!(cal_view(&t).electrical.is_none() && cal_view(&t).acoustic.is_none());
            let r = t.key("Esc");
            assert!(stimulus_requests(&r).is_empty(), "{r:?}");
        }
        assert_eq!(t.st.overlay, Overlay::None, "{w:?}: Esc did not close it");
        // With nothing open Esc stops, as before.
        let r = t.key("Esc");
        assert!(matches!(r.as_slice(), [Request::StimStop]), "{w:?}: {r:?}");
    }
}

#[test]
fn the_stop_chord_stops_from_inside_every_window() {
    assert_eq!(Chord::parse("Shift+Esc"), Ok(STOP_ANYWHERE));
    for w in WINDOWS {
        let mut t = with_window(w);
        let before = std::mem::discriminant(&t.st.overlay);
        let r = t.key("Shift+Esc");
        assert!(matches!(r.as_slice(), [Request::StimStop]), "{w:?}: {r:?}");
        assert_eq!(t.st.rig.stimulus.phase, StimPhase::Stopping, "{w:?}");
        // It stops; it does not close what is open.
        assert_eq!(std::mem::discriminant(&t.st.overlay), before, "{w:?}");
    }
    // With nothing open too, and for another client's generator.
    let mut t = T::new();
    let mut s = daemon_state();
    s.generator.set_armed(true);
    s.generator.set_firing(true);
    s.generator.set_owner(Some(ClientId("other".into())));
    t.conn(mirror(s));
    let r = t.key("Shift+Esc");
    assert!(matches!(r.as_slice(), [Request::StimStop]), "{r:?}");
}

#[test]
fn space_and_enter_in_a_window_never_arm_or_fire() {
    // Armed, not firing: Enter in a window that does not use it must not fire, nor Space
    // arm. The help and the delay candidates let other keys through; never these.
    for w in [Window::Help, Window::DelayPick] {
        let mut t = with_window(w);
        t.key("Shift+Esc");
        t.conn(ConnEvent::Stimulus(StimEvent::Stopped(None)));
        let r = t.key("Space");
        assert!(stimulus_requests(&r).is_empty(), "{w:?}: {r:?}");
        assert_eq!(t.st.rig.stimulus.phase, StimPhase::Idle);
    }
    let mut t = with_window(Window::Help);
    t.key("Shift+Esc");
    t.conn(ConnEvent::Stimulus(StimEvent::Stopped(None)));
    t.remirror(|s| {
        s.generator.set_armed(false);
        s.generator.set_firing(false);
    });
    t.key("Esc");
    t.key("Space");
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
    t.key("H");
    // Enter closes the help; it does not fire.
    let r = t.key("Enter");
    assert!(stimulus_requests(&r).is_empty(), "{r:?}");
    assert_eq!(t.st.overlay, Overlay::None);
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Armed);
}

#[test]
fn help_scrolls_with_the_arrows_and_page_keys() {
    let mut t = with_window(Window::Help);
    assert_eq!(t.st.help_scroll, 0.0);
    t.key("Down");
    t.key("Down");
    assert_eq!(t.st.help_scroll, 2.0 * HELP_LINE);
    t.key("Up");
    assert_eq!(t.st.help_scroll, HELP_LINE);
    t.key("Up");
    t.key("Up");
    assert_eq!(t.st.help_scroll, 0.0, "never above the top");
    t.st.help_page = 300.0;
    t.key("PageDown");
    assert_eq!(t.st.help_scroll, 300.0);
    t.key("PageUp");
    assert_eq!(t.st.help_scroll, 0.0);
    t.key("End");
    assert!(t.st.help_scroll > 1e6, "the view clamps it to the end");
    t.key("Home");
    assert_eq!(t.st.help_scroll, 0.0);
    // Other keys keep working with the keys shown: T steps the focused plot's grid.
    let chrome = t.st.modes().chrome;
    t.key("T");
    assert_ne!(t.st.modes().chrome, chrome);
    assert_eq!(t.st.overlay, Overlay::Help);
    // Opened again, it starts at the top.
    t.key("Down");
    t.key("H");
    t.key("H");
    assert_eq!(t.st.help_scroll, 0.0);
}

#[test]
fn delay_candidates_are_chosen_with_the_arrows() {
    let mut t = with_window(Window::DelayPick);
    t.key("Down");
    t.key("Down");
    t.key("Up");
    let Overlay::DelayPick(c) = &t.st.overlay else {
        panic!("{:?}", t.st.overlay);
    };
    assert_eq!(c.selected, 1);
    let r = t.key("Enter");
    assert_eq!(inserted(&r), Some(DelayPick::Ranked { index: 1 }));
    assert!(stimulus_requests(&r).is_empty(), "{r:?}");
    assert_eq!(t.st.overlay, Overlay::None);
    // ↑ from the first wraps to the last.
    found(&mut t, DelayPick::FirstArrival, ambiguous());
    t.key("Up");
    let r = t.key("Enter");
    assert_eq!(inserted(&r), Some(DelayPick::Ranked { index: 2 }));
}

#[test]
fn palette_and_lists_page_and_wheel() {
    let mut t = with_window(Window::Palette);
    let n = match &t.st.overlay {
        Overlay::Palette(p) => p.entries(&t.keys, t.st.scope()).len(),
        o => panic!("{o:?}"),
    };
    let sel = |t: &T| match &t.st.overlay {
        Overlay::Palette(p) => p.selected,
        o => panic!("{o:?}"),
    };
    t.key("PageDown");
    assert_eq!(sel(&t), crate::palette::PALETTE_ROWS);
    t.key("End");
    assert_eq!(sel(&t), n - 1);
    t.key("Home");
    assert_eq!(sel(&t), 0);
    t.st.apply(Msg::Wheel { rows: 3 }, &t.keys);
    assert_eq!(sel(&t), 3);
    t.st.apply(Msg::Wheel { rows: -10 }, &t.keys);
    assert_eq!(sel(&t), 0);

    // The calibrations view: PageDown / End / Home move the focus without wrapping.
    let mut t = with_window(Window::Calibrations);
    let st = t.st.daemon().cloned().expect("state");
    let all = crate::cal_view::lines(&st);
    let lines = all.len();
    assert!(lines > 1);
    let at = |t: &T| cal_view(t).focus.index(&all);
    t.key("End");
    assert_eq!(at(&t), lines - 1);
    t.key("PageDown");
    assert_eq!(at(&t), lines - 1);
    t.key("Home");
    assert_eq!(at(&t), 0);
    t.key("PageUp");
    assert_eq!(at(&t), 0);
}

#[test]
fn closing_the_sweep_dialog_leaves_the_stimulus_alone() {
    // The dialog makes a sweep measurement; it never arms. Armed (noise) behind it: Esc
    // closes it and the noise stays armed.
    let mut t = T::new();
    t.pink_at(-30.0);
    t.key("Space");
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
    t.type_key("Shift+S", "S");
    assert!(matches!(&t.st.overlay, Overlay::Form(f) if f.kind == FormKind::Sweep));
    assert_eq!(FormKind::Sweep.close_note(), None);
    assert!(t.key("Esc").is_empty());
    assert_eq!(t.st.overlay, Overlay::None);
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Armed);
    // The Cancel button does the same.
    t.type_key("Shift+S", "S");
    assert!(t.st.apply(Msg::Form(FormMsg::Cancel), &t.keys).is_empty());
    assert_eq!(t.st.overlay, Overlay::None);

    // Playing: closing the dialog leaves it playing; the stop chord stops it.
    let mut t = with_window(Window::Sweep);
    let r = t.key("Esc");
    assert!(stimulus_requests(&r).is_empty(), "{r:?}");
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Firing);
    t.type_key("Shift+S", "S");
    let r = t.key("Shift+Esc");
    assert!(matches!(r.as_slice(), [Request::StimStop]), "{r:?}");
}

#[test]
fn a_window_over_the_panes_owns_the_mouse() {
    let mut t = T::new();
    assert!(!t.st.window_over_panes());
    t.key("H");
    assert!(t.st.window_over_panes());
    t.key("Esc");
    t.key("X");
    found(&mut t, DelayPick::FirstArrival, ambiguous());
    assert!(
        !t.st.window_over_panes(),
        "the candidates leave the plots to the mouse"
    );
}
