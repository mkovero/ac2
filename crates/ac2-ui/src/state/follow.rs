//! What a rig does next, and for which measurement: the follow-ups waiting for the daemon's
//! answer or its next state ([`Due`]), and the measurement the operator chose with what
//! stands in for it when it goes ([`MeasChoice`]).

use super::*;
use ac2_proto::units::DaemonIncarnation;

/// Follow-ups of something this app asked: each is taken once, when the daemon's answer or
/// the state it mirrors next shows what it waits for.
#[derive(Debug, Default)]
pub(crate) struct Due {
    /// The name of a transfer measurement submitted from its form: its creation lays it
    /// out in the transfer stack.
    pub(super) stack_on_create: Option<String>,
    /// The name of a measurement submitted from its form: its creation opens a screen of
    /// its own, one pane of its kind.
    pub(super) pane_on_create: Option<String>,
    /// The name of an alignment (or a spatial average) submitted from the math dialog, and
    /// the view its screen of its own opens in.
    pub(super) split_on_create: Option<(String, TransferView)>,
    /// Open the Sessions dialog once the daemon's state shows no audio I/O (one just started
    /// has none): its New leads on to the audio setup.
    pub(crate) open_session_when_empty: bool,
    /// The stream dialog's stream opened: ask what to measure ([`Self::choose_first`])
    /// once the daemon's state shows it open.
    pub(super) choose_when_open: bool,
    /// A row of the list was chosen: its measurement's own panes go on screen after the
    /// message.
    pub(super) own_panes_due: bool,
    /// Another client changed the own panes' layout while the rig was not shown: its
    /// panes are on its own screen, not the one up, and take the change when it is shown.
    pub(super) theirs_on_show: bool,
    /// The rig was shown for the first time and has no screen yet: its selected (else
    /// first) measurement's row is chosen once the rig lists one, unless the operator put
    /// something on the pane first.
    pub(super) first_screen: bool,
    /// The row chosen was a child row: the measurement it is listed under, whose panes
    /// come, and its curve, which one of them is to draw. `None` with `own_panes_due`: a
    /// measurement's own row, the selected one.
    pub(super) row_curve: Option<RowCurve>,
    /// What was sent under this app's stimulus lease and is not yet answered.
    pub(super) lease: super::stim_lease::LeaseBook,
    /// What this app made whose creation was answered, in the order answered, not yet
    /// opened: each opens as it would alone, one after the other, the next once the screen
    /// up is stored as the one before's own ([`AppState::open_made`]). A rig in the
    /// background keeps them all until it is shown: the screen up is another rig's.
    pub(super) made: Vec<Answered>,
    /// The measurement made whose screen of its own is up: stored as its own panes (and laid
    /// out in its stack) once the mirror lists it.
    pub(super) made_up: Option<Made>,
}

/// Something this app made, its creation answered.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Answered {
    /// A measurement: its screen of its own, its panes its own.
    Meas(Made),
    /// A walk: its pane.
    Walk {
        walk: ac2_proto::units::WalkId,
        /// The daemon mirrored on the link when it was answered ([`Made::under`]).
        under: Option<DaemonIncarnation>,
    },
}

/// A measurement this app made, as its creation opens it ([`AppState::open_made_screen`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Made {
    pub(super) meas: MeasId,
    /// The kind of the pane its screen of its own opens with, and that pane's transfer view;
    /// `None`: no screen opens, the panes up become its own.
    pub(super) open: Option<(PaneKind, TransferView)>,
    /// A transfer laid out in its stack once listed.
    pub(super) stack: bool,
    /// The daemon mirrored on the link when it was answered; `None`: none yet on this link,
    /// so the answer is the daemon's the link reaches now. Another daemon numbers afresh: an
    /// id answered under the one before names nothing, or something else, there.
    pub(super) under: Option<DaemonIncarnation>,
}

/// The daemon last mirrored, kept across a lost link: the first mirror after it tells
/// whether the same daemon is back, its ids still its own, and which of them it has since
/// let go.
#[derive(Debug, Default)]
pub(crate) struct Seen {
    pub(super) incarnation: Option<DaemonIncarnation>,
    /// The measurements it listed.
    pub(super) meas: BTreeSet<MeasId>,
    /// The walks it listed.
    pub(super) walks: BTreeSet<ac2_proto::units::WalkId>,
}

/// A child row chosen in the list: a live curve, a math trace or a stored trace.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct RowCurve {
    /// The measurement the row is listed under.
    pub(super) owner: MeasId,
    pub(super) curve: ac2_proto::model::layout::EntryRef,
}

/// The measurement whose row the operator chose, whose own panes are on screen, and what
/// the selection falls back to and comes back from when the daemon takes it away.
#[derive(Debug, Default)]
pub(super) struct MeasChoice {
    /// The measurement whose row was chosen last (or that this app selected by itself, a
    /// measurement made, a sweep just run), or under which a child row was chosen: its own
    /// panes are the ones on screen, and pane edits are its layout's. A row dropped on a
    /// pane or a click in a pane never moves it.
    pub(super) chosen: Option<MeasId>,
    /// The measurement whose own panes the operator put on screen here by choosing its row.
    /// An edit of the panes is stored as its layout (while a pane still shows it), even
    /// after a click in a pane selected another measurement: that one is a guest in its
    /// panes. While it is selected, another client's edit of its layout shows here too; no
    /// other measurement's does: a viewer nobody touches keeps its panes.
    pub(super) own_panes: Option<MeasId>,
    /// The lost selection's own panes were on screen: they follow it when it comes back.
    pub(super) lost_own_panes: bool,
    /// The measurement this app selected by itself, the one it had gone (or none chosen
    /// yet): a stand-in while it stays selected, whose own panes never come on screen.
    pub(super) standin: Option<MeasId>,
    /// The selected measurement that went, by name, while a stand-in (or nothing) is
    /// selected: one of that name coming back is selected again.
    pub(super) lost_selection: Option<String>,
    /// Names of the measurements the daemon has listed since this app started: a pane
    /// remembered on one of them waits for it to come back.
    pub(super) meas_seen: BTreeSet<String>,
}
