//! A transfer job's live impulse response on synthetic audio, in audio time: late echoes at
//! their level, the transfer curve untouched by the estimate beside it, and every event that
//! starts the curve's averages over starting the response's over.

use std::sync::mpsc::channel;

use ac2_audio::BlockFlags;

use super::*;
use crate::jobs::{JobCmd, JobCtx};

const BLOCK: usize = 1024;
/// The arrival, samples after the reference.
const DELAY: usize = 100;

struct Feed {
    job: Transfer,
    fs: u32,
    noise: Vec<f32>,
    at: u64,
    /// The path: gains at samples after the reference.
    taps: Vec<(usize, f32)>,
    /// Everything pushed: reference, measurement.
    pushed: (Vec<f32>, Vec<f32>),
}

fn feed(fs: u32, taps: &[(usize, f32)]) -> Feed {
    let (tx, _rx) = channel();
    let job = Transfer::new(
        JobCtx {
            meas: MeasId(1),
            cfg: TransferConfig::with_inputs(0, 1),
            config_rev: Rev(1),
            epoch: StreamEpoch(1),
        },
        fs,
        (0, 1),
        &Delay {
            meas: MeasId(1),
            rev: Rev(1),
            applied: Seconds(DELAY as f64 / f64::from(fs)),
            applied_samples: DELAY as f64,
            nudged: Seconds(0.0),
            nudged_samples: 0.0,
            tracking: false,
            awaiting_pick: false,
            without_stated_latency: None,
        },
        tx,
        None,
        false,
    )
    .expect("a transfer job");
    let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
    let noise = (0..fs as usize * 4)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x as f64 / u64::MAX as f64 - 0.5) as f32
        })
        .collect();
    Feed {
        job,
        fs,
        noise,
        at: 0,
        taps: taps.to_vec(),
        pushed: (Vec::new(), Vec::new()),
    }
}

impl Feed {
    fn block(&mut self, flags: BlockFlags) {
        let mut data = Vec::with_capacity(2 * BLOCK);
        for n in self.at as usize..self.at as usize + BLOCK {
            let x = |n: usize| self.noise[n % self.noise.len()];
            let y = self
                .taps
                .iter()
                .filter_map(|(d, g)| Some(g * x(n.checked_sub(*d)?)))
                .sum::<f32>();
            self.pushed.0.push(x(n));
            self.pushed.1.push(y);
            data.extend([x(n), y]);
        }
        self.job
            .push(&Block::new(self.at, BLOCK as u32, 2, flags, 0, data));
        self.at += BLOCK as u64;
    }

    fn run(&mut self, seconds: f64) {
        for _ in 0..(seconds * f64::from(self.fs) / BLOCK as f64).ceil() as usize {
            self.block(BlockFlags::NONE);
        }
    }

    /// The response `n` samples after the inserted delay, and its envelope in dB.
    fn ir(&mut self, n: usize) -> (f32, f32) {
        let f = self.job.capture_ir().expect("a response");
        let i = (-f.meta.t0.0 / f.meta.dt.0).round() as usize + n;
        (f.linear[i], f.etc.expect("an envelope")[i])
    }
}

/// Echoes 10, 20 and 50 ms late read their level at every rate, on the same time axis.
#[test]
fn late_echoes_read_their_level() {
    for fs in [44_100u32, 48_000, 96_000] {
        let late = [10, 20, 50].map(|ms| (ms * fs / 1000) as usize);
        let mut taps = vec![(DELAY, 0.5)];
        taps.extend(late.map(|n| (DELAY + n, 0.2)));
        let mut f = feed(fs, &taps);
        f.run(1.0);
        let direct = f.ir(0);
        for n in late {
            let (lin, etc) = f.ir(n);
            let want = 20.0 * 0.4f32.log10();
            let (a, b) = (
                20.0 * (lin / direct.0).log10() - want,
                etc - direct.1 - want,
            );
            assert!(
                a.abs() < 0.3 && b.abs() < 0.3,
                "{fs} Hz, {n} samples late: {a:+.2} dB, envelope {b:+.2} dB"
            );
        }
        let ir = f.job.capture_ir().expect("a response");
        let end = ir.meta.t0.0 + ir.linear.len() as f64 * ir.meta.dt.0;
        assert!((ir.meta.t0.0 + 0.04267).abs() < 3e-5, "{fs}");
        assert!((end - 0.08533).abs() < 3e-5, "{fs}");
    }
}

/// The transfer frame is, bit for bit, what the curve's ladder alone makes of the audio,
/// whatever its delay and resets did.
#[test]
fn the_transfer_curve_is_its_ladders_alone() {
    for fs in [48_000u32, 96_000] {
        let mut f = feed(fs, &[(DELAY, 0.5), (DELAY + 960, 0.2)]);
        let mut alone = Mtw::new(f.job.mtw.config().clone()).expect("a ladder");
        let check = |f: &mut Feed, alone: &mut Mtw, from: u64| {
            let (r, m) = std::mem::take(&mut f.pushed);
            for (i, (r, m)) in r.chunks(BLOCK).zip(m.chunks(BLOCK)).enumerate() {
                alone
                    .push(from + (i * BLOCK) as u64, r, m, SampleGate::Accept)
                    .expect("equal lengths");
            }
            let want = alone.frame();
            let got = f.job.tf_frame(false);
            let bits = |v: &[f32]| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
            let cast = |v: &[f64]| v.iter().map(|x| (*x as f32).to_bits()).collect::<Vec<_>>();
            assert!(got.mag.iter().filter(|v| v.is_finite()).count() > 300);
            assert_eq!(bits(&got.mag), cast(&want.magnitude_db));
            assert_eq!(bits(&got.phase), cast(&want.phase_deg));
            assert_eq!(bits(&got.coh), cast(&want.coherence));
        };
        f.run(2.0);
        f.job.capture_ir().expect("a response");
        check(&mut f, &mut alone, 0);
        let from = f.at;
        set_delay(&mut f.job, (DELAY + 30) as f64, fs);
        alone.set_delay((DELAY + 30) as f64);
        f.run(1.0);
        check(&mut f, &mut alone, from);
        let from = f.at;
        f.job.command(JobCmd::Reset);
        alone.reset_averages();
        f.run(1.5);
        check(&mut f, &mut alone, from);
    }
}

fn set_delay(job: &mut Transfer, samples: f64, fs: u32) {
    job.command(JobCmd::SetDelay {
        samples,
        seconds: samples / f64::from(fs),
        nudged_samples: 0.0,
        rev: Rev(2),
        resume: false,
    });
}

/// What starts the curve's averages over starts the response's over: nothing of the path
/// before the event is in it, from its first block on.
#[test]
fn every_restart_of_the_curve_restarts_the_response() {
    type Event = fn(&mut Feed);
    let events: [(&str, Event); 5] = [
        ("reset", |f| f.job.command(JobCmd::Reset)),
        ("a new stimulus", |f| f.job.command(JobCmd::Stimulus)),
        ("a gap", |f| f.at += 777),
        ("an xrun", |_| {}),
        ("another delay", |f| {
            f.taps[0].0 = 9000;
            set_delay(&mut f.job, 9000.0, 48_000);
        }),
    ];
    for (name, event) in events {
        let mut f = feed(48_000, &[(DELAY, 0.5)]);
        f.run(1.0);
        assert!((f.ir(0).0 - 0.5).abs() < 0.02);
        f.taps[0].1 = -0.25;
        event(&mut f);
        let flags = if name == "an xrun" {
            BlockFlags::XRUN
        } else {
            BlockFlags::NONE
        };
        f.block(flags);
        assert!(f.job.capture_ir().is_none(), "{name}: kept a response");
        while f.job.capture_ir().is_none() {
            f.block(BlockFlags::NONE);
        }
        // Resets keep the block grid, so their first block may still hold some of the path
        // before; the ones that cut the stream must not.
        if !matches!(name, "reset" | "a new stimulus") {
            let v = f.ir(0).0;
            assert!((v + 0.25).abs() < 0.02, "{name}: {v}");
        }
        f.run(0.7);
        let v = f.ir(0).0;
        assert!((v + 0.25).abs() < 0.02, "{name}: {v}");
    }
}

/// A block protection turned away is in no average: the response holds, as the curve does.
#[test]
fn a_silent_reference_leaves_the_response_as_it_was() {
    let mut f = feed(48_000, &[(DELAY, 0.5)]);
    f.run(1.0);
    let before = f.job.capture_ir();
    f.noise.fill(0.0);
    f.run(1.0);
    assert_eq!(f.job.capture_ir(), before);
}

/// The delay moved by a fraction of the window keeps the averages: time zero moves with it.
#[test]
fn a_nudged_delay_moves_the_arrival_and_keeps_the_averages() {
    let mut f = feed(48_000, &[(DELAY, 0.5)]);
    f.run(1.0);
    set_delay(&mut f.job, DELAY as f64 - 48.0, 48_000);
    let (at, zero) = (f.ir(48).0, f.ir(0).0);
    assert!((at - 0.5).abs() < 0.01 && zero.abs() < 0.01, "{at} {zero}");
    let ir = f.job.capture_ir().expect("a response");
    assert!((ir.meta.inserted_delay.0 - 52.0 / 48_000.0).abs() < 1e-12);
}
