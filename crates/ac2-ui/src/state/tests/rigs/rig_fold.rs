//! The measurement list as a tree rooted at the rig shown and the rigs paired with it: one
//! rig is a root too, a rig's branch folds, Tab skips a folded rig's rows, and the fold is
//! remembered by rig id.

use super::*;
use ac2_scene::meas_list::TreeKey;

/// The rows of rig `rig` in the list as drawn.
fn rows_of(t: &mut T, rig: RigId) -> Vec<ac2_scene::meas_list::TreeRow> {
    t.st.list_rows(std::time::Instant::now())
        .into_iter()
        .filter(|(r, _)| *r == rig)
        .map(|(_, row)| row)
        .collect()
}

/// With one rig connected the list is still rooted at it: its heading first, with a fold
/// arrow, and every row of its own a level under it.
#[test]
fn one_rig_is_the_root_of_its_rows() {
    let mut t = T::new();
    let rows = t.st.list_rows(std::time::Instant::now());
    let (rig, head) = &rows[0];
    assert_eq!((*rig, head.key), (RIG, TreeKey::RigName(RIG)));
    assert_eq!((head.depth, head.collapsed), (0, Some(false)));
    let own = t.st.tree_rows();
    assert_eq!(rows.len(), own.len() + 1);
    for ((_, listed), own) in rows[1..].iter().zip(&own) {
        assert_eq!(listed.key, own.key);
        assert_eq!(listed.depth, own.depth + 1, "{listed:?}");
    }
}

/// The arrow on pupu's heading folds its branch: only the heading is listed, saying how
/// many measurements and traces it hides; the shown rig's rows stay. Again, and it unfolds.
#[test]
fn a_rigs_arrow_folds_its_branch() {
    let (mut t, _) = two_lists();
    let open = rows_of(&mut t, PUPU).len();
    assert!(open > 1, "pupu lists its rows");
    let shown = rows_of(&mut t, RIG);
    t.st.prefs_dirty = false;
    t.st.apply(Msg::FoldRig(PUPU), &t.keys);
    assert!(t.st.prefs_dirty, "the fold is saved");
    let folded = rows_of(&mut t, PUPU);
    assert_eq!(folded.len(), 1, "{folded:?}");
    assert_eq!(folded[0].collapsed, Some(true));
    let n = pupu(&t).daemon().expect("mirrored").measurements.len();
    assert!(
        folded[0].details[0].starts_with(&format!("48 kHz UNKNOWN · {n} measurements · ")),
        "{:?}",
        folded[0].details
    );
    assert!(folded[0].details[0].ends_with(" · folded"));
    assert_eq!(rows_of(&mut t, RIG), shown, "the shown rig's rows stay");
    assert_eq!(t.st.active(), RIG, "folding shows no other rig");
    t.st.apply(Msg::FoldRig(PUPU), &t.keys);
    assert_eq!(rows_of(&mut t, PUPU).len(), open);
}

/// Tab skips a folded rig's rows: with pupu folded it wraps within the rig shown; with the
/// rig shown folded it goes on to pupu's rows.
#[test]
fn tab_skips_a_folded_rig() {
    let (mut t, _) = two_lists();
    let rows = t.st.tree_rows().len();
    t.st.apply(Msg::FoldRig(PUPU), &t.keys);
    for _ in 0..rows + 2 {
        t.key("Tab");
        assert_eq!(
            t.st.active(),
            RIG,
            "pupu folded: Tab stays on the rig shown"
        );
    }
    t.st.apply(Msg::FoldRig(PUPU), &t.keys);
    t.st.apply(Msg::FoldRig(RIG), &t.keys);
    // What the step onto pupu's row asks (its measurement's panes stored) is pupu's.
    let tab = Chord::parse("Tab").expect("Tab");
    t.st.update(Msg::Key(tab), &t.keys);
    assert_eq!(
        t.st.active(),
        PUPU,
        "the rig shown folded: Tab goes on to pupu"
    );
    assert!(t.st.rig.selected.is_some() || t.st.live_row_selected());
}

/// The fold is kept in the prefs by rig id: the file written and read back folds the same
/// rig and leaves the other unfolded, in a fresh app too.
#[test]
fn a_rigs_fold_survives_a_restart() {
    let (mut t, _) = two_lists();
    t.st.apply(Msg::FoldRig(PUPU), &t.keys);
    let text = t.st.prefs.to_toml();
    let back = crate::prefs::UiPrefs::from_toml(&text).expect("parses");
    let (mut fresh, _) = two_lists();
    fresh.st.prefs = back;
    assert_eq!(rows_of(&mut fresh, PUPU).len(), 1, "pupu still folded");
    assert!(rows_of(&mut fresh, RIG).len() > 1, "the other not");
}

/// A row of pupu still drags onto a pane when pupu's branch was folded and unfolded, and
/// a root is no row to drag.
#[test]
fn rows_of_a_rig_drag_from_the_tree() {
    let (mut t, p) = two_lists();
    t.st.apply(Msg::FoldRig(PUPU), &t.keys);
    t.st.apply(Msg::FoldRig(PUPU), &t.keys);
    drop_pupu(&mut t, p);
    let v = *t.st.layout.view(p).expect("pane");
    assert_eq!((v.rig, v.meas), (PaneRig::Rig(PUPU), Some(MeasId(2))));
    assert!(TreeKey::RigName(PUPU).is_heading());
}

/// A click on another rig's row switches to that rig first, then selects the row there; a
/// window open refuses the switch and selects nothing. The row's measurement, with no panes
/// of its own, gets the pane a new one of its kind does as the whole screen — none of the
/// panes of the rig shown before is kept beside it — and that rig's daemon is sent it as
/// the measurement's layout.
#[test]
fn a_click_on_another_rigs_row_switches_rig_first() {
    let (mut t, _) = two_lists();
    let click = Msg::OnRig(PUPU, Box::new(Msg::SelectMeas(MeasId(2))));
    t.st.overlay = Overlay::Help;
    t.st.update(click.clone(), &t.keys);
    assert_eq!(t.st.active(), RIG, "refused with a window open");
    t.st.overlay = Overlay::None;
    let before = t.st.visible_panes();
    assert!(before.len() > 1, "the first rig's grid");
    let r = t.st.update(click.clone(), &t.keys);
    assert_eq!(t.st.active(), PUPU);
    assert_eq!(t.st.rig.selected, Some(MeasId(2)));
    let after = t.st.visible_panes();
    let [new] = after[..] else {
        panic!("its one pane alone: {after:?}")
    };
    assert!(!before.contains(&new));
    assert_eq!(t.st.layout.focus, new);
    assert_eq!(t.st.layout.kind(new), PaneKind::Spectrum);
    assert_eq!(t.st.layout.view(new).map(|v| t.st.pane_rig(v)), Some(PUPU));
    assert_eq!(
        t.st.pane_meas(new).map(|m| m.config.name.clone()),
        Some("Pupu sub".into())
    );
    let sent: Vec<(RigId, MeasId)> = r
        .iter()
        .filter_map(|(rig, q)| match q {
            Request::Call {
                cmd: Command::MeasLayout { meas, .. },
                ..
            } => Some((*rig, *meas)),
            _ => None,
        })
        .collect();
    assert_eq!(sent, [(PUPU, MeasId(2))]);
    // The row again: on screen, nothing more.
    t.st.update(click, &t.keys);
    assert_eq!(t.st.visible_panes(), after);
}

/// Tab past the last row of the shown rig's list goes on to the next rig's first row,
/// switching to that rig; Shift+Tab back past the first row returns to the last row before.
/// With a window open it wraps within the rig shown.
#[test]
fn tab_steps_on_into_the_next_rigs_list() {
    let (mut t, _) = two_lists();
    let rows = t.st.tree_rows().len();
    // What the step onto pupu's row asks (its measurement's panes stored) is pupu's.
    let tab = |t: &mut T, s: &str| {
        let c = Chord::parse(s).expect(s);
        t.st.update(Msg::Key(c), &t.keys);
    };
    for _ in 0..rows + 2 {
        if t.st.active() == PUPU {
            break;
        }
        tab(&mut t, "Tab");
    }
    assert_eq!(t.st.active(), PUPU, "Tab went on to pupu's list");
    assert!(t.st.rig.selected.is_some() || t.st.live_row_selected());
    tab(&mut t, "Shift+Tab");
    assert_eq!(t.st.active(), RIG, "Shift+Tab came back");
    t.st.overlay = Overlay::Help;
    for _ in 0..rows + 2 {
        t.st.apply(Msg::Command(crate::keys::CommandId::NextInTree), &t.keys);
    }
    assert_eq!(t.st.active(), RIG, "a window open: within the rig shown");
}

/// An app with nothing saved, started with prefs `prefs`: on the rig shown, paired with
/// pupu, both mirrored, nothing unfolded for it.
fn started(prefs: crate::prefs::UiPrefs) -> T {
    let mut t = T::fresh();
    t.st.set_prefs(prefs);
    t.connect(paired(with_spl()));
    let slot = t.st.add_rig("pupu".into(), None, None);
    to(
        &mut t,
        RigId(u64::from(slot)),
        ConnEvent::Connected {
            target: "pupu".into(),
            server: "ac2d test".into(),
            client_id: ClientId("c2".into()),
            rig_id: PUPU,
            name: "pupu".into(),
        },
    );
    let mut s = with_spl();
    s.measurements[0].config.name = "Pupu main".into();
    to(&mut t, PUPU, mirror(s));
    t
}

/// The prefs of `t` as its file says them.
fn reread(t: &T) -> crate::prefs::UiPrefs {
    crate::prefs::UiPrefs::from_toml(&t.st.prefs.to_toml()).expect("parses")
}

/// With nothing saved every branch starts folded: each rig, the one shown too, every group
/// under them, and the Inputs list.
#[test]
fn the_whole_tree_starts_folded() {
    let mut t = started(crate::prefs::UiPrefs::default());
    assert!(t.st.inputs_folded());
    for rig in [RIG, PUPU] {
        assert_eq!(rows_of(&mut t, rig).len(), 1, "its heading alone");
        t.st.apply(Msg::FoldRig(rig), &t.keys);
        let rows = rows_of(&mut t, rig);
        assert!(rows.len() > 1);
        let mut folds = rows[1..].iter().filter_map(|r| r.collapsed);
        assert!(folds.all(|folded| folded), "{rows:?}");
    }
    // Shown, a rig's branch stays as it was.
    t.st.apply(Msg::FoldRig(PUPU), &t.keys);
    t.st.update(Msg::ShowRig(PUPU), &t.keys);
    assert_eq!(t.st.active(), PUPU);
    assert_eq!(rows_of(&mut t, PUPU).len(), 1, "shown and still folded");
    assert!(rows_of(&mut t, RIG).len() > 1, "left and still unfolded");
}

/// What the operator unfolded stays so through a rig switch and a restart, each rig's
/// measurements its own, and the rest stays folded.
#[test]
fn what_is_unfolded_survives_a_switch_and_a_restart() {
    let mut t = started(crate::prefs::UiPrefs::default());
    let main = TraceOwner::Meas { meas: MeasId(1) };
    let sub = TraceOwner::Meas { meas: MeasId(2) };
    t.st.apply(Msg::FoldInputs, &t.keys);
    t.st.apply(Msg::FoldRig(RIG), &t.keys);
    t.st.apply(Msg::ToggleGroup(sub), &t.keys);
    t.st.update(Msg::ShowRig(PUPU), &t.keys);
    t.st.apply(Msg::FoldRig(PUPU), &t.keys);
    t.st.apply(Msg::ToggleGroup(main), &t.keys);
    t.st.update(Msg::ShowRig(RIG), &t.keys);
    let open = |t: &T, rig| {
        let r = t.st.rigs().find(|r| r.id == rig).expect("held");
        r.unfolded.clone()
    };
    assert_eq!(
        (open(&t, RIG), open(&t, PUPU)),
        ([sub].into(), [main].into())
    );

    let mut fresh = started(reread(&t));
    assert!(!fresh.st.inputs_folded());
    assert_eq!(
        (open(&fresh, RIG), open(&fresh, PUPU)),
        ([sub].into(), [main].into())
    );
    assert_eq!(rows_of(&mut fresh, RIG), rows_of(&mut t, RIG));
    assert_eq!(rows_of(&mut fresh, PUPU), rows_of(&mut t, PUPU));

    // Folded again, that is what the next start finds.
    fresh.st.apply(Msg::ToggleGroup(sub), &fresh.keys);
    fresh.st.apply(Msg::FoldRig(RIG), &fresh.keys);
    let again = started(reread(&fresh));
    assert!(open(&again, RIG).is_empty() && again.st.rig_folded(RIG));
    assert_eq!(open(&again, PUPU), [main].into());
}

/// The palette searches pupu's rows inside a folded measurement too: folding pupu's
/// measurement hides its live row from the list, never from the palette.
#[test]
fn the_palette_finds_rows_of_another_rigs_folded_measurement() {
    use ac2_proto::model::TraceOwner;
    let (mut t, _) = two_lists();
    let id = pupu(&t).daemon().expect("mirrored").measurements[0].id;
    let live = TreeKey::Live(id);
    assert!(rows_of(&mut t, PUPU).iter().any(|r| r.key == live));
    let fold = Msg::ToggleGroup(TraceOwner::Meas { meas: id });
    t.st.update(Msg::OnRig(PUPU, Box::new(fold)), &t.keys);
    assert!(
        !rows_of(&mut t, PUPU).iter().any(|r| r.key == live),
        "folded in the list"
    );
    let found = t.st.palette_rows();
    let row = found
        .iter()
        .find(|r| r.rig == PUPU && r.key == live)
        .expect("the palette finds it");
    assert_eq!(row.title(), "Measurement · Pupu sub (live) · pupu");
    assert!(
        found
            .iter()
            .any(|r| r.rig == PUPU && r.title() == "Measurement · Pupu sub · pupu"),
        "the measurement by its name: {found:?}"
    );
    assert!(t.st.palette_unsearched().is_empty(), "pupu is searched");
}

/// Rig `rig`'s branch lists row `key`, marked as the one the keys act on, and the list
/// scrolls to it.
fn shows(t: &mut T, rig: RigId, key: TreeKey) -> bool {
    use ac2_scene::meas_list::Mark;
    let rows = rows_of(t, rig);
    t.st.tree_reveal && rows.iter().any(|r| r.key == key && r.mark == Mark::Active)
}

/// The whole tree folded and `query` picked in the palette with Enter.
fn found(query: &str) -> T {
    let mut t = started(crate::prefs::UiPrefs::default());
    t.remirror(|s| s.traces = vec![stored(5, None, 0)]);
    t.key("Ctrl+K");
    t.text(query);
    let enter = Chord::parse("Enter").expect("Enter");
    t.st.update(Msg::Key(enter), &t.keys);
    t
}

/// A row picked in the palette is on screen in the folded tree: its rig unfolds, its group
/// too when the row is inside it, and the list scrolls to it; the rest stays folded. The
/// same for another rig's row.
#[test]
fn a_row_picked_in_the_palette_unfolds_to_it() {
    let sub = TraceOwner::Meas { meas: MeasId(2) };
    let mut t = found("Sub live");
    assert!(shows(&mut t, RIG, TreeKey::Live(MeasId(2))));
    assert_eq!(t.st.rig.unfolded, [sub].into(), "its group alone");
    assert!(t.st.rig_folded(PUPU));

    let mut t = found("t5");
    assert!(shows(&mut t, RIG, TreeKey::Trace(TraceId(5))));

    // A measurement's own row shows with its group folded.
    let mut t = found("FOH SPL");
    assert!(shows(&mut t, RIG, TreeKey::Meas(MeasId(4))));
    assert!(t.st.rig.unfolded.is_empty());

    let mut t = found("Pupu main live");
    assert_eq!(t.st.active(), PUPU);
    assert!(shows(&mut t, PUPU, TreeKey::Live(MeasId(2))));
    assert!(t.st.rig_folded(RIG));
}

/// The selected trace picked in the palette again stays selected and is shown, where a
/// second click on its row lets it go.
#[test]
fn the_selected_trace_picked_again_is_shown() {
    let mut t = found("t5");
    t.st.apply(Msg::FoldRig(RIG), &t.keys);
    t.st.tree_reveal = false;
    t.key("Ctrl+K");
    t.text("t5");
    t.key("Enter");
    assert!(shows(&mut t, RIG, TreeKey::Trace(TraceId(5))));
}

/// Every other way to select a row from outside the list shows it too: a trace key, the
/// key back to the live measurement, a legend row, a stimulus chip.
#[test]
fn a_row_selected_from_outside_the_list_unfolds_to_it() {
    use crate::keys::CommandId as C;
    let folded = || {
        let mut t = started(crate::prefs::UiPrefs::default());
        t.remirror(|s| s.traces = vec![stored(5, None, 0)]);
        t.st.tree_reveal = false;
        t
    };
    let trace = TreeKey::Trace(TraceId(5));
    let mut t = folded();
    t.st.apply(Msg::Command(C::NextTrace), &t.keys);
    assert!(shows(&mut t, RIG, trace), "the trace key");
    t.st.apply(Msg::FoldRig(RIG), &t.keys);
    t.st.tree_reveal = false;
    t.st.apply(Msg::Command(C::SelectLive), &t.keys);
    let m = t.st.rig.selected.expect("a measurement");
    assert!(shows(&mut t, RIG, TreeKey::Meas(m)), "the live key");

    let mut t = folded();
    let key = ac2_scene::trace::TraceKey::Stored(TraceId(5));
    t.st.apply(Msg::LegendPick(t.st.layout.focus, key), &t.keys);
    assert!(shows(&mut t, RIG, trace), "a legend row");

    let mut t = folded();
    let meas = MeasId(4);
    t.st.chip_clicked(ac2_proto::model::GenKey::Meas { meas });
    assert!(shows(&mut t, RIG, TreeKey::Meas(meas)), "a stimulus chip");
}

/// Fold/unfold measurement with the rig folded unfolds down to the selected measurement's
/// group, one unfolded before included; again, and it folds the group alone.
#[test]
fn fold_measurement_under_a_folded_rig_unfolds_to_it() {
    use crate::keys::CommandId as C;
    let sub = TraceOwner::Meas { meas: MeasId(2) };
    for open in [false, true] {
        let mut t = started(crate::prefs::UiPrefs::default());
        t.st.rig.selected = Some(MeasId(2));
        if open {
            t.st.apply(Msg::ToggleGroup(sub), &t.keys);
        }
        let live = |t: &mut T| {
            let rows = rows_of(t, RIG);
            rows.iter().any(|r| r.key == TreeKey::Live(MeasId(2)))
        };
        t.st.apply(Msg::Command(C::ToggleGroup), &t.keys);
        assert!(live(&mut t), "unfolded, {open}");
        t.st.apply(Msg::Command(C::ToggleGroup), &t.keys);
        assert!(!live(&mut t), "folded again, {open}");
        assert!(!t.st.rig_folded(RIG), "the rig stays unfolded");
    }
}

/// The sidebar's hint on capturing is for a list with no trace: one in a folded group or a
/// folded branch, another rig's too, is a trace.
#[test]
fn a_folded_trace_is_still_in_the_list() {
    let none = started(crate::prefs::UiPrefs::default());
    assert!(!none.st.lists_a_trace());

    let mut t = started(crate::prefs::UiPrefs::default());
    t.remirror(|s| s.traces = vec![stored(5, None, 0)]);
    assert!(t.st.rig_folded(RIG));
    assert!(t.st.lists_a_trace(), "under a folded branch");
    t.st.apply(Msg::FoldRig(RIG), &t.keys);
    assert!(t.st.lists_a_trace(), "in a folded group");

    let mut t = started(crate::prefs::UiPrefs::default());
    let mut s = with_spl();
    s.traces = vec![stored(5, None, 0)];
    to(&mut t, PUPU, mirror(s));
    assert!(t.st.rig_folded(PUPU));
    assert!(t.st.lists_a_trace(), "the other rig's");
}
