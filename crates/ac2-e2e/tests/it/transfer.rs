//! Transfer measurements from the app: starting, stopping, the IR pane and delay changes.

use super::harness::{
    Driver, NAME, R, connected, measure_from_empty, measuring, measuring_kept,
    sweep_from_the_dialog,
};
use ac2_e2e::{Setup, sim_daemon};
use ac2_proto::FrameData;
use ac2_proto::model::MeasKind;
use ac2_proto::samples::OneGen;
use ac2_proto::topic::{Stream, Topic};
use ac2_scene::theme::Theme;
use ac2_ui::keys::CommandId;
use ac2_ui::state::{AppState, Msg, Overlay, StimPhase};
use std::time::{Duration, Instant};

/// An open window owns the keyboard: from an empty daemon, with the noise playing, the help
/// and the input setup take ↑/↓, the page keys and Esc and the noise plays on at its level;
/// the stop chord stops it from inside a window.
#[test]
fn windows_leave_the_stimulus_alone_and_the_stop_chord_stops_from_one() -> R {
    let (_daemon, mut d) = measuring()?;
    // The level typed there stays: arm and fire.
    d.arm()?;
    d.play()?;
    let level = d.st.rig.stimulus.level;
    let playing = |s: &AppState| {
        s.daemon()
            .is_some_and(|x| x.generator.firing() && x.generator.armed())
    };

    d.key("H");
    assert_eq!(d.st.overlay, Overlay::Help);
    for k in [
        "ArrowDown",
        "ArrowDown",
        "PageDown",
        "ArrowUp",
        "End",
        "Home",
    ] {
        d.key(k);
    }
    d.key("Escape");
    assert_eq!(d.st.overlay, Overlay::None);

    d.key("Ctrl+K");
    d.send(Msg::Text("input setup".into()));
    d.key("Enter");
    assert!(
        d.st.overlay
            .settings()
            .is_some_and(|s| s.page == ac2_ui::settings::Page::AudioIo),
        "{:?}",
        d.st.overlay
    );
    for k in ["ArrowDown", "ArrowUp", "PageDown", "Home", "Shift+ArrowUp"] {
        d.key(k);
    }
    d.key("Escape");
    assert_eq!(d.st.overlay, Overlay::None);

    // A while later the daemon still plays, at the level it was given.
    let end = Instant::now() + Duration::from_millis(600);
    while Instant::now() < end {
        d.pump();
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(playing(&d.st), "the windows touched the stimulus");
    assert_eq!(d.st.rig.stimulus.level, level);
    assert_eq!(d.st.rig.stimulus.phase, StimPhase::Firing);

    // The stop chord from inside a window: stopped, the window still open.
    d.key("H");
    d.key("Shift+Escape");
    assert_eq!(d.st.overlay, Overlay::Help);
    d.until("stopped by the stop chord", |s| {
        s.daemon()
            .is_some_and(|x| !x.generator.firing() && !x.generator.armed())
    })?;
    Ok(())
}

#[test]
fn simulated_rig_starts_measuring() -> R {
    let daemon = sim_daemon(Setup::Demo)?;
    let config = daemon.client_config(NAME);
    // ipc, as the app reaches the simulated rig it starts.
    assert!(config.endpoints.ctrl.starts_with("ipc://"), "{config:?}");

    let mut d = Driver::connect(config, &daemon.describe())?;
    d.synced()?;
    // Stream open as the rig is wired, "demo" running and selected: nothing to set up.
    let open = d.st.open_stream().cloned().ok_or("no stream")?;
    assert_eq!(open.config.input_channels, vec![0, 1]);
    assert_eq!(open.config.output_channels, 1);
    assert_eq!(
        open.config.loopback.map(|l| (l.output, l.input)),
        Some((0, 0))
    );
    let m = d.st.selected_meas().cloned().ok_or("nothing selected")?;
    assert_eq!(m.config.name, "demo");
    assert!(m.running);
    assert!(matches!(
        &m.config.kind,
        MeasKind::Transfer { config } if (config.reference_input, config.measurement_input) == (0, 1)
    ));
    // No pane follows the selection: the focused pane waits for a row dropped on it.
    let f = d.st.layout.focus;
    assert_eq!(
        d.st.empty_hint(f, &d.keys).map(|h| h.text).as_deref(),
        Some(ac2_scene::pane_edit::NOTHING_PICKED)
    );
    d.drop_meas(f, m.id);
    assert_eq!(d.st.empty_hint(f, &d.keys), None);

    d.fire()?;
    d.tf_frames(m.id, 336)?;
    d.stop()?;
    Ok(())
}

#[test]
fn empty_simulated_rig_measures_from_the_app() -> R {
    // As on real audio (no setup), but on the simulated rig.
    let (_daemon, _d) = measuring()?;
    Ok(())
}

/// The transfer pane's NO REFERENCE detail, while it shows.
fn no_reference(s: &AppState) -> Option<String> {
    let now = ac2_ui::scenes::Now {
        instant: Instant::now(),
        wall: ac2_proto::units::WallNs(0),
    };
    let size = ac2_scene::primitives::Viewport::new(1100.0, 600.0);
    ac2_ui::scenes::transfer(
        s,
        crate::common::pane(s, ac2_ui::state::PaneKind::Transfer),
        &Theme::dark(),
        size,
        now,
    )
    .banners
    .into_iter()
    .find(|b| b.text == "NO REFERENCE")
    .and_then(|b| b.detail)
}

/// From an empty daemon: with the transfer measurement running and nothing playing, NO
/// REFERENCE names the keys (Space arms, then Enter plays); with the noise playing for the
/// only transfer measurement, S stops
/// the measurement and the stimulus with it (faded and released as Esc does), and one toast
/// says both.
#[test]
fn stopping_the_last_transfer_stops_the_noise_from_the_app() -> R {
    use ac2_ui::state::PaneKind;
    let (_daemon, mut d) = measuring_kept()?;
    let m = d.st.selected_meas().cloned().ok_or("measurement")?;
    assert_eq!(d.st.layout.focus_kind(), PaneKind::Transfer);

    // Running with nothing playing: NO REFERENCE says which keys start the noise.
    d.until("the off reminder", |s| {
        no_reference(s).as_deref() == Some("stimulus off: Space arms, Enter starts it")
    })?;
    d.key("Space");
    d.until("armed and its reminder", |s| {
        s.rig.stimulus.phase == StimPhase::Armed
            && no_reference(s).as_deref() == Some("stimulus armed: Enter starts it")
    })?;
    d.key("Enter");
    d.until("pink playing", |s| {
        s.daemon().is_some_and(|x| {
            x.generator.firing()
                && x.generator.settings().map(|g| g.signal) == Some(ac2_proto::model::Signal::Pink)
        })
    })?;
    // Only what this stop says.
    d.st.toasts.list.clear();
    d.key("S");
    d.until("the measurement and the noise stopped", |s| {
        s.rig.stimulus.phase == StimPhase::Idle
            && s.meas(m.id).is_some_and(|x| !x.running)
            && s.daemon().is_some_and(|x| {
                !x.generator.firing() && !x.generator.armed() && x.generator.owner().is_none()
            })
    })?;
    let stopped = format!(
        "{} stopped · stimulus stopped (no transfer measurement left running)",
        m.config.name
    );
    d.until("the toast", |s| {
        s.toasts.list.iter().any(|t| t.text == stopped)
    })?;
    assert!(
        !d.st
            .toasts
            .list
            .iter()
            .any(|t| t.text == "stimulus stopped"),
        "said twice"
    );
    Ok(())
}

/// The IR pane from an empty daemon: the wheel zooms its time axis about the pointer, a drag
/// pans it, Ctrl+wheel zooms the amplitude, a click puts the cursor on the arrival and the
/// readout reads that sample of the IR as drawn.
#[test]
fn the_ir_pane_zooms_pans_and_reads_from_the_mouse() -> R {
    use ac2_scene::view::IrPane;
    use ac2_ui::state::IrNavMsg;
    let (_daemon, mut d) = measuring_kept()?;
    // The transfer measurement dropped on the IR pane.
    let tf = d.st.selected_meas().map(|m| m.id).ok_or("the transfer")?;
    d.key("Alt+3");
    let f = d.st.layout.focus;
    d.drop_meas(f, tf);
    // The level typed before is kept: Space arms, Enter fires.
    d.arm()?;
    d.play()?;
    // The rig's −6 dB path: an arrival of about 0.5 FS.
    d.until("an IR with its arrival", |s| {
        s.ir_frame_of(IrPane::Live)
            .is_some_and(|f| f.linear.iter().map(|x| x.abs()).fold(0.0, f32::max) > 0.3)
    })?;
    d.stop()?;
    let full = d.st.ir_extent(IrPane::Live).ok_or("extent")?;
    // Wheel up (about four notches) with the pointer on t = 0.
    d.send(Msg::IrNav(
        d.st.layout.focus,
        IrNavMsg::Zoom {
            about_ms: 0.0,
            factor: 4.0,
        },
    ));
    let r = d.st.modes().ir.time_ms.ok_or("zoomed")?;
    assert!((r.span() - full.full.span() / 4.0).abs() < 1e-9, "{r:?}");
    let frac = |r: ac2_scene::axis::Range| -r.lo / r.span();
    assert!((frac(r) - frac(full.full)).abs() < 1e-9, "t = 0 stays put");
    // A drag of a tenth of the width to the right shows earlier times.
    d.send(Msg::IrNav(
        d.st.layout.focus,
        IrNavMsg::Pan {
            ms: -r.span() / 10.0,
        },
    ));
    let p = d.st.modes().ir.time_ms.ok_or("panned")?;
    assert!((p.lo - (r.lo - r.span() / 10.0)).abs() < 1e-9, "{p:?}");
    d.send(Msg::IrNav(
        d.st.layout.focus,
        IrNavMsg::ValueZoom {
            about: Some(0.0),
            factor: 2.0,
        },
    ));
    let a = d.st.modes().ir.amplitude.ok_or("amplitude")?;
    assert!((a.lo + a.hi).abs() < 1e-9, "zoomed about 0: {a:?}");
    // A click at the arrival: the cursor on its sample, the readout that sample's value.
    d.send(Msg::IrNav(
        d.st.layout.focus,
        IrNavMsg::Cursor { t_ms: 0.0 },
    ));
    let now = ac2_ui::scenes::Now {
        instant: Instant::now(),
        wall: ac2_proto::units::WallNs(0),
    };
    let size = ac2_scene::primitives::Viewport::new(1100.0, 600.0);
    let s = ac2_ui::scenes::ir(
        &d.st,
        crate::common::ir_pane(&d.st),
        &d.keys,
        &Theme::dark(),
        size,
        now,
    );
    let cur = s.cursor.ok_or("no cursor")?;
    assert!(cur.t_ms.abs() <= full.dt_ms / 2.0 + 1e-9, "{cur:?}");
    let f = d.st.ir_frame_of(IrPane::Live).ok_or("frame")?;
    let i = ac2_scene::ir::extent(&f).nearest(0.0).ok_or("sample")?;
    let want = ac2_scene::format::amplitude_readout(f64::from(f.linear[i]));
    assert_eq!(cur.value, want);
    assert!(
        s.scene
            .layers
            .iter()
            .flat_map(|l| &l.labels)
            .any(|l| l.text == cur.lines()[1]),
        "the readout is drawn"
    );
    Ok(())
}

/// The measurement's own delay from the keys: Ctrl+. a sample later, Alt+, a tenth earlier.
/// The daemon keeps the averages, so the very next frames carry the new delay with the
/// 1 kHz column still valid (never back to settling), and the measurement list shows the
/// delay to the microsecond.
#[test]
fn delay_nudges_from_the_keys_keep_the_curve() -> R {
    let (_daemon, mut d) = measuring_kept()?;
    let m = d.st.selected_meas().cloned().ok_or("measurement")?;
    // The level typed there stays: arm and fire.
    d.arm()?;
    d.play()?;
    d.tf_frames(m.id, 336)?;
    let applied = |s: &AppState| {
        s.selected_meas()
            .and_then(|m| s.delay(m.id))
            .map(|d| (d.applied.0, d.applied_samples))
    };
    let (_, before) = applied(&d.st).ok_or("delay")?;
    for k in ["Ctrl+.", "Ctrl+.", "Ctrl+.", "Alt+,"] {
        d.key(k);
    }
    let want = before + 2.9;
    d.until("the nudged delay", |s| {
        applied(s).is_some_and(|(_, n)| (n - want).abs() < 1e-6)
    })?;
    let (secs, _) = applied(&d.st).ok_or("delay")?;
    let rate = f64::from(d.st.open_stream().ok_or("stream")?.sample_rate_hz);
    assert!((secs - want / rate).abs() < 1e-12);
    assert_eq!(
        ac2_scene::format::delay(secs),
        format!("{:.3} ms", want / rate * 1000.0)
    );
    let topic = Topic::Data {
        meas: m.id,
        stream: Stream::Tf,
    };
    d.until("a frame at the new delay, 1 kHz still valid", |s| {
        s.rig.data.as_ref().is_some_and(|x| {
            x.latest.get(&topic).is_some_and(|f| match &f.frame.data {
                FrameData::Tf(tf) => {
                    (tf.meta.delay.0 - secs).abs() < 1e-12
                        && tf.validity[336] == ac2_proto::frame::ValidityMask::NONE
                }
                _ => false,
            })
        })
    })?;
    assert!(
        d.st.toasts
            .list
            .iter()
            // The total depends on whether the mirror caught up between the keys.
            .any(|t| t.text.contains(": delay −0.1 sample → ")),
        "{:?}",
        d.st.toasts.list.iter().map(|t| &t.text).collect::<Vec<_>>()
    );
    d.stop()?;
    Ok(())
}

/// The transfer pane as drawn now.
fn transfer_scene(s: &AppState) -> ac2_scene::tf::TfScene {
    let now = ac2_ui::scenes::Now {
        instant: Instant::now(),
        wall: ac2_proto::units::WallNs(0),
    };
    let size = ac2_scene::primitives::Viewport::new(1100.0, 600.0);
    ac2_ui::scenes::transfer(
        s,
        crate::common::pane(s, ac2_ui::state::PaneKind::Transfer),
        &Theme::dark(),
        size,
        now,
    )
}

/// The transfer pane as drawn: each curve's wrapped phase at its column nearest `f` Hz, and
/// its legend. Curves sit on different grids (a sweep run's is not the live transfer grid),
/// so the column is looked up per curve by frequency.
fn drawn_phase(s: &AppState, f: f64) -> Vec<(ac2_scene::trace::TraceKey, f64, String)> {
    let sc = transfer_scene(s);
    sc.traces
        .iter()
        .map(|t| {
            let legend = sc
                .legend
                .iter()
                .find(|l| l.key == t.key)
                .map_or(String::new(), |l| l.text.clone());
            let col = t
                .freqs
                .iter()
                .enumerate()
                .min_by(|a, b| (a.1 / f).log2().abs().total_cmp(&(b.1 / f).log2().abs()))
                .map_or(0, |(i, _)| i);
            (t.key, t.phase_wrapped_deg[col], legend)
        })
        .collect()
}

/// The transfer pane's drawn curve `k`: its column frequencies and wrapped phases.
fn drawn_curve(s: &AppState, k: ac2_scene::trace::TraceKey) -> (Vec<f64>, Vec<f64>) {
    let sc = transfer_scene(s);
    sc.traces
        .iter()
        .find(|t| t.key == k)
        .map(|t| (t.freqs.clone(), t.phase_wrapped_deg.clone()))
        .unwrap_or_default()
}

/// The rotation the transfer pane applies to curve `k`'s phase, seconds.
fn drawn_shift(s: &AppState, k: ac2_scene::trace::TraceKey) -> Option<f64> {
    let sc = transfer_scene(s);
    sc.traces.iter().find(|t| t.key == k).map(|t| t.shift_s)
}

/// How far a curve's phase moved between two drawings, less the rotation a step of `samples`
/// should give (360°·f·samples/fs): the median over 500 Hz – 2 kHz. The simulated rig's
/// measured path is 240 samples later than its reference and the measurement's delay is left
/// at 0, so that offset sits uncompensated inside each analysis window (coherence ≈ 0.96 at
/// full rate) and a column's phase scatters by a few degrees from frame to frame: one column
/// alone cannot judge the step, the median over a band can.
fn rotation_residual(
    before: &(Vec<f64>, Vec<f64>),
    after: &(Vec<f64>, Vec<f64>),
    samples: f64,
    rate: f64,
) -> f64 {
    let wrap = |x: f64| (x + 180.0).rem_euclid(360.0) - 180.0;
    let mut r: Vec<f64> = before
        .0
        .iter()
        .zip(before.1.iter().zip(&after.1))
        .filter(|(f, (a, b))| (500.0..=2000.0).contains(*f) && a.is_finite() && b.is_finite())
        .map(|(f, (a, b))| wrap(b - a - 360.0 * f * samples / rate))
        .collect();
    assert!(r.len() > 20, "{} columns in 500 Hz – 2 kHz", r.len());
    r.sort_by(f64::total_cmp);
    r[r.len() / 2]
}

fn phase_of(v: &[(ac2_scene::trace::TraceKey, f64, String)], k: ac2_scene::trace::TraceKey) -> f64 {
    v.iter().find(|x| x.0 == k).map_or(f64::NAN, |x| x.1)
}

/// The operator's case from an empty daemon: a running transfer measurement whose live
/// curve is the phase reference, a capture of it and a sweep run on the same pane. Ctrl+.
/// steps of the measurement's delay move its live curve the way `.` moves a stored trace
/// (both later: phase leads more, e^{+jωΔ}), and neither stored curve moves at all, though
/// the moved curve is the reference. Stopped, the keys say why they do nothing.
#[test]
fn slow_a_measurement_delay_step_moves_only_its_live_curve() -> R {
    use ac2_scene::trace::TraceKey;
    use ac2_ui::state::PaneKind;
    let (_daemon, mut d) = connected()?;
    // A sweep pane of its own beside the transfer pane: the dialog's sweep goes there
    // (Alt+5) and leaves the transfer pane (Alt+1) as it is.
    d.st.set_prefs(crate::common::grid_with_sweep_ui_prefs());
    measure_from_empty(&mut d)?;
    let m = d.st.selected_meas().cloned().ok_or("measurement")?;
    let run = sweep_from_the_dialog(&mut d)?;
    d.key("Alt+1");
    let f = d.st.layout.focus;
    d.drop_meas(f, m.id);
    // The drop leaves the selection on the sweep; the measurement's row selects it.
    d.send(Msg::SelectMeas(m.id));
    assert_eq!(d.st.rig.selected, Some(m.id));
    let running = |s: &AppState| {
        s.daemon()
            .is_some_and(|x| x.measurements.iter().any(|y| y.id == m.id && y.running))
    };
    if !running(&d.st) {
        d.send(Msg::Command(CommandId::StartStop));
    }
    d.until("running", |s| {
        s.daemon()
            .is_some_and(|x| x.measurements.iter().any(|y| y.id == m.id && y.running))
    })?;
    // The level typed before stays: arm and fire.
    d.arm()?;
    d.play()?;
    d.tf_frames(m.id, 336)?;
    d.renewed(m.id)?;
    d.send(Msg::Command(CommandId::Slot1));
    d.until("the capture in slot 1", |s| {
        s.daemon()
            .is_some_and(|x| x.traces.iter().any(|t| t.edit.slot == Some(1)))
    })?;
    let cap =
        d.st.daemon()
            .and_then(|x| x.traces.iter().find(|t| t.edit.slot == Some(1)))
            .map(|t| t.id)
            .ok_or("capture")?;
    d.until("the capture's data", |s| s.rig.traces.contains_key(&cap))?;
    d.until("the run's data", |s| s.rig.traces.contains_key(&run))?;
    let live = TraceKey::Live(m.id);
    let before = drawn_phase(&d.st, 1000.0);
    let live_before = drawn_curve(&d.st, live);
    let legend = |v: &[(TraceKey, f64, String)], k| {
        v.iter()
            .find(|x| x.0 == k)
            .map_or(String::new(), |x| x.2.clone())
    };
    assert!(legend(&before, live).contains("· ref"), "{before:?}");
    let applied = |s: &AppState| s.delay(m.id).map(|d| d.applied_samples);
    let a0 = applied(&d.st).ok_or("delay")?;
    for _ in 0..10 {
        d.key("Ctrl+.");
    }
    let want = a0 + 10.0;
    let topic = Topic::Data {
        meas: m.id,
        stream: Stream::Tf,
    };
    let rate = f64::from(d.st.open_stream().ok_or("stream")?.sample_rate_hz);
    d.until("a frame at the new delay", |s| {
        s.rig.data.as_ref().is_some_and(|x| {
            x.latest.get(&topic).is_some_and(|f| match &f.frame.data {
                FrameData::Tf(tf) => (tf.meta.delay.0 - want / rate).abs() < 1e-9,
                _ => false,
            })
        })
    })?;
    let after = drawn_phase(&d.st, 1000.0);
    let live_after = drawn_curve(&d.st, live);
    let wrap = |x: f64| (x + 180.0).rem_euclid(360.0) - 180.0;
    // Ten samples later the curve leads by 360°·f·10/fs at every frequency (75° at 1 kHz).
    let off = rotation_residual(&live_before, &live_after, 10.0, rate);
    assert!(
        off.abs() < 2.0,
        "live moved {off:+.1}° off its expected rotation — before {before:?} after {after:?}"
    );
    let k = TraceKey::Stored(cap);
    assert_eq!(
        phase_of(&after, k).to_bits(),
        phase_of(&before, k).to_bits(),
        "{k:?} moved: before {before:?} after {after:?}"
    );
    assert!(legend(&after, live).contains("· ref"), "{after:?}");
    let tag = ac2_scene::format::from_arrival(10.0 / rate).ok_or("an offset")?;
    assert!(legend(&after, live).contains(&tag), "{tag}: {after:?}");
    // A capture now carries the steps as its display nudge and is drawn where the live
    // curve is, once its averages hold the new delay.
    d.renewed(m.id)?;
    d.send(Msg::Command(CommandId::Slot2));
    d.until("the capture in slot 2", |s| {
        s.daemon()
            .is_some_and(|x| x.traces.iter().any(|t| t.edit.slot == Some(2)))
    })?;
    let cap2 =
        d.st.daemon()
            .and_then(|x| x.traces.iter().find(|t| t.edit.slot == Some(2)))
            .ok_or("capture 2")?
            .clone();
    assert!(
        (cap2.edit.delay_nudge.0 - 10.0 / rate).abs() < 1e-12,
        "{:?}",
        cap2.edit
    );
    d.until("the second capture's data", |s| {
        s.rig.traces.contains_key(&cap2.id)
    })?;
    // The capture holds the average at the command's instant; the live curve drawn now is
    // a later average, and one column of it wanders several degrees per frame (a 1 kHz
    // column moved 3–4° within 40 ms of a capture). So the drawing rule is checked exactly
    // (the same rotation on both curves) and the curves by their median over 500 Hz – 2 kHz,
    // which stays within about 0.5° of the capture for seconds: a capture drawn even half a
    // sample off the live curve (3.75° at 1 kHz) fails it.
    let (s_cap, s_live) = (
        drawn_shift(&d.st, TraceKey::Stored(cap2.id)).ok_or("the capture drawn")?,
        drawn_shift(&d.st, live).ok_or("the live curve drawn")?,
    );
    assert!(
        (s_cap - s_live).abs() < 1e-12,
        "the capture is rotated {s_cap} s, the live curve {s_live} s"
    );
    let off = rotation_residual(
        &drawn_curve(&d.st, live),
        &drawn_curve(&d.st, TraceKey::Stored(cap2.id)),
        0.0,
        rate,
    );
    assert!(
        off.abs() < 1.0,
        "capture drawn {off:+.2}° off the live curve"
    );
    // The same direction as `.` on the stored capture: a 0.1 ms step leads by 36°.
    for _ in 0..6 {
        if d.st.rig.selected_trace == Some(cap) {
            break;
        }
        d.send(Msg::Command(CommandId::NextTrace));
    }
    assert_eq!(d.st.rig.selected_trace, Some(cap));
    let pre = drawn_phase(&d.st, 1000.0);
    let n0 =
        d.st.daemon()
            .and_then(|x| x.traces.iter().find(|t| t.id == cap))
            .map(|t| t.edit.delay_nudge.0)
            .ok_or("capture")?;
    d.key(".");
    d.until("the capture nudged", |s| {
        s.daemon().is_some_and(|x| {
            x.traces
                .iter()
                .any(|t| t.id == cap && t.edit.delay_nudge.0 > n0 + 0.000_05)
        })
    })?;
    let post = drawn_phase(&d.st, 1000.0);
    let nudged =
        wrap(phase_of(&post, TraceKey::Stored(cap)) - phase_of(&pre, TraceKey::Stored(cap)));
    // Ctrl+. made the live curve lead (checked above); `.` must turn the capture the same way.
    assert!(
        nudged > 0.0 && (nudged - 36.0).abs() < 1.0,
        "`.` turned the capture {nudged:.1}°, the way Ctrl+. turned the live curve (leading)"
    );

    // The sweep run as the reference: the steps move the live curve against it, alone.
    // The delay keys act on the measurement the focused transfer pane shows, so the sweep
    // is ticked (C) behind the measurement on its own pane and its run picked (V) there.
    d.send(Msg::SelectMeas(m.id));
    assert_eq!(d.st.rig.selected_trace, None);
    let sweep =
        d.st.trace_meta(run)
            .ok()
            .and_then(|t| t.edit.owner.meas())
            .ok_or("the run's sweep")?;
    let tf = crate::common::pane(&d.st, PaneKind::Transfer);
    assert_eq!(d.st.pane_meas(tf).map(|x| x.id), Some(m.id));
    let name =
        d.st.meas(sweep)
            .map(|x| x.config.name.clone())
            .ok_or("the sweep")?;
    d.send(Msg::FocusPane(tf));
    d.key("C");
    let Overlay::Choose(c) = &mut d.st.overlay else {
        return Err(format!("no tick list: {:?}", d.st.overlay).into());
    };
    c.index = c
        .choices
        .iter()
        .position(|c| c.label.contains(&name) && !c.label.contains("lead"))
        .ok_or("the sweep in the tick list")?;
    d.key("Enter");
    d.key("Escape");
    assert!(
        d.st.compared_into(tf)
            .contains(&ac2_proto::model::layout::EntryRef::Group { meas: sweep }),
        "the sweep ticked into the measurement's pane"
    );
    for _ in 0..8 {
        if d.st.rig.selected_trace == Some(run) {
            break;
        }
        d.send(Msg::Command(CommandId::NextTrace));
    }
    assert_eq!(d.st.rig.selected_trace, Some(run));
    assert_eq!(
        d.st.pane_meas(tf).map(|x| x.id),
        Some(m.id),
        "V moved no pane"
    );
    d.send(Msg::Command(CommandId::PhaseReference));
    // The reference is the measurement's, kept by the daemon: drawn once the mirror has it.
    d.until("the run the measurement's phase reference", |s| {
        s.meas(m.id).and_then(|x| x.phase_reference)
            == Some(ac2_proto::model::CurveRef::Trace { trace: run })
    })?;
    let pre = drawn_phase(&d.st, 1000.0);
    let live_pre = drawn_curve(&d.st, live);
    assert!(
        legend(&pre, TraceKey::Stored(run)).contains("· ref"),
        "{pre:?}"
    );
    for _ in 0..10 {
        d.key("Ctrl+,");
    }
    d.until("a frame back at the first delay", |s| {
        s.rig.data.as_ref().is_some_and(|x| {
            x.latest.get(&topic).is_some_and(|f| match &f.frame.data {
                FrameData::Tf(tf) => (tf.meta.delay.0 - a0 / rate).abs() < 1e-9,
                _ => false,
            })
        })
    })?;
    let post = drawn_phase(&d.st, 1000.0);
    let live_post = drawn_curve(&d.st, live);
    let off = rotation_residual(&live_pre, &live_post, -10.0, rate);
    assert!(
        off.abs() < 2.0,
        "live moved {off:+.1}° off its expected rotation back — before {pre:?} after {post:?}"
    );
    for (k, _, _) in &pre {
        if *k != live {
            assert_eq!(
                phase_of(&post, *k).to_bits(),
                phase_of(&pre, *k).to_bits(),
                "{k:?} moved: before {pre:?} after {post:?}"
            );
        }
    }
    d.stop()?;

    // Stopped: no live curve to move, so the keys change nothing and say why.
    d.send(Msg::Command(CommandId::StartStop));
    d.until("stopped", |s| {
        s.daemon()
            .is_some_and(|x| x.measurements.iter().any(|y| y.id == m.id && !y.running))
    })?;
    let a1 = applied(&d.st).ok_or("delay")?;
    d.key("Ctrl+.");
    let toast =
        d.st.toasts
            .list
            .last()
            .map(|t| t.text.clone())
            .unwrap_or_default();
    assert!(toast.contains("is stopped"), "{toast}");
    d.synced()?;
    assert_eq!(applied(&d.st), Some(a1));
    Ok(())
}

/// From an empty daemon: a delay typed in the `D` dialog moves the running measurement's
/// live curve the way the same number of Ctrl+. steps does, and nothing else on the pane.
/// The arrival stays where it was; the typed value's distance from it is its offset from
/// the arrival. Plain `.` then steps the same delay by 0.1 ms.
#[test]
fn a_typed_delay_moves_only_its_live_curve() -> R {
    use ac2_scene::trace::TraceKey;
    let (_daemon, mut d) = measuring_kept()?;
    let m = d.st.selected_meas().cloned().ok_or("measurement")?;
    d.key("Alt+1");
    let running = |s: &AppState| {
        s.daemon()
            .is_some_and(|x| x.measurements.iter().any(|y| y.id == m.id && y.running))
    };
    if !running(&d.st) {
        d.send(Msg::Command(CommandId::StartStop));
    }
    d.until("running", running)?;
    d.arm()?;
    d.play()?;
    d.tf_frames(m.id, 336)?;
    d.renewed(m.id)?;
    d.send(Msg::Command(CommandId::Slot1));
    d.until("the capture in slot 1", |s| {
        s.daemon()
            .is_some_and(|x| x.traces.iter().any(|t| t.edit.slot == Some(1)))
    })?;
    let cap =
        d.st.daemon()
            .and_then(|x| x.traces.iter().find(|t| t.edit.slot == Some(1)))
            .map(|t| t.id)
            .ok_or("capture")?;
    d.until("the capture's data", |s| s.rig.traces.contains_key(&cap))?;
    let live = TraceKey::Live(m.id);
    let delay = |s: &AppState| s.delay(m.id).cloned();
    let d0 = delay(&d.st).ok_or("delay")?;
    let arrival = d0.applied_samples - d0.nudged_samples;
    let rate = f64::from(d.st.open_stream().ok_or("stream")?.sample_rate_hz);
    let before = drawn_phase(&d.st, 1000.0);
    let live_before = drawn_curve(&d.st, live);

    let want = d0.applied_samples + 10.0;
    d.send(Msg::Command(CommandId::TypeDelay));
    assert!(
        matches!(d.st.overlay, Overlay::Prompt(_)),
        "{:?}",
        d.st.overlay
    );
    while matches!(&d.st.overlay, Overlay::Prompt(p) if !p.text.is_empty()) {
        d.send(Msg::Backspace);
    }
    d.send(Msg::Text(format!("{:.9}", want / rate * 1000.0)));
    d.key("Enter");
    let topic = Topic::Data {
        meas: m.id,
        stream: Stream::Tf,
    };
    d.until("a frame at the typed delay", |s| {
        s.rig.data.as_ref().is_some_and(|x| {
            x.latest.get(&topic).is_some_and(|f| match &f.frame.data {
                FrameData::Tf(tf) => (tf.meta.delay.0 - want / rate).abs() < 1e-9,
                _ => false,
            })
        })
    })?;
    let st = delay(&d.st).ok_or("delay")?;
    assert!(
        (st.applied_samples - st.nudged_samples - arrival).abs() < 1e-6,
        "the arrival moved: {arrival} → {st:?}"
    );
    assert!(
        (st.nudged_samples - (d0.nudged_samples + 10.0)).abs() < 1e-6,
        "{st:?}"
    );
    let after = drawn_phase(&d.st, 1000.0);
    let live_after = drawn_curve(&d.st, live);
    // Ten samples later the curve leads by 360°·f·10/fs, as ten Ctrl+. steps make it.
    let off = rotation_residual(&live_before, &live_after, 10.0, rate);
    assert!(
        off.abs() < 2.0,
        "live moved {off:+.1}° off its expected rotation — before {before:?} after {after:?}"
    );
    assert_eq!(
        phase_of(&after, TraceKey::Stored(cap)).to_bits(),
        phase_of(&before, TraceKey::Stored(cap)).to_bits(),
        "the capture moved: before {before:?} after {after:?}"
    );

    // Plain `.` on the measurement steps the same one delay by 0.1 ms, through the daemon:
    // the live curve alone moves, by 0.1 ms worth of samples.
    d.send(Msg::Command(CommandId::SelectLive));
    assert_eq!(d.st.rig.selected_trace, None);
    let step = 0.000_1 * rate;
    let want = st.applied_samples + step;
    d.key(".");
    d.until("a frame 0.1 ms later", |s| {
        s.rig.data.as_ref().is_some_and(|x| {
            x.latest.get(&topic).is_some_and(|f| match &f.frame.data {
                FrameData::Tf(tf) => (tf.meta.delay.0 - want / rate).abs() < 1e-9,
                _ => false,
            })
        })
    })?;
    let stepped = delay(&d.st).ok_or("delay")?;
    assert!(
        (stepped.applied_samples - stepped.nudged_samples - arrival).abs() < 1e-6,
        "the arrival moved: {arrival} → {stepped:?}"
    );
    let after_dot = drawn_phase(&d.st, 1000.0);
    let live_dot = drawn_curve(&d.st, live);
    let off = rotation_residual(&live_after, &live_dot, step, rate);
    assert!(
        off.abs() < 2.0,
        "`.` moved the live curve {off:+.1}° off 0.1 ms — before {after:?} after {after_dot:?}"
    );
    assert_eq!(
        phase_of(&after_dot, TraceKey::Stored(cap)).to_bits(),
        phase_of(&before, TraceKey::Stored(cap)).to_bits(),
        "the capture moved: before {before:?} after {after_dot:?}"
    );
    d.stop()?;
    Ok(())
}

/// The IR pane of a stopped transfer measurement, maximised: its last IR stays drawn,
/// tagged stopped, with no STALE banner. Started again (S from here), the frequency panes' keys zoom its live IR: I twice the time axis, Ctrl+I the
/// amplitude, and the cursor toggle puts the time cursor on it.
#[test]
fn ir_pane_of_a_stopped_measurement() -> R {
    use crate::window::{MAIN_L, Rig};
    use ac2_scene::view::IrPane;
    let rig = Rig::start()?;
    let _noise = crate::harness::noise(&rig.cli)?;
    let mut d = crate::harness::on_rig(&rig)?;
    let scene = |s: &AppState, keys: &ac2_ui::keys::Keymap| {
        ac2_ui::scenes::ir(
            s,
            crate::common::ir_pane(s),
            keys,
            &Theme::dark(),
            ac2_scene::primitives::Viewport::new(1000.0, 450.0),
            ac2_ui::scenes::Now {
                instant: Instant::now(),
                wall: ac2_proto::units::WallNs(0),
            },
        )
    };
    d.until("Main L's IR", |s| s.ir_frame_of(IrPane::Live).is_some())?;
    d.key("Alt+3");
    d.key("W");
    d.key("S");
    d.until("the IR pane alone, its measurement stopped", |s| {
        s.layout.maximized
            && s.layout.focused().shows_ir()
            && s.meas(MAIN_L).is_some_and(|m| !m.running)
    })?;
    let s = scene(&d.st, &d.keys);
    assert_eq!(s.note, None);
    assert_eq!(s.tag.as_deref(), Some("stopped"));
    assert!(s.banners.iter().all(|b| !b.text.starts_with("STALE")));

    d.key("S");
    d.until("the live IR again", |s| {
        s.meas(MAIN_L).is_some_and(|m| m.running) && s.ir_frame_of(IrPane::Live).is_some()
    })?;
    let keys = d.keys.clone();
    d.until("no note on the live IR", |s| {
        let x = scene(s, &keys);
        x.note.is_none() && x.tag.is_none()
    })?;
    d.key("I");
    d.key("I");
    d.key("Ctrl+I");
    d.key("Ctrl+K");
    d.send(Msg::Text("comparison cursor".into()));
    d.key("Enter");
    let ax = d.st.modes().ir;
    assert!(ax.time_ms.is_some(), "time zoomed");
    assert!(ax.amplitude.is_some(), "amplitude zoomed");
    assert!(ax.cursor_ms.is_some(), "the time cursor");
    Ok(())
}

/// The simulated rig with Main L's path heard twice, 200 samples apart, the earlier
/// arrival 12.3 dB under the later: close enough to the first-arrival threshold that the
/// finder leaves the pick to the operator.
fn two_arrival_rig() -> R<std::sync::Arc<dyn ac2_audio::Backend>> {
    use ac2_audio::fake::{FakeConfig, FakeDrive, FakePath, Pace};
    const LOOP: u32 = 32;
    let mut fir = vec![0.0; 201];
    fir[0] = 0.5 * 10f32.powf(-12.3 / 20.0);
    fir[200] = 0.5;
    let names = |n: &[&str]| Some(n.iter().map(|s| (*s).to_owned()).collect());
    let backend = ac2_audio::FakeBackend::new(FakeConfig {
        drive: FakeDrive::Thread(Pace::Realtime),
        paths: vec![
            FakePath::loopback(0, 0, LOOP),
            FakePath::acoustic(0, 1, LOOP + 240, fir, 1e-4),
            FakePath::acoustic(0, 2, LOOP + 480, vec![0.25], 1e-5),
        ],
        input_names: names(&["Loop return", "Room mic", "Tower mic", "Line 4"]),
        output_names: names(&["Out 1 (speaker + loop)", "Out 2"]),
        ..FakeConfig::default()
    })?;
    Ok(std::sync::Arc::new(backend))
}

/// X on Main L, whose path arrives twice: the daemon's finding is ambiguous, so the app
/// lists the candidates over the transfer pane and tracking waits for the pick; 2 inserts
/// the second candidate and the daemon applies it.
#[test]
fn ambiguous_delay_candidate_list() -> R {
    use crate::window::{MAIN_L, Rig};
    use ac2_proto::model::DelayOutcome;
    let backend = two_arrival_rig()?;
    let rig = Rig::start_with(move |c| c.backends = vec![backend])?;
    let _noise = crate::harness::noise(&rig.cli)?;
    let mut d = crate::harness::on_rig(&rig)?;
    d.key("Alt+1");
    // The finder answers "not enough audio yet" until the noise has filled its window: X
    // again until it has an answer of substance.
    let end = Instant::now() + crate::harness::DEADLINE;
    loop {
        let seen = d.st.toasts.list.last().map_or(0, |t| t.id);
        d.key("X");
        d.until("the finder's answer", |s| {
            matches!(s.overlay, Overlay::DelayPick(_))
                || s.toasts
                    .list
                    .iter()
                    .any(|t| t.id > seen && t.text.contains("no delay estimate"))
        })?;
        if matches!(d.st.overlay, Overlay::DelayPick(_)) {
            break;
        }
        if Instant::now() > end {
            return Err("the finder never had enough audio".into());
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    d.until("the candidate list, tracking waiting", |s| {
        matches!(s.overlay, Overlay::DelayPick(_))
            && s.delay(MAIN_L).is_some_and(|x| x.awaiting_pick)
    })?;
    let Overlay::DelayPick(c) = &d.st.overlay else {
        return Err("no list".into());
    };
    assert_eq!(c.meas, MAIN_L);
    let DelayOutcome::Ambiguous { ranked, .. } = &c.finding.outcome else {
        return Err(format!("not ambiguous: {:?}", c.finding.outcome).into());
    };
    assert!(ranked.len() >= 2, "{ranked:?}");
    let rows = c.rows();
    assert_eq!(rows.len(), ranked.len());
    let second = ranked[1].delay;
    // The two arrivals: 200 samples apart at 48 kHz.
    let gap = (ranked[0].delay.0 - ranked[1].delay.0).abs();
    assert!((gap - 200.0 / 48_000.0).abs() < 2e-5, "{ranked:?}");
    d.key("2");
    d.until("the second candidate applied", |s| {
        s.overlay == Overlay::None
            && s.delay(MAIN_L)
                .is_some_and(|x| !x.awaiting_pick && (x.applied.0 - second.0).abs() < 1e-6)
    })
}
