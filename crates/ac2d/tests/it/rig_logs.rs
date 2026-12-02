//! A rig SPL meter's logs across daemon starts: the rig log directory's manifest is all that
//! ties a meter to its files, so every start writes it (a provisioned meter is never edited
//! at runtime), a band log's file is named once its first band row starts it, and no log
//! file a start finds unnamed or does not carry on is deleted: it is set aside, kept for the
//! operator, through every later start.
#![allow(clippy::unwrap_used)]

use crate::common;
use crate::rig_meas::{log_total, rig_json, rig_meter, start};

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ac2_proto::Command;
use ac2_proto::model::*;
use ac2_proto::units::MeasId;
use ac2d::Handle;
use common::*;

const T: Duration = Duration::from_secs(10);
const M: MeasId = MeasId(1);

fn band_rig_meter(name: &str) -> MeasConfig {
    let mut m = rig_meter(name);
    if let MeasKind::Spl { config } = &mut m.kind {
        config.bands = Some(Box::new(BandLeqPreset::Finland545Lf.apply(None)));
    }
    m
}

/// A first daemon run that puts `meters` in the rig settings, the first running (as a
/// provisioned `rig.json` holds them), and meters nothing.
fn provision(dir: &Path, meters: &[MeasConfig]) {
    let (h, _backend) = start("rig-logs-provision", dir);
    let (mut c, _sub) = connect(&h, &[]);
    for m in meters {
        c.ok(Command::MeasCreate { config: m.clone() });
    }
    c.ok(Command::MeasStart { meas: M });
    drop(c);
    h.shutdown();
}

fn rig_logs(dir: &Path) -> PathBuf {
    dir.join("rig-logs")
}

/// The plain files in the rig log directory's `spl/` (none set aside), sorted.
fn spl_files(dir: &Path) -> Vec<String> {
    let spl = rig_logs(dir).join(ac2_traces::session::SPL_DIR);
    let mut v: Vec<String> = std::fs::read_dir(spl)
        .map(|d| {
            d.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| !ac2_paths::is_set_aside(n))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// The files set aside beside the rig log directory as no meter's, sorted.
fn set_aside(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir.join("rig-logs.unnamed-files"))
        .map(|d| {
            d.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// The rig log manifest's (meter, file, band file).
fn manifest_logs(dir: &Path) -> Vec<(u32, String, Option<String>)> {
    let m = ac2_traces::session::read_manifest(&rig_logs(dir)).unwrap();
    m.spl_logs
        .iter()
        .map(|l| (l.meas.0, l.file.clone(), l.bands.clone()))
        .collect()
}

fn band_rows(p: &Path) -> usize {
    let b = std::fs::read(p).unwrap();
    ac2_traces::band_log::import_csv(&b).unwrap().rows.len()
}

/// A daemon up with the audio open and rig meter 1 running from the rig settings.
struct Up {
    h: Handle,
    c: Client,
    sub: Sub,
    d: ac2_audio::FakeDriver,
}

impl Up {
    fn new(name: &str, dir: &Path) -> Self {
        let (h, backend) = start(name, dir);
        let (mut c, sub) = connect(&h, &[b"d/1/leq"]);
        c.ok(Command::StreamOpen {
            config: stream(false),
        });
        // Running from the rig settings: nothing here edits the meter.
        assert!(c.meas(M).running);
        let d = driver(&backend);
        Self { h, c, sub, d }
    }

    /// Meters until the log holds `rows` more rows than now.
    fn meter_rows(&mut self, rows: u64) {
        let want = log_total(&mut self.c, M) + rows;
        let deadline = Instant::now() + T;
        while log_total(&mut self.c, M) < want {
            assert!(Instant::now() < deadline, "the rig meter never logged");
            run(&mut self.d, 0.5);
        }
    }

    fn rows(&mut self) -> Vec<SplLogRow> {
        self.c
            .spl_log_page(Command::SplLogGet {
                meas: M,
                log: SplLogWhich::Current,
                from: 0,
                max: 10_000,
            })
            .rows
    }

    /// The Leq windows' measured seconds, from a frame after the rows logged now.
    fn windows(&mut self) -> Vec<f32> {
        let after = log_total(&mut self.c, M);
        let deadline = Instant::now() + T;
        loop {
            run(&mut self.d, 0.5);
            if let Some(f) = self.sub.frame(
                Duration::from_millis(200),
                |f| matches!(&f.data, ac2_proto::FrameData::Leq(l) if l.meta.logged > after),
            ) && let ac2_proto::FrameData::Leq(l) = f.data
            {
                return l.measured;
            }
            assert!(Instant::now() < deadline, "no leq frame");
        }
    }

    fn stop(self) {
        drop((self.c, self.sub));
        shutdown_driving(self.h, Some(self.d));
    }
}

/// The log carried on from an earlier start: more rows than `before`, a run after the
/// first, and windows holding the earlier runs' seconds as well as the new one's.
fn carried(rows: &[SplLogRow], before: usize, measured: &[f32]) {
    let runs: Vec<u32> = rows.iter().map(|r| r.run).collect();
    assert!(
        rows.len() > before && runs.iter().any(|&r| r >= 1),
        "the log carried on: {} rows after {before}, runs {runs:?}",
        rows.len()
    );
    let last = *runs.iter().max().unwrap();
    let earlier: f32 = rows
        .iter()
        .filter(|r| r.run < last)
        .map(|r| r.measured.0 as f32)
        .sum();
    let hour = *measured.last().unwrap();
    assert!(
        hour > earlier + 0.5,
        "the hour window holds the earlier runs' {earlier} s and the new run: {measured:?}"
    );
}

/// The host as found in the field: the rig settings hold a running meter, its directory
/// holds the logs of three earlier starts, each with its mark, and a backup the format
/// converter set aside (`<file>.v3-<time>`), but no manifest. Nothing is adopted without a
/// manifest: the first start sets aside all three logs and their marks, the one written
/// last included (never deletes them), leaves the backup where it is, begins a new log
/// and writes the manifest; the next start carries that log on in its file with its Leq
/// windows, the files set aside still there.
#[test]
fn logs_found_without_a_manifest_are_set_aside_and_the_new_log_carries_on() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    provision(dir, &[rig_meter("Stage")]);
    let mut up = Up::new("rig-logs-field-0", dir);
    up.meter_rows(2);
    up.stop();
    let spl = rig_logs(dir).join(ac2_traces::session::SPL_DIR);
    let found = spl_files(dir);
    let log = found.iter().find(|f| f.ends_with(".csv")).unwrap().clone();
    let stem = log.strip_suffix(".csv").unwrap();
    for n in 1..3 {
        let other = format!("{stem}{n}.csv");
        std::fs::copy(spl.join(&log), spl.join(&other)).unwrap();
        std::fs::copy(
            spl.join(format!("{log}.mark")),
            spl.join(format!("{other}.mark")),
        )
        .unwrap();
    }
    let backup = format!("{log}.v3-1795646484");
    std::fs::copy(spl.join(&log), spl.join(&backup)).unwrap();
    let kept = std::fs::read(spl.join(&backup)).unwrap();
    for m in ["session.json", "session.prev.json"] {
        let _ = std::fs::remove_file(rig_logs(dir).join(m));
    }
    let old = spl_files(dir);
    assert_eq!(
        old.iter().filter(|f| f.ends_with(".csv")).count(),
        3,
        "{old:?}"
    );
    assert_eq!(
        old.iter().filter(|f| f.ends_with(".mark")).count(),
        3,
        "{old:?}"
    );
    let bytes: Vec<Vec<u8>> = old
        .iter()
        .map(|o| std::fs::read(spl.join(o)).unwrap())
        .collect();

    let mut up = Up::new("rig-logs-field-1", dir);
    up.meter_rows(3);
    let first = up.rows();
    up.stop();
    assert!(first.iter().all(|r| r.run == 0), "a new log: {first:?}");
    let aside = set_aside(dir);
    assert_eq!(aside.len(), old.len(), "every earlier file kept: {aside:?}");
    for (o, b) in old.iter().zip(&bytes) {
        let a = aside
            .iter()
            .find(|a| a.starts_with(&format!("spl_{o}.unnamed-")))
            .unwrap_or_else(|| panic!("{o} set aside: {aside:?}"));
        let moved = std::fs::read(dir.join("rig-logs.unnamed-files").join(a)).unwrap();
        assert_eq!(&moved, b, "{o} set aside as it was");
    }
    assert_eq!(
        std::fs::read(spl.join(&backup)).unwrap(),
        kept,
        "the backup untouched where it was"
    );
    let files = spl_files(dir);
    assert!(
        files.iter().all(|f| !old.contains(f)),
        "{files:?} after {old:?}"
    );
    let named = manifest_logs(dir);
    assert_eq!(named.len(), 1, "{named:?}");

    let mut up = Up::new("rig-logs-field-2", dir);
    up.meter_rows(2);
    let rows = up.rows();
    let measured = up.windows();
    up.stop();
    assert_eq!(spl_files(dir), files, "the log went on in its file");
    assert_eq!(manifest_logs(dir), named);
    carried(&rows, first.len(), &measured);
    assert_eq!(set_aside(dir), aside, "the files set aside stay");
    assert!(spl.join(&backup).exists());
}

/// A manifest naming a measurement that is not a rig meter in the rig settings: its log
/// file is set aside, not read and never deleted, through two further starts, and the rig
/// meter that is still there carries on in its file.
#[test]
fn a_manifest_entry_of_no_rig_meter_is_set_aside_for_good() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    provision(dir, &[rig_meter("Stage"), rig_meter("Gone")]);
    let mut up = Up::new("rig-logs-unknown-1", dir);
    up.meter_rows(3);
    let mut before = up.rows().len();
    up.stop();
    let both = manifest_logs(dir);
    assert_eq!(both.len(), 2, "{both:?}");
    let gone = both.iter().find(|l| l.0 == 2).unwrap().1.clone();
    let kept = both.iter().find(|l| l.0 == 1).unwrap().clone();

    let mut rj = rig_json(dir);
    let meters = rj["meters"].as_array_mut().unwrap();
    meters.retain(|m| m["config"]["name"] != "Gone");
    assert_eq!(meters.len(), 1);
    std::fs::write(
        dir.join("rig.json"),
        serde_json::to_vec_pretty(&rj).unwrap(),
    )
    .unwrap();

    let flat = gone.replace('/', "_");
    for start in 2..4 {
        let mut up = Up::new(&format!("rig-logs-unknown-{start}"), dir);
        up.meter_rows(2);
        let rows = up.rows();
        let measured = up.windows();
        up.stop();
        carried(&rows, before, &measured);
        before = rows.len();
        assert!(
            !rig_logs(dir).join(&gone).exists(),
            "start {start}: {gone} is not left to a sweep"
        );
        let aside = set_aside(dir);
        assert_eq!(
            aside
                .iter()
                .filter(|a| a.starts_with(&format!("{flat}.unnamed-")))
                .count(),
            1,
            "start {start}: {gone} set aside once: {aside:?}"
        );
        assert_eq!(
            manifest_logs(dir),
            std::slice::from_ref(&kept),
            "start {start}"
        );
    }
}

/// A rig meter with a band meter: its band log's file starts with the first band row, after
/// the start's manifest write. The manifest names it as it appears, so the next start
/// carries the band log on in the same file.
#[test]
fn a_rig_band_log_is_named_and_carries_into_the_next_start() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    provision(dir, &[band_rig_meter("Stage")]);
    let mut up = Up::new("rig-logs-bands-1", dir);
    up.meter_rows(3);
    up.stop();
    let named = manifest_logs(dir);
    let bands = named[0].2.clone().expect("the band file named");
    let p = rig_logs(dir).join(&bands);
    let first = band_rows(&p);
    assert!(first > 0);

    let mut up = Up::new("rig-logs-bands-2", dir);
    up.meter_rows(3);
    up.stop();
    assert_eq!(manifest_logs(dir), named);
    assert!(
        band_rows(&p) > first,
        "the band log went on in {bands}: {} rows after {first}",
        band_rows(&p)
    );
}

/// A daemon killed (its directory as a kill leaves it: copied while it runs) after its
/// rows reached the files: the next start carries the A/C/Z and the band log on in the same
/// files. Slow: rows reach the files every 30 s.
#[test]
fn slow_a_killed_rig_meter_carries_its_logs_on() {
    let root = tempfile::tempdir().unwrap();
    let (dir, cut) = (root.path().join("run"), root.path().join("cut"));
    provision(&dir, &[band_rig_meter("Stage")]);
    let mut up = Up::new("rig-logs-kill-1", &dir);
    // The band file appears with the first append of rows; the manifest then names it. The
    // audio runs no faster than the boot clock, as a real device's does: the next start
    // places its run after the last row by that clock.
    let deadline = Instant::now() + Duration::from_secs(60);
    let named = loop {
        run(&mut up.d, 0.5);
        std::thread::sleep(Duration::from_millis(600));
        let n = manifest_logs(&dir);
        if n[0].2.is_some() {
            break n;
        }
        assert!(
            Instant::now() < deadline,
            "the band file never named: {n:?}"
        );
    };
    copy_tree(&dir, &cut);
    up.stop();
    let bands = cut.join("rig-logs").join(named[0].2.as_ref().unwrap());
    let spl = cut.join("rig-logs").join(&named[0].1);
    let spl_rows = |p: &Path| {
        let b = std::fs::read(p).unwrap();
        ac2_proto::spl_log::import_csv(&b).unwrap().rows.len()
    };
    let (first, first_bands) = (spl_rows(&spl), band_rows(&bands));
    assert!(
        first > 0 && first_bands > 0,
        "{first} rows, {first_bands} band rows"
    );

    let mut up = Up::new("rig-logs-kill-2", &cut);
    up.meter_rows(2);
    let rows = up.rows();
    let measured = up.windows();
    up.stop();
    assert_eq!(manifest_logs(&cut), named);
    carried(&rows, first, &measured);
    assert!(spl_rows(&spl) > first);
    assert!(band_rows(&bands) > first_bands);
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let p = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_tree(&e.path(), &p);
        } else {
            std::fs::copy(e.path(), p).unwrap();
        }
    }
}

/// `text`, a log of this build, in the shape of the version before: `first` as its first
/// line, and the two clock columns as the one class column that version wrote.
fn older(text: &str, first: &str) -> String {
    let mut lines = text.lines();
    let mut s = format!("{first}\n");
    lines.next();
    for l in lines {
        let l = l
            .replacen(",system_time,board_clock,", ",clock,", 1)
            .replacen(",corrected,agrees,", ",synced_rtc,", 1)
            .replacen(",corrected,none,", ",synced,", 1)
            .replacen(",not corrected,agrees,", ",rtc,", 1)
            .replacen(",not corrected,none,", ",unsynced,", 1)
            .replacen(",counted back,none,", ",derived,", 1)
            .replacen(",not stated,none,", ",not_stated,", 1);
        s.push_str(&l);
        s.push('\n');
    }
    s
}

/// Every file under `dir` whose bytes are `want`.
fn holding(dir: &Path, want: &[u8]) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if e.file_type().unwrap().is_dir() {
            found.extend(holding(&p, want));
        } else if std::fs::read(&p).unwrap() == want {
            found.push(p);
        }
    }
    found
}

/// A standalone meter upgraded over logs of the format version before: the daemon starts
/// and meters with no intervention, beginning a log in this build's shape; each old SPL log
/// and band log keeps its bytes whole somewhere in the data directory (never truncated,
/// rewritten or appended to in the new shape); and the rig lists the old SPL log it does not
/// read by its path, as of the version before, not as damaged.
#[test]
fn logs_of_the_version_before_are_kept_whole_and_the_meter_logs_anew() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    provision(dir, &[band_rig_meter("Stage")]);
    let mut up = Up::new("rig-logs-old-0", dir);
    up.meter_rows(3);
    up.stop();
    let named = manifest_logs(dir);
    let (log, bands) = (named[0].1.clone(), named[0].2.clone().expect("a band log"));
    let mut old = Vec::new();
    for (file, prev) in [
        (&log, ac2_proto::spl_log::VERSION - 1),
        (&bands, ac2_traces::band_log::VERSION - 1),
    ] {
        let p = rig_logs(dir).join(file);
        let text = std::fs::read_to_string(&p).unwrap();
        let first = text.lines().next().unwrap();
        let prefix = first.trim_end_matches(char::is_numeric);
        let bytes = older(&text, &format!("{prefix}{prev}")).into_bytes();
        assert!(
            !text.contains(",clock,"),
            "this build writes two clock columns"
        );
        std::fs::write(&p, &bytes).unwrap();
        old.push((file.clone(), bytes));
    }

    let mut up = Up::new("rig-logs-old-1", dir);
    up.meter_rows(3);
    let rows = up.rows();
    let st = up.c.state();
    up.stop();

    assert!(rows.len() >= 3, "the meter logs: {rows:?}");
    let now = manifest_logs(dir);
    let fresh = std::fs::read(rig_logs(dir).join(&now[0].1)).unwrap();
    let read = ac2_proto::spl_log::import_csv(&fresh).expect("a log of this build's shape");
    assert!(read.rows.len() >= 3, "{}", read.rows.len());
    for (file, bytes) in &old {
        assert!(
            !holding(dir, bytes).is_empty(),
            "{file}: its bytes kept whole somewhere under the data directory"
        );
    }
    {
        let file = &log;
        let listed = st
            .rig
            .damaged_files
            .iter()
            .find(|d| d.path.ends_with(file.as_str()))
            .unwrap_or_else(|| panic!("{file} not listed: {:?}", st.rig.damaged_files));
        let (found, reads) = (ac2_proto::spl_log::VERSION - 1, ac2_proto::spl_log::VERSION);
        assert_eq!(
            listed.cause,
            SetAsideCause::OtherVersion { found, reads },
            "{listed:?}"
        );
        assert_eq!(listed.kind, StateFile::SplLog, "{listed:?}");
    }
}
