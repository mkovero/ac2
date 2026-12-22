//! Which output a new measurement plays on, against the real daemon (fake backend, no
//! sound): made from its dialog with an own output, a loopback input or a plain input as the
//! reference, then armed.

use super::harness::{Cli, Driver, NAME, R};
use ac2_e2e::{Setup, sim_daemon};
use ac2_proto::Command;
use ac2_proto::model::{LoopbackRoute, MeasKind, OUT_BASE, StreamConfig};
use ac2_proto::units::MeasId;
use ac2_scene::new_meas::NewKind;
use ac2_ui::forms::FieldId;
use ac2_ui::state::{Msg, Overlay, StimPhase};

/// The outputs the armed generator of `meas` plays on, as the daemon has it.
fn armed_on(d: &Driver, meas: MeasId) -> Option<Vec<u16>> {
    let g = &d.st.daemon()?.generator;
    let g = g
        .generators
        .iter()
        .find(|g| g.armed && g.key == ac2_proto::model::GenKey::Meas { meas })?;
    Some(g.outputs.iter().map(|r| r.output).collect())
}

/// A measurement of `kind` made from its dialog against `reference`, its other values the
/// dialog's own.
fn make(d: &mut Driver, kind: NewKind, reference: u16) -> R<MeasId> {
    let before: Vec<MeasId> = d.st.measurements().iter().map(|m| m.id).collect();
    d.key("Ctrl+M");
    d.send(Msg::Choose(NewKind::ALL.iter().position(|k| *k == kind)));
    d.until("the dialog", |s| matches!(s.overlay, Overlay::Form(_)))?;
    if let Overlay::Form(f) = &mut d.st.overlay {
        let at = f.fields.iter().position(|x| x.id == FieldId::Reference);
        // An own output passed on the way to the reference leaves nothing behind.
        let at = at.ok_or("reference")?;
        f.set_channel_at(at, Some(OUT_BASE));
        f.set_channel_at(at, Some(OUT_BASE + 1));
        f.set_channel_at(at, Some(reference));
        assert_eq!(f.channel(FieldId::Reference), Some(reference));
        match kind {
            NewKind::Dynamics => {
                f.set_text(FieldId::Pilot, "-40");
                f.set_text(FieldId::Bursts, "-20");
            }
            NewKind::Transfer => {}
            _ => f.set_text(FieldId::Level, "-30, -20"),
        }
    }
    d.key("Enter");
    d.until("the measurement, selected", |s| {
        s.overlay == Overlay::None && s.selected_meas().is_some_and(|m| !before.contains(&m.id))
    })?;
    Ok(d.st.selected_meas().ok_or("measurement")?.id)
}

fn plays_on(loopback: Option<LoopbackRoute>, reference: u16, want: &[u16]) -> R {
    let daemon = sim_daemon(Setup::Empty)?;
    let cli = Cli::connect(daemon.endpoints())?;
    cli.call(Command::StreamOpen {
        config: StreamConfig {
            input_channels: vec![0, 1, 2, OUT_BASE, OUT_BASE + 1],
            output_channels: 2,
            sample_rate_hz: Some(48_000),
            buffer_frames: Some(256),
            loopback,
            ..ac2_ui::sim::demo_stream()
        },
    })?;
    for kind in [
        NewKind::Transfer,
        NewKind::Sweep,
        NewKind::LevelSteps,
        NewKind::Dynamics,
    ] {
        let mut d = Driver::connect(daemon.client_config(NAME), &daemon.describe())?;
        d.until("the stream", |s| s.open_stream().is_some())?;
        let id = make(&mut d, kind, reference)?;
        d.until("the bar on it", |s| s.rig.stimulus.phase == StimPhase::Idle)?;
        d.key("Space");
        d.until("armed", |s| s.rig.stimulus.phase == StimPhase::Armed)?;
        d.until("the daemon's generator armed", |s| {
            s.daemon()
                .is_some_and(|x| x.generator.generators.iter().any(|g| g.armed))
        })?;
        assert_eq!(armed_on(&d, id).as_deref(), Some(want), "{kind:?}");
        let kept = d.st.meas(id).map(|m| m.config.kind.clone());
        match kept {
            Some(MeasKind::Transfer { config }) => assert_eq!(config.reference_input, reference),
            Some(_) => {}
            None => return Err("measurement gone".into()),
        }
        d.stop()?;
        cli.call(Command::MeasDelete {
            meas: id,
            traces: ac2_proto::model::OwnedTraces::Delete,
        })?;
    }
    Ok(())
}

const LOOP: Option<LoopbackRoute> = Some(LoopbackRoute {
    output: 0,
    input: 0,
});

/// Out 2 as the reference: out 2 plays, with a loopback on out 1 or without one.
#[test]
fn an_own_output_as_the_reference_is_the_one_played() -> R {
    plays_on(LOOP, OUT_BASE + 1, &[1])?;
    plays_on(None, OUT_BASE + 1, &[1])
}

/// The loopback's input as the reference: the loopback's output plays, as before.
#[test]
fn a_loopback_input_as_the_reference_plays_its_output() -> R {
    plays_on(LOOP, 0, &[0])
}

/// No loopback, and an input only the patch feeds as the reference: nothing picks an output
/// for it, so the first one plays, as before.
#[test]
fn a_plain_input_as_the_reference_picks_no_output() -> R {
    plays_on(None, 2, &[0])
}
