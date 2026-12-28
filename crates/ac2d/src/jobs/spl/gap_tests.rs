//! A remote input's missing samples in the SPL meter: lost time, never silence.

use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};

use ac2_audio::BlockFlags;
use ac2_proto::model::{LeqConfig, PeakWeighting, SplConfig, TimeWeighting, Weighting};
use ac2_proto::units::{MeasId, Rev, StreamEpoch};

use super::{LeqSetup, Spl};
use crate::calstore::InputCal;
use crate::fanout::Block;
use crate::jobs::{Analysis, JobCtx};
use crate::leq_log::{self, LeqLog};

pub(super) const FS: u32 = 48_000;
pub(super) const BLOCK: u32 = 480;

fn spl(log: &leq_log::SharedLog) -> Spl {
    spl_with(
        log,
        LeqConfig::default_windows(Weighting::A),
        Arc::new(AtomicU64::new(0)),
    )
}

/// An SPL meter on input 0 logging to `log`, with windows `leq`, its stream having captured
/// up to `captured`.
pub(super) fn spl_with(log: &leq_log::SharedLog, leq: LeqConfig, captured: Arc<AtomicU64>) -> Spl {
    let (to_control, _) = std::sync::mpsc::channel();
    Spl::new(
        JobCtx {
            meas: MeasId(1),
            cfg: SplConfig {
                cue: None,
                bands: None,
                input: 0,
                weighting: Weighting::Z,
                time_weighting: TimeWeighting::Fast,
                peak_weighting: PeakWeighting::Z,
                leq,
                position: None,
            },
            config_rev: Rev(1),
            epoch: StreamEpoch(1),
        },
        FS,
        0,
        InputCal::none(),
        LeqSetup {
            log: Arc::clone(log),
            to_control,
            judgements: Vec::new(),
            peak_judgements: [ac2_proto::model::LeqJudgement::NoLimit; 2],
            host: std::sync::Arc::new(crate::hostclock::HostClock::stated(
                ac2_proto::model::SystemClock::NotStated,
                ac2_proto::model::RtcState::NotRead,
                crate::config::LocalClock::Host,
            )),
        },
        captured,
    )
    .expect("spl")
}

/// A 997 Hz sine at `amp` from sample `start`; the second half of every other block never
/// arrived (zeros, marked missing).
pub(super) fn block(start: u64, amp: f32, gap: bool) -> Block {
    let mut data: Vec<f32> = (0..BLOCK)
        .map(|i| {
            let t = (start + u64::from(i)) as f64 / f64::from(FS);
            amp * (2.0 * std::f64::consts::PI * 997.0 * t).sin() as f32
        })
        .collect();
    let mut b = Block::new(start, BLOCK, 1, BlockFlags::NONE, 0, Vec::new());
    if gap {
        for f in BLOCK / 2..BLOCK {
            data[f as usize] = 0.0;
            b.marks.gap(0, f);
        }
    }
    b.data = data;
    b.compute_stats();
    b
}

#[test]
fn missing_remote_samples_are_lost_time_not_silence() {
    let log: leq_log::SharedLog = Arc::new(Mutex::new(LeqLog::default()));
    let mut s = spl(&log);
    let blocks = 3 * FS / BLOCK;
    for n in 0..blocks {
        let start = u64::from(n * BLOCK);
        let mut b = block(start, 0.1, n % 2 == 1);
        b.wall_ns = 1_000_000_000 + start * 1_000_000_000 / u64::from(FS);
        s.push(&b);
    }
    let rows = leq_log::lock(&log).rows();
    assert!(rows.len() >= 2, "{rows:?}");
    for r in &rows[1..] {
        // A quarter of each second went missing; what was measured reads the sine's level.
        assert!((r.measured.0 - 0.75).abs() < 0.01, "{r:?}");
        assert!((r.lzeq.0 + 20.0).abs() < 0.2, "{r:?}");
    }
}

/// While a remote input's rig is not heard its calibration is not known: nothing is logged,
/// and the interval and the log carry on when it is heard again with the same one. Another
/// one starts the interval over, and no second at it goes into the old log.
#[test]
fn an_unheard_rig_pauses_the_log_and_the_same_calibration_carries_on() {
    use crate::leq_log::{Basis, LogHead, LogInput};
    let at = |sens: f64| InputCal {
        sensitivity: Some(sens),
        ..InputCal::none()
    };
    let log: leq_log::SharedLog = Arc::new(Mutex::new(LeqLog::default()));
    let basis = Basis {
        input: LogInput::Remote(ac2_proto::units::RigId(7), 0),
        sensitivity: Some(120.0),
    };
    let head = LogHead {
        input: 0,
        mic: None,
        curve: ac2_proto::model::LogCurve::None,
    };
    leq_log::lock(&log).set_basis(basis, head);
    let mut s = spl(&log);
    s.set_cal(InputCal::unknown());
    let mut n = 0;
    let mut push = |s: &mut Spl, seconds: u32| {
        for _ in 0..seconds * FS / BLOCK {
            let start = u64::from(n * BLOCK);
            let mut b = block(start, 0.1, false);
            b.wall_ns = 1_000_000_000 + start * 1_000_000_000 / u64::from(FS);
            s.push(&b);
            n += 1;
        }
        leq_log::lock(&log).rows().len()
    };
    let known = push(&mut s, 2);
    assert_eq!(known, 0);
    s.set_cal(at(120.0));
    assert_eq!(push(&mut s, 3), 3);
    s.set_cal(InputCal::unknown());
    assert_eq!(push(&mut s, 2), 3);
    s.set_cal(at(120.0));
    assert_eq!(push(&mut s, 2), 5);
    let whole = s.spl_frame().meta.duration.0;
    assert!(whole > 6.0, "{whole}");
    s.set_cal(at(110.0));
    assert_eq!(push(&mut s, 2), 5);
    let since = s.spl_frame().meta.duration.0;
    assert!(since < 2.5, "{since}");
}

/// The mic curve of an unheard rig stands as its sensitivity does: heard again with the same
/// one the interval carries on, with another it starts over.
#[test]
fn an_unheard_rigs_mic_curve_stands() {
    let curve = |gain: f64| {
        let c = ac2_core::mic_curve::MicCurve::from_points(&[(20.0, 0.0), (8000.0, gain)]);
        InputCal {
            correction: Some(Arc::new(c.expect("a curve").normalised(20.0))),
            ..InputCal::none()
        }
    };
    let log: leq_log::SharedLog = Arc::new(Mutex::new(LeqLog::default()));
    let mut s = spl(&log);
    let mut n = 0;
    let mut meter = |s: &mut Spl| {
        for _ in 0..2 * FS / BLOCK {
            s.push(&block(u64::from(n * BLOCK), 0.1, false));
            n += 1;
        }
        s.spl_frame().meta.duration.0
    };
    s.set_cal(curve(3.0));
    meter(&mut s);
    s.set_cal(InputCal::unknown());
    let long = meter(&mut s);
    assert!(long > 3.5, "{long}");
    s.set_cal(curve(3.0));
    assert!(meter(&mut s) > long);
    s.set_cal(InputCal::unknown());
    s.set_cal(curve(4.0));
    let since = meter(&mut s);
    assert!(since < 2.5, "{since}");
}
