//! What an SPL meter does with the calibrations stored: one made with another mic or on
//! another input gives no level.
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
    _b: FakeBackend,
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
        Self {
            h,
            c,
            sub,
            d,
            _b: b,
        }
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
    up.stop();
}
