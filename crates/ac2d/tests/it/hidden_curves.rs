//! A measurement's live curves shown or hidden (`meas.visible`): kept by the daemon with the
//! measurement, so every client hides the same; display only, so the job runs on. It comes
//! back after a session save and load and after a daemon restart: a session measurement from
//! the autosave, a rig meter from the rig settings.
#![allow(clippy::unwrap_used)]

use crate::common;
use crate::rig_meas::{rig_json, rig_meter, start};

use ac2_proto::model::*;
use ac2_proto::units::*;
use ac2_proto::{Command, ErrorCode, MeasVisibleArgs};
use common::*;

fn shown(c: &mut Client, id: MeasId) -> bool {
    c.state()
        .measurements
        .into_iter()
        .find(|m| m.id == id)
        .unwrap_or_else(|| panic!("no measurement {id}"))
        .visible
}

fn hide(c: &mut Client, meas: MeasId, visible: bool) -> Measurement {
    c.measurement(Command::MeasVisible(MeasVisibleArgs { meas, visible }))
}

fn spectrum(name: &str) -> MeasConfig {
    MeasConfig {
        scope: MeasScope::Session,
        name: name.into(),
        kind: MeasKind::Spectrum {
            config: SpectrumConfig::on_input(1),
        },
        stimulus: None,
    }
}

/// Every kind that draws a live curve can be hidden (a transfer, a spectrum, an SPL meter of
/// the session or of the rig): the reply carries it hidden, its configuration and job
/// untouched. A measurement the daemon does not hold is `not_found`.
#[test]
fn every_measurement_can_be_hidden_and_keeps_measuring() {
    let dir = tempfile::tempdir().unwrap();
    let (h, _backend) = start("hidden-kinds", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    let c = &mut c;
    for config in [
        transfer("Main"),
        spectrum("Spec"),
        spl("FOH", 1),
        rig_meter("Rig"),
    ] {
        let m = c.measurement(Command::MeasCreate { config });
        assert!(m.visible, "a new measurement is shown");
        let hidden = hide(c, m.id, false);
        assert!(!hidden.visible);
        assert_eq!(hidden.config, m.config);
        assert_eq!(
            hidden.config_rev, m.config_rev,
            "hiding is not a new config"
        );
        assert_eq!(hidden.edit_rev, m.edit_rev);
        assert_eq!(hidden.running, m.running);
        assert!(!shown(c, m.id));
    }
    let e = c
        .call(Command::MeasVisible(MeasVisibleArgs {
            meas: MeasId(99),
            visible: false,
        }))
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::NotFound);
    h.shutdown();
}

#[test]
fn a_hidden_measurement_survives_a_session_save_and_load() {
    let dir = tempfile::tempdir().unwrap();
    let (h, _backend) = start("hidden-session", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    let c = &mut c;
    let a = c.measurement(Command::MeasCreate {
        config: transfer("Main"),
    });
    let b = c.measurement(Command::MeasCreate {
        config: spectrum("Spec"),
    });
    hide(c, a.id, false);
    let session = SessionRef::Name {
        name: "hidden".into(),
    };
    c.ok(Command::FileSave {
        session: session.clone(),
        overwrite: true,
    });
    c.ok(Command::FileNew { discard: true });
    assert!(c.state().measurements.is_empty());
    c.ok(Command::FileLoad {
        session,
        discard: true,
    });
    assert!(!shown(c, a.id));
    assert!(shown(c, b.id));
    h.shutdown();
}

/// A session measurement comes back hidden from the autosave, a rig meter from the rig
/// settings (`visible` beside its colour and layout); shown again, that is kept too.
#[test]
fn a_hidden_measurement_survives_a_daemon_restart() {
    let dir = tempfile::tempdir().unwrap();
    let (h, _backend) = start("hidden-restart", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    let a = c
        .measurement(Command::MeasCreate {
            config: transfer("Main"),
        })
        .id;
    let meter = c
        .measurement(Command::MeasCreate {
            config: rig_meter("FOH"),
        })
        .id;
    hide(&mut c, a, false);
    hide(&mut c, meter, false);
    assert_eq!(rig_json(dir.path())["meters"][0]["visible"], false);
    drop(c);
    h.shutdown();

    let (h, _backend) = start("hidden-restart-again", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    assert!(!shown(&mut c, a));
    assert!(!shown(&mut c, meter));
    hide(&mut c, a, true);
    hide(&mut c, meter, true);
    drop(c);
    h.shutdown();

    let (h, _backend) = start("hidden-restart-third", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    assert!(shown(&mut c, a));
    assert!(shown(&mut c, meter));
    drop(c);
    h.shutdown();
}
