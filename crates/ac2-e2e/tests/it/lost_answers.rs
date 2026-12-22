//! The daemon's answers to the app held back while its state still arrives: a fire, a
//! sweep, a dynamics and a level-steps run are then what the daemon reports, a stop goes
//! out at once, and an answer that comes after all is over changes nothing.

use std::time::Duration;

use super::harness::{Cli, Driver, R, arm_a_dialog_sweep, measure_from_empty};
use super::link::Relayed;
use ac2_e2e::Setup;
use ac2_scene::stim_bar::StimState;
use ac2_ui::conn::Request;
use ac2_ui::state::{AppState, StimPhase};

/// Longer than every try of a call the daemon does not answer.
const GIVEN_UP: Duration = Duration::from_secs(6);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Sweep,
    LevelSteps,
    Dynamics,
}

const RUNS: [Kind; 3] = [Kind::Sweep, Kind::LevelSteps, Kind::Dynamics];

fn relayed() -> R<(Relayed, Driver)> {
    let rig = Relayed::new(Setup::Empty)?;
    let mut d = Driver::connect(rig.config(), "a relayed rig")?;
    measure_from_empty(&mut d)?;
    Ok((rig, d))
}

fn armed(d: &mut Driver, kind: Kind) -> R {
    match kind {
        Kind::Sweep => arm_a_dialog_sweep(d)?,
        Kind::LevelSteps => {
            super::level_steps::create(d)?;
            d.key("Space");
        }
        Kind::Dynamics => {
            super::dynamics::create(d)?;
            d.key("Space");
        }
    }
    d.until("armed", |s| {
        s.rig.stimulus.phase == StimPhase::Armed
            && s.daemon().is_some_and(|x| x.generator.armed_or_firing())
    })
}

/// The runs the daemon lists, by the newest id of each kind.
fn newest(s: &AppState) -> [Option<u32>; 3] {
    let x = s.daemon();
    [
        x.and_then(|x| x.sweep.as_ref().map(|r| r.id.0)),
        x.and_then(|x| x.level_steps.as_ref().map(|r| r.id.0)),
        x.and_then(|x| x.dynamics.as_ref().map(|r| r.id.0)),
    ]
}

fn firing(s: &AppState) -> bool {
    s.daemon().is_some_and(|x| x.generator.firing())
}

/// All the app says of a call, on its toasts and in the focused pane's heading.
fn said(s: &AppState) -> String {
    let toasts: Vec<&str> = s.toasts.list.iter().map(|t| t.text.as_str()).collect();
    let heading = s.pane_heading(s.layout.focus, std::time::Instant::now());
    format!("{heading} | {}", toasts.join(" | "))
}

/// Nothing is said of the fire or the run but that it plays or played. A stop the daemon
/// did not answer (a run releases its generator with one) is said, and is another call.
fn says_no_doubt(s: &AppState) {
    let said = said(s).replace("did not answer `gen.stop`", "");
    for x in ["refused", "not confirmed", "did not answer"] {
        assert!(!said.contains(x), "{x:?} in {said:?}");
    }
}

/// Pumps for `time`, `check` holding after every message taken.
fn throughout(d: &mut Driver, time: Duration, check: impl Fn(&AppState)) {
    let end = std::time::Instant::now() + time;
    while std::time::Instant::now() < end {
        d.pump();
        check(&d.st);
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// While the daemon plays the shown generator the bar says so; silent, it does not.
fn bar_is_the_daemons(s: &AppState) {
    assert_eq!(
        s.stim_state() == Some(StimState::Firing),
        firing(s),
        "the bar: {:?}, {}",
        s.stim_state(),
        said(s)
    );
}

/// The run's answer never comes: it plays, is followed and ends as one answered, no second
/// one is started by Enter, and nothing is ever called refused.
#[test]
fn slow_a_run_without_an_answer_is_what_the_daemon_reports() -> R {
    for kind in RUNS {
        let (rig, mut d) = relayed()?;
        armed(&mut d, kind)?;
        let before = newest(&d.st);
        rig.hold_answers(true);
        d.key("Enter");
        d.until("the daemon playing", firing)?;
        let run = newest(&d.st);
        assert_ne!(run, before, "{kind:?}");
        assert_eq!(d.st.stim_state(), Some(StimState::Firing), "{kind:?}");
        d.key("Enter");
        throughout(&mut d, Duration::from_millis(300), bar_is_the_daemons);
        d.until_within(Duration::from_secs(60), "the run over", |s| {
            s.rig.stimulus.phase == StimPhase::Idle && !firing(s)
        })?;
        throughout(&mut d, GIVEN_UP, says_no_doubt);
        assert_eq!(newest(&d.st), run, "{kind:?}: one run only");
        // The answers come after all, the run over.
        rig.hold_answers(false);
        throughout(&mut d, Duration::from_millis(500), |s| {
            says_no_doubt(s);
            bar_is_the_daemons(s);
        });
        assert_eq!(d.st.rig.stimulus.phase, StimPhase::Idle, "{kind:?}");
    }
    Ok(())
}

/// The generator's own fire, unanswered past the last try: playing all along, and Enter
/// stops it as ever.
#[test]
fn slow_a_fire_without_an_answer_is_what_the_daemon_reports() -> R {
    let (rig, mut d) = relayed()?;
    d.arm()?;
    rig.hold_answers(true);
    d.play()?;
    throughout(&mut d, GIVEN_UP, |s| {
        bar_is_the_daemons(s);
        says_no_doubt(s);
    });
    rig.hold_answers(false);
    throughout(&mut d, Duration::from_millis(300), bar_is_the_daemons);
    d.key("Enter");
    d.until("stopped", |s| {
        s.rig.stimulus.phase == StimPhase::Idle && !firing(s)
    })
}

/// Neither an answer nor the daemon's state: said as not confirmed, until the state comes.
#[test]
fn slow_an_unanswered_call_is_not_confirmed_until_the_daemon_reports() -> R {
    for kind in [
        None,
        Some(Kind::Sweep),
        Some(Kind::LevelSteps),
        Some(Kind::Dynamics),
    ] {
        let (rig, mut d) = relayed()?;
        match kind {
            Some(k) => armed(&mut d, k)?,
            None => d.arm()?,
        }
        rig.hold_all(true);
        d.key("Enter");
        d.until("the call given up", |s| said(s).contains("not confirmed: "))?;
        assert!(
            !said(&d.st).contains("refused"),
            "{kind:?}: {}",
            said(&d.st)
        );
        let run = newest(&d.st);
        rig.hold_all(false);
        d.until("the daemon's word on it", |s| {
            !said(s).contains("not confirmed: ") && (firing(s) || newest(s) != run)
        })?;
        d.key("Escape");
        d.until("silent", |s| !firing(s))?;
    }
    Ok(())
}

/// Esc with the answer outstanding stops the daemon at once, not after the last try.
#[test]
fn slow_a_stop_waits_for_no_answer() -> R {
    for kind in [
        None,
        Some(Kind::Sweep),
        Some(Kind::LevelSteps),
        Some(Kind::Dynamics),
    ] {
        for key in ["Escape", "Space"] {
            // Space never ends a run.
            if kind.is_some() && key == "Space" {
                continue;
            }
            let (rig, mut d) = relayed()?;
            match kind {
                Some(k) => armed(&mut d, k)?,
                None => d.arm()?,
            }
            rig.hold_answers(true);
            d.key("Enter");
            d.until("the daemon playing", firing)?;
            d.key(key);
            d.until_within(Duration::from_secs(1), "the daemon silent", |s| !firing(s))?;
            rig.hold_answers(false);
            d.until("the stop landed", |s| {
                s.rig.stimulus.phase == StimPhase::Idle
            })?;
            throughout(&mut d, Duration::from_secs(2), |s| {
                assert!(!firing(s), "{kind:?} plays again");
                says_no_doubt(s);
            });
        }
    }
    Ok(())
}

/// Esc ends a loopback detection the daemon has not answered, and says so to its dialog.
#[test]
fn slow_a_stop_ends_a_detection_without_an_answer() -> R {
    let (rig, mut d) = relayed()?;
    let cli = Cli::connect(rig.endpoints())?;
    let open = d.st.open_stream().ok_or("a stream")?.clone();
    rig.hold_answers(true);
    d.conn.send(Request::DetectLoopback(
        ac2_ui::stream_dialog::DetectRequest {
            backend: open.backend,
            device: open.input_device.clone(),
            output_device: open.output_device.clone(),
            output: 0,
            level: ac2_proto::units::Dbfs(-40.0),
        },
    ));
    d.key("Escape");
    d.until_within(Duration::from_secs(1), "the detection ended", |s| {
        said(s).contains("detect loopback: stopped")
    })?;
    throughout(&mut d, Duration::from_secs(2), |_| {
        assert!(!cli.state().is_some_and(|s| s.generator.firing()));
    });
    Ok(())
}

/// Esc before the daemon has even reported the run: silent, and it stays so.
#[test]
fn slow_a_stop_right_behind_enter_leaves_silence() -> R {
    let (rig, mut d) = relayed()?;
    let cli = Cli::connect(rig.endpoints())?;
    armed(&mut d, Kind::Sweep)?;
    rig.hold_answers(true);
    d.key("Enter");
    d.key("Escape");
    // Well before the run's last try is given up.
    d.until_within(Duration::from_secs(1), "disarmed", |s| {
        s.daemon().is_some_and(|x| !x.generator.armed_or_firing())
    })?;
    throughout(&mut d, GIVEN_UP, |_| {
        assert!(!cli.state().is_some_and(|s| s.generator.firing()));
    });
    Ok(())
}
