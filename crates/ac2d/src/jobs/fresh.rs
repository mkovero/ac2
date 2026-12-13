//! How current a job's result is, for `trace.capture`: a stored trace claims to be what the
//! measurement read at its stamp, so a result the job has stopped renewing (its averages
//! held while the reference is silent, a remote input is missing or the rigs' clocks part)
//! must not be stored as if it were current.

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

impl Side {
    fn name(self) -> &'static str {
        match self {
            Side::Reference => "reference",
            Side::Measurement => "measurement",
        }
    }
}

/// Why there is no current result to capture, as far as the daemon can tell: the one place
/// a refusal's reason is named and worded.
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
    /// The measurement runs, but no audio stream is open to feed it.
    NoStream,
}

impl Stall {
    pub(crate) fn describe(self) -> String {
        match self {
            Stall::ReferenceSilent => "the reference input is silent".to_owned(),
            Stall::ReferenceWeak => "the reference input is too weak".to_owned(),
            Stall::Clipping => "an input clips".to_owned(),
            Stall::RemoteMissing(s) => {
                format!("the {} input's remote audio is not arriving", s.name())
            }
            Stall::RemoteUnplaced(s) => format!(
                "the {} input's remote audio is not held to this rig's clock",
                s.name()
            ),
            Stall::ClocksApart => "the clocks of the two rigs do not agree".to_owned(),
            Stall::NoStream => "no audio stream is open".to_owned(),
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

/// `trace.capture`'s refusal when `name` has no result at all.
pub(crate) fn no_result(name: &str, stall: Option<Stall>) -> String {
    match stall {
        Some(s) => format!("{name}: no result to capture yet ({})", s.describe()),
        None => format!("{name}: no result to capture yet"),
    }
}

/// `trace.capture`'s refusal of a result by its freshness; `None`: it may be stored.
pub(crate) fn refusal(name: &str, f: &Freshness) -> Option<String> {
    match f.verdict() {
        Verdict::Current => None,
        Verdict::Nothing(stall) => Some(no_result(name, stall)),
        Verdict::Old { age_s, stall } => {
            let why = stall.map_or(String::new(), |s| format!(": {}", s.describe()));
            Some(format!(
                "{name}: no current result to capture (the newest is {age_s:.1} s old{why})"
            ))
        }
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
            refusal("main", &f).expect("refused"),
            "main: no current result to capture (the newest is 180.0 s old: the reference \
             input is silent)"
        );
    }

    #[test]
    fn a_renewal_after_the_stall_makes_it_current_again() {
        let mut r = renewal();
        r.block(48_000, true, None);
        r.block(480_000, false, Some(Stall::RemoteMissing(Side::Reference)));
        assert!(matches!(
            r.freshness(480_000, FS).verdict(),
            Verdict::Old { .. }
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
            refusal("main", &f).expect("refused"),
            "main: no result to capture yet (the reference input is silent)"
        );
        r.block(50_000, true, None);
        assert_eq!(r.freshness(50_000, FS).verdict(), Verdict::Current);
    }

    #[test]
    fn a_held_result_is_dated_by_its_own_audio() {
        let r = renewal();
        let f = r.held(Some(48_000), 48_000 + 600 * 48_000, FS, Stall::ClocksApart);
        assert_eq!(
            refusal("x", &f).expect("refused"),
            "x: no current result to capture (the newest is 600.0 s old: the clocks of the \
             two rigs do not agree)"
        );
        let none = r.held(None, 96_000, FS, Stall::ClocksApart);
        assert_eq!(
            refusal("x", &none).expect("refused"),
            "x: no result to capture yet (the clocks of the two rigs do not agree)"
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
        assert_eq!(no_result("m", None), "m: no result to capture yet");
        let f = Renewal::new(bound(4800, 0)).freshness(10, FS);
        assert_eq!(
            refusal("m", &f).expect("refused"),
            "m: no result to capture yet"
        );
    }
}
