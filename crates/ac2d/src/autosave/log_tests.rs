//! The SPL and band logs on disk over the years an unattended meter logs: rows across a
//! clock stepped back, a daylight-saving change and a year's end read back exactly; the
//! high-water mark lies beside the log after a clean stop; a log of another version is set
//! aside under its own name, never deleted.

use super::tests::{band_row, data, meter, row, spec, with_meter, write};
use super::*;
use crate::leq_log::{LeqLog, SharedLog};
use ac2_proto::model::{BandPeriod, LogClock, LogGap};
use ac2_proto::spl_log;
use ac2_proto::units::{Dbfs, MeasId, WallNs};
use ac2_traces::log_mark::{self, MarkRead};
use ac2_traces::session::upgrade::STEPS;
use std::sync::{Arc, Mutex};

const NS: u64 = 1_000_000_000;
/// 2026-12-31T23:59:58Z.
const EVE: u64 = 1_798_761_598;

/// Run 0 across the year's end, its wall clock then stepped back an hour (the index goes
/// on); run 1 after a power cut with the gap unknown and the clock not yet synchronised.
/// Band rows judged in UTC+2, then in UTC+3 after a daylight-saving change, then can't
/// tell with the clock unsynchronised.
fn rows() -> (
    Vec<ac2_proto::model::SplLogRow>,
    Vec<ac2_traces::band_log::BandLogRow>,
) {
    let walls = [
        EVE,
        EVE + 1,
        EVE + 2,
        EVE + 3,
        EVE - 3600 + 4,
        EVE - 3600 + 5,
    ];
    let mut spl: Vec<_> = walls
        .iter()
        .enumerate()
        .map(|(k, w)| ac2_proto::model::SplLogRow {
            start: WallNs(w * NS),
            laeq: Dbfs(-30.25),
            ..row(k as u64)
        })
        .collect();
    let mut bands: Vec<_> = walls
        .iter()
        .enumerate()
        .map(|(k, w)| ac2_traces::band_log::BandLogRow {
            start: WallNs(w * NS),
            utc_offset_s: if k < 3 { 7_200 } else { 10_800 },
            period: Some(if k < 3 {
                BandPeriod::Night
            } else {
                BandPeriod::Day
            }),
            ..band_row(k as u64)
        })
        .collect();
    for k in 0..3u64 {
        let wall = WallNs((EVE + 40 + k) * NS);
        let gap = (k == 0).then_some(LogGap::Unknown);
        spl.push(ac2_proto::model::SplLogRow {
            second: 700 + k,
            run: 1,
            start: wall,
            clock: LogClock::NOT_CORRECTED,
            gap,
            laeq: Dbfs(-30.25),
            ..row(0)
        });
        bands.push(ac2_traces::band_log::BandLogRow {
            second: 700 + k,
            run: 1,
            start: wall,
            clock: LogClock::NOT_CORRECTED,
            gap,
            utc_offset_s: 10_800,
            period: None,
            ..band_row(0)
        });
    }
    (spl, bands)
}

#[test]
fn keys_clocks_and_offsets_read_back_from_disk_with_the_mark_beside() {
    let root = tempfile::tempdir().expect("tempdir");
    let dir = root.path().join("autosave");
    let (spl, bands) = rows();
    let mut l = LeqLog::from_rows(spl.clone(), bands.clone());
    l.issue(1, 702, 9_000);
    let log: SharedLog = Arc::new(Mutex::new(l));
    let mut files = SplFiles::new(dir.clone(), Instant::now());
    files.apply(vec![spec(&log, None)]);
    write(&dir, &with_meter(1), &files.linked(&[meter().id]), &STEPS).expect("write");
    let path = files.path_of(MeasId(1)).expect("log file");
    files.close_all();

    let text = fs::read_to_string(&path).expect("log");
    assert!(text.contains("2027-01-01T00:00:00.000Z"), "{text}");
    let r = restore(&dir, &STEPS).restored.expect("restore");
    let back = &r.data.spl_logs[0];
    assert_eq!(back.rows, spl);
    assert_eq!(back.bands.len(), bands.len());
    for (a, b) in back.bands.iter().zip(&bands) {
        assert_eq!(
            (
                a.second,
                a.run,
                a.start,
                a.clock,
                a.gap,
                a.utc_offset_s,
                a.period
            ),
            (
                b.second,
                b.run,
                b.start,
                b.clock,
                b.gap,
                b.utc_offset_s,
                b.period
            )
        );
    }
    // The exact mark at the last index issued, written as the log closed.
    let MarkRead::Read(m) = log_mark::read(&log_mark::path_of(&path)) else {
        panic!("no mark beside {}", path.display())
    };
    assert_eq!((m.highest_run, m.anchor.run, m.anchor.second), (1, 1, 702));
    assert_eq!(back.mark.as_ref(), Some(&m));
}

#[test]
fn a_log_of_another_version_is_set_aside_by_its_version() {
    let root = tempfile::tempdir().expect("tempdir");
    let dir = root.path().join("autosave");
    let (spl, _) = rows();
    let log: SharedLog = Arc::new(Mutex::new(LeqLog::from_rows(spl, Vec::new())));
    let mut files = SplFiles::new(dir.clone(), Instant::now());
    files.apply(vec![spec(&log, None)]);
    write(&dir, &with_meter(1), &files.linked(&[meter().id]), &STEPS).expect("write");
    let path = files.path_of(MeasId(1)).expect("log file");
    files.close_all();
    let (reads, found) = (spl_log::VERSION, spl_log::OLDEST_READ - 1);
    let old = fs::read_to_string(&path).expect("log").replacen(
        spl_log::HEADER_LINE,
        &format!("{}{found}", spl_log::HEADER_PREFIX),
        1,
    );
    fs::write(&path, &old).expect("older");

    let super::Read {
        restored: r,
        damage,
        ..
    } = restore(&dir, &STEPS);
    let r = r.expect("restore");
    assert!(r.data.spl_logs.is_empty(), "the meter starts a new log");
    assert_eq!(damage.len(), 1, "{damage:?}");
    let d = &damage[0];
    assert_eq!(d.kind, StateFile::SplLog);
    assert!(
        matches!(d.cause, crate::damage::Cause::OtherVersion { found: f, reads: r, .. } if (f, r) == (found, reads)),
        "{:?}",
        d.cause
    );
    assert!(
        d.reason.contains("plain CSV of its own version"),
        "{}",
        d.reason
    );
    let aside = d.set_aside_as.as_ref().expect("set aside");
    assert_eq!(
        aside.parent(),
        Some(root.path().join("autosave.old-version-files").as_path())
    );
    let name = aside
        .file_name()
        .expect("a file name")
        .to_string_lossy()
        .into_owned();
    assert!(name.contains(&format!(".csv.v{found}-")), "{name}");
    assert_eq!(fs::read_to_string(aside).expect("aside"), old, "kept whole");
    assert!(!path.exists());
}

/// A restored log whose file cannot be carried on (shorter than when it was read) starts a
/// new file; the old one and its mark are set aside, never left to a write's sweep.
#[test]
fn a_log_file_not_carried_on_is_set_aside() {
    let root = tempfile::tempdir().expect("tempdir");
    let dir = root.path().join("a");
    let spl = dir.join(ac2_traces::session::SPL_DIR);
    fs::create_dir_all(&spl).expect("spl");
    fs::write(spl.join("1-5.csv"), b"cut short").expect("log");
    fs::write(spl.join("1-5.csv.mark"), b"mark").expect("mark");
    let log: SharedLog = Arc::new(Mutex::new(LeqLog::from_rows(Vec::new(), Vec::new())));
    let mut files = SplFiles::new(dir.clone(), Instant::now());
    files.apply(vec![spec(
        &log,
        Some(Resume {
            file: "spl/1-5.csv".into(),
            rows: 0,
            complete_len: 4096,
        }),
    )]);
    let new = files.path_of(MeasId(1)).expect("a new file");
    assert_ne!(new, spl.join("1-5.csv"));
    assert!(!spl.join("1-5.csv").exists());
    let mut aside: Vec<String> = fs::read_dir(unnamed_dir(&dir))
        .expect("set aside")
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    aside.sort();
    assert_eq!(aside.len(), 2, "{aside:?}");
    assert!(
        aside[0].starts_with("spl_1-5.csv.mark.unnamed-"),
        "{aside:?}"
    );
    assert!(aside[1].starts_with("spl_1-5.csv.unnamed-"), "{aside:?}");
    files.close_all();
}

/// The rig manifest its write thread keeps: a failed write is tried again after RETRY,
/// not before, and a log file started after the write is named by a write of its own.
#[test]
fn the_kept_rig_manifest_retries_and_names_a_new_file() {
    let root = tempfile::tempdir().expect("tempdir");
    let dir = root.path().join("rig-logs");
    // A file where the directory goes: the write fails until it is gone.
    fs::write(&dir, b"in the way").expect("blocker");
    let mut files = SplFiles::new(dir.clone(), Instant::now());
    let t0 = Instant::now();
    let failed = Err("in the way".into());
    let (mut k, _) = Kept::after(None, Saving::Session(with_meter(1)), failed, &dir, true, t0);
    assert_eq!(k.due(), Some(t0 + RETRY));
    fs::remove_file(&dir).expect("unblock");
    k.follow(&dir, &files, t0 + Duration::from_secs(1), &STEPS);
    assert!(!dir.join(MANIFEST).exists(), "not before RETRY");
    k.follow(&dir, &files, t0 + RETRY, &STEPS);
    assert!(dir.join(MANIFEST).exists(), "tried again");
    assert_eq!(k.due(), None);
    assert!(
        session::read_manifest(&dir)
            .expect("read")
            .spl_logs
            .is_empty()
    );

    let log: SharedLog = Arc::new(Mutex::new(LeqLog::from_rows(Vec::new(), Vec::new())));
    files.apply(vec![spec(&log, None)]);
    k.follow(&dir, &files, t0 + RETRY, &STEPS);
    let m = session::read_manifest(&dir).expect("read");
    assert_eq!(m.spl_logs.len(), 1, "the new file named");
    files.close_all();
}

/// A rig manifest whose write keeps failing (a full or read-only disk) says so once, then
/// once when it is written again: not a line per retry for as long as the disk is full.
#[test]
fn a_failing_rig_manifest_is_said_once_and_once_when_written_again() {
    use kept::Said;
    let root = tempfile::tempdir().expect("tempdir");
    let dir = root.path().join("rig-logs");
    fs::write(&dir, b"in the way").expect("blocker");
    let files = SplFiles::new(dir.clone(), Instant::now());
    let t0 = Instant::now();
    let failed = Err("in the way".into());
    let (mut k, said) = Kept::after(None, Saving::Session(with_meter(1)), failed, &dir, true, t0);
    assert_eq!(said, Some(Said::Failing));
    let said: Vec<_> = (1..=5)
        .map(|n| k.follow(&dir, &files, t0 + RETRY * n, &STEPS))
        .collect();
    assert_eq!(said, [None; 5], "retried, not said again");
    let failed = Err("in the way".into());
    let (mut k, said) = Kept::after(
        Some(&k),
        Saving::Session(with_meter(2)),
        failed,
        &dir,
        true,
        t0,
    );
    assert_eq!(
        said, None,
        "a change's failed write is not said again either"
    );
    fs::remove_file(&dir).expect("unblock");
    assert_eq!(
        k.follow(&dir, &files, t0 + RETRY * 7, &STEPS),
        Some(Said::WrittenAgain)
    );
    assert_eq!(k.follow(&dir, &files, t0 + RETRY * 8, &STEPS), None);
}

/// A log that ends while the daemon runs (`spl.log_new`, its meter gone) is set aside with
/// its mark at that moment, tagged `ended`, and no later write's sweep deletes it: the
/// daemon never deletes a log.
#[test]
fn an_ended_log_is_set_aside_never_swept() {
    let root = tempfile::tempdir().expect("tempdir");
    let dir = root.path().join("rig-logs");
    let log: SharedLog = Arc::new(Mutex::new(LeqLog::from_rows(vec![row(0)], Vec::new())));
    let mut files = SplFiles::new(dir.clone(), Instant::now());
    files.apply(vec![spec(&log, None)]);
    let first = files.path_of(MeasId(1)).expect("a file");
    fs::write(log_mark::path_of(&first), b"mark").expect("mark");
    let t0 = Instant::now();
    let written = write(&dir, &with_meter(1), &files.linked(&[meter().id]), &STEPS).expect("write");
    let (mut k, _) = Kept::after(
        None,
        Saving::Session(with_meter(1)),
        Ok(OnDisk::Session(written)),
        &dir,
        true,
        t0,
    );

    // `spl.log_new`: the same meter, another log.
    let next = LeqLog::from_rows(vec![row(0)], Vec::new());
    end(&mut files, &log, next);
    let second = files.path_of(MeasId(1)).expect("a new file");
    assert_ne!(second, first);
    // Each write rotates the manifests; two of them would sweep a file left in place.
    for n in 1..=3 {
        k.follow(&dir, &files, t0, &STEPS);
        write(&dir, &with_meter(n), &files.linked(&[meter().id]), &STEPS).expect("write");
    }
    let name = |p: &Path| p.file_name().expect("name").to_string_lossy().into_owned();
    let aside = |dir: &Path| {
        let mut v: Vec<String> = fs::read_dir(unnamed_dir(dir))
            .expect("set aside")
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    };
    let (f, s) = (name(&first), name(&second));
    let got = aside(&dir);
    assert_eq!(got.len(), 2, "{got:?}");
    assert!(got[0].starts_with(&format!("spl_{f}.ended-")), "{got:?}");
    assert!(
        got[1].starts_with(&format!("spl_{f}.mark.ended-")),
        "{got:?}"
    );
    assert!(!first.exists());

    // The meter removed: its log ends with it.
    fs::write(log_mark::path_of(&second), b"mark").expect("mark");
    files.apply(Vec::new());
    for n in 4..=6 {
        write(&dir, &data(n), &files.linked(&[]), &STEPS).expect("write");
    }
    let got = aside(&dir);
    assert_eq!(got.len(), 4, "{got:?}");
    assert!(
        got.iter()
            .any(|a| a.starts_with(&format!("spl_{s}.ended-"))),
        "{got:?}"
    );
    assert!(
        got.iter()
            .any(|a| a.starts_with(&format!("spl_{s}.mark.ended-"))),
        "its mark went with it: {got:?}"
    );
    assert!(!second.exists());
}

/// The handle's log ends, `next` in its place, as the control thread hands it over.
pub(super) fn end(files: &mut SplFiles, log: &SharedLog, next: LeqLog) {
    let old = std::mem::replace(&mut *crate::leq_log::lock(log), next);
    let old: SharedLog = Arc::new(Mutex::new(old));
    files.ended(spec(&old, None), Some(spec(log, None)));
}

/// Logs that end while the disk refuses them stay until it takes them: each whole, the band
/// file under its log's stem, none over another, and the failure is shown until then.
#[test]
fn ended_logs_wait_for_a_disk_that_refuses_them() {
    let root = tempfile::tempdir().expect("tempdir");
    let dir = root.path().join("autosave");
    fs::create_dir_all(&dir).expect("dir");
    let blocker = dir.join(session::SPL_DIR);
    fs::write(&blocker, b"").expect("in the way");
    let (tx, rx) = mpsc::channel();
    let mut files = SplFiles::new(dir.clone(), Instant::now()).reporting(Some(tx));
    let log: SharedLog = Arc::new(Mutex::new(LeqLog::default()));
    for n in [5, 7] {
        let rows = (0..n).map(row).collect();
        let bands = (0..n).map(band_row).collect();
        *crate::leq_log::lock(&log) = LeqLog::from_rows(rows, bands);
        end(&mut files, &log, LeqLog::default());
    }
    // The meter goes: what it logged is still not on disk.
    files.apply(Vec::new());
    assert!(files.due().is_some(), "tried again");
    let said = |rx: &mpsc::Receiver<ControlMsg>| -> Vec<bool> {
        rx.try_iter()
            .map(|m| match m {
                ControlMsg::LogWrite { failure, .. } => failure.is_some(),
                other => panic!("{other:?}"),
            })
            .collect()
    };
    assert_eq!(said(&rx), [true]);

    fs::remove_file(&blocker).expect("unblock");
    files.append_all();
    assert_eq!(said(&rx).last(), Some(&false));
    assert_eq!(files.due(), None, "nothing left");
    let mut got: Vec<(String, usize)> = fs::read_dir(unnamed_dir(&dir))
        .expect("set aside")
        .flatten()
        .map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let bytes = fs::read(e.path()).expect("read");
            let rows = if name.contains(".bands.csv.ended-") {
                ac2_traces::band_log::import_csv(&bytes)
                    .expect("bands")
                    .rows
                    .len()
            } else {
                spl_log::import_csv(&bytes).expect("spl").rows.len()
            };
            let stem = name.split('.').next().expect("stem").to_owned();
            (stem, rows)
        })
        .collect();
    got.sort();
    let counts: Vec<usize> = got.iter().map(|g| g.1).collect();
    assert_eq!(counts, [5, 5, 7, 7], "{got:?}");
    assert_eq!(got[0].0, got[1].0);
    assert_eq!(got[2].0, got[3].0);
}

/// At a start, what no meter carries on is set aside; a backup set aside earlier stays
/// where it is, and the temporary file of a whole-file write a cut interrupted is not a
/// log: it is left to the write's sweep, which removes it.
#[test]
fn a_start_sets_aside_logs_not_carried_on_and_leaves_temporaries_to_the_sweep() {
    let root = tempfile::tempdir().expect("tempdir");
    let dir = root.path().join("rig-logs");
    let spl = dir.join(session::SPL_DIR);
    fs::create_dir_all(&spl).expect("spl");
    for f in [
        "1-5.csv",
        "1-6.csv",
        "1-6.csv.mark",
        "1-4.csv.v3-1795646484",
        ".1-6.csv.tmp-77",
        ".1-6.csv.mark.tmp-77-3",
    ] {
        fs::write(spl.join(f), f).expect("seed");
    }
    let log: SharedLog = Arc::new(Mutex::new(LeqLog::from_rows(Vec::new(), Vec::new())));
    let carried = spec(
        &log,
        Some(Resume {
            file: "spl/1-6.csv".into(),
            rows: 0,
            complete_len: 7,
        }),
    );
    let moved = set_aside_not_carried(&dir, std::slice::from_ref(&carried));
    let rels: Vec<&str> = moved.iter().map(|(r, _)| r.as_str()).collect();
    assert_eq!(rels, ["spl/1-5.csv"]);
    let mut left: Vec<String> = fs::read_dir(&spl)
        .expect("spl")
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    assert_eq!(
        left,
        [
            ".1-6.csv.mark.tmp-77-3",
            ".1-6.csv.tmp-77",
            "1-4.csv.v3-1795646484",
            "1-6.csv",
            "1-6.csv.mark"
        ]
    );
    let mut files = SplFiles::new(dir.clone(), Instant::now());
    files.apply(vec![carried]);
    write(&dir, &with_meter(1), &files.linked(&[meter().id]), &STEPS).expect("write");
    assert!(!spl.join(".1-6.csv.tmp-77").exists(), "swept");
    assert!(!spl.join(".1-6.csv.mark.tmp-77-3").exists(), "swept");
    assert!(spl.join("1-4.csv.v3-1795646484").exists(), "kept in place");
    files.close_all();
}

/// The session autosave's kept manifest, read at a start that restored it as it was: a band
/// file started by the first band row is named by a rewrite of the manifest alone, at once;
/// nothing is written while the files stay the same. A failed write of the control thread's
/// data is said once and not retried here (the control thread asks again).
#[test]
fn the_kept_session_manifest_names_a_band_file_when_it_appears() {
    let root = tempfile::tempdir().expect("tempdir");
    let dir = root.path().join("autosave");
    let log: SharedLog = Arc::new(Mutex::new(LeqLog::from_rows(vec![row(0)], Vec::new())));
    let mut files = SplFiles::new(dir.clone(), Instant::now());
    files.apply(vec![spec(&log, None)]);
    files.append_all();
    write(&dir, &with_meter(1), &files.linked(&[meter().id]), &STEPS).expect("write");
    let t0 = Instant::now();
    let read = session::read_manifest(&dir).expect("read");
    assert_eq!(read.spl_logs[0].bands, None);
    let mut k = Kept::on_disk(OnDisk::Session(read), false, t0);
    let before = fs::read(dir.join(MANIFEST)).expect("manifest");
    for n in 1..=3 {
        assert_eq!(k.follow(&dir, &files, t0 + RETRY * n, &STEPS), None);
    }
    assert_eq!(fs::read(dir.join(MANIFEST)).expect("manifest"), before);

    crate::leq_log::lock(&log).push_band_row(band_row(0));
    files.append_all();
    k.follow(&dir, &files, t0, &STEPS);
    let m = session::read_manifest(&dir).expect("read");
    let bands = m.spl_logs[0].bands.clone().expect("the band file named");
    assert!(dir.join(&bands).is_file());
    assert_eq!(m.measurements, vec![meter()], "the rest as it was");
    let after = fs::read(dir.join(MANIFEST)).expect("manifest");
    k.follow(&dir, &files, t0 + RETRY, &STEPS);
    assert_eq!(fs::read(dir.join(MANIFEST)).expect("manifest"), after);

    use kept::Said;
    let blocked = root.path().join("blocked");
    fs::write(&blocked, b"in the way").expect("blocker");
    let failed = Err("in the way".into());
    let (mut k, said) = Kept::after(
        Some(&k),
        Saving::Session(with_meter(2)),
        failed,
        &blocked,
        false,
        t0,
    );
    assert_eq!(said, Some(Said::Failing));
    assert_eq!(k.due(), None, "the control thread retries");
    assert_eq!(k.follow(&blocked, &files, t0 + RETRY * 2, &STEPS), None);
    files.close_all();
}

/// Dir with one uncalibrated log of `n` rows as the previous build left it (version 5: a
/// full-scale sine's dBFS peak is 3.0103), its rows, and where it stands.
fn left_by_v5(dir: &Path, n: u64) -> (Vec<ac2_proto::model::SplLogRow>, PathBuf, Resume) {
    let rows: Vec<_> = (0..n).map(uncalibrated).collect();
    let v5 = spl_log::export_csv(&spec(&shared(&[]), None).info, &rows)
        .replacen(spl_log::HEADER_LINE, "# ac2 spl log v5", 1)
        .replace(",0.0000,", ",3.0103,");
    assert_eq!(v5.matches(",3.0103,").count() as u64, n);
    let file = format!("{}/1-5.csv", session::SPL_DIR);
    let path = dir.join(&file);
    fs::create_dir_all(dir.join(session::SPL_DIR)).expect("spl");
    fs::write(&path, format!("{v5}{n},0,2026-")).expect("a log with a torn row");
    let resume = Resume {
        file,
        rows: n,
        complete_len: v5.len() as u64,
    };
    (rows, path, resume)
}

fn uncalibrated(k: u64) -> ac2_proto::model::SplLogRow {
    ac2_proto::model::SplLogRow {
        lcpeak: Dbfs(3.0103),
        sensitivity: None,
        ..row(k)
    }
}

fn shared(rows: &[ac2_proto::model::SplLogRow]) -> SharedLog {
    Arc::new(Mutex::new(LeqLog::from_rows(rows.to_vec(), Vec::new())))
}

/// `path` is one whole log of this build's version holding seconds `0..n`, every peak the
/// same.
fn reads_whole(path: &Path, n: u64) {
    let text = fs::read_to_string(path).expect("log");
    assert!(text.starts_with(spl_log::HEADER_LINE), "{text}");
    assert_eq!(text.matches(",0.0000,").count() as u64, n, "{text}");
    let r = spl_log::import_csv(text.as_bytes()).expect("reads");
    assert_eq!(r.tail, 0);
    let seconds: Vec<u64> = r.rows.iter().map(|r| r.second).collect();
    assert_eq!(seconds, (0..n).collect::<Vec<_>>());
    assert!(r.rows.iter().all(|r| (r.lcpeak.0 - 3.0103).abs() < 1e-9));
}

/// A version 5 log carried on in is rewritten as this version's before its first append:
/// same file, no row lost (those the memory no longer holds included), one scale.
#[test]
fn a_version_5_log_is_converted_before_it_is_appended_to() {
    let root = tempfile::tempdir().expect("tempdir");
    let dir = root.path().join("a");
    let (rows, path, resume) = left_by_v5(&dir, 5);
    let log = shared(&rows);
    let mut files = SplFiles::new(dir, Instant::now());
    files.apply(vec![spec(&log, Some(resume))]);
    assert_eq!(files.path_of(MeasId(1)), Some(path.clone()));
    reads_whole(&path, 5);
    crate::leq_log::lock(&log).push_row(uncalibrated(5));
    files.close_all();
    reads_whole(&path, 6);
}

/// The conversion fails (a full disk): the version 5 file stays whole, readable and named,
/// nothing is appended to it, and the next append writes it anew.
#[test]
fn a_version_5_log_that_cannot_be_converted_stays_until_it_can() {
    let root = tempfile::tempdir().expect("tempdir");
    let dir = root.path().join("a");
    let (rows, path, resume) = left_by_v5(&dir, 5);
    // What the whole-file write writes to first cannot be made.
    let blocker = path.with_file_name(format!(".1-5.csv.tmp-{}", std::process::id()));
    fs::create_dir(&blocker).expect("block");
    let log = shared(&rows);
    let mut files = SplFiles::new(dir, Instant::now());
    files.apply(vec![spec(&log, Some(resume))]);
    crate::leq_log::lock(&log).push_row(uncalibrated(5));
    files.append_all();
    assert_eq!(files.linked(&[MeasId(1)])[0].file, "spl/1-5.csv");
    let old = fs::read(&path).expect("log");
    assert!(old.starts_with(b"# ac2 spl log v5\n"));
    assert_eq!(spl_log::import_csv(&old).expect("reads").rows.len(), 5);

    fs::remove_dir(&blocker).expect("unblock");
    files.append_all();
    reads_whole(&path, 6);
    files.close_all();
}
