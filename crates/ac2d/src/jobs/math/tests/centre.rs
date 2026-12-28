//! When a combined level's audio was: the mean over the live operands that went in.

use ac2_proto::frame::{AudioCentre, MathQuantity, MathState, OperandState, RtaCentre};
use ac2_proto::units::Hz;

use super::*;
use crate::jobs::math::centre::state;

/// The sample frame of `kind`, ending `end`, with its stated middles set by `set`.
fn answer(end: u64, set: impl Fn(&mut FrameData) -> bool) -> Answer {
    let mut frame = ac2_proto::samples::frames()
        .into_iter()
        .find_map(|mut f| set(&mut f.data).then_some(f))
        .expect("a sample");
    frame.stamp.audio_sample = SampleIndex(end - 1);
    Answer::Result(Box::new(Live {
        frame,
        column_hz: None,
        fresh: None,
    }))
}

fn spec(end: u64, points: &[(f64, f64)]) -> Answer {
    answer(end, |d| {
        let FrameData::Spec(s) = d else { return false };
        s.meta.centres = points
            .iter()
            .map(|&(hz, age)| AudioCentre {
                at: Hz(hz),
                age: Seconds(age),
                hop: Seconds(0.1),
            })
            .collect();
        true
    })
}

fn rta(end: u64, age: f64, cycles: f64) -> Answer {
    answer(end, |d| {
        let FrameData::Rta(r) = d else { return false };
        r.meta.centre = Some(RtaCentre {
            age: Seconds(age),
            cycles,
            hop: Seconds(0.02),
        });
        true
    })
}

fn math(states: &[OperandStatus]) -> Option<Box<MathState>> {
    Some(Box::new(MathState {
        operands: states
            .iter()
            .map(|&status| OperandState {
                operand: Operand::Meas { meas: MeasId(1) },
                status,
            })
            .collect(),
        quantity: MathQuantity::Operands,
        phase: PhaseBasis::NoPhase,
        range: None,
        align: None,
    }))
}

fn data(a: &Answer) -> FrameData {
    let Answer::Result(l) = a else { panic!() };
    l.frame.data.clone()
}

#[test]
fn a_combined_level_belongs_to_the_middle_of_its_operands() {
    use OperandStatus::{Included, Settling};
    let fs = 48_000.0;
    // The second operand's frame ends 0.1 s before the result; the third is left out.
    let answers = [
        spec(48_000, &[(100.0, 0.3), (200.0, 0.2)]),
        spec(43_200, &[(200.0, 0.2)]),
        spec(48_000, &[(200.0, 9.0)]),
    ];
    let mut c = data(&answers[0]);
    let FrameData::Spec(s) = &mut c else { panic!() };
    s.meta.math = math(&[Included, Included, Settling]);
    state(&mut c, &answers, 48_000, fs);
    let FrameData::Spec(s) = &c else { panic!() };
    // The band the second has no spectrum of has no value in the result.
    let [p] = s.meta.centres[..] else {
        panic!("{:?}", s.meta.centres)
    };
    assert_eq!(p.at, Hz(200.0));
    assert!((p.age.0 - 0.25).abs() < 1e-12, "{p:?}");

    let answers = [rta(48_000, 0.02, 3.0), rta(43_200, 0.04, 3.0)];
    let mut c = data(&answers[0]);
    let FrameData::Rta(r) = &mut c else { panic!() };
    r.meta.math = math(&[Included, Included]);
    state(&mut c, &answers, 48_000, fs);
    let FrameData::Rta(r) = &c else { panic!() };
    let got = r.meta.centre.expect("live operands");
    assert!(
        (got.age.0 - 0.08).abs() < 1e-12 && got.cycles == 3.0,
        "{got:?}"
    );
}
