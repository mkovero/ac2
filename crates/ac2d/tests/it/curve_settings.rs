//! What a transfer measurement keeps about how its curves read: the polarity of its live
//! curve (`meas.polarity`), the coherence under which its panes leave columns out
//! (`meas.coherence_mask`) and the curve its panes refer phase to (`meas.phase_reference`).
//! None of it touches the job; all of it comes back after a session save and load and after
//! a daemon restart from its autosave.
#![allow(clippy::unwrap_used)]

use crate::common;

use std::path::Path;
use std::time::Duration;

use ac2_proto::model::*;
use ac2_proto::units::*;
use ac2_proto::event::{Change, Patch};
use ac2_proto::{Command, ErrorCode};
use ac2d::{AutosaveConfig, Daemon, Handle};
use common::*;

const T: Duration = Duration::from_secs(5);

fn start(name: &str, dir: &Path) -> Handle {
    init_log();
    let mut cfg = config(manual_rig(), inproc(&unique(name)));
    cfg.session_dir = Some(dir.join("sessions"));
    cfg.autosave = Some(AutosaveConfig {
        dir: dir.join("autosave"),
        restore: true,
    });
    Daemon::start(cfg).unwrap()
}

fn meas_of(c: &mut Client, id: MeasId) -> Measurement {
    c.state()
        .measurements
        .into_iter()
        .find(|m| m.id == id)
        .unwrap_or_else(|| panic!("no measurement {id}"))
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

/// What the three settings read on `m`.
fn settings(m: &Measurement) -> (Polarity, Option<f64>, Option<CurveRef>) {
    (m.polarity, m.coherence_mask, m.phase_reference)
}

/// Sets the three settings of a new transfer measurement `Main` (its phase referred to the
/// live curve of `Other`), checking each keeps the job; returns both ids and what was set.
fn set_all(c: &mut Client) -> (MeasId, MeasId, (Polarity, Option<f64>, Option<CurveRef>)) {
    let a = c.measurement(Command::MeasCreate {
        config: transfer("Main"),
    });
    let b = c.measurement(Command::MeasCreate {
        config: transfer("Other"),
    });
    assert_eq!(settings(&a), (Polarity::Normal, None, None));
    let m = c.measurement(Command::MeasPolarity(ac2_proto::MeasPolarityArgs {
        meas: a.id,
        polarity: Polarity::Inverted,
    }));
    assert_eq!(m.config_rev, a.config_rev, "a polarity is not a new config");
    assert_eq!(m.edit_rev, a.edit_rev);
    c.ok(Command::MeasCoherenceMask(
        ac2_proto::MeasCoherenceMaskArgs {
            meas: a.id,
            below: Some(0.7),
        },
    ));
    let reference = Some(CurveRef::Live { meas: b.id });
    let m = c.measurement(Command::MeasPhaseReference(
        ac2_proto::MeasPhaseReferenceArgs {
            meas: a.id,
            reference,
        },
    ));
    assert_eq!(m.config_rev, a.config_rev);
    let want = (Polarity::Inverted, Some(0.7), reference);
    assert_eq!(settings(&m), want);
    (a.id, b.id, want)
}

#[test]
fn curve_settings_are_refused_where_they_mean_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let h = start("curve-refused", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    let c = &mut c;
    let s = c.measurement(Command::MeasCreate {
        config: spectrum("Spec"),
    });
    let a = c.measurement(Command::MeasCreate {
        config: transfer("Main"),
    });
    for cmd in [
        Command::MeasPolarity(ac2_proto::MeasPolarityArgs {
            meas: s.id,
            polarity: Polarity::Inverted,
        }),
        Command::MeasCoherenceMask(ac2_proto::MeasCoherenceMaskArgs {
            meas: s.id,
            below: Some(0.5),
        }),
        Command::MeasPhaseReference(ac2_proto::MeasPhaseReferenceArgs {
            meas: s.id,
            reference: None,
        }),
        Command::MeasCoherenceMask(ac2_proto::MeasCoherenceMaskArgs {
            meas: a.id,
            below: Some(0.0),
        }),
        Command::MeasCoherenceMask(ac2_proto::MeasCoherenceMaskArgs {
            meas: a.id,
            below: Some(1.0),
        }),
        Command::MeasCoherenceMask(ac2_proto::MeasCoherenceMaskArgs {
            meas: a.id,
            below: Some(f64::NAN),
        }),
    ] {
        let e = c.call(cmd.clone()).unwrap_err();
        assert_eq!(e.code, ErrorCode::Invalid, "{cmd:?}");
    }
    let e = c
        .call(Command::MeasPhaseReference(
            ac2_proto::MeasPhaseReferenceArgs {
                meas: a.id,
                reference: Some(CurveRef::Trace { trace: TraceId(99) }),
            },
        ))
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::NotFound);
    assert_eq!(settings(&meas_of(c, a.id)), (Polarity::Normal, None, None));
    h.shutdown();
}

/// The daemon decides what a phase reference may name, whatever a client sends: a curve with
/// a phase that exists. Its own live curve and another transfer measurement's are taken, as
/// is a stored transfer curve; a spectrum's live curve and a target curve (magnitude only)
/// are `invalid`, an id it does not hold `not_found`; a refusal leaves the reference as it was.
#[test]
fn a_phase_reference_names_an_existing_curve_with_a_phase() {
    let dir = tempfile::tempdir().unwrap();
    let h = start("phase-reference-refused", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    let c = &mut c;
    let s = c.measurement(Command::MeasCreate {
        config: spectrum("Spec"),
    });
    let a = c.measurement(Command::MeasCreate {
        config: transfer("Main"),
    });
    let b = c.measurement(Command::MeasCreate {
        config: transfer("Other"),
    });
    let target = c.trace(Command::TraceTarget(ac2_proto::TraceTargetArgs {
        curve: TargetCurve::Flat,
        name: "flat".into(),
        owner: TraceOwner::Meas { meas: a.id },
    }));
    assert_eq!(target.kind, TraceKind::Target);
    let stored = import_fixture(c, "rew_export.txt", "rew_export.txt", TraceOwner::Imported);
    assert_eq!(stored.kind, TraceKind::Transfer);
    let set = |c: &mut Client, reference| {
        c.call(Command::MeasPhaseReference(
            ac2_proto::MeasPhaseReferenceArgs {
                meas: a.id,
                reference: Some(reference),
            },
        ))
    };
    let kept = Some(CurveRef::Live { meas: a.id });
    for ok in [
        CurveRef::Live { meas: b.id },
        CurveRef::Trace { trace: stored.id },
        CurveRef::Live { meas: a.id },
    ] {
        let m = set(c, ok).unwrap().measurement();
        assert_eq!(m.phase_reference, Some(ok));
    }
    for (refused, code) in [
        (CurveRef::Live { meas: s.id }, ErrorCode::Invalid),
        (CurveRef::Trace { trace: target.id }, ErrorCode::Invalid),
        (CurveRef::Live { meas: MeasId(99) }, ErrorCode::NotFound),
        (CurveRef::Trace { trace: TraceId(99) }, ErrorCode::NotFound),
    ] {
        let e = set(c, refused).unwrap_err();
        assert_eq!(e.code, code, "{refused:?}");
        assert_eq!(meas_of(c, a.id).phase_reference, kept, "{refused:?}");
    }
    h.shutdown();
}

#[test]
fn curve_settings_survive_a_session_save_and_load() {
    let dir = tempfile::tempdir().unwrap();
    let h = start("curve-session", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    let c = &mut c;
    let (a, b, want) = set_all(c);
    c.ok(Command::FileSave {
        session: SessionRef::Name {
            name: "curves".into(),
        },
        overwrite: true,
    });
    c.ok(Command::FileNew { discard: true });
    assert!(c.state().measurements.is_empty());
    c.ok(Command::FileLoad {
        session: SessionRef::Name {
            name: "curves".into(),
        },
        discard: true,
    });
    assert_eq!(settings(&meas_of(c, a)), want);
    assert_eq!(settings(&meas_of(c, b)), (Polarity::Normal, None, None));
    h.shutdown();
}

#[test]
fn curve_settings_survive_a_daemon_restart() {
    let dir = tempfile::tempdir().unwrap();
    let h = start("curve-restart", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    let (a, _, want) = set_all(&mut c);
    drop(c);
    h.shutdown();

    let h = start("curve-restart-again", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    assert_eq!(settings(&meas_of(&mut c, a)), want);
    // Back to as measured, and that is kept too.
    c.ok(Command::MeasPolarity(ac2_proto::MeasPolarityArgs {
        meas: a,
        polarity: Polarity::Normal,
    }));
    c.ok(Command::MeasCoherenceMask(
        ac2_proto::MeasCoherenceMaskArgs {
            meas: a,
            below: None,
        },
    ));
    c.ok(Command::MeasPhaseReference(
        ac2_proto::MeasPhaseReferenceArgs {
            meas: a,
            reference: None,
        },
    ));
    drop(c);
    h.shutdown();
    let h = start("curve-restart-third", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    assert_eq!(
        settings(&meas_of(&mut c, a)),
        (Polarity::Normal, None, None)
    );
    drop(c);
    h.shutdown();
}

/// Deleting the curve a measurement's phase is referred to clears the reference, as
/// `meas.phase_reference` with none would: clients hear it as a change of that measurement,
/// and a restart finds none, rather than a name that resolves to nothing (or, given out
/// again, to a curve nobody chose).
#[test]
fn deleting_the_referenced_curve_clears_the_reference() {
    let dir = tempfile::tempdir().unwrap();
    let h = start("phase-reference-deleted", dir.path());
    let (mut c, sub) = connect(&h, &[b"evt"]);
    let (a, b, _) = set_all(&mut c);
    let cleared = |sub: &Sub| {
        sub.event(T, |e| {
            matches!(&e.change, Change::Measurement(Patch::Set(m))
                if m.id == a && m.phase_reference.is_none())
        })
        .expect("the referencing measurement's change")
    };
    let rev = c.ack(Command::MeasDelete {
        meas: b,
        traces: OwnedTraces::Keep,
    });
    let e = cleared(&sub);
    assert!(
        rev.0 >= e.rev.0,
        "the deletion's answer covers the reference it cleared"
    );
    assert_eq!(meas_of(&mut c, a).phase_reference, None);

    let stored = import_fixture(&mut c, "rew_export.txt", "rew_export.txt", TraceOwner::Imported);
    c.ok(Command::MeasPhaseReference(
        ac2_proto::MeasPhaseReferenceArgs {
            meas: a,
            reference: Some(CurveRef::Trace { trace: stored.id }),
        },
    ));
    c.ok(Command::TraceDelete { trace: stored.id });
    cleared(&sub);
    assert_eq!(meas_of(&mut c, a).phase_reference, None);
    drop(c);
    h.shutdown();

    let h = start("phase-reference-deleted-again", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    assert_eq!(meas_of(&mut c, a).phase_reference, None);
    assert_eq!(meas_of(&mut c, a).coherence_mask, Some(0.7), "the rest is kept");
    drop(c);
    h.shutdown();
}
