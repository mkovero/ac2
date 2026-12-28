//! The reducer's side of Settings › Display: its keys, what ←/→ change on each line, and
//! the toggles its palette commands share with the page.

use ac2_scene::sim_rows::{SimRow, SimSetup};
use ac2_scene::view::{CoherencePlacement, DistortionUnit, LeqStyle};
use eframe::egui::Key;

use super::{AppState, Overlay, PaneId, PaneKind};
use crate::keys::Chord;
use crate::settings::{DisplayRow, step_hold, step_theme};

impl AppState {
    pub(super) fn display_key(&mut self, chord: Chord, swallow: Option<char>) {
        let Overlay::Settings(s) = &mut self.overlay else {
            return;
        };
        let row = s.display;
        let sim = s.sim.focus;
        match chord.key {
            Key::ArrowUp => s.display_move(-1),
            Key::Tab if chord.shift => s.display_move(-1),
            Key::ArrowDown | Key::Tab => s.display_move(1),
            key if sim.is_some_and(|r| r.typed()) => match key {
                Key::Enter => self.sim_row_enter(),
                _ => self.swallow_text = swallow,
            },
            Key::ArrowLeft | Key::ArrowRight | Key::Space | Key::Enter if sim.is_some() => {
                if let Some(row) = sim {
                    self.sim_row_step(row, if chord.key == Key::ArrowLeft { -1 } else { 1 });
                }
            }
            Key::ArrowLeft => self.display_change(row, -1),
            Key::ArrowRight | Key::Space => self.display_change(row, 1),
            Key::Enter => self.display_change(row, 0),
            _ => {}
        }
    }

    /// ‹/› (`d`) on a simulation row; `0` only focuses it.
    pub(super) fn sim_row_step(&mut self, row: SimRow, d: i32) {
        if let Overlay::Settings(s) = &mut self.overlay {
            s.focus_sim(row);
        }
        let mut setup = self.prefs.simulation;
        setup.step(row, d);
        self.set_simulation(setup);
    }

    /// Enter on a typed simulation row.
    fn sim_row_enter(&mut self) {
        let now = self.prefs.simulation;
        if let Overlay::Settings(s) = &mut self.overlay
            && let Some(setup) = s.sim.enter(now)
        {
            self.set_simulation(setup);
        }
    }

    fn set_simulation(&mut self, setup: SimSetup) {
        if self.prefs.simulation != setup {
            self.prefs.simulation = setup;
            self.prefs_dirty = true;
        }
    }

    /// ←/→ (`d`) or Enter (`0`) on a line of the Display page: changes it at once.
    pub(super) fn display_change(&mut self, row: DisplayRow, d: i32) {
        if let Overlay::Settings(s) = &mut self.overlay {
            s.focus_display(row);
        }
        match row {
            DisplayRow::Theme if d != 0 => {
                self.theme = step_theme(self.theme, d);
                self.prefs.theme = Some(self.theme);
                self.prefs_dirty = true;
            }
            DisplayRow::KeyHints if d != 0 => {
                self.prefs.key_hints = !self.prefs.key_hints;
                self.prefs_dirty = true;
            }
            DisplayRow::WarningToasts if d != 0 => self.toggle_warning_toasts(),
            DisplayRow::SplHold if d != 0 => {
                self.prefs.spl_hold_ms = step_hold(self.prefs.spl_hold_ms, d);
                self.prefs_dirty = true;
            }
            DisplayRow::EmberDecay if d != 0 => {
                self.prefs.ember_decay_s =
                    crate::settings::step_ember_decay(self.prefs.ember_decay_s, d);
                self.prefs_dirty = true;
            }
            DisplayRow::EmberGlow if d != 0 => {
                self.prefs.ember_glow = crate::settings::step_ember_glow(self.prefs.ember_glow, d);
                self.prefs_dirty = true;
            }
            // The G keys of the pane of that kind worked in last, so the spectrograph's
            // history comes and goes as it does there; the focus stays where it was.
            DisplayRow::SpectrumView | DisplayRow::SweepView if d != 0 => {
                let kind = if row == DisplayRow::SpectrumView {
                    PaneKind::Spectrum
                } else {
                    PaneKind::Distortion
                };
                let Some(pane) = self.settings_pane(kind) else {
                    return;
                };
                let focus = self.layout.focus;
                self.layout.set_focus(pane);
                self.step_view(d > 0);
                self.layout.set_focus(focus);
            }
            // The palette's commands without focusing a pane: the page stays in front. A
            // pane's own setting is the one of the pane of its kind the keys mean.
            DisplayRow::LeqStyle | DisplayRow::LeqHistory if d != 0 => {
                if let Some(pane) = self.settings_pane(PaneKind::Spl) {
                    self.toggle_leq_layout(pane, row == DisplayRow::LeqHistory);
                }
            }
            DisplayRow::LeqBars if d != 0 => self.toggle_bar_ease(),
            DisplayRow::LeqScale if d != 0 => self.toggle_shared_scale(),
            DisplayRow::LevelFollow if d != 0 => self.toggle_level_follow(),
            DisplayRow::SpectrumGlide if d != 0 => self.toggle_spec_ease(),
            DisplayRow::Quality3d if d != 0 => self.step_quality_3d(d),
            DisplayRow::SpikeCount3d if d != 0 => self.step_spike_count(d.signum()),
            DisplayRow::InvertDrag3d if d != 0 => self.toggle_invert_drag_3d(),
            DisplayRow::DistortionUnit if d != 0 => {
                if let Some(pane) = self.settings_pane(PaneKind::Distortion) {
                    self.toggle_distortion_unit(pane);
                }
            }
            DisplayRow::Coherence if d != 0 => {
                if let Some(pane) = self.settings_pane(PaneKind::Transfer) {
                    self.toggle_coherence_placement(pane);
                }
            }
            DisplayRow::ResolutionMarker if d != 0 => self.toggle_resolution_marker(),
            DisplayRow::RangeBand if d != 0 => self.toggle_range_band(),
            DisplayRow::SimHints if d != 0 => self.toggle_sim_hints(),
            DisplayRow::PlateBackground if d != 0 => self.toggle_plate_background(),
            DisplayRow::CursorJump if d != 0 => {
                let db = ac2_scene::cursor_jump::step_prominence(self.view.jump_prominence_db, d);
                self.view.jump_prominence_db = db;
                self.prefs.jump_prominence_db = db;
                self.prefs_dirty = true;
            }
            DisplayRow::Advice
            | DisplayRow::AdviceRefHeadroom
            | DisplayRow::AdviceLowCoherence
            | DisplayRow::AdviceLowLevel
                if d != 0 =>
            {
                self.step_advice(row, d);
            }
            DisplayRow::LevelAxes if d == 0 => {
                self.level_axes.pane_levels.clear();
                self.level_axes.level_set.clear();
                self.hold_all_levels();
                // Every pane of the app, as the level overrides above: the views are this
                // app's (kept in ui.toml), a pane of another rig included; those of the shown
                // rig also reach its measurement's layout, as any IR axis change does.
                for v in self.layout.views.values_mut() {
                    v.modes.ir.level_db = ac2_scene::view::IrAxes::DEFAULT_LEVEL_DB;
                }
                self.toast("every pane's level axis is back at its default");
            }
            _ => {}
        }
    }
}

impl AppState {
    /// The Display setting and its palette command. Its own toast is information, so it
    /// shows either way.
    pub(super) fn toggle_warning_toasts(&mut self) {
        self.prefs.warning_toasts = !self.prefs.warning_toasts;
        self.prefs_dirty = true;
        self.toast(format!(
            "warning toasts {}",
            crate::settings::warning_toasts_text(self.prefs.warning_toasts)
        ));
    }

    /// The Display page's spectrum glide line; remembered in the prefs.
    pub(super) fn toggle_spec_ease(&mut self) {
        self.prefs.spec_ease = !self.prefs.spec_ease;
        self.prefs_dirty = true;
        self.toast(format!(
            "Spectrum {}",
            crate::settings::spec_ease_text(self.prefs.spec_ease)
        ));
    }

    /// The Display page's Leq bars line; remembered in the prefs.
    pub(super) fn toggle_bar_ease(&mut self) {
        self.prefs.bar_ease = !self.prefs.bar_ease;
        self.prefs_dirty = true;
        self.toast(format!(
            "Leq bars {}",
            crate::settings::bar_ease_text(self.prefs.bar_ease)
        ));
    }

    /// The Display page's shared scale line; remembered in the prefs.
    pub(super) fn toggle_shared_scale(&mut self) {
        self.prefs.shared_scale = !self.prefs.shared_scale;
        self.prefs_dirty = true;
        self.toast(format!(
            "Shared scale: {}",
            crate::settings::shared_scale_text(self.prefs.shared_scale)
        ));
    }

    /// The Display page's level follow line; remembered in the prefs.
    pub(super) fn toggle_level_follow(&mut self) {
        self.prefs.level_follow = !self.prefs.level_follow;
        self.prefs_dirty = true;
        self.toast(format!(
            "Level axis follows {}",
            crate::settings::level_follow_text(self.prefs.level_follow)
        ));
    }

    /// The Display page's 3D vertical drag line; remembered in the prefs.
    pub(super) fn toggle_invert_drag_3d(&mut self) {
        self.prefs.invert_drag_3d = !self.prefs.invert_drag_3d;
        self.prefs_dirty = true;
        self.toast(format!(
            "Invert vertical drag {}",
            crate::settings::invert_drag_3d_text(self.prefs.invert_drag_3d)
        ));
    }

    /// The Display page's Resolution marker line; remembered in the prefs.
    pub(super) fn toggle_resolution_marker(&mut self) {
        self.view.unresolved = !self.view.unresolved;
        self.prefs.resolution_marker = self.view.unresolved;
        self.prefs_dirty = true;
        self.toast(format!(
            "resolution marker {}",
            crate::settings::resolution_marker_text(self.view.unresolved)
        ));
    }

    /// The Display page's Range across positions line; remembered in the prefs.
    pub(super) fn toggle_range_band(&mut self) {
        self.view.range_band = !self.view.range_band;
        self.prefs.range_band = self.view.range_band;
        self.prefs_dirty = true;
        self.toast(format!(
            "range across positions {}",
            crate::settings::range_band_text(self.view.range_band)
        ));
    }

    /// The Display page's Plate background line, for every plate of every pane; remembered
    /// in the prefs.
    /// The Display page's 3D quality: auto → full → lite → bare; remembered in the prefs.
    /// On a GPU without the 3D view the setting stays as it is: it says so instead.
    pub(super) fn step_quality_3d(&mut self, d: i32) {
        if !self.three_d() {
            self.warn(format!(
                "3D quality: {}",
                crate::settings::QUALITY_3D_UNAVAILABLE
            ));
            return;
        }
        self.prefs.quality_3d = self.prefs.quality_3d.step(d.signum());
        self.prefs_dirty = true;
        self.toast(format!(
            "3D quality {}",
            crate::settings::quality_3d_text(self.prefs.quality_3d, self.auto_tier)
        ));
    }

    /// The 3D spike count `d` steps lower (negative: higher), held at the ends;
    /// remembered in the prefs. The skylines rebuild on their next frame.
    pub(super) fn step_spike_count(&mut self, d: i32) {
        let next = self.prefs.spike_count.step(d);
        if next != self.prefs.spike_count {
            self.prefs.spike_count = next;
            self.prefs_dirty = true;
        }
        let tier = self.prefs.quality_3d.tier(self.auto_tier).map(|t| t.0);
        self.toast(format!(
            "3D spike count: {}",
            crate::settings::spike_count_text(next, tier, self.spike_at())
        ));
    }

    pub(super) fn toggle_plate_background(&mut self) {
        self.prefs.plate_background = self.prefs.plate_background.toggled();
        self.prefs_dirty = true;
        self.toast(format!(
            "plate background {}",
            crate::settings::plate_background_text(self.prefs.plate_background)
        ));
    }

    /// The Display page's headroom advice lines; remembered in the prefs. A new threshold
    /// starts every measurement's advice afresh: what was shown was judged on the old one.
    pub(super) fn step_advice(&mut self, row: DisplayRow, d: i32) {
        use ac2_scene::advice::{
            LOW_COHERENCE, LOW_LEVEL_DBFS, REF_HEADROOM_DB, low_coherence_text, low_level_text,
            on_text, ref_headroom_text, step_choice,
        };
        let a = &mut self.prefs.advice;
        let said = match row {
            DisplayRow::Advice => {
                a.on = !a.on;
                format!("headroom advice {}", on_text(a.on))
            }
            DisplayRow::AdviceRefHeadroom => {
                a.ref_headroom_db = step_choice(&REF_HEADROOM_DB, a.ref_headroom_db, d);
                format!(
                    "advise lowering at {}",
                    ref_headroom_text(a.ref_headroom_db)
                )
            }
            DisplayRow::AdviceLowCoherence => {
                a.low_coherence = step_choice(&LOW_COHERENCE, a.low_coherence, d);
                format!("advise raising at {}", low_coherence_text(a.low_coherence))
            }
            DisplayRow::AdviceLowLevel => {
                a.low_level_dbfs = step_choice(&LOW_LEVEL_DBFS, a.low_level_dbfs, d);
                format!(
                    "advise raising with the {}",
                    low_level_text(a.low_level_dbfs)
                )
            }
            _ => return,
        };
        self.rig.folded.advice.clear();
        self.prefs_dirty = true;
        self.toast(said);
    }

    /// The pane of `kind` a Display row acts on: the one the keys mean (focused or last
    /// focused); none, with a warning saying how to get one.
    fn settings_pane(&mut self, kind: PaneKind) -> Option<PaneId> {
        let pane = self.lead(kind);
        if pane.is_none() {
            self.warn(format!(
                "no {} pane: a {} measurement selected in the list shows one in the focused pane",
                kind.title(),
                kind.what()
            ));
        }
        pane
    }

    /// Pane `pane`'s Leq windows: columns ↔ tiles, or the history strip on / off.
    pub(super) fn toggle_leq_layout(&mut self, pane: PaneId, history: bool) {
        let Some(v) = self.layout.view_mut(pane) else {
            return;
        };
        let l = &mut v.modes.leq;
        if history {
            l.history = !l.history;
        } else {
            l.style = match l.style {
                LeqStyle::Columns => LeqStyle::Tiles,
                LeqStyle::Tiles => LeqStyle::Columns,
            };
        }
        self.prefs_dirty = true;
    }

    /// Pane `pane`'s distortion unit: dB ↔ %.
    pub(super) fn toggle_distortion_unit(&mut self, pane: PaneId) {
        let Some(u) = self.layout.view(pane).map(|v| v.modes.distortion_unit) else {
            return;
        };
        self.set_distortion_unit(
            pane,
            match u {
                DistortionUnit::Db => DistortionUnit::Percent,
                DistortionUnit::Percent => DistortionUnit::Db,
            },
        );
    }

    /// Pane `pane`'s distortion unit set to `unit` (its title's dB | % toggle).
    /// Where the transfer pane the Display settings mean draws coherence: that of its
    /// stack's magnitude pane, which the setting changes.
    pub fn coherence_placement(&self) -> CoherencePlacement {
        self.lead(PaneKind::Transfer)
            .map(|p| self.legend_pane(p))
            .and_then(|p| self.layout.view(p))
            .map_or(self.modes().coherence_placement, |v| {
                v.modes.coherence_placement
            })
    }

    pub(super) fn set_distortion_unit(&mut self, pane: PaneId, unit: DistortionUnit) {
        if let Some(v) = self.layout.view_mut(pane) {
            v.modes.distortion_unit = unit;
            self.prefs_dirty = true;
        }
    }

    /// The coherence of pane `pane`'s transfer pane: in a pane of its own ↔ over the
    /// magnitude. Set on the stack's magnitude pane when `pane` is a lower one of a stack:
    /// the overlay is drawn on the magnitude alone, so set on the phase or coherence pane
    /// nothing would change on screen.
    pub(super) fn toggle_coherence_placement(&mut self, pane: PaneId) {
        let pane = self.legend_pane(pane);
        let Some(v) = self.layout.view_mut(pane) else {
            return;
        };
        let c = &mut v.modes.coherence_placement;
        *c = match *c {
            CoherencePlacement::Pane => CoherencePlacement::OverlayOnMagnitude,
            CoherencePlacement::OverlayOnMagnitude => CoherencePlacement::Pane,
        };
    }
}
