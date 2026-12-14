//! A measurement's own stimulus against the real daemon: the bar follows the focused
//! measurement, armed or not, while the others' generators play on.

use super::harness::{Cli, R, measuring};
use ac2_proto::Command;
use ac2_proto::model::{GenKey, NoiseColour, Route, StimSignal, StimSpec};
use ac2_proto::units::{Dbfs, MeasId};
use ac2_ui::state::{AppState, Msg, StimPhase};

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
    let pane = d.st.layout.focus;
    d.drop_meas(pane, b);
    d.send(Msg::SelectMeas(b));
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
