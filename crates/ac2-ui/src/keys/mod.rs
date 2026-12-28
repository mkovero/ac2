//! The one binding table: every command, its scopes and its default keys, plus user
//! overrides from `keys.toml`.
//!
//! Rules (PLAN §8.2), enforced by the tests at the bottom:
//! - A binding belongs to a [`Scope`]. The active scope is the focused pane's; a key is looked
//!   up in that scope first, then in `Global`. Within `Global ∪ scope` every chord is unique.
//! - `Inputs` is laid over the active scope while an Inputs row is picked: its chords win,
//!   every other key keeps the pane's meaning, so picking a row turns no pane key off.
//! - `Ir` is the transfer pane in its impulse response view. The same measurement is on
//!   screen, so every `Transfer` binding of a command that also lists `Ir` is the IR
//!   view's too; the commands that read a frequency plot do not list it.
//! - No defaults on `[ ] + - =` or other keys that need AltGr or a dead key on Nordic and
//!   other European layouts.
//! - A command is only bound in scopes where it means something ([`CommandId::scopes`]); the
//!   reducer handles every command, so no key is dead.
//! - The stimulus cluster is reserved: `Space` arm, `Enter` fire, `Esc` stop, `↑/↓` level.
//!   Overrides may not give those chords another meaning. With a window (overlay) open the
//!   window owns the keyboard: its arrows, Enter and Esc never reach the stimulus.
//! - [`STOP_ANYWHERE`] (`Shift+Esc`) stops the stimulus from anywhere, windows included; it
//!   is fixed, so no override can turn a key a dialog types into a stop.

use serde::Deserialize;

mod chord;
mod keymap;
mod keywords;
pub mod naked;
mod table;
#[cfg(test)]
mod tests;

pub use chord::{Chord, LabelStyle, label_style, layout_unsafe, set_label_style};
pub use keymap::{Keymap, config_path};
pub use table::{Binding, Hint, RESERVED, STOP_ANYWHERE, defaults, hints};

/// Where a binding applies.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Global,
    Transfer,
    Spectrum,
    Ir,
    Spl,
    Distortion,
    /// A Programme pane in focus.
    Programme,
    /// A row of the Inputs list picked (clicked): its meters' keys, laid over the focused
    /// pane's.
    Inputs,
    /// A spatial walk's pane in focus.
    Walk,
    /// A spectrum pane in its 3D spectrograph view: camera keys.
    Spectrograph3d,
    /// A Dynamics pane in focus.
    Dynamics,
    /// A Sweep / distortion pane showing a level-steps measurement.
    LevelSteps,
}

impl Scope {
    pub const ALL: [Scope; 12] = [
        Scope::Global,
        Scope::Transfer,
        Scope::Spectrum,
        Scope::Ir,
        Scope::Spl,
        Scope::Distortion,
        Scope::Programme,
        Scope::Inputs,
        Scope::Walk,
        Scope::Spectrograph3d,
        Scope::Dynamics,
        Scope::LevelSteps,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Scope::Global => "global",
            Scope::Transfer => "transfer",
            Scope::Spectrum => "spectrum",
            Scope::Ir => "ir",
            Scope::Spl => "spl",
            Scope::Distortion => "distortion",
            Scope::Programme => "programme",
            Scope::Inputs => "inputs",
            Scope::Walk => "walk",
            Scope::Spectrograph3d => "spectrograph_3d",
            Scope::Dynamics => "dynamics",
            Scope::LevelSteps => "level_steps",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Scope::Global => "Everywhere",
            Scope::Transfer => "Transfer function",
            Scope::Spectrum => "Spectrum / RTA",
            Scope::Ir => "Transfer: impulse response view",
            Scope::Spl => "SPL",
            Scope::Distortion => "Sweep / distortion",
            Scope::Programme => "Programme",
            Scope::Inputs => "Inputs list row",
            Scope::Walk => "Spatial walk",
            Scope::Spectrograph3d => "Spectrum / RTA: 3D spectrograph",
            Scope::Dynamics => "Dynamics",
            Scope::LevelSteps => "Sweep / distortion: level steps",
        }
    }

    fn parse(s: &str) -> Option<Scope> {
        Scope::ALL.into_iter().find(|x| x.name() == s)
    }
}

macro_rules! commands {
    ($($id:ident => $name:literal, $title:literal, [$($scope:ident),*];)*) => {
        /// Every command the UI has; the palette lists all of them.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum CommandId { $($id,)* }

        impl CommandId {
            pub const ALL: &'static [CommandId] = &[$(CommandId::$id,)*];

            /// Name in `keys.toml`.
            pub fn name(self) -> &'static str {
                match self { $(CommandId::$id => $name,)* }
            }

            /// What the palette and the help overlay say.
            pub fn title(self) -> &'static str {
                match self { $(CommandId::$id => $title,)* }
            }

            /// Scopes where a binding of this command means something.
            pub fn scopes(self) -> &'static [Scope] {
                match self { $(CommandId::$id => &[$(Scope::$scope),*],)* }
            }

            pub fn from_name(s: &str) -> Option<CommandId> {
                Self::ALL.iter().copied().find(|c| c.name() == s)
            }
        }
    };
}

commands! {
    Help => "help", "Key bindings", [Global];
    Notifications => "notifications", "Notifications…", [Global];
    Palette => "palette", "Command palette", [Global];
    Settings => "settings", "Settings…", [Global];
    Rigs => "rigs", "Rigs…", [Global];
    ConnectRig => "connect_rig", "Connect a rig…", [Global];
    AddRemoteInput => "add_remote_input", "Input from another rig…", [Global];
    BetweenRigs => "between_rigs", "Paired rigs", [Global];
    Quit => "quit", "Quit", [Global];
    Fullscreen => "fullscreen", "Full screen", [Global];
    PanesOnly => "panes_only", "Panes only, full screen", [Global];
    KeyHints => "key_hints", "Key hints", [Global];
    WarningToasts => "warning_toasts", "Warning toasts", [Global];

    StimulusArm => "stimulus_arm", "Arm or stop stimulus", [Global];
    StimulusFire => "stimulus_fire", "Fire or stop stimulus", [Global];
    StimulusStop => "stimulus_stop", "Stop stimulus", [Global];
    StopAnywhere => "stimulus_stop_anywhere", "Stop stimulus anywhere", [Global];
    LevelUp => "level_up", "Stimulus level +1 dB", [Global];
    LevelDown => "level_down", "Stimulus level −1 dB", [Global];
    LevelUpCoarse => "level_up_coarse", "Stimulus level +3 dB", [Global];
    LevelDownCoarse => "level_down_coarse", "Stimulus level −3 dB", [Global];
    StimulusLevel => "stimulus_level", "Set stimulus level", [Global];
    StimulusSignal => "stimulus_signal", "Stimulus signal menu", [Global];
    StimulusOutputs => "stimulus_outputs", "Stimulus outputs menu", [Global];

    FocusPane1 => "focus_pane_1", "Focus pane 1", [Global];
    FocusPane2 => "focus_pane_2", "Focus pane 2", [Global];
    FocusPane3 => "focus_pane_3", "Focus pane 3", [Global];
    FocusPane4 => "focus_pane_4", "Focus pane 4", [Global];
    FocusPane5 => "focus_pane_5", "Focus pane 5", [Global];
    FocusPane6 => "focus_pane_6", "Focus pane 6", [Global];
    FocusPane7 => "focus_pane_7", "Focus pane 7", [Global];
    FocusPane8 => "focus_pane_8", "Focus pane 8", [Global];
    FocusPane9 => "focus_pane_9", "Focus pane 9", [Global];
    SplitPane => "split_pane", "Split pane", [Global];
    ClosePane => "close_pane", "Close pane", [Global];
    TurnSplit => "turn_split", "Turn split", [Global];
    GrowPane => "grow_pane", "Grow pane", [Global];
    ShrinkPane => "shrink_pane", "Shrink pane", [Global];
    TransferStack => "transfer_stack", "Transfer stack", [Global];
    MaximisePane => "maximise_pane", "Maximise pane", [Global];
    Undo => "undo", "Undo pane change", [Global];
    Redo => "redo", "Redo pane change", [Global];
    NextInTree => "next_in_tree", "Next list row", [Global];
    PrevInTree => "prev_in_tree", "Previous list row", [Global];
    CycleTheme => "cycle_theme", "Theme", [Global];
    PlotChrome => "plot_chrome", "Plot chrome", [Global];
    ZoomIn => "zoom_in", "Zoom in", [Global];
    ZoomOut => "zoom_out", "Zoom out", [Global];
    PanLeft => "pan_left", "Pan left", [Global, Spectrograph3d];
    PanRight => "pan_right", "Pan right", [Global, Spectrograph3d];
    ResetView => "reset_view", "Reset zoom", [Global];
    LevelZoomIn => "level_zoom_in", "Zoom level in", [Global];
    LevelZoomOut => "level_zoom_out", "Zoom level out", [Global];
    LevelPanUp => "level_pan_up", "Pan level up", [Global];
    LevelPanDown => "level_pan_down", "Pan level down", [Global];
    LevelFit => "level_fit", "Fit level", [Global];
    LevelReset => "level_reset", "Reset axes", [Global];
    ToggleCursor => "toggle_cursor", "Comparison cursor", [Global];
    Compare => "compare", "Compare…", [Global];
    ClearCompare => "clear_compare", "Clear compare", [Global];
    CursorLeft => "cursor_left", "Cursor left", [Global, LevelSteps];
    CursorRight => "cursor_right", "Cursor right", [Global, LevelSteps];
    Slot1 => "slot_1", "Capture pane to slot 1", [Global];
    Slot2 => "slot_2", "Capture pane to slot 2", [Global];
    Slot3 => "slot_3", "Capture pane to slot 3", [Global];
    Slot4 => "slot_4", "Capture pane to slot 4", [Global];
    Slot5 => "slot_5", "Capture pane to slot 5", [Global];
    Slot6 => "slot_6", "Capture pane to slot 6", [Global];
    Slot7 => "slot_7", "Capture pane to slot 7", [Global];
    Slot8 => "slot_8", "Capture pane to slot 8", [Global];
    Slot9 => "slot_9", "Capture pane to slot 9", [Global];
    ShowSlot1 => "show_slot_1", "Show/hide pane's slot 1", [Global];
    ShowSlot2 => "show_slot_2", "Show/hide pane's slot 2", [Global];
    ShowSlot3 => "show_slot_3", "Show/hide pane's slot 3", [Global];
    ShowSlot4 => "show_slot_4", "Show/hide pane's slot 4", [Global];
    ShowSlot5 => "show_slot_5", "Show/hide pane's slot 5", [Global];
    ShowSlot6 => "show_slot_6", "Show/hide pane's slot 6", [Global];
    ShowSlot7 => "show_slot_7", "Show/hide pane's slot 7", [Global];
    ShowSlot8 => "show_slot_8", "Show/hide pane's slot 8", [Global];
    ShowSlot9 => "show_slot_9", "Show/hide pane's slot 9", [Global];
    NextTrace => "next_trace", "Next trace", [Global];
    PrevTrace => "prev_trace", "Previous trace", [Global];
    NextAnyTrace => "next_any_trace", "Next trace incl. hidden", [Global];
    PrevAnyTrace => "prev_any_trace", "Previous trace incl. hidden", [Global];
    ToggleSelected => "toggle_selected", "Show/hide curve", [Global];
    TraceSlot => "trace_slot", "Move trace to slot…", [Global];
    TraceRename => "trace_rename", "Rename trace…", [Global];
    TraceExport => "trace_export", "Export trace…", [Global];
    ExportPanePng => "pane_export_png", "Export pane as PNG…", [Global];
    SelectLive => "select_live", "Select live", [Global];
    DeleteSelected => "delete_selected", "Delete selected…", [Global];
    EditSelected => "edit_selected", "Edit selected…", [Global];
    OffsetUp => "offset_up", "Offset +1 dB", [Global];
    OffsetDown => "offset_down", "Offset −1 dB", [Global];
    OffsetUpCoarse => "offset_up_coarse", "Offset +3 dB", [Global];
    OffsetDownCoarse => "offset_down_coarse", "Offset −3 dB", [Global];
    OffsetClear => "offset_clear", "Clear offset", [Global];
    ImportTrace => "import_trace", "Import trace…", [Global];
    Sessions => "sessions", "Sessions…", [Global];
    SessionNew => "session_new", "New session…", [Global];
    SessionLoad => "session_load", "Open session…", [Global];
    SessionSave => "session_save", "Save session", [Global];
    SessionSaveAs => "session_save_as", "Save session as…", [Global];
    SessionExport => "session_export", "Export session…", [Global];
    Reconnect => "reconnect", "Reconnect", [Global];
    OpenStream => "stream_open", "Open audio I/O…", [Global];
    CloseStream => "stream_close", "Close audio I/O", [Global];
    Record => "record", "Record", [Global];
    ReplayRecording => "replay_recording", "Replay recording…", [Global];
    NewMeasurement => "meas_new", "New measurement…", [Global];
    NewTransfer => "meas_new_transfer", "New transfer…", [Global];
    NewSpectrum => "meas_new_spectrum", "New spectrum…", [Global];
    NewRta => "meas_new_rta", "New RTA…", [Global];
    NewSpl => "meas_new_spl", "New SPL meter…", [Global];
    NewMath => "meas_new_math", "New math…", [Global];
    NewAlignment => "meas_new_alignment", "New alignment…", [Global];
    EditMeas => "meas_edit", "Edit measurement…", [Global];
    NextColour => "meas_colour_next", "Next colour", [Global];
    PrevColour => "meas_colour_prev", "Previous colour", [Global];
    HideGroup => "hide_group", "Show/hide measurement", [Global];
    MoveTrace => "move_trace", "Move trace…", [Global];
    ToggleGroup => "toggle_group", "Fold/unfold measurement", [Global];
    FoldInputs => "fold_inputs", "Fold/unfold inputs", [Global];
    InputSetup => "input_setup", "Input setup…", [Global];
    Calibrations => "calibrations", "Calibrations…", [Global];
    InputMics => "input_mics", "Set input mics…", [Global];
    MicCurve => "mic_curve", "Next mic curve", [Global];
    MicCurveInput => "mic_curve_input", "Set input mic curve…", [Global];
    CalDelete => "cal_delete", "Delete calibration…", [Global];
    TraceMicCurve => "trace_mic_curve", "Set trace mic curve…", [Global];
    SweepNew => "sweep_new", "New sweep…", [Global];
    LeqWindows => "leq_windows", "Leq settings…", [Global];
    SplFast => "spl_fast", "Fast time weighting", [Global];
    SplSlow => "spl_slow", "Slow time weighting", [Global];
    SplImpulse => "spl_impulse", "Impulse time weighting", [Global];
    SplA => "spl_a", "A weighting", [Global];
    SplC => "spl_c", "C weighting", [Global];
    SplZ => "spl_z", "Z weighting", [Global];

    ResetAverage => "reset_average", "Reset averaging", [Transfer, Spectrum, Ir, Spl, Spectrograph3d];
    StartStop => "start_stop", "Start/stop", [Transfer, Spectrum, Ir, Spl, Spectrograph3d];

    InsertDelay => "insert_delay", "Find first arrival", [Transfer, Ir];
    EqEditor => "eq_editor", "EQ…", [Transfer];
    InsertStrongest => "insert_strongest", "Find strongest peak", [Transfer, Ir];
    TypeDelay => "type_delay", "Set delay…", [Transfer, Ir];
    TrackDelay => "track_delay", "Delay tracking", [Transfer, Ir];
    DelayDown => "delay_down", "Delay −1 sample", [Transfer, Ir];
    DelayUp => "delay_up", "Delay +1 sample", [Transfer, Ir];
    DelayDownFine => "delay_down_fine", "Delay −0.1 sample", [Transfer, Ir];
    DelayUpFine => "delay_up_fine", "Delay +0.1 sample", [Transfer, Ir];
    FinderAuto => "finder_auto", "Finder band auto", [Transfer, Ir];
    FinderFull => "finder_full", "Finder band full", [Transfer, Ir];
    FinderMid => "finder_mid", "Finder band mid", [Transfer, Ir];
    FinderSub => "finder_sub", "Finder band sub", [Transfer, Ir];
    FinderCustom => "finder_custom", "Finder band custom…", [Transfer, Ir];
    FinderObservation => "finder_observation", "Finder observation…", [Transfer, Ir];
    Invert => "invert", "Invert polarity", [Transfer];
    Offset => "offset", "Set offset…", [Transfer, Spectrum, Spectrograph3d, Distortion];
    NudgeEarlier => "nudge_earlier", "Delay −0.1 ms", [Transfer, Ir];
    NudgeLater => "nudge_later", "Delay +0.1 ms", [Transfer, Ir];
    PhaseReference => "phase_reference", "Set phase reference", [Transfer];
    Target => "target", "Target curve…", [Transfer];
    TargetFile => "target_file", "Load target file…", [Transfer];
    TargetFlat => "target_flat", "Flat target", [Transfer];
    TargetTilt => "target_tilt", "House tilt target…", [Transfer];
    TargetLoudness => "target_loudness", "Loudness shift…", [Transfer];
    CoherenceMask => "coherence_mask", "Coherence mask", [Transfer];
    CoherencePlacement => "coherence_placement", "Coherence placement", [Transfer];
    LegendTopLeft => "legend_top_left", "Legend top-left", [Transfer, Spectrum, Distortion, Spectrograph3d, Ir, Dynamics, LevelSteps];
    LegendTopRight => "legend_top_right", "Legend top-right", [Transfer, Spectrum, Distortion, Spectrograph3d, Ir, Dynamics, LevelSteps];
    LegendBottomLeft => "legend_bottom_left", "Legend bottom-left", [Transfer, Spectrum, Distortion, Spectrograph3d, Ir, Dynamics, LevelSteps];
    LegendBottomRight => "legend_bottom_right", "Legend bottom-right", [Transfer, Spectrum, Distortion, Spectrograph3d, Ir, Dynamics, LevelSteps];
    LegendHide => "legend_hide", "Show/hide legend", [Transfer, Spectrum, Distortion, Spectrograph3d, Ir, Dynamics, LevelSteps];
    Average => "average", "Average power", [Transfer];
    AverageComplex => "average_complex", "Average complex", [Transfer];
    AverageCoherence => "average_coherence", "Average coherence-weighted", [Transfer];
    PhaseView => "phase_view", "Phase view", [Transfer];
    SmoothCoarser => "smooth_coarser", "Smoothing coarser", [Transfer, Spectrum, Spectrograph3d, Distortion];
    SmoothFiner => "smooth_finer", "Smoothing finer", [Transfer, Spectrum, Spectrograph3d, Distortion];
    ResolutionCoarser => "resolution_coarser", "Resolution coarser", [Transfer];
    ResolutionFiner => "resolution_finer", "Resolution finer", [Transfer];
    SmoothOff => "smooth_off", "Smoothing off", [Transfer, Spectrum, Spectrograph3d, Distortion];
    Smooth48 => "smooth_48", "Smoothing 1/48 oct", [Transfer, Spectrum, Spectrograph3d, Distortion];
    Smooth24 => "smooth_24", "Smoothing 1/24 oct", [Transfer, Spectrum, Spectrograph3d, Distortion];
    Smooth12 => "smooth_12", "Smoothing 1/12 oct", [Transfer, Spectrum, Spectrograph3d, Distortion];
    Smooth6 => "smooth_6", "Smoothing 1/6 oct", [Transfer, Spectrum, Spectrograph3d, Distortion];
    Smooth3 => "smooth_3", "Smoothing 1/3 oct", [Transfer, Spectrum, Spectrograph3d, Distortion];
    NextPeak => "next_peak", "Next peak", [Transfer, Spectrum, Distortion, Ir];
    PrevPeak => "prev_peak", "Previous peak", [Transfer, Spectrum, Distortion, Ir];
    NextNotch => "next_notch", "Next notch", [Transfer, Spectrum, Distortion];
    PrevNotch => "prev_notch", "Previous notch", [Transfer, Spectrum, Distortion];
    CursorMark => "cursor_mark", "Cursor mark", [Transfer, Spectrum, Distortion, Ir];
    ClearMark => "clear_mark", "Clear cursor mark", [Transfer, Spectrum, Distortion, Ir];

    SpectrumStyle => "spectrum_style", "Spectrum style", [Spectrum];
    SineLock => "sine_lock", "Lock sine to FFT bins", [Spectrum];
    Peaks => "peaks", "Peaks", [Transfer, Spectrum, Spectrograph3d, Ir, Distortion];
    MinMax => "min_max", "Min/max", [Transfer, Spectrum];
    SpectrographSpan => "spectrograph_span", "Spectrograph span", [Spectrum, Spectrograph3d];
    SpectrographColours => "spectrograph_colours", "Next colour map", [Spectrum, Spectrograph3d];
    SpectrographViridis => "spectrograph_colours_viridis", "Colour map viridis", [Spectrum, Spectrograph3d];
    SpectrographMagma => "spectrograph_colours_magma", "Colour map magma", [Spectrum, Spectrograph3d];
    SpectrographInferno => "spectrograph_colours_inferno", "Colour map inferno", [Spectrum, Spectrograph3d];
    SpectrographCividis => "spectrograph_colours_cividis", "Colour map cividis", [Spectrum, Spectrograph3d];
    SpectrographGrey => "spectrograph_colours_grey", "Colour map grey", [Spectrum, Spectrograph3d];
    SpectrographIce => "spectrograph_colours_ice", "Colour map ice", [Spectrum, Spectrograph3d];
    TiltUp => "tilt_up", "Tilt up", [Spectrograph3d];
    TiltDown => "tilt_down", "Tilt down", [Spectrograph3d];
    FewerSpikes => "fewer_spikes", "Fewer spikes", [Spectrograph3d];
    MoreSpikes => "more_spikes", "More spikes", [Spectrograph3d];

    NextView => "next_view", "Next view", [Transfer, Spectrum, Ir, Spl, Distortion, Programme, Spectrograph3d, Dynamics, LevelSteps];
    PrevView => "prev_view", "Previous view", [Transfer, Spectrum, Ir, Spl, Distortion, Programme, Spectrograph3d, Dynamics, LevelSteps];

    SplShowMeter => "spl_show_meter", "Meter view", [Spl];
    SplShowLeq => "spl_show_leq", "Leq view", [Spl];
    SplShowMeterLeq => "spl_show_meter_leq", "Meter + Leq view", [Spl];
    SplShowBands => "spl_show_bands", "Band Leq view", [Spl];
    SplLeqStyle => "spl_leq_style", "Leq style", [Spl];
    SplLeqHistory => "spl_leq_history", "Leq history", [Spl];
    SplNewLog => "spl_new_log", "New SPL log…", [Spl];
    SplLogExport => "spl_log_export", "Export Leq log…", [Spl];
    SplLogExportPrevious => "spl_log_export_previous", "Export previous Leq log…", [Spl];
    SplTimeWeighting => "spl_time_weighting", "Time weighting", [Spl];
    SplWeighting => "spl_weighting", "Frequency weighting", [Spl];

    DistortionUnit => "distortion_unit", "Distortion unit", [Distortion, LevelSteps];
    SweepIr => "sweep_ir", "Sweep IR view", [Distortion];
    ReferenceHarmonics => "reference_harmonics", "Reference harmonics", [Distortion];

    DynamicsLevelDown => "dynamics_level_down", "Step level down", [Dynamics];
    DynamicsLevelUp => "dynamics_level_up", "Step level up", [Dynamics];
    DynamicsShorter => "dynamics_shorter", "Shorter burst", [Dynamics];
    DynamicsLonger => "dynamics_longer", "Longer burst", [Dynamics];
    DynamicsMetricNext => "dynamics_metric_next", "Next metric", [Dynamics];
    DynamicsMetricPrev => "dynamics_metric_prev", "Previous metric", [Dynamics];
    DynamicsCycleA => "dynamics_cycle_a", "Next curve A", [Dynamics];
    DynamicsCycleB => "dynamics_cycle_b", "Next curve B", [Dynamics];
    DynamicsThd => "dynamics_thd", "Gain reduction or THD", [Dynamics];
    DynamicsAllLevels => "dynamics_all_levels", "Every level of A", [Dynamics];

    LevelsReset => "levels_reset", "Reset input meters", [Programme, Inputs];
    LevelsResetAll => "levels_reset_all", "Reset every input's meters", [Programme, Inputs];

    Walks => "walks", "Spatial walk…", [Global];
    WalkCapture => "walk_capture", "Capture here and go on", [Walk];
    WalkNext => "walk_next", "Next step", [Walk];
    WalkPrev => "walk_prev", "Previous step", [Walk];
    WalkRedo => "walk_redo", "Redo point and reset", [Walk];
    WalkSkip => "walk_skip", "Skip point", [Walk];
    WalkSwap => "walk_swap", "Mics trade places", [Walk];

    SimRun => "sim_run", "Simulate room", [Global];
    SimFit => "sim_fit", "Fit simulation to walk", [Global];
    SimMap => "sim_map", "Coverage map", [Global];
    SimCancel => "sim_cancel", "Cancel simulation", [Global];
}
