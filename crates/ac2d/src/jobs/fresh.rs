//! How current a job's result is, for `trace.capture`: a stored trace claims to be what the
//! measurement read at its stamp, so a result the job has stopped renewing (its averages
//! held while the reference is silent, a remote input is missing or the rigs' clocks part)
//! must not be stored as if it were current.

use std::sync::atomic::AtomicU64;
use std::sync::{Mutex, PoisonError};

use ac2_proto::model::{NoResult, ResultAge};
use ac2_proto::units::RigId;

use crate::remote::ColumnMarks;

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

/// Which input of a two-input measurement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Side {
    Reference,
    Measurement,
}

/// Why there is no current result to capture, as far as a job can tell; the wire names the
/// input ([`Stall::reason`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stall {
    ReferenceSilent,
    ReferenceWeak,
    Clipping,
    /// A remote input's samples did not arrive.
    RemoteMissing(Side),
    /// A remote input's samples are placed by count, not on this rig's clock.
    RemoteUnplaced(Side),
    /// The clocks of the two rigs are not judged to agree.
    ClocksApart,
}

impl Stall {
    /// As the wire says it, for a transfer whose reference and measurement inputs are
    /// `pair`, between this rig and `rig` where the daemon follows it as such.
    pub(crate) fn reason(self, pair: (u16, u16), rig: Option<RigId>) -> NoResult {
        let input = |s: Side| match s {
            Side::Reference => pair.0,
            Side::Measurement => pair.1,
        };
        match self {
            Stall::ReferenceSilent => NoResult::ReferenceSilent { input: pair.0 },
            Stall::ReferenceWeak => NoResult::ReferenceWeak { input: pair.0 },
            Stall::Clipping => NoResult::Clipping,
            Stall::RemoteMissing(s) => NoResult::RemoteMissing { input: input(s) },
            Stall::RemoteUnplaced(s) => NoResult::RemoteUnplaced { input: input(s) },
            Stall::ClocksApart => NoResult::ClocksApart { rig },
        }
    }

    /// What a block's remote marks say against the two columns: an unplaced column first
    /// (it restarts the averages whether or not a sample is missing), the reference first.
    pub(crate) fn remote(
        marks: &ColumnMarks,
        reference: usize,
        measurement: usize,
    ) -> Option<Self> {
        let cols = [
            (reference, Side::Reference),
            (measurement, Side::Measurement),
        ];
        let unplaced = cols
            .iter()
            .find(|(c, _)| marks.get(*c).is_some_and(|m| m.count_placed))
            .map(|(_, s)| Stall::RemoteUnplaced(*s));
        unplaced.or_else(|| {
            cols.iter()
                .find(|(c, _)| !marks.gaps(*c).is_empty())
                .map(|(_, s)| Stall::RemoteMissing(*s))
        })
    }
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
    pub(crate) stall: Option<Stall>,
}

/// What [`Freshness::verdict`] makes of a result.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Verdict {
    Current,
    /// Nothing taken in since the averages started over or the stimulus changed.
    Nothing(Option<Stall>),
    /// Not renewed for `age_s` seconds of audio, longer than its cadence allows.
    Old {
        age_s: f64,
        stall: Option<Stall>,
    },
}

impl Freshness {
    pub(crate) fn verdict(&self) -> Verdict {
        let Some(renewed) = self.renewed else {
            return Verdict::Nothing(self.stall);
        };
        let age = self.newest.saturating_sub(renewed);
        if age > self.bound {
            Verdict::Old {
                age_s: age as f64 / self.fs,
                stall: self.stall,
            }
        } else {
            Verdict::Current
        }
    }
}

impl Verdict {
    /// As the wire says it (see [`Stall::reason`] for `pair` and `rig`).
    pub(crate) fn status(self, pair: (u16, u16), rig: Option<RigId>) -> Judged {
        let why = |s: Option<Stall>| s.map(|s| s.reason(pair, rig));
        match self {
            Verdict::Current => Judged::Current,
            Verdict::Nothing(s) => Judged::Nothing(why(s).unwrap_or(NoResult::NotMeasuredYet)),
            Verdict::Old { age_s, stall } => Judged::Old(ResultAge {
                age_s: age_s as f32,
                why: why(stall),
            }),
        }
    }
}

/// A [`Verdict`] in the wire's terms.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Judged {
    Current,
    Nothing(NoResult),
    Old(ResultAge),
}

/// What a job thread leaves for the control thread after each pass: its result generation
/// and how current its result is, read by the control thread on its own schedule so the
/// state follows the verdict without a message per block.
#[derive(Debug, Default)]
pub(crate) struct Shared {
    /// The analysis's result generation, as of its last drain.
    pub(crate) generation: AtomicU64,
    verdict: Mutex<Option<Verdict>>,
}

impl Shared {
    /// After a pass: `fresh` the analysis's freshness, `generation` its result generation.
    /// An analysis that keeps no freshness has a current result once it formed one.
    pub(crate) fn note(&self, fresh: Option<Freshness>, generation: Option<u64>) {
        let v = match (fresh, generation) {
            (Some(f), _) => Some(f.verdict()),
            (None, Some(g)) if g > 0 => Some(Verdict::Current),
            (None, Some(_)) => Some(Verdict::Nothing(None)),
            (None, None) => None,
        };
        *self.verdict.lock().unwrap_or_else(PoisonError::into_inner) = v;
    }

    /// The verdict of the last pass; `None` before the first, or for an analysis with no
    /// result to capture.
    pub(crate) fn verdict(&self) -> Option<Verdict> {
        *self.verdict.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The renewal bookkeeping of a job whose averages a gate can hold.
#[derive(Debug)]
pub(crate) struct Renewal {
    bound: u64,
    renewed: Option<u64>,
    stall: Option<Stall>,
}

impl Renewal {
    pub(crate) fn new(bound: u64) -> Self {
        Self {
            bound,
            renewed: None,
            stall: None,
        }
    }

    /// The averages started over, or the stimulus changed: nothing before counts.
    pub(crate) fn start_over(&mut self) {
        self.renewed = None;
    }

    /// A block ending at `end` went into the averages (`took`), or did not, for `stall`.
    pub(crate) fn block(&mut self, end: u64, took: bool, stall: Option<Stall>) {
        if took {
            self.renewed = Some(end);
            self.stall = None;
        } else {
            self.stall = stall;
        }
    }

    pub(crate) fn freshness(&self, newest: u64, fs: f64) -> Freshness {
        Freshness {
            renewed: self.renewed,
            newest,
            bound: self.bound,
            fs,
            stall: self.stall,
        }
    }

    /// As [`Renewal::freshness`], for a result held from `held_end` with nothing renewing it.
    pub(crate) fn held(
        &self,
        held_end: Option<u64>,
        newest: u64,
        fs: f64,
        why: Stall,
    ) -> Freshness {
        Freshness {
            renewed: held_end,
            newest,
            bound: self.bound,
            fs,
            stall: Some(why),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FS: f64 = 48_000.0;
    const PAIR: (u16, u16) = (3, 256);

    fn judged(f: &Freshness) -> Judged {
        f.verdict().status(PAIR, None)
    }

    fn renewal() -> Renewal {
        Renewal::new(bound(4800, 0))
    }

    #[test]
    fn a_fed_result_is_current_within_its_missed_renewals() {
        let mut r = renewal();
        r.block(48_000, true, None);
        assert_eq!(r.freshness(48_000, FS).verdict(), Verdict::Current);
        r.block(48_000 + 4 * 4800, false, Some(Stall::ReferenceWeak));
        assert_eq!(
            r.freshness(48_000 + 4 * 4800, FS).verdict(),
            Verdict::Current
        );
    }

    #[test]
    fn a_starved_result_ages_in_stream_samples() {
        let mut r = renewal();
        r.block(48_000, true, None);
        let newest = 48_000 + 4 * 4800 + 1;
        r.block(newest, false, Some(Stall::ReferenceSilent));
        let v = r.freshness(newest, FS).verdict();
        assert_eq!(
            v,
            Verdict::Old {
                age_s: (4.0 * 4800.0 + 1.0) / FS,
                stall: Some(Stall::ReferenceSilent)
            }
        );
        // Minutes later it is still refused, however often it is asked.
        let late = 48_000 + 180 * 48_000;
        let f = r.freshness(late, FS);
        assert_eq!(
            judged(&f),
            Judged::Old(ResultAge {
                age_s: 180.0,
                why: Some(NoResult::ReferenceSilent { input: 3 })
            })
        );
    }

    #[test]
    fn a_renewal_after_the_stall_makes_it_current_again() {
        let mut r = renewal();
        r.block(48_000, true, None);
        r.block(
            480_000,
            false,
            Some(Stall::RemoteMissing(Side::Measurement)),
        );
        assert!(matches!(
            judged(&r.freshness(480_000, FS)),
            Judged::Old(ResultAge {
                why: Some(NoResult::RemoteMissing { input: 256 }),
                ..
            })
        ));
        r.block(481_000, true, None);
        assert_eq!(r.freshness(481_000, FS).verdict(), Verdict::Current);
    }

    #[test]
    fn starting_over_leaves_nothing_until_a_block_is_taken() {
        let mut r = renewal();
        r.block(48_000, true, None);
        r.start_over();
        r.block(49_000, false, Some(Stall::ReferenceSilent));
        let f = r.freshness(49_000, FS);
        assert_eq!(f.verdict(), Verdict::Nothing(Some(Stall::ReferenceSilent)));
        assert_eq!(
            judged(&f),
            Judged::Nothing(NoResult::ReferenceSilent { input: 3 })
        );
        r.block(50_000, true, None);
        assert_eq!(r.freshness(50_000, FS).verdict(), Verdict::Current);
    }

    #[test]
    fn a_held_result_is_dated_by_its_own_audio() {
        let r = renewal();
        let f = r.held(Some(48_000), 48_000 + 600 * 48_000, FS, Stall::ClocksApart);
        let rig = Some(RigId(9));
        assert_eq!(
            f.verdict().status(PAIR, rig),
            Judged::Old(ResultAge {
                age_s: 600.0,
                why: Some(NoResult::ClocksApart { rig })
            })
        );
        let none = r.held(None, 96_000, FS, Stall::ClocksApart);
        assert_eq!(
            none.verdict().status(PAIR, rig),
            Judged::Nothing(NoResult::ClocksApart { rig })
        );
    }

    #[test]
    fn the_bound_is_a_few_hops_or_the_averaging_span() {
        assert_eq!(bound(4800, 0), 4 * 4800);
        assert_eq!(bound(4800, 10 * 48_000), 10 * 48_000);
        assert_eq!(bound(0, 0), 1);
    }

    #[test]
    fn no_reason_is_invented() {
        let f = Renewal::new(bound(4800, 0)).freshness(10, FS);
        assert_eq!(judged(&f), Judged::Nothing(NoResult::NotMeasuredYet));
        let mut r = renewal();
        r.block(48_000, true, None);
        r.block(48_000 * 60, false, None);
        assert_eq!(
            judged(&r.freshness(48_000 * 60, FS)),
            Judged::Old(ResultAge {
                age_s: 59.0,
                why: None
            })
        );
    }

    #[test]
    fn the_shared_verdict_is_the_last_pass() {
        let s = Shared::default();
        assert_eq!(s.verdict(), None);
        s.note(None, Some(0));
        assert_eq!(s.verdict(), Some(Verdict::Nothing(None)));
        s.note(None, Some(3));
        assert_eq!(s.verdict(), Some(Verdict::Current));
        let mut r = renewal();
        r.block(48_000, false, Some(Stall::Clipping));
        s.note(Some(r.freshness(48_000, FS)), Some(3));
        assert_eq!(s.verdict(), Some(Verdict::Nothing(Some(Stall::Clipping))));
        s.note(None, None);
        assert_eq!(s.verdict(), None);
    }
}
