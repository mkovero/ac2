//! Daemons and sessions: local and autosaving daemons, setups, backends, restarts.

use super::harness::{DEADLINE, Driver, NAME, R, connected, measure_from_empty};
use ac2_client::{ClientConfig, Endpoints};
use ac2_e2e::{Setup, local_pair, sim_daemon};
use ac2_proto::model::MeasKind;
use ac2_proto::samples::OneGen;
use ac2_proto::topic::Topic;
use ac2_ui::forms::FormKind;
use ac2_ui::keys::CommandId;
use ac2_ui::state::{Msg, Overlay};
use std::time::{Duration, Instant};

#[test]
fn empty_local_daemon_measures_from_the_app() -> R {
    // A stand-alone daemon as `ac2 daemon start` runs it, here on the simulated rig.
    let dir = tempfile::tempdir()?;
    let listen = local_pair(dir.path());
    let audio = ac2d::backend(ac2d::BackendChoice::Fake)?;
    let mut config = ac2d::DaemonConfig::new(audio, listen, -10.0);
    // The host's clock never decides a test: a synchronised clock, an RTC agreeing.
    config.system_clock = ac2d::SystemClockSource::Stated(ac2_proto::model::SystemClock::Synced {
        maxerror_us: 1000,
    });
    config.rtc = ac2d::RtcSource::Following(ac2d::FollowingRtc::new(0, 0));
    config.session_dir = Some(dir.path().join("sessions"));
    let handle = ac2d::Daemon::start(config)?;
    let ep = Endpoints {
        ctrl: handle.ctrl_endpoint().to_owned(),
        data: handle.data_endpoint().to_owned(),
    };
    let mut d = Driver::connect(ClientConfig::new(ep, NAME), "local daemon")?;
    measure_from_empty(&mut d)?;
    drop(d);
    handle.shutdown();
    Ok(())
}

/// From an empty daemon whose rig is listed as an input-only and an output-only device (as
/// an OS lists a built-in mic and speakers): the dialog picks the output device by itself, the stream
/// opens with the two, and the stimulus routed to the output device's output 1 reaches the
/// measurement (the simulated rig only: nothing plays on hardware).
#[test]
fn a_stream_plays_on_another_device_than_it_captures_from() -> R {
    use ac2_proto::model::ClockRelation;
    let dir = tempfile::tempdir()?;
    let listen = local_pair(dir.path());
    let audio = std::sync::Arc::new(ac2d::fake_rig_endpoints()?);
    let mut config = ac2d::DaemonConfig::new(audio, listen, -10.0);
    // The host's clock never decides a test: a synchronised clock, an RTC agreeing.
    config.system_clock = ac2d::SystemClockSource::Stated(ac2_proto::model::SystemClock::Synced {
        maxerror_us: 1000,
    });
    config.rtc = ac2d::RtcSource::Following(ac2d::FollowingRtc::new(0, 0));
    config.session_dir = Some(dir.path().join("sessions"));
    let handle = ac2d::Daemon::start(config)?;
    let ep = Endpoints {
        ctrl: handle.ctrl_endpoint().to_owned(),
        data: handle.data_endpoint().to_owned(),
    };
    let mut d = Driver::connect(ClientConfig::new(ep, NAME), "local daemon")?;
    measure_from_empty(&mut d)?;
    let open = d.st.open_stream().cloned().ok_or("stream")?;
    assert_eq!(open.input_device.0, "fake:in");
    assert_eq!(open.output_device.0, "fake:out");
    assert_eq!(open.config.output_channels, 2);
    assert_eq!(open.clock, ClockRelation::Unknown);
    // Fired again, the generator plays on the output device's output 1.
    d.fire()?;
    let gen_outputs =
        d.st.daemon()
            .and_then(|s| s.generator.settings())
            .map(|g| g.outputs.clone())
            .ok_or("generator settings")?;
    assert_eq!(gen_outputs, vec![0]);
    d.stop()?;
    drop(d);
    handle.shutdown();
    Ok(())
}

/// A stand-alone daemon on the simulated rig with an autosave directory.
fn autosaving_daemon(dir: &std::path::Path) -> R<(ac2d::Handle, Endpoints)> {
    let listen = local_pair(dir);
    let audio = ac2d::backend(ac2d::BackendChoice::Fake)?;
    let mut config = ac2d::DaemonConfig::new(audio, listen, -10.0);
    // The host's clock never decides a test: a synchronised clock, an RTC agreeing.
    config.system_clock = ac2d::SystemClockSource::Stated(ac2_proto::model::SystemClock::Synced {
        maxerror_us: 1000,
    });
    config.rtc = ac2d::RtcSource::Following(ac2d::FollowingRtc::new(0, 0));
    config.session_dir = Some(dir.join("sessions"));
    config.autosave = Some(ac2d::AutosaveConfig {
        dir: dir.join("autosave"),
        restore: true,
    });
    let handle = ac2d::Daemon::start(config)?;
    let ep = Endpoints {
        ctrl: handle.ctrl_endpoint().to_owned(),
        data: handle.data_endpoint().to_owned(),
    };
    Ok((handle, ep))
}

/// From an empty autosaving daemon: measure, capture to slot 1 from the keys, the top bar
/// says it is autosaved; the daemon restarts and the trace is back in its slot, nothing
/// armed, and the bar still says when it was saved.
#[test]
fn a_captured_trace_survives_a_daemon_restart() -> R {
    let now = || {
        ac2_proto::units::WallNs(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos() as u64),
        )
    };
    let dir = tempfile::tempdir()?;
    let (handle, ep) = autosaving_daemon(dir.path())?;
    let mut d = Driver::connect(ClientConfig::new(ep, NAME), "local daemon")?;
    d.keep_transfers_on_stop();
    d.synced()?;
    assert_eq!(
        d.st.autosave_label(now()).map(|l| l.text),
        Some("autosave on".to_owned())
    );
    measure_from_empty(&mut d)?;
    d.send(Msg::Command(CommandId::Slot1));
    d.until("the trace in slot 1", |s| {
        s.daemon()
            .is_some_and(|x| x.traces.iter().any(|t| t.edit.slot == Some(1)))
    })?;
    d.until("autosaved", |s| {
        s.daemon().is_some_and(|x| {
            x.autosave.state == ac2_proto::model::AutosaveState::Saved
                && x.autosave.saved_at.is_some()
        })
    })?;
    let label = d.st.autosave_label(now()).ok_or("no indicator")?;
    assert_eq!(label.text, "autosaved just now");
    let traces = d.st.daemon().ok_or("state")?.traces.clone();
    drop(d);
    handle.shutdown();

    let (handle, ep) = autosaving_daemon(dir.path())?;
    let mut d = Driver::connect(ClientConfig::new(ep, NAME), "local daemon")?;
    d.synced()?;
    let st = d.st.daemon().ok_or("state")?;
    assert_eq!(st.traces, traces);
    assert!(st.stream.open.is_none());
    assert!(!st.generator.armed() && !st.generator.firing());
    assert_eq!(st.measurements.len(), 1);
    assert_eq!(
        d.st.autosave_label(now()).map(|l| l.text),
        Some("autosaved just now".to_owned())
    );
    drop(d);
    handle.shutdown();
    Ok(())
}

/// The stream dialog's meters come back at once every time it is closed and opened again
/// (Esc, Shift+O, with no frame in between). Its stop and its new preview reach the daemon
/// in that order; were they to cross, the daemon would close the new preview and the meters
/// would stay blank until a renewal.
///
/// The reducer's clock stands still, so it never renews: meters that come back at all came
/// from the preview opened by the reopening, however long (within the daemon's 5 s preview
/// expiry) a loaded machine takes to show them.
#[test]
fn slow_stream_dialog_meters_return_every_round() -> R {
    let (daemon, mut d) = connected()?;
    d.synced()?;
    let tick = |d: &mut Driver| {
        d.send(Msg::Tick {
            now_s: 0.0,
            dt_s: 0.02,
        })
    };
    let seq = |d: &Driver| {
        d.st.rig
            .data
            .as_ref()
            .and_then(|x| x.latest.get(&Topic::PreviewLevels))
            .map_or(0, |f| f.frame.stamp.seq)
    };
    let pump_for = |d: &mut Driver, ms: u64| {
        let end = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < end {
            d.pump();
            tick(d);
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    for round in 0..20 {
        d.key("Escape");
        d.key("Shift+O");
        d.send(Msg::Text("O".into()));
        // Long enough for a stop that overtook the preview to have closed it.
        pump_for(&mut d, 300);
        let before = seq(&d);
        let end = Instant::now() + DEADLINE;
        loop {
            d.pump();
            tick(&mut d);
            if seq(&d) > before && d.st.input_meters().len() == 4 {
                break;
            }
            if Instant::now() > end {
                return Err(format!("round {round}: the meters stopped").into());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    drop(d);
    drop(daemon);
    Ok(())
}

/// The layout comes back on the next start: maximised on the SPL pane, showing the same
/// meter by name. The first run's preferences are saved as the app saves them, the second
/// run reads the file and connects to the same daemon.
#[test]
fn a_restart_comes_back_to_the_same_pane() -> R {
    use ac2_ui::prefs::UiPrefs;
    use ac2_ui::state::PaneKind;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("ui.toml");
    let daemon = sim_daemon(Setup::Empty)?;
    let ep = daemon.client_config(NAME);
    let mut d = Driver::connect(ep.clone(), &daemon.describe())?;
    measure_from_empty(&mut d)?;
    d.key("Ctrl+K");
    d.send(Msg::Text("new spl".into()));
    d.key("Enter");
    d.until(
        "the SPL dialog",
        |s| matches!(&s.overlay, Overlay::Form(f) if f.kind == FormKind::Spl),
    )?;
    d.key("Enter");
    d.until("the SPL meter", |s| {
        s.measurements()
            .iter()
            .any(|m| matches!(m.config.kind, MeasKind::Spl { .. }))
    })?;
    // The new meter opened in its own pane beside the focused one, focused.
    assert_eq!(d.st.layout.focus_kind(), PaneKind::Spl);
    d.key("W");
    assert!(d.st.layout.maximized);
    assert!(d.st.prefs_dirty);
    d.st.prefs.save(&path)?;
    let name =
        d.st.kind_meas(PaneKind::Spl)
            .map(|m| m.config.name.clone())
            .ok_or("meter")?;
    drop(d);

    let (prefs, err) = UiPrefs::load(Some(&path));
    assert_eq!(err, None);
    let mut d = Driver::connect(ep, &daemon.describe())?;
    d.st.set_prefs(prefs);
    d.synced()?;
    assert_eq!(d.st.layout.focus_kind(), PaneKind::Spl);
    assert!(d.st.layout.maximized && !d.st.fullscreen);
    assert_eq!(crate::common::visible(&d.st), [PaneKind::Spl]);
    assert_eq!(
        d.st.kind_meas(PaneKind::Spl).map(|m| m.config.name.clone()),
        Some(name)
    );
    assert!(d.st.daemon().is_some_and(|s| !s.generator.armed()));
    drop(d);
    drop(daemon);
    Ok(())
}

/// A session saved from the CLI with a measurement that has no panes of its own: the app
/// starting on it leaves it saved; the measurement's row chosen lays out its first screen
/// and stores it on the measurement, and the session is still saved (that screen is no
/// operator's change); a pane split by the operator then is an unsaved change.
#[test]
fn a_first_screen_stored_leaves_a_saved_session_saved() -> R {
    use super::harness::Cli;
    use ac2_proto::Command;
    use ac2_proto::model::{
        MeasConfig, MeasScope, SessionRef, SplConfig, TimeWeighting, Weighting,
    };
    let daemon = sim_daemon(Setup::Empty)?;
    let cli = Cli::connect(daemon.endpoints())?;
    let made = cli.call(Command::MeasCreate {
        config: MeasConfig {
            scope: MeasScope::Session,
            name: "FOH SPL".into(),
            kind: MeasKind::Spl {
                config: SplConfig::on_input(0, Weighting::A, TimeWeighting::Fast),
            },
            stimulus: None,
        },
    })?;
    let ac2_proto::ReplyBody::Measurement(m) = made else {
        return Err(format!("not a measurement: {made:?}").into());
    };
    assert!(m.layout.is_none());
    cli.call(Command::FileSave {
        session: SessionRef::Name { name: "cli".into() },
        overwrite: false,
    })?;
    let mut d = Driver::connect(daemon.client_config(NAME), &daemon.describe())?;
    d.synced()?;
    let clean_for = |d: &mut Driver, s: u64| {
        let until = Instant::now() + Duration::from_secs(s);
        while Instant::now() < until {
            d.pump();
            let w = d.st.working();
            assert!(!w.dirty, "{w:?}");
        }
    };
    clean_for(&mut d, 1);
    d.send(Msg::SelectMeas(m.id));
    d.until("its first screen stored", |s| {
        s.meas(m.id).is_some_and(|x| x.layout.is_some())
    })?;
    clean_for(&mut d, 2);
    d.key("N");
    d.until("the split stored, unsaved", |s| {
        s.working().dirty
            && s.meas(m.id)
                .and_then(|x| x.layout.as_ref())
                .is_some_and(|l| l.panes().len() == 2)
    })
}
