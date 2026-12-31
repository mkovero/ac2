//! Panes and the measurement list across rigs: the list is a tree rooted at the rig shown,
//! then at each rig that rig's daemon is paired with, a rig's rows under its heading (its
//! branch folds); a row of a paired rig drags onto a pane, and the drop sets the pane on
//! that rig; pins stay right as rigs come and go (a pin to the rig shown is its own pane
//! again, and measurement names wait by rig id for a rig not held); the layout prefs name
//! each pinned pane's rig.
//!
//! A rig this app holds that the rig shown is not paired with is reached through the
//! drop-down alone: the list is what the rig shown is connected to, so neither its rows
//! nor its curves are offered, and a pane left on it says so until it is shown or paired.
//!
//! A pane is pinned by the rig's id, never by where it is reached: a rig reached on another
//! address (a new IP, network mode turned on) is the same rig, and its panes come back.

use super::*;
use crate::state::panes::drag::RowDrop;
use ac2_proto::model::{RemoteLink, StandingRig};
use ac2_scene::clock_domain::{DomainTag, Levels, RigClockFacts, clock_domains};
use ac2_scene::meas_list::{Mark, TreeKey, TreeRow};
use ac2_scene::rig_tree::{
    Away, ClockTag, ClockVerdict, Heard, Pairing, RigAudio, RigRoot, rig_away_heading, rig_branch,
};

/// The rows of the rigs not shown that something has read since the last message. Each is
/// built the first time it is read, with its rig swapped in, and kept until the next message:
/// building one costs milliseconds, and messages come in hundreds between two frames.
#[derive(Debug, Default)]
pub(crate) struct RigLists {
    /// Each rig's part of the measurement list.
    rows: BTreeMap<RigId, Vec<TreeRow>>,
    /// Each rig's every row, those inside folded groups too: what the palette searches.
    every: BTreeMap<RigId, Vec<TreeRow>>,
}

impl RigLists {
    /// A message may have changed any of them: the next read builds them again.
    pub(super) fn outdated(&mut self) {
        self.rows.clear();
        self.every.clear();
    }
}

impl AppState {
    /// The rigs the rig shown's daemon is paired with, each by its id with the name it
    /// goes by: the rigs that daemon may take inputs from (its `remote.peers`, in its order),
    /// then the rigs this app holds whose daemon lists the rig shown among its own. A
    /// pairing is the two daemons', whichever side takes: either side shown lists the other.
    /// Both sides are read from the daemons' mirrored state, matched by rig id: a name is
    /// what a rig is called, never which rig it is.
    pub fn paired_rigs(&self) -> Vec<(RigId, String)> {
        let shown = self.active();
        let mut v: Vec<(RigId, String)> = Vec::new();
        let takes = self
            .find_rig(shown)
            .and_then(|r| r.daemon())
            .into_iter()
            .flat_map(|s| &s.remote.peers)
            .map(|p| match self.find_rig(p.rig) {
                Some(r) => (p.rig, self.rig_label(r)),
                None => (p.rig, p.name.clone()),
            });
        let gives = self
            .rigs_in_order()
            .into_iter()
            .filter(|r| {
                r.daemon()
                    .is_some_and(|s| s.remote.peers.iter().any(|p| p.rig == shown))
            })
            .map(|r| (r.id, self.rig_label(r)));
        for (id, name) in takes.chain(gives) {
            if id != shown && !v.iter().any(|(r, _)| *r == id) {
                v.push((id, name));
            }
        }
        v
    }

    /// Rig `r`'s rows and curves are within reach of the screen: it is the rig shown, or
    /// that rig's daemon is paired with it. The one rule for what the list offers, what a
    /// pane takes and what a pane draws of another rig.
    pub fn rig_in_reach(&self, r: RigId) -> bool {
        r == self.active() || self.paired_rigs().iter().any(|(id, _)| *id == r)
    }

    /// This app reads rig `r`, one paired with the rig shown: connected to it, its state
    /// mirrored. The list has its rows; of any other paired rig it has the heading alone.
    pub(super) fn reads(r: &RigState) -> bool {
        r.daemon().is_some() && matches!(r.conn, ConnState::Connected { .. })
    }

    /// The rigs paired with the rig shown that this app reads, in the list's order.
    fn read_rigs(&self) -> impl Iterator<Item = &RigState> {
        self.paired_rigs()
            .into_iter()
            .filter_map(|(id, _)| self.find_rig(id))
            .filter(|r| Self::reads(r))
    }

    /// Rig `id`'s part of the list, a rig not shown: no row marked, as the keys act on the
    /// shown rig's selection.
    pub(super) fn other_rows(&mut self, id: RigId) -> &[TreeRow] {
        if !self.others.rig_lists.rows.contains_key(&id)
            && let Some(mut rows) = self.visit(id, |st| st.tree_rows())
        {
            for r in &mut rows {
                r.mark = Mark::None;
            }
            self.others.rig_lists.rows.insert(id, rows);
        }
        self.others.rig_lists.rows.get(&id).map_or(&[], |v| v)
    }

    /// What rig `r`'s audio stream runs at, for its heading: the rate, else what the top
    /// bar says of a rig without one.
    fn rig_audio(r: &RigState) -> RigAudio {
        match r.daemon() {
            Some(s) => match &s.stream.open {
                Some(o) => RigAudio::Rate(o.sample_rate_hz),
                None if s.measurements.is_empty() => RigAudio::NoStream,
                None => RigAudio::NoAudio,
            },
            None => RigAudio::NoStream,
        }
    }

    /// Rig `r`'s daemon answers as of `now`: connected, and a keepalive within the timeout.
    /// Otherwise its mirror holds what was, not what is, whether the link is down or the
    /// daemon stopped answering with the socket still up.
    fn answering(r: &RigState, now: std::time::Instant) -> bool {
        matches!(r.conn, ConnState::Connected { .. })
            && r.mirror.as_ref().is_some_and(|m| m.responding(now))
    }

    /// The rig shown's daemon's standing relation with paired rig `id`: the clocks and the
    /// stream it hears in that rig's levels. None while the rig shown's daemon is not
    /// answering at `now`: what it heard then is not what it hears.
    fn standing_with(shown: &RigState, id: RigId, now: std::time::Instant) -> Option<&StandingRig> {
        if !Self::answering(shown, now) {
            return None;
        }
        shown.daemon()?.remote.standing.iter().find(|s| s.rig == id)
    }

    /// Rig `r`'s daemon's wall time at the app's `client_now`, by the offset the link to it
    /// estimated; `None` before one is known.
    pub(super) fn rig_now(
        r: &RigState,
        client_now: ac2_proto::units::WallNs,
    ) -> Option<ac2_proto::units::WallNs> {
        let offset = r.mirror.as_ref()?.clock_offset_ns?;
        let t = i128::from(client_now.0) + offset;
        Some(ac2_proto::units::WallNs(
            t.clamp(0, i128::from(u64::MAX)) as u64
        ))
    }

    /// A paired rig's stream as its levels have it, for a rig this app does not read; `None`
    /// while the link between the daemons is down, when nothing is heard of it.
    fn heard_audio(s: &StandingRig) -> Option<RigAudio> {
        (s.link == RemoteLink::Up).then(|| {
            s.stream
                .as_ref()
                .map_or(RigAudio::NoStream, |x| RigAudio::Rate(x.sample_rate_hz))
        })
    }

    /// The clock domain of each rig listed, the rig shown first and then `paired` in order,
    /// judged together: a tag says which of the others a rig agrees with. A rig this app
    /// does not read at `now` (not held, its link down, or its daemon not answering, so
    /// its mirror's clocks are stale) has the stream the rig shown's daemon hears in its
    /// levels, else none: the app then knows neither its rate nor its clocks, so it gets
    /// no tag and no other rig is compared with it.
    fn clock_tags(
        &self,
        now: std::time::Instant,
        shown: &RigState,
        paired: &[(RigId, String)],
    ) -> Vec<DomainTag> {
        let unread = ac2_proto::model::Clocks::default();
        // Each daemon's marks age on its own clock.
        let client_now = super::sessions_impl::wall_now();
        let read = |id: RigId| {
            let r = self.find_rig(id).filter(|r| Self::answering(r, now))?;
            Some((r.daemon()?, Self::rig_now(r, client_now)))
        };
        let names: Vec<String> = std::iter::once(self.rig_label(shown))
            .chain(paired.iter().map(|(_, n)| n.clone()))
            .collect();
        let facts: Vec<RigClockFacts<'_>> = std::iter::once(shown.id)
            .chain(paired.iter().map(|(id, _)| *id))
            .zip(&names)
            .map(|(id, name)| match read(id) {
                Some((s, now)) => RigClockFacts {
                    id: Some(id),
                    name,
                    rate_hz: s.stream.open.as_ref().map(|o| o.sample_rate_hz),
                    clocks: &s.clocks,
                    between: &s.remote.rigs,
                    levels: Some(Levels {
                        remote: &s.remote,
                        now,
                    }),
                },
                None => RigClockFacts {
                    id: Some(id),
                    name,
                    rate_hz: Self::standing_with(shown, id, now)
                        .and_then(Self::heard_audio)
                        .and_then(|a| match a {
                            RigAudio::Rate(hz) => Some(hz),
                            RigAudio::NoStream | RigAudio::NoAudio => None,
                        }),
                    clocks: &unread,
                    between: &[],
                    levels: None,
                },
            })
            .collect();
        clock_domains(&facts).rigs
    }

    /// Rig `r`'s branch of the list over its rows `rows`; `pairing` for a rig not shown,
    /// `clock` its tag among the rigs listed.
    fn rig_rows(
        &self,
        now: std::time::Instant,
        r: &RigState,
        rows: Vec<TreeRow>,
        pairing: Option<&Pairing>,
        clock: &DomainTag,
    ) -> Vec<TreeRow> {
        let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
        let (measurements, traces) = r.daemon().map_or((0, 0), |s| {
            (count(s.measurements.len()), count(s.traces.len()))
        });
        let name = self.rig_label(r);
        let root = RigRoot {
            rig: r.id,
            name: &name,
            shown: pairing.is_none(),
            folded: self.rig_folded(r.id),
            measurements,
            traces,
            audio: Self::rig_audio(r),
            clock: clock
                .tag
                .as_deref()
                .zip(clock.tip.as_deref())
                .map(|(tag, tip)| ClockTag { tag, tip }),
            pairing,
            system: self.system_time(r, now),
        };
        rig_branch(&root, rows)
    }

    /// The measurement list as drawn: the rig shown's root first, then a root per rig its
    /// daemon is paired with, in that daemon's order, and under each (unfolded) that rig's
    /// rows, each row with its rig. One rig is a root too, so the list always says whose
    /// rows it lists; a lone rig with no daemon yet has nothing to list. A paired rig this
    /// app does not read (not connected to it, or its link down) is its heading alone: the
    /// pairing is the rig shown's to report, the measurements are not.
    pub fn list_rows(&mut self, now: std::time::Instant) -> Vec<(RigId, TreeRow)> {
        // A folded branch is its heading: its rows are not needed.
        let unfolded: Vec<RigId> = self
            .read_rigs()
            .map(|r| r.id)
            .filter(|id| !self.rig_folded(*id))
            .collect();
        for id in unfolded {
            self.other_rows(id);
        }
        self.listed(now)
    }

    /// [`Self::list_rows`] once the rows of each unfolded branch are read.
    fn listed(&self, now: std::time::Instant) -> Vec<(RigId, TreeRow)> {
        let mut v = Vec::new();
        let Some(shown) = self.find_rig(self.active()) else {
            return v;
        };
        let paired = self.paired_rigs();
        if paired.is_empty() && shown.daemon().is_none() {
            return v;
        }
        let clocks = self.clock_tags(now, shown, &paired);
        let own = self.rig_rows(now, shown, self.tree_rows(), None, &clocks[0]);
        v.extend(own.into_iter().map(|row| (shown.id, row)));
        let remote = shown.daemon().map(|s| &s.remote);
        let inputs = shown
            .daemon()
            .and_then(|s| s.stream.open.as_ref())
            .map_or(&[][..], |o| &o.config.remote_inputs[..]);
        for ((id, name), clock) in paired.into_iter().zip(&clocks[1..]) {
            // One verdict on a heading: a rig with a clock tag says the clocks there.
            let verdict = match clock.tag {
                Some(_) => ClockVerdict::OnTag,
                None => ClockVerdict::InWords,
            };
            let standing = Self::standing_with(shown, id, now);
            let pairing = match remote.map_or(Pairing::Plain, |r| {
                ac2_scene::rig_tree::pairing_text(r, inputs, id, verdict)
            }) {
                // No input from it: the link the levels come over is what the pairing says.
                Pairing::Plain => standing
                    .and_then(|s| Pairing::link(&self.rig_label(shown), &name, &s.link))
                    .unwrap_or(Pairing::Plain),
                p => p,
            };
            let heard = standing.and_then(Self::heard_audio).map(|audio| Heard {
                audio,
                clock: clock
                    .tag
                    .as_deref()
                    .zip(clock.tip.as_deref())
                    .map(|(tag, tip)| ClockTag { tag, tip }),
            });
            match self.find_rig(id) {
                Some(r) if Self::reads(r) => {
                    let rows = self.others.rig_lists.rows.get(&id);
                    let rows = rows.cloned().unwrap_or_default();
                    v.extend(
                        self.rig_rows(now, r, rows, Some(&pairing), clock)
                            .into_iter()
                            .map(|row| (id, row)),
                    );
                }
                Some(r) => {
                    let name = self.rig_label(r);
                    v.push((
                        id,
                        rig_away_heading(id, &name, &pairing, Away::Unreachable, heard),
                    ));
                }
                None => v.push((
                    id,
                    rig_away_heading(id, &name, &pairing, Away::NotConnected, heard),
                )),
            }
        }
        v
    }

    /// The list has a stored trace, in a folded group or branch too.
    pub fn lists_a_trace(&self) -> bool {
        self.daemon().is_some_and(|s| !s.traces.is_empty())
            || self
                .read_rigs()
                .filter_map(|r| r.daemon())
                .any(|s| !s.traces.is_empty())
    }

    /// What a click on row `key` of rig `rig`'s part of the list sends: a row of a rig not
    /// shown shows that rig first. `None`: the row is no button (the session's heading, the
    /// rig shown's own).
    pub fn row_click(&self, rig: RigId, key: TreeKey) -> Option<Msg> {
        let shown = self.active();
        let on_rig = |m: Msg| {
            if rig == shown {
                m
            } else {
                Msg::OnRig(rig, Box::new(m))
            }
        };
        Some(match key {
            TreeKey::Meas(id) => on_rig(Msg::SelectMeas(id)),
            TreeKey::Math(id) => on_rig(Msg::SelectMath(id)),
            TreeKey::Live(id) => on_rig(Msg::SelectLive(id)),
            TreeKey::Trace(id) => on_rig(Msg::SelectTrace(id)),
            TreeKey::Imported => on_rig(Msg::ToggleGroup(ac2_proto::model::TraceOwner::Imported)),
            TreeKey::Rig => on_rig(Msg::OpenRig),
            TreeKey::RigName(r) if r != shown => Msg::ShowRig(r),
            TreeKey::Session | TreeKey::RigName(_) => return None,
        })
    }

    /// The tree's measurements, their live curves, stored and math traces as the palette
    /// finds them by name: the rig shown's, then each paired rig's this app reads, every row
    /// in folded groups and folded branches too. Another rig's say whose they are: two rigs
    /// may have measurements of one name.
    pub fn palette_rows(&mut self) -> Vec<crate::palette::TreeName> {
        let others: Vec<RigId> = self.read_rigs().map(|r| r.id).collect();
        for id in &others {
            if !self.others.rig_lists.every.contains_key(id)
                && let Some(rows) = self.visit(*id, |st| st.tree_rows_folded(&BTreeSet::new()))
            {
                self.others.rig_lists.every.insert(*id, rows);
            }
        }
        self.palette_names(&others)
    }

    /// [`Self::palette_rows`] once every row of the rigs `others` is read.
    fn palette_names(&self, others: &[RigId]) -> Vec<crate::palette::TreeName> {
        use crate::palette::TreeName;
        let shown = self.active();
        let own = self.tree_rows_folded(&BTreeSet::new());
        let every = &self.others.rig_lists.every;
        let lists = others
            .iter()
            .filter_map(|id| Some((*id, &every.get(id)?[..])));
        std::iter::once((shown, &own[..]))
            .chain(lists)
            .flat_map(|(rig, rows)| {
                let held = self.find_rig(rig);
                let whose = (rig != shown)
                    .then(|| held.map(|r| self.rig_label(r)))
                    .flatten();
                let meas = held.and_then(|r| r.daemon()).map(|s| &s.measurements);
                rows.iter().filter_map(move |r| {
                    let (kind, name) = match r.key {
                        TreeKey::Meas(id) => (
                            "Measurement",
                            &meas?.iter().find(|m| m.id == id)?.config.name[..],
                        ),
                        TreeKey::Live(_) => ("Measurement", &r.name[..]),
                        TreeKey::Trace(_) | TreeKey::Math(_) => ("Trace", &r.name[..]),
                        _ => return None,
                    };
                    let name = match &whose {
                        Some(w) => format!("{name} · {w}"),
                        None => name.to_owned(),
                    };
                    Some(TreeName {
                        rig,
                        key: r.key,
                        kind,
                        name,
                    })
                })
            })
            .collect()
    }

    /// What the palette says of the rigs it could not search: each rig paired with the rig
    /// shown whose part of the list the app does not read, in the tree's words: not
    /// connected to it (`pupu: not connected, not searched`), or held with its link down
    /// (`pupu: unreachable, not searched`).
    pub fn palette_unsearched(&self) -> Vec<String> {
        self.paired_rigs()
            .into_iter()
            .filter(|(id, _)| !self.find_rig(*id).is_some_and(Self::reads))
            .map(|(id, name)| {
                let away = if self.find_rig(id).is_some() {
                    ac2_scene::rig_tree::Away::Unreachable
                } else {
                    ac2_scene::rig_tree::Away::NotConnected
                };
                ac2_scene::rig_tree::unsearched(&name, away)
            })
            .collect()
    }

    /// Rig `r`'s branch of the measurement list is folded: every branch is until unfolded,
    /// the rig shown's too.
    pub fn rig_folded(&self, r: RigId) -> bool {
        !self.prefs.unfolded.get(&r).is_some_and(|u| u.rig)
    }

    /// The measurement list has rows of rig `r`: the shown one's always, another's while it
    /// is paired and its branch unfolded.
    pub(crate) fn lists_rows_of(&self, r: RigId) -> bool {
        r == self.active() || (!self.rig_folded(r) && self.read_rigs().any(|x| x.id == r))
    }

    /// Folds or unfolds rig `r`'s branch of the list as drawn; remembered in the prefs by
    /// rig id.
    pub(super) fn toggle_rig_fold(&mut self, r: RigId) {
        let u = self.prefs.unfolded.entry(r).or_default();
        u.rig = !u.rig;
        self.prefs_dirty = true;
    }

    /// Folds or unfolds group `g` of the rig in `rig`.
    pub(super) fn toggle_group_fold(&mut self, g: TraceOwner) {
        if !self.rig.unfolded.remove(&g) {
            self.rig.unfolded.insert(g);
        }
    }

    /// Unfolds what hides group `g`'s rows: the group, and the branch of the rig in `rig`
    /// it is on.
    pub(super) fn unfold_to(&mut self, g: TraceOwner) {
        self.rig.unfolded.insert(g);
        if self.rig_folded(self.rig.id) {
            self.toggle_rig_fold(self.rig.id);
        }
    }

    /// The row the keys act on, selected from anywhere but the list itself, on screen in
    /// the list: its rig's branch unfolded, its group too when the row is inside it (a
    /// measurement's own heading shows with its group folded), and scrolled to.
    pub(super) fn show_selected_row(&mut self) {
        let heading = self
            .selected_meas()
            .is_some_and(|m| !matches!(m.config.kind, MeasKind::Math { .. }))
            && !self.keys_on_trace()
            && !self.live_row_selected();
        if heading {
            if self.rig_folded(self.rig.id) {
                self.toggle_rig_fold(self.rig.id);
            }
        } else if let Some(g) = self.selected_group() {
            self.unfold_to(g);
        } else {
            return;
        }
        self.scroll_to_selected_row();
    }

    /// The list scrolls to the selected row once drawn: a row of the rig shown alone.
    pub(super) fn scroll_to_selected_row(&mut self) {
        if self.others.visiting.is_none() {
            self.tree_reveal = true;
        }
    }

    /// [`Self::show_selected_row`] when the row was found by name; a clicked one is on
    /// screen already.
    pub(super) fn show_found_row(&mut self) {
        if self.others.row_found {
            self.show_selected_row();
        }
    }

    /// The sidebar's Inputs list is folded to its title line.
    pub fn inputs_folded(&self) -> bool {
        self.prefs.inputs_folded
    }

    /// Folds or unfolds the Inputs list; this app's, remembered in the prefs.
    pub(super) fn toggle_inputs_fold(&mut self) {
        self.prefs.inputs_folded = !self.prefs.inputs_folded;
        // The keys act on the picked input before the pane's: not on one no longer shown.
        if self.prefs.inputs_folded {
            self.rig.input_pick = None;
        }
        self.prefs_dirty = true;
    }

    /// Another rig's row as a drop: none for a rig the list has no rows of.
    pub(super) fn other_row_drop(&self, rig: RigId, key: TreeKey) -> Option<RowDrop> {
        let r = self.read_rigs().find(|r| r.id == rig)?;
        Self::row_drop_of(r, key)
    }

    /// Pane `p` shows row `key` of rig `r`, a rig not shown: as a drop of the shown rig's,
    /// with that rig swapped in, and the pane is set on it. Refused for a rig out of reach
    /// ([`AppState::rig_in_reach`]).
    pub(super) fn pane_row_from(&mut self, p: PaneId, r: RigId, key: TreeKey) {
        let id = match key {
            TreeKey::Meas(id) | TreeKey::Live(id) | TreeKey::Math(id) => Some(id),
            TreeKey::Trace(_) => None,
            TreeKey::Imported | TreeKey::Rig | TreeKey::Session | TreeKey::RigName(_) => return,
        };
        if r == self.rig.id {
            match (id, key) {
                (Some(m), _) => self.pane_show(p, m),
                (None, TreeKey::Trace(t)) => self.pane_show_trace(p, t),
                _ => {}
            }
            return;
        }
        if self.others.visiting.is_some() || !self.rig_in_reach(r) {
            return;
        }
        self.forget_pane_waits(p);
        let shown = self
            .visit(r, |st| {
                match (id, key) {
                    (Some(m), _) => st.pane_show(p, m),
                    (None, TreeKey::Trace(t)) => st.pane_show_trace(p, t),
                    _ => {}
                }
                st.layout.view(p).is_some_and(|v| v.meas.is_some())
            })
            .unwrap_or(false);
        if shown && let Some(v) = self.layout.view_mut(p) {
            v.rig = PaneRig::Rig(r);
            v.meters = None;
        }
    }

    /// Pane `p` meters inputs or a pair `m` of rig `r`, a rig not shown: a Programme pane set
    /// on that rig, on its meters.
    pub(super) fn pane_meter_from(&mut self, p: PaneId, r: RigId, m: Metered) {
        if self.others.visiting.is_some() || self.find_rig(r).is_none() || !self.rig_in_reach(r) {
            return;
        }
        self.forget_pane_waits(p);
        self.set_pane_kind(p, PaneKind::Programme);
        if let Some(v) = self.layout.view_mut(p) {
            v.meas = None;
            v.with.clear();
            v.meters = Some(m);
            v.rig = if r == self.rig.id {
                PaneRig::Active
            } else {
                PaneRig::Rig(r)
            };
        }
        self.focus_pane(p);
    }

    /// Pane `p` was given something else: no rig's remembered measurement waits for it.
    fn forget_pane_waits(&mut self, p: PaneId) {
        for r in std::iter::once(&mut self.rig).chain(&mut self.others.background) {
            r.pending.pane_meas.remove(&p);
            r.pending.deleted.remove(&p);
            r.pending.with_names.remove(&p);
        }
        for w in self.others.rig_pending.values_mut() {
            w.remove(&p);
        }
        self.others.rig_pending.retain(|_, w| !w.is_empty());
    }

    /// Between messages: a pane pinned to the rig shown is its own pane (a rig remembered
    /// with its panes, shown before it said hello), and measurement names waiting for a rig
    /// go to it once it is held under that id.
    pub(super) fn settle_pins(&mut self) {
        if self.others.visiting.is_some() {
            return;
        }
        let shown = PaneRig::Rig(self.rig.id);
        if self.layout.views.values().any(|v| v.rig == shown) {
            let unpin = |l: &mut Layout| {
                for v in l.views.values_mut() {
                    if v.rig == shown {
                        v.rig = PaneRig::Active;
                    }
                }
            };
            unpin(&mut self.layout);
            self.history.layouts_mut(unpin);
        }
        if self.others.rig_pending.is_empty() {
            return;
        }
        for r in std::iter::once(&mut self.rig).chain(&mut self.others.background) {
            if let Some(w) = self.others.rig_pending.remove(&r.id) {
                r.pending.pane_meas.extend(w);
            }
        }
    }

    /// Rig `r` was closed: each of its panes keeps its measurement by name, to show it again
    /// when the rig is back (reached anywhere, its daemon maybe restarted with other ids).
    pub(super) fn park_closed_rig(&mut self, r: &RigState) {
        let mut waiting: BTreeMap<PaneId, String> = BTreeMap::new();
        let kept = self
            .others
            .screens
            .values_mut()
            .flat_map(|s| s.layout.views.iter_mut());
        for (pane, v) in self.layout.views.iter_mut().chain(kept) {
            if v.rig != PaneRig::Rig(r.id) {
                continue;
            }
            if let Some(n) = r.pending.pane_meas.get(pane) {
                waiting.insert(*pane, n.clone());
            }
            if let Some(m) = v.meas.take()
                && let Some(m) = r.meas(m)
            {
                waiting.insert(*pane, m.config.name.clone());
            }
        }
        if !waiting.is_empty() {
            self.others
                .rig_pending
                .entry(r.id)
                .or_default()
                .extend(waiting);
        }
    }

    /// What the layout prefs keep as pane `id`'s measurement: its name on the pane's own
    /// rig, the one waiting for it, or (its rig not known yet) what the prefs said; `None`
    /// for a pane following the selection.
    pub(super) fn pane_pref_meas(&self, id: PaneId, v: &View) -> Option<String> {
        let remembered = || {
            self.prefs
                .layout
                .panes
                .as_ref()
                .and_then(|p| p.views.iter().find(|v| v.id == id))
                .and_then(|v| v.measurement.clone())
        };
        let rig = self.pane_rig(v);
        let Some(r) = self.find_rig(rig) else {
            return self
                .others
                .rig_pending
                .get(&rig)
                .and_then(|w| w.get(&id))
                .cloned()
                .or_else(remembered);
        };
        if let Some(n) = r.pending.pane_meas.get(&id) {
            return Some(n.clone());
        }
        if r.daemon().is_none() {
            return remembered();
        }
        let m = v.meas?;
        if r.id == self.rig.id {
            return self.pane_meas(id).map(|m| m.config.name.clone());
        }
        r.meas(m).map(|m| m.config.name.clone())
    }

    /// The rig the layout prefs keep for a pane: none for one following the rig shown, else
    /// the pinned rig's id and name.
    pub(super) fn pane_pref_rig(&self, v: &View) -> Option<(RigId, String)> {
        match v.rig {
            PaneRig::Active => None,
            PaneRig::Rig(r) => Some((r, self.rig_name(r))),
        }
    }

    /// What graph pane view `v` draws behind its lead, as the preferences keep it: each entry
    /// by id with the name it has in its rig's mirror now (a measurement's, a trace's), else
    /// the name it was remembered by.
    pub(super) fn pane_pref_curves(&self, id: PaneId, v: &View) -> Vec<crate::prefs::CurvePrefs> {
        let remembered = |what: EntryRef| {
            self.prefs
                .layout
                .panes
                .as_ref()
                .and_then(|p| p.views.iter().find(|v| v.id == id))
                .and_then(|v| v.curves.iter().find(|c| c.what == what))
                .and_then(|c| c.name.clone())
        };
        let pane = self.pane_rig(v);
        v.with
            .as_slice()
            .iter()
            .map(|p| {
                let rig = p.rig.unwrap_or(pane);
                let r = self.find_rig(rig).filter(|r| r.daemon().is_some());
                let now = r.and_then(|r| {
                    let s = r.daemon()?;
                    match p.what {
                        EntryRef::Group { meas } | EntryRef::Live { meas } => s
                            .measurements
                            .iter()
                            .find(|m| m.id == meas)
                            .map(|m| m.config.name.clone()),
                        EntryRef::Trace { trace } => s
                            .traces
                            .iter()
                            .find(|t| t.id == trace)
                            .map(|t| t.edit.name.clone()),
                    }
                });
                crate::prefs::CurvePrefs {
                    what: p.what,
                    name: now.or_else(|| remembered(p.what)),
                    rig: p.rig.map(|r| (r, self.rig_name(r))),
                }
            })
            .collect()
    }
}
