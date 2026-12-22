//! The default bindings, the reserved stimulus cluster and each pane's key hints.

use eframe::egui::Key;

use super::{Chord, CommandId, Scope};

/// One key in one scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Binding {
    pub command: CommandId,
    pub scope: Scope,
    pub chord: Chord,
}

/// The stop that works from anywhere: handled before an open window gets the key. Esc with
/// Shift: the stop key operators already know, made deliberate by the held Shift so that
/// closing a window never stops by accident; the same two keys on every layout (no AltGr,
/// no dead key), never typed text, and taken by no desktop (Ctrl+Esc opens the Windows Start
/// menu, Ctrl/⌘+Space switches input methods or opens Spotlight, F-keys are media keys on
/// many laptops).
pub const STOP_ANYWHERE: Chord = Chord::shift(Key::Escape);

/// The stimulus cluster: these chords mean exactly these commands, in every keymap.
pub const RESERVED: [(Chord, CommandId); 8] = [
    (Chord::key(Key::Space), CommandId::StimulusArm),
    (Chord::key(Key::Enter), CommandId::StimulusFire),
    (Chord::key(Key::Escape), CommandId::StimulusStop),
    (STOP_ANYWHERE, CommandId::StopAnywhere),
    (Chord::key(Key::ArrowUp), CommandId::LevelUp),
    (Chord::key(Key::ArrowDown), CommandId::LevelDown),
    (Chord::shift(Key::ArrowUp), CommandId::LevelUpCoarse),
    (Chord::shift(Key::ArrowDown), CommandId::LevelDownCoarse),
];

/// Default bindings: `(command, scope, chord)`.
pub fn defaults() -> Vec<Binding> {
    use CommandId as C;
    use Key as K;
    use Scope as S;
    let k = Chord::key;
    let sh = Chord::shift;
    let cmd = Chord::command;
    let alt = Chord::alt;
    let alt_sh = |key| Chord {
        shift: true,
        ..Chord::alt(key)
    };
    let mut v: Vec<(C, S, Chord)> = vec![
        // H, not `/`: `/` is Shift+7 on Nordic and German layouts.
        (C::Help, S::Global, k(K::H)),
        (C::Help, S::Global, k(K::F1)),
        (C::Palette, S::Global, cmd(K::K)),
        // Ctrl+P(references): the desktop's Ctrl+, is the transfer pane's whole-sample delay
        // step here, and a letter is on every layout.
        (C::Settings, S::Global, cmd(K::P)),
        (C::Quit, S::Global, cmd(K::Q)),
        // F is full screen in every pane, so no pane binds plain F; F11 as elsewhere.
        (C::Fullscreen, S::Global, k(K::F)),
        (C::Fullscreen, S::Global, k(K::F11)),
        (C::StimulusLevel, S::Global, k(K::L)),
        // The digits beside it are the slots'; 0 is free, and the signal is picked as often
        // as the level is typed.
        (C::StimulusSignal, S::Global, k(K::Num0)),
        // Plain digits are the slots' (as in `ac`); panes take Alt+digit.
        (C::FocusPane1, S::Global, alt(K::Num1)),
        (C::FocusPane2, S::Global, alt(K::Num2)),
        (C::FocusPane3, S::Global, alt(K::Num3)),
        (C::FocusPane4, S::Global, alt(K::Num4)),
        (C::FocusPane5, S::Global, alt(K::Num5)),
        (C::FocusPane6, S::Global, alt(K::Num6)),
        (C::FocusPane7, S::Global, alt(K::Num7)),
        (C::FocusPane8, S::Global, alt(K::Num8)),
        (C::FocusPane9, S::Global, alt(K::Num9)),
        // Plain letters: desktops take Ctrl+Tab and Ctrl+D for themselves, and letters sit
        // where they are on every layout. Q closes a pane; Ctrl+Q, a step further, quits.
        (C::SplitPane, S::Global, k(K::N)),
        (C::ClosePane, S::Global, k(K::Q)),
        // Shift+N, a step on from N: the split just made turns the other way. Alt on the
        // side arrows sizes the pane, as Alt on the level arrows offsets the traces.
        (C::TurnSplit, S::Global, sh(K::N)),
        (C::GrowPane, S::Global, alt(K::ArrowRight)),
        (C::ShrinkPane, S::Global, alt(K::ArrowLeft)),
        (C::SweepNew, S::Global, sh(K::S)),
        // Ctrl+M (the operator's choice): every kind of measurement in one list, so the
        // kinds without a key of their own are found without the palette's words.
        (C::NewMeasurement, S::Global, cmd(K::M)),
        // Shift+M, a step on from M (average the shown traces): a math trace by name.
        (C::NewMath, S::Global, sh(K::M)),
        // Alt+M, the same dialog with its operator on align: two systems' delay and polarity
        // in their overlap.
        (C::NewAlignment, S::Global, alt(K::M)),
        // Tab walks the measurement list row by row, the way it walks a form's fields, and
        // the focused pane shows the measurement of each row it reaches.
        (C::NextInTree, S::Global, k(K::Tab)),
        (C::PrevInTree, S::Global, sh(K::Tab)),
        (C::MaximisePane, S::Global, k(K::W)),
        // Ctrl+Z / Ctrl+Shift+Z as in every editor; both reach the app on the desktops it
        // runs on. No Ctrl+Y: Y and Z swap places on German layouts, and one redo is enough.
        (C::Undo, S::Global, cmd(K::Z)),
        (
            C::Redo,
            S::Global,
            Chord {
                shift: true,
                ..cmd(K::Z)
            },
        ),
        // T strips the focused plot step by step (grid, then labels and cursor) for a clean
        // picture; the theme is in Settings › Display and the palette.
        (C::PlotChrome, S::Global, k(K::T)),
        (C::ZoomIn, S::Global, k(K::I)),
        (C::ZoomOut, S::Global, k(K::O)),
        // Plain O zooms out; the stream dialog takes Shift+O.
        (C::OpenStream, S::Global, sh(K::O)),
        // Alt+S: the saved sessions (S alone is start/stop, Shift+S a sweep).
        (C::Sessions, S::Global, alt(K::S)),
        // Ctrl+S: save is rare enough for a Ctrl chord, and it is the key every editor uses.
        (C::SessionSave, S::Global, cmd(K::S)),
        // Ctrl on the side arrows pans frequency, as Ctrl on the level arrows pans level: the
        // plain side arrows are the cursor's steps along the curve, used far more often.
        (C::PanLeft, S::Global, cmd(K::ArrowLeft)),
        (C::PanRight, S::Global, cmd(K::ArrowRight)),
        (C::ResetView, S::Global, k(K::Home)),
        // The level (vertical) axis of the focused pane, beside the frequency axis's keys:
        // Ctrl+I / Ctrl+O zoom it as I / O zoom frequency, Ctrl on the arrows that move the
        // stimulus level alone pans it (a plain ↑/↓ never pans by mistake), and Home with a
        // modifier frames or resets it as plain Home resets frequency.
        (C::LevelZoomIn, S::Global, cmd(K::I)),
        (C::LevelZoomOut, S::Global, cmd(K::O)),
        (C::LevelPanUp, S::Global, cmd(K::ArrowUp)),
        (C::LevelPanDown, S::Global, cmd(K::ArrowDown)),
        (C::LevelFit, S::Global, sh(K::Home)),
        (C::LevelReset, S::Global, cmd(K::Home)),
        // A display offset spreads traces apart: Alt on the level arrows, Shift for 3 dB as
        // for the stimulus level; Alt+Home back to none.
        (C::OffsetUp, S::Global, alt(K::ArrowUp)),
        (C::OffsetDown, S::Global, alt(K::ArrowDown)),
        (C::OffsetUpCoarse, S::Global, alt_sh(K::ArrowUp)),
        (C::OffsetDownCoarse, S::Global, alt_sh(K::ArrowDown)),
        (C::OffsetClear, S::Global, alt(K::Home)),
        // Delete asks first (Delete again deletes; Enter, the stimulus's, never does).
        // Backspace too: Mac keyboards and many laptops have no Delete key.
        (C::DeleteSelected, S::Global, k(K::Delete)),
        (C::DeleteSelected, S::Global, k(K::Backspace)),
        // F2 edits the row selected last: a trace is renamed, a measurement opens its form.
        (C::EditSelected, S::Global, k(K::F2)),
        (C::Compare, S::Global, k(K::C)),
        // Shift+C steps the selected measurement's colour (C itself compares).
        (C::NextColour, S::Global, sh(K::C)),
        // End: back to the live measurement from a selected trace, the end of the list the
        // traces are stepped through (Esc only stops: a reflex must not move the selection).
        (C::SelectLive, S::Global, k(K::End)),
        // Shift+T, a step on from T (the plot's chrome): the comparison cursor.
        (C::ToggleCursor, S::Global, sh(K::T)),
        // Shift+E: the notifications (errors, warnings) behind the toasts.
        (C::Notifications, S::Global, sh(K::E)),
        (C::Slot1, S::Global, cmd(K::Num1)),
        (C::Slot2, S::Global, cmd(K::Num2)),
        (C::Slot3, S::Global, cmd(K::Num3)),
        (C::Slot4, S::Global, cmd(K::Num4)),
        (C::Slot5, S::Global, cmd(K::Num5)),
        (C::Slot6, S::Global, cmd(K::Num6)),
        (C::Slot7, S::Global, cmd(K::Num7)),
        (C::Slot8, S::Global, cmd(K::Num8)),
        (C::Slot9, S::Global, cmd(K::Num9)),
        (C::ShowSlot1, S::Global, k(K::Num1)),
        (C::ShowSlot2, S::Global, k(K::Num2)),
        (C::ShowSlot3, S::Global, k(K::Num3)),
        (C::ShowSlot4, S::Global, k(K::Num4)),
        (C::ShowSlot5, S::Global, k(K::Num5)),
        (C::ShowSlot6, S::Global, k(K::Num6)),
        (C::ShowSlot7, S::Global, k(K::Num7)),
        (C::ShowSlot8, S::Global, k(K::Num8)),
        (C::ShowSlot9, S::Global, k(K::Num9)),
        // Shift+digit is punctuation on most layouts, so trace selection steps with V; with
        // Alt it reaches the hidden traces too.
        (C::NextTrace, S::Global, k(K::V)),
        (C::PrevTrace, S::Global, sh(K::V)),
        (C::NextAnyTrace, S::Global, alt(K::V)),
        (
            C::PrevAnyTrace,
            S::Global,
            Chord {
                shift: true,
                ..alt(K::V)
            },
        ),
        // A is free in every pane; the digits stay the slots' show / hide. It acts on what
        // was selected last: a measurement or a stored trace.
        (C::ToggleSelected, S::Global, k(K::A)),
        // Shift+A, a step on from A: the whole group (the measurement and its traces).
        (C::HideGroup, S::Global, sh(K::A)),
        // Shift+F2, beside F2 (edit): where the trace is listed.
        (C::MoveTrace, S::Global, sh(K::F2)),
        (C::InsertDelay, S::Transfer, k(K::X)),
        (C::InsertStrongest, S::Transfer, sh(K::X)),
        (C::TypeDelay, S::Transfer, k(K::D)),
        (C::TrackDelay, S::Transfer, k(K::Y)),
        (C::Invert, S::Transfer, k(K::U)),
        (C::Offset, S::Transfer, k(K::J)),
        (C::Offset, S::Spectrum, k(K::J)),
        (C::Offset, S::Distortion, k(K::J)),
        (C::NudgeEarlier, S::Transfer, k(K::Comma)),
        (C::NudgeLater, S::Transfer, k(K::Period)),
        // The measurement's own delay on the same two keys as the display nudge: Ctrl for a
        // whole sample, Alt for a tenth (Shift is never combined with punctuation).
        (C::DelayDown, S::Transfer, cmd(K::Comma)),
        (C::DelayUp, S::Transfer, cmd(K::Period)),
        (C::DelayDownFine, S::Transfer, alt(K::Comma)),
        (C::DelayUpFine, S::Transfer, alt(K::Period)),
        (C::PhaseReference, S::Transfer, k(K::E)),
        // Alt+E: the EQ what-if editor (E is the phase reference, Shift+E notifications).
        (C::EqEditor, S::Transfer, alt(K::E)),
        (C::Target, S::Transfer, k(K::Z)),
        // P is Peaks in both plots: off, hold, tracking. The phase views share Shift+P.
        (C::Peaks, S::Transfer, k(K::P)),
        // M is min / max in both plots, beside the peaks.
        (C::MinMax, S::Transfer, k(K::M)),
        // K steps smoothing coarser, Shift+K finer (off → 1/48 … 1/3 octave), on every live
        // curve of the pane.
        (C::SmoothCoarser, S::Transfer, k(K::K)),
        (C::SmoothFiner, S::Transfer, sh(K::K)),
        // Alt+K steps the transfer's resolution (points per octave) as K steps smoothing:
        // coarser, with Shift finer (1/96 … 1/12 octave).
        (C::ResolutionCoarser, S::Transfer, alt(K::K)),
        (C::ResolutionFiner, S::Transfer, alt_sh(K::K)),
        (C::SmoothCoarser, S::Spectrum, k(K::K)),
        (C::SmoothFiner, S::Spectrum, sh(K::K)),
        // K smooths the sweep's response and its orders, as on the transfer pane.
        (C::SmoothCoarser, S::Distortion, k(K::K)),
        (C::SmoothFiner, S::Distortion, sh(K::K)),
        (C::PhaseView, S::Transfer, sh(K::P)),
        // The cursor's jumps and mark, alike on every pane with a response or a spectrum
        // (the sweep pane's are along its fundamental): the side arrows step it to the next
        // peak up or down in frequency, the way the curve runs on screen; Shift on them
        // to a notch, the other extreme. Alt+D drops the mark (Δ: the cursor then reads its
        // differences from there), Alt+Shift+D clears it; Esc stays the stimulus's stop.
        (C::NextPeak, S::Transfer, k(K::ArrowRight)),
        (C::PrevPeak, S::Transfer, k(K::ArrowLeft)),
        (C::NextNotch, S::Transfer, sh(K::ArrowRight)),
        (C::PrevNotch, S::Transfer, sh(K::ArrowLeft)),
        (C::CursorMark, S::Transfer, alt(K::D)),
        (C::ClearMark, S::Transfer, alt_sh(K::D)),
        (C::NextPeak, S::Spectrum, k(K::ArrowRight)),
        (C::PrevPeak, S::Spectrum, k(K::ArrowLeft)),
        (C::NextNotch, S::Spectrum, sh(K::ArrowRight)),
        (C::PrevNotch, S::Spectrum, sh(K::ArrowLeft)),
        (C::CursorMark, S::Spectrum, alt(K::D)),
        (C::ClearMark, S::Spectrum, alt_sh(K::D)),
        (C::NextPeak, S::Distortion, k(K::ArrowRight)),
        (C::PrevPeak, S::Distortion, k(K::ArrowLeft)),
        (C::NextNotch, S::Distortion, sh(K::ArrowRight)),
        (C::PrevNotch, S::Distortion, sh(K::ArrowLeft)),
        (C::CursorMark, S::Distortion, alt(K::D)),
        (C::ClearMark, S::Distortion, alt_sh(K::D)),
        (C::ResetAverage, S::Transfer, k(K::R)),
        (C::ResetAverage, S::Spectrum, k(K::R)),
        (C::ResetAverage, S::Spl, k(K::R)),
        (C::StartStop, S::Transfer, k(K::S)),
        (C::StartStop, S::Spl, k(K::S)),
        (C::SpectrumStyle, S::Spectrum, k(K::B)),
        (C::StartStop, S::Spectrum, k(K::S)),
        (C::Peaks, S::Spectrum, k(K::P)),
        (C::MinMax, S::Spectrum, k(K::M)),
        // G steps the focused pane's views, Shift+G back: one key pair for every pane, the
        // IR's displays among the views, so no view needs a second key to reach.
        (C::NextView, S::Transfer, k(K::G)),
        (C::PrevView, S::Transfer, sh(K::G)),
        (C::NextView, S::Spectrum, k(K::G)),
        (C::PrevView, S::Spectrum, sh(K::G)),
        (C::NextView, S::Spl, k(K::G)),
        (C::PrevView, S::Spl, sh(K::G)),
        (C::NextView, S::Distortion, k(K::G)),
        (C::PrevView, S::Distortion, sh(K::G)),
        (C::NextView, S::Programme, k(K::G)),
        (C::PrevView, S::Programme, sh(K::G)),
        (C::NextView, S::Dynamics, k(K::G)),
        (C::PrevView, S::Dynamics, sh(K::G)),
        // A level-steps pane: G curves ↔ table; the arrows walk the cursor over the levels
        // played, as they walk a sweep pane's peaks.
        (C::NextView, S::LevelSteps, k(K::G)),
        (C::PrevView, S::LevelSteps, sh(K::G)),
        (C::CursorLeft, S::LevelSteps, k(K::ArrowLeft)),
        (C::CursorRight, S::LevelSteps, k(K::ArrowRight)),
        // The Dynamics pane's picked step: Z / X for level and length (the arrows are the
        // stimulus level, pan and Alt's pane size), Shift the other way; K the metric as it
        // is the smoothing elsewhere; B / Shift+B curves A and B; D GR or THD; E every level.
        (C::DynamicsLevelDown, S::Dynamics, k(K::Z)),
        (C::DynamicsLevelUp, S::Dynamics, sh(K::Z)),
        (C::DynamicsShorter, S::Dynamics, k(K::X)),
        (C::DynamicsLonger, S::Dynamics, sh(K::X)),
        (C::DynamicsMetricNext, S::Dynamics, k(K::K)),
        (C::DynamicsMetricPrev, S::Dynamics, sh(K::K)),
        (C::DynamicsCycleA, S::Dynamics, k(K::B)),
        (C::DynamicsCycleB, S::Dynamics, sh(K::B)),
        (C::DynamicsThd, S::Dynamics, k(K::D)),
        (C::DynamicsAllLevels, S::Dynamics, k(K::E)),
        // Shift+B, beside B (line / fill / bars): the spectrograph's history length.
        (C::SpectrographSpan, S::Spectrum, sh(K::B)),
        // R resets the meter's display. A new log has no key: it discards show data, and
        // Shift+R on the meters beside it only resets readings.
        // The meter's weightings: Shift+F for the time weighting (Fast → Slow → Impulse;
        // plain F is full screen everywhere), Z for the frequency weighting (A → C → Z).
        // Letters only: the same keys on every layout.
        (C::SplTimeWeighting, S::Spl, sh(K::F)),
        (C::SplWeighting, S::Spl, k(K::Z)),
        // Plain L types the stimulus level; Shift+L is the Leq windows.
        (C::LeqWindows, S::Global, sh(K::L)),
        // Shift+I shows or hides the sweep's impulse response, in the distortion pane only
        // (plain I zooms).
        (C::SweepIr, S::Distortion, sh(K::I)),
        // E, as the transfer pane's phase reference: the reference input's own harmonics.
        (C::ReferenceHarmonics, S::Distortion, k(K::E)),
        // P marks the response's peaks and dips, as on the transfer pane.
        (C::Peaks, S::Distortion, k(K::P)),
        // R resets the meters' max, overs and loudness, as it resets the other panes'
        // averaging and the SPL meter's display; Shift+R, a step further, every input's.
        (C::LevelsReset, S::Programme, k(K::R)),
        (C::LevelsResetAll, S::Programme, sh(K::R)),
        (C::LevelsReset, S::Inputs, k(K::R)),
        (C::LevelsResetAll, S::Inputs, sh(K::R)),
        // Shift+W, as Shift+M / Shift+S open a new math trace and a new sweep: the
        // session's spatial walks, a new one first.
        (C::Walks, S::Global, sh(K::W)),
        // The walk pane's actions have no default key: each is a button on the pane, pressed
        // at a mic position with the plots' letters meaning something else one pane over.
        // The 3D spectrograph's own section: what acts on its measurement or view keeps the
        // spectrum's keys; PageUp / PageDown tilt (↑/↓ are the stimulus level, and
        // Ctrl / Alt+↑/↓ the level range and offset, which set the heights here too).
        (C::StartStop, S::Spectrograph3d, k(K::S)),
        (C::ResetAverage, S::Spectrograph3d, k(K::R)),
        (C::NextView, S::Spectrograph3d, k(K::G)),
        (C::PrevView, S::Spectrograph3d, sh(K::G)),
        (C::SpectrographSpan, S::Spectrograph3d, sh(K::B)),
        (C::Peaks, S::Spectrograph3d, k(K::P)),
        (C::Offset, S::Spectrograph3d, k(K::J)),
        // The plain side arrows orbit the 3D camera: no cursor runs along a curve there.
        (C::PanLeft, S::Spectrograph3d, k(K::ArrowLeft)),
        (C::PanRight, S::Spectrograph3d, k(K::ArrowRight)),
        (C::TiltUp, S::Spectrograph3d, k(K::PageUp)),
        (C::TiltDown, S::Spectrograph3d, k(K::PageDown)),
        // The spike count on the spectrum's smoothing keys: K coarser (fewer spikes),
        // Shift+K finer (more), as K / Shift+K smooth coarser / finer one view over.
        (C::FewerSpikes, S::Spectrograph3d, k(K::K)),
        (C::MoreSpikes, S::Spectrograph3d, sh(K::K)),
    ];
    // The IR view shows the transfer pane's measurement: what acts on the measurement
    // there keeps its key here, so the two tables cannot drift apart.
    let ir: Vec<(C, S, Chord)> = v
        .iter()
        .filter(|(c, s, _)| *s == S::Transfer && c.scopes().contains(&S::Ir))
        .map(|(c, _, chord)| (*c, S::Ir, *chord))
        .collect();
    v.extend(ir);
    v.extend(RESERVED.iter().map(|(c, id)| (*id, S::Global, *c)));
    v.into_iter()
        .map(|(command, scope, chord)| Binding {
            command,
            scope,
            chord,
        })
        .collect()
}

/// One entry of a pane's key-hint line: a command operators reach for most in that pane,
/// its short name on the line, and how long it stays as the line narrows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hint {
    pub command: CommandId,
    /// `min/max`, `dB/%`: a few words, the line has little room.
    pub name: &'static str,
    /// Higher stays longer: the lowest goes first when the line does not fit.
    pub priority: u8,
}

const fn hint(command: CommandId, name: &'static str, priority: u8) -> Hint {
    Hint {
        command,
        name,
        priority,
    }
}

/// The most used commands of each pane, in the order its hint line shows them (curated, not
/// counted: everything else is in the help overlay and the palette). Global commands appear
/// where they are what the pane is used for.
pub fn hints(scope: Scope) -> &'static [Hint] {
    use CommandId as C;
    match scope {
        Scope::Global => &[],
        Scope::Transfer => {
            const {
                &[
                    hint(C::NextView, "view", 75),
                    hint(C::ToggleSelected, "show/hide", 80),
                    hint(C::InsertDelay, "find delay", 70),
                    hint(C::Peaks, "peaks", 55),
                    hint(C::MinMax, "min/max", 54),
                    hint(C::SmoothCoarser, "smooth all shown", 60),
                    hint(C::ResolutionCoarser, "resolution", 50),
                ]
            }
        }
        Scope::Spectrum => {
            const {
                &[
                    hint(C::StartStop, "start/stop", 70),
                    hint(C::Peaks, "peaks", 75),
                    hint(C::MinMax, "min/max", 45),
                    hint(C::NextView, "view", 65),
                    hint(C::SmoothCoarser, "smooth all shown", 60),
                    hint(C::LevelFit, "fit level", 55),
                    hint(C::MaximisePane, "maximise", 40),
                ]
            }
        }
        Scope::Ir => {
            const {
                &[
                    hint(C::NextView, "view", 92),
                    hint(C::StartStop, "start/stop", 70),
                    hint(C::InsertDelay, "find delay", 85),
                    hint(C::NudgeEarlier, "delay", 75),
                    hint(C::ResetAverage, "reset", 65),
                    hint(C::ZoomIn, "zoom time", 80),
                    hint(C::Peaks, "peaks", 55),
                    hint(C::LevelFit, "fit level", 55),
                ]
            }
        }
        Scope::Spl => {
            const {
                &[
                    hint(C::NextView, "view", 90),
                    hint(C::SplTimeWeighting, "F/S/I", 88),
                    hint(C::SplWeighting, "A/C/Z", 86),
                    hint(C::LeqWindows, "windows", 80),
                    hint(C::MaximisePane, "maximise", 40),
                ]
            }
        }
        Scope::Distortion => {
            const {
                &[
                    hint(C::SweepNew, "new sweep", 90),
                    hint(C::NextView, "view", 75),
                    hint(C::ReferenceHarmonics, "reference", 60),
                    hint(C::PrevPeak, "peak", 56),
                    hint(C::Peaks, "peaks", 55),
                    hint(C::CursorMark, "mark", 52),
                    hint(C::MaximisePane, "maximise", 50),
                    hint(C::ClosePane, "close pane", 40),
                ]
            }
        }
        Scope::LevelSteps => {
            const {
                &[
                    hint(C::NextView, "curves/table", 90),
                    hint(C::CursorLeft, "level", 85),
                    hint(C::NextTrace, "run", 80),
                    hint(C::StimulusArm, "arm", 75),
                    hint(C::MaximisePane, "maximise", 50),
                    hint(C::ClosePane, "close pane", 40),
                ]
            }
        }
        Scope::Dynamics => {
            const {
                &[
                    hint(C::NextView, "view", 90),
                    hint(C::DynamicsMetricNext, "metric", 85),
                    hint(C::DynamicsLevelDown, "level", 80),
                    hint(C::DynamicsShorter, "length", 78),
                    hint(C::DynamicsCycleB, "curve B", 70),
                    hint(C::DynamicsThd, "GR/THD", 60),
                    hint(C::MaximisePane, "maximise", 50),
                ]
            }
        }
        Scope::Programme => {
            const {
                &[
                    hint(C::LevelsReset, "reset", 90),
                    hint(C::LevelsResetAll, "reset all", 80),
                    hint(C::NextView, "view", 70),
                    hint(C::PlotChrome, "grid", 60),
                    hint(C::MaximisePane, "maximise", 50),
                    hint(C::ClosePane, "close pane", 40),
                ]
            }
        }
        Scope::Spectrograph3d => {
            const {
                &[
                    hint(C::PanLeft, "orbit", 95),
                    hint(C::TiltUp, "tilt", 90),
                    hint(C::ZoomIn, "zoom", 85),
                    hint(C::ResetView, "reset camera", 70),
                    hint(C::NextView, "view", 80),
                    hint(C::StartStop, "start/stop", 75),
                    hint(C::Peaks, "peaks", 65),
                    // W maximise, as on every pane, gives way: eight tips fit a bar.
                    hint(C::FewerSpikes, "spikes", 60),
                ]
            }
        }
        Scope::Walk => {
            const {
                &[
                    hint(C::Walks, "walks", 90),
                    hint(C::StimulusArm, "stimulus", 80),
                    hint(C::MaximisePane, "maximise", 50),
                    hint(C::ClosePane, "close pane", 40),
                ]
            }
        }
        Scope::Inputs => {
            const {
                &[
                    hint(C::LevelsReset, "reset", 90),
                    hint(C::LevelsResetAll, "reset all", 80),
                    hint(C::NextInTree, "measurements", 60),
                    hint(C::PrevInTree, "back", 50),
                ]
            }
        }
    }
}
