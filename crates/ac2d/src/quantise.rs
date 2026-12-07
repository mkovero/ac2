//! Figures as they go on the wire: rounded to what they can tell, so that a steady figure
//! holds still and the state carrying it is not republished for noise in its last digits.

use ac2_proto::model::{StampMove, StampMoveKind, StampSpread, StampWatch};
use ac2_proto::units::Seconds;

/// A time to a microsecond: capture stamps are wake times of an audio callback, whose
/// latency is told in microseconds, and the journal states spreads so; a figure drawn from
/// them moves by fractions of one with every block's residuals.
pub(crate) fn micros(s: Seconds) -> Seconds {
    // `+ 0.0` keeps −0.0 from reading apart from 0.0.
    Seconds((s.0 * 1e6).round() / 1e6 + 0.0)
}

/// A stamp spread with its figures to a microsecond.
pub(crate) fn spread_micros(s: StampSpread) -> StampSpread {
    match s {
        StampSpread::NotMeasured { taken } => StampSpread::NotMeasured {
            taken: micros(taken),
        },
        StampSpread::Measured { spread } => StampSpread::Measured {
            spread: micros(spread),
        },
        StampSpread::AtCeiling { held, scatter } => StampSpread::AtCeiling {
            held: micros(held),
            scatter: micros(scatter),
        },
    }
}

/// A stamp watch with its times to a microsecond.
pub(crate) fn watch_micros(w: StampWatch) -> StampWatch {
    StampWatch {
        spread: spread_micros(w.spread),
        break_bound: micros(w.break_bound),
        last_move: w.last_move.map(|m| StampMove {
            kind: match m.kind {
                StampMoveKind::Stayed { size, approximate } => StampMoveKind::Stayed {
                    size: micros(size),
                    approximate,
                },
                k @ StampMoveKind::RanAway { .. } => k,
            },
            ..m
        }),
        ..w
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ac2_proto::model::StampWatchState;
    use ac2_proto::units::SampleIndex;

    #[test]
    fn times_round_to_the_microsecond_and_no_negative_zero() {
        assert_eq!(micros(Seconds(12.4e-6)), Seconds(12e-6));
        assert_eq!(micros(Seconds(12.6e-6)), Seconds(13e-6));
        assert!(micros(Seconds(-0.2e-6)).0.is_sign_positive());
        let w = StampWatch {
            spread: StampSpread::AtCeiling {
                held: Seconds(40.3e-6),
                scatter: Seconds(812.7e-6),
            },
            break_bound: Seconds(100.49e-6),
            state: StampWatchState::Watching,
            moves: 2,
            last_move: Some(StampMove {
                told_at: SampleIndex(9),
                kind: StampMoveKind::Stayed {
                    size: Seconds(-300.2e-6),
                    approximate: true,
                },
            }),
        };
        let r = watch_micros(w);
        assert_eq!(
            r.spread,
            StampSpread::AtCeiling {
                held: Seconds(40e-6),
                scatter: Seconds(813e-6)
            }
        );
        assert_eq!(r.break_bound, Seconds(100e-6));
        assert_eq!(
            r.last_move.map(|m| (m.told_at, m.kind)),
            Some((
                SampleIndex(9),
                StampMoveKind::Stayed {
                    size: Seconds(-300e-6),
                    approximate: true
                }
            ))
        );
        assert_eq!((r.moves, r.state), (2, StampWatchState::Watching));
    }
}
