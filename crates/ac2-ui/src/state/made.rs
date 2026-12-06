//! What this app made, from the daemon's answer until its screen is stored as its own
//! panes. On the rig shown a measurement made opens its screen of its own at once, and a
//! walk its pane; the screen of one not listed yet, when something else takes it, is set
//! aside as that measurement's store, sent once the mirror lists it. A rig in the
//! background keeps what it made, in the order answered, and opens it the same way when
//! shown. Each is stamped with the link that answered it, so what another daemon (one
//! restarted, or swapped in) would read as one of its own ids is let go.

use super::*;
use ac2_proto::model::PaneLayout;
use ac2_proto::units::{DaemonIncarnation, Rev, WalkId};

/// The link a rig answers on: a new one with each connection, the revision of the last
/// state mirrored on it, and the daemon that state came from.
#[derive(Debug, Default)]
pub(crate) struct LinkCount {
    generation: u64,
    rev: Option<Rev>,
    daemon: Option<DaemonIncarnation>,
}

impl LinkCount {
    /// A new link (connected, or the old one lost).
    pub(super) fn next(&mut self) {
        self.generation += 1;
        self.rev = None;
        self.daemon = None;
    }

    /// What an answer now is stamped with (`listed`: the state mirrored holds it already).
    pub(super) fn stamp(&self, listed: bool) -> Stamp {
        Stamp {
            link: self.generation,
            rev: self.rev,
            daemon: self.daemon,
            listed,
        }
    }
}

/// The link an answer came on, the revision of the state it had mirrored then, and its
/// daemon, once known.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Stamp {
    link: u64,
    rev: Option<Rev>,
    daemon: Option<DaemonIncarnation>,
    /// A state of its daemon listed it.
    listed: bool,
}

impl Stamp {
    /// Still to be acted on after the state `link` just mirrored (`listed`: that state holds
    /// its id). The daemon that answered is known by its incarnation, or, before any state,
    /// as the one the link reached: another link reaching an unknown daemon, or another
    /// incarnation, numbers afresh, so the id may name something else. The same daemon's
    /// state of a later revision than the link had mirrored at the answer, not holding the
    /// id: it is gone (deleted by another client) or never was. A state of that same
    /// revision may still come after the answer (replies and states travel apart), so it
    /// says nothing yet, unless a state listed it before: states come in revision order.
    fn holds(&mut self, link: &LinkCount, listed: bool) -> bool {
        let same = match self.daemon {
            Some(d) => link.daemon == Some(d),
            None => self.link == link.generation,
        };
        if !same {
            return false;
        }
        self.daemon = link.daemon;
        if listed {
            self.listed = true;
            return true;
        }
        !self.listed && link.rev <= self.rev
    }
}

/// A measurement this app made, as its creation opens it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Made {
    pub(super) meas: MeasId,
    /// The kind of the pane its screen of its own opens with, and that pane's transfer view;
    /// `None`: no screen opens, the panes up become its own.
    pub(super) open: Option<(PaneKind, TransferView)>,
    /// A transfer laid out in its stack once listed.
    pub(super) stack: bool,
    pub(super) at: Stamp,
}

/// Something made while its rig was in the background.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Answered {
    Meas(Made),
    Walk { walk: WalkId, at: Stamp },
}

/// The screen of a measurement made, set aside before it was listed: sent as its layout
/// once it is.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Store {
    pub(super) meas: MeasId,
    pub(super) layout: PaneLayout,
    at: Stamp,
}

/// What this app made and still waits on.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct MadeDue {
    /// Made while the rig was in the background, in the order answered: opened when it is
    /// shown, as each would have opened then.
    pub(super) away: Vec<Answered>,
    /// The measurement made whose screen of its own is up, not listed yet: stored as its
    /// own panes (laid out in its stack first) once listed.
    pub(super) up: Option<Made>,
    /// Screens set aside, in the order they were up.
    pub(super) stores: Vec<Store>,
}

impl MadeDue {
    /// A measurement made is on its way to take the screen.
    pub(super) fn making(&self) -> bool {
        self.up.is_some_and(|m| m.stack) || self.away.iter().any(|a| matches!(a, Answered::Meas(_)))
    }

    /// Whether `meas` is one of these.
    fn has(&self, meas: MeasId) -> bool {
        self.up.is_some_and(|m| m.meas == meas)
            || self.stores.iter().any(|s| s.meas == meas)
            || self
                .away
                .iter()
                .any(|a| matches!(a, Answered::Meas(m) if m.meas == meas))
    }

    /// What another link to the same daemon was waiting on, taken over by the link of
    /// `link`: its answers are that daemon's, as this link's are.
    pub(super) fn adopt(&mut self, other: MadeDue, link: &LinkCount) {
        let now = link.stamp(false);
        let moved = |s: Stamp| Stamp {
            daemon: now.daemon.or(s.daemon),
            listed: s.listed,
            ..now
        };
        self.away.extend(other.away.into_iter().map(|a| match a {
            Answered::Meas(m) => Answered::Meas(Made {
                at: moved(m.at),
                ..m
            }),
            Answered::Walk { walk, at } => Answered::Walk {
                walk,
                at: moved(at),
            },
        }));
        self.stores.extend(other.stores.into_iter().map(|s| Store {
            at: moved(s.at),
            ..s
        }));
        if let Some(m) = other.up {
            self.up = Some(Made {
                at: moved(m.at),
                ..m
            });
        }
    }
}

impl AppState {
    /// A measurement this app made, its creation answered.
    pub(super) fn made_answered(&mut self, made: Made, out: &mut Vec<Request>) {
        if self.others.visiting.is_some() {
            self.rig.due.made.away.push(Answered::Meas(made));
        } else {
            self.made_now(made, out);
        }
    }

    /// A walk this app started, its creation answered.
    pub(super) fn walk_answered(&mut self, walk: WalkId) {
        if self.others.visiting.is_some() {
            let at = self.rig.answers.stamp(self.walk(walk).is_some());
            self.rig.due.made.away.push(Answered::Walk { walk, at });
        } else {
            self.set_aside_made_up();
            self.open_walk_pane(walk);
        }
    }

    /// Made here, by the operator, on the rig shown: as if its row were chosen, the screen
    /// it opens on ([`Self::open_new`]) is its own, and the list scrolls to its row. The
    /// panes up stay the layout of the one they belong to (a split still being dragged is
    /// stored there first; one made and not listed yet is set aside).
    fn made_now(&mut self, made: Made, out: &mut Vec<Request>) {
        if let Some((kind, view)) = made.open {
            self.flush_layout_drag(out);
            self.set_aside_made_up();
            self.open_new(made.meas, kind, view, made.stack);
            self.rig.due.made.up = Some(made);
        }
        self.tree_reveal = true;
        self.rig.choice.own_panes = Some(made.meas);
    }

    /// The screen of a measurement made, not listed yet, about to change for something
    /// else: as it is now, its own panes, sent once listed. A screen the operator put
    /// something else on, or closed its panes on, is no longer its screen: nothing is kept.
    fn set_aside_made_up(&mut self) {
        let Some(m) = self.rig.due.made.up.take() else {
            return;
        };
        // Not listed yet, so asked of the panes' picks, not of what they draw.
        let shows = self.layout.panes().into_iter().any(|p| {
            self.pane_ours(p) && self.layout.view(p).is_some_and(|v| v.meas == Some(m.meas))
        });
        if self.rig.choice.own_panes == Some(m.meas) && shows {
            let layout = self.pane_layout();
            self.rig.due.made.stores.push(Store {
                meas: m.meas,
                layout,
                at: m.at,
            });
        }
    }

    /// The rig shown, a state mirrored or the rig just shown: each screen set aside and the
    /// one up sent as its measurement's layout once listed, in the order they were up.
    pub(super) fn settle_made(&mut self, out: &mut Vec<Request>) {
        if self.others.visiting.is_some() {
            return;
        }
        let (listed, waiting): (Vec<Store>, Vec<Store>) =
            std::mem::take(&mut self.rig.due.made.stores)
                .into_iter()
                .partition(|s| self.meas(s.meas).is_some());
        self.rig.due.made.stores = waiting;
        for s in listed {
            self.store_given(s.meas, s.layout, out);
        }
        if let Some(m) = self.rig.due.made.up
            && self.meas(m.meas).is_some()
        {
            self.rig.due.made.up = None;
            if m.stack {
                self.stack_created(m.meas);
            }
            if self.rig.choice.own_panes == Some(m.meas) {
                self.store_layout(m.meas, out);
            }
        }
    }

    /// The rig just shown, its screen up: what it made while in the background opens now,
    /// in the order answered, as it would have then, the last one's screen up; a window
    /// due opens. True when a measurement made took the screen.
    pub(super) fn open_made_away(&mut self, out: &mut Vec<Request>) -> bool {
        let mut made = false;
        for a in std::mem::take(&mut self.rig.due.made.away) {
            match a {
                Answered::Meas(m) => {
                    made |= m.open.is_some();
                    self.made_now(m, out);
                }
                Answered::Walk { walk, .. } => {
                    self.set_aside_made_up();
                    self.open_walk_pane(walk);
                }
            }
        }
        if made {
            // Another client's layout of the panes left, held for the show, belongs to
            // panes no longer up.
            self.rig.due.theirs_on_show = false;
        }
        self.settle_made(out);
        self.open_sessions_when_empty(out);
        self.choose_first();
        made
    }

    /// A state mirrored: what was made and named by an id that state's daemon does not
    /// hold, or may hold as something else ([`Stamp::holds`]), is let go with the selection
    /// waiting for it, so no pane opens on, and no layout is stored for, the wrong thing.
    pub(super) fn release_made(&mut self) {
        let Some(s) = self.daemon() else {
            return;
        };
        let meas: BTreeSet<MeasId> = s.measurements.iter().map(|m| m.id).collect();
        let walks: BTreeSet<WalkId> = s.walks.iter().map(|w| w.id).collect();
        let link = &mut self.rig.answers;
        link.rev = self.rig.mirror.as_ref().map(|v| v.rev);
        link.daemon = self.rig.mirror.as_ref().and_then(|v| v.incarnation);
        let link = &self.rig.answers;
        let due = &mut self.rig.due.made;
        due.away.retain_mut(|a| match a {
            Answered::Meas(m) => m.at.holds(link, meas.contains(&m.meas)),
            Answered::Walk { walk, at } => at.holds(link, walks.contains(walk)),
        });
        due.stores
            .retain_mut(|s| s.at.holds(link, meas.contains(&s.meas)));
        if let Some(m) = &mut due.up
            && !m.at.holds(link, meas.contains(&m.meas))
        {
            due.up = None;
        }
        if let Some(id) = self.rig.pending.select
            && !meas.contains(&id)
            && !self.rig.due.made.has(id)
        {
            self.rig.pending.select = None;
        }
    }
}
