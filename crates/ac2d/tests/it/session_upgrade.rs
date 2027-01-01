//! A session of an earlier format version, read by a real daemon (fake backend), at start
//! from the autosave and at `file.load`: from the floor up it is upgraded in place, its
//! original kept beside it as `session.json.v<N>` and never written over; older than the
//! floor, or newer than this build, it is set aside.
//!
//! The format has no step yet (the floor is this build's version), so the seam is driven by
//! a step table of the tests' own ([`PRETEND`]), given to the daemon as its config's
//! `session_upgrade`: this build's manifest less a field, called the version before, and a
//! step that puts the field back. Without the step it would not read at all.
#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};

use ac2_proto::Command;
#[cfg(unix)]
use ac2_proto::ErrorCode;
use ac2_proto::model::{
    EqEdit, Polarity, SessionRef, SetAsideCause, StateFile, TraceOwner, TraceSource,
};
use ac2_proto::units::Db;
use ac2_traces::session::upgrade::{STEPS, Step, Steps};
use ac2_traces::session::{FLOOR, VERSION};
use serde_json::{Map, Value};

use crate::common::{connect, import_fixture, spl, transfer};
use crate::sessions::{download, named, upload};
use crate::set_aside::{shown, start_with};
#[cfg(unix)]
use crate::set_aside_disk::read_only;

/// The version the pretended old manifest says.
const OLD: u32 = VERSION - 1;

/// The pretended format `OLD` had no `remote_inputs`: none were taken.
fn remote_inputs_none(doc: &mut Map<String, Value>) -> Result<(), String> {
    doc.insert("remote_inputs".into(), Value::Array(Vec::new()));
    Ok(())
}

static PRETEND: Steps = Steps::new(
    OLD,
    &[Step {
        from: OLD,
        apply: remote_inputs_none,
    }],
);

fn pretend(cfg: &mut ac2d::DaemonConfig) {
    cfg.session_upgrade = &PRETEND;
}

/// A session written by this build in `dir` (an autosave with a previous manifest, and
/// saved as `sessions/kept`): an SPL meter, a transfer measurement with an offset, inverted,
/// holding an EQ set, and an imported trace.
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
    import_fixture(
        &mut c,
        "rew_export.txt",
        "rew_export.txt",
        TraceOwner::Imported,
    );
    drop(c);
    h.shutdown();
    // A second run's write makes the first one the previous manifest.
    let (h, _backend) = start_with("upgrade-seed-again", dir, false, |_| {});
    let (mut c, _sub) = connect(&h, &[]);
    let tf = tf_of(&mut c);
    c.ok(Command::MeasOffset {
        meas: tf.id,
        offset: Db(-3.0),
    });
    c.ok(Command::FileSave {
        session: named("kept"),
        overwrite: true,
    });
    drop(c);
    h.shutdown();
    assert!(dir.join("autosave/session.prev.json").is_file());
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

/// Starts the daemon on `dir` with [`PRETEND`] and returns its state.
fn start_pretending(name: &str, dir: &Path) -> ac2_proto::model::State {
    let (h, _backend) = start_with(name, dir, false, pretend);
    let (mut c, _sub) = connect(&h, &[]);
    let st = c.state();
    drop(c);
    h.shutdown();
    st
}

#[test]
fn an_autosave_of_a_version_from_the_floor_comes_back_whole_its_original_kept() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    seed(dir);
    let manifest = dir.join("autosave/session.json");
    let prev = dir.join("autosave/session.prev.json");
    let old = pretend_old(&manifest, OLD);
    let old_prev = pretend_old(&prev, OLD);

    for start in ["upgrade-first", "upgrade-again"] {
        let st = start_pretending(start, dir);
        assert!(
            st.rig.damaged_files.is_empty(),
            "{start}: {:?}",
            st.rig.damaged_files
        );
        check_whole(&st);
        // Nothing changed, so nothing was written: the manifests are still the old ones.
        assert_eq!(std::fs::read(&manifest).unwrap(), old, "{start}");
        assert_eq!(std::fs::read(&prev).unwrap(), old_prev, "{start}");
        // One copy of each, of the original's bytes, never made again or written over; the
        // previous manifest's at once, as the first write renames over it.
        for (p, bytes) in [(&manifest, &old), (&prev, &old_prev)] {
            let kept = originals(p);
            assert_eq!(kept.len(), 1, "{start}: {kept:?}");
            assert_eq!(
                kept[0].file_name().unwrap().to_string_lossy(),
                format!("{}.v{OLD}", p.file_name().unwrap().to_string_lossy())
            );
            assert_eq!(&std::fs::read(&kept[0]).unwrap(), bytes, "{start}");
        }
    }
    assert!(!dir.join(format!("autosave.v{OLD}")).exists());
}

/// A copy there of the same bytes is the one kept; one of other bytes stays as it is, and
/// the original takes another name beside it.
#[test]
fn a_copy_already_there_is_kept_or_never_written_over() {
    for same in [true, false] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        seed(dir);
        let manifest = dir.join("autosave/session.json");
        let old = pretend_old(&manifest, OLD);
        let there = dir.join(format!("autosave/session.json.v{OLD}"));
        let placed = if same {
            old.clone()
        } else {
            b"an operator's own file".to_vec()
        };
        std::fs::write(&there, &placed).unwrap();
        let st = start_pretending("upgrade-copy-there", dir);
        assert!(st.rig.damaged_files.is_empty(), "{same}");
        check_whole(&st);
        assert_eq!(std::fs::read(&there).unwrap(), placed, "{same}");
        let kept = originals(&manifest);
        if same {
            assert_eq!(kept, std::slice::from_ref(&there));
        } else {
            assert_eq!(kept.len(), 2, "{kept:?}");
            let other = kept.iter().find(|p| **p != there).unwrap();
            assert_eq!(std::fs::read(other).unwrap(), old);
        }
    }
}

#[test]
fn a_change_after_the_upgrade_writes_this_version_and_sweeps_nothing_the_original_names() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    seed(dir);
    let manifest = dir.join("autosave/session.json");
    let old = pretend_old(&manifest, OLD);
    let (h, _backend) = start_with("upgrade-change", dir, false, pretend);
    let (mut c, _sub) = connect(&h, &[]);
    let tf = tf_of(&mut c);
    c.ok(Command::MeasOffset {
        meas: tf.id,
        offset: Db(-6.0),
    });
    let imported = c
        .state()
        .traces
        .into_iter()
        .find(|t| matches!(t.source, TraceSource::Imported { .. }))
        .unwrap();
    let file_of = |m: &Value| {
        m["traces"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["meta"]["id"] == imported.id.0)
            .map(|t| t["file"].as_str().unwrap().to_owned())
    };
    let j: Value = serde_json::from_slice(&old).unwrap();
    let trace_file = dir.join("autosave").join(file_of(&j).unwrap());
    assert!(trace_file.is_file());
    c.ok(Command::TraceDelete { trace: imported.id });
    drop(c);
    h.shutdown();
    let now: Value = serde_json::from_slice(&std::fs::read(&manifest).unwrap()).unwrap();
    assert_eq!(now["version"], VERSION);
    assert_eq!(file_of(&now), None);
    assert_eq!(
        std::fs::read(dir.join(format!("autosave/session.json.v{OLD}"))).unwrap(),
        old
    );
    // The previous manifest, the old one read upgraded, still names the trace's file.
    let prev: Value =
        serde_json::from_slice(&std::fs::read(dir.join("autosave/session.prev.json")).unwrap())
            .unwrap();
    assert_eq!(prev["version"], OLD);
    assert!(trace_file.is_file(), "swept: {}", trace_file.display());
}

/// The previous manifest alone reads (the current one damaged): it is the one upgraded,
/// its original kept.
#[test]
fn a_previous_manifest_of_a_version_from_the_floor_is_restored_its_original_kept() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    seed(dir);
    let prev = dir.join("autosave/session.prev.json");
    let old_prev = pretend_old(&prev, OLD);
    std::fs::write(dir.join("autosave/session.json"), b"{ torn").unwrap();
    let st = start_pretending("upgrade-prev", dir);
    assert!(!st.measurements.is_empty());
    assert_eq!(st.rig.damaged_files.len(), 1, "{:?}", st.rig.damaged_files);
    assert_eq!(st.rig.damaged_files[0].cause, SetAsideCause::Damaged);
    assert_eq!(
        std::fs::read(dir.join(format!("autosave/session.prev.json.v{OLD}"))).unwrap(),
        old_prev
    );
}

#[test]
fn a_session_of_a_version_from_the_floor_loads_lists_and_uploads_its_original_kept() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    seed(dir);
    let manifest = dir.join("sessions/kept/session.json");
    let old = pretend_old(&manifest, OLD);
    let (h, _backend) = start_with("upgrade-load", dir, false, pretend);
    let (mut c, _sub) = connect(&h, &[]);
    // Listed, read upgraded in memory: nothing kept by a listing.
    let l = c.sessions(Command::FileList);
    assert!(l.iter().any(|f| f.name == "kept"), "{l:?}");
    assert!(originals(&manifest).is_empty());
    // Downloaded as it is on disk, then loaded from the upload: read upgraded, its staging
    // folder gone after, so nothing to keep.
    let (_, bytes) = download(&mut c, Some(named("kept")));
    let up = upload(&mut c, "kept.ac2session", &bytes);
    c.ok(Command::FileLoad {
        session: SessionRef::Upload { transfer: up },
        discard: true,
    });
    check_whole(&c.state());
    assert!(originals(&manifest).is_empty());
    // Loaded by name: its original kept, as a save there would replace it.
    c.ok(Command::FileNew { discard: true });
    c.ok(Command::FileLoad {
        session: named("kept"),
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

/// Sets `paths` writable again when dropped, a failed assertion included, so the temporary
/// directory can be removed: a folder set aside read-only is not where its guard looks.
#[cfg(unix)]
struct Writable(Vec<PathBuf>);

#[cfg(unix)]
impl Drop for Writable {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        for p in &self.0 {
            let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755));
        }
    }
}

/// The original cannot be kept (its folder read-only): the autosave is set aside, saying
/// why, and a load is refused.
#[cfg(unix)]
#[test]
fn a_manifest_whose_original_cannot_be_kept_is_not_read() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    seed(dir);
    let bytes = pretend_old(&dir.join("autosave/session.json"), OLD);
    let kept = dir.join("sessions/kept");
    pretend_old(&kept.join("session.json"), OLD);
    let aside = dir.join(format!("autosave.v{OLD}"));
    let _writable = Writable(vec![aside.clone()]);
    let autosave = dir.join("autosave");
    let Some(_autosave) = read_only(&autosave) else {
        return;
    };
    let Some(_kept) = read_only(&kept) else {
        return;
    };
    let (h, _backend) = start_with("upgrade-unkept", dir, false, pretend);
    let (mut c, _sub) = connect(&h, &[]);
    let st = c.state();
    let e = c
        .call(Command::FileLoad {
            session: named("kept"),
            discard: true,
        })
        .unwrap_err();
    drop(c);
    h.shutdown();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    assert!(e.msg.contains("cannot be"), "{e:?}");
    let d = &st.rig.damaged_files;
    assert_eq!(d.len(), 1, "{d:?}");
    assert_eq!(d[0].kind, StateFile::Autosave);
    assert_eq!(
        d[0].cause,
        SetAsideCause::OtherVersion {
            found: OLD,
            reads: VERSION
        }
    );
    assert!(d[0].reason.contains("cannot be"), "{}", d[0].reason);
    assert_eq!(d[0].set_aside_as, Some(shown(&aside)));
    assert_eq!(std::fs::read(aside.join("session.json")).unwrap(), bytes);
    assert!(originals(&kept.join("session.json")).is_empty());
}

/// A previous manifest of a version this build does not read, under a current one that
/// reads: kept beside it at the start, as the first write renames over it.
#[test]
fn a_previous_manifest_of_a_version_not_read_is_kept_before_it_is_replaced() {
    for found in [OLD - 1, VERSION + 1] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        seed(dir);
        let prev = dir.join("autosave/session.prev.json");
        let old_prev = pretend_old(&prev, found);
        let (h, _backend) = start_with("upgrade-prev-other", dir, false, pretend);
        let (mut c, _sub) = connect(&h, &[]);
        let st = c.state();
        assert!(
            st.rig.damaged_files.is_empty(),
            "{found}: {:?}",
            st.rig.damaged_files
        );
        check_whole(&st);
        let tf = tf_of(&mut c);
        c.ok(Command::MeasOffset {
            meas: tf.id,
            offset: Db(-6.0),
        });
        drop(c);
        h.shutdown();
        let now: Value = serde_json::from_slice(&std::fs::read(&prev).unwrap()).unwrap();
        assert_eq!(now["version"], VERSION, "{found}");
        assert_eq!(
            std::fs::read(dir.join(format!("autosave/session.prev.json.v{found}"))).unwrap(),
            old_prev,
            "{found}"
        );
    }
}

/// The previous manifest's original cannot be kept (the folder read-only) under a current
/// manifest that reads: the session is restored, the entry says why, and no write replaces
/// the previous manifest until it is set aside where it lies, which it is once the folder
/// takes changes again.
#[cfg(unix)]
#[test]
fn a_previous_manifest_whose_original_cannot_be_kept_holds_writes_not_the_session() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    seed(dir);
    let prev = dir.join("autosave/session.prev.json");
    let old_prev = pretend_old(&prev, OLD);
    let autosave = dir.join("autosave");
    let Some(ro) = read_only(&autosave) else {
        return;
    };
    let (h, _backend) = start_with("upgrade-prev-unkept", dir, false, pretend);
    let (mut c, _sub) = connect(&h, &[]);
    let st = c.state();
    check_whole(&st);
    let d = &st.rig.damaged_files;
    assert_eq!(d.len(), 1, "{d:?}");
    assert_eq!(d[0].path, shown(&prev));
    assert_eq!(d[0].set_aside_as, None);
    assert_eq!(
        d[0].cause,
        SetAsideCause::OtherVersion {
            found: OLD,
            reads: VERSION
        }
    );
    assert!(d[0].reason.contains("cannot be kept"), "{}", d[0].reason);
    assert!(d[0].reason.contains("not autosaved"), "{}", d[0].reason);
    drop(ro);
    let tf = tf_of(&mut c);
    c.ok(Command::MeasOffset {
        meas: tf.id,
        offset: Db(-6.0),
    });
    drop(c);
    h.shutdown();
    let kept: Vec<PathBuf> = originals(&prev);
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert!(
        kept[0]
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with(&format!("session.prev.json.v{OLD}-")),
        "{kept:?}"
    );
    assert_eq!(std::fs::read(&kept[0]).unwrap(), old_prev);
    let now: Value =
        serde_json::from_slice(&std::fs::read(dir.join("autosave/session.json")).unwrap()).unwrap();
    assert_eq!(now["version"], VERSION);
}

/// Older than the floor and newer than this build: set aside whole.
#[test]
fn older_than_the_floor_or_newer_is_set_aside() {
    for (found, name) in [(OLD - 1, "upgrade-older"), (VERSION + 1, "upgrade-newer")] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        seed(dir);
        let bytes = pretend_old(&dir.join("autosave/session.json"), found);
        let st = start_pretending(name, dir);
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
    let from: Vec<u32> = STEPS.each().map(|s| s.from).collect();
    assert_eq!(from.len(), (VERSION - FLOOR) as usize);
    assert!(from.iter().zip(FLOOR..).all(|(v, want)| *v == want));
    for v in from {
        let fixture =
            Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/data/session-v{v}"));
        assert!(fixture.join("session.json").is_file(), "no fixture of {v}");
        let tmp = tempfile::tempdir().unwrap();
        copy_dir(&fixture, &tmp.path().join("autosave"));
        let (h, _backend) = start_with(&format!("upgrade-fixture-{v}"), tmp.path(), false, |_| {});
        let (mut c, _sub) = connect(&h, &[]);
        let st = c.state();
        if v == 62 {
            // Its dynamics trace, a number in every cell, reads as it did.
            let data = c.trace_data(ac2_proto::Command::TraceGet {
                trace: st.traces[0].id,
                peaks: Vec::new(),
            });
            let input = &data.dynamics.unwrap().inputs[0];
            assert!(input.g0.is_some() && input.delay.is_some());
            let (gr, drift) = (input.rows[0].gr_end, input.rows[0].drift);
            assert!(gr.unwrap().0.abs() < 0.5, "{gr:?}");
            assert!(drift.unwrap().0.abs() < 0.5, "{drift:?}");
        }
        if v == 63 {
            // Its dynamics trace keeps its table, THD and all, and has no THD per point.
            use ac2_proto::model::DynamicsLevel;
            let data = c.trace_data(ac2_proto::Command::TraceGet {
                trace: st.traces[0].id,
                peaks: Vec::new(),
            });
            let run = data.dynamics.unwrap();
            let thd = run.inputs[0].rows[0].harmonics.release.thd;
            assert!(matches!(thd, DynamicsLevel::Db { .. }), "{thd:?}");
            for e in [&run.envelopes[0][0].start, &run.envelopes[0][0].end] {
                assert!(e.points().is_some_and(|n| n > 0));
                assert!(e.h_db[0].iter().any(|h| h.is_finite()));
                assert!(e.thd_db.is_empty());
            }
        }
        if v == 67 {
            // Recorded across two rigs; whether their clocks held was not kept, and nothing
            // is said of it.
            let source = &st.traces[0].source;
            assert!(matches!(source, TraceSource::Dynamics { .. }), "{source:?}");
            assert_eq!(st.traces[0].clocks_lost, Vec::<String>::new());
        }
        if v == 64 {
            // Its sweep's crosstalk, a true −60 dB run with a curve in use on both inputs,
            // kept the driven one's alone (0 dB at 1 kHz, +6 dB from 4 kHz): it reads
            // corrected by that one, and says it is not by the other.
            let trace = st.traces[0].id;
            let data = c.trace_data(ac2_proto::Command::TraceGet {
                trace,
                peaks: Vec::new(),
            });
            assert!(data.meta.mic_curve.is_some());
            let grid = c.grid(ac2_proto::Command::GridGet {
                grid_id: data.meta.grid_id,
            });
            let x = &data.sweep.unwrap().crosstalk[0];
            assert_eq!((&x.mic, &x.mic_curve), (&None, &None));
            for (f, want) in [(500.0, -60.0), (4200.0, -54.0)] {
                let i = grid.centres().iter().position(|c| *c >= f).unwrap();
                let l = f64::from(x.curve.level_db[i]);
                assert!((l - want).abs() < 0.3, "{f} Hz: {l:.2} dB");
            }
        }
        if v == 66 {
            // Its sweep's crosstalk input keeps the mic curve it had at the run, and lets it
            // be taken off now.
            let (trace, input) = (st.traces[0].id, 2);
            assert_eq!(st.traces[0].crosstalk_mic_rev, 0);
            let curve = |c: &mut crate::common::Client| {
                let data = c.trace_data(ac2_proto::Command::TraceGet {
                    trace,
                    peaks: Vec::new(),
                });
                let x = data.sweep.unwrap().crosstalk.remove(0);
                assert_eq!(x.input, input);
                x.mic_curve.map(|m| m.mic)
            };
            assert_eq!(curve(&mut c).as_deref(), Some("X"));
            c.ok(ac2_proto::Command::TraceMicCurve {
                trace,
                input: Some(input),
                curve: None,
            });
            assert_eq!(curve(&mut c), None);
        }
        drop(c);
        h.shutdown();
        assert!(
            st.rig.damaged_files.is_empty(),
            "{v}: {:?}",
            st.rig.damaged_files
        );
        assert!(!st.measurements.is_empty(), "{v}");
        if v == 54 {
            // Its sine, saved before the bin lock, comes back locked and as a spec: the
            // level in the signal, its output a route at 0 dB trim.
            use ac2_proto::model::{Route, StimSignal, StimSpec};
            use ac2_proto::units::{Dbfs, Hz};
            let sines: Vec<_> = st
                .measurements
                .iter()
                .filter_map(|m| m.config.stimulus.clone())
                .collect();
            assert_eq!(
                sines,
                [StimSpec {
                    signal: StimSignal::Sine {
                        freq: Hz(1000.0),
                        on_bin: true,
                        level: Dbfs(-30.0),
                    },
                    routes: vec![Route::unity(0)],
                }]
            );
        }
        if v == 57 {
            // Its sweep's one level comes back as a list of one.
            let levels: Vec<_> = st
                .measurements
                .iter()
                .filter_map(|m| match &m.config.kind {
                    ac2_proto::model::MeasKind::Sweep { config } => Some(config.levels.clone()),
                    _ => None,
                })
                .collect();
            assert_eq!(levels, [vec![ac2_proto::units::Dbfs(-30.0)]]);
        }
        if v == 58 {
            // Its sweep states no undriven inputs.
            let crosstalk: Vec<_> = st
                .measurements
                .iter()
                .filter_map(|m| match &m.config.kind {
                    ac2_proto::model::MeasKind::Sweep { config } => {
                        Some(config.crosstalk_inputs.clone())
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(crosstalk, [Vec::<u16>::new()]);
        }
        if v == 61 {
            // Its RTA, captured A-weighted, was kept without the weighting: not known.
            let kinds: Vec<_> = st.traces.iter().map(|t| t.kind).collect();
            assert_eq!(
                kinds,
                [ac2_proto::model::TraceKind::Rta {
                    scale: ac2_proto::model::LevelScale::Dbfs,
                    weighting: None,
                }]
            );
        }
    }
}

pub(crate) fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &to.join(e.file_name()));
        } else {
            std::fs::copy(e.path(), to.join(e.file_name())).unwrap();
        }
    }
}
