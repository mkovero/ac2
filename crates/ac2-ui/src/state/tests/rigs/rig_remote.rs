//! Multi-rig stage 3a (`docs/design/remote-inputs.md` §2.3, §5): the app pairs two rigs it
//! holds and adds one's input to the other's stream; the input's row, its name in the
//! pickers and the Connection page say what its rig and link do, in words.

use super::*;
use ac2_proto::model::{
    Anchor, AuthorizedClient, CalStatus, CurveChoice, InputKind, InputSetup, PeerClock,
    PeerRelation, REMOTE_BASE, RemoteAudio, RemoteInput, RemoteInputStatus, RemoteLink, RemoteRig,
    RemoteState, ServerInfo,
};
use ac2_proto::units::{Seconds, WallNs};
use ac2_scene::remote_inputs as words;

pub(super) const KEY_A: &str = "rq:rM>}U?@Lns47E1%kR.o@n%FcmmsL/@{H8]yf7";
pub(super) const KEY_B: &str = "Yne@$w-vo<fVvi]a<NY6T1ed:M$fCG*[IaLV{hID";

pub(super) fn network(key: &str, authorized: Vec<AuthorizedClient>) -> ServerInfo {
    let mut s = local_only();
    s.network.status = ac2_proto::model::NetStatusView::Peer {
        status: ac2_proto::model::PeerNetStatus::Listening {
            ctrl: "tcp://0.0.0.0:7700".into(),
            data: "tcp://0.0.0.0:7701".into(),
        },
    };
    s.network.server_key = Some(key.into());
    s.network.fingerprint = Some("ab12".into());
    s.network.authorized = authorized;
    s
}

pub(super) fn local_only() -> ServerInfo {
    ac2_proto::samples::server_info_off()
}

pub(super) fn server(info: ServerInfo) -> ConnEvent {
    ConnEvent::Server {
        what: None,
        result: Ok(Box::new(info)),
    }
}

fn cmd(c: CommandId, t: &mut T) -> Vec<(RigId, Request)> {
    t.st.update(Msg::Command(c), &t.keys)
}

fn key(t: &mut T, s: &str) -> Vec<(RigId, Request)> {
    let c = Chord::parse(s).expect(s);
    t.st.update(Msg::Key(c), &t.keys)
}

/// Both rigs mirrored, both answered `server.info` in network mode; pupu's input 2 is its
/// mic `MM1 34804`, and the app reaches pupu at 192.168.9.27.
fn paired_ready() -> T {
    let mut t = two_mirrored();
    let mut s = pupu(&t).daemon().cloned().expect("pupu's state");
    s.inputs = vec![InputSetup {
        channel: 1,
        kind: InputKind::Mic {
            mic: Some("MM1 34804".into()),
            curve: CurveChoice::NotChosen,
        },
        pair: None,
    }];
    to(&mut t, PUPU, mirror(s));
    if let Some(b) = t.st.others.background.iter_mut().find(|r| r.id == PUPU) {
        b.daemon_addr = Some("192.168.9.27".into());
    }
    t.conn(server(network(KEY_A, Vec::new())));
    to(&mut t, PUPU, server(network(KEY_B, Vec::new())));
    t
}

fn texts(t: &T) -> Vec<String> {
    t.st.remote_pick_lines()
        .into_iter()
        .map(|l| match l {
            crate::remote_inputs::PickLine::Text { text, .. }
            | crate::remote_inputs::PickLine::Input { text, .. } => text,
        })
        .collect()
}

/// The palette's *Add an input from another rig…* opens the dialog on the Audio I/O page
/// and asks both rigs for their keys; the other rig's captured inputs are listed with its
/// row text; Enter on one has pupu admit this rig, and this rig pair with pupu and reopen
/// its stream with the input added, the rest of the stream as it was.
#[test]
fn picking_another_rigs_input_pairs_both_rigs_and_reopens_the_stream() {
    let mut t = paired_ready();
    let r = cmd(CommandId::AddRemoteInput, &mut t);
    assert!(
        r.iter()
            .any(|(rig, q)| *rig == PUPU && matches!(q, Request::ServerInfo)),
        "{r:?}"
    );
    assert!(
        r.iter()
            .any(|(rig, q)| *rig == RIG && matches!(q, Request::ServerInfo)),
        "{r:?}"
    );
    assert_eq!(
        texts(&t),
        vec![
            "pupu · in 1 · mic".to_string(),
            "pupu · in 2 · mic MM1 34804".to_string(),
        ]
    );
    key(&mut t, "Down");
    let r = key(&mut t, "Enter");
    let me = t.st.rig_label(&t.st.rig);
    let admit = r
        .iter()
        .find_map(|(rig, q)| match q {
            Request::Call {
                cmd: Command::AuthAdmitRig { key, rig_id, name },
                what,
            } if *rig == PUPU => Some((key.clone(), *rig_id, name.clone(), what.clone())),
            _ => None,
        })
        .expect("pupu admits this rig");
    assert_eq!(admit.0, KEY_A);
    assert_eq!(admit.1, RIG);
    assert_eq!(admit.2, crate::remote_inputs::admit_name(&me));
    assert_eq!(admit.3, words::admitted_toast("pupu", &me));
    let (peers, config, what) = r
        .iter()
        .find_map(|(rig, q)| match q {
            Request::RemoteStream { pair, config, what } if *rig == RIG => {
                Some((pair.clone(), config.clone(), what.clone()))
            }
            _ => None,
        })
        .expect("this rig pairs and reopens");
    let peer = peers.expect("pairs with pupu");
    assert_eq!(peer.rig, PUPU);
    assert_eq!(peer.key, KEY_B);
    assert_eq!(peer.ctrl, "tcp://192.168.9.27:7700");
    assert_eq!(
        peer.data_endpoint().as_deref(),
        Some("tcp://192.168.9.27:7701")
    );
    assert_eq!(
        config.remote_inputs,
        vec![RemoteInput {
            slot: 0,
            rig: PUPU,
            rig_name: "pupu".into(),
            channel: 1,
        }]
    );
    assert_eq!(config.input_channels, vec![0, 1, REMOTE_BASE]);
    assert_eq!(config.sample_rate_hz, Some(48_000));
    assert_eq!(what, "pupu in 2 added to the audio I/O");
    // The dialog closed; the page stays.
    assert!(matches!(&t.st.overlay, Overlay::Settings(s) if s.remote.pick.is_none()));
}

/// The dialog says why a rig's inputs cannot be taken, and Esc closes it alone.
#[test]
fn the_dialog_refuses_in_words() {
    let mut t = paired_ready();
    to(&mut t, PUPU, server(local_only()));
    cmd(CommandId::AddRemoteInput, &mut t);
    assert_eq!(
        texts(&t),
        vec![words::source_refusal(
            "pupu",
            &words::SourceRefusal::Pair(ac2_scene::pairing::PairRefusal::LocalOnly)
        )]
    );
    // An app already authorized on pupu under the name this rig would take.
    let me = t.st.rig_label(&t.st.rig);
    let taken = crate::remote_inputs::admit_name(&me);
    to(
        &mut t,
        PUPU,
        server(network(
            KEY_B,
            vec![AuthorizedClient {
                name: taken.clone(),
                key: KEY_A.into(),
                fingerprint: "cd34".into(),
                role: ac2_proto::model::ClientRole::Operator,
            }],
        )),
    );
    assert!(texts(&t)[0].contains(&format!("already authorizes an app named {taken}")));
    // This rig on its own computer only.
    t.conn(server(local_only()));
    assert_eq!(texts(&t)[0], words::this_rig_local(&me));
    key(&mut t, "Escape");
    assert!(
        matches!(&t.st.overlay, Overlay::Settings(s) if s.remote.pick.is_none()),
        "Esc closes the dialog, not the page"
    );
}

/// This rig's stream with pupu's input 2, as its daemon reports it.
pub(super) fn with_remote(t: &mut T, link: RemoteLink, audio: RemoteAudio) {
    t.remirror(|s| {
        let o = s.stream.open.as_mut().expect("open");
        o.config.remote_inputs = vec![RemoteInput {
            slot: 0,
            rig: PUPU,
            rig_name: "pupu".into(),
            channel: 1,
        }];
        o.config.input_channels.push(REMOTE_BASE);
        s.remote = RemoteState {
            peers: Vec::new(),
            rigs: vec![RemoteRig {
                rig: PUPU,
                name: "pupu".into(),
                // No audio comes over a link that is down.
                bytes_per_s: if link == RemoteLink::Up {
                    390_000.0
                } else {
                    0.0
                },
                link,
                clock: PeerClock {
                    relation: PeerRelation::Measuring,
                    ppm: None,
                    span: None,
                    last_change: None,
                    tracking: None,
                },
                window: 262_144,
            }],
            inputs: vec![RemoteInputStatus {
                slot: 0,
                audio,
                anchor: Some(Anchor::SystemTime),
                averages: false,
                late_frames: 0,
                late_frames_hour: 0,
                slips: 0,
                last_slip: None,
                arrival_margin: Some(Seconds(0.004)),
                setup: Some(InputSetup {
                    channel: 1,
                    kind: InputKind::Mic {
                        mic: Some("MM1 34804".into()),
                        curve: CurveChoice::NotChosen,
                    },
                    pair: None,
                }),
                cal_status: CalStatus::Uncalibrated,
                calibration: None,
                curve: None,
            }],
            link_offset: Some(Seconds(0.01)),
            transfers: Vec::new(),
            standing: Vec::new(),
        };
    });
}

/// A remote input is a channel by name everywhere: its row under its rig with that rig's
/// row text and its state, the channel pickers, and the Connection page's block.
#[test]
fn a_remote_input_reads_by_its_rig_and_name() {
    let mut t = two_mirrored();
    with_remote(&mut t, RemoteLink::Up, RemoteAudio::Streaming);
    let rows = t.st.remote_rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].rig, "pupu");
    assert_eq!(rows[0].text, "in 2 · mic MM1 34804 · uncalibrated");
    assert_eq!(
        rows[0].state,
        "streaming, by capture time · 0 late in the last hour · 0 slips"
    );
    assert!(!rows[0].tone.is_problem());
    let names = t.st.stream_input_names();
    assert_eq!(
        names.last(),
        Some(&(REMOTE_BASE, "MM1 34804 · pupu in 2".to_string()))
    );
    let blocks = t.st.between_rigs();
    assert_eq!(blocks.len(), 1);
    assert_eq!(
        blocks[0].line,
        "measuring clocks… · measure across: wait · its clock being measured"
    );
    assert_eq!(
        blocks[0].details,
        [
            "in 2: streaming, by capture time · 0 late in the last hour · 0 slips",
            "link up, 3.1 Mbit/s · window 256 KiB",
            "arrival margin 4.0 ms",
        ]
    );
    // pupu unreachable: the row says so, since when.
    with_remote(
        &mut t,
        RemoteLink::Unreachable {
            since: WallNs(1_000_000_000),
        },
        RemoteAudio::Streaming,
    );
    let rows = t.st.remote_rows();
    assert!(
        rows[0]
            .state
            .starts_with("no audio from pupu (unreachable since "),
        "{rows:?}"
    );
    assert_eq!(rows[0].tone, ac2_scene::between_rigs::InputTone::Fault);
    // pupu turned its network off: said, in the warning colour, not as a fault.
    with_remote(&mut t, RemoteLink::NetworkOff, RemoteAudio::Streaming);
    let rows = t.st.remote_rows();
    assert_eq!(
        rows[0].state,
        "no audio from pupu: pupu turned its network off and is not heard since (turn it on \
         there)"
    );
    assert_eq!(rows[0].tone, ac2_scene::between_rigs::InputTone::Warn);
}

/// On a remote input's row the kind keys are refused (*set on pupu*); Delete asks, a
/// second Delete reopens the stream without it.
#[test]
fn a_remote_inputs_row_refuses_setup_and_removes_on_a_second_delete() {
    let mut t = two_mirrored();
    with_remote(&mut t, RemoteLink::Up, RemoteAudio::Streaming);
    t.st.update(Msg::Command(CommandId::Settings), &t.keys);
    t.st.update(
        Msg::Stream(StreamMsg::Focus(crate::stream_dialog::Row::Remote(0))),
        &t.keys,
    );
    key(&mut t, "M");
    let d = t.st.overlay.stream().expect("audio I/O page");
    assert_eq!(d.error.as_deref(), Some(words::set_on("pupu").as_str()));
    let r = key(&mut t, "Delete");
    assert!(r.is_empty(), "{r:?}");
    let d = t.st.overlay.stream().expect("audio I/O page");
    assert_eq!(
        d.notice.as_deref(),
        Some(words::remove_confirm("MM1 34804 · pupu in 2").as_str())
    );
    let r = key(&mut t, "Delete");
    let config = r
        .iter()
        .find_map(|(_, q)| match q {
            Request::RemoteStream {
                pair: None,
                config,
                what,
            } => {
                assert_eq!(what, "MM1 34804 · pupu in 2 removed from the audio I/O");
                Some(config.clone())
            }
            _ => None,
        })
        .expect("reopens without it");
    assert!(config.remote_inputs.is_empty());
    assert_eq!(config.input_channels, vec![0, 1]);
}

/// pupu's input 2 in this rig's stream, as pupu declares it (`kind`, `None`: undeclared)
/// and calibrates it.
fn remote_declared(t: &mut T, kind: Option<InputKind>, cal: CalStatus, audio: RemoteAudio) {
    t.remirror(|s| {
        let r = &mut s.remote.inputs[0];
        r.setup = kind.map(|kind| InputSetup {
            channel: 1,
            kind,
            pair: None,
        });
        r.cal_status = cal;
        r.audio = audio;
    });
}

/// The Calibration page's line of pupu's input, and the meter row's label.
fn remote_cal_line(t: &T) -> (crate::cal_view::LineText, String) {
    let st = t.st.daemon().cloned().expect("state");
    let line = crate::cal_view::line_texts(
        &st,
        WallNs(3 * 3_600_000_000_000),
        Default::default(),
        ac2_proto::units::Db(1.0),
    )
    .into_iter()
    .find(|l| l.line == crate::cal_view::CalLine::Input(REMOTE_BASE))
    .expect("the remote input is listed");
    let label =
        t.st.stream_inputs()
            .into_iter()
            .find(|r| r.channel == REMOTE_BASE)
            .expect("a meter row")
            .label;
    (line, label)
}

/// A remote input's kind and calibration are its rig's: pupu's line input reads as line
/// with pupu's line calibration (never this rig's default "mic · uncalibrated"), pupu's
/// calibrated mic reads calibrated, and an input pupu has not declared says so.
#[test]
fn a_remote_input_reads_its_rigs_kind_and_calibration() {
    let mut t = two_mirrored();
    with_remote(&mut t, RemoteLink::Up, RemoteAudio::Streaming);
    let now = WallNs(3 * 3_600_000_000_000);
    let line = CalStatus::Line {
        calibrated_at: WallNs(3_600_000_000_000),
        dbu_fs: ac2_proto::units::Dbu(18.0),
    };
    remote_declared(&mut t, Some(InputKind::Line), line, RemoteAudio::Streaming);
    let (l, label) = remote_cal_line(&t);
    assert_eq!(l.title, "pupu in 2");
    assert_eq!(l.detail, "line · set on pupu");
    assert_eq!(
        l.extra,
        ac2_scene::cal::readout_state(line, None, now, Default::default())
    );
    assert!(!l.extra.contains("uncalibrated"), "{l:?}");
    assert_eq!(label, "pupu in 2 · line");

    let verified = CalStatus::Verified {
        calibrated_at: WallNs(3_600_000_000_000),
        basis: ac2_proto::model::CalBasis::Acoustic {
            calibrator_level: ac2_proto::units::DbSpl(94.0),
        },
    };
    let mic = InputKind::Mic {
        mic: Some("MM1 34804".into()),
        curve: CurveChoice::Off,
    };
    remote_declared(&mut t, Some(mic), verified, RemoteAudio::Streaming);
    let (l, label) = remote_cal_line(&t);
    assert_eq!(l.title, "MM1 34804 · pupu in 2");
    assert_eq!(l.detail, "mic · no curve applied · set on pupu");
    assert_eq!(
        l.extra,
        ac2_scene::cal::readout_state(verified, None, now, Default::default())
    );
    assert_eq!(label, "MM1 34804 · pupu in 2 · no curve applied · mic");

    remote_declared(
        &mut t,
        None,
        CalStatus::Uncalibrated,
        RemoteAudio::Streaming,
    );
    let (l, label) = remote_cal_line(&t);
    assert_eq!(l.title, "pupu in 2");
    assert_eq!(l.detail, "not declared on pupu");
    assert_eq!(label, "pupu in 2", "no kind claimed for it");

    remote_declared(&mut t, None, CalStatus::Uncalibrated, RemoteAudio::Waiting);
    let (l, _) = remote_cal_line(&t);
    assert_eq!(l.detail, "not heard from pupu yet");
    assert_eq!(
        l.extra,
        ac2_scene::format::NO_VALUE,
        "nothing claimed before pupu answers"
    );
}

/// Nothing on a remote input is changed from this rig's Calibration page: each key refuses
/// with where it is set, and no request goes out.
#[test]
fn the_calibration_page_refuses_changes_on_a_remote_input() {
    let mut t = two_mirrored();
    with_remote(&mut t, RemoteLink::Up, RemoteAudio::Streaming);
    let st = t.st.daemon().cloned().expect("state");
    let refused = Some(words::set_on("pupu"));
    let mut v = crate::cal_view::CalView::new(&st, Some(REMOTE_BASE));
    assert_eq!(
        v.focused(&st),
        Some(crate::cal_view::CalLine::Input(REMOTE_BASE))
    );
    assert_eq!(v.step_curve(&st, true), None);
    assert_eq!(v.error, refused);
    assert!(!v.start_mic_name(&st));
    assert_eq!(v.error, refused);
    assert!(!v.start_import(&st));
    assert_eq!(v.error, refused);
    assert!(!v.start_acoustic(&st));
    assert_eq!(v.error, refused);
    assert!(!v.start_electrical(&st));
    assert_eq!(v.error, refused);
    assert!(v.edit.is_none() && !v.typing(), "{v:?}");
}

/// A remote stream channel the stream does not carry names no rig: the page says it is not
/// in the audio I/O, and refuses a change in those words, never naming an invented rig.
#[test]
fn a_remote_channel_not_in_the_stream_names_no_rig() {
    let mut t = two_mirrored();
    with_remote(&mut t, RemoteLink::Up, RemoteAudio::Streaming);
    let gone = REMOTE_BASE + 1;
    t.remirror(|s| {
        if let Some(o) = s.stream.open.as_mut() {
            o.config.input_channels.push(gone);
        }
    });
    let st = t.st.daemon().cloned().expect("state");
    let l = crate::cal_view::line_texts(
        &st,
        WallNs(0),
        Default::default(),
        ac2_proto::units::Db(1.0),
    )
    .into_iter()
    .find(|l| l.line == crate::cal_view::CalLine::Input(gone))
    .expect("the channel is listed");
    assert_eq!(l.title, "remote input 2");
    assert_eq!(l.detail, words::NOT_IN_STREAM);
    assert_eq!(l.extra, ac2_scene::format::NO_VALUE);
    let mut v = crate::cal_view::CalView::new(&st, Some(gone));
    assert!(!v.start_mic_name(&st));
    assert_eq!(v.error.as_deref(), Some(words::NOT_IN_STREAM));
    assert!(!v.start_acoustic(&st));
    assert_eq!(v.error.as_deref(), Some(words::NOT_IN_STREAM));
}
