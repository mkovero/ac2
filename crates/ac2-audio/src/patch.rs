//! Which of a stream's outputs ac2 links to their physical playback ports, on a host whose
//! stream channels are graph ports (JACK). Pure bookkeeping, shared by the JACK patch and the
//! fake backend's simulated graph, so the rules are tested without a server.
//!
//! The rules: an output the operator enables is linked once to its own-number playback port,
//! unless it is linked there already; disabling it removes only that link, and only if ac2
//! made it. A link made outside ac2 is never removed, and a link of ac2's that someone
//! removed is never made again behind the operator's back: the output shows as not linked
//! until it is disabled and enabled again.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

/// How one stream output is linked in the host's graph.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputLink {
    /// ac2 linked it to its own-number physical playback port, `port`; `others` are links
    /// made outside ac2 (a spare input, another client).
    Ours {
        /// The playback port (`system:playback_3`).
        port: String,
        /// Every other port it is linked to.
        others: Vec<String>,
    },
    /// Linked only by others: ac2 never removes these.
    Others {
        /// The ports it is linked to.
        ports: Vec<String>,
    },
    /// Not linked at all, though the device has a playback port of its number.
    NotLinked,
    /// The device has no playback port of its number (whatever else the output is linked
    /// to).
    NoPort,
}

/// One output's link state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputLinks {
    /// Stream output, zero-based.
    pub output: u16,
    /// How it is linked.
    pub link: OutputLink,
}

/// What the graph holds for one output, as read from the host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seen {
    /// Stream output, zero-based.
    pub output: u16,
    /// Its own-number physical playback port, if the device has one.
    pub own_port: Option<String>,
    /// Every port it is linked to now.
    pub linked: Vec<String>,
}

/// Links to make and remove, each `(output, playback port)`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// Links to make.
    pub connect: Vec<(u16, String)>,
    /// Links ac2 made that go.
    pub disconnect: Vec<(u16, String)>,
}

/// One stream's record of what ac2 did to its outputs' links.
#[derive(Clone, Debug, Default)]
pub struct PatchBook {
    /// Enabled outputs already handled: linked by ac2, found linked, or with no port.
    handled: BTreeSet<u16>,
    /// Links ac2 made and that still stood at the last reading, by output.
    made: BTreeMap<u16, String>,
}

impl PatchBook {
    /// Takes `outputs` as handled already: a reopened stream's book starts empty, and an
    /// output whose link of ac2's someone removed on the old stream stays unlinked on the
    /// new one, as it would have on the old.
    pub fn hold(&mut self, outputs: &[u16]) {
        self.handled.extend(outputs.iter().copied());
    }

    /// Forgets the links of ours that are gone from `seen` (someone removed them): they are
    /// not ours to make again.
    pub fn observe(&mut self, seen: &[Seen]) {
        self.made.retain(|o, port| {
            seen.iter()
                .find(|s| s.output == *o)
                .is_some_and(|s| s.linked.contains(port))
        });
    }

    /// What to do so the outputs in `enabled` are linked and the others carry no link of
    /// ours. Read [`Self::observe`] first.
    pub fn plan(&self, enabled: &[u16], seen: &[Seen]) -> Plan {
        let mut plan = Plan::default();
        for s in seen {
            let on = enabled.contains(&s.output);
            if on && !self.handled.contains(&s.output) {
                if let Some(p) = &s.own_port
                    && !s.linked.contains(p)
                {
                    plan.connect.push((s.output, p.clone()));
                }
            } else if !on && let Some(p) = self.made.get(&s.output) {
                plan.disconnect.push((s.output, p.clone()));
            }
        }
        plan
    }

    /// Records the plan as carried out (`failed`: the connects that did not happen) for
    /// `enabled`.
    pub fn done(&mut self, enabled: &[u16], plan: &Plan, failed: &[u16]) {
        for (o, p) in &plan.connect {
            if !failed.contains(o) {
                self.made.insert(*o, p.clone());
            }
        }
        for (o, _) in &plan.disconnect {
            self.made.remove(o);
        }
        self.handled.retain(|o| enabled.contains(o));
        for o in enabled {
            if !failed.contains(o) {
                self.handled.insert(*o);
            }
        }
    }

    /// The link state of each output in `seen`.
    pub fn links(&self, seen: &[Seen]) -> Vec<OutputLinks> {
        seen.iter()
            .map(|s| {
                let mine = self.made.get(&s.output).filter(|p| s.linked.contains(p));
                // No playback port comes first: with the port gone, no link of ours can be
                // told removed by hand, whatever else the output is linked to.
                let link = match mine {
                    _ if s.own_port.is_none() => OutputLink::NoPort,
                    Some(port) => OutputLink::Ours {
                        port: port.clone(),
                        others: s.linked.iter().filter(|l| *l != port).cloned().collect(),
                    },
                    None if !s.linked.is_empty() => OutputLink::Others {
                        ports: s.linked.clone(),
                    },
                    None => OutputLink::NotLinked,
                };
                OutputLinks {
                    output: s.output,
                    link,
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(output: u16, linked: &[&str]) -> Seen {
        Seen {
            output,
            own_port: Some(format!("system:playback_{}", output + 1)),
            linked: linked.iter().map(|s| (*s).to_owned()).collect(),
        }
    }

    fn run(book: &mut PatchBook, enabled: &[u16], s: &[Seen]) -> Plan {
        book.observe(s);
        let p = book.plan(enabled, s);
        book.done(enabled, &p, &[]);
        p
    }

    #[test]
    fn enabling_links_own_port_once_and_disabling_removes_only_ours() {
        let mut b = PatchBook::default();
        let s = [seen(0, &[]), seen(1, &[])];
        let p = run(&mut b, &[0], &s);
        assert_eq!(p.connect, vec![(0, "system:playback_1".into())]);
        assert!(p.disconnect.is_empty());
        let s = [seen(0, &["system:playback_1"]), seen(1, &[])];
        assert_eq!(run(&mut b, &[0], &s), Plan::default(), "nothing twice");
        assert!(matches!(b.links(&s)[0].link, OutputLink::Ours { .. }));
        assert_eq!(b.links(&s)[1].link, OutputLink::NotLinked);
        let p = run(&mut b, &[], &s);
        assert_eq!(p.disconnect, vec![(0, "system:playback_1".into())]);
    }

    #[test]
    fn a_foreign_link_is_never_removed_nor_taken_as_ours() {
        let mut b = PatchBook::default();
        // Output 1 already linked by hand to its own port and to a spare input.
        let s = [seen(0, &["ac2:in_19"]), seen(1, &["system:playback_2"])];
        let p = run(&mut b, &[0, 1], &s);
        assert_eq!(p.connect, vec![(0, "system:playback_1".into())]);
        let s = [
            seen(0, &["ac2:in_19", "system:playback_1"]),
            seen(1, &["system:playback_2"]),
        ];
        assert_eq!(
            b.links(&s)[0].link,
            OutputLink::Ours {
                port: "system:playback_1".into(),
                others: vec!["ac2:in_19".into()],
            }
        );
        assert_eq!(
            b.links(&s)[1].link,
            OutputLink::Others {
                ports: vec!["system:playback_2".into()]
            }
        );
        // Disabled: only ac2's own link goes.
        let p = run(&mut b, &[], &s);
        assert_eq!(p.disconnect, vec![(0, "system:playback_1".into())]);
    }

    #[test]
    fn a_link_removed_outside_is_not_made_again() {
        let mut b = PatchBook::default();
        run(&mut b, &[0], &[seen(0, &[])]);
        let s = [seen(0, &[])];
        assert_eq!(run(&mut b, &[0], &s), Plan::default());
        assert_eq!(b.links(&s)[0].link, OutputLink::NotLinked);
        // Disabled and enabled again: the operator's word, linked again.
        run(&mut b, &[], &s);
        let p = run(&mut b, &[0], &s);
        assert_eq!(p.connect, vec![(0, "system:playback_1".into())]);
    }

    #[test]
    fn a_held_output_is_not_linked_until_disabled_and_enabled() {
        let mut b = PatchBook::default();
        b.hold(&[0]);
        let s = [seen(0, &[]), seen(1, &[])];
        let p = run(&mut b, &[0, 1], &s);
        assert_eq!(
            p.connect,
            vec![(1, "system:playback_2".into())],
            "only the new one"
        );
        run(&mut b, &[1], &s);
        let p = run(&mut b, &[0, 1], &s);
        assert_eq!(p.connect, vec![(0, "system:playback_1".into())]);
    }

    #[test]
    fn no_port_is_shown_and_never_linked() {
        let mut b = PatchBook::default();
        let s = [Seen {
            output: 7,
            own_port: None,
            linked: Vec::new(),
        }];
        assert_eq!(run(&mut b, &[7], &s), Plan::default());
        assert_eq!(b.links(&s)[0].link, OutputLink::NoPort);
        // Linked elsewhere too, its port gone: still no port, never "linked by others".
        let s = [Seen {
            output: 7,
            own_port: None,
            linked: vec!["ac2:in_9".into(), "system:playback_8".into()],
        }];
        assert_eq!(b.links(&s)[0].link, OutputLink::NoPort);
    }

    #[test]
    fn a_failed_connect_is_tried_again() {
        let mut b = PatchBook::default();
        let s = [seen(0, &[])];
        b.observe(&s);
        let p = b.plan(&[0], &s);
        b.done(&[0], &p, &[0]);
        assert_eq!(b.plan(&[0], &s).connect.len(), 1);
    }
}
