//! The stimulus and audio state: banners, following the view, output routes and max level.

use super::harness::{
    Driver, NAME, R, arm_new_sweep, choose_after_open, connected, first_transfer,
    measure_from_empty, sweep_count,
};
use ac2_client::{ClientConfig, Endpoints};
use ac2_proto::samples::OneGen;
use ac2_proto::topic::Stream;
use ac2_scene::theme::Theme;
use ac2_ui::forms::FormKind;
use ac2_ui::keys::CommandId;
use ac2_ui::state::{AppState, Msg, Overlay, StimPhase};
use std::sync::Arc;
use std::time::Instant;

/// The transfer pane's legend entries now.
fn legend_texts(s: &AppState) -> Vec<String> {
    let wall = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    let now = ac2_ui::scenes::Now {
        instant: Instant::now(),
        wall: ac2_proto::units::WallNs(wall),
    };
    let size = ac2_scene::primitives::Viewport::new(900.0, 500.0);
    ac2_ui::scenes::transfer(
        s,
        crate::common::pane(s, ac2_ui::state::PaneKind::Transfer),
        &Theme::dark(),
        size,
        now,
    )
    .legend
    .into_iter()
    .map(|e| e.text)
    .collect()
}

/// The banners every pane shows now.
fn banner_texts(s: &AppState) -> Vec<String> {
    let wall = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    let now = ac2_ui::scenes::Now {
        instant: Instant::now(),
        wall: ac2_proto::units::WallNs(wall),
    };
    ac2_scene::banner::banners(&ac2_ui::scenes::status(s, &[], None, now))
        .into_iter()
        .map(|b| b.text)
        .collect()
}

/// From an empty daemon on the simulated rig: a stream opened from the app; the device
/// vanishes and AUDIO STOPPED comes up with the attempts to reopen it, and once the device
/// is back the banner goes and the stream is open again — nobody touched the app.
#[test]
fn audio_stopped_comes_and_goes_by_itself() -> R {
    let rig = ac2d::fake_rig()?;
    let dir = tempfile::tempdir()?;
    let listen = ac2_e2e::local_pair(dir.path());
    let mut cfg = ac2d::DaemonConfig::new(Arc::new(rig.clone()), listen, -10.0);
    // The host's clock never decides a test: a synchronised clock, an RTC agreeing.
    cfg.system_clock = ac2d::SystemClockSource::Stated(ac2_proto::model::SystemClock::Synced {
        maxerror_us: 1000,
    });
    cfg.rtc = ac2d::RtcSource::Following(ac2d::FollowingRtc::new(0, 0));
    // Never the user's session directory: a daemon clears its staging folder at start.
    cfg.session_dir = Some(dir.path().join("sessions"));
    let handle = ac2d::Daemon::start(cfg)?;
    let ep = Endpoints {
        ctrl: handle.ctrl_endpoint().to_owned(),
        data: handle.data_endpoint().to_owned(),
    };
    let mut d = Driver::connect(ClientConfig::new(ep, NAME), "local daemon")?;
    d.synced()?;
    d.key("Shift+O");
    d.send(Msg::Text("O".into()));
    d.until("the device list", |s| {
        s.overlay
            .settings()
            .is_some_and(|x| x.stream.device_info().is_some())
    })?;
    d.key("Enter");
    d.until("the stream", |s| s.open_stream().is_some())?;
    // A transfer measurement from the chooser, so a curve is up when the audio stops.
    choose_after_open(&mut d)?;
    first_transfer(&mut d)?;
    let meas = d.st.selected_meas().map(|m| m.id).ok_or("measurement")?;
    d.until("a transfer frame", |s| {
        ac2_ui::scenes::frame(s, meas, Stream::Tf).is_some()
    })?;
    let epoch = d.st.daemon().ok_or("state")?.stream.epoch;
    let calm = banner_texts(&d.st);
    assert!(
        !calm.iter().any(|t| t.starts_with("AUDIO STOPPED")),
        "{calm:?}"
    );

    rig.vanish(None);
    d.until("AUDIO STOPPED", |s| {
        banner_texts(s)
            .iter()
            .any(|t| t.starts_with("AUDIO STOPPED · audio host ended the stream at "))
    })?;
    d.until("a failed attempt in the top bar", |s| {
        ac2_ui::scenes::audio_stopped(s, ac2_proto::units::WallNs(0))
            .is_some_and(|t| t.detail.contains("the simulated device is gone"))
    })?;
    let bar = ac2_ui::scenes::audio_stopped(&d.st, ac2_proto::units::WallNs(0))
        .ok_or("stopped")?
        .bar;
    assert!(
        bar.starts_with("audio stopped · reopening (attempt "),
        "{bar:?}"
    );
    assert!(d.st.open_stream().is_some(), "the stream stays open");
    // Under the banner the curve says the audio stopped, not a STALE age of its own.
    d.until("the legend says the audio stopped", |s| {
        legend_texts(s)
            .iter()
            .any(|t| t.ends_with(" · audio stopped"))
    })?;
    let legend = legend_texts(&d.st);
    assert!(!legend.iter().any(|t| t.contains("STALE")), "{legend:?}");

    rig.restore();
    d.until("the banner gone and the stream back", |s| {
        s.daemon()
            .is_some_and(|st| st.stream.stopped.is_none() && st.stream.epoch.0 > epoch.0)
            && !banner_texts(s)
                .iter()
                .any(|t| t.starts_with("AUDIO STOPPED"))
    })?;
    assert!(d.st.open_stream().is_some());
    drop(d);
    handle.shutdown();
    Ok(())
}

/// The stimulus follows the view, from an empty daemon on the simulated rig: the transfer
/// measurement made and played at −20 dBFS keeps that arm's pink noise as its own; a sweep
/// measurement from the dialog at −26 dBFS, run once; then on the sweep view Space arms and
/// Enter plays it again with the same settings (a second run under it, no dialog); on the
/// transfer view Space and Enter play the transfer's own −20 dBFS noise, never the sweep's
/// level, which neither it nor the rig's own settings took; the measurement sees the rig's
/// path.
#[test]
fn slow_the_stimulus_follows_the_view_from_the_app() -> R {
    use ac2_proto::model::{GenKind, Signal, TraceKind, TraceSource};
    use ac2_ui::forms::FieldId;
    use ac2_ui::state::PaneKind;
    let (_daemon, mut d) = connected()?;
    // The dialog's sweep opens on a screen of its own; the transfer measurement's row
    // brings its grid back, the transfer pane at Alt+1.
    d.st.set_prefs(crate::common::grid_with_sweep_ui_prefs());
    measure_from_empty(&mut d)?;
    let meas = d.st.selected_meas().map(|m| m.id).ok_or("measurement")?;
    // Its arm at −20 dBFS on out 1 (it kept none) is stored with it; the rig's own level is
    // that too.
    let pink_20 = ac2_proto::model::StimSpec {
        signal: ac2_proto::model::StimSignal::Noise {
            colour: ac2_proto::model::NoiseColour::Pink,
            band: None,
            level: ac2_proto::units::Dbfs(-20.0),
        },
        routes: vec![ac2_proto::model::Route::unity(0)],
    };
    let kept = |s: &AppState| s.meas(meas).and_then(|m| m.config.stimulus.clone());
    d.until("the arm stored with the transfer", |s| {
        kept(s).as_ref() == Some(&pink_20)
    })?;
    let own_level = |s: &AppState| s.prefs.stimulus.get(&s.rig.id).map(|p| p.level.0);
    assert_eq!(own_level(&d.st), Some(-20.0));

    let sweeps_before = sweep_count(&d.st);
    d.key("Shift+S");
    d.send(Msg::Text("S".into()));
    d.until(
        "the sweep dialog",
        |s| matches!(&s.overlay, Overlay::Form(f) if f.kind == FormKind::Sweep),
    )?;
    if let Overlay::Form(f) = &mut d.st.overlay {
        f.set_text(FieldId::Level, "-26");
        f.set_text(FieldId::From, "100 Hz");
        f.set_text(FieldId::To, "5 kHz");
        f.focus = f
            .fields
            .iter()
            .position(|x| x.id == FieldId::Duration)
            .ok_or("duration")?;
        f.cycle(-1);
    }
    d.key("Enter");
    arm_new_sweep(&mut d, sweeps_before)?;
    d.until("armed with the sweep", |s| {
        s.rig.stimulus.phase == StimPhase::Armed
    })?;
    d.key("Enter");
    let sweeps = |s: &AppState| {
        s.daemon().map_or(Vec::new(), |x| {
            x.traces
                .iter()
                .filter(|t| t.kind == TraceKind::Sweep)
                .map(|t| (t.edit.name.clone(), t.source.clone()))
                .collect::<Vec<_>>()
        })
    };
    d.until("the first sweep stored, the stimulus off", |s| {
        sweeps(s).len() == 1
            && s.rig.sweep.run.is_none()
            && s.rig.stimulus.phase == StimPhase::Idle
            && s.daemon().is_some_and(|x| !x.generator.armed_or_firing())
    })?;
    assert_eq!(d.st.layout.focus_kind(), PaneKind::Distortion);
    let hint = |s: &AppState| {
        s.stimulus_next()
            .map(|(n, w)| ac2_scene::stimulus::hint(n, &w).0)
    };
    assert_eq!(
        hint(&d.st).as_deref(),
        Some("Space arms: sweep Sweep 1 · 1 s −26 dBFS")
    );

    // The sweep view: Space arms the next run (no dialog), Enter plays it.
    d.key("Space");
    assert_eq!(d.st.overlay, Overlay::None);
    d.until("armed with the re-sweep", |s| {
        s.rig.stimulus.phase == StimPhase::Armed
            && s.daemon().is_some_and(|x| {
                x.generator.one().is_some_and(
                    |g| matches!(g.kind, GenKind::Run { level } if (level.0 + 26.0).abs() < 1e-9),
                )
            })
    })?;
    assert_eq!(
        hint(&d.st).as_deref(),
        Some("Enter fires: sweep Sweep 1 · 1 s −26 dBFS")
    );
    d.key("Enter");
    d.until("the second sweep stored", |s| {
        sweeps(s).len() == 2 && s.rig.sweep.run.is_none() && s.rig.stimulus.phase == StimPhase::Idle
    })?;
    let all = sweeps(&d.st);
    let settings = |src: &TraceSource| match src {
        TraceSource::Sweep {
            sweep,
            level,
            repeats,
            reference_input,
            measurement_input,
            ..
        } => Some((
            *sweep,
            *level,
            *repeats,
            *reference_input,
            *measurement_input,
        )),
        _ => None,
    };
    assert_eq!((all[0].0.as_str(), all[1].0.as_str()), ("Run 1", "Run 2"));
    assert!(settings(&all[0].1).is_some());
    assert_eq!(
        settings(&all[0].1),
        settings(&all[1].1),
        "the same settings"
    );

    // The transfer view: Space and Enter play the transfer's own pink noise at its own
    // −20 dBFS on out 1 (which feeds the loopback and the simulated rig's speaker): the
    // sweep's −26 dBFS stayed with the sweep, out of the transfer and the rig's own
    // settings. The measurement gets signal.
    d.until("the stimulus off", |s| {
        s.daemon().is_some_and(|x| !x.generator.armed_or_firing())
            && s.rig.stimulus.phase == StimPhase::Idle
    })?;
    assert_eq!(kept(&d.st), Some(pink_20.clone()));
    assert_eq!(own_level(&d.st), Some(-20.0));
    d.send(Msg::SelectMeas(meas));
    d.key("Alt+1");
    assert_eq!(d.st.layout.focus_kind(), PaneKind::Transfer);
    assert_eq!(
        hint(&d.st).as_deref(),
        Some("Space arms: pink −20 dBFS → out 1")
    );
    d.key("Space");
    d.until("armed with the noise", |s| {
        s.rig.stimulus.phase == StimPhase::Armed
    })?;
    assert_eq!(
        hint(&d.st).as_deref(),
        Some("Enter fires: pink −20 dBFS → out 1")
    );
    d.key("Enter");
    d.until("pink noise playing", |s| {
        s.daemon().is_some_and(|x| {
            x.generator.firing()
                && crate::harness::played(x)
                    .is_some_and(|g| g.signal == Signal::Pink && g.level.0 == -20.0)
        })
    })?;
    d.tf_frames(meas, 336)?;
    d.stop()?;
    Ok(())
}

/// Settings from an empty daemon: Audio I/O on the input device, ↓ to the channels: output 1 named for
/// the rig, output 2 ticked as the only stimulus output, Enter opens; the stimulus plays on
/// output 2 alone. The system max level lowered below the playing stimulus stops it; a raise
/// is refused while armed and needs the typed word; a second client sees the new level.
#[test]
fn settings_name_an_output_route_the_stimulus_and_set_the_max_level() -> R {
    use ac2_ui::settings::Page;
    use ac2_ui::stream_dialog::Row;
    let (daemon, mut d) = connected()?;
    let mut other = Driver::connect(daemon.client_config("second client"), &daemon.describe())?;
    d.synced()?;
    other.synced()?;
    d.key("Shift+O");
    d.send(Msg::Text("O".into()));
    d.until("the Audio I/O page with the device", |s| {
        s.overlay
            .settings()
            .is_some_and(|x| x.page == Page::AudioIo && x.stream.device_info().is_some())
    })?;
    let focus = |s: &AppState| s.overlay.settings().map(|x| (x.page, x.stream.focus));
    assert_eq!(focus(&d.st), Some((Page::AudioIo, Row::Device)));
    // Output device, rate, buffer and the add-a-remote-input row, then the first input.
    for _ in 0..5 {
        d.key("ArrowDown");
    }
    assert_eq!(focus(&d.st), Some((Page::AudioIo, Row::Input(0))));
    // The other three inputs and the spare input count.
    for _ in 0..5 {
        d.key("ArrowDown");
    }
    assert_eq!(focus(&d.st), Some((Page::AudioIo, Row::Output(0))));
    // N names output 1 for the rig; S takes it off the stimulus; output 2 gets it.
    d.key("N");
    d.send(Msg::Text("n".into()));
    d.send(Msg::Text("Main L".into()));
    d.key("Enter");
    d.until("the label on the daemon", |s| {
        s.daemon()
            .is_some_and(|x| x.outputs.first().and_then(|o| o.label.as_deref()) == Some("Main L"))
    })?;
    other.until("the label on the other client", |s| {
        s.daemon().is_some_and(|x| !x.outputs.is_empty())
    })?;
    d.key("S");
    d.key("ArrowDown");
    d.key("S");
    d.key("Enter");
    d.until("the stream", |s| s.open_stream().is_some())?;
    assert_eq!(d.st.overlay, Overlay::None);
    assert_eq!(d.st.rig.stimulus.outputs, vec![1]);
    d.fire()?;
    let outputs =
        d.st.daemon()
            .and_then(crate::harness::played)
            .map(|g| g.outputs.clone());
    assert_eq!(outputs, Some(vec![1]), "plays on output 2 alone");

    // The max level row: ↑ from the first row (the backend) wraps to the bound row under
    // it, then reaches it. −30 is below the playing −20: stopped.
    d.key("Ctrl+P");
    assert_eq!(d.st.overlay.settings().map(|x| x.page), Some(Page::AudioIo));
    for _ in 0..9 {
        if d.st
            .overlay
            .settings()
            .is_some_and(|x| x.on_ceiling && !x.on_bound)
        {
            break;
        }
        d.key("ArrowUp");
    }
    d.send(Msg::Text("-30".into()));
    d.key("Enter");
    d.until("lowered and stopped", |s| {
        s.daemon().is_some_and(|x| {
            x.generator.ceiling.0 == -30.0 && !x.generator.firing() && !x.generator.armed()
        })
    })?;
    other.until("the other client sees it", |s| {
        s.daemon().is_some_and(|x| x.generator.ceiling.0 == -30.0)
    })?;
    // Esc closes Settings; the next Esc gives the lease back, as after any remote stop.
    d.key("Escape");
    d.stop()?;

    // Armed at −40: a raise is refused here; stopped, it needs "raise".
    d.send(Msg::Command(CommandId::StimulusLevel));
    if let Overlay::Prompt(p) = &mut d.st.overlay {
        p.text.clear();
    }
    d.send(Msg::Text("-40".into()));
    d.key("Enter");
    d.arm()?;
    d.key("Ctrl+P");
    d.send(Msg::Settings(ac2_ui::state::SettingsMsg::Ceiling));
    d.send(Msg::Text("-20".into()));
    d.key("Enter");
    assert_eq!(
        d.st.overlay
            .settings()
            .and_then(|x| x.ceiling.error.clone())
            .as_deref(),
        Some(ac2_scene::rig::RAISE_WHILE_LIVE)
    );
    d.key("Shift+Escape");
    d.until("disarmed", |s| {
        s.rig.stimulus.phase == StimPhase::Idle && s.daemon().is_some_and(|x| !x.generator.armed())
    })?;
    d.key("Enter");
    assert!(
        d.st.overlay
            .settings()
            .is_some_and(|x| x.ceiling.confirm.is_some()),
        "the raise asks first"
    );
    d.send(Msg::Text("raise".into()));
    d.key("Enter");
    d.until("raised", |s| {
        s.daemon().is_some_and(|x| x.generator.ceiling.0 == -20.0)
    })?;
    other.until("the other client sees the raise", |s| {
        s.daemon().is_some_and(|x| {
            x.generator.ceiling.0 == -20.0
                && x.generator.last_action.as_ref().map(|a| a.action)
                    == Some(ac2_proto::model::GenAction::CeilingRaised)
        })
    })?;
    Ok(())
}

/// Settings › Audio I/O's bound row against the daemon: a raise typed twice while the
/// stimulus plays is refused and reads as a refusal; stopped, the same raise applies and
/// says audio I/O reopened.
#[test]
fn the_bound_row_raises_the_bound_and_shows_a_refusal() -> R {
    use ac2_ui::state::SettingsMsg;
    let (_daemon, mut d) = super::harness::measuring()?;
    let from = d.st.daemon().map(|x| x.generator.ceiling_bound.0);
    let to = from.ok_or("no daemon state")? + 3.0;
    assert!(to <= 0.0, "room to raise from {from:?}");
    let raise = |d: &mut Driver| {
        d.key("Ctrl+P");
        d.send(Msg::Settings(SettingsMsg::Bound));
        for _ in 0..2 {
            d.send(Msg::Text(format!("{to}")));
            d.key("Enter");
        }
    };
    let said = |s: &AppState, f: &dyn Fn(&str) -> bool| s.toasts.list.iter().any(|t| f(&t.text));
    d.fire()?;
    raise(&mut d);
    d.until("the refusal", |s| {
        said(s, &|t| {
            t.starts_with("bound not changed: ") && t.contains("stop the stimulus first")
        })
    })?;
    assert_eq!(d.st.daemon().map(|x| x.generator.ceiling_bound.0), from);
    d.key("Escape");
    d.stop()?;
    raise(&mut d);
    d.until("raised, audio I/O reopened", |s| {
        s.daemon()
            .is_some_and(|x| x.generator.ceiling_bound.0 == to)
            && said(s, &|t| {
                t.starts_with("rig's bound raised to")
                    && t.contains("audio I/O reopened with the new bound")
            })
    })?;
    Ok(())
}

/// Settings, then Alt+4, Alt+5 and Alt+6: the Recording, Display and Connection pages; the
/// last asks the daemon what it serves, which a daemon on a local socket answers with its
/// mode, and lists the page's actions; the test's daemon serves in its own process, so it
/// offers no network switch (and no client keys before a server key exists); *Pair with
/// rig…* is there either way, and says why when it cannot pair.
#[test]
fn settings_pages() -> R {
    use ac2_proto::model::LocalServer;
    use ac2_ui::settings::Page;
    use ac2_ui::settings::{ConnLine, conn_lines};
    let (_daemon, mut d) = super::harness::measuring()?;
    d.key("Ctrl+P");
    d.until("Audio I/O", |s| {
        s.overlay
            .settings()
            .is_some_and(|x| x.page == Page::AudioIo && x.stream.device_info().is_some())
    })?;
    for (key, page) in [
        ("Alt+4", Page::Recording),
        ("Alt+5", Page::Display),
        ("Alt+6", Page::Connection),
    ] {
        d.key(key);
        assert_eq!(d.st.overlay.settings().map(|x| x.page), Some(page), "{key}");
    }
    d.until("the daemon's answer", |s| {
        s.overlay
            .settings()
            .is_some_and(|x| matches!(x.connection.server, Some(Ok(_))))
    })?;
    let page = &d.st.overlay.settings().ok_or("settings")?.connection;
    let Some(Ok(server)) = &page.server else {
        return Err("no answer".into());
    };
    assert!(
        matches!(server.local, Some(LocalServer::Local { .. })),
        "{:?}",
        server.local
    );
    assert_eq!(
        server.toggle,
        ac2_proto::model::NetToggle::Unavailable {
            reason: ac2_proto::model::NetUnavailable::InProcess
        }
    );
    assert_eq!(
        page.lines(),
        conn_lines(Some(server), &page.pairing, &page.folds, false)
    );
    let lines = page.lines();
    assert_eq!(
        lines[..4],
        [
            ConnLine::ConnectOther,
            ConnLine::StartLocal,
            ConnLine::StopOnQuit,
            ConnLine::Reconnect,
        ]
    );
    // Then this rig's clock line, its details folded under it, and the paired rigs.
    assert!(
        matches!(lines[4..], [ConnLine::ClockDetails(_), ConnLine::PairWith]),
        "{lines:?}"
    );
    assert!(page.error.is_none());
    d.key("Escape");
    assert_eq!(d.st.overlay, Overlay::None);
    Ok(())
}

/// With the setting as shipped: a stop of the playing noise stops the transfer measuring
/// against the loopback; S starts it again and the noise fired again feeds it; Space, the
/// key that started the stimulus, stops it and the transfer with it, in one toast.
#[test]
fn space_stops_the_stimulus_and_the_loopback_transfer() -> R {
    let (_daemon, mut d) = connected()?;
    // `measure_from_empty` plays and stops the noise: the transfer stops with it, as shipped.
    measure_from_empty(&mut d)?;
    let m = d.st.selected_meas().cloned().ok_or("measurement")?;
    d.until("the transfer stopped with the stimulus", |s| {
        s.meas(m.id).is_some_and(|x| !x.running)
    })?;
    // S starts it again; the noise armed and fired, it measures.
    d.key("Alt+1");
    d.key("S");
    d.until("measuring again", |s| {
        s.meas(m.id).is_some_and(|x| x.running)
    })?;
    d.arm()?;
    d.play()?;
    d.tf_frames(m.id, 336)?;
    d.play()?;
    d.key("Space");
    d.until("the stimulus and the transfer stopped", |s| {
        s.rig.stimulus.phase == StimPhase::Idle
            && s.daemon()
                .is_some_and(|x| !x.generator.firing() && !x.generator.armed())
            && s.meas(m.id).is_some_and(|x| !x.running)
    })?;
    let said: Vec<&str> = d.st.toasts.list.iter().map(|t| t.text.as_str()).collect();
    let want = format!("stimulus stopped · {} stopped", m.config.name);
    assert!(said.contains(&want.as_str()), "{said:?}");
    Ok(())
}
