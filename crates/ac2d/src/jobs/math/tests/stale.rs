//! A capture of a math trace is judged by its operands: one that holds a result it has
//! stopped renewing makes the combination as old as that result.

use ac2_proto::frame::ProtectionFlags;
use ac2_proto::model::MathOp;

use super::*;
use crate::jobs::fresh::{self, Freshness, Verdict};
use crate::jobs::pace_tests::Rig;
use crate::jobs::{JobHandle, JobMsg};

const FS: f64 = 48_000.0;

/// An operand's job holding a result last renewed `age` samples before its newest audio.
struct HeldOperand {
    meas: u32,
    age: u64,
    prot: ProtectionFlags,
}

impl Analysis for HeldOperand {
    fn freshness(&self) -> Option<Freshness> {
        let newest = 480_000;
        Some(Freshness {
            renewed: Some(newest - self.age),
            newest,
            bound: 48_000,
            fs: FS,
            reference_silent: false,
            marked: false,
        })
    }
    fn result_generation(&self) -> Option<u64> {
        Some(1)
    }
    fn push(&mut self, _b: &Block) {}
    fn command(&mut self, _c: JobCmd) {}
    fn emit(&mut self, _e: &Emitter) -> Flush {
        Flush::Done
    }
    fn capture(&mut self) -> Option<(StampArgs, FrameData)> {
        let Answer::Result(l) = member(self.meas, 0.0, 0.0, 0.0, self.prot) else {
            unreachable!("a live answer");
        };
        let s = l.frame.stamp;
        Some((
            StampArgs {
                audio_sample: s.audio_sample.0,
                config_rev: s.config_rev,
                applied_at: s.config_applied_at.0,
                wall_ns: s.capture_wall_ns.0,
                grid_id: s.grid_id,
                protection: s.protection,
            },
            l.frame.data,
        ))
    }
}

/// How current a capture of the running math trace `cfg` is, over operands 1, 2, … of these
/// ages (samples) and protection flags.
fn captured(name: &str, cfg: MathConfig, ops: &[(u64, ProtectionFlags)]) -> Option<Freshness> {
    let r = Rig::new(name);
    let probes = Arc::new(Probes::default());
    let running: Vec<JobHandle> = (1u32..)
        .zip(ops)
        .map(|(meas, &(age, prot))| {
            let a = HeldOperand { meas, age, prot };
            let (h, _) = crate::jobs::spawn(format!("op{meas}"), r.env.clone(), 1, Box::new(a))
                .expect("operand");
            probes.set(MeasId(meas), h.probe());
            h
        })
        .collect();
    let mut j = job(cfg, vec![None; ops.len()], Arc::clone(&probes));
    j.epoch = r.env.epoch;
    let (h, feed) = crate::jobs::spawn("math".into(), r.env.clone(), 1, Box::new(j)).expect("math");
    let block = Block::new(0, 256, 1, ac2_audio::BlockFlags::NONE, 1, vec![0.0; 256]);
    feed.queue.frames.fetch_add(256, Ordering::AcqRel);
    feed.tx
        .send(JobMsg::Blocks(Arc::new(vec![block])))
        .expect("send");
    feed.thread.unpark();
    let c = h.capture().expect("a result");
    drop(running);
    c.fresh
}

const NONE: ProtectionFlags = ProtectionFlags::NONE;

#[test]
fn a_stale_operand_makes_the_capture_as_old() {
    let cfg = || binary(meas(1), MathOp::Divide, meas(2));
    let f = captured("math-stale", cfg(), &[(0, NONE), (240_000, NONE)]).expect("judged");
    assert_eq!(f.verdict(), Verdict::Old { age_s: 5.0 });
    assert_eq!(
        fresh::refusal("Ratio", &f).as_deref(),
        Some("Ratio: no current result to capture (the newest is 5.0 s old)")
    );
    let f = captured("math-current", cfg(), &[(0, NONE), (4_800, NONE)]);
    assert!(f.is_none_or(|f| f.verdict() == Verdict::Current), "{f:?}");
}

/// An operand left out of the average gives it nothing, old or not.
#[test]
fn a_stale_operand_left_out_does_not_count() {
    let f = captured(
        "math-left-out",
        avg(&[1, 2, 3], AverageMethod::Power),
        &[
            (0, NONE),
            (0, NONE),
            (240_000, ProtectionFlags::NO_REFERENCE),
        ],
    );
    assert!(f.is_none_or(|f| f.verdict() == Verdict::Current), "{f:?}");
}
