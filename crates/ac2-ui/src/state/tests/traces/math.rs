//! Reducer tests of slots, averages of stored traces, math traces and measurement edits.

use super::*;

/// Each capture of a slot request: (measurement, slot, replaced trace, trace name).
fn captures(r: &[Request]) -> Vec<(MeasId, u8, Option<TraceId>, String)> {
    r.iter()
        .flat_map(|q| match q {
            Request::Capture { slot, items } => items
                .iter()
                .map(|i| (i.meas, *slot, i.replace, i.name.clone()))
                .collect(),
            _ => Vec::new(),
        })
        .collect()
}

/// A capture of measurement `meas` in `slot`, filed under it.
fn owned_by(id: u32, slot: u8, meas: u32) -> TraceMeta {
    let mut t = stored(id, Some(slot), 2);
    t.edit.owner = ac2_proto::model::TraceOwner::Meas { meas: MeasId(meas) };
    if let TraceSource::Captured { meas: m, .. } = &mut t.source {
        *m = MeasId(meas);
    }
    t
}

#[test]
fn slots_capture_and_replace() {
    let mut t = T::new();
    let r = t.key("Ctrl+3");
    assert_eq!(captures(&r), [(MeasId(1), 3, None, "Main L S3".to_owned())]);
    t.conn(ConnEvent::Captured {
        slot: 3,
        results: vec![("Main L".into(), Ok(Box::new(owned_by(10, 3, 1))))],
    });
    // Slots are per source curve: measurement 1's capture in slot 3 is what Ctrl+3
    // replaces, another measurement's is not.
    t.conn(with_traces(vec![owned_by(8, 3, 2), owned_by(9, 3, 1)]));
    let r = t.key("Ctrl+3");
    assert_eq!(captures(&r)[0].2, Some(TraceId(9)));
    t.conn(ConnEvent::Captured {
        slot: 3,
        results: vec![("Main L".into(), Ok(Box::new(owned_by(10, 3, 1))))],
    });
    // A capture of measurement 1 filed under measurement 2 (a math trace's group, a
    // moved trace) still holds measurement 1's slot.
    let mut moved = owned_by(9, 3, 1);
    moved.edit.owner = ac2_proto::model::TraceOwner::Meas { meas: MeasId(2) };
    t.conn(with_traces(vec![moved]));
    let r = t.key("Ctrl+3");
    assert_eq!(captures(&r)[0].2, Some(TraceId(9)));
    t.conn(ConnEvent::Captured {
        slot: 3,
        results: vec![("Main L".into(), Ok(Box::new(owned_by(10, 3, 1))))],
    });
    // A locked trace is not deleted; it only gives up the slot.
    let mut locked = owned_by(9, 3, 1);
    locked.edit.locked = true;
    t.conn(with_traces(vec![locked]));
    let r = t.key("Ctrl+3");
    assert_eq!(captures(&r)[0].2, None);
    t.conn(ConnEvent::Captured {
        slot: 3,
        results: vec![("Main L".into(), Ok(Box::new(owned_by(10, 3, 1))))],
    });
    // A capture stores what the focused pane shows: the spectrum selected in the list is
    // not on the transfer pane, whose own measurement is captured.
    t.st.rig.selected = Some(MeasId(2));
    let r = t.key("Ctrl+1");
    assert_eq!(
        captures(&r).iter().map(|c| c.0).collect::<Vec<_>>(),
        [MeasId(1)]
    );
    t.conn(ConnEvent::Captured {
        slot: 1,
        results: vec![("Main L".into(), Ok(Box::new(owned_by(11, 1, 1))))],
    });
    // The spectrum pane captures the spectrum, whatever the list has selected.
    t.key("Alt+2");
    t.st.rig.selected = Some(MeasId(1));
    let r = t.key("Ctrl+1");
    assert_eq!(
        captures(&r).iter().map(|c| c.0).collect::<Vec<_>>(),
        [MeasId(2)]
    );
    t.conn(ConnEvent::Captured {
        slot: 1,
        results: vec![("Mic FFT".into(), Ok(Box::new(owned_by(12, 1, 2))))],
    });
    // A pane with no curve to store says so.
    t.key("Alt+4");
    assert!(t.key("Ctrl+1").is_empty());
    assert!(t.last_toast().contains("to capture"), "{}", t.last_toast());
    t.key("Alt+1");
    // A trace deleted daemon-side frees its slot.
    t.conn(mirror(daemon_state()));
    assert!(
        t.st.daemon()
            .is_some_and(|d| d.traces.iter().all(|x| x.edit.slot != Some(3)))
    );
}

/// Ctrl+N stores every live curve the focused pane draws, running or stopped, each into its
/// own slot N; a hidden one is not drawn, so not stored. The old capture of a curve goes
/// only once its new one is stored (`conn::request::capture`), so a refused one leaves the
/// slot as it was. One toast names the result, a refusal in the daemon's words; pressed
/// again before the answer, the key only says it is still capturing.
#[test]
fn ctrl_digit_captures_every_live_curve_of_the_pane() {
    let mut s = daemon_state();
    let mut stopped = meas(5, "TF 2", transfer());
    stopped.running = false;
    s.measurements.push(stopped);
    s.measurements.push(meas(6, "TF 3", transfer()));
    s.traces = vec![owned_by(9, 1, 5)];
    let mut t = T::new();
    t.conn(mirror(s));
    let p = t.pane(PaneKind::Transfer);
    t.st.layout.set_focus(p);
    let picks = [
        Pick::here(EntryRef::Live { meas: MeasId(5) }),
        Pick::here(EntryRef::Live { meas: MeasId(6) }),
    ];
    t.st.layout.view_mut(p).expect("the pane").with = With::of(&picks);
    t.set_visible(MeasId(6), false);
    let r = t.key("Ctrl+1");
    assert_eq!(
        captures(&r),
        [
            (MeasId(1), 1, None, "Main L S1".to_owned()),
            (MeasId(5), 1, Some(TraceId(9)), "TF 2 S1".to_owned()),
        ]
    );
    assert!(t.key("Ctrl+1").is_empty());
    assert_eq!(t.last_toast(), "slot 1: still capturing");
    t.conn(ConnEvent::Captured {
        slot: 1,
        results: vec![
            ("Main L".into(), Ok(Box::new(owned_by(20, 1, 1)))),
            (
                "TF 2".into(),
                Err((
                    crate::conn::Miss::NotDone,
                    "TF 2: no result to capture (it has not measured with its current \
                     settings)"
                        .into(),
                )),
            ),
        ],
    });
    assert_eq!(
        t.last_toast(),
        "slot 1: Main L captured · TF 2: no result to capture (it has not measured with its \
         current settings)"
    );
    // Answered: the key captures again, and TF 2's capture still in slot 1 is the one the
    // next capture of TF 2 replaces.
    assert_eq!(captures(&t.key("Ctrl+1"))[1].2, Some(TraceId(9)));
}

/// A capture in flight never outlives its connection: the link lost, or the daemon
/// reached again, Ctrl+N captures again; asked while not connected, it is answered per
/// curve like a refusal.
#[test]
fn a_capture_in_flight_ends_with_its_connection() {
    let mut t = T::new();
    assert_eq!(captures(&t.key("Ctrl+2")).len(), 1);
    t.conn(ConnEvent::Failed {
        down: ac2_scene::chrome::RigDown::Unreachable,
        target: "local daemon".into(),
        error: "lost".into(),
        retry_in: std::time::Duration::from_secs(1),
    });
    t.connect(daemon_state());
    assert_eq!(captures(&t.key("Ctrl+2")).len(), 1);
    t.connect(daemon_state());
    assert_eq!(captures(&t.key("Ctrl+2")).len(), 1);
    t.conn(ConnEvent::Captured {
        slot: 2,
        results: vec![(
            "Main L".into(),
            Err((crate::conn::Miss::NotDone, "not connected".into())),
        )],
    });
    assert_eq!(
        t.last_toast(),
        "slot 2: nothing captured · Main L: not connected"
    );
    assert_eq!(captures(&t.key("Ctrl+2")).len(), 1);
}

#[test]
fn digits_show_and_hide_slots_alt_digits_focus_panes() {
    let mut t = T::new();
    t.conn(with_traces(vec![owned_by(9, 3, 1)]));
    let r = t.key("3");
    let [
        Request::Call {
            cmd: Command::TraceUpdate { trace, edit },
            what,
        },
    ] = r.as_slice()
    else {
        panic!("{r:?}")
    };
    assert_eq!(*trace, TraceId(9));
    assert!(!edit.visible);
    assert_eq!(edit.slot, Some(3));
    assert_eq!(what, "slot 3 (t9) hidden");
    // The pane did not change focus.
    assert_eq!(t.focus_kind(), PaneKind::Transfer);
    // An empty slot says how to fill it.
    assert!(t.key("5").is_empty());
    assert!(t.last_toast().contains("slot 5 is empty"));
    t.key("Alt+2");
    assert_eq!(t.focus_kind(), PaneKind::Spectrum);
    t.key("Alt+1");
    assert_eq!(t.focus_kind(), PaneKind::Transfer);
}

#[test]
fn average_takes_the_shown_stored_traces() {
    let mut t = T::new();
    // One shown trace is not enough.
    t.conn(with_traces(vec![captured(4, Some(1), 2)]));
    assert!(
        t.st.apply(Msg::Command(CommandId::Average), &t.keys.clone())
            .is_empty()
    );
    assert!(
        t.st.toasts
            .list
            .last()
            .is_some_and(|x| x.severity == Severity::Warning)
    );
    let mut hidden = captured(6, Some(3), 2);
    hidden.edit.visible = false;
    let mut target = captured(7, None, 2);
    target.kind = TraceKind::Target;
    t.conn(with_traces(vec![
        captured(4, Some(2), 2),
        captured(5, Some(1), 2),
        hidden,
        target,
    ]));
    let r =
        t.st.apply(Msg::Command(CommandId::Average), &t.keys.clone());
    let [
        Request::Call {
            cmd:
                Command::TraceAverage {
                    traces,
                    method,
                    reference,
                    name,
                },
            ..
        },
    ] = r.as_slice()
    else {
        panic!("{r:?}")
    };
    // Slot order, hidden and target traces left out, reference = the first.
    assert_eq!(traces, &[TraceId(5), TraceId(4)]);
    assert_eq!(*method, AverageMethod::Power);
    assert_eq!(*reference, DelayReference::Trace { trace: TraceId(5) });
    assert_eq!(name, "avg S1+S2");
    // The phase reference (decision 8b) wins when it is one of them.
    t.remirror(|s| {
        for m in s.measurements.iter_mut().filter(|m| m.id == MeasId(1)) {
            m.phase_reference = Some(ac2_proto::model::CurveRef::Trace { trace: TraceId(4) });
        }
    });
    let r =
        t.st.apply(Msg::Command(CommandId::Average), &t.keys.clone());
    assert!(matches!(
        r.as_slice(),
        [Request::Call {
            cmd: Command::TraceAverage {
                reference: DelayReference::Trace { trace: TraceId(4) },
                ..
            },
            ..
        }]
    ));
    // Complex averaging from the palette.
    t.key("Ctrl+K");
    t.text("average complex");
    let r = t.key("Enter");
    assert!(matches!(
        r.as_slice(),
        [Request::Call {
            cmd: Command::TraceAverage {
                method: AverageMethod::Complex,
                ..
            },
            ..
        }]
    ));
}

/// Shift+M opens the math trace dialog: A is what the pane shows, B the next of its kind
/// (live or stored), the operator ÷, the name the expression; Enter creates it.
#[test]
fn math_trace_dialog_by_name() {
    use crate::forms::{FieldId, FormKind};
    use ac2_proto::model::{MathDomain, MathExpr, MathOp, Operand};
    let mut t = T::new();
    t.conn(with_traces(vec![
        stored(4, Some(2), 2),
        stored(5, Some(7), 2),
    ]));
    t.key("Shift+M");
    assert!(matches!(&t.st.overlay, Overlay::Form(f) if f.kind == FormKind::Math));
    let a = form(&t).focus;
    assert_eq!(form(&t).fields[a].id, FieldId::OperandA);
    assert_eq!(form(&t).fields[a].display(), "Main L (live)");
    assert_eq!(form(&t).text(FieldId::Name), "Main L ÷ t4");
    // B steps on to the other stored trace; the name follows.
    t.key("Down");
    t.key("Right");
    assert_eq!(form(&t).text(FieldId::Name), "Main L ÷ t5");
    let r = t.key("Enter");
    let c = created(&r).unwrap_or_else(|| panic!("{r:?}"));
    assert_eq!(c.name, "Main L ÷ t5");
    let MeasKind::Math { config } = &c.kind else {
        panic!("{c:?}");
    };
    assert_eq!(config.domain, MathDomain::Transfer);
    assert_eq!(
        config.expr,
        MathExpr::Binary {
            a: Operand::Meas { meas: MeasId(1) },
            op: MathOp::Divide,
            b: Operand::Trace { trace: TraceId(5) },
        }
    );
    // From the palette too; with nothing of a kind to pair, it says what is missing.
    t.conn(with_traces(vec![]));
    t.key("Ctrl+K");
    t.text("new math");
    t.key("Enter");
    assert!(matches!(t.st.overlay, Overlay::None));
    assert!(
        t.last_toast()
            .contains("two transfer functions, spectra or RTAs"),
        "{}",
        t.last_toast()
    );
}

/// The selected math trace edits in the same dialog: Enter sends `meas.update` with its
/// name kept.
#[test]
fn math_trace_edit() {
    use crate::forms::FormKind;
    use ac2_proto::model::{MathConfig, MathDomain, MathExpr, MathOp, Operand};
    let mut t = T::new();
    let mut s = daemon_state();
    s.traces = vec![stored(4, Some(2), 2)];
    s.measurements.push(meas(
        3,
        "Prediction",
        MeasKind::Math {
            config: MathConfig::of(
                ac2_proto::model::TraceOwner::Imported,
                MathDomain::Transfer,
                MathExpr::Binary {
                    a: Operand::Meas { meas: MeasId(1) },
                    op: MathOp::Add,
                    b: Operand::Trace { trace: TraceId(4) },
                },
            ),
        },
    ));
    t.conn(mirror(s));
    t.st.apply(Msg::SelectMeas(MeasId(3)), &t.keys);
    t.key("Ctrl+K");
    t.text("edit measurement");
    t.key("Enter");
    assert!(matches!(&t.st.overlay, Overlay::Form(f) if f.kind == FormKind::MathEdit));
    // Operator, three rows above A: + → − (complex difference).
    t.key("Up");
    t.key("Up");
    t.key("Up");
    t.key("Right");
    let r = t.key("Enter");
    let [
        Request::Call {
            cmd: Command::MeasUpdate { meas, config, .. },
            ..
        },
    ] = r.as_slice()
    else {
        panic!("{r:?}");
    };
    assert_eq!(*meas, MeasId(3));
    assert_eq!(config.name, "Prediction");
    let MeasKind::Math { config } = &config.kind else {
        panic!()
    };
    assert!(matches!(
        config.expr,
        MathExpr::Binary {
            op: MathOp::Subtract,
            ..
        }
    ));
}

#[test]
fn edit_meas_on_a_spectrum_changes_its_averaging_and_keeps_the_rest() {
    let mut t = T::new();
    t.conn(mirror(daemon_state()));
    t.st.apply(Msg::SelectMeas(MeasId(2)), &t.keys);
    t.key("Ctrl+K");
    t.text("edit measurement");
    t.key("Enter");
    let Overlay::Form(f) = &t.st.overlay else {
        panic!("{:?}", t.st.overlay);
    };
    assert_eq!(f.kind, FormKind::SpectrumEdit);
    let shown: Vec<(String, String)> = f
        .fields
        .iter()
        .map(|x| (x.label.clone(), x.display()))
        .collect();
    assert_eq!(
        shown,
        [
            ("Input".to_owned(), "2 · Input 2".to_owned()),
            ("Name".to_owned(), "Sub".to_owned()),
            ("Smoothing".to_owned(), "off".to_owned()),
            ("FFT length".to_owned(), "8192 pt".to_owned()),
            ("Window".to_owned(), "Hann".to_owned()),
            ("Level".to_owned(), "tone (dBFS)".to_owned()),
            ("Averaging".to_owned(), "off".to_owned()),
            ("Colour".to_owned(), "colour 2".to_owned()),
        ]
    );
    // Averaging: off → exp τ 0.5 s → exp τ 1 s.
    for _ in 0..6 {
        t.key("Down");
    }
    t.key("Right");
    t.key("Right");
    let r = t.key("Enter");
    let [
        Request::Call {
            cmd: Command::MeasUpdate { meas, config, .. },
            what,
        },
    ] = r.as_slice()
    else {
        panic!("{r:?}");
    };
    assert_eq!(*meas, MeasId(2));
    assert_eq!(what, "Sub changed");
    let MeasKind::Spectrum { config } = &config.kind else {
        panic!("{config:?}");
    };
    assert_eq!(
        config.averaging,
        SpecAveraging::Exponential {
            time_constant: Seconds(1.0)
        }
    );
    // What the dialog does not show stays the spectrum's own.
    assert_eq!(
        (config.resolution, config.input),
        (ac2_proto::model::SpecResolution::Fixed { fft_len: 8192 }, 1)
    );
}

#[test]
fn edit_meas_switches_a_spectrum_to_multi_resolution() {
    let mut t = T::new();
    t.conn(mirror(daemon_state()));
    t.st.apply(Msg::SelectMeas(MeasId(2)), &t.keys);
    t.key("Ctrl+K");
    t.text("edit measurement");
    t.key("Enter");
    // Resolution: 8192 pt → … → the largest FFT → multi-res 1/48 oct.
    for _ in 0..3 {
        t.key("Down");
    }
    let field = |t: &T| {
        let Overlay::Form(f) = &t.st.overlay else {
            panic!("{:?}", t.st.overlay);
        };
        let x = &f.fields[f.focus];
        (x.label.clone(), x.display(), x.hint.clone())
    };
    assert_eq!(field(&t).0, "FFT length");
    for _ in 0..20 {
        if field(&t).1 == "multi-res 1/48 oct" {
            break;
        }
        t.key("Right");
    }
    let (_, shown, hint) = field(&t);
    assert_eq!(shown, "multi-res 1/48 oct");
    assert_eq!(hint, ac2_scene::format::MULTIRES_HINT);
    // Crossing to multi-resolution takes its default level, density.
    t.key("Down");
    t.key("Down");
    assert_eq!(field(&t).0, "Level");
    assert_eq!(field(&t).1, "density (dBFS/Hz)");
    let r = t.key("Enter");
    let [
        Request::Call {
            cmd: Command::MeasUpdate { config, .. },
            ..
        },
    ] = r.as_slice()
    else {
        panic!("{r:?}");
    };
    let MeasKind::Spectrum { config } = &config.kind else {
        panic!("{config:?}");
    };
    assert_eq!(
        config.resolution,
        ac2_proto::model::SpecResolution::Multi {
            grid: ac2_proto::model::Resolution::FortyEighth
        }
    );
    assert_eq!(config.averaging, SpecAveraging::Off);
    assert_eq!(config.level, ac2_proto::model::SpecLevel::Density);
}

#[test]
fn edit_meas_sets_a_fixed_spectrum_to_density() {
    let mut t = T::new();
    t.conn(mirror(daemon_state()));
    t.st.apply(Msg::SelectMeas(MeasId(2)), &t.keys);
    t.key("Ctrl+K");
    t.text("edit measurement");
    t.key("Enter");
    for _ in 0..5 {
        t.key("Down");
    }
    let Overlay::Form(f) = &t.st.overlay else {
        panic!("{:?}", t.st.overlay);
    };
    assert_eq!(f.fields[f.focus].label, "Level");
    t.key("Right");
    let Overlay::Form(f) = &t.st.overlay else {
        panic!("{:?}", t.st.overlay);
    };
    assert_eq!(f.fields[f.focus].display(), "density (dBFS/Hz)");
    assert!(
        f.fields[f.focus].hint.contains("per hertz"),
        "{:?}",
        f.fields[f.focus].hint
    );
    let r = t.key("Enter");
    let [
        Request::Call {
            cmd: Command::MeasUpdate { config, .. },
            ..
        },
    ] = r.as_slice()
    else {
        panic!("{r:?}");
    };
    let MeasKind::Spectrum { config } = &config.kind else {
        panic!("{config:?}");
    };
    assert_eq!(config.level, ac2_proto::model::SpecLevel::Density);
    assert_eq!(
        config.resolution,
        ac2_proto::model::SpecResolution::Fixed { fft_len: 8192 }
    );
}

/// A pair the daemon finds no overlap for yet (a live curve whose averaging has just begun
/// has no result), or does not answer for, is asked for again while the dialog is open, a
/// second later and one question at a time; a band typed meanwhile stays.
#[test]
fn an_overlap_not_found_is_asked_for_again() {
    use crate::conn::Request;
    use crate::forms::FieldId;
    use ac2_proto::model::AlignBand;
    use ac2_proto::units::Hz;
    let asked = |r: Vec<Request>| {
        r.into_iter().find_map(|r| match r {
            Request::AlignOverlap { a, b } => Some((a, b)),
            _ => None,
        })
    };
    let tick = |now_s: f64| Msg::Tick { now_s, dt_s: 0.02 };
    for typed in [false, true] {
        let mut t = T::new();
        t.conn(with_traces(vec![stored(4, Some(2), 2)]));
        let pair = asked(t.key("Alt+M")).expect("asked at once");
        let mut now = 0.0;
        for result in [Ok(None), Err("no answer".to_owned())] {
            let r = t.st.apply(tick(now + 5.0), &t.keys);
            assert_eq!(asked(r), None, "still waiting for the answer");
            now += 5.0;
            assert_eq!(
                asked(t.conn(ConnEvent::AlignOverlap { pair, result })),
                None
            );
            let r = t.st.apply(tick(now + 0.5), &t.keys);
            assert_eq!(asked(r), None, "not yet");
            now += 1.1;
            assert_eq!(asked(t.st.apply(tick(now), &t.keys)), Some(pair));
        }
        if typed {
            t.key("Down");
            t.text("60");
        }
        t.conn(ConnEvent::AlignOverlap {
            pair,
            result: Ok(Some(AlignBand {
                lo_hz: Hz(65.0),
                hi_hz: Hz(130.0),
            })),
        });
        let want = if typed { "60" } else { "65 Hz" };
        assert_eq!(form(&t).text(FieldId::AlignFrom), want);
        assert_eq!(asked(t.st.apply(tick(now + 60.0), &t.keys)), None, "found");
    }
}

/// Alt+M: the math dialog with its operator on align, A what the pane shows; the band is
/// asked (no curves drawn yet), and Enter makes the alignment. Made, it opens on a screen
/// of its own, its one pane in the alignment view.
#[test]
fn alignment_by_alt_m_opens_its_own_pane() {
    use crate::forms::{FieldId, FormKind};
    use ac2_proto::model::{AlignBand, MathExpr, Operand};
    use ac2_proto::units::{Hz, Seconds};
    let mut t = T::new();
    t.conn(with_traces(vec![stored(4, Some(2), 2)]));
    t.key("Alt+M");
    assert!(matches!(&t.st.overlay, Overlay::Form(f) if f.kind == FormKind::Math));
    let f = form(&t);
    assert_eq!(
        f.field(FieldId::OperandA).map(|x| x.display()),
        Some("Main L (live)".into())
    );
    assert!(
        f.fields[0].display().starts_with("↔  aligned"),
        "{}",
        f.fields[0].display()
    );
    assert_eq!(f.text(FieldId::Name), "Main L ↔ t4");
    assert_eq!(f.text(FieldId::AlignFrom), "");
    let r = t.key("Enter");
    assert!(created(&r).is_none(), "the band is asked: {r:?}");
    // The focus is on B: the band's rows follow it.
    t.key("Down");
    t.text("60");
    t.key("Down");
    t.text("120");
    let r = t.key("Enter");
    let c = created(&r).unwrap_or_else(|| panic!("{r:?}")).clone();
    let MeasKind::Math { config } = &c.kind else {
        panic!("{c:?}");
    };
    assert_eq!(
        config.expr,
        MathExpr::Align {
            a: Operand::Meas { meas: MeasId(1) },
            b: Operand::Trace { trace: TraceId(4) },
            band: AlignBand {
                lo_hz: Hz(60.0),
                hi_hz: Hz(120.0),
            },
            max_delay: Seconds(0.05),
        }
    );
    t.conn(creation(Box::new(meas(9, &c.name, c.kind.clone()))));
    assert_eq!(t.visible().len(), 1);
    let v = t.st.layout.view(t.st.layout.focus).expect("its pane");
    assert_eq!(
        (v.kind, v.meas, v.modes.transfer),
        (PaneKind::Transfer, Some(MeasId(9)), TransferView::Alignment)
    );
}
