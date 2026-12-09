//! A measurement's own stimulus against the real daemon: the bar follows the focused
//! measurement at idle, and stays with the armed-from one while armed.

use super::harness::{Cli, R, measuring};
use ac2_proto::Command;
use ac2_proto::model::{NoiseColour, Route, StimSignal, StimSpec};
use ac2_proto::units::{Dbfs, MeasId};
use ac2_ui::state::{AppState, Msg, StimPhase};

/// The level the daemon's generator holds, armed or playing.
fn generator_level(s: &AppState) -> Option<f64> {
    let g = super::harness::my_adhoc(s)?;
    g.kind
        .spec()
        .filter(|_| g.armed)
        .map(|x| x.settings().level.0)
}

/// Two transfers keeping different levels: one armed, the other focused, the generator
/// unchanged; once stopped, Space arms the focused one's level.
#[test]
fn an_armed_measurements_stimulus_holds_while_another_is_focused() -> R {
    let (daemon, mut d) = measuring()?;
    let a = d.st.selected_meas().cloned().ok_or("measurement")?;
    // The arm of the rig's own settings in `measuring` was stored with it.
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
        routes: vec![Route::unity(0)],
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
    d.until("armed at −20 dBFS", |s| generator_level(s) == Some(-20.0))?;
    // The second focused and selected: nothing changes under the armed generator.
    let pane = d.st.layout.focus;
    d.drop_meas(pane, b);
    d.send(Msg::SelectMeas(b));
    d.until("the pane on the second", |s| {
        s.pane_meas(pane).is_some_and(|m| m.id == b)
    })?;
    for _ in 0..20 {
        d.pump();
    }
    assert_eq!(d.st.rig.stimulus.phase, StimPhase::Armed);
    assert_eq!(generator_level(&d.st), Some(-20.0));
    assert_eq!(d.st.rig.stimulus.level, Dbfs(-20.0));
    d.stop()?;
    d.until("the bar on the second", |s| {
        s.rig.stimulus.level == Dbfs(-30.0)
    })?;
    d.arm()?;
    d.until("armed at −30 dBFS", |s| generator_level(s) == Some(-30.0))?;
    d.stop()
}
