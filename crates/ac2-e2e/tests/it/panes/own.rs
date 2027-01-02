//! Every pane draws its own measurement's group: another measurement's curves only when
//! compared (tagged `cmp`), Imported traces nowhere until moved under a measurement, an SPL
//! pane its own meter only.

use super::new_spectrum;
use crate::harness::{
    Driver, NAME, R, connected, measure_from_empty, measuring, measuring_kept, scene_texts,
};
use ac2_proto::model::{MeasKind, TraceOwner};
use ac2_proto::topic::{Stream, Topic};
use ac2_proto::units::{MeasId, TraceId};
use ac2_scene::primitives::Viewport;
use ac2_scene::theme::Theme;
use ac2_scene::trace::TraceKey;
use ac2_ui::forms::FormKind;
use ac2_ui::keys::Keymap;
use ac2_ui::state::{AppState, Msg, Overlay, PaneId, PaneKind};
use std::time::Instant;

const SIZE: Viewport = Viewport::new(2400.0, 900.0);

fn now() -> ac2_ui::scenes::Now {
    ac2_ui::scenes::Now {
        instant: Instant::now(),
        wall: ac2_proto::units::WallNs(0),
    }
}

/// The spectrum panes on screen, in reading order.
fn spectrum_panes(s: &AppState) -> Vec<PaneId> {
    s.visible_panes()
        .into_iter()
        .filter(|p| s.layout.kind(*p) == PaneKind::Spectrum)
        .collect()
}

/// The legend of spectrum pane `pane` as drawn.
fn spectrum_legend(s: &AppState, pane: PaneId) -> Vec<String> {
    ac2_ui::scenes::spectrum(s, pane, &Theme::dark(), SIZE, now()).legend_shown
}

/// The trace `meas` owns, once the daemon lists one.
fn owned_trace(s: &AppState, meas: MeasId) -> Option<TraceId> {
    s.daemon()?
        .traces
        .iter()
        .find(|t| t.edit.owner == TraceOwner::Meas { meas })
        .map(|t| t.id)
}

/// `trace` selected as a click on its legend row selects it: the panes stay as they are
/// (its row in the list would bring its measurement's own screen).
fn select(d: &mut Driver, trace: TraceId) {
    let p = d.st.layout.focus;
    d.send(Msg::LegendPick(p, TraceKey::Stored(trace)));
}

/// The selected trace moved under `to` with the move dialog (Shift+F2).
fn move_selected(d: &mut Driver, trace: TraceId, to: TraceOwner) -> R {
    select(d, trace);
    d.key("Shift+F2");
    let Overlay::Choose(c) = &mut d.st.overlay else {
        return Err(format!(
            "no move dialog: {:?}, selected {:?}, toasts {:?}",
            d.st.overlay, d.st.rig.selected_trace, d.st.toasts.list
        )
        .into());
    };
    c.index = c
        .owners
        .iter()
        .position(|o| *o == to)
        .ok_or("the owner among the choices")?;
    d.key("Enter");
    d.until("the trace moved", |s| {
        s.trace_meta(trace).is_ok_and(|m| m.edit.owner == to)
    })
}

/// A capture of `meas` with Ctrl+`slot`, its pane focused and the measurement selected,
/// once its spectrum has arrived.
fn capture(d: &mut Driver, meas: MeasId, slot: u8) -> R<TraceId> {
    let topic = Topic::Data {
        meas,
        stream: Stream::Spec,
    };
    d.until("a spectrum to capture", |s| {
        s.rig
            .data
            .as_ref()
            .is_some_and(|x| x.latest.get(&topic).is_some())
    })?;
    // Its legend row: selects it for the capture and changes no pane.
    let p = d.st.layout.focus;
    d.send(Msg::LegendPick(p, TraceKey::Live(meas)));
    d.key(&format!("Ctrl+{slot}"));
    d.until("the capture", |s| owned_trace(s, meas).is_some())?;
    owned_trace(&d.st, meas).ok_or_else(|| "the capture".into())
}

/// From an empty daemon, two spectrum measurements side by side, a capture each: each pane
/// draws its own measurement's curves only. C on the left one lists both measurements;
/// Spectrum 2 ticked, the left pane draws its curves tagged `cmp`. Its capture moved under
/// Imported is drawn on no pane (the pane's hint says it waits there); moved back it is
/// drawn again.
#[test]
fn two_spectra_each_draw_their_own_from_an_empty_daemon() -> R {
    let (_daemon, mut d) = measuring()?;
    let s1 = new_spectrum(&mut d, false)?;
    let s2 = new_spectrum(&mut d, true)?;
    // Spectrum 1 on the spectrum pane, split: Spectrum 2 on the right half.
    d.key("Alt+2");
    d.send(Msg::SelectMeas(s1));
    let f = d.st.layout.focus;
    d.drop_meas(f, s1);
    d.key("N");
    let right = d.st.layout.focus;
    d.drop_meas(right, s2);
    let [left, r] = spectrum_panes(&d.st)[..] else {
        return Err(format!("{:?}", spectrum_panes(&d.st)).into());
    };
    assert_eq!(r, right);
    let name =
        |s: &AppState, m: MeasId| s.meas(m).map(|m| m.config.name.clone()).unwrap_or_default();
    let (n1, n2) = (name(&d.st, s1), name(&d.st, s2));

    d.send(Msg::FocusPane(left));
    let t1 = capture(&mut d, s1, 1)?;
    d.send(Msg::FocusPane(right));
    let t2 = capture(&mut d, s2, 2)?;
    d.drop_meas(left, s1);
    d.drop_meas(right, s2);
    let label = |s: &AppState, t: TraceId| {
        s.trace_meta(t)
            .map(|m| m.edit.name.clone())
            .unwrap_or_default()
    };
    let (l1, l2) = (label(&d.st, t1), label(&d.st, t2));
    let names = |s: &AppState, p: PaneId| -> Vec<String> {
        spectrum_legend(s, p)
            .into_iter()
            .map(|e| e.split(" · ").next().unwrap_or_default().to_owned())
            .collect()
    };
    // Each pane its own live curve and capture (drawn once its data has arrived).
    d.until("each pane its own curves", |s| {
        names(s, left) == [n1.clone(), l1.clone()] && names(s, right) == [n2.clone(), l2.clone()]
    })?;

    // C on the left pane lists the measurements it can draw, its own first as the lead;
    // nothing is drawn until one is ticked. Spectrum 2 ticked: the left pane draws its live
    // curve and capture, tagged, and Spectrum 2's pane is as it was.
    d.send(Msg::FocusPane(left));
    d.key("C");
    let Overlay::Choose(c) = &mut d.st.overlay else {
        return Err(format!("no tick list: {:?}", d.st.overlay).into());
    };
    let labels: Vec<String> = c.choices.iter().map(|c| c.label.clone()).collect();
    assert_eq!(labels.len(), 2, "{labels:?}");
    assert!(labels[0].starts_with(&format!("✓ {n1}")), "{labels:?}");
    assert!(labels[0].ends_with("· lead"), "{labels:?}");
    assert!(labels[1].starts_with(&format!("  {n2}")), "{labels:?}");
    c.index = 1;
    assert_eq!(names(&d.st, left), [n1.clone(), l1.clone()]);
    d.key("Enter");
    d.key("Escape");
    d.until("Spectrum 2 drawn in the left pane", |s| {
        let legend = spectrum_legend(s, left);
        legend.iter().any(|e| e.starts_with(&format!("{l2} · cmp")))
            && legend.iter().any(|e| e.starts_with(&format!("{n2} · cmp")))
    })?;
    assert_eq!(names(&d.st, right), [n2.clone(), l2.clone()]);
    // Enter on its ticked row takes it out again.
    d.key("C");
    let Overlay::Choose(c) = &mut d.st.overlay else {
        return Err(format!("no tick list: {:?}", d.st.overlay).into());
    };
    c.index = 1;
    d.key("Enter");
    d.key("Escape");
    assert_eq!(names(&d.st, left), [n1.clone(), l1.clone()]);

    // Under Imported: on no pane, the hint says where it waits.
    select(&mut d, t2);
    move_selected(&mut d, t2, TraceOwner::Imported)?;
    d.drop_meas(left, s1);
    d.drop_meas(right, s2);
    for p in [left, right] {
        assert!(
            !names(&d.st, p).contains(&l2),
            "pane {p:?}: {:?}",
            names(&d.st, p)
        );
    }
    d.drop_meas(right, s2);
    let hint =
        d.st.empty_hint(right, &d.keys)
            .map(|h| h.text)
            .unwrap_or_default();
    assert!(
        hint.starts_with("1 trace under Imported is not on this pane"),
        "{hint}"
    );

    // Moved back under Spectrum 2: its pane draws it again.
    move_selected(&mut d, t2, TraceOwner::Meas { meas: s2 })?;
    d.drop_meas(right, s2);
    d.until("the capture on its pane again", |s| {
        names(s, right).contains(&l2)
    })?;
    assert!(
        !names(&d.st, left).contains(&l2),
        "{:?}",
        names(&d.st, left)
    );
    Ok(())
}

/// From an empty daemon, a transfer capture, then the measurement deleted keeping it: the
/// capture is under Imported, and the transfer pane, with no measurement to show, draws
/// nothing of it and says to make a measurement.
#[test]
fn a_transfer_pane_does_not_draw_imported_from_an_empty_daemon() -> R {
    let (_daemon, mut d) = measuring_kept()?;
    let tf =
        d.st.selected_meas()
            .map(|m| m.id)
            .ok_or("the measurement")?;
    d.key("Alt+1");
    let topic = Topic::Data {
        meas: tf,
        stream: Stream::Tf,
    };
    d.until("a transfer frame to capture", |s| {
        s.rig
            .data
            .as_ref()
            .is_some_and(|x| x.latest.get(&topic).is_some())
    })?;
    d.key("Ctrl+1");
    d.until("the capture", |s| owned_trace(s, tf).is_some())?;
    let trace = owned_trace(&d.st, tf).ok_or("the capture")?;
    d.send(Msg::SelectMeas(tf));
    d.key("Delete");
    let Overlay::Choose(c) = &d.st.overlay else {
        return Err(format!("{:?}", d.st.overlay).into());
    };
    assert_eq!(c.index, ac2_scene::meas_list::KEEP);
    d.key("Enter");
    d.until("the measurement gone, its capture under Imported", |s| {
        s.meas(tf).is_none()
            && s.trace_meta(trace)
                .is_ok_and(|m| m.edit.owner == TraceOwner::Imported)
    })?;
    let pane = crate::common::pane(&d.st, PaneKind::Transfer);
    assert!(
        !d.st.pane_shows_stored(pane),
        "the Imported capture is not drawn"
    );
    let legend: Vec<String> = ac2_ui::scenes::transfer(&d.st, pane, &Theme::dark(), SIZE, now())
        .legend
        .iter()
        .map(|e| e.name.clone())
        .collect();
    assert!(legend.is_empty(), "{legend:?}");
    // With no measurement left, the hint says to make one (a capture is moved under one).
    let hint =
        d.st.empty_hint(pane, &d.keys)
            .map(|h| h.text)
            .unwrap_or_default();
    assert!(hint.starts_with("No measurements — "), "{hint}");
    Ok(())
}

/// The open stream reopened with in 3 in it as a second mic: Shift+O, ↓ to its row, Space
/// and M, Enter. An SPL meter needs a mic, so two meters on two inputs need two of them.
fn second_mic(d: &mut Driver) -> R {
    use ac2_ui::stream_dialog::Row;
    d.key("Shift+O");
    d.send(Msg::Text("O".into()));
    d.until("the device list", |s| {
        s.overlay
            .settings()
            .is_some_and(|x| x.stream.device_info().is_some())
    })?;
    for _ in 0..16 {
        if d.st
            .overlay
            .settings()
            .is_some_and(|x| x.stream.focus == Row::Input(2))
        {
            break;
        }
        d.key("ArrowDown");
    }
    d.key("Space");
    d.key("M");
    d.until("in 3 a mic in the stream", |s| {
        s.overlay.settings().is_some_and(|x| {
            let r = &x.stream.inputs[2];
            r.in_stream && r.is_mic()
        })
    })?;
    d.key("Enter");
    d.until("the stream with three inputs", |s| {
        s.open_stream()
            .is_some_and(|o| o.config.input_channels == [0, 1, 2, crate::harness::OUT_1])
    })?;
    Ok(())
}

/// An SPL meter from the palette: on the first mic (in 2), or with `other` on the next
/// one (in 3, [`second_mic`]).
fn new_spl(d: &mut Driver, other: bool) -> R<MeasId> {
    let before: Vec<MeasId> = d.st.measurements().iter().map(|m| m.id).collect();
    let panes = d.st.visible_panes().len();
    let prev = d.st.rig.selected;
    d.key("Ctrl+K");
    d.send(Msg::Text("new spl".into()));
    d.key("Enter");
    d.until(
        "the SPL dialog",
        |s| matches!(&s.overlay, Overlay::Form(f) if f.kind == FormKind::Spl),
    )?;
    if other {
        d.key("ArrowRight");
    }
    d.key("Enter");
    d.until("the new SPL meter, running", |s| {
        s.measurements().iter().any(|m| {
            !before.contains(&m.id) && matches!(m.config.kind, MeasKind::Spl { .. }) && m.running
        })
    })?;
    let id =
        d.st.measurements()
            .iter()
            .find(|m| !before.contains(&m.id))
            .map(|m| m.id)
            .ok_or("the new SPL meter")?;
    super::close_opened_pane(d, panes, id, prev);
    Ok(id)
}

/// The texts SPL pane `pane` draws, or its placeholder when it draws nothing.
fn spl_texts(s: &AppState, pane: PaneId) -> Vec<String> {
    let keys = Keymap::default();
    ac2_ui::scenes::spl_pane(s, pane, &keys, &Theme::dark(), SIZE, now()).map_or_else(
        || vec![ac2_ui::scenes::spl_placeholder(s, pane, &keys)],
        |s| scene_texts(&s.scene),
    )
}

/// From an empty daemon, two SPL meters: the SPL pane shows its own meter only — hidden it
/// says so, stopped it keeps its own last reading, never the other meter's. Two meters side
/// by side: a new pane (N) and the other meter dragged onto it.
#[test]
fn two_spl_meters_side_by_side_by_drag_from_an_empty_daemon() -> R {
    let (_daemon, mut d) = measuring()?;
    second_mic(&mut d)?;
    let m1 = new_spl(&mut d, false)?;
    let m2 = new_spl(&mut d, true)?;
    let name =
        |s: &AppState, m: MeasId| s.meas(m).map(|m| m.config.name.clone()).unwrap_or_default();
    let (n1, n2) = (name(&d.st, m1), name(&d.st, m2));
    assert_ne!(n1, n2);
    let has = |t: &[String], n: &str| t.iter().any(|l| l.contains(n));
    // Meter 1's row: the screen it opened on, its one SPL pane.
    d.send(Msg::SelectMeas(m1));
    let pane = d.st.layout.focus;
    assert_eq!(d.st.layout.kind(pane), PaneKind::Spl);
    assert_eq!(d.st.pane_meas(pane).map(|m| m.id), Some(m1));
    d.until("meter 1 reading on its pane", |s| {
        let t = spl_texts(s, pane);
        has(&t, &n1) && !has(&t, &n2)
    })?;

    // Hidden: the pane says so, and does not show meter 2 instead.
    d.send(Msg::SelectMeas(m1));
    d.key("A");
    d.until("meter 1 hidden", |s| {
        s.meas(m1).is_some_and(|m| s.meas_hidden(m))
    })?;
    assert_eq!(
        spl_texts(&d.st, pane),
        [format!("{n1} hidden — A shows it")]
    );
    d.key("A");
    d.until("meter 1 shown again", |s| {
        s.meas(m1).is_some_and(|m| !s.meas_hidden(m)) && has(&spl_texts(s, pane), &n1)
    })?;

    // Stopped: still its own meter (its last reading, stopped), never meter 2's.
    d.send(Msg::FocusPane(pane));
    d.key("S");
    d.until("meter 1 stopped", |s| {
        s.meas(m1).is_some_and(|m| !m.running)
    })?;
    d.pump();
    let t = spl_texts(&d.st, pane);
    assert!(!has(&t, &n2), "{t:?}");
    assert!(
        has(&t, &n1) || t == [format!("{n1} stopped — S starts it")],
        "{t:?}"
    );
    d.key("S");
    d.until("meter 1 running", |s| s.meas(m1).is_some_and(|m| m.running))?;

    // A new pane beside it, meter 2 dropped on it: both read side by side.
    d.send(Msg::FocusPane(pane));
    d.key("N");
    let other = d.st.layout.focus;
    assert_ne!(other, pane);
    assert_eq!(d.st.layout.kind(other), PaneKind::Spl);
    d.drop_meas(other, m2);
    d.until("each pane its own meter", |s| {
        s.pane_meas(pane).map(|m| m.id) == Some(m1)
            && s.pane_meas(other).map(|m| m.id) == Some(m2)
            && {
                let (a, b) = (spl_texts(s, pane), spl_texts(s, other));
                has(&a, &n1) && !has(&a, &n2) && has(&b, &n2) && !has(&b, &n1)
            }
    })?;
    assert!(d.st.visible_panes().contains(&pane) && d.st.visible_panes().contains(&other));
    Ok(())
}

/// From an empty daemon, two sweep measurements with a run each, sweep A dropped on the
/// transfer measurement's sweep pane: that pane shows its own sweep's run even with the
/// other's selected.
#[test]
fn slow_the_distortion_pane_shows_its_own_sweep_from_an_empty_daemon() -> R {
    use crate::harness::sweep_from_the_dialog;
    let (_daemon, mut d) = connected()?;
    d.st.set_prefs(crate::common::grid_with_sweep_ui_prefs());
    measure_from_empty(&mut d)?;
    let tf = d.st.selected_meas().map(|m| m.id).ok_or("measurement")?;
    let run_a = sweep_from_the_dialog(&mut d)?;
    let sweep_a = d.st.sweep_meas().map(|m| m.id).ok_or("sweep A")?;
    let run_b = sweep_from_the_dialog(&mut d)?;
    let sweep_b = d.st.sweep_meas().map(|m| m.id).ok_or("sweep B")?;
    assert_ne!(sweep_a, sweep_b);
    // Each sweep opened on a screen of its own: the transfer measurement's row brings back
    // its grid, whose sweep pane is given sweep A by a drop.
    d.send(Msg::SelectMeas(tf));
    let pane = crate::common::pane(&d.st, PaneKind::Distortion);
    d.send(Msg::FocusPane(pane));
    d.drop_meas(pane, sweep_a);
    // Sweep B's run selected with the transfer pane focused (no row chosen, no pane moves):
    // the sweep pane keeps sweep A.
    d.send(Msg::FocusPane(crate::common::pane(
        &d.st,
        PaneKind::Transfer,
    )));
    select(&mut d, run_b);
    assert_eq!(d.st.rig.selected_trace, Some(run_b));
    assert_eq!(d.st.pane_meas(pane).map(|m| m.id), Some(sweep_a));
    assert_eq!(
        d.st.pane_sweep(pane).map(|(t, _)| t.meta.id),
        Some(run_a),
        "sweep A's pane: its own run, not the selected one of sweep B"
    );
    assert!(d.st.compared_sweeps(pane).is_empty());

    Ok(())
}

/// From an empty daemon: `Spectrum 2`'s row chosen and its spectrum pane split, so it has
/// panes of its own with two spectrum panes; `Spectrum 1` dropped on the right one. `Spectrum 1`'s row, then
/// `Spectrum 2`'s again: its panes come back with the right one still on `Spectrum 1`, and
/// `Spectrum 1` was never given them.
#[test]
fn a_drop_in_own_panes_comes_back_with_their_row_from_an_empty_daemon() -> R {
    let (_daemon, mut d) = measuring()?;
    let s1 = new_spectrum(&mut d, false)?;
    let s2 = new_spectrum(&mut d, true)?;
    d.key("Alt+2");
    d.send(Msg::SelectMeas(s2));
    let f = d.st.layout.focus;
    d.drop_meas(f, s2);
    d.key("N");
    d.until("Spectrum 2's own panes", |s| {
        s.meas(s2)
            .and_then(|m| m.layout.as_ref())
            .is_some_and(|l| *l == s.pane_layout())
    })?;
    let [_, right] = spectrum_panes(&d.st)[..] else {
        return Err(format!("{:?}", spectrum_panes(&d.st)).into());
    };
    d.drop_meas(right, s1);
    let shown = |s: &AppState| -> Vec<Option<MeasId>> {
        spectrum_panes(s)
            .into_iter()
            .map(|p| s.pane_meas(p).map(|m| m.id))
            .collect()
    };
    assert_eq!(
        shown(&d.st),
        [Some(s2), Some(s1)],
        "the pick: that pane alone"
    );
    assert_eq!(d.st.rig.selected, Some(s2), "a pick moves no selection");
    d.send(Msg::SelectMeas(s1));
    d.send(Msg::SelectMeas(s2));
    assert_eq!(d.st.rig.selected, Some(s2));
    assert_eq!(spectrum_panes(&d.st).len(), 2);
    assert_eq!(
        shown(&d.st),
        [Some(s2), Some(s1)],
        "the right pane keeps the pick"
    );
    // Spectrum 1's row brought its own screen in between (it opened on one), so the
    // focus is placed as any screen brought back places it, not kept on the right one.
    assert!(
        d.st.meas(s1)
            .and_then(|m| m.layout.as_ref())
            .is_some_and(|l| l.panes().len() == 1),
        "Spectrum 1 keeps the one pane it opened on"
    );
    Ok(())
}

/// From an empty daemon: two spectra, `Spectrum 2`'s row chosen and its pane split, the
/// right half stepped to the spectrograph, `Spectrum 1` picked on it and its level axis
/// zoomed. The app restarts (a new client on the same daemon) and chooses `Spectrum 2`'s
/// row: the pick and the zoom come back from the daemon, the zoom kept as frames arrive,
/// and the selection never left `Spectrum 2`'s row.
#[test]
fn picks_and_level_axes_come_back_to_a_restarted_app_from_an_empty_daemon() -> R {
    let (daemon, mut d) = measuring()?;
    let s1 = new_spectrum(&mut d, false)?;
    let s2 = new_spectrum(&mut d, true)?;
    d.key("Alt+2");
    d.send(Msg::SelectMeas(s2));
    let f = d.st.layout.focus;
    d.drop_meas(f, s2);
    d.key("N");
    let [_, right] = spectrum_panes(&d.st)[..] else {
        return Err(format!("{:?}", spectrum_panes(&d.st)).into());
    };
    d.send(Msg::FocusPane(right));
    d.key("G");
    d.key("G");
    d.drop_meas(right, s1);
    assert_eq!(
        d.st.rig.selected,
        Some(s2),
        "the pick leaves the row selected"
    );
    let before = d.st.level_range(right).ok_or("level axis")?;
    d.key("Ctrl+I");
    let zoomed = d.st.level_range(right).ok_or("level axis")?;
    assert_ne!(zoomed, before, "the zoom");
    assert_eq!(d.st.rig.selected, Some(s2));
    d.until("Spectrum 2's layout on the daemon", |s| {
        s.meas(s2)
            .and_then(|m| m.layout.as_ref())
            .is_some_and(|l| *l == s.pane_layout())
    })?;
    let saved = d.st.pane_layout();
    drop(d);

    let mut d = Driver::connect(daemon.client_config(NAME), &daemon.describe())?;
    d.synced()?;
    d.until("both spectra", |s| {
        s.meas(s1).is_some() && s.meas(s2).is_some()
    })?;
    d.send(Msg::SelectMeas(s2));
    assert_eq!(d.st.rig.selected, Some(s2));
    assert_eq!(d.st.pane_layout(), saved, "Spectrum 2's panes, as left");
    let [left, right] = spectrum_panes(&d.st)[..] else {
        return Err(format!("{:?}", spectrum_panes(&d.st)).into());
    };
    assert_eq!(d.st.pane_meas(left).map(|m| m.id), Some(s2));
    assert_eq!(d.st.pane_meas(right).map(|m| m.id), Some(s1), "the pick");
    assert_eq!(d.st.level_range(right), Some(zoomed), "the zoom");
    d.until("Spectrum 1's spectrograph filling", |s| {
        s.rig
            .folded
            .spectrographs
            .get(&s1)
            .is_some_and(|h| h.ring().iter().flatten().count() >= 10)
    })?;
    assert_eq!(
        d.st.level_range(right),
        Some(zoomed),
        "an operator's range is not refitted"
    );
    assert_eq!(
        d.st.rig.selected,
        Some(s2),
        "the selection stayed on the row"
    );
    drop(d);
    drop(daemon);
    Ok(())
}

/// From an empty daemon, two spectra side by side: B on the left changes only Spectrum 1's
/// style, the offset keys on the right only Spectrum 2's offset; Spectrum 2 ticked into the
/// left pane (C) draws there at its own offset. A client connecting afresh finds the styles,
/// the pane's entries (in Spectrum 1's own panes) and the offset kept by the daemon.
#[test]
fn display_settings_and_compare_lists_live_on_the_daemon_from_an_empty_daemon() -> R {
    use ac2_proto::model::SpectrumStyle;
    use ac2_proto::model::layout::{EntryRef, PaneContent};
    let (daemon, mut d) = measuring()?;
    let s1 = new_spectrum(&mut d, false)?;
    let s2 = new_spectrum(&mut d, true)?;
    d.key("Alt+2");
    d.send(Msg::SelectMeas(s1));
    let f = d.st.layout.focus;
    d.drop_meas(f, s1);
    d.key("N");
    let right = d.st.layout.focus;
    d.drop_meas(right, s2);
    let [left, _] = spectrum_panes(&d.st)[..] else {
        return Err(format!("{:?}", spectrum_panes(&d.st)).into());
    };
    let style = |s: &AppState, m: MeasId| {
        s.meas(m)
            .and_then(|m| m.config.kind.display().map(|d| d.style))
    };
    let name =
        |s: &AppState, m: MeasId| s.meas(m).map(|m| m.config.name.clone()).unwrap_or_default();
    let n2 = name(&d.st, s2);
    let before = style(&d.st, s2);

    d.send(Msg::FocusPane(left));
    d.drop_meas(left, s1);
    d.key("B");
    d.until("Spectrum 1 drawn as a line", |s| {
        style(s, s1) == Some(SpectrumStyle::Line)
    })?;
    assert_eq!(style(&d.st, s2), before, "Spectrum 2 keeps its style");

    d.send(Msg::FocusPane(right));
    d.key("Alt+Up");
    d.until("Spectrum 2 offset +1 dB", |s| s.meas_offset(s2) == 1.0)?;
    assert_eq!(d.st.meas_offset(s1), 0.0);

    // C on the left pane, Spectrum 2 ticked: the left pane, part of Spectrum 1's own panes,
    // stores it there.
    d.send(Msg::FocusPane(left));
    d.key("C");
    let Overlay::Choose(c) = &mut d.st.overlay else {
        return Err(format!("no tick list: {:?}", d.st.overlay).into());
    };
    c.index = c
        .choices
        .iter()
        .position(|c| c.label.trim_start().starts_with(&n2))
        .ok_or("Spectrum 2 in the tick list")?;
    d.key("Enter");
    d.key("Escape");
    let drawn = EntryRef::Group { meas: s2 };
    let stored = |s: &AppState| {
        s.meas(s1).and_then(|m| m.layout.clone()).is_some_and(|l| {
            l.panes().iter().any(|p| match &p.content {
                PaneContent::Curves { entries } => entries.iter().any(|e| e.what == drawn),
                _ => false,
            })
        })
    };
    d.until("Spectrum 2 stored in Spectrum 1's pane", stored)?;
    let at_offset = |s: &AppState, p: PaneId| {
        spectrum_legend(s, p)
            .iter()
            .any(|e| e.starts_with(&n2) && e.contains("offset +1.0 dB"))
    };
    d.until("Spectrum 2 at +1 dB in Spectrum 1's pane", |s| {
        at_offset(s, left)
    })?;
    drop(d);

    let mut d = Driver::connect(daemon.client_config(NAME), &daemon.describe())?;
    d.synced()?;
    assert_eq!(style(&d.st, s1), Some(SpectrumStyle::Line));
    assert_eq!(style(&d.st, s2), before);
    assert!(stored(&d.st), "the pane's entries kept by the daemon");
    assert_eq!(d.st.meas_offset(s2), 1.0);
    d.send(Msg::SelectMeas(s1));
    let p = spectrum_panes(&d.st)
        .into_iter()
        .find(|p| d.st.compared_into(*p).contains(&drawn))
        .ok_or("Spectrum 1's pane drawing Spectrum 2")?;
    d.until("Spectrum 2 at +1 dB after reconnecting", |s| {
        at_offset(s, p)
    })?;
    drop(d);
    drop(daemon);
    Ok(())
}

/// From an empty daemon, Spectrum 2 ticked into Spectrum 1's spectrograph. The app restarts
/// on the preferences it saved, the daemon running on: the same pane draws both, with no row
/// chosen, and the saved layout is unchanged.
#[test]
fn a_compared_curve_is_on_screen_after_an_app_restart_from_an_empty_daemon() -> R {
    use ac2_proto::model::layout::EntryRef;
    use ac2_ui::prefs::UiPrefs;
    let (daemon, mut d) = measuring()?;
    let s2 = new_spectrum(&mut d, true)?;
    let s1 = new_spectrum(&mut d, false)?;
    let name = d.st.meas(s2).map(|m| m.config.name.clone());
    let name = name.ok_or("Spectrum 2")?;
    d.send(Msg::SelectMeas(s1));
    let pane = d.st.layout.focus;
    d.key("G");
    d.key("C");
    let Overlay::Choose(c) = &mut d.st.overlay else {
        return Err(format!("no tick list: {:?}", d.st.overlay).into());
    };
    c.index = c
        .choices
        .iter()
        .position(|c| c.label.trim_start().starts_with(&name))
        .ok_or("the other spectrum in the tick list")?;
    d.key("Enter");
    d.key("Escape");
    let drawn = [EntryRef::Group { meas: s2 }];
    assert_eq!(d.st.compared_into(pane), drawn);
    let saved = d.st.prefs.clone();
    drop(d);

    let mut d = Driver::connect(daemon.client_config(NAME), &daemon.describe())?;
    d.st.set_prefs(UiPrefs::from_toml(&saved.to_toml())?);
    d.until("Spectrum 1 on its pane", |s| {
        s.pane_meas(pane).map(|m| m.id) == Some(s1)
    })?;
    assert_eq!(d.st.compared_into(pane), drawn);
    assert_eq!(d.st.prefs.layout, saved.layout);
    drop(d);
    drop(daemon);
    Ok(())
}
