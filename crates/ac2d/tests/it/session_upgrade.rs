//! A session of an earlier format version, read by a real daemon (fake backend), at start
//! from the autosave and at `file.load`: from the floor up it is upgraded in place, its
//! original kept beside it as `session.json.v<N>` and never written over; older than the
//! floor, or newer than this build, it is set aside as before.
//!
//! The format has no step yet (the floor is this build's version), so the seam is driven by
//! a step table of the tests' own ([`PRETEND`]), given to the daemon as its config's
//! `session_upgrade`: this build's manifest less a field, called the version before, and a
//! step that puts the field back. Without the step it would not read at all.
#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};

use ac2_proto::Command;
use ac2_proto::model::{EqEdit, Polarity, SessionRef, SetAsideCause, StateFile};
use ac2_proto::units::Db;
use ac2_traces::session::upgrade::{STEPS, Step, Steps};
use ac2_traces::session::{FLOOR, VERSION};
use serde_json::{Map, Value};

use crate::common::{connect, spl, transfer};
use crate::set_aside::{shown, start_with};

/// The version the pretended old manifest says.
const OLD: u32 = VERSION - 1;

/// The pretended format `OLD` had no `remote_inputs`: none were taken.
fn remote_inputs_none(doc: &mut Map<String, Value>) {
    doc.insert("remote_inputs".into(), Value::Array(Vec::new()));
}

static PRETEND: Steps = Steps::new(
    OLD,
    &[Step {
        from: OLD,
        apply: remote_inputs_none,
    }],
);

/// A session written by this build in `dir` (an autosave, and saved as `sessions/kept`):
/// an SPL meter, and a transfer measurement with an offset, inverted, holding an EQ set.
fn seed(dir: &Path) {
    let (h, _backend) = start_with("upgrade-seed", dir, false, |_| {});
    let (mut c, _sub) = connect(&h, &[]);
    c.ok(Command::MeasCreate {
        config: spl("meter", 1),
    });
    c.ok(Command::MeasCreate {
        config: transfer("tf"),
    });
    let tf = tf_of(&mut c);
    c.ok(Command::MeasOffset {
        meas: tf.id,
        offset: Db(-3.0),
    });
    c.ok(Command::MeasPolarity(ac2_proto::MeasPolarityArgs {
        meas: tf.id,
        polarity: Polarity::Inverted,
    }));
    c.ok(Command::MeasEq {
        meas: tf.id,
        edit: EqEdit::New {
            name: Some("house".into()),
            realisation: None,
            peak_q: None,
            sections: Vec::new(),
        },
    });
    c.ok(Command::FileSave {
        session: SessionRef::Name {
            name: "kept".into(),
        },
        overwrite: true,
    });
    drop(c);
    h.shutdown();
}

fn tf_of(c: &mut crate::common::Client) -> ac2_proto::model::Measurement {
    c.state()
        .measurements
        .into_iter()
        .find(|m| m.config.name == "tf")
        .expect("tf")
}

/// Makes the manifest at `p` one of `version`, in the shape [`PRETEND`] upgrades: less
/// `remote_inputs`. Returns its bytes.
fn pretend_old(p: &Path, version: u32) -> Vec<u8> {
    let mut j: Value = serde_json::from_slice(&std::fs::read(p).unwrap()).unwrap();
    j["version"] = version.into();
    assert!(j.as_object_mut().unwrap().remove("remote_inputs").is_some());
    let bytes = serde_json::to_vec_pretty(&j).unwrap();
    std::fs::write(p, &bytes).unwrap();
    bytes
}

/// The kept originals beside the manifest `p`.
fn originals(p: &Path) -> Vec<PathBuf> {
    let name = p.file_name().unwrap().to_string_lossy().into_owned();
    let mut v: Vec<PathBuf> = std::fs::read_dir(p.parent().unwrap())
        .unwrap()
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with(&format!("{name}.v"))
        })
        .map(|e| e.path())
        .collect();
    v.sort();
    v
}

/// What comes back whole: both measurements, the transfer one with its offset, polarity
/// and EQ set.
fn check_whole(state: &ac2_proto::model::State) {
    assert!(state.measurements.iter().any(|m| m.config.name == "meter"));
    let tf = state
        .measurements
        .iter()
        .find(|m| m.config.name == "tf")
        .expect("tf");
    assert_eq!(tf.offset, Db(-3.0));
    assert_eq!(tf.polarity, Polarity::Inverted);
    assert_eq!(
        tf.eq
            .iter()
            .map(|s| s.body.name.as_str())
            .collect::<Vec<_>>(),
        ["house"]
    );
}

#[test]
fn an_autosave_of_a_version_from_the_floor_comes_back_whole_its_original_kept() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    seed(dir);
    let manifest = dir.join("autosave/session.json");
    let old = pretend_old(&manifest, OLD);

    for start in ["upgrade-first", "upgrade-again"] {
        let (h, _backend) = start_with(start, dir, false, |cfg| cfg.session_upgrade = &PRETEND);
        let (mut c, _sub) = connect(&h, &[]);
        let st = c.state();
        assert!(
            st.rig.damaged_files.is_empty(),
            "{start}: {:?}",
            st.rig.damaged_files
        );
        check_whole(&st);
        drop(c);
        h.shutdown();
        // One copy, of the original's bytes, never made again or written over.
        let kept = originals(&manifest);
        assert_eq!(
            kept,
            [dir.join(format!("autosave/session.json.v{OLD}"))],
            "{start}"
        );
        assert_eq!(std::fs::read(&kept[0]).unwrap(), old, "{start}");
    }
    assert!(!dir.join(format!("autosave.v{OLD}")).exists());
}

#[test]
fn a_change_after_the_upgrade_writes_this_version_the_original_stays() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    seed(dir);
    let manifest = dir.join("autosave/session.json");
    let old = pretend_old(&manifest, OLD);
    let (h, _backend) = start_with("upgrade-change", dir, false, |cfg| {
        cfg.session_upgrade = &PRETEND;
    });
    let (mut c, _sub) = connect(&h, &[]);
    let tf = tf_of(&mut c);
    c.ok(Command::MeasOffset {
        meas: tf.id,
        offset: Db(-6.0),
    });
    drop(c);
    h.shutdown();
    let now: Value = serde_json::from_slice(&std::fs::read(&manifest).unwrap()).unwrap();
    assert_eq!(now["version"], VERSION);
    assert_eq!(
        std::fs::read(dir.join(format!("autosave/session.json.v{OLD}"))).unwrap(),
        old
    );
}

#[test]
fn a_session_of_a_version_from_the_floor_loads_its_original_kept() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    seed(dir);
    let manifest = dir.join("sessions/kept/session.json");
    let old = pretend_old(&manifest, OLD);
    let (h, _backend) = start_with("upgrade-load", dir, false, |cfg| {
        cfg.session_upgrade = &PRETEND;
    });
    let (mut c, _sub) = connect(&h, &[]);
    c.ok(Command::FileNew { discard: true });
    c.ok(Command::FileLoad {
        session: SessionRef::Name {
            name: "kept".into(),
        },
        discard: true,
    });
    check_whole(&c.state());
    drop(c);
    h.shutdown();
    assert_eq!(
        std::fs::read(dir.join(format!("sessions/kept/session.json.v{OLD}"))).unwrap(),
        old
    );
}

/// Older than the floor and newer than this build: set aside whole, as before.
#[test]
fn older_than_the_floor_or_newer_is_set_aside() {
    for (found, name) in [(OLD - 1, "upgrade-older"), (VERSION + 1, "upgrade-newer")] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        seed(dir);
        let bytes = pretend_old(&dir.join("autosave/session.json"), found);
        let (h, _backend) = start_with(name, dir, false, |cfg| {
            cfg.session_upgrade = &PRETEND;
        });
        let (mut c, _sub) = connect(&h, &[]);
        let st = c.state();
        drop(c);
        h.shutdown();
        let d = &st.rig.damaged_files;
        assert_eq!(d.len(), 1, "{found}: {d:?}");
        assert_eq!(d[0].kind, StateFile::Autosave);
        assert_eq!(
            d[0].cause,
            SetAsideCause::OtherVersion {
                found,
                reads: VERSION
            }
        );
        let aside = dir.join(format!("autosave.v{found}"));
        assert_eq!(d[0].set_aside_as, Some(shown(&aside)));
        assert_eq!(std::fs::read(aside.join("session.json")).unwrap(), bytes);
        assert!(originals(&aside.join("session.json")).is_empty(), "{found}");
    }
}

/// Every version this build upgrades has its step and a fixture folder a real daemon
/// restores whole: `tests/data/session-v<N>/`, a session as a build of that version saved
/// it.
#[test]
fn every_version_from_the_floor_has_a_step_and_a_fixture_that_restores() {
    assert_eq!(
        STEPS.each().map(|s| s.from).collect::<Vec<_>>(),
        (FLOOR..VERSION).collect::<Vec<_>>()
    );
    for v in STEPS.each().map(|s| s.from) {
        let fixture =
            Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/data/session-v{v}"));
        assert!(fixture.join("session.json").is_file(), "no fixture of {v}");
        let tmp = tempfile::tempdir().unwrap();
        copy_dir(&fixture, &tmp.path().join("autosave"));
        let (h, _backend) = start_with(&format!("upgrade-fixture-{v}"), tmp.path(), false, |_| {});
        let (mut c, _sub) = connect(&h, &[]);
        let st = c.state();
        drop(c);
        h.shutdown();
        assert!(
            st.rig.damaged_files.is_empty(),
            "{v}: {:?}",
            st.rig.damaged_files
        );
        assert!(!st.measurements.is_empty(), "{v}");
    }
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &to.join(e.file_name()));
        } else {
            std::fs::copy(e.path(), to.join(e.file_name())).unwrap();
        }
    }
}
