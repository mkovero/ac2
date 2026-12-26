//! Messages, overlays, prompts and notices the reducer handles.

use super::*;

/// Longest recording the record toggle starts, s: an hour of every input bounds the file
/// (≈ 0.7 GB per channel at 48 kHz) if nobody stops it.
pub const RECORD_MAX_S: f64 = 3600.0;

/// What a text prompt sets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromptKind {
    Offset(MeasId),
    Delay(MeasId),
    /// A file to import as a trace or target curve.
    ImportFile(ImportRole),
    /// A recording to replay as the stream.
    ReplayRecording,
    InputMics,
    /// `input=curve` of the input setup.
    MicCurveInput,
    /// `input=mic` of a sensitivity calibration on the stream's capture device to delete.
    CalDelete,
    /// Mic whose curve goes on a stored trace (`none` removes the applied one).
    TraceMicCurve(TraceId),
    /// Display offset of a stored trace.
    TraceOffset(TraceId),
    /// The slot a stored trace moves to (`none` frees it).
    TraceSlot(TraceId),
    /// A stored trace's new name.
    TraceRename(TraceId),
    /// Where a stored trace is exported to.
    TraceExport(TraceId),
    /// Custom delay-finder band edges.
    FinderBand,
    /// Delay-finder observation.
    FinderObservation,
    /// Where an SPL meter's current (or previous) Leq log is written as CSV on this
    /// computer.
    LeqExport {
        meas: MeasId,
        previous: bool,
    },
    /// Where a pane is written as PNG on this computer.
    PaneExport(PaneId),
}

impl PromptKind {
    pub fn label(self) -> &'static str {
        match self {
            PromptKind::Offset(_) => "Display offset (dB)",
            PromptKind::TraceOffset(_) => "Display offset of the selected trace (dB)",
            PromptKind::TraceSlot(_) => {
                "Slot for the selected trace: 1 … 9 (its holder gives it up), none frees it"
            }
            PromptKind::TraceRename(_) => "New name for the selected trace",
            PromptKind::TraceExport(_) => {
                "Export the selected trace to (file path: .wav writes its impulse response, \
                 anything else ac2 CSV; a folder takes the trace's name)"
            }
            PromptKind::Delay(_) => "Delay (ms)",
            PromptKind::ImportFile(ImportRole::Target) => "Target curve file (path)",
            PromptKind::ImportFile(ImportRole::Trace) => {
                "Trace file to import: CSV, analyzer text or a WAV impulse response (path; \
                 a WAV asks its channel, time zero and gate next)"
            }
            PromptKind::ReplayRecording => "Replay recording (name or path of its .wav)",
            PromptKind::InputMics => "Mic per input (1-based, e.g. 3=M30, 4=ECM; 3= clears)",
            PromptKind::MicCurveInput => {
                "Mic curve on input N: input=curve (1-based, e.g. 2=90°; 2=off)"
            }
            PromptKind::CalDelete => {
                "Delete sensitivity calibration of input=mic on this device (e.g. 3=M30)"
            }
            PromptKind::TraceMicCurve(_) => {
                "Mic curve for the selected trace: mic and curve, e.g. MM1 34804 90° (none removes)"
            }
            PromptKind::FinderBand => "Delay finder band edges (Hz, e.g. 80-800)",
            PromptKind::LeqExport {
                previous: false, ..
            } => "Export the Leq log as CSV on this computer to (file path)",
            PromptKind::LeqExport { previous: true, .. } => {
                "Export the previous Leq log as CSV on this computer to (file path)"
            }
            PromptKind::PaneExport(_) => {
                "Export the focused pane as PNG on this computer to (file path)"
            }
            PromptKind::FinderObservation => {
                "Delay finder observation (s; empty = automatic; sub band: 2, 4 or 8)"
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Prompt {
    pub kind: PromptKind,
    pub text: String,
    pub error: Option<String>,
}

/// An ambiguous delay finding waiting for the operator (decision 1c): keys 1–3 insert a
/// candidate (1 is the first-arrival rule's pick).
#[derive(Clone, Debug, PartialEq)]
pub struct DelayChoice {
    pub meas: MeasId,
    pub name: String,
    pub finding: DelayFinding,
    /// The candidate ↑/↓ highlight and Enter inserts.
    pub selected: usize,
}

impl DelayChoice {
    /// Candidates the keys pick from.
    pub fn rows(&self) -> Vec<ac2_scene::finding::PickRow> {
        ac2_scene::finding::pick_rows(&self.finding)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Overlay {
    #[default]
    None,
    Help,
    /// The recent notifications, newest first: a message that went by is never lost.
    Notifications,
    Palette(Palette),
    Prompt(Prompt),
    /// Candidate list of an ambiguous finding over the transfer pane. 1–3 or ↑/↓ and Enter
    /// insert a candidate; other keys keep working except the stimulus's; Esc closes it.
    DelayPick(Box<DelayChoice>),
    /// A new-measurement dialog.
    Form(Box<Form>),
    /// The Settings view: every setting, a page per area ([`crate::settings`]).
    Settings(Box<Settings>),
    /// The rigs drop-down of the top bar.
    RigMenu(RigMenu),
    /// The confirmation before a new SPL log.
    NewLog(Box<NewLogPrompt>),
    /// The confirmation before the selected measurement or stored trace is deleted (or,
    /// for a measurement a math trace computes from, why it cannot be).
    Delete(Box<DeletePrompt>),
    /// A question with a few answers (←/→ or ↑/↓ pick, Enter takes it, Esc cancels):
    /// what deleting a measurement does with its traces, where a trace moves, unsaved
    /// changes before a session is replaced, the kind of a new measurement.
    Choose(Box<ChoicePrompt>),
    /// The Sessions dialog (Alt+S): new, open, save, recents, the file browser.
    Sessions(Box<crate::sessions::SessionsDialog>),
    /// The EQ what-if editor (Alt+E): the selected measurement's set, live.
    Eq(Box<crate::eq_editor::EqEditor>),
    /// A new spatial walk's setup: plan, zones, rules, points ([`crate::walk_setup`]).
    WalkSetup(Box<crate::walk_setup::WalkSetup>),
    /// The room plan editor, opened from the walk setup and closing back to it.
    PlanEditor(Box<crate::walk_setup::PlanEditor>),
    /// A field of the stimulus bar typed into, or one of its menus open: the bar is not a
    /// window over the panes, but while it has the keys Enter, Esc and Space are its own,
    /// never the stimulus's.
    Bar(BarEdit),
}

/// What of the stimulus bar has the keys.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BarEdit {
    /// A field typed into: Enter applies the text, Esc leaves it unchanged.
    Typing {
        field: ac2_scene::stim_bar::BarField,
        text: String,
        error: Option<String>,
    },
    /// A menu open on row `index`: ↑/↓ move, Enter (or Space) picks, Esc closes.
    Menu {
        menu: ac2_scene::stim_bar::BarMenu,
        index: usize,
    },
}

/// A click or the wheel on the stimulus bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarMsg {
    /// The badge: what Space would do now (arm, disarm, stop); never a fire.
    Badge,
    /// The fire button beside the stop while armed: what Enter does.
    Fire,
    /// A field clicked: typed into.
    Type(ac2_scene::stim_bar::BarField),
    /// A sine's bin lock clicked: turned on or off.
    Lock,
    /// A menu's field clicked: opened (again: closed).
    Menu(ac2_scene::stim_bar::BarMenu),
    /// A row of the signal menu.
    Signal(SignalKind),
    /// A row of the outputs menu: ticked or unticked.
    Output(u16),
    /// The pointer moved onto a row of the open menu: the cursor goes there, so one row
    /// is lit.
    MenuHover(usize),
    /// − or + beside the level: dB.
    Level(i8),
    /// The wheel over a field: steps up (negative down).
    Wheel(ac2_scene::stim_bar::BarField, i32),
    /// A click outside what has the keys: it lets them go.
    Leave,
    /// Another generator's chip clicked: its measurement shown.
    Chip(ac2_proto::model::GenKey),
    /// Another generator's chip's ■: that generator stops.
    ChipStop(ac2_proto::model::GenKey),
}

impl Overlay {
    /// A window to read that leaves the keys working (except the stimulus's and those
    /// that scroll it), with nothing typed into it.
    pub fn is_reading(&self) -> bool {
        matches!(self, Overlay::Help | Overlay::Notifications)
    }

    /// A window that takes typed text: every text event goes to it, never to a shortcut
    /// or a widget behind it. The Sessions dialog types only on its name page; its lists
    /// keep a held Backspace from climbing several folders.
    pub fn takes_text(&self) -> bool {
        match self {
            Overlay::Palette(_)
            | Overlay::Prompt(_)
            | Overlay::Form(_)
            | Overlay::Settings(_)
            | Overlay::Eq(_)
            | Overlay::WalkSetup(_)
            | Overlay::PlanEditor(_)
            | Overlay::Bar(BarEdit::Typing { .. }) => true,
            Overlay::Sessions(d) => matches!(d.page, crate::sessions::Page::Name(_)),
            _ => false,
        }
    }

    /// The Settings view, when open.
    pub fn settings(&self) -> Option<&Settings> {
        match self {
            Overlay::Settings(s) => Some(s),
            _ => None,
        }
    }

    /// The stream model while Settings shows the Audio I/O page.
    pub fn stream(&self) -> Option<&StreamDialog> {
        match self {
            Overlay::Settings(s) if matches!(s.page, Page::AudioIo) => Some(&s.stream),
            _ => None,
        }
    }

    pub fn stream_mut(&mut self) -> Option<&mut StreamDialog> {
        match self {
            Overlay::Settings(s) if matches!(s.page, Page::AudioIo) => Some(&mut s.stream),
            _ => None,
        }
    }

    /// The calibrations while Settings shows the Calibration page.
    pub fn cal(&self) -> Option<&CalView> {
        match self {
            Overlay::Settings(s) if s.page == Page::Calibration => Some(&s.cal),
            _ => None,
        }
    }

    /// The Leq windows while Settings shows the SPL / Leq page.
    pub fn leq(&self) -> Option<&LeqDialog> {
        match self {
            Overlay::Settings(s) if s.page == Page::Leq => s.leq.as_ref(),
            _ => None,
        }
    }

    pub fn leq_mut(&mut self) -> Option<&mut LeqDialog> {
        match self {
            Overlay::Settings(s) if s.page == Page::Leq => s.leq.as_mut(),
            _ => None,
        }
    }
}

/// What an SPL meter's history was rebuilt from its log for.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct LeqLogSeen {
    /// The windows it was rebuilt for.
    pub(super) config: ac2_proto::model::LeqConfig,
    /// The band meter its band windows were rebuilt for.
    pub(super) bands: Option<Box<ac2_proto::model::BandLeqConfig>>,
    /// Rows logged as of the newest `leq` frame: a new log numbers its rows from 0 again.
    pub(super) logged: u64,
    /// The log held a second (the `spl_log` entity's `started_at`): `spl.log_new` empties it.
    pub(super) started: bool,
    /// The rebuild asked for; an answer to an earlier one is stale.
    pub(super) ask: u64,
}

/// The confirmation before `spl.log_new`: which meter, and what it says.
#[derive(Clone, Debug, PartialEq)]
pub struct NewLogPrompt {
    pub meas: MeasId,
    pub meter: String,
    pub confirm: ac2_scene::leq::NewLogConfirm,
}

/// Seconds between renewals of the device preview (the daemon closes one not renewed
/// within 5 s).
pub const PREVIEW_RENEW_S: f64 = 2.0;

/// The notifications shown in the window's corner.
#[derive(Clone, Debug, Default)]
pub struct Toasts {
    /// Shown notifications, oldest first.
    pub list: Vec<Toast>,
    /// The pointer is over the toasts: none expires while the operator reads them.
    pub held: bool,
    /// A command picked in the palette runs: why it cannot act is its answer, shown
    /// though warnings are kept out of the corner.
    pub(super) asked: bool,
    pub(super) seq: u64,
}

/// A notification in the window's corner ([`ac2_scene::toast`] lays it out and says how
/// long it stays).
#[derive(Clone, Debug, PartialEq)]
pub struct Toast {
    /// Names it for a click that dismisses it.
    pub id: u64,
    pub text: String,
    pub severity: Severity,
    pub until_s: f64,
}

/// A notification as the log keeps it.
#[derive(Clone, Debug, PartialEq)]
pub struct Notice {
    pub text: String,
    pub severity: Severity,
    /// When it last came ([`AppState::now_s`]).
    pub at_s: f64,
    /// How many times in a row it came.
    pub count: u32,
}

/// Whether the Warning toasts setting keeps a notification out of the corner (the log
/// keeps it either way).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Muted {
    Never,
    WithWarningToasts,
}

/// Most toasts kept up at once; older ones go first (the log keeps them).
pub const MAX_TOASTS: usize = 32;
/// Coherence mask thresholds `B` cycles through (decision: blanking below γ²).
pub const COHERENCE_MASKS: [Option<f64>; 5] = [None, Some(0.3), Some(0.5), Some(0.7), Some(0.9)];
/// Pan step, octaves.
pub const PAN_OCTAVES: f64 = 1.0 / 3.0;
/// Zoom step: half an octave of span per key press each side.
pub const ZOOM_FACTOR: f64 = 1.5;
/// Plain `,` / `.` step: a measurement's delay, or a stored trace's nudge.
pub const NUDGE_S: f64 = 0.000_1;

/// Fine step of a measurement's own delay, in samples: 0.1 sample is 7.5° at 10 kHz and
/// 48 kHz, fine enough to align by the phase trace by eye.
pub const DELAY_FINE_STEP: f64 = 0.1;
/// How far ↑/↓ scroll the help overlay, points (about a row).
pub const HELP_LINE: f32 = 20.0;
/// PageUp / PageDown in the help overlay until the view has measured its page.
pub const HELP_PAGE: f32 = 400.0;
/// Lines PageUp / PageDown move in the calibrations view.
pub const CAL_PAGE: i32 = 10;

/// The mouse on a plate over a plot (the legend, the cursor values, the mark's readout);
/// places and scales as the scene's [`ac2_scene::plate::PlateBox`] computed them from the
/// pointer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PlateMsg {
    /// The pointer came onto pane `.0`'s plate (or its grip), or left every plate.
    Hover(Option<(PaneId, ac2_scene::plate::PlateHover)>),
    /// Dragged: its place, [`ac2_scene::plate::PlatePlace::at`].
    Move {
        pane: PaneId,
        kind: ac2_scene::plate::PlateKind,
        x: f32,
        y: f32,
    },
    /// Its grip dragged: its text scale.
    Scale {
        pane: PaneId,
        kind: ac2_scene::plate::PlateKind,
        scale: f32,
    },
    /// Double-clicked: back to where the scene puts it, at the plot's text size.
    Reset {
        pane: PaneId,
        kind: ac2_scene::plate::PlateKind,
    },
    /// Released (or reset): the drag is one step of the undo history, stored now.
    End,
}

/// Messages into the reducer.
#[derive(Clone, Debug)]
pub enum Msg {
    /// A key press (after the egui layer turned it into a chord).
    Key(Chord),
    /// Typed text (only used by the palette and prompts).
    Text(String),
    Backspace,
    /// The mouse wheel over a window that lists rows (the palette, a pane's measurement
    /// list): rows down (negative up), as ↑/↓ move.
    Wheel {
        rows: i32,
    },
    Command(CommandId),
    /// What a rig's link reports, tagged with the rig (its id when the event was drained).
    Conn(RigId, Box<ConnEvent>),
    /// Frame tick: `now_s` monotonic seconds, `dt_s` since the previous tick.
    Tick {
        now_s: f64,
        dt_s: f64,
    },
    /// The pointer came onto (`true`) or left the toasts.
    ToastsHeld(bool),
    /// A toast clicked away.
    DismissToast(u64),
    /// What rasterises the window, known once its adapter is chosen.
    Rasterizer(ac2_plot::Rasterizer),
    /// A measurement's row clicked in the list: selected, and on screen (its own panes, or
    /// the ones a measurement of its kind starts on).
    SelectMeas(MeasId),
    /// The rig group's header in the list: the Rig monitor settings.
    OpenRig,
    /// A measurement's live-curve row clicked in the list: selected, the live row marked
    /// as what the keys act on, and its measurement on screen as its own row brings it.
    SelectLive(MeasId),
    /// A math trace's row clicked in the list: selected, and its owner on screen.
    SelectMath(MeasId),
    /// A stored trace clicked in the list: selected, so the trace keys act on it, and its
    /// measurement on screen; the selected one clicked again is deselected, no pane changing.
    SelectTrace(TraceId),
    /// A stored trace's eye in the list: shown / hidden.
    ToggleShown(TraceId),
    /// A stored trace double-clicked in the list: selected, and its name asked for.
    RenameTrace(TraceId),
    /// A measurement row's edit button clicked in the list: the row selected as a click
    /// selects it, and the form that edits its measurement opened.
    EditRow(ac2_scene::meas_list::TreeKey),
    /// A click in the spectrograph (the focused pane): the cursor at `hz`, on the frame
    /// `before_s` seconds before the newest.
    SpectrographCursor {
        hz: f64,
        before_s: f64,
    },
    /// A click in a pane: focuses it and selects the measurement it shows.
    FocusPane(PaneId),
    /// A pointer button went down on pane `pane` (`held`) or came up, or the wheel turned
    /// over it: the operator works on that pane.
    PanePointer {
        pane: PaneId,
        held: bool,
    },
    /// A row of the Inputs list clicked (by its input, a pair by its left): picked, so its
    /// meter keys act on it (again: unpicked).
    InputPick(u16),
    /// A row of the rigs drop-down clicked.
    RigPick(RigRow),
    /// The stimulus bar clicked or scrolled.
    Bar(BarMsg),
    /// The gap of the split at `path` dragged: the split takes `ratio`, within its limits.
    DragSplit {
        path: Vec<Side>,
        ratio: f32,
    },
    /// A split's gap released: the drag is one step of the undo history.
    DragSplitEnd,
    /// A row of the measurement list dragged onto the panes.
    RowDrag(super::DragMsg),
    /// A row of rig `.0`'s part of the measurement list: that rig is shown first (a row of
    /// the rig shown is just the message).
    OnRig(ac2_proto::units::RigId, Box<Msg>),
    /// A row of the measurement list found by name (the palette): chosen as a click on it
    /// chooses it, its rig and group unfolded and the list scrolled to it.
    FindRow {
        /// Its rig.
        rig: ac2_proto::units::RigId,
        /// The row.
        key: ac2_scene::meas_list::TreeKey,
    },
    /// A rig's heading in the measurement list clicked: that rig is shown.
    ShowRig(ac2_proto::units::RigId),
    /// A rig's fold arrow in the measurement list clicked: its branch folds or unfolds.
    FoldRig(ac2_proto::units::RigId),
    /// The Inputs list's fold arrow clicked: the list folds to its title line or unfolds.
    FoldInputs,
    /// Mouse wheel / pinch on a frequency axis.
    Zoom {
        about_hz: f64,
        factor: f64,
    },
    /// Mouse drag on a frequency axis.
    Pan {
        octaves: f64,
    },
    CursorAt(Option<f64>),
    /// A click on a level-steps pane's plot, at level `db` (dBFS).
    StepsCursor {
        pane: PaneId,
        db: f64,
    },
    /// A transfer pane's plot was drawn `px` logical pixels wide.
    PlotWidth {
        pane: PaneId,
        px: f32,
    },
    /// The dB | % toggle in a distortion pane's title.
    DistortionUnit {
        pane: PaneId,
        unit: DistortionUnit,
    },
    /// The mouse on a plate over a plot.
    Plate(PlateMsg),
    /// The wheel over the transfer legend's rows: the first row shown.
    LegendScroll {
        first: usize,
    },
    /// A click on the row of pane `p`'s legend that names `key`'s curve.
    LegendPick(PaneId, ac2_scene::trace::TraceKey),
    /// A click on a Steps cell of Dynamics pane `p`: its step is picked; a double click
    /// also shows its envelopes.
    DynamicsCell {
        pane: PaneId,
        step: ac2_scene::dynamics::DynamicsStepPick,
        envelopes: bool,
    },
    /// Mouse on an open dialog.
    Form(FormMsg),
    /// Mouse on the stream dialog.
    Stream(StreamMsg),
    /// Mouse on the new SPL log confirmation: `true` starts it, `false` keeps the log.
    NewLog(bool),
    /// Mouse on the delete confirmation: `true` deletes, `false` keeps it.
    Delete(bool),
    /// Mouse on a question's answers: one taken, or `None` (cancel).
    Choose(Option<usize>),
    /// The pointer moved onto answer `.0` of a question: the highlight follows it.
    ChooseHover(usize),
    /// Mouse or touch on the Sessions dialog.
    Sessions(sessions_impl::SessionsMsg),
    /// A group's arrow in the measurement tree: folds or unfolds it.
    ToggleGroup(ac2_proto::model::TraceOwner),
    /// A live curve's dot in the tree: shown / hidden (kept by the daemon).
    ToggleMeasShown(MeasId),
    /// Ctrl+wheel on a pane: its level axis zooms by `factor` (> 1 in) about `about_db`.
    LevelZoom {
        pane: PaneId,
        about_db: Option<f64>,
        factor: f64,
    },
    /// Shift+wheel on a pane: its level axis pans by `db` (positive: higher levels).
    LevelPan {
        pane: PaneId,
        db: f64,
    },
    /// Mouse on the Leq windows dialog.
    Leq(LeqMsg),
    /// Mouse on the Settings view.
    Settings(SettingsMsg),
    /// Mouse on a pane's impulse-response picture (the transfer and sweep panes' IR views):
    /// that pane's axes, as each pane zooms its own.
    IrNav(PaneId, IrNavMsg),
    /// The mouse on a 3D spectrograph: its camera.
    Cam3d(PaneId, super::Cam3dMsg),
    /// The mouse on an SPL pane's history strip, or on the band bars it shows one of.
    LeqStrip(PaneId, StripMsg),
    /// The mouse on the plan view of the walk setup or the plan editor.
    Plan(crate::walk_setup::PlanMsg),
}

/// What the mouse does on the Leq windows dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeqMsg {
    Focus(crate::leq_dialog::Focus),
    /// A click on a cue line: focused, the caret before its character `usize`.
    Caret(crate::leq_dialog::Focus, usize),
    /// ‹/› on a choice.
    Cycle(crate::leq_dialog::Focus, i32),
    /// Insert, or the plus at a section's heading: a window in the section of this focus,
    /// after its row (at the end from the heading).
    Add(crate::leq_dialog::Focus),
    /// − on a row or Delete: the window of this focus removed.
    Remove(crate::leq_dialog::Focus),
    /// "+ range…" at the band windows' heading: the range row opened.
    OpenRange,
    /// Add on the range row: one band window per band of it.
    AddRange,
    /// × on the range row: closed without adding.
    CloseRange,
    /// On the band transfer step over the page.
    Step(crate::leq_dialog::StepMsg),
    Submit,
    /// Closes the dialog without touching the stimulus.
    Cancel,
}

/// What the mouse does on the stream dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamMsg {
    Focus(Row),
    /// ‹/› on the backend or device row.
    Cycle(Row, i32),
    /// The in-stream box of an input or output.
    Toggle(Row),
    Role(Row, RoleKey),
    /// The mic name of an input.
    EditMic(Row),
    Detect,
    /// The chosen device's driver settings: an ASIO control panel, Audio MIDI Setup.
    Panel,
    DetectConfirm,
    DetectCancel,
    Submit,
    /// Closes the dialog without touching the stimulus.
    Cancel,
    /// *Add an input from another rig…*: opens its dialog.
    AddRemote,
    /// The add dialog's input `.1` of rig `.0`.
    PickRemote(RigId, u16),
    /// Remove the remote input in slot `.0` (asks first).
    RemoveRemote(u16),
}

/// What the mouse does on a dialog (the keyboard goes through [`Msg::Key`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormMsg {
    Focus(usize),
    /// ←/→ on field `.0`.
    Cycle(usize, i32),
    /// The list of channel field `.0` opened, or closed when it is open.
    List(usize),
    /// Line `.0` of the open list picked.
    ListPick(usize),
    /// The pointer moved onto line `.0` of the open list: the cursor follows it.
    ListHover(usize),
    Submit,
    /// Closes the dialog without touching the stimulus.
    Cancel,
}
