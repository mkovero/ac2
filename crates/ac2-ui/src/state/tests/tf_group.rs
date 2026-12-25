//! Reducer and scene tests of the transfer pane's group: it draws the measurement it shows,
//! that measurement's math traces and stored traces, and nothing of another measurement or
//! of Imported.

use super::*;
use ac2_proto::model::layout as wire;
use ac2_proto::model::{MathConfig, MathDomain, MathExpr, MathOp, Operand};
use ac2_scene::primitives::Viewport;
use ac2_scene::theme::Theme;

const SIZE: Viewport = Viewport::new(900.0, 500.0);

fn now() -> crate::scenes::Now {
    crate::scenes::Now {
        instant: Instant::now(),
        wall: WallNs(0),
    }
}

/// A stored transfer trace under `owner`.
fn owned(id: u32, owner: TraceOwner) -> TraceMeta {
    let mut t = stored(id, None, 2);
    t.edit.owner = owner;
    t
}

fn under(meas: u32) -> TraceOwner {
    TraceOwner::Meas { meas: MeasId(meas) }
}

/// Main L (1) and Delay tower (3) are transfer measurements; "L ÷ tower" (6) is a math
/// trace filed under Main L. t10, t13 are Main L's captures, t11 Delay tower's, t12 an
/// import.
fn two_groups() -> State {
    let mut s = four();
    s.measurements.push(meas(
        6,
        "L ÷ tower",
        MeasKind::Math {
            config: MathConfig::of(
                under(1),
                MathDomain::Transfer,
                MathExpr::Binary {
                    a: Operand::Meas { meas: MeasId(1) },
                    op: MathOp::Divide,
                    b: Operand::Meas { meas: MeasId(3) },
                },
            ),
        },
    ));
    s.traces = vec![
        owned(10, under(1)),
        owned(11, under(3)),
        owned(12, TraceOwner::Imported),
        owned(13, under(1)),
    ];
    s
}

fn trace_data(meta: &TraceMeta) -> ConnEvent {
    ConnEvent::Trace(
        Arc::new(TraceData {
            sweep_readings: None,
            ir_peak: None,
            phase_turns: None,
            peaks: Vec::new(),
            dynamics: None,
            level_steps: None,
            meta: meta.clone(),
            mag_db: vec![0.0; 4],
            phase_deg: None,
            coherence: None,
            group_delay_s: None,
            sweep: None,
            ir: None,
        }),
        Arc::new(GridDef::Log {
            ppo: 1,
            k_min: 0,
            k_max: 3,
        }),
    )
}

/// Live transfer frames of measurements `ids`.
pub(super) fn tf_frames(t: &mut T, ids: &[u32]) {
    use ac2_client::{Latest, TopicFrame};
    use ac2_proto::FrameData;
    let mut latest = Latest::default();
    for id in ids {
        let mut f = ac2_proto::samples::tf_frame();
        if let FrameData::Tf(tf) = &mut f.data {
            tf.meas = MeasId(*id);
            tf.meta.math = None;
        }
        let f = TopicFrame {
            topic: f.data.topic(),
            frame: Arc::new(f),
            received: Instant::now(),
            since_new: std::time::Duration::ZERO,
            age: Some(0.0),
            stale: false,
            broken: false,
        };
        latest.frames.insert(f.topic.to_string().into(), f);
    }
    let mut grids = std::collections::BTreeMap::new();
    let g = ac2_proto::samples::log_grid();
    grids.insert(g.id(), Arc::new(g));
    t.conn(ConnEvent::Data(Arc::new(crate::conn::DataSnapshot {
        latest,
        grids,
        drained: Instant::now(),
    })));
}

/// The state mirrored, every trace's data arrived, live frames of 1, 3 and 6.
fn loaded(s: State) -> T {
    let mut t = T::new();
    let traces = s.traces.clone();
    t.conn(mirror(s));
    for m in &traces {
        t.conn(trace_data(m));
    }
    tf_frames(&mut t, &[1, 3, 6]);
    t
}

/// The measurement whose group the transfer pane draws: the one it shows, or the owner of
/// the math trace it shows.
fn transfer_group(t: &T) -> Option<MeasId> {
    t.st.group_of_shown(t.st.kind_meas(PaneKind::Transfer))
}

fn legend(t: &T) -> Vec<String> {
    let mut v: Vec<String> = crate::scenes::transfer(
        &t.st,
        t.pane(PaneKind::Transfer),
        &Theme::dark(),
        SIZE,
        now(),
    )
    .legend
    .iter()
    .map(|e| e.name.clone())
    .collect();
    v.sort();
    v
}

/// The pane draws its measurement's group only: Main L's live curve, its math trace and
/// its two captures; neither Delay tower's capture nor the import. Choosing Delay tower
/// switches the whole set; selecting a capture of Main L leaves it (a child row moves no
/// pane).
#[test]
fn the_transfer_pane_draws_its_measurements_group_only() {
    let mut t = loaded(two_groups());
    t.st.apply(Msg::SelectMeas(MeasId(1)), &t.keys);
    assert_eq!(legend(&t), ["L ÷ tower", "Main L", "t10", "t13"]);
    assert_eq!(transfer_group(&t), Some(MeasId(1)));
    t.drop_meas(t.pane(PaneKind::Transfer), MeasId(3));
    assert_eq!(legend(&t), ["Delay tower", "t11"]);
    // A trace's row changes no pane; the focus goes to one that draws the trace's group.
    let pane = t.pane(PaneKind::Transfer);
    t.st.apply(Msg::SelectTrace(TraceId(13)), &t.keys);
    assert_eq!(t.st.group_of_shown(t.st.pane_meas(pane)), Some(MeasId(3)));
    t.st.apply(Msg::FocusPane(pane), &t.keys);
    assert_eq!(legend(&t), ["Delay tower", "t11"]);
    // The math trace shown on the pane draws its owner's group.
    t.drop_meas(t.pane(PaneKind::Transfer), MeasId(6));
    assert_eq!(transfer_group(&t), Some(MeasId(1)));
    assert_eq!(legend(&t), ["L ÷ tower", "Main L", "t10", "t13"]);
    // A hidden measurement leaves its live curve out; its group stays.
    t.st.apply(Msg::SelectMeas(MeasId(1)), &t.keys);
    let r = t.key("A");
    t.answer(&r);
    assert_eq!(legend(&t), ["L ÷ tower", "t10", "t13"]);
}

/// V only selects, as a child row's click does: stepping across the captures of Main L and
/// Delay tower moves no pane, changes what no pane shows and asks the daemon for nothing.
#[test]
fn v_steps_the_selection_and_moves_no_pane() {
    let mut t = loaded(two_groups());
    t.st.apply(Msg::SelectMeas(MeasId(1)), &t.keys);
    let layout = t.st.layout.clone();
    let mut seen = Vec::new();
    for key in [
        "V", "V", "V", "V", "V", "Shift+V", "Shift+V", "Alt+V", "Alt+V",
    ] {
        let out = t.key(key);
        assert!(out.is_empty(), "{key}: {out:?}");
        assert_eq!(t.st.layout, layout, "{key} moved a pane");
        assert!(!t.st.rig.due.own_panes_due, "{key} synced the layout");
        assert_eq!(transfer_group(&t), Some(MeasId(1)));
        seen.extend(t.st.rig.selected_trace);
    }
    assert!(seen.contains(&TraceId(10)), "{seen:?}");
    assert!(seen.contains(&TraceId(11)), "{seen:?}");
    // Delay tower's capture is selected while the pane keeps Main L's group.
    t.st.apply(Msg::SelectTrace(TraceId(10)), &t.keys);
    for _ in 0..6 {
        if t.st.rig.selected_trace == Some(TraceId(11)) {
            break;
        }
        t.key("V");
    }
    assert_eq!(t.st.rig.selected_trace, Some(TraceId(11)));
    assert_eq!(legend(&t), ["L ÷ tower", "Main L", "t10", "t13"]);
}

/// Deleting the selected trace selects the next one as a click on its row would: the
/// transfer pane keeps the group it draws (Delay tower's) while Main L's capture becomes
/// the selection, and the layout stays as it was, maximised or split.
#[test]
fn the_trace_selected_after_a_delete_moves_no_pane() {
    for maximised in [true, false] {
        let mut s = two_groups();
        s.traces[2].edit.visible = false;
        let mut t = loaded(s);
        t.drop_meas(t.st.layout.focus, MeasId(3));
        if maximised {
            t.key("W");
        }
        assert_eq!(t.st.layout.maximized, maximised);
        t.st.apply(Msg::SelectTrace(TraceId(11)), &t.keys);
        let layout = t.st.layout.clone();
        assert_eq!(transfer_group(&t), Some(MeasId(3)));
        assert!(t.key("Delete").is_empty());
        let out = t.key("Delete");
        assert!(
            matches!(
                out.as_slice(),
                [Request::Call {
                    cmd: Command::TraceDelete { trace: TraceId(11) },
                    ..
                }]
            ),
            "{out:?}"
        );
        assert_eq!(
            t.st.rig.selected_trace,
            Some(TraceId(13)),
            "the next shown trace"
        );
        assert_eq!(t.st.layout, layout, "maximised {maximised}");
        assert_eq!(transfer_group(&t), Some(MeasId(3)));
    }
}

/// An import shows on the transfer pane once moved under the pane's measurement.
#[test]
fn a_moved_import_joins_its_measurements_pane() {
    let mut t = loaded(two_groups());
    t.drop_meas(t.st.layout.focus, MeasId(3));
    assert_eq!(legend(&t), ["Delay tower", "t11"]);
    let mut s = two_groups();
    s.traces[2].edit.owner = under(3);
    let moved = s.traces[2].clone();
    t.conn(mirror(s));
    t.conn(trace_data(&moved));
    assert_eq!(legend(&t), ["Delay tower", "t11", "t12"]);
}

/// Average averages the shown stored traces of the pane's group, never another group's or an
/// import.
#[test]
fn average_takes_the_panes_group_only() {
    let mut t = loaded(two_groups());
    t.drop_meas(t.st.layout.focus, MeasId(1));
    let r =
        t.st.apply(Msg::Command(CommandId::Average), &t.keys.clone());
    let [
        Request::Call {
            cmd: Command::TraceAverage { traces, .. },
            ..
        },
    ] = r.as_slice()
    else {
        panic!("{r:?}")
    };
    assert_eq!(traces, &[TraceId(10), TraceId(13)]);
    // Delay tower's group holds one capture: nothing to average.
    t.drop_meas(t.st.layout.focus, MeasId(3));
    assert!(
        t.st.apply(Msg::Command(CommandId::Average), &t.keys.clone())
            .is_empty()
    );
}

/// With nothing of its group stored but shown traces under Imported, the pane says where
/// they are and how to bring them; in the title strip over the live curve.
#[test]
fn the_pane_points_at_imported_traces() {
    let mut s = daemon_state();
    s.traces = vec![owned(12, TraceOwner::Imported)];
    let mut t = loaded(s);
    let hint =
        t.st.empty_hint(t.pane(PaneKind::Transfer), &t.keys)
            .expect("hint");
    assert_eq!(
        hint.text,
        "1 trace under Imported is not on this pane — select it, then Move to measurement… (Shift+F2)"
    );
    assert_eq!(hint.place, HintPlace::Title);
    assert_eq!(legend(&t), ["Main L"]);
    // Its slot key is the pane's: none of the pane's traces is in slot 2.
    let mut hidden = owned(12, TraceOwner::Imported);
    hidden.edit.visible = false;
    hidden.edit.slot = Some(2);
    let mut s = daemon_state();
    s.traces = vec![hidden];
    t.conn(mirror(s));
    assert!(t.key("2").is_empty());
    assert_eq!(t.last_toast(), "slot 2: nothing of this pane");
    // Shown from the tree, it says why it does not appear.
    let r = t.st.apply(Msg::ToggleShown(TraceId(12)), &t.keys);
    assert!(
        matches!(
            r.as_slice(),
            [Request::Call { what, .. }] if what.ends_with("under Imported: Move to measurement… to see it")
        ),
        "{r:?}"
    );
    // Moved under Main L: drawn, and the hint is gone.
    let mut s = daemon_state();
    s.traces = vec![owned(12, under(1))];
    t.conn(mirror(s));
    assert_eq!(t.st.empty_hint(t.pane(PaneKind::Transfer), &t.keys), None);
    assert_eq!(legend(&t), ["Main L", "t12"]);
}

/// A sweep measurement's runs show on the transfer pane when the sweep is its measurement
/// (chosen with the pane's chip, or a run selected); the live measurement's group otherwise.
/// S there does not start the sweep: it runs from the sweep pane.
#[test]
fn a_sweeps_runs_show_when_the_sweep_is_the_panes() {
    let mut s = daemon_state();
    s.measurements.push(meas(
        5,
        "Sweep 1",
        MeasKind::Sweep {
            config: SweepConfig {
                reference_input: 0,
                measurement_inputs: vec![1],
                crosstalk_inputs: Vec::new(),
                outputs: vec![0],
                levels: vec![Dbfs(-50.0)],
                sweep: EssSpec::with_fades(Hz(20.0), Hz(20_000.0), Seconds(3.0)),
                repeats: 1,
                gate: None,
                tail: Some(Seconds(1.0)),
                lf_harmonics: ac2_proto::model::LfHarmonics::Standard,
                resolution: ac2_proto::model::Resolution::FortyEighth,
            },
        },
    ));
    let run = sweep_meta(20);
    s.traces = vec![run.clone()];
    let mut t = T::new();
    t.conn(mirror(s));
    // A sweep pane beside the grid, focused: the sweep selected in the list goes there.
    t.go(PaneKind::Distortion);
    let (data, grid) = sweep_data(20);
    t.conn(ConnEvent::Trace(data, grid));
    tf_frames(&mut t, &[1]);
    // Selecting the sweep in the list leaves the transfer pane on the live measurement.
    t.st.apply(Msg::SelectMeas(MeasId(5)), &t.keys);
    assert_eq!(
        t.st.kind_meas(PaneKind::Transfer).map(|m| m.id),
        Some(MeasId(1))
    );
    assert_eq!(legend(&t), ["Main L"]);
    t.drop_meas(t.pane(PaneKind::Transfer), MeasId(5));
    assert_eq!(legend(&t), [run.edit.name.as_str()]);
    // The IR keys keep a transfer measurement: the IR view's.
    assert_eq!(
        crate::scenes::focus_tf(&t.st).map(|m| m.id),
        Some(MeasId(1))
    );
    assert!(t.key("S").is_empty());
    t.drop_meas(t.pane(PaneKind::Transfer), MeasId(1));
    assert_eq!(legend(&t), ["Main L"]);
    // A run's row only selects it: the pane keeps Main L.
    t.st.apply(Msg::SelectTrace(TraceId(20)), &t.keys);
    assert_eq!(t.st.rig.selected_trace, Some(TraceId(20)));
    assert_eq!(legend(&t), ["Main L"]);
}

/// The legend's `name · tags` lines, sorted.
fn legend_text(t: &T) -> Vec<String> {
    let mut v: Vec<String> = crate::scenes::transfer(
        &t.st,
        t.pane(PaneKind::Transfer),
        &Theme::dark(),
        SIZE,
        now(),
    )
    .legend
    .iter()
    .map(|e| {
        let mut s = e.name.clone();
        for tag in &e.tags {
            s.push_str(" · ");
            s.push_str(tag);
        }
        s
    })
    .collect();
    v.sort();
    v
}

fn tree_detail(t: &T, key: ac2_scene::meas_list::TreeKey) -> String {
    t.st.tree_rows()
        .into_iter()
        .find(|r| r.key == key)
        .map(|r| r.details[0].clone())
        .expect("row")
}

/// The labels of the compare chooser open now.
fn chooser(t: &T) -> (String, Vec<String>) {
    match &t.st.overlay {
        Overlay::Choose(c) => (
            c.title.clone(),
            // Whether a target is on screen depends on what the selection put there.
            c.choices
                .iter()
                .map(|c| c.label.replace(" · on screen", ""))
                .collect(),
        ),
        o => panic!("no chooser: {o:?}"),
    }
}

/// Entries `with` behind pane `p`'s lead, as C's ticks or a stored layout put them.
fn draw_with(t: &mut T, p: PaneId, with: &[EntryRef]) {
    let picks: Vec<Pick> = with.iter().map(|w| Pick::here(*w)).collect();
    t.st.layout.view_mut(p).expect("the pane").with = With::of(&picks);
}

/// C opens the focused graph pane's tick list: its lead first, then each other measurement
/// the pane's kind draws, with what it brings, and no daemon call. Enter ticks Delay tower:
/// its live curve and capture draw behind Main L, tagged `cmp` in the legend and the tree,
/// and the list stays open; the pane's layout keeps it. Enter again unticks. Average still
/// takes the lead's group only; Clear compare drops what is ticked. On an SPL pane C says
/// that a pane shows one source.
#[test]
fn c_ticks_measurements_into_the_focused_pane() {
    use ac2_scene::meas_list::TreeKey;
    let mut t = loaded(two_groups());
    let pane = t.pane(PaneKind::Transfer);
    t.drop_meas(pane, MeasId(1));
    let before = legend(&t);
    t.st.layout.set_focus(pane);
    assert!(
        t.key("C").is_empty(),
        "a pane edit: nothing is asked of the daemon"
    );
    let (title, rows) = chooser(&t);
    assert_eq!(title, format!("Draw in {}", t.st.pane_title(pane)));
    assert!(rows[0].starts_with("\u{2713} Main L"), "{rows:?}");
    assert!(rows[0].ends_with(" \u{b7} lead"), "{rows:?}");
    let tower = rows
        .iter()
        .position(|r| r.starts_with("  Delay tower \u{b7} live + 1 trace"))
        .expect("Delay tower offered");
    assert!(
        rows.iter().all(|r| !r.contains("L \u{f7} tower")),
        "math comes with Main L"
    );
    for _ in 0..tower {
        t.key("Down");
    }
    t.key("Enter");
    assert_eq!(t.last_toast(), "Delay tower drawn in this pane (cmp)");
    assert!(chooser(&t).1[tower].starts_with("\u{2713} Delay tower"));
    t.key("Escape");
    assert_eq!(t.st.overlay, Overlay::None);
    let tagged: Vec<String> = legend_text(&t)
        .into_iter()
        .filter(|s| s.contains("cmp"))
        .collect();
    assert_eq!(tagged.len(), 2, "{tagged:?}");
    assert!(
        tagged[0].starts_with("Delay tower \u{b7} cmp"),
        "{tagged:?}"
    );
    assert!(tagged[1].starts_with("t11 \u{b7} cmp"), "{tagged:?}");
    assert!(tree_detail(&t, TreeKey::Meas(MeasId(3))).ends_with(" \u{b7} cmp"));
    let stored = t.st.pane_layout();
    assert_eq!(
        stored.panes().iter().find_map(|p| match &p.content {
            wire::PaneContent::Curves { entries } if entries.len() == 2 => Some(entries[1].what),
            _ => None,
        }),
        Some(EntryRef::Group { meas: MeasId(3) })
    );
    // Ticking is an overlay: Average takes the lead's own traces.
    t.st.apply(Msg::SelectMeas(MeasId(1)), &t.keys);
    let r =
        t.st.apply(Msg::Command(CommandId::Average), &t.keys.clone());
    assert!(
        matches!(
            r.as_slice(),
            [Request::Call { cmd: Command::TraceAverage { traces, .. }, .. }]
                if traces == &[TraceId(10), TraceId(13)]
        ),
        "{r:?}"
    );
    // Enter on a ticked row unticks it.
    t.st.layout.set_focus(pane);
    t.key("C");
    for _ in 0..tower {
        t.key("Down");
    }
    t.key("Enter");
    assert_eq!(t.last_toast(), "Delay tower: no longer drawn in this pane");
    t.key("Escape");
    assert_eq!(legend(&t), before);
    // Clear compare from the palette drops every entry, on the focused pane only.
    draw_with(&mut t, pane, &[EntryRef::Group { meas: MeasId(3) }]);
    t.key("Ctrl+K");
    t.text("clear compare");
    t.key("Enter");
    assert_eq!(t.last_toast(), "Main L: compare cleared, 1 curve");
    assert_eq!(legend(&t), before);
    assert!(t.st.layout.view(pane).is_some_and(|v| v.with.is_empty()));
}

/// C on an SPL pane says it shows one source: a meter is read side by side, never drawn
/// over another.
#[test]
fn c_on_an_spl_pane_says_one_source() {
    let mut t = loaded(with_spl());
    let spl = t.pane(PaneKind::Spl);
    t.st.layout.set_focus(spl);
    t.key("C");
    assert_eq!(t.st.overlay, Overlay::None);
    assert_eq!(t.last_toast(), ac2_scene::meas_list::ONE_SOURCE);
}

/// What a pane draws behind its lead is the pane's: a trace entry the daemon deleted
/// leaves it, the rest stays.
#[test]
fn a_deleted_trace_leaves_the_pane_that_drew_it() {
    let s = two_groups();
    let mut t = loaded(s.clone());
    let pane = t.pane(PaneKind::Transfer);
    t.drop_meas(pane, MeasId(1));
    draw_with(
        &mut t,
        pane,
        &[
            EntryRef::Trace { trace: TraceId(11) },
            EntryRef::Live { meas: MeasId(3) },
        ],
    );
    let tagged = |t: &T| -> Vec<String> {
        legend_text(t)
            .into_iter()
            .filter(|s| s.contains("cmp"))
            .collect()
    };
    assert_eq!(tagged(&t).len(), 2, "{:?}", tagged(&t));
    let mut s = s;
    s.traces.retain(|x| x.id != TraceId(11));
    t.conn(mirror(s));
    let left = tagged(&t);
    assert_eq!(left.len(), 1, "{left:?}");
    assert!(left[0].starts_with("Delay tower \u{b7} cmp"), "{left:?}");
    assert_eq!(
        t.st.layout.view(pane).map(|v| v.with.as_slice().to_vec()),
        Some(vec![Pick::here(EntryRef::Live { meas: MeasId(3) })])
    );
}

/// Plain C is compare now: the comparison cursor is on the palette only.
#[test]
fn the_cursor_is_on_the_palette_not_c() {
    let mut t = loaded(two_groups());
    t.st.apply(Msg::SelectMeas(MeasId(1)), &t.keys);
    t.key("C");
    assert_eq!(t.st.view.cursor_hz, None);
    t.key("Escape");
    t.key("Ctrl+K");
    t.text("comparison cursor");
    t.key("Enter");
    assert!(t.st.view.cursor_hz.is_some());
}

/// A stopped transfer measurement keeps its last curve, tagged `stopped` as a stopped
/// spectrum is, in each of the magnitude, phase and coherence views (so in the transfer
/// stack); hiding it is A's. Started again, the tag goes.
#[test]
fn a_stopped_transfer_measurement_keeps_its_curve_tagged() {
    let mut s = four();
    s.traces = vec![owned(10, under(1))];
    s.traces[0].edit.slot = Some(1);
    let mut t = loaded(s.clone());
    t.st.apply(Msg::SelectMeas(MeasId(1)), &t.keys);
    let pane = t.pane(PaneKind::Transfer);
    let main = |t: &T| {
        crate::scenes::transfer(&t.st, pane, &Theme::dark(), SIZE, now())
            .legend
            .into_iter()
            .find(|e| e.name == "Main L")
            .map(|e| e.tags.contains(&"stopped".to_owned()))
    };
    assert_eq!(legend(&t), ["Main L", "t10"]);
    assert_eq!(main(&t), Some(false));

    s.measurements[1].running = false;
    t.conn(mirror(s.clone()));
    for _ in 0..3 {
        assert!(t.st.layout.view(pane).is_some_and(|v| !v.shows_ir()));
        assert_eq!(legend(&t), ["Main L", "t10"]);
        assert_eq!(main(&t), Some(true));
        let caption = t.st.pane_caption(pane).unwrap_or_default();
        assert!(!caption.contains("stopped"), "{caption}");
        t.st.layout.set_focus(pane);
        t.key("G");
    }
    // Hidden only when the operator says so.
    for _ in 0..3 {
        t.key("Shift+G");
    }
    t.st.apply(Msg::SelectMeas(MeasId(1)), &t.keys);
    let r = t.key("A");
    t.answer(&r);
    assert_eq!(legend(&t), ["t10"]);
    let r = t.key("A");
    t.answer(&r);

    s.measurements[1].running = true;
    t.conn(mirror(s));
    assert_eq!(main(&t), Some(false));
}

/// A click on a transfer legend row selects that row's curve, wherever it comes from —
/// a capture of the group, its math trace, a compared measurement, another measurement's
/// compared capture —
/// the list marks it (a live curve: its measurement's row), the pane keeps its group, and A hides exactly that curve.
#[test]
fn a_legend_row_click_selects_its_curve_for_a() {
    use ac2_scene::meas_list::{Mark, TreeKey};
    use ac2_scene::trace::TraceKey;
    let mut t = loaded(two_groups());
    t.st.apply(Msg::SelectMeas(MeasId(1)), &t.keys);
    let pane = t.pane(PaneKind::Transfer);
    draw_with(
        &mut t,
        pane,
        &[
            EntryRef::Live { meas: MeasId(3) },
            EntryRef::Trace { trace: TraceId(11) },
        ],
    );
    // The click as the pane makes it: the scene's row under the pointer.
    let click = |t: &mut T, name: &str| {
        let s = crate::scenes::transfer(&t.st, pane, &Theme::dark(), SIZE, now());
        let i = s.legend.iter().position(|e| e.name == name).expect(name);
        let r = s
            .legend_hits
            .iter()
            .find(|h| h.key == s.legend[i].key)
            .expect("row shown")
            .rect;
        let key =
            ac2_scene::legend::hit_at(&s.legend_hits, r.x + 4.0, r.y + r.h / 2.0).expect("hit");
        t.st.apply(Msg::LegendPick(pane, key), &t.keys);
        key
    };
    let active = |t: &T| {
        t.st.tree_rows()
            .into_iter()
            .filter(|r| r.mark == Mark::Active)
            .map(|r| r.key)
            .collect::<Vec<_>>()
    };
    for (name, key, row) in [
        (
            "t13",
            TraceKey::Stored(TraceId(13)),
            TreeKey::Trace(TraceId(13)),
        ),
        (
            "t11",
            TraceKey::Stored(TraceId(11)),
            TreeKey::Trace(TraceId(11)),
        ),
        (
            "L ÷ tower",
            TraceKey::Live(MeasId(6)),
            TreeKey::Math(MeasId(6)),
        ),
        (
            "Delay tower",
            TraceKey::Live(MeasId(3)),
            TreeKey::Live(MeasId(3)),
        ),
        (
            "Main L",
            TraceKey::Live(MeasId(1)),
            TreeKey::Live(MeasId(1)),
        ),
    ] {
        assert_eq!(click(&mut t, name), key);
        match key {
            TraceKey::Stored(id) => assert_eq!(t.st.rig.selected_trace, Some(id)),
            TraceKey::Live(id) => {
                assert_eq!(
                    (t.st.rig.selected, t.st.rig.selected_trace),
                    (Some(id), None)
                );
            }
        }
        assert!(active(&t).contains(&row), "{name}: {:?}", active(&t));
        assert_eq!(transfer_group(&t), Some(MeasId(1)), "{name}");
        assert_eq!(t.st.layout.focus, pane);
    }
    // A on a compared measurement picked in the legend hides it there.
    click(&mut t, "Delay tower");
    let r = t.key("A");
    t.answer(&r);
    assert!(
        t.last_toast().starts_with("Delay tower hidden"),
        "{}",
        t.last_toast()
    );
    assert!(!legend(&t).contains(&"Delay tower".to_owned()));
    let r = t.key("A");
    t.answer(&r);
    assert!(legend(&t).contains(&"Delay tower".to_owned()));
    // A on a compared capture picked in the legend asks the daemon to hide that trace.
    click(&mut t, "t11");
    let r = t.key("A");
    assert!(
        matches!(
            r.as_slice(),
            [Request::Call { cmd: Command::TraceUpdate { trace: TraceId(11), edit }, .. }]
                if !edit.visible
        ),
        "{r:?}"
    );
}
