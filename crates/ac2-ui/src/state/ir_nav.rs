//! Navigation of the impulse-response pictures (the transfer and sweep panes' IR views):
//! the same keys and mouse gestures as the frequency panes, on a time axis. I / O and the
//! wheel zoom time, Ctrl+←/→ and a drag pan it, Ctrl+I / Ctrl+O, Ctrl+↑/↓ and Ctrl / Shift+wheel move
//! the amplitude (linear) or dB (log, ETC) axis, Home shows the whole IR, Shift+Home frames
//! the curve, Ctrl+Home goes back to the defaults; C and a click place the cursor (its
//! steps are palette commands). Navigation only: the IR is drawn as received.

use std::borrow::Cow;

use ac2_proto::FrameData;
use ac2_proto::frame::IrFrame;
use ac2_proto::model::{TraceData, TraceKind};
use ac2_proto::topic::Stream;
use ac2_scene::axis::Range;
use ac2_scene::format;
use ac2_scene::view::{IR_AMPLITUDE_BOUNDS, IrAxes, IrExtent, IrMode, IrPane, level};

use super::{AppState, LEVEL_ZOOM_FACTOR, PaneKind, ZOOM_FACTOR};
use crate::keys::CommandId;

/// What the mouse does on an IR picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum IrNavMsg {
    /// The wheel: time zooms by `factor` (> 1 in) about `about_ms`.
    Zoom { about_ms: f64, factor: f64 },
    /// A drag: time pans by `ms` (positive shows later times).
    Pan { ms: f64 },
    /// Ctrl+wheel: the value axis zooms by `factor` about `about` (FS or dB).
    ValueZoom { about: Option<f64>, factor: f64 },
    /// Shift+wheel: the value axis pans by `by` (FS or dB; positive shows higher values).
    ValuePan { by: f64 },
    /// A click: the cursor at `t_ms`.
    Cursor { t_ms: f64 },
}

/// The navigation commands an IR picture takes over from the frequency panes.
pub(super) fn is_nav(c: CommandId) -> bool {
    use CommandId as C;
    matches!(
        c,
        C::ZoomIn
            | C::ZoomOut
            | C::PanLeft
            | C::PanRight
            | C::ResetView
            | C::LevelZoomIn
            | C::LevelZoomOut
            | C::LevelPanUp
            | C::LevelPanDown
            | C::LevelFit
            | C::LevelReset
            | C::ToggleCursor
            | C::CursorLeft
            | C::CursorRight
    )
}

impl AppState {
    /// The IR picture the focused pane shows, if it shows one: the transfer pane in its IR
    /// view always (with or without an IR), the sweep pane in its IR view while a sweep with
    /// an IR is shown (without one it draws the distortion view, whose keys stay).
    pub fn ir_target(&self) -> Option<IrPane> {
        match self.layout.focus_kind() {
            PaneKind::Transfer if self.layout.focused().shows_ir() => Some(IrPane::Live),
            PaneKind::Distortion
                if self.modes().sweep.ir().is_some()
                    && self
                        .pane_sweep(self.layout.focus)
                        .is_some_and(|(d, _)| d.sweep.is_some()) =>
            {
                Some(IrPane::Sweep)
            }
            _ => None,
        }
    }

    /// The measurement whose IR the IR keys act on: the focused IR view's, else the lead
    /// transfer pane's.
    fn live_ir_meas(&self) -> Option<&ac2_proto::model::Measurement> {
        if self.layout.focused().shows_ir() {
            self.pane_meas(self.layout.focus)
        } else {
            crate::scenes::focus_tf(self)
        }
    }

    /// The stored trace transfer pane `pane`'s IR view draws instead of its live IR: the
    /// selected trace, when it is a transfer trace captured with an impulse response that
    /// the pane draws (in its group, or compared). Selecting the
    /// trace is what picks it, as it picks the sweep pane's run; with no such trace
    /// selected the view follows its measurement live.
    pub fn stored_ir(&self, pane: Option<crate::state::PaneId>) -> Option<&TraceData> {
        let pane = pane?;
        let shown = self.pane_meas(pane);
        let (d, _) = self.rig.traces.get(&self.rig.selected_trace?)?;
        (d.meta.kind == TraceKind::Transfer
            && d.ir.is_some()
            && (self.on_pane(PaneKind::Transfer, &d.meta, shown)
                || self.trace_compared_on(PaneKind::Transfer, &d.meta, pane)))
        .then_some(d.as_ref())
    }

    /// The IR picture `p` draws, when it has one.
    pub fn ir_frame_of(&self, p: IrPane) -> Option<Cow<'_, IrFrame>> {
        match p {
            IrPane::Live => {
                let shown = self.live_ir_meas();
                if let Some(d) = self.stored_ir(self.ir_pane()) {
                    return ac2_scene::ir::stored_frame(d).map(Cow::Owned);
                }
                let m = shown?;
                if self.meas_hidden(m) {
                    return None;
                }
                match &crate::scenes::frame(self, m.id, Stream::Ir)?.frame.data {
                    FrameData::Ir(f) => Some(Cow::Borrowed(f)),
                    _ => None,
                }
            }
            IrPane::Sweep => {
                let (d, _) = self.kind_sweep()?;
                ac2_scene::distortion::ir_frame(d).map(Cow::Owned)
            }
        }
    }

    /// Where the IR of picture `p` lies in time, when it has one.
    pub fn ir_extent(&self, p: IrPane) -> Option<IrExtent> {
        match p {
            IrPane::Live => self
                .ir_frame_of(p)
                .map(|f| ac2_scene::ir::extent(f.as_ref())),
            IrPane::Sweep => {
                let s = self.kind_sweep()?.0.sweep.as_ref()?;
                Some(IrExtent::of(s.ir.t0.0, s.ir.dt.0, s.ir.linear.len()))
            }
        }
    }

    /// The time and value ranges picture `p` shows now, with its IR's extent: the value
    /// range as drawn, fitted over every curve the picture draws.
    fn ir_shown(&self, p: IrPane) -> Option<(IrExtent, Range, Range)> {
        let f = self.ir_frame_of(p)?;
        let modes = self.modes();
        let axes = &modes.ir;
        let others = self.ir_drawn(p);
        Some((
            ac2_scene::ir::extent(&f),
            ac2_scene::ir::time_range(&f, axes),
            ac2_scene::ir::drawn_y_range(
                &f,
                others.iter().map(Cow::as_ref),
                self.modes().ir(p),
                axes,
            ),
        ))
    }

    /// Every IR picture `p` draws: the live one and each stored trace's (the lead among
    /// them, which fits itself).
    fn ir_drawn(&self, p: IrPane) -> Vec<Cow<'_, IrFrame>> {
        if p == IrPane::Sweep {
            return Vec::new();
        }
        let Some(pane) = self.ir_pane() else {
            return Vec::new();
        };
        let live = self
            .pane_meas(pane)
            .filter(|m| !self.meas_hidden(m))
            .and_then(
                |m| match &crate::scenes::frame(self, m.id, Stream::Ir)?.frame.data {
                    FrameData::Ir(f) => Some(Cow::Borrowed(f)),
                    _ => None,
                },
            );
        live.into_iter()
            .chain(
                crate::scenes::stored_irs(self, pane)
                    .into_iter()
                    .filter_map(|(_, f)| f.map(Cow::Owned)),
            )
            .collect()
    }

    /// The axes of the focused pane's IR picture: each pane zooms its own, and the IR keys
    /// and the mouse act on the focused one ([`Self::ir_target`]).
    fn ir_axes_mut(&mut self) -> &mut IrAxes {
        &mut self.modes_mut().ir
    }

    /// The pane whose IR view the live picture is.
    fn ir_pane(&self) -> Option<crate::state::PaneId> {
        if self.layout.focused().shows_ir() {
            Some(self.layout.focus)
        } else {
            self.lead(PaneKind::Transfer)
        }
    }

    fn ir_title(p: IrPane) -> &'static str {
        match p {
            IrPane::Live => "Impulse response",
            IrPane::Sweep => "Sweep impulse response",
        }
    }

    /// Time zoom of picture `p` by `factor` (> 1 in) about `about_ms`.
    fn ir_time_zoom(&mut self, p: IrPane, about_ms: Option<f64>, factor: f64) {
        let Some((e, t, _)) = self.ir_shown(p) else {
            return;
        };
        let about = about_ms.unwrap_or((t.lo + t.hi) / 2.0);
        self.ir_axes_mut().time_ms = Some(e.bounds().zoom(t, about, factor));
    }

    fn ir_time_pan(&mut self, p: IrPane, ms: f64) {
        let Some((e, t, _)) = self.ir_shown(p) else {
            return;
        };
        self.ir_axes_mut().time_ms = Some(e.bounds().pan(t, ms));
    }

    /// The value axis of picture `p` in the shown mode: amplitude (linear) or dB re peak.
    fn ir_value_set(&mut self, p: IrPane, f: impl Fn(Range) -> Range) {
        let Some((_, _, y)) = self.ir_shown(p) else {
            return;
        };
        let mode = self.modes().ir(p);
        let axes = self.ir_axes_mut();
        match mode {
            IrMode::Linear => axes.amplitude = Some(f(y)),
            IrMode::Log | IrMode::Etc => axes.level_db = f(y),
        }
    }

    fn ir_value_zoom(&mut self, p: IrPane, about: Option<f64>, factor: f64) {
        let linear = self.modes().ir(p) == IrMode::Linear;
        self.ir_value_set(p, |y| {
            let a = about.unwrap_or((y.lo + y.hi) / 2.0);
            if linear {
                IR_AMPLITUDE_BOUNDS.zoom(y, a, factor)
            } else {
                level::zoom(y, a, factor)
            }
        });
    }

    fn ir_value_pan(&mut self, p: IrPane, by: f64) {
        let linear = self.modes().ir(p) == IrMode::Linear;
        self.ir_value_set(p, |y| {
            if linear {
                IR_AMPLITUDE_BOUNDS.pan(y, by)
            } else {
                level::pan(y, by)
            }
        });
    }

    /// The cursor of picture `p` at `t_ms`, on the IR's nearest sample.
    fn ir_cursor_at(&mut self, p: IrPane, t_ms: f64) {
        if let Some(t) = self.ir_extent(p).and_then(|e| e.snap(t_ms)) {
            self.ir_axes_mut().cursor_ms = Some(t);
        }
    }

    /// The mouse on pane `pane`'s IR picture: the pane takes the keyboard, as a click on
    /// it does, so its axes are the ones the IR keys then act on too.
    pub(super) fn ir_nav(&mut self, pane: crate::state::PaneId, m: IrNavMsg) {
        self.layout.set_focus(pane);
        let Some(p) = self.ir_target() else {
            return;
        };
        match m {
            IrNavMsg::Zoom { about_ms, factor } => self.ir_time_zoom(p, Some(about_ms), factor),
            IrNavMsg::Pan { ms } => self.ir_time_pan(p, ms),
            IrNavMsg::ValueZoom { about, factor } => self.ir_value_zoom(p, about, factor),
            IrNavMsg::ValuePan { by } => self.ir_value_pan(p, by),
            IrNavMsg::Cursor { t_ms } => self.ir_cursor_at(p, t_ms),
        }
    }

    /// A navigation key ([`is_nav`]) on the focused IR picture `p`.
    pub(super) fn ir_key(&mut self, p: IrPane, c: CommandId) {
        use CommandId as C;
        let Some((e, t, y)) = self.ir_shown(p) else {
            self.warn(format!("{}: no impulse response shown", Self::ir_title(p)));
            return;
        };
        let cursor = self.modes().ir.cursor_ms;
        match c {
            C::ZoomIn | C::ZoomOut => {
                // About the cursor while it is in view, as the frequency axis zooms.
                let about = cursor.filter(|x| *x > t.lo && *x < t.hi);
                let f = if c == C::ZoomIn {
                    ZOOM_FACTOR
                } else {
                    1.0 / ZOOM_FACTOR
                };
                self.ir_time_zoom(p, about, f);
            }
            C::PanLeft => self.ir_time_pan(p, -ac2_scene::view::pan_step(t)),
            C::PanRight => self.ir_time_pan(p, ac2_scene::view::pan_step(t)),
            C::ResetView => self.ir_axes_mut().time_ms = None,
            C::LevelZoomIn => self.ir_value_zoom(p, None, LEVEL_ZOOM_FACTOR),
            C::LevelZoomOut => self.ir_value_zoom(p, None, 1.0 / LEVEL_ZOOM_FACTOR),
            C::LevelPanUp => self.ir_value_pan(p, ac2_scene::view::pan_step(y)),
            C::LevelPanDown => self.ir_value_pan(p, -ac2_scene::view::pan_step(y)),
            C::LevelReset => {
                let axes = self.ir_axes_mut();
                *axes = IrAxes {
                    cursor_ms: axes.cursor_ms,
                    cursor_mark_ms: axes.cursor_mark_ms,
                    ..IrAxes::default()
                };
            }
            C::LevelFit => self.ir_fit(p),
            C::ToggleCursor => {
                let axes = self.ir_axes_mut();
                axes.cursor_ms = match axes.cursor_ms {
                    Some(_) => None,
                    None => Some((t.lo + t.hi) / 2.0),
                };
                if let Some(x) = self.modes().ir.cursor_ms {
                    self.ir_cursor_at(p, x);
                }
            }
            C::CursorLeft | C::CursorRight => {
                let k = if c == C::CursorLeft { -1.0 } else { 1.0 };
                let from = cursor.unwrap_or((t.lo + t.hi) / 2.0);
                let to = (from + k * e.cursor_step(t)).clamp(t.lo, t.hi);
                self.ir_cursor_at(p, to);
            }
            _ => {}
        }
    }

    /// The cursor's jumps between arrivals and its mark on the focused transfer pane's IR
    /// view, as on its magnitude view: the jumps go to the arrivals the view marks
    /// ([`ac2_scene::ir::peaks`]) inside the time shown, standing out by the prominence
    /// setting. An IR has no notches to step to.
    pub(super) fn ir_cursor_command(&mut self, c: CommandId) {
        use CommandId as C;
        use ac2_scene::cursor_jump::Step;
        let p = IrPane::Live;
        let Some((_, t, _)) = self.ir_shown(p) else {
            self.warn(format!("{}: no impulse response shown", Self::ir_title(p)));
            return;
        };
        let step = match c {
            C::NextPeak => Step::Up,
            C::PrevPeak => Step::Down,
            C::CursorMark => {
                let axes = self.ir_axes_mut();
                let at = *axes.cursor_ms.get_or_insert((t.lo + t.hi) / 2.0);
                axes.cursor_mark_ms = Some(at);
                return;
            }
            C::ClearMark => {
                self.ir_axes_mut().cursor_mark_ms = None;
                return;
            }
            _ => return,
        };
        let prominence = self.view.jump_prominence_db;
        let to = self.ir_frame_of(p).and_then(|f| {
            ac2_scene::ir::peaks::jump(
                &f,
                self.modes().ir(p),
                t,
                self.modes().ir.cursor_ms,
                step,
                prominence,
            )
        });
        match to {
            Some(ms) => self.ir_axes_mut().cursor_ms = Some(ms),
            None => self.toast(ac2_scene::ir::peaks::none_text(step, prominence)),
        }
    }

    /// Shift+Home: the whole IR, its value axis framing the curve: the linear view
    /// symmetric about its peak, the log and ETC views from the noise to the peak.
    fn ir_fit(&mut self, p: IrPane) {
        let fit = match self.ir_fit_of(p) {
            IrFit::Framed(fit) => fit,
            IrFit::NoFrame => return,
            IrFit::NoCurve => {
                self.warn(format!("{}: no curve shown to fit", Self::ir_title(p)));
                return;
            }
        };
        self.frame_ir(fit);
        if let Some(r) = fit {
            self.toast(format!(
                "{}: level {} … {} dB",
                Self::ir_title(p),
                format::fixed(r.lo, 0),
                format::fixed(r.hi, 0)
            ));
        }
    }

    /// What Shift+Home frames IR picture `p` to: `None` for the linear view (its amplitude
    /// follows the peak), else the log or ETC curve's level range.
    pub(in crate::state) fn ir_fit_of(&self, p: IrPane) -> IrFit {
        let mode = self.modes().ir(p);
        match mode {
            IrMode::Linear => IrFit::Framed(None),
            IrMode::Log | IrMode::Etc => {
                let Some(f) = self.ir_frame_of(p) else {
                    return IrFit::NoFrame;
                };
                match ac2_scene::ir::ir_values(&f, mode).and_then(level::fit) {
                    Some(r) => IrFit::Framed(Some(r)),
                    None => IrFit::NoCurve,
                }
            }
        }
    }

    /// The focused pane's IR picture shows the whole IR, its value axis on `fit`
    /// ([`Self::ir_fit_of`]).
    pub(in crate::state) fn frame_ir(&mut self, fit: Option<Range>) {
        let axes = self.ir_axes_mut();
        axes.time_ms = None;
        match fit {
            None => axes.amplitude = None,
            Some(r) => axes.level_db = r,
        }
    }
}

/// What a fit of an IR picture frames ([`AppState::ir_fit_of`]).
pub(in crate::state) enum IrFit {
    /// The range to frame (`None`: the linear view's, following the peak).
    Framed(Option<Range>),
    /// No IR to frame yet.
    NoFrame,
    /// An IR without a curve to frame.
    NoCurve,
}
