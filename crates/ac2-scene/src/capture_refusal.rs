//! Why a measurement has nothing to capture, in words: the daemon says it as a typed
//! reason (`trace.capture`'s refusal, `State.results`), and every client words it here.

use ac2_proto::ErrorDetail;
use ac2_proto::model::{MeasKind, Measurement, NoResult, ResultAge};

/// The measurement a refusal is about, as far as its wording needs it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Named<'a> {
    /// Its name.
    pub name: &'a str,
    /// A transfer's reference and measurement inputs, so a remote input is said as the
    /// side it is on; `None` for any other measurement.
    pub pair: Option<(u16, u16)>,
}

impl<'a> Named<'a> {
    /// As `m` names itself.
    pub fn of(m: &'a Measurement) -> Self {
        Self {
            name: &m.config.name,
            pair: match &m.config.kind {
                MeasKind::Transfer { config } => {
                    Some((config.reference_input, config.measurement_input))
                }
                _ => None,
            },
        }
    }
}

/// [`capture_refusal`] of the measurement among `measurements` that `detail` names;
/// `None` when it names none of them or is not a capture's reason.
pub fn capture_refusal_of(measurements: &[Measurement], detail: &ErrorDetail) -> Option<String> {
    let meas = match detail {
        ErrorDetail::NoResult { meas, .. }
        | ErrorDetail::ResultOld { meas, .. }
        | ErrorDetail::NotSettled { meas, .. } => *meas,
        _ => return None,
    };
    let m = measurements.iter().find(|m| m.id == meas)?;
    capture_refusal(Named::of(m), detail)
}

/// The sentence for a capture refused with `detail`; `None` for a detail that is not a
/// capture's reason, which the daemon's message says.
pub fn capture_refusal(m: Named<'_>, detail: &ErrorDetail) -> Option<String> {
    let name = m.name;
    Some(match detail {
        ErrorDetail::NoResult {
            why: NoResult::NotRunning,
            ..
        } => {
            format!("{name}: no result to capture (it has not measured with its current settings)")
        }
        ErrorDetail::NoResult {
            why: NoResult::NotMeasuredYet,
            ..
        } => format!("{name}: no result to capture yet"),
        ErrorDetail::NoResult { why, .. } => {
            format!(
                "{name}: no result to capture yet ({})",
                why_text(*why, m.pair)
            )
        }
        ErrorDetail::ResultOld {
            age: ResultAge { age_s, why },
            ..
        } => {
            let why = why.map_or(String::new(), |w| format!(": {}", why_text(w, m.pair)));
            format!("{name}: no current result to capture (the newest is {age_s:.1} s old{why})")
        }
        ErrorDetail::NotSettled { filled, .. } => match filled {
            // Floored: an average a block short of full is not said as 100 %.
            Some(f) if *f < 1.0 => format!(
                "{name}: the average is {} % full",
                (f.max(0.0) * 100.0).floor() as u32
            ),
            _ => format!("{name}: the average is not settled"),
        },
        _ => return None,
    })
}

/// Why there is no current result, as a clause: `the reference input is silent`.
pub fn why_text(why: NoResult, pair: Option<(u16, u16)>) -> String {
    let side = |input: u16| match pair {
        Some((r, _)) if r == input => "the reference input's".to_owned(),
        Some((_, m)) if m == input => "the measurement input's".to_owned(),
        _ => format!("remote input {input}'s"),
    };
    match why {
        NoResult::NotRunning => "it has not measured with its current settings".to_owned(),
        NoResult::NotMeasuredYet => "it has not measured yet".to_owned(),
        NoResult::NoStream => "no audio stream is open".to_owned(),
        NoResult::ReferenceSilent { .. } => "the reference input is silent".to_owned(),
        NoResult::ReferenceWeak { .. } => "the reference input is too weak".to_owned(),
        NoResult::Clipping => "an input clips".to_owned(),
        NoResult::RemoteMissing { input } => {
            format!("{} remote audio is not arriving", side(input))
        }
        NoResult::RemoteUnplaced { input } => {
            format!(
                "{} remote audio is not held to this rig's clock",
                side(input)
            )
        }
        NoResult::ClocksApart { .. } => "the clocks of the two rigs do not agree".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use ac2_proto::units::{MeasId, RigId};

    use super::*;

    const TF: Named<'static> = Named {
        name: "main",
        pair: Some((256, 1)),
    };

    fn none(why: NoResult) -> String {
        capture_refusal(
            TF,
            &ErrorDetail::NoResult {
                meas: MeasId(1),
                why,
            },
        )
        .expect("worded")
    }

    fn old(age_s: f32, why: Option<NoResult>) -> String {
        capture_refusal(
            TF,
            &ErrorDetail::ResultOld {
                meas: MeasId(1),
                age: ResultAge { age_s, why },
            },
        )
        .expect("worded")
    }

    #[test]
    fn every_reason_reads_as_the_daemon_said_it() {
        assert_eq!(
            none(NoResult::NotRunning),
            "main: no result to capture (it has not measured with its current settings)"
        );
        assert_eq!(
            none(NoResult::NotMeasuredYet),
            "main: no result to capture yet"
        );
        assert_eq!(
            none(NoResult::NoStream),
            "main: no result to capture yet (no audio stream is open)"
        );
        assert_eq!(
            none(NoResult::ReferenceSilent { input: 256 }),
            "main: no result to capture yet (the reference input is silent)"
        );
        assert_eq!(
            none(NoResult::ReferenceWeak { input: 256 }),
            "main: no result to capture yet (the reference input is too weak)"
        );
        assert_eq!(
            none(NoResult::Clipping),
            "main: no result to capture yet (an input clips)"
        );
        assert_eq!(
            none(NoResult::RemoteMissing { input: 256 }),
            "main: no result to capture yet (the reference input's remote audio is not \
             arriving)"
        );
        assert_eq!(
            none(NoResult::RemoteMissing { input: 1 }),
            "main: no result to capture yet (the measurement input's remote audio is not \
             arriving)"
        );
        assert_eq!(
            none(NoResult::RemoteUnplaced { input: 1 }),
            "main: no result to capture yet (the measurement input's remote audio is not \
             held to this rig's clock)"
        );
        assert_eq!(
            none(NoResult::ClocksApart {
                rig: Some(RigId(7))
            }),
            "main: no result to capture yet (the clocks of the two rigs do not agree)"
        );
        assert_eq!(
            none(NoResult::ClocksApart { rig: None }),
            "main: no result to capture yet (the clocks of the two rigs do not agree)"
        );
    }

    #[test]
    fn an_old_result_says_its_age_and_why() {
        assert_eq!(
            old(180.0, Some(NoResult::ReferenceSilent { input: 256 })),
            "main: no current result to capture (the newest is 180.0 s old: the reference \
             input is silent)"
        );
        assert_eq!(
            old(600.04, Some(NoResult::ClocksApart { rig: None })),
            "main: no current result to capture (the newest is 600.0 s old: the clocks of \
             the two rigs do not agree)"
        );
        assert_eq!(
            old(2.3, None),
            "main: no current result to capture (the newest is 2.3 s old)"
        );
    }

    #[test]
    fn a_remote_input_off_the_pair_is_named_by_number() {
        let spec = Named {
            name: "rta",
            pair: None,
        };
        assert_eq!(
            capture_refusal(
                spec,
                &ErrorDetail::NoResult {
                    meas: MeasId(2),
                    why: NoResult::RemoteMissing { input: 300 }
                }
            )
            .expect("worded"),
            "rta: no result to capture yet (remote input 300's remote audio is not arriving)"
        );
    }

    #[test]
    fn an_unsettled_average_says_how_full_it_is() {
        let ns = |filled| {
            capture_refusal(
                TF,
                &ErrorDetail::NotSettled {
                    meas: MeasId(1),
                    filled,
                },
            )
            .expect("worded")
        };
        assert_eq!(ns(Some(0.426)), "main: the average is 42 % full");
        assert_eq!(ns(Some(0.999)), "main: the average is 99 % full");
        assert_eq!(ns(Some(1.0)), "main: the average is not settled");
        assert_eq!(ns(None), "main: the average is not settled");
    }

    #[test]
    fn other_details_are_left_to_the_message() {
        assert_eq!(capture_refusal(TF, &ErrorDetail::NotArmed), None);
    }
}
