//! Application state and its reducer.
//!
//! [`AppState::update`] is pure: a message in, state changed, [`Request`]s out, each for
//! the link of the rig ([`RigState`]) it names. No clock, no socket (a rig holds its link,
//! but only the app sends over it), no egui — every keyboard flow (including the stimulus
//! arm → fire → stop cluster) is tested here without a window.
//!
//! The UI computes no measurement values: it keeps operator choices (view ranges, display
//! offsets, polarity, nudges, selection) and hands them with the received frames to
//! `ac2-scene`, which does all display math.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use ac2_client::MirrorView;
use ac2_proto::Command;
use ac2_proto::GridDef;
use ac2_proto::model::{
    AverageMethod, CalKey, CurveChoice, DelayFinding, DelayOutcome, DelayPick, DelayReference,
    FinderBand, Generator, GeneratorSettings, ImportRole, InputKind, InputSetup, MathDomain,
    MeasKind, Measurement, MicCurveId, Operand, Polarity, SessionRef, Signal, Smoothing,
    SmoothingFraction, SmoothingMode, State, SweepStatus, TraceData, TraceKind, TraceMeta,
    TraceOwner,
};
use ac2_proto::topic::{Stream, Topic};
use ac2_proto::units::{ClientId, Db, Dbfs, Hz, MeasId, Rev, RigId, Seconds, SweepId, TraceId};
pub use ac2_scene::banner::Severity;
use ac2_scene::format;
// The reducer tests read these through `super::*`.
use ac2_scene::spectrum::PeakHold;
use ac2_scene::stimulus::{
    Drive, Next as NextKey, SignalChoice, SignalKind, SineSetting, Stimulus as NextStimulus,
};
use ac2_scene::theme::ThemeName;
use ac2_scene::view::{
    DistortionUnit, FreqRange, IrMode, IrPane, PlotChrome, SpectrumMode, SplMode, SweepMode,
    ViewState,
};
#[cfg(test)]
use ac2_scene::{axis::Range, view::PhaseView};

use crate::anim::FreqNav;
use crate::cal_view::{CalAction, CalView};
use crate::conn::{ConnEvent, DataSnapshot, Request, StimCall, StimEvent, StimRefusal};
use crate::forms::{Form, FormKind};
use crate::keys::{Chord, CommandId, Keymap, RESERVED, STOP_ANYWHERE, Scope};
use crate::leq_dialog::LeqDialog;
use crate::palette::Palette;
use crate::prefs::UiPrefs;
use crate::settings::{FocusWant, Page, Settings};
use crate::stream_dialog::{RoleKey, Row, StreamDialog};

mod display;
pub(crate) use display::KEEPS_MEASURING;
pub use display::{ChoicePrompt, ChoicePurpose, DeletePrompt, DeleteTarget, MoveWhat};
pub(crate) use panes::display_layout::{set_display, wire_display};
pub use panes::levels::{LEVEL_ZOOM_FACTOR, PaneLevels};
pub use panes::local::PaneLocal;
mod pairing;
mod remote_impl;
mod settings_conn;
mod settings_display;
mod settings_impl;
mod settings_signal;
mod settings_stim;
pub use settings_impl::SettingsMsg;
mod cam3d;
mod capture;
mod ir_nav;
pub use cam3d::Cam3dMsg;
pub use ir_nav::IrNavMsg;
mod band_transfer;
mod commands;
pub use panes::drag::{DragItem, DragMsg, DropTarget, EDGE_SHARE, RowDrag, RowDrop, drop_target};
mod advice;
mod glide;
pub use glide::SpecGlide;
mod scroll;
mod walk_bar;
pub use walk_bar::FillGlide;
mod leq;
pub use leq::{LeqPanes, LeqUi};
mod cross_rig;
mod rig;
mod rig_host;
mod rigs;
mod system_time;
pub use leq::export::{EXPORT_DIR, export_path, leq_export_name};
pub use leq::strip::{LeqSpan, STRIP_MIN_S, StripMsg};
pub use panes::pane_export::{PaneExport, pane_export_name};
use rig::Folding;
pub use rig::{FoldedAt, NextFrame, RigState, UNKNOWN_RIG};
pub use rig_host::{AdvertSeen, RigMoved};
pub use rigs::ClockFold;
use rigs::OtherRigs;
mod link;
use link::Pending;
use panes::meas_layout::LayoutQueue;
mod drop_math;
pub(crate) mod dynamics;
mod dynamics_run;
mod own_stops;
mod run_refused;
mod steps_run;
pub use steps_run::{StepsPane, StepsPlan, StepsRunUi};
mod form_list;
mod programme;
pub use programme::{MAX_METERED, Metered, ProgrammeUi, ballistic};
mod meas_edits;
mod meter_form;
mod new_meas;
mod panes;
mod queries;
pub(crate) use queries::inputs::stream_order;
pub(crate) mod sessions_impl;
mod target;
pub use drop_math::DropPlan;
pub use sessions_impl::SessionsMsg;
mod eq_impl;
mod folded;
pub use folded::Folded;
mod min_max;
pub use min_max::MinMaxFold;
mod follow;
use follow::{Due, MeasChoice};
mod made;
use made::Made;
mod asked;
use asked::LastAsked;
mod gen_mirror;
mod sim_impl;
mod sine_lock;
mod stim_bar;
mod stim_events;
mod stim_gens;
mod stim_keys;
mod stim_lease;
mod stim_meas;
mod stim_report;
pub use stim_keys::OwnStim;
pub use stim_meas::{OwnStimulus, StimSource};
mod stimulus;
mod sweep_traces;
mod text;
mod undo;
mod view_only;
mod walk_impl;
pub use ac2_proto::model::layout::EntryRef;
pub use panes::entries::{MAX_WITH, Pick, With};
pub use panes::views::{
    DEFAULT_PANE_AREA, Layout, PaneModes, PaneRig, PaneTemplate, TransferView, View,
};
pub use panes::{Axis, PaneId, PaneNode, PaneRect, Side, SplitGap};
pub use text::{
    curve_what, kind_shown, meas_input, mics_text, open_stream_hint, parse_band, parse_mics,
    parse_session_ref, parse_slot, trace_label,
};
use text::{drawn_in, offset_text, slot_of};
pub use undo::HISTORY_LEN;

mod types;
pub(crate) use types::STIMULUS_STOPPED_TOO;
use types::trace_mic_request;
pub use types::{
    ConnState, FinderChoice, MAX_OBSERVATION_S, PaneKind, RigMenu, RigRow, SMOOTHING_STEPS,
    SUB_OBSERVATIONS_S, SmoothTarget, Smoothable, StimPhase, Stimulus, outputs_text, parse_curve,
    parse_input_curve, spectrum_smoothing,
};
mod msg;
pub use msg::{
    BarEdit, BarMsg, CAL_PAGE, COHERENCE_MASKS, DELAY_FINE_STEP, DelayChoice, FormMsg, HELP_LINE,
    HELP_PAGE, LeqMsg, MAX_TOASTS, Msg, NUDGE_S, NewLogPrompt, Notice, Overlay, PAN_OCTAVES,
    PREVIEW_RENEW_S, PlateMsg, Prompt, PromptKind, RECORD_MAX_S, StreamMsg, Toast, Toasts,
    ZOOM_FACTOR,
};
use msg::{LeqLogSeen, Muted};

/// A run of a sweep measurement, armed (or arming): Enter plays it.
#[derive(Clone, Debug, PartialEq)]
pub struct SweepPlan {
    pub meas: MeasId,
    /// The measurement's name.
    pub name: String,
    /// Its settings as the daemon holds them: armed with, or as the mirror has shown them
    /// taken since. The generator is armed with its sweep, level and outputs.
    pub config: ac2_proto::model::SweepConfig,
    /// The settings Enter sent as the measurement's own (a level or outputs changed while
    /// armed), until the mirror shows them taken.
    pub sent: Option<ac2_proto::model::SweepConfig>,
    /// The edit rev the daemon stored `sent` at: a run sent again before the mirror shows
    /// it goes on this rev, not the mirror's older one.
    pub stored: Option<ac2_proto::units::Rev>,
    /// The measurement's `edit_rev` `config` was read at: the run is sent on it, and the
    /// daemon refuses it once the measurement changed.
    pub edit_rev: ac2_proto::units::Rev,
}

/// Sweep measurements as this client runs them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SweepUi {
    /// The run armed (or arming): Enter plays it; cleared by a stop and once the run it
    /// started has ended.
    pub plan: Option<SweepPlan>,
    /// The run this client started, followed until it is stored or fails.
    pub run: Option<SweepId>,
    /// The last status of that run acted on.
    pub seen: Option<SweepStatus>,
    /// The sweep last selected: the distortion pane shows it while another kind of trace (or
    /// the live measurement) is selected; `None`: the newest.
    pub shown: Option<TraceId>,
    /// The lease is being given back after a finished sweep: its stop is no operator stop.
    pub releasing: bool,
    /// A sweep was asked for while a stop was in flight (a sweep walk's capture, which is
    /// its own key, not Space): it arms once the stop has landed, not into the lease the
    /// stop is releasing.
    pub arm_after_stop: bool,
    /// The mirrored run's step (any client's run) and when this client first saw it, in
    /// `now_s`: the progress strip counts the time within a step from it.
    pub step_seen: Option<(SweepId, SweepStatus, f64)>,
    /// A link found again: the runs this client followed are kept only once the daemon's
    /// first mirror with this client's id shows them as this client's.
    pub confirm_runs: bool,
    /// A finished run's result: once its data is in, the sweep pane's level axis frames it.
    pub fit: Option<TraceId>,
}

/// Everything the UI holds: the app's own state and its rigs' ([`RigState`]).
#[derive(Debug)]
pub struct AppState {
    /// The rig shown (the active tab): the reducer's keys and windows act on it. Held by
    /// value so a method can borrow its fields beside the app's, as with any field.
    pub rig: RigState,
    /// The rigs held besides the shown one, each with its own link, and their bookkeeping.
    pub(crate) others: OtherRigs,
    pub theme: ThemeName,
    /// What the scene builders get; `view.freq` follows `nav`.
    pub view: ViewState,
    /// The frequency axis of every frequency pane (stacked panes read one frequency at one
    /// x), kept with the own panes' measurement in its layout ([`AppState::stored_freq`]).
    /// One axis for the screen up: a zoom on a pane showing a rig in the background moves
    /// it too, and is stored with the shown rig's own panes once it rests, never in that
    /// rig's layout.
    pub nav: FreqNav,
    /// The frequency range Home went to when the app last looked ([`AppState::freq_home`]):
    /// a view still on it moves with it when the session's rate changes.
    pub(crate) freq_home: FreqRange,
    /// The shown rig's sample rate when the app last looked: a range reaching above a new
    /// rate's Nyquist frequency is cut there.
    pub(crate) freq_rate: Option<u32>,
    /// A range cut at a rig's Nyquist frequency (the cut, as shown) and the operator's
    /// range it was cut from: while the view stays on the cut, the operator's range is what
    /// is saved and what a faster rig shows again. Navigating away drops it, after the
    /// message that navigated ([`AppState::follow_freq_home`]).
    pub(crate) freq_uncut: Option<(FreqRange, FreqRange)>,
    /// The 3D spectrograph's tier on this machine's GPU (Settings › 3D quality may override
    /// it); set by the app from the adapter. `None`: the GPU has no 3D view.
    pub auto_tier: Option<ac2_scene::primitives::SkylineTier>,
    pub layout: Layout,
    /// The panes' level axes: ranges, what the operator set, framing and following.
    level_axes: panes::levels::LevelAxes,
    /// The panes' app-local, unsaved state: 3D camera, axes reveal, peak picks, plate hover.
    pub pane_local: PaneLocal,
    /// The size of the panes' area as last drawn (the view writes it): N splits the
    /// focused pane along its longer side.
    pub pane_area: (f32, f32),
    /// The own Leq-column scale, with its unit, of each SPL pane drawn now
    /// ([`crate::scenes::refresh_spl_scales`]): every one of them spans the union of those
    /// in its unit, so one level sits at one height across them.
    pub spl_scales: Vec<(ac2_proto::model::LevelScale, ac2_scene::axis::Range)>,
    /// The colour families of the theme last drawn in ([`AppState::curve_colours`]): made
    /// once per theme, not per picture. Kept behind a lock as the scene builders read the
    /// state through a shared reference.
    families: std::sync::Mutex<Option<Arc<ac2_scene::families::Families>>>,
    /// Remembered between runs (stimulus outputs per device).
    pub prefs: UiPrefs,
    /// `prefs` changed since the app last saved them.
    pub prefs_dirty: bool,
    /// The folder an export prompt starts in, and a relative path is relative to: the last
    /// export's, else the home directory. Never the working directory: started from a
    /// desktop icon, that is wherever the launcher left it.
    pub export_dir: Option<std::path::PathBuf>,
    /// Local time of day for wall times.
    pub local_zone: crate::scenes::LocalZone,
    /// This machine's host name ([`ac2_discovery::local_host_label`]), naming the rigs on it:
    /// this computer's `ac2d` reads as the host. Empty (tests): it goes by its daemon's name.
    pub local_host: String,
    /// This app's build as Settings › Connection shows it ([`crate::BUILD_ID`]; screenshot
    /// tests pin it, since it names the commit).
    pub build_id: String,
    pub overlay: Overlay,
    /// The rig the open window acts on: the active one when it opened (`None`: no window).
    /// While a window is open the rig shown cannot change, so the window never lands on
    /// another rig's state.
    pub window_rig: Option<RigId>,
    /// How far the help overlay or the notification log is scrolled, points from the top
    /// (the view clamps it).
    pub help_scroll: f32,
    /// The scrolled window's visible height, points, as the view last measured it: a page.
    pub help_page: f32,
    /// Shown notifications.
    pub toasts: Toasts,
    /// What rasterises the window: a CPU rasteriser gets fewer frames and no shadows.
    pub rasterizer: ac2_plot::Rasterizer,
    /// The last [`ac2_scene::toast::LOG_LEN`] notifications, oldest first.
    pub notices: std::collections::VecDeque<Notice>,
    pub now_s: f64,
    pub quit: bool,
    /// The window fills the screen (the app applies it).
    pub fullscreen: bool,
    /// With `fullscreen`: the panes alone, every pane of the layout, without the top bar
    /// and the lists (F's second step).
    pub panes_only: bool,
    /// The key that just opened a text overlay also arrives as text; drop that one char.
    swallow_text: Option<char>,
    /// No layout was remembered: the one pane takes the kind of the first measurement once
    /// the daemon's state is known.
    pane_auto: bool,
    /// This client's key, for the Settings view (`None`: it has none).
    pub client_key: Option<crate::settings::ClientKey>,
    /// The operator asked for the connect dialog (the app opens it).
    pub want_connect_dialog: bool,
    /// A pane to write as PNG (the app renders it with the window's GPU and takes it).
    pub pane_export: Option<PaneExport>,
    /// The selection moved from outside the list: the tree brings its row into view (the view
    /// takes it).
    pub tree_reveal: bool,
    /// A key moved the Settings page's focus (or a page was shown): the page brings the
    /// focused row into view once (the view takes it), so the wheel and the mirror's
    /// updates leave the scroll where the operator put it.
    pub settings_reveal: bool,
    /// The SPL panes' history strips and the Leq page's cue fold.
    pub leq_panes: LeqPanes,
    /// Each transfer pane's plot width as last drawn, logical px: how far apart a stage's
    /// bins land on screen, so which stages it receives and draws.
    pub plot_px: BTreeMap<PaneId, f32>,
    /// Each level-steps pane's view and cursor; not saved.
    pub steps_panes: BTreeMap<PaneId, StepsPane>,
    /// The Settings page last shown: the Settings key opens it again.
    settings_page_last: Page,
    /// The keymap of the latest update: toasts and warnings name the keys it binds.
    keys: Keymap,
    /// A list row being dragged onto the panes.
    row_drag: Option<RowDrag>,
    /// Edits of the panes that undo takes back, and what the message under way is to them.
    history: undo::History,
}

impl Default for AppState {
    fn default() -> Self {
        Self::new(ThemeName::Dark, String::new())
    }
}

/// The text a plain key types, if any (letters, digits, `/`, `,`, `.`, space).
fn typed_char(c: &Chord) -> Option<char> {
    if c.command || c.alt {
        return None;
    }
    let name = c.key.symbol_or_name();
    let mut chars = name.chars();
    match (chars.next(), chars.next()) {
        (Some(ch), None) => Some(ch.to_ascii_lowercase()),
        _ if c.key == eframe::egui::Key::Space => Some(' '),
        _ => None,
    }
}

impl AppState {
    /// The theme the panes are drawn with.
    pub fn scene_theme(&self) -> ac2_scene::theme::Theme {
        let mut t = ac2_scene::theme::Theme::by_name(self.theme);
        t.plate_alpha = self.prefs.plate_background.alpha();
        t
    }

    pub fn new(theme: ThemeName, target: String) -> Self {
        Self {
            rig: RigState::new(target),
            others: OtherRigs::default(),
            leq_panes: LeqPanes::default(),
            plot_px: BTreeMap::new(),
            steps_panes: BTreeMap::new(),
            theme,
            view: ViewState::default(),
            nav: FreqNav::new(FreqRange::default()),
            freq_home: FreqRange::default(),
            freq_rate: None,
            freq_uncut: None,
            auto_tier: Some(ac2_scene::primitives::SkylineTier::Full),
            layout: Layout::default(),
            level_axes: Default::default(),
            pane_local: Default::default(),
            pane_area: DEFAULT_PANE_AREA,
            spl_scales: Vec::new(),
            families: std::sync::Mutex::new(None),
            prefs: UiPrefs::default(),
            prefs_dirty: false,
            export_dir: std::env::home_dir(),
            local_zone: crate::scenes::LocalZone::System,
            local_host: String::new(),
            build_id: crate::BUILD_ID.into(),
            overlay: Overlay::None,
            window_rig: None,
            help_scroll: 0.0,
            help_page: HELP_PAGE,
            toasts: Toasts::default(),
            rasterizer: ac2_plot::Rasterizer::Gpu,
            notices: std::collections::VecDeque::new(),
            now_s: 0.0,
            quit: false,
            fullscreen: false,
            panes_only: false,
            swallow_text: None,
            pane_auto: true,
            client_key: None,
            want_connect_dialog: false,
            pane_export: None,
            tree_reveal: false,
            settings_reveal: false,
            settings_page_last: Page::AudioIo,
            keys: Keymap::default(),
            row_drag: None,
            history: undo::History::default(),
        }
    }

    // ----- queries -----------------------------------------------------------------------

    /// [`Self::update`] of a message for the rig in `rig` (the shown one, or one in the
    /// background swapped in): what it asks goes to that rig's link.
    fn update_active(&mut self, msg: Msg, keymap: &Keymap) -> Vec<Request> {
        let mut out = Vec::new();
        let before = self.meter_wants();
        let tick = matches!(msg, Msg::Tick { .. });
        // A split or a plate dragged: one undo step, sent to the daemon once it rests.
        let drag = matches!(
            msg,
            Msg::DragSplit { .. }
                | Msg::Plate(
                    PlateMsg::Move { .. } | PlateMsg::Scale { .. } | PlateMsg::Reset { .. }
                )
        );
        let conn = matches!(msg, Msg::Conn(..));
        let trace = matches!(&msg, Msg::Conn(_, e) if matches!(**e, ConnEvent::Trace(..)));
        // The wheel or a drag on a pane's axes, or a zoom or pan key held: many a second,
        // so the layout goes out once it rests, as a dragged split's does. No undo step: an
        // axis is no layout edit to step back through.
        let gesture = matches!(
            msg,
            Msg::IrNav(
                _,
                IrNavMsg::Zoom { .. }
                    | IrNavMsg::Pan { .. }
                    | IrNavMsg::ValueZoom { .. }
                    | IrNavMsg::ValuePan { .. }
            ) | Msg::LevelZoom { .. }
                | Msg::LevelPan { .. }
                | Msg::Zoom { .. }
                | Msg::Pan { .. }
        ) || self.zoom_key(&msg, keymap);
        let rests = drag || gesture;
        // A click anywhere else in the list or the panes gives the keys back to the panes.
        if matches!(
            msg,
            Msg::FocusPane(_)
                | Msg::SelectMeas(_)
                | Msg::SelectLive(_)
                | Msg::SelectMath(_)
                | Msg::SelectTrace(_)
                | Msg::EditRow(_)
                | Msg::OpenRig
        ) {
            self.rig.input_pick = None;
            // The stimulus bar's field or menu lets the keys go as well.
            if matches!(self.overlay, Overlay::Bar(_)) {
                self.overlay = Overlay::None;
            }
        }
        // What the daemon sends is no operator's step: a drag or gesture under way goes on
        // (another client's layout meanwhile is held, `sync_meas_layout`).
        if !tick && !rests && !conn {
            self.flush_layout_drag(&mut out);
            self.finish_drag();
        }
        if self.keys != *keymap {
            self.keys = keymap.clone();
        }
        let panes_before = self.panes_watch();
        let edit = if drag {
            self.start_drag(&msg);
            None
        } else if tick || conn {
            None
        } else {
            self.undo_watch(&msg)
        };
        self.history.ran_command = None;
        self.history.undoing = false;
        let contents = self.pane_contents();
        let worked_on = self.worked_on(&msg);
        // The pairing rows read only rig state, so they follow the frame tick and what
        // changes that state; data frames, many a second, change none of it.
        let pairing_input = tick
            || matches!(&msg, Msg::Conn(_, e) if matches!(
                **e,
                ConnEvent::Mirror(_)
                    | ConnEvent::Server { .. }
                    | ConnEvent::Connected { .. }
                    | ConnEvent::Connecting { .. }
                    | ConnEvent::Failed { .. }
            ));
        self.update_inner(msg, keymap, &mut out);
        let panes_before = self.others.switch_watch.take().unwrap_or(panes_before);
        if pairing_input {
            self.refresh_pairing();
            self.refresh_clock_folds();
        }
        self.follow_freq_home();
        if !trace {
            self.frame_new_pictures();
        }
        self.want_dynamics_envelopes(&mut out);
        // Starting or stopping a generator changes what the plot shows; it is no work on the
        // plot, so the level axis may follow the new signal at once.
        let generator_key = self.history.ran_command.is_some_and(|c| {
            matches!(
                c,
                CommandId::StimulusArm
                    | CommandId::StimulusFire
                    | CommandId::StimulusStop
                    | CommandId::StopAnywhere
            )
        });
        if let Some(p) = worked_on
            && !generator_key
        {
            self.pane_input(p.unwrap_or(self.layout.focus));
        }
        self.set_pane_rigs(&contents);
        self.window_rig = match self.overlay {
            Overlay::None => None,
            _ => self.window_rig.or(Some(self.rig.id)),
        };
        if let Some(c) = self.overlay.leq().and_then(|d| d.cues_chosen) {
            self.leq_panes.cues_shown = c;
        }
        if tick {
            self.poll_settings(&mut out);
            self.layout_drag_due(&mut out);
        }
        // The lists built from the daemon's answers keep their focus on a line by what it is.
        if let Overlay::Settings(s) = &mut self.overlay {
            s.connection.settle(tick);
            if let Some(d) = self.rig.daemon() {
                s.cal.settle(d, tick);
            }
        }
        self.sync_meters(before, tick, &mut out);
        self.sync_stream_watch(&mut out);
        self.follow_stim_clock();
        self.follow_stim_meas(&mut out);
        if !tick {
            let acted = self.acted();
            self.restore_pane_meas();
            self.select_restored_lead();
            self.restore_meas_choices();
            self.follow_standin();
            // An undo or redo stores what it restores itself, on the owner of the edit only.
            let undoing = std::mem::take(&mut self.history.undoing);
            let row = self.rig.due.own_panes_due && self.others.visiting.is_none();
            self.sync_meas_layout(panes_before, conn || undoing, rests, &mut out);
            if row {
                self.focus_marked();
            }
            // The next key may come before another message: it acts on what the bar shows.
            if self.acted() != acted {
                self.follow_stim_meas(&mut out);
            }
            if let Some(w) = edit.filter(|_| !undoing) {
                let ran = self.history.ran_command;
                self.record_edit(w, ran);
            }
            self.remember_layout();
            self.remember_folds();
            // A closed pane reports no width again: its last one would only linger.
            let views = &self.layout.views;
            self.plot_px.retain(|p, _| views.contains_key(p));
        }
        // A switch midway finished the rig left's requests before it.
        let from = self.others.switched_at.unwrap_or(0);
        self.finish_requests(&mut out, from);
        out
    }

    fn update_inner(&mut self, msg: Msg, keymap: &Keymap, out: &mut Vec<Request>) {
        let out = &mut *out;
        match msg {
            Msg::Key(chord) => self.key(chord, keymap, out),
            Msg::Text(t) => self.text_with(&t, out),
            Msg::Backspace => self.backspace(out),
            Msg::Bar(m) => self.bar_msg(m, keymap, out),
            Msg::Wheel { rows } => self.wheel(rows, keymap),
            Msg::Command(c) if matches!(self.overlay, Overlay::Palette(_)) => {
                self.palette_command(c, keymap, out);
            }
            Msg::Command(c) => self.command(c, keymap, out),
            Msg::Conn(_, e) => self.conn_event(*e, out),
            Msg::Form(m) => self.form_msg(m, out),
            Msg::Stream(m) => self.stream_msg(m, out),
            Msg::NewLog(go) => self.new_log(go, out),
            Msg::Delete(go) => self.delete(go, out),
            Msg::LevelZoom {
                pane,
                about_db,
                factor,
            } => self.level_zoom(pane, about_db, factor),
            Msg::LevelPan { pane, db } => self.level_pan(pane, db),
            Msg::Leq(m) => self.leq_msg(m, out),
            Msg::Settings(m) => self.settings_msg(m, out),
            Msg::IrNav(pane, m) => self.ir_nav(pane, m),
            Msg::Cam3d(p, m) => self.cam3d_msg(p, m),
            Msg::LeqStrip(p, m) => self.leq_strip_msg(p, m, out),
            Msg::Plan(m) => self.plan_msg(m),
            Msg::Tick { now_s, dt_s } => {
                let held = (now_s - self.now_s).max(0.0);
                self.now_s = now_s;
                self.nav.step(dt_s);
                self.view.freq = self.nav.current();
                self.step_cam3d(dt_s);
                self.step_follow();
                if self.toasts.held {
                    for t in &mut self.toasts.list {
                        t.until_s += held;
                    }
                }
                let now = self.now_s;
                self.toasts.list.retain(|t| t.until_s > now);
                self.retire_embers();
            }
            Msg::ToastsHeld(held) => self.toasts.held = held,
            Msg::Rasterizer(r) => {
                if r == ac2_plot::Rasterizer::Software && self.rasterizer != r {
                    self.toast(ac2_scene::toast::SOFTWARE_RENDERING);
                }
                self.rasterizer = r;
            }
            Msg::DismissToast(id) => {
                self.toasts.list.retain(|t| t.id != id);
                // What moved under the pointer is not what it rested on.
                self.toasts.held = false;
            }
            Msg::OpenRig => self.open_settings(crate::settings::Page::Rig, out),
            Msg::SelectMeas(id) => {
                self.select_meas_row(id);
                self.show_found_row();
            }
            Msg::SelectLive(id) => {
                self.select_live_row(id);
                self.show_found_row();
            }
            Msg::SelectMath(id) => {
                self.select_math_row(id);
                self.show_found_row();
            }
            Msg::SelectTrace(id) => {
                // A click on the selected row lets it go; one found by name is wanted.
                if self.rig.selected_trace == Some(id) && !self.others.row_found {
                    self.set_selected_trace(None);
                } else {
                    self.select_trace_row(id);
                }
                self.show_found_row();
            }
            Msg::ToggleShown(id) => self.toggle_shown(id, out),
            Msg::ToggleGroup(g) => {
                self.toggle_group_fold(g);
            }
            Msg::ToggleMeasShown(id) => self.toggle_meas_hidden(id, None, out),
            Msg::Choose(pick) => self.choose(pick, out),
            Msg::ChooseHover(i) => {
                if let Overlay::Choose(c) = &mut self.overlay
                    && i < c.choices.len()
                {
                    c.index = i;
                }
            }
            Msg::Sessions(m) => self.sessions_msg(m, out),
            Msg::RenameTrace(id) => {
                if self.rig.selected_trace != Some(id) {
                    self.select_trace(id);
                }
                // An EQ set's curve is named by its set: a double click opens the set.
                if let Ok(ac2_proto::model::TraceSource::Eq { meas, set, .. }) =
                    self.trace_meta(id).map(|t| t.source)
                {
                    self.open_eq_on(meas, set);
                } else if let Ok(t) = self.trace_meta(id) {
                    self.prompt(PromptKind::TraceRename(id), t.edit.name.clone());
                }
            }
            Msg::EditRow(key) => self.edit_row(key, out),
            // A click in a pane gives it the keyboard; the selection stays on the row the
            // operator chose (the pane's keys act on what it shows).
            Msg::FocusPane(p) => self.layout.set_focus(p),
            Msg::PanePointer { pane, held } => self.pane_pointer(pane, held),
            Msg::InputPick(c) => {
                self.rig.input_pick = (self.rig.input_pick != Some(c)).then_some(c);
            }
            Msg::LegendPick(p, key) => self.legend_pick(p, key),
            Msg::DynamicsCell {
                pane,
                step,
                envelopes,
            } => self.dynamics_pick(pane, step, envelopes),
            Msg::RigPick(row) => self.rig_pick(row, out),
            Msg::DragSplit { path, ratio } => self.drag_split(&path, ratio),
            // The drag's step was closed before the message, as any other message closes it.
            Msg::DragSplitEnd => {}
            Msg::RowDrag(m) => self.row_drag_msg(m, out),
            Msg::OnRig(_, m) => self.update_inner(*m, keymap, out),
            // Turned into the row's own message before it gets here.
            Msg::FindRow { .. } => {}
            Msg::ShowRig(r) => self.switch_rig(r, out),
            Msg::FoldRig(r) => self.toggle_rig_fold(r),
            Msg::FoldInputs => self.toggle_inputs_fold(),
            Msg::Zoom { about_hz, factor } => {
                let t = self.nav.target.zoom(about_hz, factor);
                self.nav.set_target(t);
            }
            Msg::Pan { octaves } => {
                // Dragging follows the pointer directly: no spring lag.
                let t = self.nav.target.pan(octaves);
                self.nav = FreqNav::new(t);
                self.view.freq = t;
            }
            Msg::CursorAt(hz) => self.view.cursor_hz = hz,
            Msg::StepsCursor { pane, db } => self.steps_cursor_at(pane, db),
            Msg::PlotWidth { pane, px } => {
                self.plot_px.insert(pane, px);
            }
            Msg::SpectrographCursor { hz, before_s } => {
                self.view.cursor_hz = Some(hz);
                // The cursor holds the frame it is put on: its time on the history's clock,
                // so it moves back with that frame as newer ones arrive.
                let end = self.spectrograph_end_s(self.layout.focus);
                self.view.spectrum.spectrograph.cursor_at_s = end.map(|e| e - before_s);
            }
            Msg::DistortionUnit { pane, unit } => self.set_distortion_unit(pane, unit),
            Msg::Plate(m) => self.plate_msg(m),
            Msg::LegendScroll { first } => self.view.legend.first = first,
        }
    }

    /// Information: what a key or a reply did.
    fn toast(&mut self, text: impl Into<String>) {
        self.notify(Severity::Info, text.into(), Muted::Never);
    }

    /// A key refused or something missing, with what to do instead.
    fn warn(&mut self, text: impl Into<String>) {
        self.notify(Severity::Warning, text.into(), Muted::WithWarningToasts);
    }

    /// Something failed: a command, the link, the stimulus.
    pub fn fault(&mut self, text: impl Into<String>) {
        self.notify(Severity::Fault, text.into(), Muted::Never);
    }

    /// An Leq limit went over (`over`) or a window came back within it: an alarm the
    /// operator may be causing on purpose, so it goes quiet with the warnings.
    fn leq_alarm(&mut self, over: bool, text: String) {
        let severity = if over {
            Severity::Fault
        } else {
            Severity::Info
        };
        self.notify(severity, text, Muted::WithWarningToasts);
    }

    /// Shows `text` (unless `muted` by the Warning toasts setting) and logs it. The same
    /// message again replaces the one up (newest, its time restarted) rather than
    /// stacking copies, and counts up in the log.
    fn notify(&mut self, severity: Severity, text: String, muted: Muted) {
        // While another rig is shown, a notice about this one says whose it is.
        let text = match self.notice_prefix() {
            Some(p) => p + &text,
            None => text,
        };
        // The naked stage draws no toast; one raised there would pop up later, out of the
        // moment it tells of. The log keeps it.
        let pops = !self.naked_stage()
            && match muted {
                Muted::Never => true,
                Muted::WithWarningToasts => self.prefs.warning_toasts || self.toasts.asked,
            };
        if pops {
            self.toasts
                .list
                .retain(|t| !(t.severity == severity && t.text == text));
            if self.toasts.list.len() >= MAX_TOASTS {
                self.toasts.list.remove(0);
            }
            self.toasts.seq += 1;
            self.toasts.list.push(Toast {
                id: self.toasts.seq,
                until_s: self.now_s + ac2_scene::toast::duration_s(severity, &text),
                text: text.clone(),
                severity,
            });
        }
        match self.notices.back_mut() {
            Some(n) if n.severity == severity && n.text == text => {
                n.count += 1;
                n.at_s = self.now_s;
            }
            _ => {
                if self.notices.len() >= ac2_scene::toast::LOG_LEN {
                    self.notices.pop_front();
                }
                self.notices.push_back(Notice {
                    text,
                    severity,
                    at_s: self.now_s,
                    count: 1,
                });
            }
        }
    }
}

/// The stream a spectrum / RTA measurement's curve comes on; `None` for other kinds.
pub(crate) fn spectrum_stream(m: &Measurement) -> Option<Stream> {
    m.config
        .kind
        .stream()
        .filter(|_| m.config.kind.publishes_levels())
}

/// Fetched trace data takes the mirrored metadata, except the display smoothing: that one
/// describes the columns it was served with.
fn follow_meta(data: &mut Arc<TraceData>, m: &TraceMeta) {
    let mut want = m.clone();
    want.edit.smoothing = data.meta.edit.smoothing;
    if data.meta != want {
        Arc::make_mut(data).meta = want;
    }
}

/// Renames the input choices of a dialog (the device's channel names arrived).
fn relabel(f: &mut Form, names: &[(u16, String)]) {
    for field in &mut f.fields {
        if matches!(
            field.id,
            crate::forms::FieldId::Output | crate::forms::FieldId::MoreOutput(_)
        ) {
            continue;
        }
        if let crate::forms::Value::Channel {
            channels, options, ..
        } = &mut field.value
        {
            for (c, o) in channels.iter().zip(options.iter_mut()) {
                if let Some((_, n)) = names.iter().find(|(x, _)| x == c) {
                    o.clone_from(n);
                }
            }
        }
    }
}

/// `press Shift+O (or Ctrl+K → Open audio I/O)`, from the keys actually bound.
/// The transfer pane's first-run guidance and where it goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmptyHint {
    pub text: String,
    pub place: HintPlace,
}

/// Where the empty-pane hint is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HintPlace {
    /// Centred over the empty plot: nothing else to see there.
    Centre,
    /// One line in the pane's title strip: the plot shows stored curves.
    Title,
}

#[cfg(test)]
mod tests;
