//! An autosave that remembers the names of the trace files it wrote puts the same bytes on
//! disk as one that works out every name.

use super::*;
use ac2_traces::session::TraceNames;
use ac2_traces::session::upgrade::STEPS;
use std::collections::BTreeMap;

/// Every file under `dir`, by its path.
fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut todo = vec![dir.to_owned()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                todo.push(p);
            } else {
                let rel = p.strip_prefix(dir).unwrap().display().to_string();
                out.insert(rel, std::fs::read(&p).unwrap());
            }
        }
    }
    out
}

/// Two autosaves of the same states: one remembers names, the other never does.
struct Both {
    tmp: tempfile::TempDir,
    names: TraceNames,
    s: Session,
}

impl Both {
    /// A trace of every kind of content a trace file has.
    fn new() -> Self {
        let mut s = sessions::session_sample();
        s.spl_logs.clear();
        s.traces = vec![
            delayed(1, 2, 0.0125, 0.0125, 0.95),
            sweep_trace(2),
            sweep::transfer_with_ir(3),
            dynamics::trace(4),
            level_steps::trace(5),
        ];
        Self {
            tmp: tempfile::tempdir().unwrap(),
            names: TraceNames::default(),
            s,
        }
    }

    fn dirs(&self) -> [std::path::PathBuf; 2] {
        ["remembers", "forgets"].map(|d| self.tmp.path().join(d))
    }

    /// Saves in both and compares everything on disk; the traces' files.
    fn save(&mut self, what: &str) -> Vec<String> {
        self.s.saved_at = WallNs(self.s.saved_at.0 + 1);
        let [a, b] = self.dirs();
        let m = session::save_autosave(&a, &self.s, &[], &[], &STEPS, &mut self.names).unwrap();
        let fresh = &mut TraceNames::default();
        session::save_autosave(&b, &self.s, &[], &[], &STEPS, fresh).unwrap();
        let (fa, fb) = (files(&a), files(&b));
        assert_eq!(
            fa.keys().collect::<Vec<_>>(),
            fb.keys().collect::<Vec<_>>(),
            "{what}"
        );
        for (name, bytes) in &fa {
            assert!(fb[name] == *bytes, "{what}: {name} differs");
        }
        m.traces.into_iter().map(|t| t.file).collect()
    }
}

/// Any one thing changed in any trace, in place or put in anew: that trace's file is new,
/// the others keep theirs, and the directory is byte for byte that of a save that
/// remembers nothing.
#[test]
fn a_changed_trace_is_named_anew_and_the_disk_is_the_same() {
    type Change = (&'static str, usize, fn(&mut StoredTrace));
    let changes: [Change; 14] = [
        ("name", 0, |t| t.meta.edit.name = "renamed".into()),
        ("offset", 1, |t| t.meta.edit.offset = Db(1.5)),
        ("delay nudge", 0, |t| {
            t.meta.edit.delay_nudge = Seconds(1e-4);
        }),
        ("polarity", 2, |t| {
            t.meta.edit.polarity = Polarity::Inverted;
        }),
        ("a level", 0, |t| t.columns.mag_db[7] += 0.5),
        ("a level gone", 0, |t| t.columns.mag_db[7] = f32::NAN),
        ("coherence", 0, |t| t.columns.coherence = None),
        ("phase", 1, |t| {
            t.columns.phase_deg.as_mut().unwrap()[3] = 1.0;
        }),
        ("harmonic", 1, |t| {
            t.sweep.as_mut().unwrap().harmonics[0].curve.level_db[5] = -61.0;
        }),
        ("sweep IR", 1, |t| {
            t.sweep.as_mut().unwrap().ir.linear[2] = 0.75;
        }),
        ("transfer IR", 2, |t| {
            t.ir.as_mut().unwrap().ir.linear[9] = 0.75;
        }),
        ("no transfer IR", 2, |t| t.ir = None),
        ("dynamics", 3, |t| {
            let d = ac2_proto::model::DynamicsData::clone(t.dynamics.as_ref().unwrap());
            t.dynamics = Some(d.into());
            t.meta.edit.name = "again".into();
        }),
        ("level steps", 4, |t| {
            t.meta.edit.name = "steps".into();
        }),
    ];
    let mut b = Both::new();
    let mut before = b.save("first");
    assert_eq!(before, b.save("unchanged"));
    for (what, at, change) in changes {
        change(&mut b.s.traces[at]);
        let after = b.save(what);
        for (i, (x, y)) in before.iter().zip(&after).enumerate() {
            assert_eq!(x != y, i == at, "{what}: trace {i}");
        }
        assert_eq!(after, b.save(what), "{what}, unchanged since");
        before = after;
    }
}

/// Zero and minus zero are one number in two texts; equal arrays in another allocation are
/// the same text; a trace gone and another under its number is another trace.
#[test]
fn equal_is_not_enough_and_not_needed() {
    let mut b = Both::new();
    let first = b.save("first");
    b.s.traces[0].meta.edit.offset = Db(-0.0);
    let minus = b.save("minus zero");
    assert_ne!(minus[0], first[0]);
    b.s.traces[0].columns = Columns::clone(&b.s.traces[0].columns).into();
    assert_eq!(b.save("copied"), minus);
    let gone = b.s.traces.remove(1);
    b.save("removed");
    let mut other = sweep_trace(2);
    other.columns.mag_db[0] = 3.0;
    b.s.traces.insert(1, other);
    assert_ne!(b.save("another")[1], first[1]);
    b.s.traces[1] = gone;
    assert_eq!(b.save("back")[1], first[1]);
}

/// A trace file taken away behind the saves is written again, whole, by the next one; one
/// damaged in place stays as it is, and a load refuses it, as with no names remembered.
#[test]
fn a_file_changed_behind_the_saves_is_met_as_without_names() {
    let mut b = Both::new();
    let named = b.save("first");
    for d in b.dirs() {
        std::fs::remove_file(d.join(&named[1])).unwrap();
        let p = d.join(&named[2]);
        let whole = std::fs::read(&p).unwrap();
        std::fs::write(&p, &whole[..whole.len() / 2]).unwrap();
    }
    assert_eq!(b.save("after"), named);
    for d in b.dirs() {
        assert_eq!(
            std::fs::read(d.join(&named[1])).unwrap(),
            export_csv(&b.s.traces[1]).as_bytes()
        );
        assert!(session::load_named(&d, session::MANIFEST).is_err());
        std::fs::remove_file(d.join(&named[2])).unwrap();
    }
    b.save("damaged file removed");
    // The whole folder gone (set aside, say): every file is there again.
    for d in b.dirs() {
        std::fs::remove_dir_all(d).unwrap();
    }
    assert_eq!(b.save("folder gone"), named);
    let (back, _) = session::load_named(&b.dirs()[0], session::MANIFEST).unwrap();
    assert_eq!(back.traces.len(), b.s.traces.len());
}

/// A save that fails part way names nothing that is not on disk.
#[cfg(unix)]
#[test]
fn a_failed_save_leaves_no_name_without_its_file() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("a");
    let traces = dir.join("traces");
    std::fs::create_dir_all(&traces).unwrap();
    let mode = |m| std::fs::set_permissions(&traces, PermissionsExt::from_mode(m)).unwrap();
    let mut s = sessions::session_sample();
    s.spl_logs.clear();
    let mut names = TraceNames::default();
    mode(0o555);
    let r = session::save_autosave(&dir, &s, &[], &[], &STEPS, &mut names);
    mode(0o755);
    assert!(r.is_err());
    session::save_autosave(&dir, &s, &[], &[], &STEPS, &mut names).unwrap();
    let (back, _) = session::load_named(&dir, session::MANIFEST).unwrap();
    assert_eq!(back.traces.len(), s.traces.len());
}
