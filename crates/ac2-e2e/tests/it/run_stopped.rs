//! A sweep, a dynamics and a level-steps run stopped by this app, by another client and by
//! a lowered maximum level, against the real daemon: only this app's own stop leaves
//! nothing in the heading of the run's pane.

use super::harness::{Cli, Driver, R, arm_a_dialog_sweep, measuring};
use ac2_proto::Command;
use ac2_proto::model::GenWhich;
use ac2_proto::samples::OneGen;
use ac2_proto::units::Dbfs;
use ac2_ui::state::{AppState, StimPhase};

fn heading(s: &AppState) -> String {
    s.pane_heading(s.layout.focus, std::time::Instant::now())
}

/// The run the focused pane's measurement was armed for plays.
fn played(d: &mut Driver) -> R {
    d.until("armed", |s| s.rig.stimulus.phase == StimPhase::Armed)?;
    d.key("Enter");
    d.until("the run under way", |s| {
        s.rig.stimulus.phase == StimPhase::Firing
            && s.daemon().is_some_and(|x| x.generator.firing())
    })
}

fn over(d: &mut Driver) -> R {
    d.until("the run over, the stimulus off", |s| {
        s.rig.stimulus.phase == StimPhase::Idle
            && s.rig.sweep.run.is_none()
            && s.rig.dynamics_run.run.is_none()
            && s.rig.steps_run.run.is_none()
            && s.daemon().is_some_and(|x| !x.generator.armed_or_firing())
    })
}

fn each_stop(d: &mut Driver, cli: &Cli) -> R {
    played(d)?;
    d.key("Escape");
    over(d)?;
    assert!(!heading(&d.st).contains("stopped"), "{}", heading(&d.st));

    d.key("Space");
    played(d)?;
    cli.call(Command::GenStop {
        which: GenWhich::All,
    })?;
    over(d)?;
    d.until("why, in the heading", |s| {
        heading(s).ends_with("run stopped: the stimulus was stopped")
    })?;

    d.key("Space");
    played(d)?;
    let max_level = |dbfs| {
        Command::GenMaxLevel(ac2_proto::GenMaxLevelArgs {
            max_level: Dbfs(dbfs),
            confirm: Some(Dbfs(dbfs)),
        })
    };
    let was = d.st.daemon().ok_or("a daemon")?.generator.max_level;
    cli.call(max_level(-60.0))?;
    over(d)?;
    d.until("the lowered level, in the heading", |s| {
        heading(s).contains("run stopped: the max level was lowered")
    })?;
    cli.call(max_level(was.0))?;
    let raised = |s: &AppState| s.daemon().is_some_and(|x| x.generator.max_level == was);
    d.until("the max raised again", raised)?;

    // Armed only: the daemon disarms it, and the app says so, with the max as the reason once
    // it knows the new one: the daemon's disarm can reach it just before the lowered max.
    d.key("Space");
    d.until("armed again", |s| {
        s.rig.stimulus.phase == StimPhase::Armed && s.daemon().is_some_and(|x| x.generator.armed())
    })?;
    cli.call(max_level(-60.0))?;
    d.until("disarmed", |s| {
        s.rig.stimulus.phase == StimPhase::Idle && !s.run_planned()
    })?;
    let why = [Some(Dbfs(-60.0)), None].map(ac2_scene::stim_rows::disarmed_by_daemon);
    d.until("the disarm said", |s| {
        (s.toasts.list.last()).is_some_and(|t| why.contains(&t.text))
    })?;
    d.key("Enter");
    assert!(!d.st.run_planned() && d.st.rig.stimulus.phase == StimPhase::Idle);
    cli.call(max_level(was.0))?;
    Ok(())
}

#[test]
fn a_sweep_stopped_by_others_says_why() -> R {
    let (daemon, mut d) = measuring()?;
    let cli = Cli::connect(daemon.endpoints())?;
    arm_a_dialog_sweep(&mut d)?;
    each_stop(&mut d, &cli)
}

#[test]
fn a_dynamics_run_stopped_by_others_says_why() -> R {
    let (daemon, mut d) = measuring()?;
    let cli = Cli::connect(daemon.endpoints())?;
    super::dynamics::create(&mut d)?;
    d.key("Space");
    each_stop(&mut d, &cli)
}

#[test]
fn a_level_steps_run_stopped_by_others_says_why() -> R {
    let (daemon, mut d) = measuring()?;
    let cli = Cli::connect(daemon.endpoints())?;
    super::level_steps::create(&mut d)?;
    d.key("Space");
    each_stop(&mut d, &cli)
}
