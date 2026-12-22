//! Every measurement dialog, new and edit, refused by the real daemon (fake backend, no
//! sound): open again as typed with the daemon's reason, nothing stored, armed or
//! remembered; corrected, it goes through.

use super::harness::{Driver, R, measuring};
use ac2_proto::samples::OneGen;
use ac2_scene::new_meas::NewKind;
use ac2_ui::forms::{FieldId, Form};
use ac2_ui::keys::CommandId;
use ac2_ui::state::{AppState, Msg, Overlay, StimPhase};

fn form(s: &AppState) -> Option<&Form> {
    match &s.overlay {
        Overlay::Form(f) => Some(f),
        _ => None,
    }
}

/// The open dialog named longer than the daemon takes, Enter: refused, back as typed. The
/// name is then as it was.
fn refused(d: &mut Driver, what: &str) -> R {
    d.synced()?;
    let stored: Vec<_> = (d.st.measurements().iter())
        .map(|m| (m.id, m.config.clone()))
        .collect();
    let used = d.st.prefs.dialogs.clone();
    let Overlay::Form(f) = &mut d.st.overlay else {
        return Err(format!("{what}: no dialog").into());
    };
    let name = f.text(FieldId::Name).to_owned();
    f.set_text(FieldId::Pilot, "-40.5");
    f.set_text(FieldId::Bursts, "-20.5");
    f.set_text(FieldId::Durations, "10ms, 100ms");
    f.set_text(FieldId::Level, "-30.5, -25.5");
    f.set_text(FieldId::Name, &"n".repeat(200));
    let mut typed = f.clone();
    d.key("Enter");
    d.until(&format!("{what}: the dialog back"), |s| {
        form(s).is_some_and(|f| f.error.is_some())
    })?;
    typed.error = form(&d.st).and_then(|f| f.error.clone());
    assert!(
        typed.error.as_ref().is_some_and(|e| e.contains("name")),
        "{what}: {:?}",
        typed.error
    );
    assert_eq!(form(&d.st), Some(&*typed), "{what}");
    d.synced()?;
    let now: Vec<_> = (d.st.measurements().iter())
        .map(|m| (m.id, m.config.clone()))
        .collect();
    assert_eq!(now, stored, "{what}: stored");
    assert_eq!(d.st.prefs.dialogs, used, "{what}: remembered");
    assert_eq!(d.st.rig.stimulus.phase, StimPhase::Idle, "{what}");
    assert!(
        d.st.daemon()
            .is_some_and(|x| !x.generator.armed() && !x.generator.firing()),
        "{what}: armed"
    );
    if let Overlay::Form(f) = &mut d.st.overlay {
        f.set_text(FieldId::Name, &name);
    }
    Ok(())
}

#[test]
fn every_refused_dialog_comes_back_as_typed_with_nothing_stored() -> R {
    let (_daemon, mut d) = measuring()?;
    for kind in [
        NewKind::Transfer,
        NewKind::Spectrum,
        NewKind::Rta,
        NewKind::Spl,
        NewKind::Sweep,
        NewKind::Dynamics,
        NewKind::LevelSteps,
        NewKind::Math,
    ] {
        let new = format!("new {kind:?}");
        d.key("Ctrl+M");
        d.send(Msg::Choose(NewKind::ALL.iter().position(|k| *k == kind)));
        d.until(&new, |s| form(s).is_some())?;
        refused(&mut d, &new)?;
        if kind == NewKind::Spl {
            // Edited on the SPL / Leq page, not in a dialog.
            d.key("Escape");
            continue;
        }
        let before: Vec<_> = d.st.measurements().iter().map(|m| m.id).collect();
        d.key("Enter");
        d.until(&format!("{new} made"), |s| {
            s.overlay == Overlay::None && s.selected_meas().is_some_and(|m| !before.contains(&m.id))
        })?;
        d.synced()?;
        let edit = format!("edit {kind:?}");
        d.send(Msg::Command(CommandId::EditMeas));
        d.until(&edit, |s| form(s).is_some())?;
        refused(&mut d, &edit)?;
        d.key("Enter");
        d.synced()?;
        assert_eq!(d.st.overlay, Overlay::None, "{edit}");
    }
    Ok(())
}
