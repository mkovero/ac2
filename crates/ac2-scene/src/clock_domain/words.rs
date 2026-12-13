//! Reading the domains once worked out: whether two rigs share a clock, and the words behind
//! each tag — the tooltips, the line of a standing relation beside a stream's verdict, and
//! the sentence of how two rigs differ.

use super::*;

impl ClockDomains {
    /// Adds to each tag resting on a stream's verdict the line of a standing relation that
    /// would tag the rig otherwise: the operator sees both, the tag stays the stream's.
    pub(super) fn add_beside(&mut self) {
        for (i, t) in self.rigs.iter_mut().enumerate() {
            let (Some(tag), Some(tip)) = (&t.tag, &mut t.tip) else {
                continue;
            };
            for b in self.beside[i].iter().flatten() {
                // Already in the tip as what the tag rests on, or the same tag again; a
                // verdict still being measured and one that cannot be had are both no
                // verdict, so neither is news beside the other.
                let no_verdict = |t: &str| t == "TIMING" || t == "UNKNOWN";
                let same = tag.starts_with(b.tag) || (no_verdict(tag) && no_verdict(b.tag));
                if !same {
                    tip.push('\n');
                    tip.push_str(&b.line);
                }
            }
        }
    }

    /// Whether rigs `a` and `b` (indices into the list given) count samples on one clock,
    /// for a measurement across the two. Panics on an index outside the list.
    pub fn same_domain(&self, a: usize, b: usize) -> SameDomain {
        if a == b {
            return SameDomain::Yes;
        }
        for i in [a, b] {
            if self.rigs[i].domain == Domain::NoStream {
                return SameDomain::CantTell {
                    reason: format!("{} has no audio stream", self.names[i]),
                };
            }
        }
        if let (Domain::Group { index: x, .. }, Domain::Group { index: y, .. }) =
            (self.rigs[a].domain, self.rigs[b].domain)
            && x == y
        {
            return SameDomain::Yes;
        }
        match &self.pairs[a][b] {
            Pair::Differ(_) => SameDomain::No {
                reason: self.sentence(a, b),
            },
            Pair::CantTell(why) | Pair::Measuring(why) => SameDomain::CantTell {
                reason: why.join(" · "),
            },
            // Agreeing rigs outside one group: the chain they are in contradicts itself.
            Pair::Agree { .. } | Pair::Stated | Pair::Skip => SameDomain::CantTell {
                reason: self.broken[a]
                    .clone()
                    .or_else(|| self.broken[b].clone())
                    .unwrap_or_else(|| "nothing compares the two clocks".into()),
            },
        }
    }

    /// How rigs `a` and `b` differ, as a sentence: *cm4 runs +6.0 ppm against pupu (by each
    /// rig's system clock)*.
    pub(super) fn sentence(&self, a: usize, b: usize) -> String {
        let (an, bn) = (&self.names[a], &self.names[b]);
        match &self.pairs[a][b] {
            Pair::Differ(Differ::Rates) => {
                format!("{an} runs at {}, {bn} at {}", self.rate(a), self.rate(b))
            }
            Pair::Differ(Differ::Cross { ppm, over, levels }) => {
                let head = format!(
                    "{an} runs {} ppm against {bn} over {} s",
                    format::signed(*ppm, 1),
                    format::fixed(*over, 0)
                );
                match levels {
                    None => head,
                    Some(d) => with_levels(head, d),
                }
            }
            Pair::Differ(Differ::OwnClock { who, ppm, levels }) => {
                let head = format!(
                    "{who}'s interface runs {} ppm off its system clock",
                    format::signed(*ppm, 1)
                );
                match levels {
                    None => head,
                    Some(d) => with_levels(head, d),
                }
            }
            Pair::Differ(Differ::BySystemClocks { ppm }) => format!(
                "{an} runs {} ppm against {bn} by system clocks",
                format::signed(*ppm, 1)
            ),
            Pair::Differ(Differ::Tracked {
                resampled,
                onto,
                ppm,
            }) => {
                let rate =
                    ppm.map_or_else(String::new, |p| format!(", {} ppm", format::signed(p, 1)));
                format!("{resampled} resampled onto {onto}'s clock{rate}")
            }
            Pair::Stated => format!("{an} and {bn}: {}", crate::between_rigs::SHARED_CLOCK),
            _ => format!("{an} and {bn} are not shown to differ"),
        }
    }

    fn rate(&self, i: usize) -> String {
        self.rates[i].map_or_else(|| format::NO_VALUE.to_owned(), rate_text)
    }

    /// A group member's tooltip: the other rigs and the basis.
    pub(super) fn group_tip(&self, i: usize, members: &[usize], basis: Basis) -> String {
        let others: Vec<usize> = members.iter().copied().filter(|&j| j != i).collect();
        let names = list(others.iter().map(|&j| self.names[j].as_str()));
        let tol = format::fixed(AGREE_PPM, 0);
        // Every other member by statement: the operator's word, no tolerance to it.
        if others
            .iter()
            .all(|&j| matches!(self.pairs[i][j], Pair::Stated))
        {
            return format!("{} with {names}", crate::between_rigs::SHARED_CLOCK);
        }
        match basis {
            Basis::BetweenRigs => {
                // One other rig: the figure the verdict rests on, this rig against it.
                let figure = match (others.as_slice(), &self.pairs[i][others[0]]) {
                    (
                        [_],
                        Pair::Agree {
                            figure: Some((ppm, span)),
                            levels,
                            ..
                        },
                    ) => format!(
                        " ({} ppm over {} s)",
                        format::signed(*ppm, if levels.is_some() { 2 } else { 1 }),
                        format::fixed(*span, 0)
                    ),
                    _ => String::new(),
                };
                format!("clocks agree with {names} within {tol} ppm{figure}")
            }
            Basis::SystemClocks => {
                format!("rates agree with {names} within {tol} ppm by system clocks")
            }
        }
    }

    /// The tooltip of a rig that differs from every other: the rates first (rigs at one
    /// rate named together), then each other difference.
    pub(super) fn own_tip(&self, i: usize, others: impl Iterator<Item = usize>) -> String {
        let mut by_rate: Vec<(u32, Vec<&str>)> = Vec::new();
        let mut rest = Vec::new();
        for j in others {
            match (&self.pairs[i][j], self.rates[j]) {
                (Pair::Differ(Differ::Rates), Some(hz)) => {
                    match by_rate.iter_mut().find(|(r, _)| *r == hz) {
                        Some((_, names)) => names.push(&self.names[j]),
                        None => by_rate.push((hz, vec![&self.names[j]])),
                    }
                }
                _ => push_new(&mut rest, self.sentence(i, j)),
            }
        }
        let mut parts = Vec::new();
        if !by_rate.is_empty() {
            let theirs: Vec<String> = by_rate
                .into_iter()
                .map(|(hz, names)| format!("{} at {}", list(names.into_iter()), rate_text(hz)))
                .collect();
            parts.push(format!("{} here; {}", self.rate(i), theirs.join(", ")));
        }
        parts.extend(rest);
        parts.join(" · ")
    }

    /// The tooltip of a rig the evidence cannot place, in the words the app's other texts use
    /// for it: *can't tell*, then each missing fact once.
    pub(super) fn cant_tell_tip(&self, i: usize, others: impl Iterator<Item = usize>) -> String {
        let mut parts = Vec::new();
        if let Some(why) = &self.broken[i] {
            parts.push(why.clone());
        }
        for j in others {
            if let Pair::CantTell(why) | Pair::Measuring(why) = &self.pairs[i][j] {
                for w in why {
                    push_new(&mut parts, w.clone());
                }
            }
        }
        format!("can't tell: {}", parts.join(" · "))
    }
}
