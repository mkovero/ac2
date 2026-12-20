//! Reducer tests of the New measurement chooser (Ctrl+M): its rows, the kind it guesses
//! from the focused pane, the kinds it refuses and why, and the pane a measurement made
//! through it opens in.

use super::*;
use crate::forms::FormKind;

const ALIGN_REFUSAL: &str = "an alignment needs two transfer curves, live or stored: make a \
                             transfer measurement or capture one";

const MATH_REFUSAL: &str = "a math trace needs two transfer functions, spectra or RTAs of one \
                            kind, live or stored: make a measurement or capture one";

/// The open chooser.
fn chooser(t: &T) -> &ChoicePrompt {
    match &t.st.overlay {
        Overlay::Choose(c) if c.purpose == ChoicePurpose::NewMeasurement => c,
        other => panic!("no chooser: {other:?}"),
    }
}

fn labels(t: &T) -> Vec<String> {
    chooser(t).choices.iter().map(|c| c.label.clone()).collect()
}

#[test]
fn ctrl_m_lists_every_kind_with_its_own_key() {
    let mut t = T::new();
    t.put(PaneKind::Transfer);
    t.key("Ctrl+M");
    let c = chooser(&t);
    assert_eq!(c.title, "New measurement");
    assert_eq!(
        labels(&t),
        [
            "Transfer — reference vs measurement: magnitude, phase, coherence, IR",
            "Spectrum — one input's level at every frequency (FFT)",
            "RTA — one input's level in fractional-octave bands",
            "SPL meter — sound level: A / C / Z weighting, Leq windows and limits",
            "Sweep — a played sweep: response and harmonic distortion  ·  Shift+S",
            "Dynamics — tone bursts: a processor's attack, release and recovery",
            "Level steps — a sine stepped through levels: gain, THD and THD+N against level",
            "Math trace — A ÷ × + − B of two curves, or the average of several  ·  Shift+M",
            "Alignment — delay and polarity of two systems in their overlap (sub + main, delay \
             tower)  ·  Alt+M",
            "Spatial average — the power average of every transfer measurement (one per mic \
             position)",
            "Programme meter — meters inputs live in a new pane (levels, correlation); adds no \
             measurement",
        ]
    );
    assert_eq!(c.index, 0, "the transfer pane's kind");
    assert_eq!(
        c.hint,
        "↑/↓ choose · Enter opens its settings · Esc cancels"
    );
    // One transfer function: Alt+M would refuse, and the row says so in its words.
    assert!(
        c.choices[8]
            .blocked
            .as_deref()
            .is_some_and(|w| w.starts_with(ALIGN_REFUSAL)),
        "{:?}",
        c.choices[8]
    );
    // One transfer measurement: the spatial average row is dimmed with its reason.
    assert_eq!(
        c.choices[9].blocked.as_deref(),
        Some(ac2_scene::new_meas::SPATIAL_AVERAGE_NEEDS)
    );
    assert_eq!(
        c.choices[10].blocked, None,
        "the stream has inputs to meter"
    );
    // One transfer function and one spectrum: Shift+M would refuse, and the row says so.
    assert!(
        c.choices[7]
            .blocked
            .as_deref()
            .is_some_and(|w| w.starts_with(MATH_REFUSAL)),
        "{:?}",
        c.choices[7]
    );
    assert!(c.choices[..7].iter().all(|x| x.blocked.is_none()));
    t.key("Shift+M");
    // The window owns the keys: Shift+M did nothing behind it.
    assert_eq!(chooser(&t).index, 0);
    t.key("Esc");
    t.st.apply(Msg::Command(CommandId::NewMath), &t.keys);
    assert!(
        t.last_toast().starts_with(MATH_REFUSAL),
        "{}",
        t.last_toast()
    );

    // A key bound to a kind shows; unbound, the row has none.
    let keys =
        Keymap::from_toml("[global]\nsweep_new = []\nmeas_new_rta = [\"Shift+F9\"]").expect("keys");
    t.st.apply(Msg::Command(CommandId::NewMeasurement), &keys);
    let l = labels(&t);
    assert!(l[2].ends_with("  ·  Shift+F9"), "{}", l[2]);
    assert!(!l[4].contains("Shift+S"), "{}", l[4]);
}

/// The chooser opens on its top row whatever pane is focused: the list reads from the top.
#[test]
fn the_chooser_opens_on_its_top_row_whatever_pane_is_focused() {
    let mut t = T::new();
    let at = |t: &mut T| {
        t.key("Ctrl+M");
        let i = chooser(t).index;
        t.key("Esc");
        assert_eq!(t.st.overlay, Overlay::None);
        i
    };
    let sp = t.pane(PaneKind::Spectrum);
    t.drop_meas(sp, MeasId(2));
    assert_eq!(at(&mut t), 0, "spectrum");
    t.conn(mirror(four()));
    t.drop_meas(sp, MeasId(4));
    assert_eq!(at(&mut t), 0, "an RTA on the spectrum pane");
    for k in [
        PaneKind::Spl,
        PaneKind::Distortion,
        PaneKind::Programme,
        PaneKind::Dynamics,
    ] {
        t.go(k);
        assert_eq!(at(&mut t), 0, "{k:?}");
    }
}

/// The Alignment row opens what Alt+M opens: the math dialog, its operator on align.
#[test]
fn the_alignment_row_opens_the_aligned_math_dialog() {
    use ac2_scene::new_meas::NewKind;
    let mut t = T::new();
    t.conn(mirror(four()));
    t.put(PaneKind::Transfer);
    let at = NewKind::ALL
        .iter()
        .position(|k| *k == NewKind::Alignment)
        .expect("alignment row");
    t.key("Ctrl+M");
    assert_eq!(chooser(&t).choices[at].blocked, None);
    t.st.apply(Msg::Choose(Some(at)), &t.keys);
    let Overlay::Form(f) = &t.st.overlay else {
        panic!("{:?}", t.st.overlay);
    };
    assert_eq!(f.kind, FormKind::Math);
    assert!(
        f.fields[1].display().starts_with("↔  aligned"),
        "{}",
        f.fields[1].display()
    );
    let from_row = f.fields.iter().map(|x| x.display()).collect::<Vec<_>>();
    t.key("Esc");
    t.key("Alt+M");
    let Overlay::Form(g) = &t.st.overlay else {
        panic!("{:?}", t.st.overlay);
    };
    let by_key = g.fields.iter().map(|x| x.display()).collect::<Vec<_>>();
    assert_eq!(from_row, by_key);
}

/// The Spatial average row opens the math dialog filled in: the average of several, power,
/// over every transfer measurement (a stopped one too), named past the names taken, the
/// first position focused so ←/→ leaves it out; Enter sends that `meas.create`. With one
/// transfer measurement the row is dimmed and Enter on it opens nothing.
#[test]
fn the_spatial_average_row_prefills_the_average_of_every_transfer() {
    use ac2_proto::model::{AverageMethod, MathExpr, Operand};
    use ac2_scene::new_meas::{NewKind, SPATIAL_AVERAGE_NEEDS};
    let at = NewKind::ALL
        .iter()
        .position(|k| *k == NewKind::SpatialAverage)
        .expect("spatial average row");

    let mut t = T::new();
    t.put(PaneKind::Transfer);
    t.key("Ctrl+M");
    assert_eq!(
        chooser(&t).choices[at].blocked.as_deref(),
        Some(SPATIAL_AVERAGE_NEEDS)
    );
    t.st.apply(Msg::Choose(Some(at)), &t.keys);
    assert!(
        !matches!(t.st.overlay, Overlay::Form(_)),
        "{:?}",
        t.st.overlay
    );
    t.key("Esc");

    // Main L (1) and the delay tower (3, stopped), a spectrum, an RTA, and a channel
    // already named Spatial average.
    let mut s = four();
    if let Some(m) = s.measurements.iter_mut().find(|m| m.id == MeasId(3)) {
        m.running = false;
    }
    s.measurements.push(meas(5, "Spatial average", spectrum()));
    t.conn(mirror(s));
    t.key("Ctrl+M");
    assert_eq!(chooser(&t).choices[at].blocked, None);
    t.st.apply(Msg::Choose(Some(at)), &t.keys);
    let f = form(&t);
    assert_eq!(f.kind, FormKind::Math);
    let rows: Vec<(String, String)> = f
        .fields
        .iter()
        .map(|x| (x.label.clone(), x.display()))
        .collect();
    assert_eq!(rows[0], ("Operator".into(), "average of several".into()));
    assert_eq!(rows[1], ("Main L (live)".into(), "in the average".into()));
    assert_eq!(
        rows[2],
        ("Delay tower (live)".into(), "in the average".into())
    );
    assert_eq!(rows[3].0, "Method");
    assert!(rows[3].1.starts_with("power"), "{rows:?}");
    assert_eq!(
        rows.last(),
        Some(&("Name".into(), "Spatial average 2".into()))
    );
    assert_eq!(
        f.fields[f.focus].label, "Main L (live)",
        "the first position"
    );

    // ←/→ leaves the first position out; the name stays.
    t.key("Right");
    let f = form(&t);
    assert_eq!(f.fields[1].display(), "left out");
    assert_eq!(f.text(crate::forms::FieldId::Name), "Spatial average 2");
    t.key("Left");

    let r = t.key("Enter");
    let c = created(&r).unwrap_or_else(|| panic!("{r:?}"));
    assert_eq!(c.name, "Spatial average 2");
    let MeasKind::Math { config } = &c.kind else {
        panic!("{c:?}");
    };
    assert_eq!(
        config.expr,
        MathExpr::Average {
            of: vec![
                Operand::Meas { meas: MeasId(1) },
                Operand::Meas { meas: MeasId(3) }
            ],
            method: AverageMethod::Power,
        }
    );
}

/// A stream without inputs has nothing to meter: the row says so.
#[test]
fn the_meter_row_is_blocked_without_inputs() {
    let mut t = T::new();
    let mut s = daemon_state();
    if let Some(o) = &mut s.stream.open {
        o.config.input_channels.clear();
    }
    t.conn(mirror(s));
    t.key("Ctrl+M");
    assert_eq!(
        chooser(&t).choices[10].blocked.as_deref(),
        Some("no inputs in the stream to meter")
    );
}

/// One mic and no outputs (a USB mic for SPL): the meters can be made, a transfer and a
/// sweep say what they need, on their rows and on their own keys.
#[test]
fn a_lone_mic_stream_says_what_a_transfer_and_a_sweep_need() {
    let mut t = T::new();
    let mut s = daemon_state();
    if let Some(o) = &mut s.stream.open {
        o.config.input_channels = vec![1];
        o.config.output_channels = 0;
        o.config.loopback = None;
    }
    t.conn(mirror(s));
    t.key("Ctrl+M");
    let c = chooser(&t);
    let blocked = |i: usize| c.choices[i].blocked.clone().unwrap_or_default();
    assert!(
        blocked(0).starts_with(
            "a transfer compares the measured input with a reference input, and the audio \
             I/O captures one input: add the reference (R on its row) — press "
        ),
        "{}",
        blocked(0)
    );
    assert!(
        blocked(4).starts_with("a sweep compares the measured input with a reference input"),
        "{}",
        blocked(4)
    );
    assert!(c.choices[1..4].iter().all(|x| x.blocked.is_none()));
    assert_eq!(c.index, 1, "the first kind that can be made");
    t.key("Escape");
    // Two inputs but no output: the transfer can be made, the sweep has nowhere to play.
    t.remirror(|s| {
        if let Some(o) = &mut s.stream.open {
            o.config.input_channels = vec![0, 1];
        }
    });
    t.key("Ctrl+M");
    let c = chooser(&t);
    assert_eq!(c.choices[0].blocked, None);
    assert!(
        c.choices[4]
            .blocked
            .as_deref()
            .is_some_and(|w| w.starts_with(
                "a sweep is played on an output, and the audio I/O \
                                            has none: add the stimulus output (S on its row)"
            )),
        "{:?}",
        c.choices[4]
    );
    t.key("Escape");
    // Shift+S warns in the same words and opens no form.
    t.key("Shift+S");
    assert_eq!(t.st.overlay, Overlay::None);
}

#[test]
fn enter_opens_the_kinds_form_and_a_refused_kind_stays_listed() {
    let mut t = T::new();
    t.put(PaneKind::Transfer);
    t.key("Ctrl+M");
    t.key("ArrowDown");
    assert_eq!(chooser(&t).index, 1);
    t.key("Enter");
    assert!(matches!(&t.st.overlay, Overlay::Form(f) if f.kind == FormKind::Spectrum));
    t.key("Esc");
    // A click on a row takes it as Enter does.
    t.key("Ctrl+M");
    t.st.apply(Msg::Choose(Some(4)), &t.keys);
    assert!(matches!(&t.st.overlay, Overlay::Form(f) if f.kind == FormKind::Sweep));
    t.key("Esc");
    // The math row refused: the chooser stays and says why.
    t.key("Ctrl+M");
    for _ in 0..7 {
        t.key("ArrowDown");
    }
    t.key("Enter");
    assert_eq!(chooser(&t).index, 7);
    assert!(
        t.last_toast()
            .starts_with(&format!("not possible: {MATH_REFUSAL}")),
        "{}",
        t.last_toast()
    );
    t.key("Esc");
    // Two transfer functions: the math trace's form.
    t.conn(mirror(four()));
    t.key("Ctrl+M");
    assert_eq!(chooser(&t).choices[7].blocked, None);
    t.st.apply(Msg::Choose(Some(7)), &t.keys);
    assert!(matches!(&t.st.overlay, Overlay::Form(f) if f.kind == FormKind::Math));
}

/// From an empty daemon: every command that makes a measurement opens the Sessions dialog
/// rather than a chooser that could only refuse; its New opens the audio setup, headed as a
/// new session, and the opened stream asks what to measure.
#[test]
fn without_a_session_new_measurement_goes_through_the_sessions_dialog() {
    let mut t = T::new();
    t.conn(mirror(no_stream_state()));
    for c in [
        CommandId::NewMeasurement,
        CommandId::NewTransfer,
        CommandId::NewSpectrum,
        CommandId::NewRta,
        CommandId::NewSpl,
        CommandId::SweepNew,
    ] {
        let r = t.st.apply(Msg::Command(c), &t.keys);
        assert!(
            matches!(r.as_slice(), [Request::SessionList]),
            "{c:?}: {r:?}"
        );
        assert!(
            t.st.sessions_dialog().is_some(),
            "{c:?}: {:?}",
            t.st.overlay
        );
        t.key("Escape");
        assert_eq!(t.st.overlay, Overlay::None);
    }
    t.key("Ctrl+M");
    let i =
        t.st.sessions_rows(WallNs(10))
            .iter()
            .position(|r| r.title == "New session")
            .expect("New session row");
    let r = t.st.apply(Msg::Sessions(SessionsMsg::Row(i)), &t.keys);
    assert!(
        matches!(r.as_slice(), [Request::Sessions(j)]
            if j.steps == [crate::sessions::SessionStep::New { discard: false }]),
        "{r:?}"
    );
    t.conn(ConnEvent::Sessions(Box::new(
        crate::sessions::SessionOutcome {
            done: vec![crate::sessions::SessionDone::New],
            failed: None,
        },
    )));
    let s = t.st.overlay.settings().expect("the audio setup");
    assert_eq!(s.page, crate::settings::Page::AudioIo);
    assert_eq!(s.heading(), crate::settings::NEW_SESSION_AUDIO);
    assert_eq!(s.heading(), "New session — Audio I/O");
    t.conn(ConnEvent::Devices(Ok(backends(true))));
    let r = t.key("Enter");
    assert!(opened(&r).is_some(), "{r:?}");
    t.conn(ConnEvent::StreamOpened);
    let mut s = daemon_state();
    s.measurements.clear();
    t.conn(mirror(s));
    assert_eq!(chooser(&t).purpose, ChoicePurpose::NewMeasurement);
    // A reopen of the session's audio asks nothing again.
    t.key("Escape");
    t.conn(ConnEvent::StreamOpened);
    assert_eq!(t.st.overlay, Overlay::None);
    // With the stream open, the chooser opens directly again.
    t.key("Ctrl+M");
    assert_eq!(chooser(&t).purpose, ChoicePurpose::NewMeasurement);
}

/// Shift+O opens the audio page under its own name: only the Sessions dialog's New heads
/// it as a new session.
#[test]
fn the_audio_page_is_a_new_session_only_after_new() {
    let mut t = T::new();
    open_dialog(&mut t, backends(true));
    let s = t.st.overlay.settings().expect("the audio setup");
    assert_eq!(s.heading(), crate::settings::AUDIO_IO);
}

#[test]
fn empty_texts_name_the_chooser() {
    let mut t = T::new();
    assert_eq!(t.st.empty_list_text(), "none — Ctrl+M: New measurement…");
    let mut s = daemon_state();
    s.measurements.clear();
    t.conn(mirror(s));
    assert_eq!(
        t.st.empty_hint(t.pane(PaneKind::Transfer), &t.keys)
            .map(|h| h.text)
            .as_deref(),
        Some(
            "No measurements — Ctrl+M → New measurement… (transfer, spectrum, RTA, SPL meter, \
             sweep, dynamics, level steps, math trace, alignment, spatial average)"
        )
    );
}

/// A new measurement opens on a screen of its own: one pane of its kind showing it, the
/// focus there; the panes on screen before stay the layout of the measurement they
/// belonged to, none of them is stored as the new one's.
#[test]
fn a_new_meter_opens_on_a_screen_of_its_own() {
    let mut t = T::new();
    t.put(PaneKind::Transfer);
    t.key("N");
    assert!(t.visible().len() > 1);
    t.key("Ctrl+M");
    t.st.apply(Msg::Choose(Some(3)), &t.keys);
    let r = t.key("Enter");
    let c = created(&r).expect("meas.create").clone();
    let r = t.conn(creation(Box::new(meas(9, &c.name, c.kind.clone()))));
    assert!(
        !r.iter().any(|x| matches!(
            x,
            Request::Call {
                cmd: Command::MeasLayout { meas, .. },
                ..
            } if *meas != MeasId(9)
        )),
        "{r:?}"
    );
    assert_eq!(t.visible().len(), 1);
    let f = t.st.layout.focus;
    assert_eq!(t.st.layout.kind(f), PaneKind::Spl);
    assert_eq!(t.st.layout.view(f).and_then(|v| v.meas), Some(MeasId(9)));
    assert_eq!(t.st.rig.choice.own_panes, Some(MeasId(9)));
    // Listed, its screen is stored as its own panes: its row brings it back.
    let mut s = daemon_state();
    s.measurements.push(meas(9, &c.name, c.kind.clone()));
    let r = t.conn(mirror(s));
    assert!(
        r.iter().any(|x| matches!(
            x,
            Request::Call {
                cmd: Command::MeasLayout { meas, layout: Some(_), .. },
                ..
            } if *meas == MeasId(9)
        )),
        "{r:?}"
    );
}

/// A command about the SPL pane with none on screen turns no pane into one: it says which
/// row to drag.
#[test]
fn a_kind_command_with_no_pane_says_what_to_drag() {
    let mut t = T::new();
    t.go(PaneKind::Spl);
    t.key("Q");
    assert!(!t.shown(PaneKind::Spl));
    let before = t.visible();
    t.st.apply(Msg::Command(crate::keys::CommandId::SplShowMeter), &t.keys);
    assert_eq!(t.visible(), before);
    assert_eq!(
        t.last_toast(),
        ac2_scene::pane_edit::no_pane_of("SPL", None)
    );
}

/// The list as text: each row's name and first detail, child rows under their header.
fn list_text(t: &T) -> Vec<String> {
    t.st.tree_rows()
        .iter()
        .map(|row| {
            let lead = match (row.depth, row.last) {
                (0, _) => "",
                (_, false) => "  ├ ",
                (_, true) => "  └ ",
            };
            format!("{lead}{} · {}", row.name, row.details[0])
        })
        .collect()
}

/// Kind `i` of the chooser made on the daemon as id `id`: its form taken as it opens (the
/// sweep's, which asks for a reference and a level, as the test sweep fills it), the
/// daemon listing it and answering the create.
fn create(t: &mut T, i: usize, id: u32) -> MeasConfig {
    t.key("Ctrl+M");
    t.st.apply(Msg::Choose(Some(i)), &t.keys);
    let r = t.key("Enter");
    let c = match created(&r) {
        Some(c) => c.clone(),
        None if ac2_scene::new_meas::NewKind::ALL[i] == ac2_scene::new_meas::NewKind::Sweep => {
            t.key("Escape");
            sweep_measurement().config
        }
        // A transfer on a stream without a loopback asks for its reference: the first input.
        None => {
            t.key("Right");
            let r = t.key("Enter");
            match created(&r) {
                Some(c) => c.clone(),
                None => panic!("kind {i}: {r:?} {:?}", t.st.overlay),
            }
        }
    };
    let m = meas(id, &c.name, c.kind.clone());
    t.remirror(|s| s.measurements.push(m.clone()));
    t.conn(creation(Box::new(m)));
    c
}

/// A measurement made from an empty daemon is selected with its live curve listed under
/// it, and the list scrolls to it.
#[test]
fn a_new_spectrum_is_selected_and_unfolded() {
    let mut t = T::new();
    let mut s = daemon_state();
    s.measurements.clear();
    t.conn(mirror(s));
    let c = create(&mut t, 1, 1);
    assert_eq!(t.st.rig.selected, Some(MeasId(1)));
    assert!(t.st.tree_reveal, "the list scrolls to the new row");
    let rows = t.st.tree_rows();
    assert_eq!(rows[0].mark, ac2_scene::meas_list::Mark::Active);
    assert_eq!(
        list_text(&t),
        [
            format!("FFT  {} · running", c.name),
            format!("  └ {} (live) · live", c.name),
        ]
    );
}

/// A fold kept from a measurement that is gone (another session, a restarted daemon) does
/// not fold the new one that takes its id: every kind opens unfolded, its live curve (when
/// it has one) listed under it.
#[test]
fn a_new_measurement_is_never_folded() {
    let mut t = T::new();
    let mut s = daemon_state();
    s.measurements.clear();
    t.conn(mirror(s));
    for (i, id) in [(0, 2), (1, 3), (2, 4), (3, 5), (4, 6)] {
        t.st.rig
            .collapsed
            .insert(TraceOwner::Meas { meas: MeasId(id) });
        let c = create(&mut t, i, id);
        assert_eq!(t.st.rig.selected, Some(MeasId(id)), "{c:?}");
        let row =
            t.st.tree_rows()
                .into_iter()
                .find(|r| r.key == ac2_scene::meas_list::TreeKey::Meas(MeasId(id)))
                .expect("its header");
        assert_eq!(row.collapsed, Some(false), "{}", row.name);
        if ac2_scene::meas_list::has_live_curve(&c.kind) {
            assert!(
                list_text(&t).contains(&format!("  └ {} (live) · live", c.name)),
                "{:?}",
                list_text(&t)
            );
        }
    }
}

/// A fold goes with its measurement: a later one listed under the same id (a session
/// loaded, a restarted daemon numbering afresh) starts unfolded.
#[test]
fn a_gone_measurements_fold_is_forgotten() {
    let mut t = T::new();
    let sub = TraceOwner::Meas { meas: MeasId(2) };
    t.st.apply(Msg::ToggleGroup(sub), &t.keys);
    t.st.apply(Msg::ToggleGroup(TraceOwner::Imported), &t.keys);
    t.remirror(|s| s.measurements.retain(|m| m.id != MeasId(2)));
    assert!(!t.st.rig.collapsed.contains(&sub));
    assert!(t.st.rig.collapsed.contains(&TraceOwner::Imported));
}

/// Tab steps the chooser's rows down, Shift+Tab up.
#[test]
fn shift_tab_steps_the_chooser_back() {
    let mut t = T::new();
    t.put(PaneKind::Transfer);
    t.key("Ctrl+M");
    let first = chooser(&t).index;
    t.key("Tab");
    assert_eq!(chooser(&t).index, first + 1);
    t.key("Shift+Tab");
    assert_eq!(chooser(&t).index, first);
}

/// A new session starts from one empty pane, not the old session's panes.
#[test]
fn a_new_session_starts_from_one_pane() {
    let mut t = T::new();
    t.st.layout = grid();
    t.conn(ConnEvent::Sessions(Box::new(
        crate::sessions::SessionOutcome {
            done: vec![crate::sessions::SessionDone::New],
            failed: None,
        },
    )));
    // One pane (the test daemon's state still lists a measurement, which it takes).
    assert_eq!(t.st.layout.views.len(), 1);
    assert_eq!(t.st.layout.root, Layout::default().root);
}

/// A new session's open that fails asks nothing later: the reopen after it (Shift+O) is a
/// reopen of the audio, not the new session's setup.
#[test]
fn a_failed_new_session_open_then_a_reopen_asks_nothing() {
    let mut t = T::new();
    t.conn(mirror(no_stream_state()));
    t.conn(ConnEvent::Sessions(Box::new(
        crate::sessions::SessionOutcome {
            done: vec![crate::sessions::SessionDone::New],
            failed: None,
        },
    )));
    t.conn(ConnEvent::Devices(Ok(backends(true))));
    let r = t.key("Enter");
    assert!(opened(&r).is_some(), "{r:?}");
    assert!(t.st.rig.due.choose_after_open);
    t.conn(ConnEvent::Reply {
        what: "audio I/O open on dev".into(),
        result: Err("device busy".into()),
    });
    t.conn(ConnEvent::StreamOpenFailed);
    assert!(!t.st.rig.due.choose_after_open);
    open_dialog(&mut t, backends(true));
    let r = t.key("Enter");
    assert!(opened(&r).is_some(), "{r:?}");
    t.conn(ConnEvent::StreamOpened);
    let mut s = daemon_state();
    s.measurements.clear();
    t.conn(mirror(s));
    assert_eq!(t.st.overlay, Overlay::None);
}
