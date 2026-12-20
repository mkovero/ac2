//! Focus: the key hints follow the focused pane, it takes any pick and child row, and Tab
//! steps through the measurements.

use super::{hint_line, new_spectrum};
use crate::harness::{R, choose_after_open, connected, first_transfer, measuring, measuring_kept};
use ac2_proto::model::MeasKind;
use ac2_proto::topic::{Stream, Topic};
use ac2_proto::units::MeasId;
use ac2_scene::view::SpectrumMode;
use ac2_ui::forms::FormKind;
use ac2_ui::state::{AppState, Msg, Overlay};

/// From an empty daemon: the hint line follows the focused pane as the operator moves
/// around, H opens and closes every key, Shift+H turns the hints off and the palette turns
/// them on again.
#[test]
fn key_hints_follow_the_panes_from_an_empty_daemon() -> R {
    let (_daemon, mut d) = connected()?;
    d.synced()?;
    // Nothing set up yet: the transfer pane has the focus and its hints.
    let tf = hint_line(&d.st);
    assert_eq!(tf.first().map(String::as_str), Some("G/Shift+G view"));
    assert_eq!(tf.last().map(String::as_str), Some("H all keys"));
    // A stream and its transfer measurement, from the app.
    d.key("Shift+O");
    d.send(Msg::Text("O".into()));
    d.until("the device list", |s| {
        s.overlay
            .settings()
            .is_some_and(|x| x.stream.device_info().is_some())
    })?;
    d.key("Enter");
    choose_after_open(&mut d)?;
    first_transfer(&mut d)?;
    assert_eq!(hint_line(&d.st), tf);
    // Each pane its own line.
    d.key("Alt+2");
    let sp = hint_line(&d.st);
    assert!(sp.contains(&"P peaks".to_owned()), "{sp:?}");
    d.key("Alt+3");
    let ir = hint_line(&d.st);
    assert_eq!(ir.first().map(String::as_str), Some("G/Shift+G view"));
    d.key("Alt+4");
    let spl = hint_line(&d.st);
    assert_eq!(spl.first().map(String::as_str), Some("G/Shift+G view"));
    // A fifth pane, made a sweep pane (no sweep measurement here to drop on it).
    d.key("N");
    let f = d.st.layout.focus;
    if let Some(v) = d.st.layout.view_mut(f) {
        *v = ac2_ui::state::View::of(ac2_ui::state::PaneKind::Distortion);
    }
    assert_eq!(
        d.st.layout.focus_kind(),
        ac2_ui::state::PaneKind::Distortion
    );
    let sw = hint_line(&d.st);
    assert_eq!(sw.first().map(String::as_str), Some("Shift+S new sweep"));
    // The view keys are the same pair in the sweep's IR view (Shift+I).
    assert!(sw.contains(&"G/Shift+G view".to_owned()), "{sw:?}");
    d.key("Shift+I");
    let sw = hint_line(&d.st);
    assert!(sw.contains(&"G/Shift+G view".to_owned()), "{sw:?}");
    // H: every key, and closed again.
    d.key("H");
    assert_eq!(d.st.overlay, Overlay::Help);
    d.key("H");
    assert_eq!(d.st.overlay, Overlay::None);
    // Key hints off from the palette: no line anywhere, remembered.
    d.key("Ctrl+K");
    d.send(Msg::Text("key hints".into()));
    d.key("Enter");
    assert!(!d.st.prefs.key_hints);
    assert!(d.st.prefs_dirty);
    assert!(hint_line(&d.st).is_empty());
    d.key("Alt+1");
    assert!(hint_line(&d.st).is_empty());
    // The palette brings it back.
    d.key("Ctrl+K");
    d.send(Msg::Text("key hints".into()));
    d.key("Enter");
    assert!(d.st.prefs.key_hints);
    assert_eq!(hint_line(&d.st), tf);
    Ok(())
}

/// From an empty daemon: a transfer measurement and a spectrum; the spectrum opens beside
/// the focused pane, a row click only selects, and a row dropped on a pane turns it into
/// the row's kind, every other pane as it was.
#[test]
fn a_row_dropped_on_a_pane_turns_it_into_its_kind_from_an_empty_daemon() -> R {
    use ac2_ui::state::PaneKind::{Spectrum, Transfer};
    let (_daemon, mut d) = connected()?;
    d.synced()?;
    d.key("Shift+O");
    d.send(Msg::Text("O".into()));
    d.until("the device list", |s| {
        s.overlay
            .settings()
            .is_some_and(|x| x.stream.device_info().is_some())
    })?;
    d.key("Enter");
    choose_after_open(&mut d)?;
    first_transfer(&mut d)?;
    let tf = d.st.selected_meas().map(|m| m.id).ok_or("transfer")?;
    d.key("Ctrl+K");
    d.send(Msg::Text("new spectrum".into()));
    d.key("Enter");
    d.until(
        "the spectrum dialog",
        |s| matches!(&s.overlay, Overlay::Form(f) if f.kind == FormKind::Spectrum),
    )?;
    d.key("Enter");
    d.until("the spectrum measurement", |s| {
        s.measurements()
            .iter()
            .any(|m| matches!(m.config.kind, MeasKind::Spectrum { .. }))
    })?;
    let sp =
        d.st.measurements()
            .iter()
            .find(|m| matches!(m.config.kind, MeasKind::Spectrum { .. }))
            .map(|m| m.id)
            .ok_or("spectrum")?;
    // The spectrum opened on a screen of its own.
    assert_eq!(crate::common::visible(&d.st), [Spectrum]);
    assert_eq!(d.st.pane_meas(d.st.layout.focus).map(|m| m.id), Some(sp));
    // A row click selects; the transfer's row brings the panes its form laid out.
    d.send(Msg::SelectMeas(tf));
    assert_eq!(d.st.rig.selected, Some(tf));
    assert!(d.st.meas(tf).is_some_and(|m| m.layout.is_some()));
    let before = crate::common::visible(&d.st);

    // The spectrum's row dropped on the IR transfer pane turns it into a spectrum pane
    // showing it, the panes before it unchanged.
    let ir = *d
        .st
        .visible_panes()
        .iter()
        .filter(|p| d.st.layout.kind(**p) == Transfer)
        .nth(1)
        .ok_or("a second transfer pane")?;
    d.drop_meas(ir, sp);
    assert_eq!(d.st.layout.kind(ir), Spectrum);
    assert_eq!(d.st.pane_meas(ir).map(|m| m.id), Some(sp));
    assert_eq!(d.st.layout.focus, ir);
    // And the transfer's row dropped back: a transfer pane showing it.
    d.drop_meas(ir, tf);
    assert_eq!(crate::common::visible(&d.st), before);
    assert_eq!(d.st.pane_meas(ir).map(|m| m.id), Some(tf));
    Ok(())
}

/// From an empty daemon: a transfer measurement, a spectrum and an SPL meter made from the
/// app; Tab / Shift+Tab select them in the tree's order, wrapping; a row with panes of its
/// own brings them, any other changes no pane.
#[test]
fn tab_steps_through_the_measurements_from_an_empty_daemon() -> R {
    let (_daemon, mut d) = measuring()?;
    for (words, kind, is) in [
        (
            "new spectrum",
            FormKind::Spectrum,
            (|k: &MeasKind| matches!(k, MeasKind::Spectrum { .. })) as fn(&MeasKind) -> bool,
        ),
        ("new spl", FormKind::Spl, |k| {
            matches!(k, MeasKind::Spl { .. })
        }),
    ] {
        d.key("Ctrl+K");
        d.send(Msg::Text(words.into()));
        d.key("Enter");
        d.until(
            words,
            |s| matches!(&s.overlay, Overlay::Form(f) if f.kind == kind),
        )?;
        d.key("Enter");
        d.until("the new measurement", |s| {
            s.measurements().iter().any(|m| is(&m.config.kind))
        })?;
    }
    // Each opened on a screen of its own, stored as its own panes.
    d.until("each measurement's own panes stored", |s| {
        s.measurements().iter().all(|m| m.layout.is_some())
    })?;
    let id_of = |s: &AppState, is: fn(&MeasKind) -> bool| {
        s.measurements()
            .iter()
            .find(|m| is(&m.config.kind))
            .map(|m| m.id)
            .ok_or("measurement")
    };
    let tf = id_of(&d.st, |k| matches!(k, MeasKind::Transfer { .. }))?;
    let sp = id_of(&d.st, |k| matches!(k, MeasKind::Spectrum { .. }))?;
    let spl = id_of(&d.st, |k| matches!(k, MeasKind::Spl { .. }))?;
    // The tree lists the measurements in the order they were made.
    assert_eq!(d.st.tree_meas_order(), [tf, sp, spl]);

    d.send(Msg::SelectMeas(tf));
    // What each pane on screen is and shows.
    let shows = |s: &AppState| -> Vec<_> {
        s.visible_panes()
            .into_iter()
            .map(|p| (s.layout.kind(p), s.pane_meas(p).map(|m| m.id)))
            .collect()
    };
    let panes = shows(&d.st);
    // A transfer or spectrum measurement is two stops, its header and its live curve; the
    // SPL meter, with no live curve row, one.
    let steps = [
        (tf, true),
        (sp, false),
        (sp, true),
        (spl, false),
        (tf, false),
        (tf, true),
        (sp, false),
    ];
    // A row with panes of its own brings them; any other changes no pane.
    let mut panes = panes;
    for (i, (id, live)) in steps.into_iter().enumerate() {
        d.key("Tab");
        assert_eq!(d.st.rig.selected, Some(id), "Tab {i}");
        assert_eq!(d.st.live_row_selected(), live, "Tab {i}");
        assert_eq!(d.st.rig.selected_trace, None);
        if !live && d.st.meas(id).is_some_and(|m| m.layout.is_some()) {
            panes = shows(&d.st);
        }
        assert_eq!(shows(&d.st), panes, "Tab {i}");
    }
    // On the spectrum now; back round once, by the SPL meter.
    for (want, live) in [
        (tf, true),
        (tf, false),
        (spl, false),
        (sp, true),
        (sp, false),
    ] {
        d.key("Shift+Tab");
        assert_eq!(d.st.rig.selected, Some(want));
        assert_eq!(d.st.live_row_selected(), live);
    }
    Ok(())
}

/// A child row of the list — a live curve, a stored trace — brings its measurement's
/// screen, from an empty daemon: Spectrum 2 with a capture and panes of its own (a split),
/// then Spectrum 1 on both halves, which makes the panes nobody's. Spectrum 2's live row:
/// its own panes are back. Its stored trace row, with them up: the trace selected, no
/// pane changes.
#[test]
fn a_child_row_brings_its_measurements_panes_from_an_empty_daemon() -> R {
    let (_daemon, mut d) = measuring()?;
    let s1 = new_spectrum(&mut d, false)?;
    let s2 = new_spectrum(&mut d, true)?;
    // Spectrum 2's own screen (its one spectrum pane): Spectrum 1 dropped on it, split
    // side by side: halves A and B.
    d.send(Msg::SelectMeas(s2));
    let a = d.st.layout.focus;
    d.key("N");
    let b = d.st.layout.focus;
    d.drop_meas(a, s1);
    let shown = |s: &AppState| -> Vec<(Option<MeasId>, SpectrumMode)> {
        [a, b]
            .into_iter()
            .map(|p| (s.pane_meas(p).map(|m| m.id), s.pane_modes(p).spectrum))
            .collect()
    };
    // Spectrum 2 on B: captured (with its row chosen: a capture is of the selected
    // measurement), and given panes of its own (B to its spectrograph and back).
    d.drop_meas(b, s2);
    let topic = Topic::Data {
        meas: s2,
        stream: Stream::Spec,
    };
    d.until("Spectrum 2's spectrum", |s| {
        s.rig
            .data
            .as_ref()
            .is_some_and(|x| x.latest.get(&topic).is_some())
    })?;
    d.until("the split stored as Spectrum 2's own panes", |s| {
        s.meas(s2).and_then(|m| m.layout.as_ref()) == Some(&s.pane_layout())
    })?;
    d.send(Msg::SelectMeas(s2));
    assert_eq!(d.st.layout.focus, b, "Spectrum 2's row: B keeps the focus");
    d.key("Ctrl+1");
    d.until("Spectrum 2's capture", |s| {
        s.daemon().is_some_and(|x| {
            x.traces.iter().any(|t| {
                matches!(t.edit.owner, ac2_proto::model::TraceOwner::Meas { meas } if meas == s2)
            })
        })
    })?;
    let trace = d
        .st
        .daemon()
        .ok_or("the daemon")?
        .traces
        .iter()
        .find(|t| matches!(t.edit.owner, ac2_proto::model::TraceOwner::Meas { meas } if meas == s2))
        .map(|t| t.id)
        .ok_or("the capture")?;
    d.key("G");
    d.key("Shift+G");
    // Each step is a call of its own, the second held until the first is answered: the
    // daemon's copy is the screen's only once both are in.
    d.until("Spectrum 2's own panes", |s| {
        s.meas(s2).and_then(|m| m.layout.as_ref()) == Some(&s.pane_layout())
    })?;
    // B back on Spectrum 1; A (the left half) stepped to its spectrograph.
    d.drop_meas(b, s1);
    d.send(Msg::FocusPane(a));
    d.key("G");
    let before = [
        (Some(s1), SpectrumMode::Spectrograph),
        (Some(s1), SpectrumMode::Spectrum),
    ];
    assert_eq!(shown(&d.st), before);
    // Pane B clicked, then Spectrum 2's live row: its own panes come.
    d.send(Msg::FocusPane(b));
    let own = d.st.meas(s2).and_then(|m| m.layout.clone());
    assert_ne!(Some(d.st.pane_layout()), own, "Spectrum 1 on both halves");
    d.send(Msg::SelectLive(s2));
    d.pump();
    assert_eq!(d.st.rig.selected_live, Some(s2));
    assert_eq!(Some(d.st.pane_layout()), own, "the live row");

    // Spectrum 2's stored trace row: the trace selected, nothing moves.
    let panes = d.st.layout.clone();
    d.send(Msg::SelectTrace(trace));
    d.pump();
    assert_eq!(d.st.rig.selected_trace, Some(trace));
    assert_eq!(d.st.layout, panes, "the trace row");

    // Spectrum 2's header row: selected, its own panes on screen.
    d.send(Msg::SelectMeas(s2));
    assert_eq!(d.st.rig.selected, Some(s2));
    // The panes on screen are Spectrum 2's own, as the daemon keeps them once the drop's
    // edit has landed.
    d.until("the header row brings its panes", |s| {
        Some(s.pane_layout()) == s.meas(s2).and_then(|m| m.layout.clone())
    })?;
    Ok(())
}

/// From an empty daemon: two transfer measurements, each with a capture, the transfer pane
/// on the first. V and Shift+V step the selection across both captures (and the live stop)
/// as a click on their rows would: no pane moves or changes what it shows, the pane keeping
/// the first's group while the second's capture is selected.
#[test]
fn v_only_selects_from_an_empty_daemon() -> R {
    use ac2_proto::model::TraceOwner;
    use ac2_ui::state::PaneKind;
    let (_daemon, mut d) = measuring_kept()?;
    let first = d.st.selected_meas().map(|m| m.id).ok_or("measurement")?;
    d.key("Ctrl+K");
    d.send(Msg::Text("new transfer".into()));
    d.key("Enter");
    assert!(matches!(&d.st.overlay, Overlay::Form(f) if f.kind == FormKind::Transfer));
    d.key("Enter");
    d.until("the second measurement, running", |s| {
        s.measurements().len() == 2
            && s.selected_meas()
                .is_some_and(|m| m.id != first && m.running)
    })?;
    let second = d.st.selected_meas().map(|m| m.id).ok_or("second")?;
    // The level typed for the first is kept: arm and fire.
    d.arm()?;
    d.play()?;
    d.tf_frames(first, 336)?;
    d.tf_frames(second, 336)?;
    let owned = |s: &AppState, meas: MeasId| {
        s.daemon().and_then(|x| {
            x.traces
                .iter()
                .find(|t| t.edit.owner == TraceOwner::Meas { meas })
                .map(|t| t.id)
        })
    };
    for (meas, slot) in [(first, "Ctrl+1"), (second, "Ctrl+2")] {
        d.send(Msg::SelectMeas(meas));
        d.key(slot);
        d.until("the capture", |s| owned(s, meas).is_some())?;
    }
    let t1 = owned(&d.st, first).ok_or("first's capture")?;
    let t2 = owned(&d.st, second).ok_or("second's capture")?;
    // The transfer pane given the first by a drop.
    let tf = crate::common::pane(&d.st, PaneKind::Transfer);
    d.drop_meas(tf, first);
    d.pump();
    let layout = d.st.layout.clone();
    let panes = d.st.pane_layout();
    let mut seen = Vec::new();
    for key in ["V", "V", "V", "Shift+V", "Shift+V", "Shift+V"] {
        d.key(key);
        d.pump();
        assert_eq!(d.st.layout, layout, "{key} moved a pane");
        assert_eq!(d.st.pane_layout(), panes, "{key} changed a pane");
        assert_eq!(
            d.st.kind_meas(PaneKind::Transfer).map(|m| m.id),
            Some(first),
            "{key}: the transfer pane keeps the first"
        );
        seen.extend(d.st.rig.selected_trace);
    }
    assert!(seen.contains(&t1) && seen.contains(&t2), "{seen:?}");
    Ok(())
}
