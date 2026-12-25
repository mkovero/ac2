//! A measurement's own stimulus against the real daemon: the bar follows the focused
//! measurement, armed or not, while the others' generators play on.

use super::harness::{Cli, R, measuring};
use ac2_proto::Command;
use ac2_proto::model::{GenKey, NoiseColour, Route, StimSignal, StimSpec};
use ac2_proto::units::{Dbfs, MeasId};
use ac2_ui::settings::Page;
use ac2_ui::state::{AppState, Msg, SettingsMsg, StimPhase};

/// The level measurement `meas`'s generator plays at, armed or playing: its stored stimulus.
fn generator_level(s: &AppState, meas: MeasId) -> Option<f64> {
    let d = s.daemon()?;
    d.generator.gen_of(GenKey::Meas { meas })?;
    let m = d.measurements.iter().find(|m| m.id == meas)?;
    Some(m.config.stimulus.as_ref()?.signal.level().0)
}

/// Two transfers keeping different levels: one armed, the other focused. The first's
/// generator stays armed at its level while the bar shows the second's, off; Space arms the
/// second beside it, and Esc stops both.
#[test]
fn an_armed_measurements_stimulus_holds_while_another_is_focused() -> R {
    let (daemon, mut d) = measuring()?;
    let a = d.st.selected_meas().cloned().ok_or("measurement")?;
    // The level typed in `measuring` was stored with it.
    d.until("the first transfer keeping its stimulus", |s| {
        s.meas(a.id)
            .and_then(|m| m.config.stimulus.as_ref())
            .is_some_and(|st| st.signal.level() == Dbfs(-20.0))
    })?;
    let cli = Cli::connect(daemon.endpoints())?;
    let mut config = a.config.clone();
    config.name = "Second".into();
    config.stimulus = Some(StimSpec {
        signal: StimSignal::Noise {
            colour: NoiseColour::Pink,
            band: None,
            level: Dbfs(-30.0),
        },
        // Another output than the first's: an armed generator owns its outputs.
        routes: vec![Route::unity(1)],
    });
    cli.call(Command::MeasCreate { config })?;
    d.until("the second transfer", |s| {
        s.measurements().iter().any(|m| m.config.name == "Second")
    })?;
    let b: MeasId =
        d.st.measurements()
            .iter()
            .find(|m| m.config.name == "Second")
            .map(|m| m.id)
            .ok_or("second")?;
    d.send(Msg::SelectMeas(a.id));
    d.until("the bar on the first", |s| {
        s.rig.stimulus.level == Dbfs(-20.0)
    })?;
    d.arm()?;
    d.until("armed at −20 dBFS", |s| {
        generator_level(s, a.id) == Some(-20.0)
    })?;
    // The second focused and selected: the bar shows its generator, off; the first's
    // stays armed as it was.
    d.send(Msg::SelectMeas(b));
    let pane = d.st.layout.focus;
    d.drop_meas(pane, b);
    d.until("the bar on the second", |s| {
        s.pane_meas(pane).is_some_and(|m| m.id == b) && s.rig.stimulus.level == Dbfs(-30.0)
    })?;
    for _ in 0..20 {
        d.pump();
    }
    assert_eq!(d.st.rig.stimulus.phase, StimPhase::Idle);
    assert_eq!(generator_level(&d.st, a.id), Some(-20.0));
    assert_eq!(generator_level(&d.st, b), None);
    d.arm()?;
    d.until("both armed", |s| {
        generator_level(s, b) == Some(-30.0) && generator_level(s, a.id) == Some(-20.0)
    })?;
    d.stop()
}

/// A transfer's noise playing from the app while another client's dynamics run plays beside
/// it on the other output: the bar shows the noise, unlocked, and turned down there the
/// daemon plays it quieter, the run going on.
#[test]
fn noise_beside_another_clients_run_is_turned_down() -> R {
    let (daemon, mut d) = measuring()?;
    let a = d.st.selected_meas().cloned().ok_or("measurement")?;
    let run = super::dynamics::create(&mut d)?;
    let cli = Cli::connect(daemon.endpoints())?;
    // The noise on output 2; the run has output 1, which feeds its reference.
    let a = d.st.meas(a.id).cloned().ok_or("the transfer")?;
    let mut config = a.config.clone();
    config.stimulus = Some(StimSpec {
        signal: StimSignal::Noise {
            colour: NoiseColour::Pink,
            band: None,
            level: Dbfs(-30.0),
        },
        routes: vec![Route::unity(1)],
    });
    cli.call(Command::MeasUpdate {
        meas: a.id,
        base: a.edit_rev,
        config,
    })?;
    d.send(Msg::SelectMeas(a.id));
    d.until("the bar on the transfer", |s| {
        s.rig.stimulus.level == Dbfs(-30.0) && s.rig.stimulus.outputs == [1]
    })?;
    d.arm()?;
    d.play()?;

    let lease = cli.armed_meas_lease(run)?;
    cli.call(Command::DynamicsRun(ac2_proto::DynamicsRunArgs {
        lease_token: lease.token(),
        meas: run,
        name: None,
        rests_from: None,
    }))?;
    let runs = |s: &AppState| {
        let r = s.daemon().and_then(|x| x.dynamics.as_ref());
        r.is_some_and(|r| r.meas == run && r.active())
    };
    d.until("the run listed", runs)?;
    assert_eq!(d.st.bar_locked(false), None);
    let b = d.st.stim_bar();
    assert!(b.minus && b.level.editable, "{b:?}");
    d.key("Down");
    d.until("the noise quieter", |s| {
        generator_level(s, a.id) == Some(-31.0)
    })?;
    assert!(runs(&d.st), "the run goes on");
    let toasts: Vec<_> = d.st.toasts.list.iter().map(|t| &t.text).collect();
    assert!(!toasts.iter().any(|t| t.contains("refused")), "{toasts:?}");
    let firing = |m| {
        let g = &d.st.daemon()?.generator;
        g.gen_of(GenKey::Meas { meas: m }).map(|g| g.firing)
    };
    assert_eq!((firing(a.id), firing(run)), (Some(true), Some(true)));
    cli.block_on(lease.end())?;
    d.stop()
}

/// The default level chosen in Settings while a measurement plays: the daemon plays on as it
/// did and the measurement keeps its level; a measurement made after it, keeping no stimulus,
/// starts at the default, which its arm stores with it.
#[test]
fn a_default_level_is_a_new_measurements_only() -> R {
    let (daemon, mut d) = measuring()?;
    let a = d.st.selected_meas().cloned().ok_or("measurement")?;
    d.fire()?;
    d.until("the first playing at −20 dBFS", |s| {
        s.daemon().is_some_and(|x| x.generator.firing()) && generator_level(s, a.id) == Some(-20.0)
    })?;
    let rev = |s: &AppState| s.daemon().map(|x| x.generator.rev);
    let before = rev(&d.st);
    d.key("Ctrl+P");
    d.until("the Audio I/O page", |s| {
        s.overlay
            .settings()
            .is_some_and(|x| x.page == Page::AudioIo)
    })?;
    d.send(Msg::Settings(SettingsMsg::Stim(
        ac2_scene::stim_rows::StimRow::Level,
        0,
    )));
    d.send(Msg::Text("-35".into()));
    d.key("Enter");
    assert_eq!(d.st.stimulus_default().level, Dbfs(-35.0));
    d.key("Escape");
    for _ in 0..20 {
        d.pump();
    }
    assert_eq!(rev(&d.st), before, "nothing reached the generators");
    assert_eq!(generator_level(&d.st, a.id), Some(-20.0));
    d.stop()?;

    let mut config = a.config.clone();
    config.name = "Second".into();
    config.stimulus = None;
    Cli::connect(daemon.endpoints())?.call(Command::MeasCreate { config })?;
    let second = |s: &AppState| {
        let ms = s.measurements();
        ms.iter().find(|m| m.config.name == "Second").map(|m| m.id)
    };
    d.until("the second transfer", |s| second(s).is_some())?;
    let b = second(&d.st).ok_or("second")?;
    d.send(Msg::SelectMeas(b));
    let pane = d.st.layout.focus;
    d.drop_meas(pane, b);
    d.until("the bar on the default", |s| {
        s.pane_meas(pane).is_some_and(|m| m.id == b) && s.rig.stimulus.level == Dbfs(-35.0)
    })?;
    d.arm()?;
    d.until("armed at −35 dBFS", |s| {
        generator_level(s, b) == Some(-35.0)
    })?;
    d.stop()
}
