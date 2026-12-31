//! Which part of a transfer result is from before a pause of the stimulus, as its frame and
//! a capture of it state it ([`ac2_proto::model::StaleRange`]). What is stale the averages
//! themselves say ([`ac2_core::mtw::Mtw::stale`]), in input samples; here it is dated.

use ac2_core::mtw::Mtw;
use ac2_proto::model::{AgedRange, StaleAge, StaleCapture, StaleRange};
use ac2_proto::units::{Hz, Seconds, WallNs};

/// The wall-clock times of the samples a job's stale averages are dated by. Each is worked
/// out once: the wall time of the newest block jitters against the sample count, and a date
/// that moved with it would be new metadata in every frame.
#[derive(Debug, Default)]
pub(super) struct Dates {
    known: Vec<(u64, WallNs)>,
}

/// Where a job is: one past its newest sample, that sample's wall time and the rate.
#[derive(Debug, Clone, Copy)]
pub(super) struct At {
    pub(super) end: u64,
    pub(super) wall_ns: u64,
    pub(super) fs: f64,
}

impl Dates {
    fn date(&mut self, sample: u64, at: At) -> WallNs {
        if let Some((_, w)) = self.known.iter().find(|(s, _)| *s == sample) {
            return *w;
        }
        let ago_ns = at.end.saturating_sub(sample) as f64 / at.fs * 1e9;
        let w = WallNs(at.wall_ns.saturating_sub(ago_ns as u64));
        self.known.push((sample, w));
        w
    }

    /// The stale columns of `mtw`.
    pub(super) fn ranges(&mut self, mtw: &Mtw, at: At) -> Vec<StaleRange> {
        let spans = mtw.stale();
        self.known
            .retain(|(s, _)| spans.iter().any(|x| x.newest == *s));
        spans
            .into_iter()
            .map(|s| StaleRange {
                lo_hz: Hz(s.lo_hz),
                hi_hz: Hz(s.hi_hz),
                age: StaleAge::Since {
                    newest: self.date(s.newest, at),
                },
            })
            .collect()
    }

    /// One average's age, by the newest sample from before the pause it holds audio of.
    pub(super) fn age(&mut self, newest: Option<u64>, at: At) -> Option<StaleAge> {
        self.known.retain(|(s, _)| Some(*s) == newest);
        newest.map(|n| StaleAge::Since {
            newest: self.date(n, at),
        })
    }
}

/// The older of two ages. A running average grows older, so it is named before a stored
/// curve's, whose age stands still.
fn older(a: StaleAge, b: StaleAge) -> StaleAge {
    match (a, b) {
        (StaleAge::Since { newest: x }, StaleAge::Since { newest: y }) => StaleAge::Since {
            newest: WallNs(x.0.min(y.0)),
        },
        (s @ StaleAge::Since { .. }, _) | (_, s @ StaleAge::Since { .. }) => s,
        (StaleAge::AtCapture { age: x }, StaleAge::AtCapture { age: y }) => StaleAge::AtCapture {
            age: Seconds(x.0.max(y.0)),
        },
    }
}

/// The stale ranges of a result combining operands with `each`'s: a column is stale when it
/// is in any of them, and as old as the oldest.
pub(crate) fn union(each: &[&[StaleRange]]) -> Vec<StaleRange> {
    let all = || each.iter().flat_map(|r| r.iter());
    let mut edges: Vec<f64> = all().flat_map(|r| [r.lo_hz.0, r.hi_hz.0]).collect();
    edges.sort_by(f64::total_cmp);
    edges.dedup();
    let mut out: Vec<StaleRange> = Vec::new();
    for w in edges.windows(2) {
        let mid = 0.5 * (w[0] + w[1]);
        let Some(age) = all()
            .filter(|r| r.lo_hz.0 <= mid && mid <= r.hi_hz.0)
            .map(|r| r.age)
            .reduce(older)
        else {
            continue;
        };
        match out.last_mut() {
            Some(last) if last.hi_hz.0 == w[0] && last.age == age => last.hi_hz = Hz(w[1]),
            _ => out.push(StaleRange {
                lo_hz: Hz(w[0]),
                hi_hz: Hz(w[1]),
                age,
            }),
        }
    }
    out
}

/// The stale ranges of a result over columns `hz` that was held at `newest` and states
/// `own`: all of it is at least that old, and what was older then still is.
pub(super) fn held(own: &[StaleRange], hz: &[f64], newest: WallNs) -> Vec<StaleRange> {
    let whole = hz.first().zip(hz.last()).map(|(lo, hi)| StaleRange {
        lo_hz: Hz(*lo),
        hi_hz: Hz(*hi),
        age: StaleAge::Since { newest },
    });
    union(&[own, whole.as_slice()])
}

/// An age as of `wall`: a trace stores what it was, not when.
pub(crate) fn age_at(age: StaleAge, wall: WallNs) -> Seconds {
    match age {
        StaleAge::Since { newest } => Seconds(wall.0.saturating_sub(newest.0) as f64 / 1e9),
        StaleAge::AtCapture { age } => age,
    }
}

/// What a trace captured at `wall` states of `columns` and its impulse response `ir`;
/// `None` when nothing is stale.
pub(crate) fn at_capture(
    columns: &[StaleRange],
    ir: Option<StaleAge>,
    wall: WallNs,
) -> Option<Box<StaleCapture>> {
    (!columns.is_empty() || ir.is_some()).then(|| {
        Box::new(StaleCapture {
            columns: columns
                .iter()
                .map(|r| AgedRange {
                    lo_hz: r.lo_hz,
                    hi_hz: r.hi_hz,
                    age: age_at(r.age, wall),
                })
                .collect(),
            ir: ir.map(|a| age_at(a, wall)),
        })
    })
}

/// What a trace made of traces that state `each` keeps of it: their stale columns. It has
/// no impulse response.
pub(crate) fn of_traces<'a>(
    each: impl IntoIterator<Item = &'a StaleCapture>,
) -> Option<Box<StaleCapture>> {
    let ranges: Vec<Vec<StaleRange>> = each.into_iter().map(|s| s.ranges().collect()).collect();
    let ranges: Vec<&[StaleRange]> = ranges.iter().map(Vec::as_slice).collect();
    at_capture(&union(&ranges), None, WallNs(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn since(lo: f64, hi: f64, s: u64) -> StaleRange {
        StaleRange {
            lo_hz: Hz(lo),
            hi_hz: Hz(hi),
            age: StaleAge::Since {
                newest: WallNs(s * 1_000_000_000),
            },
        }
    }

    fn stored(lo: f64, hi: f64, age: f64) -> StaleRange {
        StaleRange {
            age: StaleAge::AtCapture { age: Seconds(age) },
            ..since(lo, hi, 0)
        }
    }

    #[test]
    fn a_combination_is_stale_where_any_operand_is_and_as_old_as_the_oldest() {
        assert_eq!(union(&[]), vec![]);
        assert_eq!(
            union(&[&[], &[since(20.0, 300.0, 5)]]),
            [since(20.0, 300.0, 5)]
        );
        assert_eq!(
            union(&[&[since(20.0, 300.0, 5)], &[since(20.0, 1000.0, 9)]]),
            [since(20.0, 300.0, 5), since(300.0, 1000.0, 9)]
        );
        // One age on both sides of an edge is one range; a gap stays one.
        assert_eq!(
            union(&[
                &[since(20.0, 300.0, 5), since(2000.0, 4000.0, 5)],
                &[since(300.0, 1000.0, 5)]
            ]),
            [since(20.0, 1000.0, 5), since(2000.0, 4000.0, 5)]
        );
        assert_eq!(
            union(&[&[stored(20.0, 300.0, 90.0)], &[since(20.0, 100.0, 5)]]),
            [since(20.0, 100.0, 5), stored(100.0, 300.0, 90.0)]
        );
        assert_eq!(
            union(&[&[stored(20.0, 300.0, 3.0)], &[stored(20.0, 300.0, 12.0)]]),
            [stored(20.0, 300.0, 12.0)]
        );
    }

    #[test]
    fn a_capture_keeps_the_age_it_had() {
        let wall = WallNs(17_000_000_000);
        assert_eq!(at_capture(&[], None, wall), None);
        let s = at_capture(
            &[since(20.0, 300.0, 5), stored(300.0, 900.0, 40.0)],
            Some(StaleAge::Since {
                newest: WallNs(6_000_000_000),
            }),
            wall,
        )
        .expect("stale");
        let ages: Vec<f64> = s.columns.iter().map(|c| c.age.0).collect();
        assert_eq!(ages, [12.0, 40.0]);
        assert_eq!(s.ir, Some(Seconds(11.0)));
        let made = of_traces([&*s]).expect("stale");
        assert_eq!((&made.columns, made.ir), (&s.columns, None));
    }

    #[test]
    fn a_date_stands_while_the_wall_clock_jitters() {
        let mut d = Dates::default();
        let at = |end, wall_ns| At {
            end,
            wall_ns,
            fs: 48_000.0,
        };
        let first = d.age(Some(48_000), at(480_000, 20_000_000_000));
        assert_eq!(
            first,
            Some(StaleAge::Since {
                newest: WallNs(11_000_000_000)
            })
        );
        assert_eq!(d.age(Some(48_000), at(528_000, 21_000_300_000)), first);
        assert_eq!(d.age(None, at(528_000, 21_000_300_000)), None);
    }
}
