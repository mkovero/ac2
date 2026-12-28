//! When the audio behind a combined spectrum or RTA was.

use ac2_proto::frame::{AudioCentre, FrameData, MathState, OperandStatus, RtaCentre};
use ac2_proto::units::Seconds;

use super::Answer;

/// States in `c`, a result whose audio ends at sample `end` (exclusive), when the audio
/// behind it was: the mean of what its live operands state, each counted from the end of
/// that operand's own frame. The operands of one math share a grid and so their windows;
/// their averaging may differ, and then the result shows a sound spread over both. A stored
/// operand is of no time on this axis, so it moves nothing.
pub(super) fn state(c: &mut FrameData, answers: &[Answer], end: u64, fs: f64) {
    match c {
        FrameData::Spec(f) => {
            let all: Vec<_> = included(f.meta.math.as_deref(), answers)
                .filter_map(|l| match &l.data {
                    FrameData::Spec(s) => Some((later(l, end, fs), &s.meta.centres)),
                    _ => None,
                })
                .collect();
            let Some((_, first)) = all.first() else {
                return;
            };
            // A band one operand has no spectrum of yet has no column in the result either.
            f.meta.centres = first
                .iter()
                .filter_map(|p| {
                    let same: Option<Vec<(f64, f64)>> = all
                        .iter()
                        .map(|(late, c)| {
                            let q = c.iter().find(|q| q.at == p.at)?;
                            Some((q.age.0 + late, q.hop.0))
                        })
                        .collect();
                    let (ages, hops): (Vec<f64>, Vec<f64>) = same?.into_iter().unzip();
                    Some(AudioCentre {
                        at: p.at,
                        age: Seconds(mean(&ages)),
                        hop: Seconds(mean(&hops)),
                    })
                })
                .collect();
        }
        FrameData::Rta(f) => {
            let all: Vec<RtaCentre> = included(f.meta.math.as_deref(), answers)
                .filter_map(|l| match &l.data {
                    FrameData::Rta(r) => {
                        let c = r.meta.centre?;
                        let age = Seconds(c.age.0 + later(l, end, fs));
                        Some(RtaCentre { age, ..c })
                    }
                    _ => None,
                })
                .collect();
            let of = |v: fn(&RtaCentre) -> f64| mean(&all.iter().map(v).collect::<Vec<_>>());
            f.meta.centre = (!all.is_empty()).then(|| RtaCentre {
                age: Seconds(of(|c| c.age.0)),
                cycles: of(|c| c.cycles),
                hop: Seconds(of(|c| c.hop.0)),
            });
        }
        _ => {}
    }
}

/// The frames of the live operands that went in.
fn included<'a>(
    math: Option<&'a MathState>,
    answers: &'a [Answer],
) -> impl Iterator<Item = &'a ac2_proto::frame::Frame> {
    math.into_iter()
        .flat_map(|m| &m.operands)
        .zip(answers)
        .filter(|(o, _)| o.status == OperandStatus::Included)
        .filter_map(|(_, a)| match a {
            Answer::Result(l) => Some(&l.frame),
            _ => None,
        })
}

/// How much later than `l`'s audio the result's ends, s.
fn later(l: &ac2_proto::frame::Frame, end: u64, fs: f64) -> f64 {
    (end as f64 - (l.stamp.audio_sample.0 + 1) as f64) / fs
}

fn mean(v: &[f64]) -> f64 {
    v.iter().sum::<f64>() / v.len() as f64
}
