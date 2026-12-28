//! How current a job's result is, for `trace.capture`: a stored trace claims to be what the
//! measurement read at its stamp, so a result the job has stopped renewing (its averages
//! held while the reference is silent, a remote input is missing or the rigs' clocks part)
//! must not be stored as if it were current. A transfer's result says itself which of its
//! columns are old ([`super::stale`]), so it is stored with that mark; a walk's point is not,
//! since its average is over positions measured now.

use ac2_proto::model::StaleRange;
use ac2_proto::units::WallNs;

use super::stale;

/// Renewals a running result may miss before a capture refuses it. A live reference with
/// gaps in it (music, speech) holds the averages for a moment at a time; a few of the
/// slowest stage's hops ride that out, while a starved job passes this within seconds.
pub(crate) const MISSED: u64 = 4;

/// Samples a result may go unrenewed and still be captured: [`MISSED`] of its slowest
/// stage's hops, or its averaging span (`span`) where that is longer, since a result
/// renewed within its own span still holds audio of the last span; one older holds none.
pub(crate) fn bound(slowest_hop: u64, span: u64) -> u64 {
    (MISSED * slowest_hop).max(span).max(1)
}

/// How current a captured result is, in the stream's own samples.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Freshness {
    /// One past the newest sample the result took in since its averages last started over
    /// (or the stimulus changed); `None`: nothing since.
    pub(crate) renewed: Option<u64>,
    /// One past the newest sample the job took in.
    pub(crate) newest: u64,
    /// Samples it may go unrenewed ([`bound`]).
    pub(crate) bound: u64,
    pub(crate) fs: f64,
    /// The job's reference input is below its floor: why nothing renews the result.
    pub(crate) reference_silent: bool,
    /// The result states which of its columns are old, so an old one may be stored.
    pub(crate) marked: bool,
}

/// What [`Freshness::verdict`] makes of a result.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Verdict {
    Current,
    /// Nothing taken in since the averages started over or the stimulus changed.
    Nothing,
    /// Not renewed for `age_s` seconds of audio, longer than its cadence allows.
    Old {
        age_s: f64,
    },
}

impl Freshness {
    pub(crate) fn verdict(&self) -> Verdict {
        let Some(renewed) = self.renewed else {
            return Verdict::Nothing;
        };
        let age = self.newest.saturating_sub(renewed);
        if age > self.bound {
            Verdict::Old {
                age_s: age as f64 / self.fs,
            }
        } else {
            Verdict::Current
        }
    }
}

/// `trace.capture`'s refusal when `name` has no result at all.
pub(crate) fn no_result(name: &str) -> String {
    format!("{name}: no result to capture yet")
}

/// `trace.capture`'s refusal of a result by its freshness; `None`: it may be stored.
pub(crate) fn refusal(name: &str, f: &Freshness) -> Option<String> {
    // A silent reference is the cause to name: the averages take nothing in without it.
    let why = if f.reference_silent {
        "reference silent, "
    } else {
        ""
    };
    match f.verdict() {
        Verdict::Current => None,
        Verdict::Old { .. } if f.marked => None,
        Verdict::Nothing if f.reference_silent => {
            Some(format!("{name}: {why}no result to capture"))
        }
        Verdict::Nothing => Some(no_result(name)),
        Verdict::Old { age_s } => Some(format!(
            "{name}: {why}no current result to capture (the newest is {age_s:.1} s old)"
        )),
    }
}

/// A walk's refusal of a point's result: also of one that says it is old, in whole or in
/// part (`stale`, as of `wall`).
pub(crate) fn walk_refusal(
    name: &str,
    f: Option<&Freshness>,
    stale: &[StaleRange],
    wall: WallNs,
) -> Option<String> {
    if let Some(f) = f
        && let Some(why) = refusal(
            name,
            &Freshness {
                marked: false,
                ..*f
            },
        )
    {
        return Some(why);
    }
    let age_s = stale
        .iter()
        .map(|r| stale::age_at(r.age, wall).0)
        .reduce(f64::max)?;
    Some(format!(
        "{name}: no current result to capture (part of it is {age_s:.1} s old)"
    ))
}

/// The renewal bookkeeping of a job whose averages a gate can hold.
#[derive(Debug)]
pub(crate) struct Renewal {
    bound: u64,
    renewed: Option<u64>,
}

impl Renewal {
    pub(crate) fn new(bound: u64) -> Self {
        Self {
            bound,
            renewed: None,
        }
    }

    /// The averages started over, or the stimulus changed: nothing before counts.
    pub(crate) fn start_over(&mut self) {
        self.renewed = None;
    }

    /// A block ending at `end` went into the averages (`took`), or did not.
    pub(crate) fn block(&mut self, end: u64, took: bool) {
        if took {
            self.renewed = Some(end);
        }
    }

    pub(crate) fn freshness(&self, newest: u64, fs: f64) -> Freshness {
        Freshness {
            renewed: self.renewed,
            newest,
            bound: self.bound,
            fs,
            reference_silent: false,
            marked: false,
        }
    }

    /// As [`Renewal::freshness`], for a result held from `held_end` with nothing renewing it.
    pub(crate) fn held(&self, held_end: Option<u64>, newest: u64, fs: f64) -> Freshness {
        Freshness {
            renewed: held_end,
            newest,
            bound: self.bound,
            fs,
            reference_silent: false,
            marked: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FS: f64 = 48_000.0;

    fn renewal() -> Renewal {
        Renewal::new(bound(4800, 0))
    }

    #[test]
    fn a_fed_result_is_current_within_its_missed_renewals() {
        let mut r = renewal();
        r.block(48_000, true);
        assert_eq!(r.freshness(48_000, FS).verdict(), Verdict::Current);
        r.block(48_000 + 4 * 4800, false);
        assert_eq!(
            r.freshness(48_000 + 4 * 4800, FS).verdict(),
            Verdict::Current
        );
    }

    #[test]
    fn a_starved_result_ages_in_stream_samples() {
        let mut r = renewal();
        r.block(48_000, true);
        let newest = 48_000 + 4 * 4800 + 1;
        r.block(newest, false);
        let v = r.freshness(newest, FS).verdict();
        assert_eq!(
            v,
            Verdict::Old {
                age_s: (4.0 * 4800.0 + 1.0) / FS,
            }
        );
        // Minutes later it is still refused, however often it is asked.
        let late = 48_000 + 180 * 48_000;
        let f = r.freshness(late, FS);
        assert_eq!(
            refusal("main", &f).expect("refused"),
            "main: no current result to capture (the newest is 180.0 s old)"
        );
    }

    #[test]
    fn a_silent_reference_is_named_in_the_refusal() {
        let mut r = renewal();
        let silent = |f: Freshness| Freshness {
            reference_silent: true,
            ..f
        };
        assert_eq!(
            refusal("TF 1", &silent(r.freshness(48_000, FS))).as_deref(),
            Some("TF 1: reference silent, no result to capture")
        );
        r.block(48_000, true);
        // Still within its renewals: stored, whatever the reference does now.
        assert_eq!(refusal("TF 1", &silent(r.freshness(48_000, FS))), None);
        assert_eq!(
            refusal("TF 1", &silent(r.freshness(48_000 * 11, FS))).as_deref(),
            Some("TF 1: reference silent, no current result to capture (the newest is 10.0 s old)")
        );
    }

    #[test]
    fn a_renewal_after_the_stall_makes_it_current_again() {
        let mut r = renewal();
        r.block(48_000, true);
        r.block(480_000, false);
        assert!(matches!(
            r.freshness(480_000, FS).verdict(),
            Verdict::Old { .. }
        ));
        r.block(481_000, true);
        assert_eq!(r.freshness(481_000, FS).verdict(), Verdict::Current);
    }

    #[test]
    fn starting_over_leaves_nothing_until_a_block_is_taken() {
        let mut r = renewal();
        r.block(48_000, true);
        r.start_over();
        r.block(49_000, false);
        let f = r.freshness(49_000, FS);
        assert_eq!(f.verdict(), Verdict::Nothing);
        assert_eq!(
            refusal("main", &f).expect("refused"),
            "main: no result to capture yet"
        );
        r.block(50_000, true);
        assert_eq!(r.freshness(50_000, FS).verdict(), Verdict::Current);
    }

    #[test]
    fn a_held_result_is_dated_by_its_own_audio() {
        let r = renewal();
        let f = r.held(Some(48_000), 48_000 + 600 * 48_000, FS);
        assert_eq!(
            refusal("x", &f).expect("refused"),
            "x: no current result to capture (the newest is 600.0 s old)"
        );
        let none = r.held(None, 96_000, FS);
        assert_eq!(
            refusal("x", &none).expect("refused"),
            "x: no result to capture yet"
        );
    }

    #[test]
    fn the_bound_is_a_few_hops_or_the_averaging_span() {
        assert_eq!(bound(4800, 0), 4 * 4800);
        assert_eq!(bound(4800, 10 * 48_000), 10 * 48_000);
        assert_eq!(bound(0, 0), 1);
    }
}
