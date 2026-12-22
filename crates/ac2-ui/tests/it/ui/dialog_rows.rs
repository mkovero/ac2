//! Where a dialog's rows are drawn in a low window, however many there are: the top edge and
//! the rows it always has stay, the row in focus, the error and the buttons are in the
//! window.

use super::*;
use ac2_scene::new_meas::NewKind;
use ac2_ui::forms::{Field, FieldId, Form, Value};
use ac2_ui::keys::CommandId;
use ac2_ui::state::{FormMsg, Msg};

const LOW: egui::Vec2 = egui::vec2(1280.0, 700.0);
/// Rows of a dialog a little higher than the low window.
const ROWS: usize = 25;
const ERROR: &str = "the daemon would not have it";

/// `text` as the dialog draws it: the panes under it may say the same, and a dialog is
/// drawn after them.
fn at(h: &Harness<'_, App>, text: &str) -> egui::Rect {
    h.query_all_by_label(text)
        .last()
        .unwrap_or_else(|| panic!("{text:?} is not drawn"))
        .rect()
}

/// Frames for what the last input did to be drawn: a dialog waits for nothing.
fn frames(h: &mut Harness<'_, App>) {
    for _ in 0..3 {
        step(h);
    }
}

fn form<'a>(h: &'a mut Harness<'_, App>) -> &'a mut Form {
    match &mut h.state_mut().state.overlay {
        Overlay::Form(f) => f,
        o => panic!("no dialog: {o:?}"),
    }
}

fn open(h: &mut Harness<'_, App>, kind: NewKind) {
    choose(h, kind);
    frames(h);
}

/// The dialog of a new `kind`, asked for and not drawn yet.
fn choose(h: &mut Harness<'_, App>, kind: NewKind) {
    let i = NewKind::ALL.iter().position(|k| *k == kind).expect("kind");
    h.state_mut()
        .dispatch(Msg::Command(CommandId::NewMeasurement));
    h.state_mut().dispatch(Msg::Choose(Some(i)));
}

/// `n` more rows than the dialog opened with, as more inputs and outputs picked add them.
fn more_rows(h: &mut Harness<'_, App>, opened: usize, n: usize) {
    let f = form(h);
    f.fields.truncate(opened);
    f.fields.extend((0..n).map(|k| Field {
        id: FieldId::MoreMeasurement(k as u8 + 9),
        label: format!("One more {k}"),
        value: Value::Text(String::new()),
        hint: String::new(),
    }));
    frames(h);
}

/// The dialog's title and the rows it opened with, as drawn.
fn drawn(h: &Harness<'_, App>, texts: &[String]) -> Vec<(String, egui::Rect)> {
    texts.iter().map(|t| (t.clone(), at(h, t))).collect()
}

/// The error (when there is one), the buttons and the keys are inside the window.
fn assert_footer_shows(h: &Harness<'_, App>, error: bool, what: &str) {
    for text in ["Cancel", ERROR] {
        if text == ERROR && !error {
            continue;
        }
        let r = at(h, text);
        assert!(r.bottom() <= LOW.y, "{what}: {text} at {r:?}");
    }
}

/// The row in focus is between the title and the buttons.
fn assert_focus_shows(h: &mut Harness<'_, App>, title: &str, what: &str) {
    let label = {
        let f = form(h);
        f.fields[f.focus].label.clone()
    };
    let (title, r, under) = (at(h, title), at(h, &label), at(h, ERROR));
    assert!(
        r.top() >= title.bottom() && r.bottom() <= under.top(),
        "{what}: {label} at {r:?}, the error at {under:?}"
    );
}

#[test]
fn a_sweep_dialog_in_a_low_window_moves_no_row() {
    moves_no_row(NewKind::Sweep);
}

#[test]
fn a_dynamics_dialog_in_a_low_window_moves_no_row() {
    moves_no_row(NewKind::Dynamics);
}

#[test]
fn a_level_steps_dialog_in_a_low_window_moves_no_row() {
    moves_no_row(NewKind::LevelSteps);
}

/// The wheel over the dialog's rows, turned as far as it goes; its travel is smoothed.
fn wheel(h: &mut Harness<'_, App>, by: f32) {
    h.event(Event::PointerMoved(egui::pos2(640.0, 300.0)));
    for _ in 0..20 {
        h.event(Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, by),
            phase: egui::TouchPhase::Move,
            modifiers: Modifiers::NONE,
        });
        step(h);
    }
    settle(h, 20);
}

fn moves_no_row(kind: NewKind) {
    if !have_gpu("moves_no_row") {
        return;
    }
    let _rig = Rig::start();
    let mut h = harness(options());
    h.set_size(LOW);
    step_until(&mut h, "live frames", live);
    open(&mut h, kind);
    let title = form(&mut h).kind.title().to_owned();
    let opened = form(&mut h).fields.len();
    let mut texts = vec![title.clone()];
    texts.extend(form(&mut h).fields.iter().map(|f| f.label.clone()));
    let first = drawn(&h, &texts);

    for n in 0..=20 {
        let what = format!("{kind:?}, {n} more rows");
        more_rows(&mut h, opened, n);
        assert_eq!(drawn(&h, &texts), first, "{what}");
        assert_footer_shows(&h, false, &what);
    }

    // Another line under the rows takes its room from them.
    form(&mut h).error = Some(ERROR.into());
    frames(&mut h);
    assert_eq!(drawn(&h, &texts), first, "{kind:?}, an error");
    assert_footer_shows(&h, true, &format!("{kind:?}, an error"));

    // By keyboard, down every row, round to the first and up from the last.
    for key in [Key::ArrowDown, Key::ArrowUp] {
        for _ in 0..=opened + 20 {
            h.key_press(key);
            frames(&mut h);
            form(&mut h).error = Some(ERROR.into());
            frames(&mut h);
            assert_focus_shows(&mut h, &title, &format!("{kind:?}, {key:?}"));
            assert_eq!(at(&h, &title), first[0].1);
        }
    }

    // Scrolled to the last row, then a pick on a row in view takes rows away: those that
    // stay do not come down.
    more_rows(&mut h, opened, ROWS - opened);
    for row in [ROWS - 1, opened - 1] {
        h.state_mut().dispatch(Msg::Form(FormMsg::Focus(row)));
        frames(&mut h);
    }
    let scrolled = drawn(&h, &texts);
    assert_ne!(scrolled, first, "{kind:?}: scrolled");
    more_rows(&mut h, opened, 1);
    assert_eq!(drawn(&h, &texts), scrolled, "{kind:?}: rows gone");

    // By mouse: the wheel brings the first row back, a button works.
    more_rows(&mut h, opened, 20);
    wheel(&mut h, 50.0);
    assert_eq!(drawn(&h, &texts), first, "{kind:?}: the wheel back up");

    // Opened again, it starts at its first row, wherever it was left.
    form(&mut h).focus = 0;
    frames(&mut h);
    wheel(&mut h, -50.0);
    assert_ne!(drawn(&h, &texts), first, "{kind:?}: the wheel down");
    let left = std::mem::take(&mut h.state_mut().state.overlay);
    frames(&mut h);
    h.state_mut().state.overlay = left;
    frames(&mut h);
    assert_eq!(drawn(&h, &texts), first, "{kind:?}: opened again");

    wheel(&mut h, -50.0);
    let cancel = at(&h, "Cancel").center();
    pane_menu::click(&mut h, cancel, egui::PointerButton::Primary);
    assert_eq!(h.state().state.overlay, Overlay::None, "{kind:?}: Cancel");
}

/// The dialog's height as drawn, from its title to its buttons.
fn height(h: &mut Harness<'_, App>) -> f32 {
    let title = form(h).kind.title().to_owned();
    at(h, "Cancel").bottom() - at(h, &title).top()
}

/// A dialog is as high in the first frame it is drawn in as in every later one, whatever
/// was open before it.
#[test]
fn a_dialog_opens_at_its_full_height() {
    if !have_gpu("a_dialog_opens_at_its_full_height") {
        return;
    }
    let _rig = Rig::start();
    let mut h = harness(options());
    step_until(&mut h, "live frames", live);
    for window in [700.0, 1000.0] {
        h.set_size(egui::vec2(1280.0, window));
        frames(&mut h);
        // The kinds with a dialog of rows, with their height once drawn a while.
        let mut kinds = Vec::new();
        for kind in NewKind::ALL {
            open(&mut h, kind);
            settle(&mut h, 5);
            if matches!(h.state().state.overlay, Overlay::Form(_)) {
                kinds.push((kind, height(&mut h)));
            }
            h.state_mut().state.overlay = Overlay::None;
            frames(&mut h);
        }
        assert!(kinds.len() >= 8, "{kinds:?}");
        let shortest = (kinds.iter())
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .expect("a dialog")
            .0;
        let mut cut = Vec::new();
        for (kind, full) in kinds {
            open(&mut h, shortest);
            h.state_mut().state.overlay = Overlay::None;
            frames(&mut h);
            choose(&mut h, kind);
            step(&mut h);
            let first = height(&mut h);
            if (first - full).abs() > 1.0 {
                cut.push(format!("{kind:?}: {first} px, then {full}"));
            }
            h.state_mut().state.overlay = Overlay::None;
            frames(&mut h);
        }
        assert!(
            cut.is_empty(),
            "after {shortest:?}, {window} px high: {cut:#?}"
        );
    }
}

/// The walk setup has at most as many rows as fit beside its plan; what grows is the list of
/// notes under them, a line per point.
#[test]
fn the_walk_setup_in_a_low_window_moves_no_row() {
    use ac2_room::pattern::{PresetKind, Relaxed};
    if !have_gpu("the_walk_setup_in_a_low_window_moves_no_row") {
        return;
    }
    let _rig = Rig::scene("walk");
    let mut h = harness(options());
    h.set_size(LOW);
    step_until(&mut h, "live frames", live);
    h.key_press_modifiers(Modifiers::SHIFT, Key::W);
    step_until(&mut h, "the walks", |a| {
        matches!(&a.state.overlay, Overlay::Choose(_))
    });
    h.key_press(Key::Enter);
    step_until(&mut h, "the setup", |a| {
        matches!(&a.state.overlay, Overlay::WalkSetup(_))
    });
    frames(&mut h);
    let mics = match &h.state().state.overlay {
        Overlay::WalkSetup(s) => s.mics.clone(),
        _ => unreachable!(),
    };
    let texts: Vec<String> = ["name", "plan", "zones", "preset", "positions", "pattern"]
        .map(str::to_owned)
        .to_vec();
    let mut first = None;
    for (n_mics, preset) in [
        (1, PresetKind::Tuning),
        (4, PresetKind::Tuning),
        (8, PresetKind::Iso3382),
    ] {
        for notes in [0, 1, 5, 20, 64] {
            for error in [false, true] {
                if let Overlay::WalkSetup(s) = &mut h.state_mut().state.overlay {
                    s.mics = std::iter::repeat_n(mics[0], n_mics).collect();
                    s.preset = preset;
                    s.relaxed = (0..notes)
                        .map(|n| Relaxed::Spacing {
                            wanted: 2.0,
                            got: 1.0,
                            n,
                        })
                        .collect();
                    s.error = error.then(|| ERROR.into());
                }
                frames(&mut h);
                let what = format!("{n_mics} mics, {preset:?}, {notes} notes");
                let now = drawn(&h, &texts);
                assert_eq!(*first.get_or_insert_with(|| now.clone()), now, "{what}");
                if error {
                    let r = at(&h, ERROR);
                    // The keys' line and the card's edge are under it.
                    assert!(r.bottom() + 30.0 <= LOW.y, "{what}: {r:?}");
                }
            }
        }
    }
}
