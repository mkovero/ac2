//! The stored files `tools/proto-next/convert.py` writes are what this daemon reads: its
//! samples in the new shapes (`tools/proto-next/samples/new`, which its own test produces
//! from the old ones) load whole, nothing set aside, and its logs are continued.
#![allow(clippy::unwrap_used)]

use crate::common;

use std::path::{Path, PathBuf};

use ac2_proto::model::*;
use ac2_proto::units::*;
use ac2d::{Daemon, NetworkSecurity, WallShift};
use common::*;

fn samples() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tools/proto-next/samples/new")
}

fn copy(from: &Path, to: &Path) {
    std::fs::copy(from, to).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // As the converter leaves an authorized-clients file: the daemon trusts no other.
        std::fs::set_permissions(to, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
}

#[test]
fn the_converters_samples_load_whole() {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    copy(&samples().join("rig.json"), &d.join("rig.json"));
    copy(
        &samples().join("calibrations.json"),
        &d.join("calibrations.json"),
    );
    copy(
        &samples().join("authorized_clients"),
        &d.join("authorized_clients"),
    );
    std::fs::create_dir(d.join("plans")).unwrap();
    copy(
        &samples().join("plans/Hall.json"),
        &d.join("plans/Hall.json"),
    );

    let mut cfg = net_config(
        manual_rig(),
        NetworkSecurity {
            server_key_file: d.join("server.key"),
            authorized_clients_file: d.join("authorized_clients"),
        },
    );
    cfg.session_dir = Some(d.join("sessions"));
    cfg.rig_settings = Some(d.join("rig.json"));
    cfg.rig_logs = Some(d.join("rig-logs"));
    cfg.cal_store = Some(d.join("calibrations.json"));
    cfg.plan_dir = Some(d.join("plans"));
    let h = Daemon::start(cfg).unwrap();
    net_endpoints(&h);
    let (mut c, _sub) = connect(&h, &[]);
    let st = c.state();
    assert!(
        st.rig.damaged_files.is_empty(),
        "{:?}",
        st.rig.damaged_files
    );
    let m = st.measurements.iter().find(|m| m.id == MeasId(1)).unwrap();
    assert_eq!(m.config.scope, MeasScope::Rig);
    let MeasKind::Spl { config } = &m.config.kind else {
        panic!("{m:?}")
    };
    assert!(config.bands.as_ref().unwrap().transfer.is_some());
    assert_eq!(
        st.remote.peers[0].rig,
        RigId(18_446_744_073_709_551_557),
        "{:?}",
        st.remote.peers
    );
    assert_eq!(st.calibrations.len(), 2);
    assert_eq!(st.line_calibrations.len(), 1);
    assert_eq!(st.mics.len(), 1);
    assert_eq!(st.plans.len(), 1);
    drop(c);
    h.shutdown();
}

#[test]
fn the_converters_sidecars_read_whole() {
    use ac2_traces::raw::{self, RemotePlacement};

    let dir = samples().join("recordings");
    let take = raw::read_sidecar(&dir, "take").unwrap();
    let remote: Vec<u16> = (0u16..)
        .zip(&take.audio.channels)
        .filter(|(_, c)| c.remote.is_some())
        .map(|(i, _)| i)
        .collect();
    assert_eq!(remote, [1, 3]);
    assert_eq!(
        take.remote_timing
            .iter()
            .map(|t| (t.channel, t.frame, t.stream_sample, t.placed))
            .collect::<Vec<_>>(),
        remote
            .iter()
            .map(|&c| (c, 0, take.start.stream_sample, RemotePlacement::Exact))
            .collect::<Vec<_>>()
    );
    let local = raw::read_sidecar(&dir, "local").unwrap();
    assert!(local.remote_timing.is_empty());
}

/// One row of every clock the old log versions knew, as this build writes them.
fn log_rows() -> (Vec<SplLogRow>, Vec<ac2_traces::band_log::BandLogRow>) {
    let clocks = [
        LogClock::CORRECTED,
        LogClock::CORRECTED_AGREES,
        LogClock::NOT_CORRECTED,
        LogClock::NOT_CORRECTED_AGREES,
        LogClock::COUNTED_BACK,
        LogClock::NOT_STATED,
    ];
    let t0 = 1_795_867_200_000_000_000;
    let spl = clocks
        .iter()
        .enumerate()
        .map(|(k, &clock)| SplLogRow {
            second: k as u64,
            run: 0,
            start: WallNs(t0 + k as u64 * 1_000_000_000),
            clock,
            gap: (k == 0).then_some(LogGap::Known),
            measured: Seconds(1.0),
            laeq: Dbfs(-24.5),
            lceq: Dbfs(-22.0),
            lzeq: Dbfs(-20.25),
            lcpeak: Dbfs(-3.0),
            lafmax: Dbfs(-19.0),
            sensitivity: Some(Db(120.0)),
            position: None,
        })
        .collect();
    let bands = clocks
        .iter()
        .enumerate()
        .map(|(k, &clock)| ac2_traces::band_log::BandLogRow {
            second: k as u64,
            run: 0,
            start: WallNs(t0 + k as u64 * 1_000_000_000),
            clock,
            gap: (k == 0).then_some(LogGap::Known),
            measured: Seconds(1.0),
            utc_offset_s: 7200,
            levels: [-40.0; BAND_COUNT],
            correction: Db(0.0),
            period: (clock != LogClock::NOT_CORRECTED).then_some(BandPeriod::Day),
            sensitivity: Some(Db(120.0)),
        })
        .collect();
    (spl, bands)
}

/// The converter's log samples are this build's logs: `samples/new` as written here, and
/// `samples/old` the same in the previous version's shape ([`older`]): its first line and
/// one `clock` column for the two. `AC2_UPDATE_FIXTURES=1` writes them.
#[test]
fn the_converters_log_samples_are_this_builds_logs() {
    use ac2_proto::spl_log::{self, SplLogInfo};
    use ac2_traces::band_log;
    let info = SplLogInfo {
        meas: MeasId(1),
        name: "FOH".into(),
        input: 0,
        mic: None,
        zone: "Europe/Helsinki".into(),
        started: WallNs(1_795_867_200_000_000_000),
    };
    let (spl_rows, band_rows) = log_rows();
    let spl = spl_log::export_csv(&info, &spl_rows);
    let bands = band_log::export_csv(&info, &band_rows);
    let files = [
        ("new/logs/spl/1-1.csv", spl.clone()),
        ("new/logs/spl/1-1.bands.csv", bands.clone()),
        ("old/logs/spl/1-1.csv", older(&spl, "# ac2 spl log v4")),
        (
            "old/logs/spl/1-1.bands.csv",
            older(&bands, "# ac2 band log v3"),
        ),
    ];
    let root = samples().join("..");
    for (name, text) in &files {
        let p = root.join(name);
        if std::env::var_os("AC2_UPDATE_FIXTURES").is_some() {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, text).unwrap();
        }
        assert_eq!(&std::fs::read_to_string(&p).unwrap(), text, "{name}");
    }
    let read = spl_log::import_csv(spl.as_bytes()).unwrap();
    assert_eq!(read.rows, spl_rows);
    let read = band_log::import_csv(bands.as_bytes()).unwrap();
    assert_eq!(read.rows, band_rows);
}

/// A log of this build in the shape of the version before: first line `first`, and the
/// `system_time,board_clock` columns one `clock` column in the old words.
fn older(text: &str, first: &str) -> String {
    let old = |system: &str, board: &str| match (system, board) {
        ("corrected", "none") => "synced",
        ("corrected", "agrees") => "synced_rtc",
        ("not corrected", "none") => "unsynced",
        ("not corrected", "agrees") => "rtc",
        ("counted back", "none") => "derived",
        ("not stated", "none") => "not_stated",
        other => panic!("no old clock for {other:?}"),
    };
    let mut lines = text.lines();
    lines.next();
    let mut out = vec![first.to_string()];
    let mut rows = false;
    for line in lines {
        if line.starts_with('#') {
            out.push(line.into());
        } else if !rows {
            rows = true;
            out.push(line.replacen(",system_time,board_clock,", ",clock,", 1));
        } else {
            let mut f: Vec<&str> = line.split(',').collect();
            let clock = old(f[4], f[5]);
            f.splice(4..6, [clock]);
            out.push(f.join(","));
        }
    }
    out.join("\n") + "\n"
}

/// Seconds between the converted log's last row and the restore.
const CUT_S: u64 = 600;

/// The converter's SPL log, band log and a `.mark` beside them, put where a meter's
/// autosaved logs are, are what the daemon restores and continues: nothing set aside, the
/// rows read back as converted, the new run's index above them by the gap the clocks give
/// (the last row's `not_stated` and the new run's are one time base), the same files
/// appended to.
#[test]
fn a_converted_log_is_restored_and_continued() {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let start = |name: &str, boot: &str, shift: &WallShift| {
        let backend = manual_rig();
        let mut cfg = config(backend.clone(), inproc(&unique(name)));
        cfg.lease_expiry = std::time::Duration::from_secs(60);
        cfg.autosave = Some(ac2d::AutosaveConfig {
            dir: d.join("autosave"),
            restore: true,
        });
        cfg.system_clock = ac2d::SystemClockSource::Stated(SystemClock::NotStated);
        cfg.rtc = ac2d::RtcSource::Tree(d.join("no-rtc"));
        cfg.boot_id = ac2d::BootIdSource::Stated(boot.into());
        cfg.wall_clock = ac2d::WallClockSource::Shifted(shift.clone());
        (Daemon::start(cfg).unwrap(), backend)
    };
    let open = |c: &mut Client| {
        c.ok(ac2_proto::Command::StreamOpen {
            config: stream(false),
        });
        if !c.meas(MeasId(1)).running {
            c.ok(ac2_proto::Command::MeasStart { meas: MeasId(1) });
        }
    };

    // A band meter's autosave, whose log files the converted ones then stand in for.
    let (h, backend) = start("converted-seed", "boot-seed", &WallShift::new(0));
    let (mut c, _sub) = connect(&h, &[b"evt"]);
    let mut meter = spl("FOH", 1);
    if let MeasKind::Spl { config } = &mut meter.kind {
        config.bands = Some(Box::new(BandLeqPreset::Finland545Lf.apply(None)));
    }
    c.ok(ac2_proto::Command::MeasCreate { config: meter });
    open(&mut c);
    run(&mut driver(&backend), 2.5);
    drop(c);
    h.shutdown();

    let a = d.join("autosave");
    let m = ac2_traces::session::read_manifest(&a).unwrap();
    let l = m.spl_logs.iter().find(|l| l.meas == MeasId(1)).unwrap();
    let (spl_file, band_file) = (a.join(&l.file), a.join(l.bands.as_ref().unwrap()));
    std::fs::copy(samples().join("logs/spl/1-1.csv"), &spl_file).unwrap();
    std::fs::copy(samples().join("logs/spl/1-1.bands.csv"), &band_file).unwrap();
    let (spl_rows, band_rows) = log_rows();
    let last = *spl_rows.last().unwrap();
    assert_eq!(last.clock, LogClock::NOT_STATED);
    let mark = ac2_traces::log_mark::LogMark::new(
        0,
        ac2_traces::log_mark::Anchor {
            boot_id: "boot-old".into(),
            run: 0,
            second: last.second,
            boot_ms: 86_400_000,
        },
    );
    ac2_traces::log_mark::write(&ac2_traces::log_mark::path_of(&spl_file), &mark).unwrap();

    // The next boot, `CUT_S` after the last row ended.
    let now_ms = i64::try_from(wall_now_ns() / 1_000_000).unwrap();
    let at_ms = i64::try_from(last.start.0 / 1_000_000).unwrap() + 1000 + CUT_S as i64 * 1000;
    let (h, backend) = start("converted", "boot-new", &WallShift::new(at_ms - now_ms));
    let (mut c, _sub) = connect(&h, &[b"evt"]);
    let st = c.state();
    assert!(
        st.rig.damaged_files.is_empty(),
        "{:?}",
        st.rig.damaged_files
    );
    open(&mut c);
    let mut drv = driver(&backend);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let page = loop {
        run(&mut drv, 0.5);
        let p = c.spl_log_page(ac2_proto::Command::SplLogGet {
            meas: MeasId(1),
            log: SplLogWhich::Current,
            from: 0,
            max: 10_000,
        });
        if p.total >= spl_rows.len() as u64 + 3 {
            break p;
        }
        assert!(std::time::Instant::now() < deadline, "{:?}", p.rows);
    };
    drop(c);
    h.shutdown();

    assert_eq!(&page.rows[..spl_rows.len()], &spl_rows[..]);
    let first = page.rows[spl_rows.len()];
    assert_eq!(
        (first.run, first.gap),
        (1, Some(LogGap::Known)),
        "{first:?}"
    );
    let jump = first.second - last.second;
    assert!((CUT_S..CUT_S + 30).contains(&jump), "index jump {jump}");

    // The same files, appended to: the converted rows first, then the new run's.
    let m = ac2_traces::session::read_manifest(&a).unwrap();
    let l = m.spl_logs.iter().find(|l| l.meas == MeasId(1)).unwrap();
    assert_eq!(
        (a.join(&l.file), a.join(l.bands.as_ref().unwrap())),
        (spl_file.clone(), band_file.clone())
    );
    let disk = ac2_proto::spl_log::import_csv(&std::fs::read(&spl_file).unwrap()).unwrap();
    assert_eq!(&disk.rows[..spl_rows.len()], &spl_rows[..]);
    assert!(disk.rows.len() > spl_rows.len());
    assert!(disk.rows[spl_rows.len()..].iter().all(|r| r.run == 1));
    let on_disk = disk.rows[spl_rows.len()];
    assert_eq!(
        (on_disk.second, on_disk.run, on_disk.gap, on_disk.start),
        (first.second, first.run, first.gap, first.start)
    );
    let bands = ac2_traces::band_log::import_csv(&std::fs::read(&band_file).unwrap()).unwrap();
    assert_eq!(&bands.rows[..band_rows.len()], &band_rows[..]);
    assert!(bands.rows.len() > band_rows.len(), "{}", bands.rows.len());
    assert!(
        bands.rows[band_rows.len()..]
            .iter()
            .all(|r| r.run == 1 && r.second >= first.second),
        "{:?}",
        &bands.rows[band_rows.len()..]
    );

    // Nothing set aside, the autosave itself included.
    let names = walk(d);
    assert!(
        names
            .iter()
            .all(|n| !n.contains(".damaged-") && !n.contains(".v") && !n.contains("autosave.")),
        "{names:?}"
    );
}

/// The clocks of the boot after the cut.
#[derive(Clone, Copy)]
enum NextBoot {
    /// Synchronised before the meter starts, no RTC.
    Synced,
    /// Not synchronised, its clock set from an RTC that agrees with it.
    Rtc,
}

/// What a restore of a converted log after the cut gave: the converted rows, the new run's
/// first row, the clocks the new boot read, and a `leq` frame of the new run.
struct Continued {
    rows: Vec<SplLogRow>,
    first: SplLogRow,
    clocks: Clocks,
    leq: ac2_proto::frame::LeqFrame,
}

/// The converter's SPL and band logs cut to their first `keep` rows, with a `.mark` beside
/// them, put where a meter's autosaved logs are and restored `CUT_S` after the last row by
/// a daemon on `next`'s clocks, which meters until the new run has a few rows.
fn continue_converted(name: &str, keep: usize, next: NextBoot) -> Continued {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let start = |name: &str, boot: &str, shift: &WallShift, system: SystemClock| {
        let backend = manual_rig();
        let mut cfg = config(backend.clone(), inproc(&unique(name)));
        cfg.lease_expiry = std::time::Duration::from_secs(60);
        cfg.autosave = Some(ac2d::AutosaveConfig {
            dir: d.join("autosave"),
            restore: true,
        });
        cfg.system_clock = ac2d::SystemClockSource::Stated(system);
        cfg.rtc = ac2d::RtcSource::Tree(d.join("rtc"));
        cfg.boot_id = ac2d::BootIdSource::Stated(boot.into());
        cfg.wall_clock = ac2d::WallClockSource::Shifted(shift.clone());
        (Daemon::start(cfg).unwrap(), backend)
    };
    let open = |c: &mut Client| {
        c.ok(ac2_proto::Command::StreamOpen {
            config: stream(false),
        });
        if !c.meas(MeasId(1)).running {
            c.ok(ac2_proto::Command::MeasStart { meas: MeasId(1) });
        }
    };

    let (h, backend) = start(
        &format!("{name}-seed"),
        "boot-seed",
        &WallShift::new(0),
        SystemClock::NotStated,
    );
    let (mut c, _sub) = connect(&h, &[b"evt"]);
    let mut meter = spl("FOH", 1);
    if let MeasKind::Spl { config } = &mut meter.kind {
        config.bands = Some(Box::new(BandLeqPreset::Finland545Lf.apply(None)));
    }
    c.ok(ac2_proto::Command::MeasCreate { config: meter });
    open(&mut c);
    run(&mut driver(&backend), 2.5);
    drop(c);
    h.shutdown();

    let a = d.join("autosave");
    let m = ac2_traces::session::read_manifest(&a).unwrap();
    let l = m.spl_logs.iter().find(|l| l.meas == MeasId(1)).unwrap();
    let (spl_file, band_file) = (a.join(&l.file), a.join(l.bands.as_ref().unwrap()));
    // Six header lines and the column line, then the rows.
    let cut = |from: &str, to: &Path| {
        let text = std::fs::read_to_string(samples().join(from)).unwrap();
        let lines: Vec<&str> = text.lines().take(7 + keep).collect();
        std::fs::write(to, lines.join("\n") + "\n").unwrap();
    };
    cut("logs/spl/1-1.csv", &spl_file);
    cut("logs/spl/1-1.bands.csv", &band_file);
    let rows = log_rows().0[..keep].to_vec();
    let last = *rows.last().unwrap();
    let mark = ac2_traces::log_mark::LogMark::new(
        0,
        ac2_traces::log_mark::Anchor {
            boot_id: "boot-old".into(),
            run: 0,
            second: last.second,
            boot_ms: 86_400_000,
        },
    );
    ac2_traces::log_mark::write(&ac2_traces::log_mark::path_of(&spl_file), &mark).unwrap();

    let now_ms = i64::try_from(wall_now_ns() / 1_000_000).unwrap();
    let at_ms = i64::try_from(last.start.0 / 1_000_000).unwrap() + 1000 + CUT_S as i64 * 1000;
    let shift = WallShift::new(at_ms - now_ms);
    let system = match next {
        NextBoot::Synced => SystemClock::Synced { maxerror_us: 3027 },
        NextBoot::Rtc => {
            let rtc = d.join("rtc/rtc0");
            std::fs::create_dir_all(&rtc).unwrap();
            std::fs::write(rtc.join("hctosys"), "1\n").unwrap();
            std::fs::write(rtc.join("since_epoch"), format!("{}\n", at_ms / 1000)).unwrap();
            SystemClock::Unsynced {
                maxerror_us: 16_000_000,
            }
        }
    };
    let (h, backend) = start(name, "boot-new", &shift, system);
    let (mut c, sub) = connect(&h, &[b"evt", b"d/1/leq"]);
    let clocks = c.state().clocks;
    open(&mut c);
    let mut drv = driver(&backend);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let page = loop {
        run(&mut drv, 0.5);
        let p = c.spl_log_page(ac2_proto::Command::SplLogGet {
            meas: MeasId(1),
            log: SplLogWhich::Current,
            from: 0,
            max: 10_000,
        });
        if p.total >= keep as u64 + 3 {
            break p;
        }
        assert!(std::time::Instant::now() < deadline, "{:?}", p.rows);
    };
    assert_eq!(&page.rows[..keep], &rows[..]);
    let first = page.rows[keep];
    let logged = page.total;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let leq = loop {
        run(&mut drv, 0.5);
        if let Some(f) = sub.frame(
            std::time::Duration::from_millis(200),
            |f| matches!(&f.data, ac2_proto::FrameData::Leq(l) if l.meta.logged > logged),
        ) && let ac2_proto::FrameData::Leq(l) = f.data
        {
            break *l;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "no leq frame of the new run"
        );
    };
    drop((c, sub));
    h.shutdown();
    Continued {
        rows,
        first,
        clocks,
        leq,
    }
}

/// The power of a level, dB.
fn power(db: f32) -> f64 {
    10f64.powf(f64::from(db) / 10.0)
}

/// A converted log whose last row is `synced`, restored on a boot synchronised before the
/// meter starts: one time base, so the gap is known, and the windows longer than the cut
/// refill with the converted row, its level energy-averaged with the new run's.
#[test]
fn a_converted_synced_log_continues_on_a_synced_boot() {
    let c = continue_converted("converted-synced", 1, NextBoot::Synced);
    assert_eq!(c.rows[0].clock, LogClock::CORRECTED);
    assert_eq!(c.clocks.trust(), ClockTrust::Synced);
    assert_eq!(
        (c.first.run, c.first.gap, c.first.clock),
        (1, Some(LogGap::Known), LogClock::CORRECTED),
        "{:?}",
        c.first
    );
    let jump = c.first.second - c.rows[0].second;
    assert!((CUT_S..CUT_S + 30).contains(&jump), "index jump {jump}");
    // 1, 5 and 10 min hold the new run alone; 30 and 60 min the converted second too.
    let (m, leq) = (&c.leq.measured, &c.leq.leq);
    assert!(m[..3].iter().all(|x| (x - m[0]).abs() < 0.5), "{m:?}");
    let old = c.rows[0].laeq.0 as f32;
    for w in [3, 4] {
        assert!((m[w] - (m[0] + 1.0)).abs() < 0.5, "window {w}: {m:?}");
        let want =
            10.0 * ((f64::from(m[0]) * power(leq[0]) + power(old)) / f64::from(m[0] + 1.0)).log10();
        assert!(
            (f64::from(leq[w]) - want).abs() < 0.05,
            "window {w}: {} dB, {want:.2} dB from {} s at {} dB and 1 s at {old} dB",
            leq[w],
            m[0],
            leq[0]
        );
    }
}

/// A converted log whose last row is `synced`, restored on a boot whose clock rests on the
/// RTC alone: the two times rest on different clocks, so the gap is unknown and every
/// window starts over.
#[test]
fn a_converted_synced_log_starts_over_on_an_rtc_boot() {
    let c = continue_converted("converted-rtc", 1, NextBoot::Rtc);
    assert_eq!(
        (c.clocks.rtc, c.clocks.trust()),
        (RtcState::Valid, ClockTrust::Rtc)
    );
    assert_eq!(
        (c.first.run, c.first.gap, c.first.clock),
        (1, Some(LogGap::Unknown), LogClock::NOT_CORRECTED_AGREES),
        "{:?}",
        c.first
    );
    let (m, leq) = (&c.leq.measured, &c.leq.leq);
    assert!(
        m.iter().all(|x| (x - m[0]).abs() < 0.5) && m[0] < 60.0,
        "every window holds the new run alone: {m:?}"
    );
    assert!(
        leq.iter().all(|x| (x - leq[0]).abs() < 0.05),
        "every window the new run's level: {leq:?}"
    );
}

/// Every file under `d`, relative.
fn walk(d: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![d.to_owned()];
    while let Some(p) = stack.pop() {
        for e in std::fs::read_dir(&p).unwrap().flatten() {
            let path = e.path();
            if path.is_dir() {
                stack.push(path.clone());
            }
            out.push(path.strip_prefix(d).unwrap().display().to_string());
        }
    }
    out
}
