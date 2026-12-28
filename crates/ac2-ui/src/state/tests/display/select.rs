//! Reducer tests of selection and drops: what a row dropped or selected changes, and
//! hiding and showing the selected measurement.

use super::*;

/// A measurement's row dropped on the focused pane puts it there, the pane turning into the
/// kind of pane the measurement belongs in, maximised or not; every other pane keeps what it
/// shows.
#[test]
fn a_row_dropped_on_the_focused_pane_turns_it_into_its_kind() {
    for maximised in [true, false] {
        let mut t = T::new();
        let mut s = four();
        s.measurements.push(meas(5, "FOH SPL", spl_meter()));
        t.conn(mirror(s));
        if maximised {
            t.key("W");
        }
        assert_eq!(t.st.layout.maximized, maximised);
        let f = t.st.layout.focus;
        let others = |t: &T| {
            let l = &t.st.layout;
            l.views
                .iter()
                .filter(|(id, _)| **id != l.focus)
                .map(|(id, v)| (*id, *v))
                .collect::<Vec<_>>()
        };
        let before = others(&t);
        let shows = |t: &T, p: PaneKind, id: u32| {
            assert_eq!(t.st.layout.focus, f, "maximised {maximised}");
            assert_eq!(t.focus_kind(), p, "maximised {maximised}");
            assert_eq!(t.st.pane_meas(f).map(|m| m.id), Some(MeasId(id)));
            assert_eq!(t.st.layout.maximized, maximised);
            assert_eq!(others(t), before);
            if maximised {
                assert_eq!(t.visible(), [p]);
            }
        };
        // An RTA: the focused transfer pane turns into a spectrum / RTA pane.
        t.drop_meas(t.st.layout.focus, MeasId(4));
        shows(&t, PaneKind::Spectrum, 4);
        // A narrowband spectrum stays there, and the pane shows it.
        t.drop_meas(t.st.layout.focus, MeasId(2));
        shows(&t, PaneKind::Spectrum, 2);
        // A transfer measurement: back to a transfer pane.
        t.drop_meas(t.st.layout.focus, MeasId(3));
        shows(&t, PaneKind::Transfer, 3);
        // An SPL meter: an SPL pane.
        t.drop_meas(t.st.layout.focus, MeasId(5));
        shows(&t, PaneKind::Spl, 5);
        // The IR view is a transfer pane's: a transfer measurement keeps the view.
        t.key("Alt+3");
        let ir = t.st.layout.focus;
        t.drop_meas(t.st.layout.focus, MeasId(1));
        assert_eq!(t.st.layout.focus, ir);
        assert!(t.st.layout.focused().shows_ir());
        assert_eq!(t.st.pane_meas(ir).map(|m| m.id), Some(MeasId(1)));
        // A drop on another pane picks for that pane and focuses it.
        let sp = t.pane(PaneKind::Spectrum);
        t.drop_meas(sp, MeasId(4));
        assert_eq!(t.st.layout.focus, sp);
        assert_eq!(t.st.pane_meas(sp).map(|m| m.id), Some(MeasId(4)));
    }
}

/// A stored trace's row chosen, by a click or by Tab, maximised or split: the trace is
/// selected and the screen is its measurement's. A row of the measurement whose panes are
/// up changes no pane, and neither does a row under Imported; a run of the sweep, which
/// has no panes yet, brings the sweep's first pane.
#[test]
fn a_trace_row_click_or_tab_brings_its_measurements_screen_maximised_or_not() {
    for maximised in [true, false] {
        let mut t = T::new();
        t.conn(with_sweeps(vec![
            stored(13, None, 2),
            spec_meta(16),
            sweep_meta(14),
        ]));
        if maximised {
            t.key("W");
        }
        assert_eq!(t.st.layout.maximized, maximised);
        t.key("Alt+3");
        // The grid shows Sub, whose trace 16 is, and 13 is imported: nothing moves.
        // The keys go to the pane that shows it.
        t.st.apply(Msg::SelectTrace(TraceId(16)), &t.keys);
        assert_eq!(t.st.layout.focus, t.pane(PaneKind::Spectrum));
        let layout = t.st.layout.clone();
        for id in [13, 16] {
            t.st.apply(Msg::SelectTrace(TraceId(id)), &t.keys);
            assert_eq!(t.st.rig.selected_trace, Some(TraceId(id)));
            assert_eq!(t.st.layout, layout, "click on t{id}, maximised {maximised}");
        }
        t.st.apply(Msg::SelectTrace(TraceId(14)), &t.keys);
        assert_eq!(t.st.rig.selected_trace, Some(TraceId(14)));
        assert_eq!(t.st.rig.selected, Some(MeasId(5)));
        let panes = t.st.visible_panes();
        assert_eq!(panes.len(), 1, "maximised {maximised}");
        assert_eq!(t.st.layout.kind(panes[0]), PaneKind::Distortion);
        assert_eq!(t.st.pane_meas(panes[0]).map(|m| m.id), Some(MeasId(5)));
        // Tab: a step onto a trace row of the measurement selected before it leaves the
        // layout as the step found it.
        let mut seen = Vec::new();
        for _ in 0..16 {
            let before = (t.st.layout.clone(), t.st.rig.selected);
            t.key("Tab");
            if let Some(id) = t.st.rig.selected_trace {
                if t.st.rig.selected == before.1 {
                    assert_eq!(
                        t.st.layout, before.0,
                        "Tab onto {id:?}, maximised {maximised}"
                    );
                }
                seen.push(id);
            }
        }
        for id in [13, 14, 16] {
            assert!(seen.contains(&TraceId(id)), "Tab skipped t{id}: {seen:?}");
        }
    }
}

/// TF and spectrum frames of measurements 1 (Main L) and 2 (Sub).
fn live_frames(t: &mut T) {
    use ac2_client::{Latest, TopicFrame};
    use ac2_proto::frame::{SpecFrame, SpecMeta};
    use ac2_proto::{Frame, FrameData};
    let tf = ac2_proto::samples::tf_frame();
    let spec_grid = GridDef::Linear {
        fs: Hz(48_000.0),
        n: 14,
    };
    let spec = Frame {
        stamp: ac2_proto::samples::stamp(Some(spec_grid.clone())),
        data: FrameData::Spec(SpecFrame {
            meas: MeasId(2),
            meta: SpecMeta {
                centres: Vec::new(),
                peaks: None,
                window: Window::Hann,
                scale: LevelScale::Dbfs,
                level: ac2_proto::model::SpecLevel::Tone,
                cal: CalStatus::Uncalibrated,
                mic_curve: false,
                mic_range: None,
                smoothing: None,
                math: None,
                bands: None,
                harmonics: None,
                no_tone: None,
                noise: None,
            },
            level: vec![-60.0; 8],
        }),
    };
    let mut latest = Latest::default();
    for f in [tf, spec] {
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
    for g in [ac2_proto::samples::log_grid(), spec_grid] {
        grids.insert(g.id(), Arc::new(g));
    }
    t.conn(ConnEvent::Data(Arc::new(crate::conn::DataSnapshot {
        latest,
        grids,
        drained: Instant::now(),
    })));
}

/// The measurement `meas.visible` calls in `r`: (measurement, shown).
fn visible_calls(r: &[Request]) -> Vec<(MeasId, bool)> {
    r.iter()
        .filter_map(|x| match x {
            Request::Call {
                cmd: Command::MeasVisible(a),
                ..
            } => Some((a.meas, a.visible)),
            _ => None,
        })
        .collect()
}

/// A on a selected measurement asks the daemon to hide its live curves (it keeps them with
/// the measurement, which keeps running); once its state says so they leave every pane, and
/// its list row, its pane's title and the IR pane say so; A again shows it. Nothing hides
/// before the daemon's state does. On a stored trace selected after it, A shows / hides the
/// trace as before.
#[test]
fn a_hides_and_shows_the_selected_measurement() {
    let mut t = T::new();
    t.conn(with_traces(vec![stored(10, Some(1), 2)]));
    live_frames(&mut t);
    let theme = Theme::dark();
    let tf_names = |t: &T| -> Vec<String> {
        crate::scenes::transfer(&t.st, t.pane(PaneKind::Transfer), &theme, SIZE, now())
            .legend
            .iter()
            .map(|e| e.name.clone())
            .collect()
    };
    let spec_names = |t: &T| -> Vec<String> {
        crate::scenes::spectrum(&t.st, t.pane(PaneKind::Spectrum), &theme, SIZE, now())
            .legend
            .iter()
            .map(|e| e.name.clone())
            .collect()
    };
    let row = |t: &T, id: u32| {
        t.st.meas_rows()
            .into_iter()
            .find(|r| r.id == MeasId(id))
            .expect("row")
    };
    assert_eq!(tf_names(&t), ["Main L"]);
    assert_eq!(spec_names(&t), ["Sub"]);
    t.st.apply(Msg::SelectMeas(MeasId(1)), &t.keys);
    assert_eq!(row(&t, 1).mark, ac2_scene::meas_list::Mark::Active);
    let r = t.key("A");
    assert_eq!(visible_calls(&r), [(MeasId(1), false)]);
    assert!(
        matches!(&r[..], [Request::Call { what, .. }] if what == "Main L hidden: it keeps measuring · A shows it"),
        "{r:?}"
    );
    assert_eq!(tf_names(&t), ["Main L"], "not before the daemon's state");
    t.answer(&r);
    assert!(tf_names(&t).is_empty());
    assert_eq!(spec_names(&t), ["Sub"]);
    assert!(t.st.meas(MeasId(1)).expect("still there").running);
    assert!(row(&t, 1).hidden);
    assert!(
        row(&t, 1).text.contains("running · hidden"),
        "{}",
        row(&t, 1).text
    );
    assert!(!row(&t, 2).hidden);
    let caption =
        t.st.pane_caption(t.pane(PaneKind::Transfer))
            .unwrap_or_default();
    assert!(caption.starts_with("Main L hidden"), "{caption}");
    assert_eq!(
        t.st.pane_caption_variants(t.pane(PaneKind::Transfer))
            .last()
            .map(String::as_str),
        Some("Main L hidden")
    );
    let ir = crate::scenes::ir(&t.st, t.ir_pane(), &t.keys, &theme, SIZE, now());
    assert_eq!(ir.note.as_deref(), Some("Main L hidden — A shows it"));
    // The spectrum's measurement too.
    t.st.apply(Msg::SelectMeas(MeasId(2)), &t.keys);
    let r = t.key("A");
    assert_eq!(visible_calls(&r), [(MeasId(2), false)]);
    t.answer(&r);
    assert!(spec_names(&t).is_empty());
    assert!(
        t.st.pane_caption(t.pane(PaneKind::Spectrum))
            .is_some_and(|c| c.starts_with("Sub hidden"))
    );
    // A stored trace selected after it: A is about the trace (the daemon keeps that).
    t.st.apply(Msg::SelectTrace(TraceId(10)), &t.keys);
    assert_eq!(row(&t, 2).mark, ac2_scene::meas_list::Mark::Selected);
    let r = t.key("A");
    assert!(
        matches!(r.as_slice(), [Request::Call { cmd: Command::TraceUpdate { trace: TraceId(10), edit }, .. }] if !edit.visible),
        "{r:?}"
    );
    // Back on the measurements: A shows them again.
    t.st.apply(Msg::SelectMeas(MeasId(2)), &t.keys);
    let r = t.key("A");
    assert_eq!(visible_calls(&r), [(MeasId(2), true)]);
    t.answer(&r);
    assert_eq!(t.last_toast(), "Sub shown");
    assert_eq!(spec_names(&t), ["Sub"]);
    t.st.apply(Msg::SelectMeas(MeasId(1)), &t.keys);
    let r = t.key("A");
    t.answer(&r);
    assert_eq!(tf_names(&t), ["Main L"]);
    assert!(!row(&t, 1).text.contains("hidden"));
}

/// Hiding is the daemon's: a measurement another app hid is hidden here, by id (names may
/// repeat, and hiding one `Main` hides no other), and shown again when the daemon says so.
/// The dot in the tree asks as A does.
#[test]
fn a_measurement_hidden_by_the_daemon_hides_here_by_id() {
    let mut s = daemon_state();
    s.measurements = vec![
        meas(1, "Main", transfer()),
        meas(2, "Sub", spectrum()),
        meas(3, "Main", transfer()),
    ];
    let mut t = T::new();
    t.conn(mirror(s));
    let m = |t: &T, id| t.st.meas(MeasId(id)).cloned().expect("meas");
    t.set_visible(MeasId(1), false);
    assert!(t.st.meas_hidden(&m(&t, 1)));
    assert!(!t.st.meas_hidden(&m(&t, 3)), "hiding id 1 also hid id 3");
    let r = t.st.apply(Msg::ToggleMeasShown(MeasId(1)), &t.keys);
    assert_eq!(visible_calls(&r), [(MeasId(1), true)]);
    assert!(t.st.meas_hidden(&m(&t, 1)), "until the daemon shows it");
    t.set_visible(MeasId(1), true);
    assert!(!t.st.meas_hidden(&m(&t, 1)));
}

/// A fold is kept by id, and a daemon restarting numbers afresh: the unfolded one waits by
/// name and is unfolded again under its new id; one folded stays so.
#[test]
fn a_measurements_fold_stays_across_a_daemon_restart() {
    use ac2_proto::model::TraceOwner;
    let mut t = T::fresh();
    t.connect(daemon_state());
    t.st.apply(
        Msg::ToggleGroup(TraceOwner::Meas { meas: MeasId(2) }),
        &t.keys,
    );
    let mut s = daemon_state();
    s.measurements = vec![meas(7, "Sub", spectrum()), meas(8, "Main L", transfer())];
    t.conn(mirror_of(s, 2, Some("c1")));
    assert_eq!(
        t.st.rig.unfolded,
        [TraceOwner::Meas { meas: MeasId(7) }].into()
    );
}

/// Measurements that share a name are saved under that one name: all of them come back
/// unfolded, and nothing is left waiting to land on a later one.
#[test]
fn measurements_of_one_name_come_back_unfolded_together() {
    use ac2_proto::model::TraceOwner;
    let group = |n| TraceOwner::Meas { meas: MeasId(n) };
    let state = |first| {
        let mut s = daemon_state();
        s.measurements = vec![
            meas(first, "Sub", spectrum()),
            meas(first + 1, "Sub", spectrum()),
            meas(first + 2, "Main L", transfer()),
        ];
        s
    };
    let mut t = T::fresh();
    t.connect(state(1));
    t.st.apply(Msg::ToggleGroup(group(2)), &t.keys);
    let prefs = crate::prefs::UiPrefs::from_toml(&t.st.prefs.to_toml()).expect("parses");
    let mut t = T::fresh();
    t.st.set_prefs(prefs);
    t.connect(state(7));
    assert_eq!(t.st.rig.unfolded, [group(7), group(8)].into());
    assert!(t.st.rig.pending.unfolded.is_empty());
}
