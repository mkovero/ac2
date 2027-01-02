//! Multi-rig stage 3c (`docs/design/remote-inputs.md` §5): a transfer function with one
//! channel on another rig says its clock relation wherever it appears — the rig's heading
//! in the measurement list, the pane's title, caption, banner strip and faint phase, its
//! cue in the measurement list; never the top bar — and the Connection page sets the link offset as `ac2 stream
//! link-offset` does.

use super::rig_remote::with_remote;
use super::*;
use ac2_proto::model::{
    CrossRigTransfer, CrossTfState, NotLockedReason, PeerRelation, Relock, RelockOutcome,
    RemoteAudio, RemoteLink, RemoteSide, StopWhy,
};
use ac2_proto::units::Seconds;
use ac2_scene::banner::{BannerKind, banners};

fn key(t: &mut T, s: &str) -> Vec<(RigId, Request)> {
    let c = Chord::parse(s).expect(s);
    t.st.update(Msg::Key(c), &t.keys)
}

/// This rig's stream with pupu's input 2 (see `with_remote`), the clocks between the rigs
/// `relation`, and Main L a transfer function measuring on pupu's input, `state`.
fn cross_tf(t: &mut T, relation: PeerRelation, state: CrossTfState) {
    with_remote(t, RemoteLink::Up, RemoteAudio::Streaming);
    t.remirror(|s| {
        // The pairing the inputs are taken through, as the daemon lists it.
        s.remote.peers = vec![ac2_proto::model::RigPeer {
            rig: PUPU,
            name: "pupu".into(),
            ctrl: "tcp://192.168.9.27:7700".into(),
            key: "Yne@$w-vo<fVvi]a<NY6T1ed:M$fCG*[IaLV{hID".into(),
            shared_clock: false,
        }];
        s.remote.rigs[0].clock.relation = relation;
        s.remote.inputs[0].averages = matches!(
            relation,
            PeerRelation::Agree | PeerRelation::SharedClock | PeerRelation::Tracked
        );
        s.remote.transfers = vec![CrossRigTransfer {
            meas: MeasId(1),
            rig: PUPU,
            side: RemoteSide::Measurement,
            state,
            anchor: Some(ac2_proto::model::Anchor::SystemTime),
            relock: None,
            slip: None,
            gaps: None,
            delay_drift: None,
            late: false,
        }];
    });
}

fn edit_transfer(t: &mut T, f: impl FnOnce(&mut CrossRigTransfer)) {
    t.remirror(|s| f(&mut s.remote.transfers[0]));
}

const NOT_LOCKED: PeerRelation = PeerRelation::NotLocked {
    reason: NotLockedReason::CrossRate {
        ppm: 5.6,
        over: Seconds(40.0),
    },
};

const HELD: CrossTfState = CrossTfState::Stopped {
    why: StopWhy::NotLocked,
    held: true,
};

fn now() -> crate::scenes::Now {
    crate::scenes::Now {
        instant: std::time::Instant::now(),
        wall: ac2_proto::units::WallNs(0),
    }
}

const SIZE: ac2_scene::primitives::Viewport = ac2_scene::primitives::Viewport::new(900.0, 500.0);

/// The texts of the banner strip as transfer pane `p` draws it.
fn drawn_banners(st: &AppState, p: PaneId) -> Vec<String> {
    crate::scenes::transfer(st, p, &ac2_scene::theme::Theme::dark(), SIZE, now())
        .banners
        .into_iter()
        .map(|b| b.text)
        .collect()
}

/// The banner strip of the pane showing Main L.
fn pane_banners(t: &T) -> Vec<(BannerKind, String)> {
    let m = t.st.meas(MeasId(1));
    let s = crate::scenes::status(&t.st, &[], m, now());
    banners(&s)
        .into_iter()
        .filter(|b| {
            matches!(
                b.kind,
                BannerKind::BetweenRigs | BannerKind::BetweenRigsNote
            )
        })
        .map(|b| (b.kind, b.text))
        .collect()
}

/// The details of the between-rigs banners of the pane showing Main L: why and what to do.
fn pane_details(t: &T) -> Vec<String> {
    let m = t.st.meas(MeasId(1));
    let s = crate::scenes::status(&t.st, &[], m, now());
    banners(&s)
        .into_iter()
        .filter(|b| b.kind == BannerKind::BetweenRigs)
        .filter_map(|b| b.detail)
        .collect()
}

/// What pupu's heading in the measurement list says of its pairing.
fn pupu_pairing(t: &mut T) -> String {
    let rows = t.st.list_rows(std::time::Instant::now());
    let head = rows
        .iter()
        .map(|(_, r)| r)
        .find(|r| r.depth == 0 && r.name == "pupu")
        .unwrap_or_else(|| panic!("no heading for pupu in {rows:?}"));
    head.details[0].clone()
}

/// Agreeing clocks: said once on the rig's heading, by its clock tag with the words behind
/// it in the tooltip (the pairing line gives no second verdict); the pane names the remote
/// side and says the relation in its title, no banner and no cue.
#[test]
fn agreeing_clocks_are_said_quietly() {
    let mut t = two_mirrored();
    cross_tf(&mut t, PeerRelation::Agree, CrossTfState::Running);
    let rows = t.st.list_rows(std::time::Instant::now());
    let head = rows
        .iter()
        .map(|(_, r)| r)
        .find(|r| r.depth == 0 && r.name == "pupu")
        .expect("pupu's heading");
    assert_eq!(
        head.details,
        ["48 kHz AGREE · paired · streaming", "48 kHz AGREE"]
    );
    assert!(
        head.describe
            .ends_with("\nAGREE: clocks agree with test rig within 2 ppm"),
        "{}",
        head.describe
    );
    assert!(pane_details(&t).is_empty());
    let p = t.pane(PaneKind::Transfer);
    assert!(
        t.st.pane_heading(p, std::time::Instant::now())
            .ends_with("Main L · meas from pupu"),
        "{}",
        t.st.pane_heading(p, std::time::Instant::now())
    );
    // First, and kept as the title narrows.
    let caption = t.st.pane_caption_variants(p);
    assert_eq!(
        caption.first().map(String::as_str),
        Some("clocks agree · pupu · smoothing off")
    );
    assert!(
        caption.iter().any(|c| c == "clocks agree · pupu"),
        "{caption:?}"
    );
    assert!(pane_banners(&t).is_empty());
    let row = t.st.meas_rows().into_iter().find(|r| r.id == MeasId(1));
    assert!(
        !row.expect("Main L's row").text.contains("clocks"),
        "no cue while it averages"
    );
}

/// Not locked: the rig's heading says it first and in capitals, the pane's verdict is a
/// banner whose detail says why and what to do (it stays with the plot chrome hidden), the
/// list row says *clocks* with the pane closed.
#[test]
fn clocks_not_locked_stop_it_and_say_so_everywhere() {
    let mut t = two_mirrored();
    cross_tf(&mut t, NOT_LOCKED, HELD);
    assert_eq!(
        pupu_pairing(&mut t),
        "48 kHz FREE · CLOCKS NOT LOCKED +5.6 ppm · paired · streaming"
    );
    assert_eq!(
        pane_details(&t),
        vec![
            "Main L stopped: clocks +5.6 ppm apart · lock both to one reference · result from \
             before, phase faint"
        ]
    );
    assert_eq!(
        pane_banners(&t),
        vec![(
            BannerKind::BetweenRigs,
            "Clocks not locked: averaging stopped".to_string()
        )]
    );
    // The verdict is said in the strip, not repeated in the title.
    let p = t.pane(PaneKind::Transfer);
    assert!(
        !t.st
            .pane_caption(p)
            .unwrap_or_default()
            .contains("clocks agree"),
        "{:?}",
        t.st.pane_caption(p)
    );
    let row = t.st.meas_rows().into_iter().find(|r| r.id == MeasId(1));
    assert!(
        row.expect("Main L's row").text.contains("running · clocks"),
        "the short cue"
    );
    // T hides the plot chrome, down to the traces alone; banners are not chrome.
    t.st.layout.set_focus(p);
    for _ in 0..2 {
        t.st.update(Msg::Command(CommandId::PlotChrome), &t.keys);
    }
    assert_eq!(t.st.view_for(p).chrome, ac2_scene::view::PlotChrome::Bare);
    let drawn = drawn_banners(&t.st, p);
    assert!(
        drawn
            .iter()
            .any(|b| b == "Clocks not locked: averaging stopped"),
        "{drawn:?}"
    );
}

/// A pane of a rig in the background is drawn with that rig swapped in; its cross-rig
/// transfer function is that rig's, not the one of the rig shown, whose measurement ids
/// are another rig's.
#[test]
fn a_cross_rig_transfer_in_another_rigs_pane_is_that_rigs() {
    let mut t = two_mirrored();
    cross_tf(&mut t, NOT_LOCKED, HELD);
    let tab = t.st.active();
    pick(&mut t, RigRow::Rig(PUPU));
    // The first rig's transfer function dragged onto a pane of pupu's screen.
    let p = t.st.layout.focus;
    let key = ac2_scene::meas_list::TreeKey::Meas(MeasId(1));
    t.drag_drop(DragItem::Row { rig: tab, key }, p, None);
    assert_eq!(
        t.st.layout.view(p).expect("pane").rig,
        PaneRig::Rig(tab),
        "the pane is the first rig's"
    );
    // Pupu, shown, measures nothing across rigs: what the pane shows is the tab rig's.
    let drawn =
        t.st.visit(tab, |st| drawn_banners(st, p))
            .expect("the pane's rig");
    assert!(
        drawn
            .iter()
            .any(|b| b == "Clocks not locked: averaging stopped"),
        "{drawn:?}"
    );
    let caption = t.st.visit(tab, |st| st.pane_caption(p)).flatten();
    assert!(
        !caption.unwrap_or_default().contains("clocks agree"),
        "a stopped transfer function's pane never says the clocks agree"
    );
}

/// After a relock with tracking off, the pane says what the passage did and that the delay
/// may have moved, as a warning; drift and late are cues; a late link warns on the chip.
#[test]
fn a_relock_and_the_cues_are_said_on_the_pane() {
    let mut t = two_mirrored();
    cross_tf(&mut t, PeerRelation::Agree, CrossTfState::Running);
    edit_transfer(&mut t, |x| {
        x.relock = Some(Relock {
            after: Seconds(190.0),
            from: StopWhy::NotLocked,
            outcome: RelockOutcome::FindAgain,
        });
        x.delay_drift = Some(Seconds(0.3e-3));
        x.late = true;
    });
    assert_eq!(
        pane_banners(&t),
        vec![
            (
                BannerKind::BetweenRigs,
                "clocks not locked for 3 min 10 s · delay may have moved: X".to_string()
            ),
            (
                BannerKind::BetweenRigs,
                "link offset too small: raise Wait for remote inputs (now 10 ms)".to_string()
            ),
            (
                BannerKind::BetweenRigsNote,
                "delay drifting 0.30 ms/min: path or clocks".to_string()
            ),
        ]
    );
    assert_eq!(
        pupu_pairing(&mut t),
        "48 kHz AGREE · LINK OFFSET TOO SMALL · paired · streaming"
    );
    let row = t.st.meas_rows().into_iter().find(|r| r.id == MeasId(1));
    assert!(
        row.expect("Main L's row")
            .text
            .contains("running · delay may have moved"),
    );
}

/// An ambiguous relock asks for the operator's pick through the decision-1c candidates: the
/// pane's banner names the key the key table binds to the delay finder, that key in the
/// pane finds, an ambiguous answer opens the list for the cross-rig measurement as for any.
#[test]
fn an_ambiguous_relock_opens_the_pick() {
    use ac2_proto::model::DelayPick;
    let mut t = two_mirrored();
    cross_tf(&mut t, PeerRelation::Agree, CrossTfState::Running);
    edit_transfer(&mut t, |x| {
        x.relock = Some(Relock {
            after: Seconds(16.0),
            from: StopWhy::NotLocked,
            outcome: RelockOutcome::Ambiguous,
        });
    });
    let k = t
        .keys
        .label(CommandId::InsertDelay, crate::keys::Scope::Transfer)
        .expect("the finder has a key in a transfer pane");
    assert_eq!(k, "X");
    assert_eq!(
        pane_banners(&t),
        vec![(
            BannerKind::BetweenRigs,
            format!("clocks not locked for 16.0 s · delay ambiguous: {k} picks")
        )]
    );
    let p = t.pane(PaneKind::Transfer);
    t.st.layout.set_focus(p);
    let r = key(&mut t, &k);
    assert!(
        r.iter().any(|(_, q)| matches!(
            q,
            Request::FindDelay {
                meas: MeasId(1),
                pick: DelayPick::FirstArrival,
                ..
            }
        )),
        "{r:?}"
    );
    found(&mut t, DelayPick::FirstArrival, ambiguous());
    assert!(
        matches!(t.st.overlay, Overlay::DelayPick(_)),
        "{:?}",
        t.st.overlay
    );
}

/// The chip opens the Connection page; its link offset line types a time and reopens the
/// stream with it, everything else as it was; a bad time is refused in words.
#[test]
fn the_connection_page_sets_the_link_offset() {
    let mut t = two_mirrored();
    cross_tf(&mut t, PeerRelation::Agree, CrossTfState::Running);
    t.st.update(Msg::Command(CommandId::BetweenRigs), &t.keys);
    let Overlay::Settings(s) = &t.st.overlay else {
        panic!("settings open: {:?}", t.st.overlay);
    };
    assert_eq!(s.page, crate::settings::Page::Connection);
    // The page drawn, then clicked.
    let now_s = t.st.now_s;
    t.st.update(Msg::Tick { now_s, dt_s: 0.0 }, &t.keys);
    let Overlay::Settings(s) = &t.st.overlay else {
        panic!("settings open");
    };
    let lines = s.connection.lines();
    let i = lines
        .iter()
        .position(|l| *l == crate::settings::ConnLine::LinkOffset)
        .expect("the link offset line");
    t.st.update(Msg::Settings(SettingsMsg::Connection(i)), &t.keys);
    t.st.update(Msg::Text("900ms".into()), &t.keys);
    let r = key(&mut t, "Enter");
    assert!(r.is_empty(), "{r:?}");
    let Overlay::Settings(s) = &t.st.overlay else {
        panic!("settings open");
    };
    assert!(
        s.connection
            .error
            .as_deref()
            .is_some_and(|e| e.contains("at most 500 ms")),
        "{:?}",
        s.connection.error
    );
    for _ in 0.."900ms".len() {
        key(&mut t, "Backspace");
    }
    t.st.update(Msg::Text("30ms".into()), &t.keys);
    let r = key(&mut t, "Enter");
    let before = t.st.open_stream().expect("open").config.clone();
    let (config, what) = r
        .iter()
        .find_map(|(_, q)| match q {
            Request::RemoteStream {
                pair: None,
                config,
                what,
            } => Some((config.clone(), what.clone())),
            _ => None,
        })
        .expect("reopens the stream");
    assert_eq!(
        what,
        "link offset 30 ms: the remote inputs anchor again, their averages restart"
    );
    assert_eq!(config.link_offset, Some(Seconds(0.03)));
    assert_eq!(
        ac2_proto::model::StreamConfig {
            link_offset: None,
            ..config
        },
        before
    );
}

/// The loopback's CLOCK DRIFT is about this rig's own output and input: it stays off a
/// transfer or sweep pane that measures an input of a rig stated to share the clock, and on
/// one that measures that rig unstated, or this rig's own inputs.
#[test]
fn a_stated_shared_clock_keeps_clock_drift_off_the_panes_across_it() {
    let shows_re = |reference: u16, stated: bool, remote: bool, sweep: bool| {
        let mut t = two_mirrored();
        cross_tf(&mut t, PeerRelation::Agree, CrossTfState::Running);
        t.remirror(|s| {
            s.remote.peers[0].shared_clock = stated;
            s.timing.drift = Some(ac2_proto::model::Drift {
                ppm: 3.6,
                span: Seconds(30.0),
                warning: true,
                at: ac2_proto::units::WallNs(0),
            });
            let input = if remote { REMOTE_BASE } else { 1 };
            s.measurements.push(sweep_measurement());
            for m in &mut s.measurements {
                match &mut m.config.kind {
                    MeasKind::Transfer { config } => {
                        config.measurement_input = input;
                        config.reference_input = reference;
                    }
                    MeasKind::Sweep { config } => {
                        config.measurement_inputs = vec![input];
                        config.reference_input = reference;
                    }
                    _ => {}
                }
            }
        });
        let p = t.st.layout.focus;
        let (kind, meas) = if sweep {
            (PaneKind::Distortion, sweep_measurement().id)
        } else {
            (PaneKind::Transfer, MeasId(1))
        };
        let v = t.st.layout.view_mut(p).expect("a pane");
        v.kind = kind;
        v.meas = Some(meas);
        assert_eq!(t.st.pane_meas(p).map(|m| m.id), Some(meas));
        let theme = ac2_scene::theme::Theme::dark();
        let texts: Vec<String> = if sweep {
            crate::scenes::sweep(&t.st, p, &theme, SIZE, now())
                .scene()
                .layers
                .iter()
                .flat_map(|l| &l.labels)
                .map(|l| l.text.clone())
                .collect()
        } else {
            drawn_banners(&t.st, p)
        };
        texts.iter().any(|x| x.contains("CLOCK DRIFT"))
    };
    let shows = |stated, remote, sweep| shows_re(0, stated, remote, sweep);
    let output = ac2_proto::model::OUT_BASE;
    for sweep in [false, true] {
        assert!(
            shows_re(output, true, true, sweep),
            "against an output, sweep {sweep}"
        );
        assert!(!shows(true, true, sweep), "stated, sweep {sweep}");
        assert!(shows(false, true, sweep), "not stated, sweep {sweep}");
        assert!(shows(true, false, sweep), "own inputs, sweep {sweep}");
    }
}

/// A sweep, a dynamics run and a level-steps run whose clocks to pupu did not hold each say
/// so once stored, a failed one of the traces it kept; one whose clocks held only says it is
/// stored.
#[test]
fn a_stored_run_whose_clocks_did_not_hold_says_so() {
    use ac2_proto::model::{
        DynamicsStatus, LevelStepsFailure, LevelStepsStatus, SweepFailure, SweepStatus,
    };
    for lost in [None, Some(PUPU)] {
        for kind in ["sweep", "dynamics", "steps", "sweep cut", "steps cut"] {
            let mut t = T::new();
            with_remote(&mut t, RemoteLink::Up, RemoteAudio::Streaming);
            // The run this app started, followed to its end.
            t.st.rig.sweep.run = kind
                .starts_with("sweep")
                .then_some(ac2_proto::units::SweepId(4));
            t.st.rig.dynamics_run.run =
                (kind == "dynamics").then_some(ac2_proto::units::DynamicsId(3));
            let cut = kind.ends_with("cut");
            let mut steps = level_steps::run(if cut {
                LevelStepsStatus::Failed {
                    reason: LevelStepsFailure::Stopped,
                    msg: "stopped".into(),
                    trace: Some(TraceId(7)),
                }
            } else {
                LevelStepsStatus::Done { trace: TraceId(7) }
            });
            t.st.rig.steps_run.run = kind.starts_with("steps").then_some(steps.id);
            t.remirror(|s| {
                let traces = vec![TraceId(7)];
                let mut sweep = sweep_run(if cut {
                    SweepStatus::Failed {
                        reason: SweepFailure::Dropout,
                        msg: "audio was lost".into(),
                        traces,
                        missing: Vec::new(),
                    }
                } else {
                    SweepStatus::Done { traces }
                });
                sweep.clocks_lost = lost.into_iter().collect();
                s.sweep = Some(sweep);
                let mut dynamics = dynamics::run(DynamicsStatus::Done { trace: TraceId(7) });
                dynamics.clocks_lost = lost.into_iter().collect();
                s.dynamics = Some(dynamics);
                steps.clocks_lost = lost.into_iter().collect();
                s.level_steps = Some(steps);
            });
            let said: Vec<&str> = (t.st.toasts.list.iter())
                .map(|x| x.text.as_str())
                .filter(|x| x.contains("did not hold"))
                .collect();
            let want = "Run 1: the clocks with pupu did not hold through it · its phase and delay \
                        may be off";
            let want: &[&str] = if lost.is_some() { &[want] } else { &[] };
            assert_eq!(said, want, "{kind}");
        }
    }
}
