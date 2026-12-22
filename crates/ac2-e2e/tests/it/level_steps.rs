//! A level-steps measurement from the app against the real daemon (fake backend, no
//! sound): made from the chooser's form, armed with Space on its Sweep / distortion pane,
//! played with Enter, and its stored run read as the CLI's table in the pane (G).

use super::harness::{Driver, R, measuring};
use ac2_proto::model::{MeasKind, TraceKind};
use ac2_proto::samples::OneGen;
use ac2_scene::distortion::StepsLook;
use ac2_scene::theme::Theme;
use ac2_ui::forms::{FieldId, FormKind, Value};
use ac2_ui::state::{AppState, Msg, Overlay, PaneKind, StimPhase};

fn runs(s: &AppState) -> usize {
    s.daemon().map_or(0, |x| {
        x.traces
            .iter()
            .filter(|t| t.kind == TraceKind::LevelSteps)
            .count()
    })
}

/// Two steps of 1 s from the chooser's form: the measurement made, its pane focused.
pub fn create(d: &mut Driver) -> R {
    d.key("Ctrl+M");
    let at = ac2_scene::new_meas::NewKind::ALL
        .iter()
        .position(|k| *k == ac2_scene::new_meas::NewKind::LevelSteps)
        .ok_or("the Level steps row")?;
    d.send(Msg::Choose(Some(at)));
    d.until(
        "the level-steps dialog",
        |s| matches!(&s.overlay, Overlay::Form(f) if f.kind == FormKind::LevelSteps),
    )?;
    if let Overlay::Form(f) = &mut d.st.overlay {
        assert_eq!(f.channel(FieldId::Reference), Some(0));
        assert_eq!(f.channel(FieldId::Measurement), Some(1));
        f.set_text(FieldId::Level, "-30, -20");
        // The shortest dwell: 1 s a step.
        for x in &mut f.fields {
            if x.id == FieldId::Dwell
                && let Value::Choice { index, .. } = &mut x.value
            {
                *index = 0;
            }
        }
    }
    d.key("Enter");
    d.until("the measurement made, its pane focused", |s| {
        s.layout.focus_kind() == PaneKind::Distortion
            && s.pane_meas(s.layout.focus)
                .is_some_and(|m| matches!(m.config.kind, MeasKind::LevelSteps { .. }))
    })?;
    Ok(())
}

#[test]
fn a_level_steps_run_from_the_app_reads_as_the_clis_table() -> R {
    let (_daemon, mut d) = measuring()?;
    create(&mut d)?;
    assert_eq!(crate::common::visible(&d.st), [PaneKind::Distortion]);
    assert!(d.st.daemon().is_some_and(|x| !x.generator.armed()));
    d.key("Space");
    d.until("armed", |s| s.rig.stimulus.phase == StimPhase::Armed)?;
    d.key("Enter");
    d.until("the run stored and drawn", |s| {
        runs(s) == 1 && s.rig.steps_run.run.is_none() && s.pane_steps(s.layout.focus).is_some()
    })?;
    d.until("the stimulus off", |s| {
        s.rig.stimulus.phase == StimPhase::Idle
            && s.daemon()
                .is_some_and(|x| !x.generator.armed() && !x.generator.firing())
    })?;
    d.key("G");
    assert_eq!(
        d.st.steps_panes.get(&d.st.layout.focus).map(|p| p.look),
        Some(StepsLook::Table)
    );
    let now = ac2_ui::scenes::Now {
        instant: std::time::Instant::now(),
        wall: ac2_proto::units::WallNs(0),
    };
    let scene = ac2_ui::scenes::sweep(
        &d.st,
        d.st.layout.focus,
        &Theme::dark(),
        ac2_scene::primitives::Viewport::new(1200.0, 700.0),
        now,
    )
    .scene();
    let said: Vec<String> = scene
        .layers
        .iter()
        .flat_map(|l| &l.labels)
        .map(|l| l.text.trim().to_owned())
        .collect();
    assert!(
        said.iter()
            .any(|x| x.contains("2 of 2 steps at") && x.contains("1.0 s each")),
        "{said:?}"
    );
    for col in ["dBFS", "out dBFS", "gain", "THD", "THD+N"] {
        assert!(said.iter().any(|x| x == col), "{col}: {said:?}");
    }
    assert!(said.iter().any(|x| x == "−30.0"), "{said:?}");
    assert!(said.iter().any(|x| x == "−20.0"), "{said:?}");
    Ok(())
}
