//! The parts of a transfer result averaged from before a pause of the signal: which part of
//! a curve is old and how old, as said beside it.
//!
//! The daemon decides both ([`TfMeta::stale`](ac2_proto::frame::TfMeta::stale), a capture's
//! [`StaleCapture`]): each analysis stage averages over its own span, so after a pause the
//! highs renew before the lows. The scene dims those columns like a late curve and says the
//! age in the same words, with where on the frequency axis it applies when that is not the
//! whole curve.

use ac2_proto::model::{StaleAge, StaleCapture, StaleRange};
use ac2_proto::units::WallNs;

use crate::format;
use crate::time::Freshness;

/// An age to say: running on, or as it was when the result was captured.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Age {
    Now(f64),
    AtCapture(f64),
}

impl Age {
    /// `age` of a frame captured at `captured` and drawn as `freshness` old. A stopped
    /// curve is a final result whose old part has stopped ageing: as old as at its last
    /// frame, in a capture's words. `None` while the whole curve is said to be old already
    /// (late, no audio): one reason is enough.
    pub fn live(age: StaleAge, captured: WallNs, freshness: Freshness) -> Option<Self> {
        match age {
            StaleAge::AtCapture { age } => Some(Self::AtCapture(age.0)),
            StaleAge::Since { newest } => {
                let before = captured.0.saturating_sub(newest.0) as f64 / 1e9;
                match freshness {
                    Freshness::Fresh { age_s } => Some(Self::Now(before + age_s)),
                    Freshness::Stopped { .. } => Some(Self::AtCapture(before)),
                    Freshness::Stale { .. } | Freshness::AudioStopped { .. } => None,
                }
            }
        }
    }

    /// The tag: `STALE 12 s`, `stale 12 s at capture`.
    pub fn tag(self) -> String {
        match self {
            Self::Now(s) => format!("STALE {}", format::age(s)),
            Self::AtCapture(s) => format!("stale {} at capture", format::age(s)),
        }
    }

    fn at_capture(self) -> bool {
        matches!(self, Self::AtCapture(_))
    }

    /// Whether the two ages are of one kind and no more than `s` seconds apart.
    pub(crate) fn within(self, o: Self, s: f64) -> bool {
        self.at_capture() == o.at_capture() && (self.seconds() - o.seconds()).abs() <= s
    }

    fn seconds(self) -> f64 {
        match self {
            Self::Now(s) | Self::AtCapture(s) => s,
        }
    }
}

/// A stale range of a curve.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Part {
    pub lo_hz: f64,
    pub hi_hz: f64,
    pub age: Age,
}

/// The stale parts of a live curve ([`Age::live`] of each).
pub fn live(ranges: &[StaleRange], captured: WallNs, freshness: Freshness) -> Vec<Part> {
    ranges
        .iter()
        .filter_map(|r| {
            Some(Part {
                lo_hz: r.lo_hz.0,
                hi_hz: r.hi_hz.0,
                age: Age::live(r.age, captured, freshness)?,
            })
        })
        .collect()
}

/// The stale parts of a stored curve.
pub fn stored(c: &StaleCapture) -> Vec<Part> {
    c.columns
        .iter()
        .map(|r| Part {
            lo_hz: r.lo_hz.0,
            hi_hz: r.hi_hz.0,
            age: Age::AtCapture(r.age.0),
        })
        .collect()
}

/// The part covering `hz`; the oldest where two meet.
pub fn at(parts: &[Part], hz: f64) -> Option<&Part> {
    parts
        .iter()
        .filter(|p| hz >= p.lo_hz && hz <= p.hi_hz)
        .max_by(|a, b| a.age.seconds().total_cmp(&b.age.seconds()))
}

/// The oldest of `parts`' ages.
pub(crate) fn oldest<'a>(parts: impl Iterator<Item = &'a Part>) -> Option<Age> {
    parts
        .map(|p| p.age)
        .max_by(|a, b| a.seconds().total_cmp(&b.seconds()))
}

/// The legend's tags for a curve with values at `freqs`: the oldest age of its stale
/// columns and where they are, `STALE 12 s below 350 Hz`; without the place when every one
/// is stale. A curve computed from a capture and a live curve can hold both kinds of age,
/// and says each.
pub fn tags(parts: &[Part], freqs: impl Iterator<Item = f64> + Clone) -> Vec<String> {
    [false, true]
        .into_iter()
        .filter_map(|captured| {
            let of: Vec<Part> = parts
                .iter()
                .filter(|p| p.age.at_capture() == captured)
                .copied()
                .collect();
            // Each column's: whether it is stale, in order of frequency.
            let columns: Vec<bool> = freqs.clone().map(|f| at(&of, f).is_some()).collect();
            let first = columns.iter().position(|s| *s)?;
            let last = columns.iter().rposition(|s| *s)?;
            let held = || {
                let holds = |p: &&Part| freqs.clone().any(|f| f >= p.lo_hz && f <= p.hi_hz);
                of.iter().filter(holds)
            };
            let said = oldest(held())?.tag();
            // Parts of several operands overlap in any order.
            let lo = format::freq_rough(held().map(|p| p.lo_hz).reduce(f64::min)?);
            let hi = format::freq_rough(held().map(|p| p.hi_hz).reduce(f64::max)?);
            let whole = columns[first..=last].iter().all(|s| *s);
            Some(match (whole, first == 0, last + 1 == columns.len()) {
                (true, true, true) => said,
                (true, true, false) => format!("{said} below {hi}"),
                (true, false, true) => format!("{said} above {lo}"),
                (true, false, false) => format!("{said} {lo}–{hi}"),
                (false, ..) => format!("{said} in parts"),
            })
        })
        .collect()
}

/// Whether every one of the columns at `freqs` is stale (and there is one).
pub fn whole(parts: &[Part], mut freqs: impl Iterator<Item = f64> + Clone) -> bool {
    freqs.clone().next().is_some() && freqs.all(|f| at(parts, f).is_some())
}

/// What a stored trace's row and the text outputs say of `c`, which know no columns: its
/// age and where within 20 Hz … 20 kHz, or that only its impulse response is old.
pub fn captured_text(c: &StaleCapture) -> Option<String> {
    // Third octaves: every analysis stage spans at least one.
    let band = (0..30).map(|i| 20.0 * 2f64.powf(f64::from(i) / 3.0));
    tags(&stored(c), band)
        .into_iter()
        .next()
        .or_else(|| c.ir.map(|s| format!("IR {}", Age::AtCapture(s.0).tag())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ac2_proto::units::{Hz, Seconds};

    const S: u64 = 1_000_000_000;
    const COLS: [f64; 6] = [20.0, 100.0, 350.0, 1000.0, 4000.0, 16_000.0];

    fn part(lo_hz: f64, hi_hz: f64, age: Age) -> Part {
        Part { lo_hz, hi_hz, age }
    }

    fn said(parts: &[Part]) -> Vec<String> {
        tags(parts, COLS.iter().copied())
    }

    #[test]
    fn a_tag_says_the_age_and_where() {
        let a = Age::Now(12.2);
        assert_eq!(said(&[]), Vec::<String>::new());
        assert_eq!(said(&[part(10.0, 20_000.0, a)]), ["STALE 12 s"]);
        assert_eq!(said(&[part(10.0, 360.0, a)]), ["STALE 12 s below 360 Hz"]);
        assert_eq!(said(&[part(900.0, 2e4, a)]), ["STALE 12 s above 900 Hz"]);
        assert_eq!(said(&[part(90.0, 1100.0, a)]), ["STALE 12 s 90 Hz–1.1 kHz"]);
        assert_eq!(
            said(&[part(10.0, 110.0, a), part(3000.0, 5000.0, a)]),
            ["STALE 12 s in parts"]
        );
        // A range no column of the curve is in is not said.
        assert_eq!(said(&[part(5.0, 10.0, a)]), Vec::<String>::new());
        // Several stages: the oldest.
        assert_eq!(
            said(&[
                part(10.0, 110.0, Age::Now(14.0)),
                part(110.0, 360.0, Age::Now(12.0))
            ]),
            ["STALE 14 s below 360 Hz"]
        );
        // Two operands': one within the other.
        assert_eq!(
            said(&[
                part(90.0, 1100.0, Age::Now(5.0)),
                part(300.0, 360.0, Age::Now(9.0))
            ]),
            ["STALE 9.0 s 90 Hz–1.1 kHz"]
        );
    }

    #[test]
    fn a_captured_age_stands_still_and_says_so() {
        let c = Age::AtCapture(12.0);
        assert_eq!(said(&[part(10.0, 2e4, c)]), ["stale 12 s at capture"]);
        assert_eq!(
            said(&[part(10.0, 360.0, c), part(900.0, 2e4, Age::Now(5.0))]),
            [
                "STALE 5.0 s above 900 Hz",
                "stale 12 s at capture below 360 Hz"
            ]
        );
    }

    #[test]
    fn a_live_age_runs_on_from_the_frame() {
        let since = StaleAge::Since {
            newest: WallNs(100 * S),
        };
        let at = WallNs(111 * S);
        let fresh = Freshness::Fresh { age_s: 1.0 };
        assert_eq!(Age::live(since, at, fresh), Some(Age::Now(12.0)));
        // A stopped curve is a final result: its old part is as old as it was at the last
        // frame, however long ago that is.
        let stopped = Freshness::Stopped { age_s: 3.0 };
        assert_eq!(Age::live(since, at, stopped), Some(Age::AtCapture(11.0)));
        // A curve already said to be old is not marked twice; a stored operand's age is
        // another fact and stands.
        for f in [
            Freshness::Stale { age_s: 3.0 },
            Freshness::AudioStopped { age_s: 3.0 },
        ] {
            assert_eq!(Age::live(since, at, f), None);
            let kept = StaleAge::AtCapture { age: Seconds(9.0) };
            assert_eq!(Age::live(kept, at, f), Some(Age::AtCapture(9.0)));
        }
        let r = [StaleRange {
            lo_hz: Hz(20.0),
            hi_hz: Hz(350.0),
            age: since,
        }];
        assert_eq!(live(&r, at, fresh), [part(20.0, 350.0, Age::Now(12.0))]);
    }

    #[test]
    fn a_capture_with_only_an_old_impulse_response_says_that() {
        let c = StaleCapture {
            columns: Vec::new(),
            ir: Some(Seconds(6.0)),
        };
        assert_eq!(
            captured_text(&c).as_deref(),
            Some("IR stale 6.0 s at capture")
        );
        let columns = |lo, hi| StaleCapture {
            columns: vec![ac2_proto::model::AgedRange {
                lo_hz: Hz(lo),
                hi_hz: Hz(hi),
                age: Seconds(12.0),
            }],
            ir: None,
        };
        let text = |lo, hi| captured_text(&columns(lo, hi));
        assert_eq!(
            text(7.8, 21_600.0).as_deref(),
            Some("stale 12 s at capture")
        );
        assert_eq!(
            text(7.8, 350.0).as_deref(),
            Some("stale 12 s at capture below 350 Hz")
        );
    }
}
