//! The mouse on a pane: the plates, frequency-axis and IR navigation.

use super::*;

/// What the plates took of the mouse this pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LegendTook {
    Nothing,
    /// Clicks and drags: the pointer is on a plate, or dragging one.
    Pointer,
    /// The wheel too: the legend's rows scroll.
    PointerAndWheel,
}

/// The mouse on a pane's plates (the legend, the cursor values, the mark's readout, the peak
/// list, the loudness readout): a drag on a plate moves it, a drag on its bottom-right grip
/// scales its text, a double-click puts it back where the scene places it; the wheel
/// scrolls legend rows that do not all fit. Places and scales come from the scene's boxes, so the reducer only stores them.
pub(super) fn plates_mouse(
    app: &mut App,
    ui: &egui::Ui,
    resp: &egui::Response,
    id: PaneId,
    plot_rect: egui::Rect,
) -> LegendTook {
    use ac2_scene::legend::ROW;
    use ac2_scene::plate::{PlateHover, PlateKind, hover_at};
    let cached = app.scenes.get(&id);
    let plates = cached.map(|c| c.plates.clone()).unwrap_or_default();
    let legend = cached.and_then(|c| c.legend.clone());
    let note = cached.and_then(|c| c.harmonics_note.clone());
    let origin = plot_rect.min.to_vec2();
    let screen = |r: ac2_scene::primitives::Rect| {
        egui::Rect::from_min_size(egui::pos2(r.x, r.y) + origin, egui::vec2(r.w, r.h))
    };
    app.plate_screen.retain(|p| p.0 != id);
    app.plate_screen.extend(
        plates
            .iter()
            .map(|p| (id, p.kind, screen(p.rect), screen(p.grip))),
    );
    let hover_now = app
        .state
        .pane_local
        .plate_hover
        .filter(|(p, _)| *p == id)
        .map(|(_, h)| h);
    if plates.is_empty() || app.state.window_over_panes() {
        if app.plate_drag.is_some_and(|d| d.pane == id) {
            app.plate_drag = None;
        }
        if hover_now.is_some() {
            app.dispatch(Msg::Plate(PlateMsg::Hover(None)));
        }
        return LegendTook::Nothing;
    }
    let over_at = |p: egui::Pos2| {
        let p = p - origin;
        hover_at(&plates, p.x, p.y)
    };
    let plate_of = |k: PlateKind| plates.iter().find(|b| b.kind == k).copied();
    if resp.double_clicked()
        && let Some(h) = resp.interact_pointer_pos().and_then(over_at)
    {
        app.plate_drag = None;
        app.dispatch(Msg::Plate(PlateMsg::Reset {
            pane: id,
            kind: h.kind,
        }));
        app.dispatch(Msg::Plate(PlateMsg::End));
        return LegendTook::Pointer;
    }
    if resp.drag_started()
        && let Some(p) = ui.input(|i| i.pointer.press_origin())
    {
        let at = p - origin;
        app.plate_drag = over_at(p).and_then(|h| {
            let b = plate_of(h.kind)?;
            let how = if h.grip {
                PlateGrab::Scale {
                    grab: at - egui::pos2(b.rect.right(), b.rect.bottom()),
                }
            } else {
                PlateGrab::Move {
                    grab: at - egui::pos2(b.rect.x, b.rect.y),
                }
            };
            Some(PlateDrag {
                pane: id,
                kind: h.kind,
                how,
            })
        });
    }
    if let Some(d) = app.plate_drag.filter(|d| d.pane == id) {
        if !resp.dragged() {
            app.plate_drag = None;
            app.dispatch(Msg::Plate(PlateMsg::End));
        } else if let Some(p) = resp.interact_pointer_pos()
            && let Some(b) = plate_of(d.kind)
        {
            let p = p - origin;
            let (msg, icon, grip) = match d.how {
                PlateGrab::Move { grab } => {
                    let (l, t) = b.clear_of(p.x - grab.x, p.y - grab.y, &plates);
                    let [x, y] = b.position_for(l, t);
                    (
                        PlateMsg::Move {
                            pane: id,
                            kind: d.kind,
                            x,
                            y,
                        },
                        egui::CursorIcon::Grabbing,
                        false,
                    )
                }
                PlateGrab::Scale { grab } => (
                    PlateMsg::Scale {
                        pane: id,
                        kind: d.kind,
                        scale: b.scale_clear_of(p.x - grab.x, p.y - grab.y, &plates),
                    },
                    egui::CursorIcon::ResizeNwSe,
                    true,
                ),
            };
            if b.docked {
                // A docked plate is sized by its pane: it floats where it stands at the scale
                // it is drawn at, then takes the gesture, all in the drag's one undo step.
                let [x, y] = b.position_for(b.rect.x, b.rect.y);
                app.dispatch(Msg::Plate(PlateMsg::Move {
                    pane: id,
                    kind: d.kind,
                    x,
                    y,
                }));
                app.dispatch(Msg::Plate(PlateMsg::Scale {
                    pane: id,
                    kind: d.kind,
                    scale: b.scale,
                }));
            }
            ui.ctx().set_cursor_icon(icon);
            let h = PlateHover { kind: d.kind, grip };
            if hover_now != Some(h) {
                app.dispatch(Msg::Plate(PlateMsg::Hover(Some((id, h)))));
            }
            app.dispatch(Msg::Plate(msg));
            return LegendTook::Pointer;
        }
    }
    let over = resp.hover_pos().and_then(over_at);
    if over != hover_now {
        app.dispatch(Msg::Plate(PlateMsg::Hover(over.map(|h| (id, h)))));
    }
    let Some(over) = over else {
        app.legend_wheel = 0.0;
        return LegendTook::Nothing;
    };
    ui.ctx().set_cursor_icon(if over.grip {
        egui::CursorIcon::ResizeNwSe
    } else {
        egui::CursorIcon::Grab
    });
    let hint = ac2_scene::plate::hint(over);
    resp.clone()
        .on_hover_text(match note.filter(|_| over.kind == PlateKind::Harmonics) {
            Some(note) => format!("{note}\n{hint}"),
            None => hint,
        });
    let Some(b) = legend.filter(|_| over.kind == PlateKind::Legend) else {
        return LegendTook::Pointer;
    };
    // Ctrl / Shift + wheel still zoom and pan the level axis.
    let (dy, plain) = ui.input(|i| {
        (
            i.smooth_scroll_delta.y,
            !i.modifiers.command && !i.modifiers.shift,
        )
    });
    if !b.scrolls() || !plain {
        return LegendTook::Pointer;
    }
    // Wheel down (negative delta) shows later rows, a row per row height of travel.
    app.legend_wheel -= dy / (ROW * b.plate.scale);
    let rows = app.legend_wheel.trunc();
    if rows != 0.0 {
        app.legend_wheel -= rows;
        let first = b.scrolled(rows as i32);
        if first != app.state.view.legend.first {
            app.dispatch(Msg::LegendScroll { first });
        }
    }
    LegendTook::PointerAndWheel
}

/// Click focuses (and on a frequency axis places the cursor); wheel zooms the frequency
/// axis about the pointer, Ctrl+wheel the level axis, Shift+wheel pans the level axis; drag
/// pans the frequency axis. Navigation only: values stay as received.
#[allow(clippy::too_many_arguments)]
pub(super) fn navigate(
    app: &mut App,
    ui: &egui::Ui,
    resp: &egui::Response,
    id: PaneId,
    plot_rect: egui::Rect,
    axes: Axes,
    legend: LegendTook,
) {
    let pane = app.state.layout.kind(id);
    // Drawn naked the pane shows no cursor, mark, legend or hover: a click or the pointer
    // there would change them unseen. What moves the picture (pan, zoom, orbit) stays.
    let naked = app.state.pane_naked(id);
    if !naked {
        reveal_3d(app, ui, resp, id);
    }
    // A window over the panes owns the mouse: its wheel scrolls the window, never zooms a
    // plot behind it.
    if app.state.window_over_panes() {
        return;
    }
    pointer_on(app, ui, resp, id);
    // A click (not a drag: that moves the plate) on a legend row selects that row's curve.
    let row_at = |app: &App, pos: Option<egui::Pos2>| {
        let p = pos? - plot_rect.min.to_vec2();
        let c = app.scenes.get(&id)?;
        let on_grip = c.legend.as_ref().is_some_and(|b| {
            let g = b.plate.grip;
            (g.x..=g.right()).contains(&p.x) && (g.y..=g.bottom()).contains(&p.y)
        });
        if on_grip {
            return None;
        }
        ac2_scene::legend::hit_at(&c.legend_hits, p.x, p.y)
    };
    if !naked
        && resp.clicked()
        && let Some(key) = row_at(app, resp.interact_pointer_pos())
    {
        app.dispatch(Msg::LegendPick(id, key));
        return;
    }
    if pane == PaneKind::Dynamics
        && (resp.clicked() || resp.double_clicked())
        && let Some(pos) = resp.interact_pointer_pos()
        && let Some(step) = app.scenes.get(&id).and_then(|c| {
            let p = pos - plot_rect.min.to_vec2();
            c.dynamics_cells
                .iter()
                .find(|(r, _)| (r.x..=r.x + r.w).contains(&p.x) && (r.y..=r.y + r.h).contains(&p.y))
                .map(|(_, s)| *s)
        })
    {
        app.dispatch(Msg::DynamicsCell {
            pane: id,
            step,
            envelopes: resp.double_clicked(),
        });
        return;
    }
    if resp.clicked() || resp.drag_started() {
        app.dispatch(Msg::FocusPane(id));
    }
    if !naked {
        point_3d(app, ui, resp, id, plot_rect, legend == LegendTook::Nothing);
    }
    // A click on the legend is not a cursor placed behind it, a drag on it not a pan; when
    // its rows scroll, the wheel over it is theirs.
    if legend == LegendTook::PointerAndWheel {
        return;
    }
    let free = legend == LegendTook::Nothing;
    if let Some((_, x, y)) = axes.ir {
        navigate_ir(app, ui, resp, id, plot_rect, (x, y), free, !naked);
        return;
    }
    if pane == PaneKind::Spl {
        if free && !naked && pick_band(app, ui, resp, id, plot_rect) {
            return;
        }
        navigate_strip(app, ui, resp, id, plot_rect, axes.strip, free, !naked);
        return;
    }
    // Only a view that draws the pane's level axis takes its gestures: the range of a pane
    // showing phase, coherence or an alignment is not on screen to be changed.
    if resp.hovered() && app.state.draws_level_axis(id) {
        // egui turns Ctrl+wheel into a zoom factor and Shift+wheel into horizontal scroll.
        let (zoom, shift, dx, pos) = ui.input(|i| {
            let zoom = if i.modifiers.command {
                i.zoom_delta()
            } else {
                1.0
            };
            (
                zoom,
                i.modifiers.shift,
                i.smooth_scroll_delta.x,
                i.pointer.hover_pos(),
            )
        });
        let about_db = zoom_about_db(axes.y_level, pos.map(|p| p.y - plot_rect.min.y));
        if zoom != 1.0 {
            app.dispatch(Msg::LevelZoom {
                pane: id,
                about_db,
                factor: f64::from(zoom),
            });
        }
        if shift
            && dx != 0.0
            && let Some(r) = app.state.level_range(id)
        {
            // Wheel up (positive delta) shows higher levels; about a tenth of the span per
            // notch (50 px of scroll).
            app.dispatch(Msg::LevelPan {
                pane: id,
                db: f64::from(dx / 500.0) * r.span(),
            });
        }
    }
    // The 3D spectrograph: after the level range's Ctrl / Shift+wheel (it sets the
    // heights), before the frequency axis, whose gestures move the camera here.
    if app
        .state
        .layout
        .view(id)
        .is_some_and(|v| v.shows_3d(app.state.three_d()))
    {
        // A click commits the spike the picture marks under the pointer; a touch, with no
        // hover before it, the spike under the touch.
        if free
            && !naked
            && resp.clicked()
            && let Some(f) = axes.pick3d
            && let Some(p) = resp.interact_pointer_pos()
            && let Some((_, sk)) = app.skylines.get(&id)
        {
            let at = ac2_scene::spectrograph_3d::Pointer3d {
                pos: [p.x - plot_rect.min.x, p.y - plot_rect.min.y],
                px_per_pt: ui.ctx().pixels_per_point(),
            };
            let marked = axes.hover3d.filter(|(was, _)| {
                (was.pos[0] - at.pos[0]).hypot(was.pos[1] - at.pos[1]) <= MARKED_PX
            });
            if let Some(at) = marked
                .map(|m| m.1)
                .or_else(|| ac2_scene::spectrograph_3d::pick(&f, &sk.own, at))
            {
                app.dispatch(Msg::SpectrographCursor {
                    hz: at.hz,
                    at_s: at.at_s,
                });
            }
        }
        navigate_3d(app, ui, resp, id);
        return;
    }
    let Some(m) = axes.x else {
        return;
    };
    // A level-steps pane's axis is level, its steps a few points: a click puts the cursor
    // on a level; nothing pans or zooms.
    if app.state.pane_steps_meas(id).is_some() {
        if free
            && !naked
            && resp.clicked()
            && let Some(p) = resp.interact_pointer_pos()
        {
            app.dispatch(Msg::StepsCursor {
                pane: id,
                db: m.from_px(p.x - plot_rect.min.x),
            });
        }
        return;
    }
    let hz_at = |pos: egui::Pos2| m.from_px(pos.x - plot_rect.min.x);
    if free
        && !naked
        && resp.clicked()
        && let Some(p) = resp.interact_pointer_pos()
    {
        let y = p.y - plot_rect.min.y;
        let in_time = axes.time.filter(|t| {
            let t = t.mapping;
            let (a, b) = (t.px_lo.min(t.px_hi), t.px_lo.max(t.px_hi));
            let x = p.x - plot_rect.min.x;
            (a..=b).contains(&y) && (m.px_lo..=m.px_hi).contains(&x)
        });
        match in_time {
            Some(t) => app.dispatch(Msg::SpectrographCursor {
                hz: hz_at(p),
                at_s: t.at_s(y),
            }),
            None => app.dispatch(Msg::CursorAt(Some(hz_at(p)))),
        }
    }
    if free && resp.dragged() {
        let dx = resp.drag_delta().x;
        let px_per_oct = m.len_px() / (m.range.hi / m.range.lo).log2() as f32;
        if dx != 0.0 && px_per_oct > 0.0 {
            app.dispatch(Msg::Pan {
                octaves: f64::from(-dx / px_per_oct),
            });
        }
    }
    if resp.hovered() {
        let (scroll, pos) = ui.input(|i| (i.smooth_scroll_delta.y, i.pointer.hover_pos()));
        if scroll != 0.0
            && let Some(p) = pos
        {
            app.dispatch(Msg::Zoom {
                about_hz: hz_at(p),
                factor: f64::from((scroll / 200.0).exp()),
            });
        }
    }
}

/// The level (dB) a Ctrl+wheel zoom with the pointer at height `y` (pixels of the pane's
/// scene) is about: the level under the pointer while it is on the level axis `m`. Off the
/// axis (a margin, the banners, the room under the plot) there is no level under it, and one
/// extrapolated from beyond the axis would slide the range away from what is shown: `None`,
/// the middle of the range. A log level axis is the distortion in percent of the
/// fundamental: the level there is the dB that percent stands for.
pub(super) fn zoom_about_db(m: Option<Mapping>, y: Option<f32>) -> Option<f64> {
    let (m, y) = m.zip(y)?;
    if !(m.px_lo.min(m.px_hi)..=m.px_lo.max(m.px_hi)).contains(&y) {
        return None;
    }
    let v = m.from_px(y);
    let db = match m.scale {
        ac2_scene::axis::Scale::Linear => v,
        ac2_scene::axis::Scale::Log => ac2_scene::distortion::db_of_percent(v),
    };
    db.is_finite().then_some(db)
}

/// The operator works on pane `id` while a pointer button is down on it and when the wheel
/// turns over it: the reducer holds the pane's level axis still for that (a follow move
/// waits; it is not dropped).
fn pointer_on(app: &mut App, ui: &egui::Ui, resp: &egui::Response, id: PaneId) {
    let down = resp.is_pointer_button_down_on();
    let was = app.held_pane == Some(id);
    let wheel = resp.hovered()
        && ui.input(|i| i.smooth_scroll_delta != egui::Vec2::ZERO || i.zoom_delta() != 1.0);
    if down != was {
        app.held_pane = if down {
            Some(id)
        } else {
            app.held_pane.filter(|p| *p != id)
        };
        app.dispatch(Msg::PanePointer {
            pane: id,
            held: down,
        });
    } else if wheel {
        app.dispatch(Msg::PanePointer {
            pane: id,
            held: down,
        });
    }
}

/// A 3D spectrograph's axes show while the pointer is over it and for a while after a
/// touch or click there. A touch screen reports no hover between touches, so a press or a
/// release on the view counts as a touch; a window over the panes hides the view's hover.
fn reveal_3d(app: &mut App, ui: &egui::Ui, resp: &egui::Response, id: PaneId) {
    if !app
        .state
        .layout
        .view(id)
        .is_some_and(|v| v.shows_3d(app.state.three_d()))
    {
        return;
    }
    let over = resp.hovered() && !app.state.window_over_panes();
    if over != app.state.axes3d_hovered(id) {
        app.dispatch(Msg::Cam3d(id, crate::state::Cam3dMsg::Hover(over)));
    }
    let pressed = ui.input(|i| i.pointer.any_pressed() || i.pointer.any_released());
    if over && (pressed || resp.clicked()) {
        app.dispatch(Msg::Cam3d(id, crate::state::Cam3dMsg::Touch));
    }
}

/// Where the pointer is over a 3D spectrograph's picture, told to the reducer when it moves,
/// so the scene marks the spike under it: kept through a click's press (the click commits
/// it), not while dragging (a drag orbits), over a plate (`free` false) or off the plot.
fn point_3d(
    app: &mut App,
    ui: &egui::Ui,
    resp: &egui::Response,
    id: PaneId,
    plot_rect: egui::Rect,
    free: bool,
) {
    if !app
        .state
        .layout
        .view(id)
        .is_some_and(|v| v.shows_3d(app.state.three_d()))
    {
        return;
    }
    let at = resp
        .hover_pos()
        .filter(|p| free && plot_rect.contains(*p) && !resp.dragged())
        .map(|p| ac2_scene::spectrograph_3d::Pointer3d {
            pos: [p.x - plot_rect.min.x, p.y - plot_rect.min.y],
            px_per_pt: ui.ctx().pixels_per_point(),
        });
    let now = app
        .state
        .pane_local
        .pointer3d
        .filter(|(p, _)| *p == id)
        .map(|(_, at)| at);
    if at != now {
        app.dispatch(Msg::Cam3d(id, crate::state::Cam3dMsg::Point(at)));
    }
}

/// How near the pointer the picture last marked a spike from a click must be, logical
/// pixels, for the click to commit that spike: a pointer that moved since is picked anew.
const MARKED_PX: f32 = 3.0;

/// Wheel scroll that makes one zoom step: a mouse notch.
const WHEEL_PX_PER_STEP: f32 = 50.0;

/// The mouse on a 3D spectrograph: a drag orbits and tilts (stored on release), the plain
/// wheel and a touch pinch dolly a zoom step at a time (a click on a spike, which puts the
/// cursor there, is the caller's).
fn navigate_3d(app: &mut App, ui: &egui::Ui, resp: &egui::Response, id: PaneId) {
    use crate::state::Cam3dMsg;
    if resp.dragged() {
        let d = resp.drag_delta();
        if d != egui::Vec2::ZERO {
            app.dispatch(Msg::Cam3d(
                id,
                Cam3dMsg::Drag {
                    dx: f64::from(d.x),
                    dy: f64::from(d.y),
                },
            ));
        }
    }
    if resp.drag_stopped() {
        app.dispatch(Msg::Cam3d(id, Cam3dMsg::Release));
    }
    if !resp.hovered() {
        app.cam3d_wheel = 0.0;
        return;
    }
    let (scroll, pinch) = ui.input(|i| {
        let plain = !i.modifiers.command && !i.modifiers.shift;
        (
            if plain { i.smooth_scroll_delta.y } else { 0.0 },
            // Ctrl+wheel arrives as a zoom too: that one is the level range's.
            if i.modifiers.command {
                1.0
            } else {
                i.zoom_delta()
            },
        )
    });
    // A pinch's factor in zoom steps: a step is 2^(1/8) of distance.
    let pinch_px = 8.0 * pinch.log2() * WHEEL_PX_PER_STEP;
    app.cam3d_wheel += scroll
        + if pinch.is_finite() && pinch > 0.0 {
            pinch_px
        } else {
            0.0
        };
    let steps = (app.cam3d_wheel / WHEEL_PX_PER_STEP).trunc();
    if steps != 0.0 {
        app.cam3d_wheel -= steps * WHEEL_PX_PER_STEP;
        app.dispatch(Msg::Cam3d(
            id,
            Cam3dMsg::Dolly {
                steps: steps as i32,
            },
        ));
    }
}

/// The mouse on an IR picture, as on a frequency pane: wheel zooms time about the pointer,
/// a drag pans it, Ctrl+wheel zooms the value axis about the pointer, Shift+wheel pans it,
/// a click places the cursor (unless `cursor` is false: a pane drawn naked shows none). On a
/// plate (`free` false) a click places no cursor behind it and a drag is the plate's.
#[allow(clippy::too_many_arguments)]
pub(super) fn navigate_ir(
    app: &mut App,
    ui: &egui::Ui,
    resp: &egui::Response,
    id: PaneId,
    plot_rect: egui::Rect,
    (x, y): (Mapping, Mapping),
    free: bool,
    cursor: bool,
) {
    let ms_at = |pos: egui::Pos2| x.from_px(pos.x - plot_rect.min.x);
    if free
        && cursor
        && resp.clicked()
        && let Some(p) = resp.interact_pointer_pos()
    {
        app.dispatch(Msg::IrNav(id, IrNavMsg::Cursor { t_ms: ms_at(p) }));
    }
    if free && resp.dragged() {
        let dx = resp.drag_delta().x;
        let len = x.len_px();
        if dx != 0.0 && len > 0.0 {
            app.dispatch(Msg::IrNav(
                id,
                IrNavMsg::Pan {
                    ms: -f64::from(dx / len) * x.range.span(),
                },
            ));
        }
    }
    if !resp.hovered() {
        return;
    }
    // egui turns Ctrl+wheel into a zoom factor and Shift+wheel into horizontal scroll.
    let (zoom, shift, dx, scroll, pos) = ui.input(|i| {
        let zoom = if i.modifiers.command {
            i.zoom_delta()
        } else {
            1.0
        };
        (
            zoom,
            i.modifiers.shift,
            i.smooth_scroll_delta.x,
            i.smooth_scroll_delta.y,
            i.pointer.hover_pos(),
        )
    });
    if zoom != 1.0 {
        let about = pos
            .map(|p| y.from_px(p.y - plot_rect.min.y))
            .filter(|v| v.is_finite());
        app.dispatch(Msg::IrNav(
            id,
            IrNavMsg::ValueZoom {
                about,
                factor: f64::from(zoom),
            },
        ));
    }
    if shift && dx != 0.0 {
        // As on the level axes: wheel up shows higher values, a tenth of the span a notch.
        app.dispatch(Msg::IrNav(
            id,
            IrNavMsg::ValuePan {
                by: f64::from(dx / 500.0) * y.range.span(),
            },
        ));
    }
    if scroll != 0.0
        && let Some(p) = pos
    {
        app.dispatch(Msg::IrNav(
            id,
            IrNavMsg::Zoom {
                about_ms: ms_at(p),
                factor: f64::from((scroll / 200.0).exp()),
            },
        ));
    }
}

/// A click on a band's bar while the history strip is on: the strip shows that band
/// (again: the worst). Whether it was one.
fn pick_band(
    app: &mut App,
    ui: &egui::Ui,
    resp: &egui::Response,
    id: PaneId,
    plot_rect: egui::Rect,
) -> bool {
    let bar = |p: egui::Pos2| {
        let p = p - plot_rect.min;
        let picks = &app.scenes.get(&id)?.band_picks;
        picks
            .iter()
            .find(|(r, _)| p.x >= r.x && p.x < r.right() && p.y >= r.y && p.y < r.bottom())
            .map(|(_, w)| *w)
    };
    if resp.hover_pos().and_then(bar).is_some() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let Some(w) = resp
        .interact_pointer_pos()
        .filter(|_| resp.clicked())
        .and_then(bar)
    else {
        return false;
    };
    app.dispatch(Msg::LeqStrip(id, StripMsg::Band(w)));
    true
}

/// The mouse on an SPL pane's history strip, as on the other graphs' time axes: the
/// wheel zooms time about the pointer, a drag pans it, a click puts the cursor at its
/// time (unless `cursor` is false: a pane drawn naked shows none). Off the strip it does
/// nothing; nor on a plate (`free` false), whose clicks and drags are the plate's.
#[allow(clippy::too_many_arguments)]
pub(super) fn navigate_strip(
    app: &mut App,
    ui: &egui::Ui,
    resp: &egui::Response,
    id: PaneId,
    plot_rect: egui::Rect,
    strip: Option<scenes::StripPlace>,
    free: bool,
    cursor: bool,
) {
    let Some(s) = strip.filter(|_| free) else {
        return;
    };
    let r = egui::Rect::from_min_size(
        plot_rect.min + egui::vec2(s.plot.x, s.plot.y),
        egui::vec2(s.plot.w, s.plot.h),
    );
    let span = s.to - s.from;
    if r.width() <= 1.0 || span.is_nan() || span <= 0.0 {
        return;
    }
    let t_at = |p: egui::Pos2| s.from + f64::from((p.x - r.min.x) / r.width()) * span;
    let shown = (s.from, s.to);
    let width_px = r.width();
    let from_strip = ui
        .input(|i| i.pointer.press_origin())
        .is_some_and(|p| r.contains(p));
    if resp.dragged() && from_strip {
        let dx = resp.drag_delta().x;
        if dx != 0.0 {
            app.dispatch(Msg::LeqStrip(
                id,
                StripMsg::Pan {
                    shown,
                    by: -f64::from(dx / width_px) * span,
                    width_px,
                },
            ));
        }
    }
    if cursor
        && resp.clicked()
        && let Some(p) = resp.interact_pointer_pos().filter(|p| r.contains(*p))
    {
        app.dispatch(Msg::LeqStrip(id, StripMsg::Cursor(t_at(p))));
    }
    let t = resp.hover_pos().filter(|p| r.contains(*p)).map(t_at);
    let scroll = ui.input(|i| i.smooth_scroll_delta.y);
    if scroll != 0.0
        && let Some(about) = t
    {
        app.dispatch(Msg::LeqStrip(
            id,
            StripMsg::Zoom {
                shown,
                about,
                factor: f64::from((scroll / 200.0).exp()),
                width_px,
            },
        ));
    }
}
