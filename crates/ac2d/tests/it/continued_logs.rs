//! A meter's SPL and band logs holding a row of every clock a row states, put where its
//! autosaved logs are: restored and continued across a cut, the new run placed by the gap
//! the clocks give.
#![allow(clippy::unwrap_used)]

use crate::common;

use std::path::Path;

use ac2_proto::model::*;
use ac2_proto::units::*;
use ac2d::{Daemon, WallShift};
use common::*;

/// One row of every clock a log row states.
fn log_rows() -> (Vec<SplLogRow>, Vec<ac2_traces::band_log::BandLogRow>) {
    let clocks = [
        LogClock::CORRECTED,
        LogClock::NOT_CORRECTED,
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
            sensitivity: None,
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
            sensitivity: None,
        })
        .collect();
    (spl, bands)
}

/// The SPL and band logs of [`log_rows`], as this build writes them.
fn log_texts() -> (String, String) {
    use ac2_proto::spl_log::{self, SplLogInfo};
    use ac2_traces::band_log;
    let info = SplLogInfo {
        meas: MeasId(1),
        name: "FOH".into(),
        input: 0,
        mic: None,
        curve: ac2_proto::model::LogCurve::None,
        zone: "Europe/Helsinki".into(),
        started: WallNs(1_795_867_200_000_000_000),
    };
    let (spl_rows, band_rows) = log_rows();
    (
        spl_log::export_csv(&info, &spl_rows),
        band_log::export_csv(&info, &band_rows),
    )
}

/// Seconds between the log's last row and the restore.
const CUT_S: u64 = 600;

/// An SPL log, band log and a `.mark` beside them, put where a meter's autosaved logs are,
/// are what the daemon restores and continues: nothing set aside, the rows read back as
/// written, the new run's index above them by the gap the clocks give
/// (the last row's system time not stated and the new run's are one time base), the same files
/// appended to.
#[test]
fn a_log_of_every_clock_is_restored_and_continued() {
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

    // A band meter's autosave, whose log files those of `log_texts` then stand in for.
    let (h, backend) = start("continued-seed", "boot-seed", &WallShift::new(0));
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
    let (spl_text, band_text) = log_texts();
    std::fs::write(&spl_file, spl_text).unwrap();
    std::fs::write(&band_file, band_text).unwrap();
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
    let (h, backend) = start("continued", "boot-new", &WallShift::new(at_ms - now_ms));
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

    // The same files, appended to: the rows put there first, then the new run's.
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

/// What a restore of a log after the cut gave: the log's rows, the new run's
/// first row, the clocks the new boot read, and a `leq` frame of the new run.
struct Continued {
    rows: Vec<SplLogRow>,
    first: SplLogRow,
    clocks: Clocks,
    leq: ac2_proto::frame::LeqFrame,
}

/// The SPL and band logs of [`log_texts`] cut to their first `keep` rows, with a `.mark` beside
/// them, put where a meter's autosaved logs are and restored `CUT_S` after the last row by
/// a daemon on `next`'s clocks, which meters until the new run has a few rows.
fn continue_log(name: &str, keep: usize, next: NextBoot) -> Continued {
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
    let cut = |text: &str, to: &Path| {
        let head = text.lines().take_while(|l| l.starts_with('#')).count();
        // The column line, then the rows.
        let lines: Vec<&str> = text.lines().take(head + 1 + keep).collect();
        std::fs::write(to, lines.join("\n") + "\n").unwrap();
    };
    let (spl_text, band_text) = log_texts();
    cut(&spl_text, &spl_file);
    cut(&band_text, &band_file);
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

/// A log whose last row's system time is corrected, restored on a boot synchronised before the
/// meter starts: one time base, so the gap is known, and the windows longer than the cut
/// refill with the logged row, its level energy-averaged with the new run's.
#[test]
fn a_synced_log_continues_on_a_synced_boot() {
    let c = continue_log("continued-synced", 1, NextBoot::Synced);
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
    // 1, 5 and 10 min hold the new run alone; 30 and 60 min the logged second too.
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

/// A log whose last row's system time is corrected, restored on a boot whose clock rests on the
/// RTC alone: the two times rest on different clocks, so the gap is unknown and every
/// window starts over.
#[test]
fn a_synced_log_starts_over_on_an_rtc_boot() {
    let c = continue_log("continued-rtc", 1, NextBoot::Rtc);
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
