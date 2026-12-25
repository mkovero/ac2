//! Which curves a hold takes in, and that none is formed for a hold nobody asks for.

use std::sync::Arc;

use ac2_proto::frame::{ProtectionFlags, RtaFrame, SpecFrame, TfFrame};

use super::*;
use crate::fanout::Block;
use crate::jobs::pace_tests::Rig;
use crate::jobs::{Flush, JobCmd};

const M: MeasId = MeasId(5);
const NAN: f32 = f32::NAN;

fn sample(pick: impl Fn(&FrameData) -> bool) -> FrameData {
    ac2_proto::samples::frames()
        .into_iter()
        .map(|f| f.data)
        .find(pick)
        .expect("a sample frame")
}

fn spec(level: Vec<f32>) -> FrameData {
    let FrameData::Spec(f) = sample(|d| matches!(d, FrameData::Spec(_))) else {
        unreachable!()
    };
    FrameData::Spec(SpecFrame { level, ..f })
}

fn ask(rev: u64, peak: bool, blank_below: Option<f64>) -> HoldAsk {
    HoldAsk {
        config_rev: Rev(rev),
        peak,
        blank_below,
    }
}

fn stamp(rev: u64) -> StampArgs {
    StampArgs {
        audio_sample: 100,
        config_rev: Rev(rev),
        applied_at: 0,
        wall_ns: 0,
        grid_id: None,
        protection: ProtectionFlags::NONE,
    }
}

/// A rig whose jobs hold measurement [`M`]'s curve.
fn rig(name: &str, a: HoldAsk) -> (Rig, Arc<HoldCell>, Emitter) {
    let mut r = Rig::new(name);
    let cell = Arc::new(HoldCell::new(M, a));
    r.env.hold = Some(Arc::clone(&cell));
    let em = Emitter::connect(r.env.clone()).expect("emitter");
    (r, cell, em)
}

fn sent(r: &Rig) -> Vec<HoldFrame> {
    r.frames()
        .into_iter()
        .filter_map(|f| match f.data {
            FrameData::Hold(h) => Some(h),
            _ => None,
        })
        .collect()
}

fn same(a: &[f32], b: &[f32]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(a, b)| (a - b).abs() < 0.01 || (a.is_nan() && b.is_nan()))
}

/// An analysis with one result per block, counting the curves formed of them.
struct Counting {
    generation: u64,
    formed: usize,
}

impl Analysis for Counting {
    fn command(&mut self, _: JobCmd) {}
    fn push(&mut self, _: &Block) {
        self.generation += 1;
    }
    fn result_generation(&self) -> Option<u64> {
        Some(self.generation)
    }
    fn emit(&mut self, e: &Emitter) -> Flush {
        let generation = self.generation;
        e.curve(Due::Skip, generation, || self.curve());
        Flush::Done
    }
    fn curve(&mut self) -> Option<(StampArgs, FrameData)> {
        self.formed += 1;
        Some((stamp(1), spec(vec![self.generation as f32; 4])))
    }
    fn capture(&mut self) -> Option<(StampArgs, FrameData)> {
        None
    }
    fn freshness(&self) -> Option<crate::jobs::fresh::Freshness> {
        None
    }
}

#[test]
fn a_curve_is_formed_once_a_result_and_only_for_a_hold() {
    let (r, cell, em) = rig("hold-formed", ask(1, false, None));
    let mut a = Counting {
        generation: 0,
        formed: 0,
    };
    let block = Block::new(0, 1, 1, ac2_audio::BlockFlags::NONE, 1, vec![0.0]);
    let step = |a: &mut Counting| {
        for _ in 0..3 {
            em.hold_result(a);
            a.push(&block);
        }
        a.emit(&em);
        em.send_holds();
    };
    step(&mut a);
    assert_eq!((a.formed, sent(&r).len()), (0, 0), "both modes off");

    cell.follow(ask(1, true, None));
    step(&mut a);
    assert_eq!(a.formed, 4, "every result once");
    assert!(sent(&r).is_empty(), "nobody subscribes");

    r.subscribe(topic(M, HoldKind::MinMax));
    step(&mut a);
    let last = sent(&r).pop().expect("the band");
    assert_eq!(last.lo.map(|l| l[0]), Some(6.0));
    assert_eq!(last.hi[0], 9.0);
}

#[test]
fn a_hold_starts_over_with_what_its_levels_are_of() {
    let (r, cell, em) = rig("hold-basis", ask(1, true, None));
    r.subscribe(topic(M, HoldKind::Peak));
    let hi = || sent(&r).pop().map(|h| h.hi);
    em.fold(1, stamp(1), &spec(vec![-20.0, NAN]));
    em.fold(2, stamp(1), &spec(vec![-30.0, -40.0]));
    em.send_holds();
    assert!(same(&hi().unwrap_or_default(), &[-20.0, -40.0]));

    // Nothing rose: nothing to send.
    em.fold(3, stamp(1), &spec(vec![-30.0, -40.0]));
    em.send_holds();
    assert_eq!(hi(), None);

    // Another reading of the levels.
    let FrameData::Spec(mut f) = spec(vec![-50.0, -50.0]) else {
        unreachable!()
    };
    f.meta.mic_curve = !f.meta.mic_curve;
    em.fold(4, stamp(1), &FrameData::Spec(f));
    em.send_holds();
    assert!(same(&hi().unwrap_or_default(), &[-50.0, -50.0]));

    // A new configuration; the result still made with the one before is not of it.
    cell.follow(ask(2, true, None));
    em.fold(5, stamp(1), &spec(vec![-10.0, -10.0]));
    em.send_holds();
    assert_eq!(hi(), None);
    em.fold(6, stamp(2), &spec(vec![-60.0, -60.0]));
    em.send_holds();
    assert!(same(&hi().unwrap_or_default(), &[-60.0, -60.0]));
}

/// Columns the curve is not drawn in are in no hold; a new mask restarts the band alone.
#[test]
fn only_drawn_columns_are_held() {
    let (r, cell, em) = rig("hold-mask", ask(1, true, Some(0.5)));
    r.subscribe(topic(M, HoldKind::Peak));
    r.subscribe(topic(M, HoldKind::MinMax));
    let FrameData::Tf(f) = sample(|d| matches!(d, FrameData::Tf(_))) else {
        unreachable!()
    };
    let n = f.mag.len();
    let tf = |db: f32| {
        let mut t = TfFrame {
            phase_turns: None,
            mag: vec![db; n],
            coh: vec![0.9; n],
            validity: vec![ValidityMask::NONE; n],
            ..f.clone()
        };
        t.coh[0] = 0.4;
        // On the wire this is the mask's own 0.5, where the curve is drawn.
        t.coh[1] = 0.499_98;
        t.validity[2] = ValidityMask::THINNED;
        FrameData::Tf(t)
    };
    em.fold(1, stamp(1), &tf(3.0));
    em.send_holds();
    for h in sent(&r) {
        assert!(h.hi[0].is_nan() && h.hi[2].is_nan(), "{:?}", h.meta.hold);
        assert!((h.hi[1] - 3.0).abs() < 0.01 && (h.hi[3] - 3.0).abs() < 0.01);
    }
    cell.follow(ask(1, true, None));
    em.fold(2, stamp(1), &tf(1.0));
    em.send_holds();
    let got = sent(&r);
    let of = |k: HoldKind| got.iter().find(|h| h.meta.hold == k).expect("sent");
    let (peak, band) = (of(HoldKind::Peak), of(HoldKind::MinMax));
    assert!((peak.hi[3] - 3.0).abs() < 0.01 && (peak.hi[0] - 1.0).abs() < 0.01);
    assert!((band.hi[3] - 1.0).abs() < 0.01);
    assert_eq!(band.meta.blank_below, None);
}

#[test]
fn an_rta_band_without_a_level_is_not_held() {
    let (r, _cell, em) = rig("hold-rta", ask(1, true, None));
    r.subscribe(topic(M, HoldKind::Peak));
    let FrameData::Rta(f) = sample(|d| matches!(d, FrameData::Rta(_))) else {
        unreachable!()
    };
    let n = f.level.len();
    let mut validity = vec![ValidityMask::NONE; n];
    validity[0] = ValidityMask::THINNED;
    let f = RtaFrame {
        level: vec![-30.0; n],
        validity,
        ..f
    };
    em.fold(1, stamp(1), &FrameData::Rta(f));
    em.send_holds();
    let h = sent(&r).pop().expect("the hold");
    assert!(h.hi[0].is_nan() && (h.hi[1] + 30.0).abs() < 0.01);
}
