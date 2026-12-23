//! An SPL meter's log is of one input at one sensitivity: another calibration or another
//! input starts a new log and new meter intervals, a restart or a reopen with the same one
//! carries on, and a calibration made with another mic or on another input gives no level.
#![allow(clippy::unwrap_used)]

use crate::common;
use crate::rig_meas::{rig_meter, start};

use std::path::Path;
use std::time::{Duration, Instant};

use ac2_audio::{FakeBackend, FakeDriver};
use ac2_proto::Command;
use ac2_proto::frame::{FrameData, LeqFlags, LeqFrame, SplFrame};
use ac2_proto::model::*;
use ac2_proto::units::{Db, DbSpl, Dbfs, Hz, MeasId, Seconds, WallNs};
use ac2d::Handle;
use common::*;

const T: Duration = Duration::from_secs(10);
const M: MeasId = MeasId(1);

/// A sensitivity of `sens` dB SPL at 0 dBFS for `mic` on the fake device's input `ch`.
fn cal(ch: u16, mic: &str, sens: f64) -> CalEntry {
    CalEntry {
        key: CalKey {
            device: DeviceId("fake".into()),
            channel: ch,
            mic: mic.into(),
        },
        spl: SplCal {
            sensitivity: Db(sens),
            method: CalMethod::Acoustic {
                calibrator_level: DbSpl(94.0),
            },
            freq: Hz(1000.0),
            measured: Dbfs(94.0 - sens),
            calibrated_at: WallNs(1_790_000_000_000_000_000),
        },
    }
}

fn mic_on(ch: u16, mic: &str) -> InputSetup {
    InputSetup {
        channel: ch,
        kind: InputKind::Mic {
            mic: Some(mic.into()),
            curve: CurveChoice::NotChosen,
        },
        pair: None,
    }
}

/// The calibration store as the daemon writes it.
fn store(dir: &Path, cals: &[CalEntry], inputs: &[InputSetup]) {
    let json = serde_json::json!({
        "format": "ac2-calibrations",
        "version": 5,
        "sensitivities": cals,
        "lines": [],
        "mics": [],
        "inputs": inputs,
        "pairs": [],
    });
    std::fs::write(
        dir.join("calibrations.json"),
        serde_json::to_vec(&json).unwrap(),
    )
    .unwrap();
}

/// A meter with a 60 s window limited to 60 dB SPL.
fn limited(input: u16) -> MeasConfig {
    let mut m = rig_meter("Stage");
    if let MeasKind::Spl { config } = &mut m.kind {
        config.input = input;
        config.leq = LeqConfig {
            windows: vec![LeqWindow {
                cue: None,
                duration: Seconds(60.0),
                weighting: Weighting::Z,
                limit: Some(DbSpl(60.0)),
                warn_margin: Db(3.0),
            }],
            horizon: Seconds(60.0),
            peaks: Default::default(),
        };
    }
    m
}

struct Up {
    h: Handle,
    c: Client,
    sub: Sub,
    d: FakeDriver,
    b: FakeBackend,
}

impl Up {
    fn new(name: &str, dir: &Path) -> Self {
        let (h, b) = start(name, dir);
        let (mut c, sub) = connect(&h, &[b"d/1/"]);
        if c.state().measurements.is_empty() {
            c.ok(Command::MeasCreate { config: limited(1) });
            c.ok(Command::MeasStart { meas: M });
        }
        c.ok(Command::StreamOpen {
            config: stream(false),
        });
        let d = driver(&b);
        Self { h, c, sub, d, b }
    }

    fn log(&mut self, which: SplLogWhich) -> SplLogPage {
        self.c.spl_log_page(Command::SplLogGet {
            meas: M,
            log: which,
            from: 0,
            max: 10_000,
        })
    }

    fn current(&mut self) -> SplLogPage {
        self.log(SplLogWhich::Current)
    }

    /// Meters until the current log holds `rows` rows.
    fn meter_to(&mut self, rows: u64) {
        let deadline = Instant::now() + T;
        while self.current().total < rows {
            assert!(Instant::now() < deadline, "the meter never logged");
            run(&mut self.d, 0.5);
        }
    }

    fn frame<T>(&mut self, pick: impl Fn(&FrameData) -> Option<T>) -> T {
        let deadline = Instant::now() + T_FRAME;
        loop {
            run(&mut self.d, 0.25);
            let mut got = None;
            self.sub.frame(Duration::from_millis(100), |f| {
                got = pick(&f.data);
                got.is_some()
            });
            if let Some(g) = got {
                return g;
            }
            assert!(Instant::now() < deadline, "no such frame");
        }
    }

    fn leq(&mut self, ok: impl Fn(&LeqFrame) -> bool) -> LeqFrame {
        self.frame(|d| match d {
            FrameData::Leq(l) if ok(l) => Some((**l).clone()),
            _ => None,
        })
    }

    fn spl(&mut self, ok: impl Fn(&SplFrame) -> bool) -> SplFrame {
        self.frame(|d| match d {
            FrameData::Spl(l) if ok(l) => Some(l.clone()),
            _ => None,
        })
    }

    fn set_mic(&mut self, row: InputSetup) {
        self.c.ok(Command::StreamInputs {
            inputs: vec![row],
            pairs: Vec::new(),
        });
    }

    /// The current log holds only rows at `sens`, the previous one only rows at `was`.
    fn split(&mut self, was: Option<f64>, sens: Option<f64>) {
        let all = |p: &SplLogPage, want: Option<f64>| {
            assert!(!p.rows.is_empty());
            let got: Vec<_> = p.rows.iter().map(|r| r.sensitivity.map(|s| s.0)).collect();
            assert!(got.iter().all(|g| *g == want), "{want:?}: {got:?}");
        };
        let (now, before) = (self.current(), self.log(SplLogWhich::Previous));
        all(&now, sens);
        all(&before, was);
        assert_ne!(now.started_at, before.started_at);
    }

    fn set_input(&mut self, input: u16) {
        let m = self.c.state().measurements[0].clone();
        self.c.ok(Command::MeasUpdate {
            meas: M,
            base: m.edit_rev,
            config: limited(input),
        });
    }

    fn judgement(&mut self) -> LeqJudgement {
        self.c.state().spl_logs[0].windows[0].judgement
    }

    fn stop(self) {
        drop((self.c, self.sub));
        shutdown_driving(self.h, Some(self.d));
    }
}

const T_FRAME: Duration = Duration::from_secs(10);

/// M30 is calibrated on input 1 and the ECM on input 2. The ECM on input 1 borrows neither:
/// dBFS in the frames and the log, and the limit is not judged. Calibrated there, it reads
/// dB SPL.
#[test]
fn a_borrowed_calibration_gives_no_level_and_judges_no_limit() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    store(
        dir,
        &[cal(1, "M30", 120.0), cal(2, "ECM", 110.0)],
        &[mic_on(1, "ECM")],
    );
    let mut up = Up::new("cal-borrowed", dir);
    up.meter_to(2);
    let f = up.leq(|l| l.meta.logged >= 2);
    assert_eq!(f.meta.scale, LevelScale::Dbfs);
    assert_eq!(f.meta.cal, CalStatus::Uncalibrated);
    assert!(!f.flags[0].contains(LeqFlags::JUDGED), "{:?}", f.flags);
    let s = up.spl(|_| true);
    assert_eq!(s.meta.scale, LevelScale::Dbfs);
    assert_eq!(up.judgement(), LeqJudgement::NotCalibrated);
    assert!(up.current().rows.iter().all(|r| r.sensitivity.is_none()));
    // The mic that was calibrated on this input.
    up.set_mic(mic_on(1, "M30"));
    let s = up.spl(|s| s.meta.scale == LevelScale::DbSpl);
    assert!(matches!(s.meta.cal, CalStatus::Verified { .. }));
    // A first calibration is another sensitivity than none.
    up.meter_to(2);
    up.split(None, Some(120.0));
    up.stop();
}

/// Another sensitivity in force while the meter runs: a new log, the old one kept on disk,
/// and the interval and the windows measured only since.
#[test]
fn another_sensitivity_starts_a_new_log_and_new_intervals() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    store(
        dir,
        &[cal(1, "M30", 120.0), cal(1, "ECM", 110.0)],
        &[mic_on(1, "M30")],
    );
    let mut up = Up::new("cal-another", dir);
    up.meter_to(12);
    let f = up.leq(|l| l.meta.logged >= 12);
    let before = f.leq[0];
    let long = up.spl(|s| s.meta.duration.0 > 10.0).meta.duration.0;

    up.set_mic(mic_on(1, "ECM"));
    up.spl(|s| s.meta.duration.0 < long / 2.0);
    up.meter_to(3);
    up.split(Some(120.0), Some(110.0));
    let f = up.leq(|l| l.meta.logged >= 3 && l.meta.logged < 10);
    assert!(f.measured[0] < 10.0, "{:?}", f.measured);
    // The same sound 10 dB of sensitivity lower.
    assert!(
        (f.leq[0] - (before - 10.0)).abs() < 0.5,
        "{} {before}",
        f.leq[0]
    );
    let deadline = Instant::now() + T;
    while kept_logs(dir) == 0 {
        assert!(Instant::now() < deadline, "the ended log is not on disk");
        run(&mut up.d, 1.0);
    }
    up.stop();
}

/// Another input of the same sensitivity is another sound: a new log, running or without a
/// stream.
#[test]
fn another_input_starts_a_new_log() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    store(
        dir,
        &[cal(0, "ECM", 120.0), cal(1, "M30", 120.0)],
        &[mic_on(0, "ECM"), mic_on(1, "M30")],
    );
    let mut up = Up::new("cal-input", dir);
    up.meter_to(3);
    let first = up.current().started_at;
    up.set_input(0);
    up.meter_to(2);
    up.split(Some(120.0), Some(120.0));
    assert_eq!(up.log(SplLogWhich::Previous).started_at, first);

    let second = up.current().started_at;
    up.c.ok(Command::StreamClose);
    up.set_input(1);
    let now = up.current();
    assert_eq!(now.total, 0, "rows of the other input");
    assert_ne!(now.started_at, second);
    assert_eq!(up.log(SplLogWhich::Previous).started_at, second);
    up.stop();
}

/// The same calibration after a reopened stream and after a restart: the log goes on. The
/// log's file rounds the sensitivity, which must not read as another one.
#[test]
fn the_same_calibration_carries_the_log_on() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    store(dir, &[cal(1, "M30", 120.023_456_7)], &[mic_on(1, "M30")]);
    let mut up = Up::new("cal-same-a", dir);
    up.meter_to(3);
    let first = up.current().started_at;
    up.c.ok(Command::StreamClose);
    up.c.ok(Command::StreamOpen {
        config: stream(false),
    });
    up.d = driver(&up.b);
    // Naming the input's mic again changes nothing either.
    up.set_mic(mic_on(1, "M30"));
    let n = up.current().total;
    up.meter_to(n + 3);
    assert_eq!(up.current().started_at, first);
    up.stop();

    let mut up = Up::new("cal-same-b", dir);
    let n = up.current().total;
    assert!(n >= 3, "{n} rows read back");
    up.meter_to(n + 3);
    assert_eq!(up.current().started_at, first);
    let none = up.c.call(Command::SplLogGet {
        meas: M,
        log: SplLogWhich::Previous,
        from: 0,
        max: 1,
    });
    assert!(none.is_err(), "a log was ended: {none:?}");
    up.stop();
}

/// Logs set aside as they ended: a daemon never deletes one.
fn kept_logs(dir: &Path) -> usize {
    std::fs::read_dir(dir.join("rig-logs.unnamed-files")).map_or(0, |d| {
        d.flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".csv.ended-"))
            .count()
    })
}
