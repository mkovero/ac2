//! A transfer job between two rigs on synthetic audio, in audio time: the clock gate's
//! hold and relock, the finder kept over a remote gap, a slip moving the delay, the late cue.

use std::sync::mpsc::{Receiver, channel};

use ac2_audio::BlockFlags;
use ac2_proto::model::{StaleAge, StaleRange, StopWhy, TransferConfig};
use ac2_proto::units::{MeasId, Rev, StreamEpoch, WallNs};

use super::*;
use crate::conv::FindBand;
use crate::jobs::cross_rig::{ClockGate, CrossEvent};
use crate::jobs::{Analysis, JobCmd, JobCtx};

const FS: u32 = 48_000;
const BLOCK: usize = 4800;
/// Column 0: this rig's reference; column 1: the remote measurement input.
const REMOTE: u16 = 1;
/// The remote rig.
const B: ac2_proto::units::RigId = ac2_proto::units::RigId(2);

struct Rig {
    job: Transfer,
    rx: Receiver<ControlMsg>,
    /// White noise, the reference, long enough for any test.
    noise: Vec<f32>,
    at: u64,
    /// The measurement's arrival, samples.
    delay: usize,
    /// An earlier, weaker arrival (an ambiguous path): samples, gain.
    echo: Option<(usize, f32)>,
    /// Messages to the control thread, as read.
    msgs: Vec<ControlMsg>,
    /// The next block is silent on both channels (no estimate from its window).
    silent: bool,
}

fn noise(n: usize, mut x: u64) -> Vec<f32> {
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x as f64 / u64::MAX as f64 * 2.0 - 1.0) as f32 * 0.5
        })
        .collect()
}

fn rig(delay: usize, tracking: bool, cross: bool) -> Rig {
    let (tx, rx) = channel();
    let d = Delay {
        meas: MeasId(3),
        rev: Rev(1),
        applied: Seconds(delay as f64 / f64::from(FS)),
        applied_samples: delay as f64,
        nudged: Seconds(0.0),
        nudged_samples: 0.0,
        tracking,
        awaiting_pick: false,
        without_stated_latency: None,
    };
    let job = Transfer::new(
        JobCtx {
            meas: MeasId(3),
            cfg: TransferConfig::with_inputs(0, REMOTE),
            config_rev: Rev(1),
            epoch: StreamEpoch(1),
        },
        FS,
        (0, 1),
        &d,
        tx,
        None,
        cross,
    )
    .expect("a transfer job");
    Rig {
        job,
        rx,
        noise: noise(FS as usize * 200, 7),
        at: 0,
        delay,
        echo: None,
        msgs: Vec::new(),
        silent: false,
    }
}

impl Rig {
    /// The next block, its remote column marked by `mark`.
    fn block(&mut self, mark: impl Fn(&mut crate::remote::ColumnMarks)) {
        let mut data = Vec::with_capacity(BLOCK * 2);
        for i in 0..BLOCK {
            let n = self.at as usize + i;
            let r = self.noise[n % self.noise.len()];
            let at = |d: usize| {
                n.checked_sub(d)
                    .map_or(0.0, |k| self.noise[k % self.noise.len()])
            };
            let m = at(self.delay) + self.echo.map_or(0.0, |(e, g)| g * at(e));
            let g = if self.silent { 0.0 } else { 1.0 };
            data.push(g * r);
            data.push(g * m);
        }
        let wall = self.at * 1_000_000_000 / u64::from(FS);
        let mut b = Block::new(self.at, BLOCK as u32, 2, BlockFlags::NONE, wall, data);
        mark(&mut b.marks);
        self.job.push(&b);
        self.at += BLOCK as u64;
    }

    fn run(&mut self, seconds: f64) {
        let n = (seconds * f64::from(FS) / BLOCK as f64).round() as usize;
        for _ in 0..n {
            self.block(|_| {});
        }
    }

    fn gate(&mut self, g: ClockGate) {
        self.job.command(JobCmd::Clocks(g));
    }

    /// The cross-rig events sent since the last call.
    fn events(&mut self) -> Vec<CrossEvent> {
        self.msgs.extend(self.rx.try_iter());
        let (out, keep) = std::mem::take(&mut self.msgs)
            .into_iter()
            .partition::<Vec<_>, _>(|m| matches!(m, ControlMsg::CrossRig { .. }));
        self.msgs = keep;
        out.into_iter()
            .filter_map(|m| match m {
                ControlMsg::CrossRig { event, .. } => Some(event),
                _ => None,
            })
            .collect()
    }

    /// The tracked delays sent since the last call.
    fn tracked(&mut self) -> Vec<f64> {
        self.msgs.extend(self.rx.try_iter());
        let (out, keep) = std::mem::take(&mut self.msgs)
            .into_iter()
            .partition::<Vec<_>, _>(|m| matches!(m, ControlMsg::DelayTracked { .. }));
        self.msgs = keep;
        out.into_iter()
            .filter_map(|m| match m {
                ControlMsg::DelayTracked { samples, .. } => Some(samples),
                _ => None,
            })
            .collect()
    }

    /// What the control thread does with a tracked delay: sends it back.
    fn apply(&mut self, samples: f64) {
        self.job.command(JobCmd::SetDelay {
            samples,
            seconds: samples / f64::from(FS),
            nudged_samples: 0.0,
            rev: Rev(2),
            resume: false,
        });
    }
}

const NOT_LOCKED_40: ClockGate = ClockGate::Stop {
    why: StopWhy::NotLocked,
    window_s: 40.0,
};

const NOT_LOCKED_60: ClockGate = ClockGate::Stop {
    why: StopWhy::NotLocked,
    window_s: 60.0,
};

#[test]
fn nothing_averages_before_the_clocks_agree() {
    let mut r = rig(480, false, true);
    r.run(2.0);
    assert!(
        r.job.capture().is_none(),
        "no result while measuring clocks"
    );
    r.gate(ClockGate::Run);
    r.run(3.0);
    assert!(r.job.capture().is_some());
    // The first agreement is a start, not a relock.
    assert!(r.events().is_empty());
}

#[test]
fn a_stop_holds_the_result_from_before_the_failed_window_or_nothing() {
    let mut r = rig(480, false, true);
    r.gate(ClockGate::Run);
    // Kept at 20 s and 40 s; the 40 s window failing at 50 s began at 10 s: nothing kept
    // before it.
    r.run(50.0);
    r.gate(NOT_LOCKED_40);
    assert!(matches!(
        r.events()[..],
        [CrossEvent::Stopped { held: false }]
    ));
    assert!(r.job.capture().is_none(), "nothing from before the failure");

    let mut r = rig(480, false, true);
    r.gate(ClockGate::Run);
    // Kept at 20, 40 and 60 s; failing at 65 s over 40 s: the result at 20 s stands.
    r.run(65.0);
    r.gate(NOT_LOCKED_40);
    assert!(matches!(
        r.events()[..],
        [CrossEvent::Stopped { held: true }]
    ));
    let held = r.job.capture().expect("the held result");
    // Stopped: the audio of the stop changes nothing shown.
    r.delay += 48;
    r.run(5.0);
    // NaN columns compare unequal; their printout does not.
    let shown = r.job.capture().map(|c| format!("{:?}", c.1));
    assert_eq!(shown, Some(format!("{:?}", held.1)));

    // Kept at 20 s and seen 50 s later: the curve and a math's operand say so of every
    // column. A capture of it is dated by its own audio instead.
    let stale_of = |r: Option<(StampArgs, FrameData)>| match r.expect("a result").1 {
        FrameData::Tf(f) => f.meta.stale,
        d => panic!("{d:?}"),
    };
    let own = held.0.wall_ns;
    let hz = |i: Option<&f64>| Hz(*i.expect("columns"));
    let f = r.job.grid.frequencies();
    let whole = vec![StaleRange {
        lo_hz: hz(f.first()),
        hi_hz: hz(f.last()),
        age: StaleAge::Since {
            newest: WallNs(own),
        },
    }];
    assert_eq!(stale_of(r.job.curve()), whole);
    assert_eq!(stale_of(r.job.operand()), whole);
    assert_eq!(stale_of(r.job.capture()), []);
    // Running again it is a live result: nothing of it is marked.
    r.gate(ClockGate::Run);
    r.run(3.0);
    assert_eq!(stale_of(r.job.curve()), []);
}

#[test]
fn a_pull_relocks_tracking_from_the_held_delay() {
    let mut r = rig(480, true, true);
    r.gate(ClockGate::Run);
    r.run(8.0);
    r.tracked();
    r.gate(NOT_LOCKED_40);
    r.events();
    // The clocks slid 1 ms apart while not locked (a crystal fallback keeps what it slid).
    r.delay += 48;
    r.run(6.0);
    assert!(
        r.tracked().is_empty(),
        "tracking observes nothing while stopped"
    );
    r.gate(ClockGate::Run);
    r.run(8.0);
    let moved = r.tracked();
    assert_eq!(
        moved.iter().map(|d| d.round() as i64).collect::<Vec<_>>(),
        vec![528]
    );
    let ev = r.events();
    let relocked = ev
        .iter()
        .find_map(|e| match e {
            CrossEvent::Relocked { was, now } => Some((*was, *now)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("relocked: {ev:?}"));
    assert_eq!(relocked.0, 480.0);
    assert_eq!(relocked.1.round(), 528.0);
}

#[test]
fn a_relock_on_an_unmoved_delay_is_still_reported() {
    let mut r = rig(480, true, true);
    r.gate(ClockGate::Run);
    r.run(6.0);
    r.gate(ClockGate::Stop {
        why: StopWhy::CantTell,
        window_s: 0.0,
    });
    r.run(2.0);
    r.gate(ClockGate::Run);
    r.run(8.0);
    let ev = r.events();
    assert!(
        ev.iter()
            .any(|e| matches!(e, CrossEvent::Relocked { was, now } if *was == 480.0 && (now - 480.0).abs() < 1.0)),
        "{ev:?}"
    );
}

#[test]
fn an_ambiguous_relock_asks_the_operator() {
    let mut r = rig(480, true, true);
    r.gate(ClockGate::Run);
    r.run(6.0);
    r.gate(NOT_LOCKED_40);
    // A weaker arrival ahead of the strong one: which is the first is the operator's call.
    r.echo = Some((280, 10f32.powf(-12.3 / 20.0)));
    r.run(2.0);
    r.gate(ClockGate::Run);
    r.run(12.0);
    let ev = r.events();
    assert!(
        ev.iter()
            .any(|e| matches!(e, CrossEvent::RelockAmbiguous(_))),
        "{ev:?}"
    );
    assert!(r.job.finder.paused(), "tracking waits for the pick");
}

#[test]
fn tracking_off_says_find_it_again() {
    let mut r = rig(480, false, true);
    r.gate(ClockGate::Run);
    r.run(2.0);
    r.gate(NOT_LOCKED_40);
    r.run(1.0);
    r.gate(ClockGate::Run);
    let ev = r.events();
    assert!(
        matches!(ev[..], [CrossEvent::Stopped { .. }, CrossEvent::FindAgain]),
        "{ev:?}"
    );
}

#[test]
fn a_remote_gap_restarts_the_averages_but_keeps_the_finder() {
    let mut r = rig(480, false, false);
    r.run(6.0);
    r.block(|m| {
        for f in 100..200 {
            m.gap(REMOTE, f);
        }
    });
    // The history survived the gap: a find right after has its audio.
    r.job.command(JobCmd::Find {
        token: 1,
        band: FindBand::Auto,
        observation: None,
    });
    let found =
        r.rx.try_iter()
            .find_map(|m| match m {
                ControlMsg::DelayFound { result, .. } => Some(result),
                _ => None,
            })
            .expect("a finding");
    let pick = (*found).expect("valid").ran().pick().map(|p| p.delay);
    assert_eq!(pick, Some(480));
    assert!(
        r.job.discontinuity_until > r.at - BLOCK as u64,
        "the restart is flagged"
    );
}

#[test]
fn a_slip_moves_the_delay_by_exactly_the_slip() {
    let mut r = rig(480, false, true);
    r.gate(ClockGate::Run);
    r.run(1.0);
    r.events();
    // The remote map moved 235 samples later: the measurement arrives that much later.
    r.delay += 235;
    r.block(|m| m.slip(REMOTE, 235));
    assert_eq!(r.job.delay_samples, 715.0);
    let ev = r.events();
    assert!(
        matches!(ev[..], [CrossEvent::Slipped { by: 235 }]),
        "{ev:?}"
    );

    // On the reference side the arrival moves against the slip.
    let (tx, _rx) = channel();
    let d = Delay {
        meas: MeasId(3),
        rev: Rev(1),
        applied: Seconds(0.01),
        applied_samples: 480.0,
        nudged: Seconds(0.0),
        nudged_samples: 0.0,
        tracking: false,
        awaiting_pick: false,
        without_stated_latency: None,
    };
    let mut job = Transfer::new(
        JobCtx {
            meas: MeasId(4),
            cfg: TransferConfig::with_inputs(REMOTE, 0),
            config_rev: Rev(1),
            epoch: StreamEpoch(1),
        },
        FS,
        (1, 0),
        &d,
        tx,
        None,
        true,
    )
    .expect("a transfer job");
    let quiet = |start: u64| Block::new(start, 64, 2, BlockFlags::NONE, 0, vec![0.0; 128]);
    job.push(&quiet(0));
    let mut b = quiet(64);
    b.marks.slip(REMOTE, 100);
    job.push(&b);
    assert_eq!(job.delay_samples, 380.0);
}

#[test]
fn late_twice_in_a_settle_span_raises_the_cue() {
    let mut r = rig(480, false, true);
    r.gate(ClockGate::Run);
    r.run(1.0);
    r.events();
    // Lost packets leave gaps a larger link offset would not fill: no cue.
    r.block(|m| m.gap(REMOTE, 0));
    r.run(1.0);
    r.block(|m| m.gap(REMOTE, 0));
    // The gaps are counted all the same, a second apart each told.
    let ev = r.events();
    assert!(
        matches!(
            ev[..],
            [
                CrossEvent::Gaps(Some((1, 1))),
                CrossEvent::Gaps(Some((2, 2)))
            ]
        ),
        "{ev:?}"
    );
    let late = |m: &mut crate::remote::ColumnMarks| {
        m.gap(REMOTE, 0);
        m.late(REMOTE);
    };
    r.block(late);
    r.run(1.0);
    r.block(late);
    let ev: Vec<_> = r
        .events()
        .into_iter()
        .filter(|e| !matches!(e, CrossEvent::Gaps(_)))
        .collect();
    assert!(matches!(ev[..], [CrossEvent::Late(true)]), "{ev:?}");
}

#[test]
fn the_tracked_delay_drifting_steadily_is_a_cue() {
    // Two crystals 1.5 ppm apart within the 2 ppm bound read Agree; the delay track shows
    // the rest: 0.09 ms a minute, a sample every 14 s at 48 kHz.
    let mut r = rig(480, true, true);
    r.gate(ClockGate::Run);
    let step_s = 1.0 / (1.5e-6 * f64::from(FS));
    let mut t = 0.0;
    let mut cue = None;
    while t < 130.0 {
        r.run(1.0);
        t += 1.0;
        r.delay = 480 + (t / step_s) as usize;
        for d in r.tracked() {
            r.apply(d);
        }
        for e in r.events() {
            if let CrossEvent::Drift(c) = e {
                cue = c;
            }
        }
    }
    let c = cue.expect("a drift cue");
    assert!((c * 1e3 - 0.09).abs() < 0.02, "{} ms/min", c * 1e3);
    // A stop ends the fit, and the cue with it: it is said off.
    r.gate(NOT_LOCKED_40);
    let ev = r.events();
    assert!(
        ev.iter().any(|e| matches!(e, CrossEvent::Drift(None))),
        "{ev:?}"
    );
}

/// Runs `seconds` of the arrival sliding at `ppm`, the delay never set; the last cue said.
fn sliding(r: &mut Rig, ppm: f64, seconds: usize) -> Option<f64> {
    let from = r.delay;
    let mut cue = None;
    for t in 1..=seconds {
        r.run(1.0);
        r.delay = from + (t as f64 * ppm * 1e-6 * f64::from(FS)) as usize;
        for e in r.events() {
            if let CrossEvent::Drift(c) = e {
                cue = c;
            }
        }
    }
    cue
}

/// With tracking off nothing else says that the applied delay goes stale: the drift is a
/// cue all the same, and the delay stays where the operator set it, here not even at the
/// arrival.
#[test]
fn a_drift_is_a_cue_with_tracking_off_and_moves_nothing() {
    let mut r = rig(480, false, true);
    r.apply(300.0);
    r.gate(ClockGate::Run);
    let c = sliding(&mut r, 1.5, 130).expect("a drift cue");
    assert!((c * 1e3 - 0.09).abs() < 0.02, "{} ms/min", c * 1e3);
    assert_eq!(r.tracked(), Vec::<f64>::new());
    assert_eq!(r.job.arrival(), 300.0);
    // Tracking on: the fit starts over on the tracked delay.
    r.job.command(JobCmd::Track { enabled: true });
    let ev = r.events();
    assert!(
        ev.iter().any(|e| matches!(e, CrossEvent::Drift(None))),
        "{ev:?}"
    );
}

/// A slip moves a watched arrival by a known count: no drift, and none is said.
#[test]
fn a_slip_is_no_drift_of_a_watched_arrival() {
    let mut r = rig(480, false, true);
    r.gate(ClockGate::Run);
    r.run(65.0);
    r.delay = 720;
    r.block(|m| m.slip(REMOTE, 240));
    r.run(65.0);
    let ev = r.events();
    assert!(
        !ev.iter().any(|e| matches!(e, CrossEvent::Drift(_))),
        "{ev:?}"
    );
    assert_eq!(r.job.finder.watched().map(f64::round), Some(720.0));
}

/// The operator's word that one clock runs both: the arrival is not watched for it.
#[test]
fn a_stated_clock_gives_no_drift_cue_with_tracking_off() {
    let mut r = rig(480, false, true);
    r.gate(ClockGate::RunStated);
    assert_eq!(sliding(&mut r, 5.0, 130), None);
    // Measured again without a stop between, it is.
    r.gate(ClockGate::Run);
    assert!(sliding(&mut r, 5.0, 130).is_some());
}

/// The newest result kept before audio `t` s, as `capture` stamps it, s.
fn held_at(r: &mut Rig) -> Option<f64> {
    r.job
        .capture()
        .map(|(stamp, _)| (stamp.audio_sample + 1) as f64 / f64::from(FS))
}

#[test]
fn a_stop_on_the_60_s_window_holds_a_result_from_before_it() {
    let mut r = rig(480, false, true);
    r.gate(ClockGate::Run);
    // Kept at 20, 40, 60 and 80 s. The 60 s window failing at 85 s, judged from a report
    // 2.5 s behind the job's audio, began at 22.5 s: the result at 20 s stands.
    r.run(85.0);
    r.gate(ClockGate::Stop {
        why: StopWhy::NotLocked,
        window_s: 62.5,
    });
    assert!(matches!(
        r.events()[..],
        [CrossEvent::Stopped { held: true }]
    ));
    // Stored, it is dated by its own audio, not by the stop's.
    let at = held_at(&mut r).expect("held");
    assert!((at - 20.0).abs() < 0.2, "held from {at} s");
    r.run(30.0);
    assert_eq!(held_at(&mut r), Some(at), "still dated by its own audio");
}

#[test]
fn a_longer_failed_window_after_a_stop_holds_an_older_result() {
    let mut r = rig(480, false, true);
    r.gate(ClockGate::Run);
    r.run(85.0);
    // Measured again (a re-anchor): the newest result stands.
    r.gate(ClockGate::Stop {
        why: StopWhy::Measuring,
        window_s: 2.0,
    });
    r.events();
    let first = held_at(&mut r).expect("held");
    assert!((first - 80.0).abs() < 0.2, "held from {first} s");
    // Then the 60 s window trips: what it covers was never right.
    r.run(5.0);
    r.gate(NOT_LOCKED_60);
    assert!(matches!(
        r.events()[..],
        [CrossEvent::Stopped { held: true }]
    ));
    let older = held_at(&mut r).expect("held");
    assert!((older - 20.0).abs() < 0.2, "held from {older} s");
    // A failure reaching further back than anything kept: nothing.
    r.run(10.0);
    r.gate(ClockGate::Stop {
        why: StopWhy::CantTell,
        window_s: 90.0,
    });
    assert!(matches!(
        r.events()[..],
        [CrossEvent::Stopped { held: false }]
    ));
    assert_eq!(held_at(&mut r), None);
}

#[test]
fn a_relock_says_tracked_again_only_on_the_delay_tracking_holds() {
    // The clocks slid 1 ms apart while stopped; after the release, one window without an
    // estimate falls between two that agree on the new arrival: tracking refuses that pair,
    // and the relock must not report the old delay as found again.
    let mut r = rig(480, true, true);
    r.gate(ClockGate::Run);
    r.run(8.0);
    r.tracked();
    r.gate(NOT_LOCKED_40);
    r.delay += 48;
    r.run(6.0);
    r.gate(ClockGate::Run);
    r.events();
    let mut relocked = None;
    for i in 0..60 {
        if (6..26).contains(&i) {
            r.silent = true;
        }
        r.block(|_| {});
        r.silent = false;
        for d in r.tracked() {
            r.apply(d);
        }
        for e in r.events() {
            if let CrossEvent::Relocked { now, .. } = e {
                relocked.get_or_insert(now);
            }
        }
    }
    let now = relocked.expect("relocked");
    assert!((now - 528.0).abs() < 1.0, "tracked again at {now}");
}

/// Each stage's bins frame as the job would form it now: blocks, and whether every element
/// is NaN.
fn stage_frames(job: &mut Transfer) -> Vec<(u64, bool)> {
    let shared = job.shared();
    let b = job.bins.as_mut().expect("at the bins resolution");
    (0..b.layout().stages.len())
        .map(|i| {
            let f = b.frame(i, &job.mtw, &shared);
            let nan = f
                .mag
                .iter()
                .chain(&f.phase)
                .chain(&f.coh)
                .all(|v| v.is_nan());
            (f.meta.blocks, nan)
        })
        .collect()
}

/// A stopped cross-rig job shows a kept snapshot, which no stage's average matches: every
/// stage says it holds nothing until the clocks agree again.
#[test]
fn a_stopped_cross_rig_job_shows_no_stage_bins() {
    let mut r = rig(480, false, true);
    let mut cfg = TransferConfig::with_inputs(0, REMOTE);
    cfg.resolution = ac2_proto::model::TransferResolution::Bins;
    let (tx, rx) = channel();
    r.rx = rx;
    r.job = Transfer::new(
        JobCtx {
            meas: MeasId(3),
            cfg,
            config_rev: Rev(1),
            epoch: StreamEpoch(1),
        },
        FS,
        (0, 1),
        &Delay {
            meas: MeasId(3),
            rev: Rev(1),
            applied: Seconds(480.0 / f64::from(FS)),
            applied_samples: 480.0,
            nudged: Seconds(0.0),
            nudged_samples: 0.0,
            tracking: false,
            awaiting_pick: false,
            without_stated_latency: None,
        },
        tx,
        None,
        true,
    )
    .expect("a transfer job");
    r.gate(ClockGate::Run);
    r.run(5.0);
    let running = stage_frames(&mut r.job);
    assert_eq!(running.len(), 3);
    assert!(running.iter().all(|&(b, nan)| b > 0 && !nan), "{running:?}");
    r.gate(NOT_LOCKED_40);
    assert_eq!(stage_frames(&mut r.job), [(0, true); 3]);
    r.gate(ClockGate::Run);
    r.run(5.0);
    assert!(stage_frames(&mut r.job).iter().all(|&(b, _)| b > 0));
}

/// A tracked rig's column placed by count holds no relation across the rigs, and the change
/// between the count path and the servo moves it: the averages restart at each, as at a gap.
#[test]
fn a_counted_or_switched_remote_column_restarts_the_averages() {
    let mut r = rig(480, false, true);
    r.gate(ClockGate::Run);
    r.run(2.0);
    assert!(r.job.discontinuity_until <= r.at - BLOCK as u64);
    let marks: [fn(&mut crate::remote::ColumnMarks); 2] = [
        |m| m.count_placed(REMOTE, B, Some(0)),
        |m| m.switched(REMOTE),
    ];
    for mark in marks {
        r.run(2.0);
        r.block(mark);
        assert!(
            r.job.discontinuity_until > r.at - BLOCK as u64,
            "the restart is flagged"
        );
    }
}

/// Counted blocks hold no relation across the rigs: neither averaged nor fed to the finder,
/// so audio the count path holds off by the drift over a stretch moves no delay; the return
/// to the servo restarts the finder's history, which does not line up across, and moves
/// the delay by nothing.
#[test]
fn counted_blocks_feed_neither_the_averages_nor_the_finder() {
    let mut r = rig(480, true, true);
    r.gate(ClockGate::Run);
    r.run(6.0);
    r.events();
    let generation = r.job.generation;
    // Three seconds placed by count, 120 samples off where the servo has the input.
    r.delay = 600;
    let n = (3.0 * f64::from(FS) / BLOCK as f64) as usize;
    for _ in 0..n {
        r.block(|m| m.count_placed(REMOTE, B, Some(0)));
    }
    assert_eq!(r.job.generation, generation, "nothing averaged");
    r.delay = 480;
    r.block(|m| m.switched(REMOTE));
    let ev = r.events();
    assert!(
        !ev.iter().any(|e| matches!(e, CrossEvent::Slipped { .. })),
        "{ev:?}"
    );
    // The history restarted at the switch: too little audio to find on.
    r.job.command(JobCmd::Find {
        token: 1,
        band: FindBand::Auto,
        observation: None,
    });
    let found =
        r.rx.try_iter()
            .find_map(|m| match m {
                ControlMsg::DelayFound { result, .. } => Some(result),
                ControlMsg::DelayTracked { samples, .. } => panic!("tracked to {samples}"),
                _ => None,
            })
            .expect("an answer");
    assert!(
        (*found).map_or(true, |f| f.ran().pick().is_none()),
        "found on history from before the switch"
    );
    r.run(6.0);
    assert_eq!(r.job.delay_samples, 480.0);
    let ev = r.events();
    assert!(
        !ev.iter().any(|e| matches!(e, CrossEvent::Slipped { .. })),
        "{ev:?}"
    );
}

/// Two inputs of one remote rig both placed by count at one k: exact against each other, so
/// the transfer between them averages on through the counted stretch, restarting once at
/// each change of path. Inputs of two rigs placed by count, or of one at two k, hold no
/// relation.
#[test]
fn two_inputs_of_one_rig_placed_by_count_average_on() {
    let rig3 = ac2_proto::units::RigId(3);
    for (other, k, averages) in [(B, 0, true), (rig3, 0, false), (B, 256, false)] {
        let case = format!("{other:?} at k {k}");
        let mut r = rig(480, false, false);
        r.run(2.0);
        r.block(|m| {
            m.count_placed(0, B, Some(0));
            m.switched(0);
            m.count_placed(REMOTE, other, Some(k));
            m.switched(REMOTE);
        });
        let restart = r.job.discontinuity_until;
        assert!(restart > r.at - BLOCK as u64, "{case}: the switch restarts");
        let generation = r.job.generation;
        for _ in 0..20 {
            r.block(|m| {
                m.count_placed(0, B, Some(0));
                m.count_placed(REMOTE, other, Some(k));
            });
            if averages {
                assert_eq!(r.job.discontinuity_until, restart, "{case}: once");
            }
        }
        assert_eq!(r.job.generation > generation, averages, "{case}");
        r.block(|m| {
            m.switched(0);
            m.switched(REMOTE);
        });
        assert!(
            r.job.discontinuity_until > r.at - BLOCK as u64,
            "{case}: the switch back restarts"
        );
    }
}
