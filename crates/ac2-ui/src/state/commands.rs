//! Key commands ([`CommandId`]): the app, stimulus, pane, trace and view steps; the rest go
//! on to `commands::meas` and `commands::tf`.

pub(super) mod cursor;
pub(super) mod dialogs;
pub(super) mod keys;
pub(super) mod meas;
pub(super) mod tf;

use super::*;
use ac2_scene::primitives::Colormap;

impl AppState {
    /// Sets the smoothing of what the smoothing keys act on (`step`: +1 coarser / -1 finer
    /// through [`SMOOTHING_STEPS`]; `to`: an explicit setting instead).
    pub(super) fn smooth(
        &mut self,
        step: i32,
        to: Option<Option<SmoothingFraction>>,
        out: &mut Vec<Request>,
    ) {
        let Some(target) = self.smooth_target() else {
            self.warn("this pane shows no transfer or spectrum curve to smooth");
            return;
        };
        let label = target.label();
        match target.kind() {
            Smoothable::Transfer | Smoothable::Spectrum => {}
            Smoothable::Rta => {
                self.toast(format!(
                    "{label}: RTA bands already are fractional-octave; smoothing applies to \
                     spectra and transfer functions"
                ));
                return;
            }
            Smoothable::No => {
                self.warn(format!(
                    "{label}: smoothing applies to transfer and spectrum curves only"
                ));
                return;
            }
        }
        let cur = target.smoothing();
        let kind = target.kind();
        // Every live curve the pane draws reads at one smoothing, so curves compared in it
        // are compared under the same kernel, never a smoothed lead against an unsmoothed
        // guest. A curve hidden (A) is not drawn: it keeps its own, never changed unseen.
        // The lead's own group (its math curves) is drawn unmarked, compared ones marked:
        // both are the pane's.
        let guests: Vec<Measurement> = match &target {
            SmoothTarget::Meas(lead) => {
                let f = self.layout.focus;
                let pane = self.layout.kind(f);
                let shown = self.pane_meas(f);
                self.measurements()
                    .into_iter()
                    .filter(|m| {
                        m.id != lead.id
                            && (self.live_on_pane(pane, m, shown)
                                || self.live_compared_on(pane, m, f))
                    })
                    .filter(|m| SmoothTarget::Meas((*m).clone()).kind() == kind)
                    .cloned()
                    .collect()
            }
            SmoothTarget::Trace(_) => Vec::new(),
        };
        let want = match to {
            Some(f) => f,
            None => {
                let i = SMOOTHING_STEPS
                    .iter()
                    .position(|f| *f == cur.map(|s| s.fraction))
                    .unwrap_or(0) as i32;
                let j = (i + step).clamp(0, SMOOTHING_STEPS.len() as i32 - 1);
                let lead = SMOOTHING_STEPS[i as usize];
                let aligned = guests.iter().all(|m| {
                    SmoothTarget::Meas(m.clone())
                        .smoothing()
                        .map(|s| s.fraction)
                        == lead
                });
                if i == j && aligned {
                    self.toast(format!(
                        "{label}: {} is the {}",
                        target.caption(),
                        if step > 0 { "widest" } else { "finest" }
                    ));
                    return;
                }
                // At the end of the steps the lead stays; the guests come to it.
                SMOOTHING_STEPS[j as usize]
            }
        };
        let new = want.map(|fraction| match target.kind() {
            Smoothable::Spectrum => spectrum_smoothing(fraction),
            // Phase is smoothed with the magnitude unless the curve was set to keep it.
            _ => Smoothing {
                fraction,
                mode: cur.map_or(SmoothingMode::MagnitudePhase, |s| s.mode),
            },
        });
        match target {
            SmoothTarget::Trace(t) => {
                if t.edit.locked {
                    self.warn(format!("{label} is locked"));
                    return;
                }
                let mut t = t.clone();
                t.edit.smoothing = new;
                let what = format!("{label}: {}", SmoothTarget::Trace(t.clone()).caption());
                let (trace, edit) = (t.id, t.edit);
                self.call(out, Command::TraceUpdate { trace, edit }, what);
            }
            SmoothTarget::Meas(lead) => {
                for mut m in std::iter::once(lead).chain(guests) {
                    let was = m.config.clone();
                    let mode = SmoothTarget::Meas(m.clone()).smoothing().map(|s| s.mode);
                    let new = want.map(|fraction| Smoothing {
                        fraction,
                        mode: mode.unwrap_or(SmoothingMode::MagnitudePhase),
                    });
                    match &mut m.config.kind {
                        MeasKind::Transfer { config } => config.smoothing = new,
                        MeasKind::Spectrum { config } => config.smoothing = want,
                        MeasKind::Math { config } => {
                            config.smoothing = match kind {
                                Smoothable::Spectrum => want.map(spectrum_smoothing),
                                _ => new,
                            }
                        }
                        _ => {}
                    }
                    // Already at it (the lead at the end of the steps): nothing to send.
                    if m.config == was {
                        continue;
                    }
                    let name = m.config.name.clone();
                    let what = format!("{name}: {}", SmoothTarget::Meas(m.clone()).caption());
                    let cmd = self.meas_update(m.id, m.config);
                    self.call(out, cmd, what);
                }
            }
        }
    }

    /// Alt+K / Alt+Shift+K: the transfer measurement the delay keys act on, one
    /// resolution coarser / finer. The daemon restarts the measurement on the new grid, so its averages fill
    /// again: the toast says so, the step being one key away from smoothing, which does
    /// not.
    pub(super) fn resolution_step(&mut self, step: i32, out: &mut Vec<Request>) {
        let f = self.layout.focus;
        let Some(mut m) = (self.layout.kind(f) == PaneKind::Transfer)
            .then(|| self.acted_meas())
            .flatten()
            .cloned()
        else {
            self.warn("this pane shows no transfer measurement to set the resolution of");
            return;
        };
        let name = m.config.name.clone();
        let MeasKind::Transfer { config } = &mut m.config.kind else {
            self.warn(format!(
                "{name}: resolution is a transfer measurement's setting"
            ));
            return;
        };
        let all = ac2_proto::model::TransferResolution::ALL;
        let i = all
            .iter()
            .position(|r| *r == config.resolution)
            .unwrap_or(0) as i32;
        let j = (i + step).clamp(0, all.len() as i32 - 1);
        let said = ac2_scene::format::transfer_resolution;
        if i == j {
            self.toast(format!(
                "{name}: {} is the {} resolution",
                said(config.resolution),
                if step > 0 { "finest" } else { "coarsest" }
            ));
            return;
        }
        config.resolution = all[j as usize];
        let what = format!(
            "{name}: resolution {} (averaging starts over)",
            said(config.resolution)
        );
        let cmd = self.meas_update(m.id, m.config);
        self.call(out, cmd, what);
    }

    /// V / Shift+V: the next / previous shown stored trace in the list's order (slotted
    /// or not), with the live measurement as the stop between the last and the first;
    /// `hidden` (Alt) steps through the hidden ones too. It only selects: no pane
    /// moves or changes what it shows (a row chosen in the list brings a screen, a row
    /// dragged gives a pane a curve), so the trace keys may act on a trace no pane draws.
    pub(super) fn cycle_trace(&mut self, d: i32, hidden: bool) {
        let ids: Vec<TraceId> = self
            .trace_list()
            .into_iter()
            .filter(|t| hidden || t.edit.visible)
            .map(|t| t.id)
            .collect();
        if ids.is_empty() {
            let text = if hidden {
                format!("no stored traces (capture one: {})", self.capture_keys())
            } else {
                let show = self
                    .slot_keys(&text::SHOW_SLOT)
                    .map(|k| format!("{k} show a slot"));
                let any = self
                    .keys
                    .label(CommandId::NextAnyTrace, Scope::Global)
                    .map(|k| format!("{k} reaches hidden traces"));
                match [show, any].into_iter().flatten().collect::<Vec<_>>() {
                    v if v.is_empty() => "no shown stored traces".to_owned(),
                    v => format!("no shown stored traces ({})", v.join("; ")),
                }
            };
            self.warn(text);
            return;
        }
        // Position 0 is the live measurement, the k-th trace is k + 1. A selected trace off
        // the cycle (hidden) steps from its place in the whole list.
        let n = ids.len() as i32 + 1;
        let i = self.rig.selected_trace.and_then(|s| {
            if let Some(i) = ids.iter().position(|x| *x == s) {
                return Some(i as i32 + 1);
            }
            let all: Vec<TraceId> = self.trace_list().iter().map(|t| t.id).collect();
            let at = all.iter().position(|x| *x == s)?;
            // The traces of the cycle before it: stepping forward lands on the next one.
            let before = all[..at].iter().filter(|x| ids.contains(x)).count() as i32;
            Some(if d > 0 { before } else { before + 1 })
        });
        match (i.unwrap_or(0) + d).rem_euclid(n) {
            0 => self.select_live(),
            k => {
                self.select_trace(ids[(k - 1) as usize]);
                if let Some(t) = self.selected_trace_meta() {
                    let hidden = if t.edit.visible { "" } else { " (hidden)" };
                    let label = trace_label(t);
                    self.toast(format!("{label}{hidden} selected"));
                }
            }
        }
    }

    /// Shows or hides stored trace `id`.
    pub(super) fn toggle_shown(&mut self, id: TraceId, out: &mut Vec<Request>) {
        let Some(t) = self
            .daemon()
            .and_then(|s| s.traces.iter().find(|t| t.id == id))
        else {
            return;
        };
        let mut edit = t.edit.clone();
        edit.visible = !edit.visible;
        let mut what = format!(
            "{} {}",
            trace_label(t),
            if edit.visible { "shown" } else { "hidden" }
        );
        // A pane draws one group: a trace shown outside it says where it is.
        let shown = TraceMeta {
            edit: edit.clone(),
            ..t.clone()
        };
        let pane = [PaneKind::Transfer, PaneKind::Spectrum]
            .into_iter()
            .find(|k| drawn_in(&shown, *k));
        if edit.visible
            && let Some(kind) = pane
            && !self.on_pane(kind, &shown, self.kind_meas(kind))
            && !self
                .lead(kind)
                .is_some_and(|p| self.trace_compared_on(kind, &shown, p))
        {
            let ms = self.measurements();
            what.push_str(&match ac2_scene::meas_list::group_of(&shown, &ms) {
                TraceOwner::Meas { meas } => format!(
                    " · on the {} pane with {}",
                    kind.what(),
                    self.meas(meas)
                        .map_or("its measurement", |m| &m.config.name)
                ),
                TraceOwner::Imported => {
                    " · under Imported: Move to measurement… to see it".to_owned()
                }
            });
        }
        self.call(out, Command::TraceUpdate { trace: id, edit }, what);
    }

    /// The selected stored trace when the focused pane draws it and it is a transfer curve,
    /// where the trace keys (U, `,` `.`, E) act on it; `Ok(None)`: they act on the live
    /// measurement. A locked trace is refused here, saying so.
    pub(super) fn transfer_trace_for_edit(&mut self) -> Result<Option<TraceMeta>, ()> {
        let Some(t) = self.focused_trace().cloned() else {
            return Ok(None);
        };
        if !matches!(
            t.kind,
            TraceKind::Transfer | TraceKind::Target | TraceKind::Sweep
        ) {
            return Ok(None);
        }
        if t.edit.locked {
            self.warn(format!("{} is locked", trace_label(&t)));
            return Err(());
        }
        Ok(Some(t))
    }

    pub(super) fn select_live(&mut self) {
        self.set_selected_trace(None);
        self.show_selected_row();
        self.toast("keys act on the live measurement");
    }

    /// Steps the selected measurement's colour family (`meas.colour`) to the next one no
    /// other measurement has.
    pub(super) fn step_colour(&mut self, forward: bool, out: &mut Vec<Request>) {
        let Some(m) = self.selected_meas().cloned() else {
            self.warn(self.select_meas_first());
            return;
        };
        if matches!(m.config.kind, MeasKind::Math { .. }) {
            self.warn(format!(
                "{} is a math trace: it takes its measurement's colours",
                m.config.name
            ));
            return;
        }
        let Some(colour) = ac2_scene::families::step_colour(&self.measurements(), m.id, forward)
        else {
            self.warn("every other colour is another measurement's");
            return;
        };
        self.set_colour(m.id, colour, out);
    }

    /// Measurement `id` drawn in `colour` from now on.
    pub(super) fn set_colour(
        &mut self,
        id: MeasId,
        colour: ac2_proto::model::ColourFamily,
        out: &mut Vec<Request>,
    ) {
        let Some(name) = self.meas(id).map(|m| m.config.name.clone()) else {
            return;
        };
        self.call(
            out,
            Command::MeasColour {
                meas: id,
                colour: Some(colour),
            },
            format!("{name}: {}", ac2_scene::format::colour_family(colour)),
        );
    }

    pub(super) fn call(&mut self, out: &mut Vec<Request>, cmd: Command, what: String) {
        out.push(Request::Call { cmd, what });
    }

    pub(super) fn command(&mut self, c: CommandId, keymap: &Keymap, out: &mut Vec<Request>) {
        use CommandId as C;
        self.history.ran_command.get_or_insert(c);
        if needs_stream(c) && self.sessions_first(out) {
            return;
        }
        // A key whose effect a naked pane does not draw would change it unseen.
        if self.naked_stage() && !crate::keys::naked::acts_on_naked(c) {
            return;
        }
        match c {
            C::Undo => self.undo(out),
            C::Redo => self.redo(out),
            C::Help => {
                self.overlay = if self.overlay == Overlay::Help {
                    Overlay::None
                } else {
                    self.help_scroll = 0.0;
                    Overlay::Help
                };
            }
            C::Notifications => {
                self.overlay = if self.overlay == Overlay::Notifications {
                    Overlay::None
                } else {
                    self.help_scroll = 0.0;
                    Overlay::Notifications
                };
            }
            C::Palette => {
                self.overlay = if matches!(self.overlay, Overlay::Palette(_)) {
                    Overlay::None
                } else {
                    Overlay::Palette(Palette::default())
                };
            }
            C::Quit => self.request_quit(),
            C::Fullscreen => self.cycle_fullscreen(),
            C::PanesOnly => self.show_panes_only(),
            C::KeyHints => {
                self.prefs.key_hints = !self.prefs.key_hints;
                self.prefs_dirty = true;
                // Off, the line is gone: say how it comes back.
                if !self.prefs.key_hints {
                    let key = keymap
                        .first_chord(CommandId::KeyHints, Scope::Global)
                        .map_or_else(|| "the palette".to_owned(), |c| c.label());
                    self.toast(format!("key hints off · {key} shows them again"));
                }
            }

            C::WarningToasts => self.toggle_warning_toasts(),
            C::FoldInputs => self.toggle_inputs_fold(),

            // The stage view shows the pane alone, never the generator Space and Enter act
            // on: arming or firing one there would start a signal unseen. Stopping is safe
            // unseen, so Space still stops the one it stops elsewhere; Esc and Shift+Esc
            // still stop every generator.
            C::StimulusArm if self.stage_view() => self.space_stop_only(out),
            C::StimulusFire if self.stage_view() => {}
            C::StimulusArm => self.space_key(keymap, out),
            C::StimulusFire => self.enter_key(out),
            C::StimulusStop | C::StopAnywhere => self.stop_stimulus_here(out),
            // The stage view draws no bar: a level step there would change what plays with
            // the level nowhere on screen, and nothing opens a field or menu of the bar.
            C::LevelUp
            | C::LevelDown
            | C::LevelUpCoarse
            | C::LevelDownCoarse
            | C::StimulusLevel
            | C::StimulusSignal
            | C::StimulusOutputs
            | C::SineLock
                if self.stage_view() => {}
            C::LevelUp => self.step_level_unlocked(1.0, out),
            C::LevelDown => self.step_level_unlocked(-1.0, out),
            C::LevelUpCoarse => self.step_level_unlocked(3.0, out),
            C::LevelDownCoarse => self.step_level_unlocked(-3.0, out),
            C::StimulusLevel => self.bar_type(ac2_scene::stim_bar::BarField::Level),
            C::StimulusSignal => self.bar_menu(ac2_scene::stim_bar::BarMenu::Signal),
            C::StimulusOutputs => self.bar_menu(ac2_scene::stim_bar::BarMenu::Outputs),
            C::SineLock => self.toggle_sine_lock(out),
            C::Settings => {
                let page = self.settings_page_last;
                self.open_settings(page, out);
            }
            C::Rigs => self.open_rig_menu(),
            C::ConnectRig => self.want_connect_dialog = true,
            C::AddRemoteInput => {
                self.open_settings(Page::AudioIo, out);
                if let Overlay::Settings(s) = &mut self.overlay {
                    s.focus_want = None;
                    s.focus_stream_row(Row::AddRemote);
                }
                self.open_remote_pick(out);
            }
            C::BetweenRigs => self.open_settings(Page::Connection, out),

            C::FocusPane1 => self.focus_nth(1),
            C::FocusPane2 => self.focus_nth(2),
            C::FocusPane3 => self.focus_nth(3),
            C::FocusPane4 => self.focus_nth(4),
            C::FocusPane5 => self.focus_nth(5),
            C::FocusPane6 => self.focus_nth(6),
            C::FocusPane7 => self.focus_nth(7),
            C::FocusPane8 => self.focus_nth(8),
            C::FocusPane9 => self.focus_nth(9),
            C::SplitPane => self.split_pane(),
            C::ClosePane => self.close_pane(),
            C::TurnSplit => self.turn_split(),
            C::TransferStack => self.transfer_stack(),
            C::GrowPane => self.resize_pane(true),
            C::ShrinkPane => self.resize_pane(false),
            C::SweepNew => self.open_sweep_dialog(keymap, out),
            C::DistortionUnit => self.toggle_distortion_unit(self.layout.focus),
            C::DynamicsLevelDown => self.dynamics_step(-1, 0),
            C::DynamicsLevelUp => self.dynamics_step(1, 0),
            C::DynamicsShorter => self.dynamics_step(0, -1),
            C::DynamicsLonger => self.dynamics_step(0, 1),
            C::DynamicsMetricNext => self.dynamics_metric(true),
            C::DynamicsMetricPrev => self.dynamics_metric(false),
            C::DynamicsCycleA => self.dynamics_cycle(false),
            C::DynamicsCycleB => self.dynamics_cycle(true),
            C::DynamicsThd => self.dynamics_toggle_thd(),
            C::DynamicsAllLevels => self.dynamics_toggle_all_levels(),
            // A level-steps run is drawn as curves or as its table: G toggles, either way.
            C::NextView | C::PrevView if self.steps_focused() => self.steps_look_toggle(),
            C::NextView => self.step_view(true),
            C::PrevView => self.step_view(false),
            C::SweepIr => {
                let m = self.modes_mut();
                m.sweep = match m.sweep {
                    SweepMode::Ir(_) => SweepMode::Response,
                    _ => SweepMode::Ir(IrMode::Linear),
                };
            }
            C::ReferenceHarmonics => {
                let title = self.layout.focused().title();
                let m = self.modes_mut();
                m.sweep_reference = !m.sweep_reference;
                let shown = m.sweep_reference;
                self.toast(format!(
                    "{title}: {}",
                    ac2_scene::distortion::reference_toast(shown)
                ));
            }
            C::MaximisePane => self.cycle_layout(),
            C::NextInTree => {
                self.rig.input_pick = None;
                self.cycle_tree_row(1, out);
            }
            C::PrevInTree => {
                self.rig.input_pick = None;
                self.cycle_tree_row(-1, out);
            }
            C::LevelsReset => match self.reset_target() {
                Some(channels) => self.levels_reset(channels, out),
                None => self.warn("pick an Inputs row or focus a Programme pane to reset its max"),
            },
            C::LevelsResetAll => self.levels_reset(Vec::new(), out),
            C::Walks => self.open_walks(),
            C::WalkCapture => self.walk_capture(keymap, out),
            C::WalkNext => self.walk_step(1, out),
            C::WalkPrev => self.walk_step(-1, out),
            C::WalkRedo => self.walk_redo(out),
            C::WalkSkip => self.walk_skip(out),
            C::WalkSwap => self.walk_swap(out),
            C::SimRun => self.sim_run(out),
            C::SimFit => self.sim_fit(out),
            C::SimMap => self.sim_map(out),
            C::SimCancel => self.sim_cancel(out),
            // The sweep pane draws one run at a time: V steps through the runs, never onto a
            // curve the pane cannot draw.
            C::NextTrace if self.steps_focused() => self.cycle_steps(1),
            C::PrevTrace if self.steps_focused() => self.cycle_steps(-1),
            C::NextTrace if self.layout.focus_kind() == PaneKind::Distortion => {
                self.cycle_sweep(1);
            }
            C::PrevTrace if self.layout.focus_kind() == PaneKind::Distortion => {
                self.cycle_sweep(-1);
            }
            C::NextTrace => self.cycle_trace(1, false),
            C::PrevTrace => self.cycle_trace(-1, false),
            C::NextAnyTrace => self.cycle_trace(1, true),
            C::PrevAnyTrace => self.cycle_trace(-1, true),
            C::ToggleSelected => self.toggle_selected(keymap, out),
            C::TraceSlot => match self.selected_trace_meta().cloned() {
                Some(t) => {
                    let text = t.edit.slot.map(|n| n.to_string()).unwrap_or_default();
                    self.prompt(PromptKind::TraceSlot(t.id), text);
                }
                None => self.warn(self.select_trace_first()),
            },
            C::TraceExport => match self.selected_trace_meta().map(|t| t.id) {
                Some(id) => {
                    // The folder of the last export (else the home directory), ready for a
                    // file name.
                    let text = self
                        .export_dir
                        .as_ref()
                        .map(|d| {
                            let mut s = d.display().to_string();
                            if !s.ends_with(std::path::MAIN_SEPARATOR) {
                                s.push(std::path::MAIN_SEPARATOR);
                            }
                            s
                        })
                        .unwrap_or_default();
                    self.prompt(PromptKind::TraceExport(id), text);
                }
                None => self.warn(self.select_trace_first()),
            },
            C::ExportPanePng => self.ask_pane_export(),
            C::TraceRename => match self.selected_trace_meta().cloned() {
                Some(t) => self.edit_trace(&t),
                None => self.warn(self.select_trace_first()),
            },
            // The row selected last, as for Delete: a trace is renamed, else the measurement
            // is edited.
            C::EditSelected => {
                let c = if self.keys_on_trace() {
                    C::TraceRename
                } else {
                    C::EditMeas
                };
                self.command(c, keymap, out);
            }
            C::SelectLive => self.select_live(),
            C::DeleteSelected => self.ask_delete(),
            C::SmoothCoarser => self.smooth(1, None, out),
            C::SmoothFiner => self.smooth(-1, None, out),
            C::ResolutionCoarser => self.resolution_step(-1, out),
            C::ResolutionFiner => self.resolution_step(1, out),
            C::SmoothOff => self.smooth(0, Some(None), out),
            C::Smooth48 => self.smooth(0, Some(Some(SmoothingFraction::FortyEighth)), out),
            C::Smooth24 => self.smooth(0, Some(Some(SmoothingFraction::TwentyFourth)), out),
            C::Smooth12 => self.smooth(0, Some(Some(SmoothingFraction::Twelfth)), out),
            C::Smooth6 => self.smooth(0, Some(Some(SmoothingFraction::Sixth)), out),
            C::Smooth3 => self.smooth(0, Some(Some(SmoothingFraction::Third)), out),
            C::CycleTheme => {
                self.theme = match self.theme {
                    ThemeName::Dark => ThemeName::Light,
                    ThemeName::Light => ThemeName::HighContrast,
                    ThemeName::HighContrast => ThemeName::Dark,
                };
                self.prefs.theme = Some(self.theme);
                self.prefs_dirty = true;
            }
            C::SpectrographColours => self.spectrograph_colours(Err(1), out),
            C::SpectrographViridis => self.spectrograph_colours(Ok(Colormap::Viridis), out),
            C::SpectrographMagma => self.spectrograph_colours(Ok(Colormap::Magma), out),
            C::SpectrographInferno => self.spectrograph_colours(Ok(Colormap::Inferno), out),
            C::SpectrographCividis => self.spectrograph_colours(Ok(Colormap::Cividis), out),
            C::SpectrographGrey => self.spectrograph_colours(Ok(Colormap::Grey), out),
            C::SpectrographIce => self.spectrograph_colours(Ok(Colormap::Ice), out),
            C::PlotChrome => {
                let title = self.layout.focused().title();
                let kind = self.layout.focus_kind();
                let c = &mut self.modes_mut().chrome;
                *c = c.next();
                let name = match kind {
                    PaneKind::Spl => c.spl_name(),
                    PaneKind::Programme => c.programme_name(),
                    _ => c.name(),
                };
                self.toast(format!("{title}: {name}"));
            }
            // A Leq history strip on the focused pane walks its log with the same keys.
            c if leq::strip::is_strip_nav(c) && self.leq_strip_target().is_some() => {
                if let Some(p) = self.leq_strip_target() {
                    self.leq_strip_key(p, c, out);
                }
            }
            // The 3D spectrograph moves its camera with the frequency axis's keys.
            c if cam3d::is_nav(c) && self.cam3d_target().is_some() => {
                if let Some(p) = self.cam3d_target() {
                    self.cam3d_key(p, c);
                }
            }
            // Tilt means something only in the 3D view; its scope alone binds it.
            C::TiltUp | C::TiltDown => {}
            // The spike count steps from the 3D view, where its keys are bound; the setting
            // row steps it from anywhere.
            C::MoreSpikes | C::FewerSpikes => {
                if self.cam3d_target().is_some() {
                    self.step_spike_count(if c == C::MoreSpikes { -1 } else { 1 });
                }
            }
            // An IR picture navigates its time and value axes with the same keys.
            c if ir_nav::is_nav(c) && self.ir_target().is_some() => {
                if let Some(p) = self.ir_target() {
                    self.ir_key(p, c);
                }
            }
            C::ZoomIn | C::ZoomOut => {
                let t = self.nav.target;
                let about = self
                    .view
                    .cursor_hz
                    .filter(|h| *h > t.lo && *h < t.hi)
                    .unwrap_or((t.lo * t.hi).sqrt());
                let f = if c == C::ZoomIn {
                    ZOOM_FACTOR
                } else {
                    1.0 / ZOOM_FACTOR
                };
                self.nav.set_target(t.zoom(about, f));
            }
            C::PanLeft | C::PanRight => {
                let d = if c == C::PanLeft {
                    -PAN_OCTAVES
                } else {
                    PAN_OCTAVES
                };
                let t = self.nav.target.pan(d);
                self.nav.set_target(t);
            }
            C::ResetView => self.nav.set_target(self.freq_home()),
            C::LevelZoomIn
            | C::LevelZoomOut
            | C::LevelPanUp
            | C::LevelPanDown
            | C::LevelFit
            | C::LevelReset => {
                // Fit and reset frame the whole picture: frequency back to its home range
                // too, as Home alone does.
                if matches!(c, C::LevelFit | C::LevelReset) {
                    self.nav.set_target(self.freq_home());
                }
                self.level_key(c)
            }
            C::Compare => self.open_compare(keymap),
            C::ClearCompare => self.clear_compare(out),
            // A level-steps pane's cursor is on a level, not a frequency: its own.
            C::ToggleCursor | C::CursorLeft | C::CursorRight if self.steps_focused() => {
                self.steps_cursor(c);
            }
            C::ToggleCursor => {
                let t = self.nav.target;
                self.view.cursor_hz = match self.view.cursor_hz {
                    Some(_) => None,
                    None => Some((t.lo * t.hi).sqrt()),
                };
                // The mark is read against the cursor: off, the cursor takes it along.
                if self.view.cursor_hz.is_none() {
                    self.view.cursor_mark_hz = None;
                }
                // Off takes the spectrograph's time with it; on starts on frequency alone.
                self.view.spectrum.spectrograph.cursor_at_s = None;
            }
            C::CursorLeft | C::CursorRight => {
                let t = self.nav.target;
                let k = if c == C::CursorLeft { -1.0 } else { 1.0 };
                let hz = self.view.cursor_hz.unwrap_or((t.lo * t.hi).sqrt());
                let hz = (hz * 2f64.powf(k / 12.0)).clamp(t.lo, t.hi);
                self.view.cursor_hz = Some(hz);
            }
            C::Slot1
            | C::Slot2
            | C::Slot3
            | C::Slot4
            | C::Slot5
            | C::Slot6
            | C::Slot7
            | C::Slot8
            | C::Slot9 => self.capture_slot(slot_of(c), out),
            C::ShowSlot1
            | C::ShowSlot2
            | C::ShowSlot3
            | C::ShowSlot4
            | C::ShowSlot5
            | C::ShowSlot6
            | C::ShowSlot7
            | C::ShowSlot8
            | C::ShowSlot9 => self.show_slot(slot_of(c), out),
            c @ (C::ImportTrace
            | C::Sessions
            | C::SessionNew
            | C::SessionSave
            | C::SessionSaveAs
            | C::SessionLoad
            | C::SessionExport
            | C::Reconnect
            | C::OpenStream
            | C::Record
            | C::ReplayRecording
            | C::CloseStream
            | C::NewMeasurement
            | C::NewTransfer
            | C::NewSpectrum
            | C::NewRta
            | C::NewSpl
            | C::NewMath
            | C::NewAlignment
            | C::NextColour
            | C::PrevColour
            | C::EditMeas
            | C::HideGroup
            | C::MoveTrace
            | C::ToggleGroup
            | C::InputMics
            | C::TraceMicCurve
            | C::CalDelete
            | C::InputSetup
            | C::Calibrations
            | C::MicCurveInput
            | C::FinderAuto
            | C::FinderFull
            | C::FinderMid
            | C::FinderSub
            | C::FinderCustom
            | C::FinderObservation
            | C::MicCurve
            | C::ResetAverage
            | C::StartStop) => self.command_meas(c, keymap, out),
            c @ (C::InsertDelay
            | C::InsertStrongest
            | C::TypeDelay
            | C::DelayDown
            | C::DelayUp
            | C::DelayDownFine
            | C::DelayUpFine
            | C::TrackDelay
            | C::Invert
            | C::Offset
            | C::OffsetUp
            | C::OffsetDown
            | C::OffsetUpCoarse
            | C::OffsetDownCoarse
            | C::OffsetClear
            | C::NudgeEarlier
            | C::NudgeLater
            | C::PhaseReference
            | C::EqEditor
            | C::Target
            | C::TargetFile
            | C::TargetFlat
            | C::TargetTilt
            | C::TargetLoudness
            | C::Average
            | C::AverageComplex
            | C::AverageCoherence
            | C::CoherenceMask
            | C::CoherencePlacement
            | C::LegendTopLeft
            | C::LegendTopRight
            | C::LegendBottomLeft
            | C::LegendBottomRight
            | C::LegendHide
            | C::PhaseView
            | C::SpectrumStyle
            | C::Peaks
            | C::MinMax
            | C::SpectrographSpan
            | C::SplShowMeter
            | C::SplShowLeq
            | C::SplShowMeterLeq
            | C::SplShowBands
            | C::SplLeqStyle
            | C::SplLeqHistory
            | C::SplNewLog
            | C::SplLogExport
            | C::SplLogExportPrevious
            | C::SplTimeWeighting
            | C::SplWeighting
            | C::SplFast
            | C::SplSlow
            | C::SplImpulse
            | C::SplA
            | C::SplC
            | C::SplZ
            | C::LeqWindows) => self.command_tf(c, out),
            c @ (C::NextPeak
            | C::PrevPeak
            | C::NextNotch
            | C::PrevNotch
            | C::CursorMark
            | C::ClearMark) => self.command_cursor(c),
        }
    }
}

/// Commands that make a measurement on the audio I/O: with none open they lead to the
/// Sessions dialog rather than a form or chooser that could only refuse.
fn needs_stream(c: CommandId) -> bool {
    use CommandId as C;
    matches!(
        c,
        C::NewMeasurement
            | C::NewTransfer
            | C::NewSpectrum
            | C::NewRta
            | C::NewSpl
            | C::SweepNew
            | C::Walks
    )
}
