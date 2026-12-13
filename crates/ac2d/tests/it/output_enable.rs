//! Enabled outputs: only an enabled output takes a generator, disabling one a generator holds
//! is refused naming it, the set survives a reopen, and on a graph host the links follow the
//! enabled set alone: the generator never links, and a link made outside ac2 is never removed
//! nor made again behind the operator's back. Against the real daemon on the fake rig of
//! `gen_fades` (three outputs, the loopback on output 0).
#![allow(clippy::unwrap_used)]

use std::time::{Duration, Instant};

use ac2_audio::FakeBackend;
use ac2_proto::model::{GenKey, GenWhich, OutputLink, Stream, StreamConfig};
use ac2_proto::{Command, ErrorCode, ErrorDetail, ReplyBody};

use crate::common::*;
use crate::gen_fades::{arm, fire, sine, start, with_stim};

pub(crate) fn enable(c: &mut Client, output: u16, enabled: bool) -> Stream {
    match c
        .call(Command::StreamOutputEnable { output, enabled })
        .unwrap()
    {
        ReplyBody::Stream(s) => s,
        r => panic!("{r:?}"),
    }
}

fn enabled(s: &Stream) -> Vec<u16> {
    s.open.as_ref().unwrap().config.enabled_outputs.clone()
}

#[test]
fn a_generator_on_a_disabled_output_is_refused_naming_it() {
    let mut r = start("enable-refused", false);
    assert_eq!(enabled(&enable(&mut r.c, 2, false)), [0, 1]);
    let tok = r.c.acquire();
    let a = with_stim(&mut r.c, "A", sine(1000.0, &[(1, 0.0), (2, 0.0)]));
    let e = r.c.call(arm(tok, a)).unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    assert_eq!(e.detail, Some(ErrorDetail::OutputDisabled { output: 2 }));
    assert!(e.msg.contains("output 3 is disabled"), "{}", e.msg);
    // Enabled again, the same arm is taken.
    assert_eq!(enabled(&enable(&mut r.c, 2, true)), [0, 1, 2]);
    r.c.ok(arm(tok, a));
    shutdown_driving(r.h, Some(r.d));
}

#[test]
fn disabling_an_output_a_generator_holds_is_refused_naming_it() {
    let mut r = start("enable-owned", false);
    let tok = r.c.acquire();
    let a = with_stim(&mut r.c, "A", sine(1000.0, &[(1, 0.0)]));
    r.c.ok(arm(tok, a));
    fire(&mut r.c, tok, a);
    run(&mut r.d, 0.1);
    let e =
        r.c.call(Command::StreamOutputEnable {
            output: 1,
            enabled: false,
        })
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    assert_eq!(
        e.detail,
        Some(ErrorDetail::OutputOwned {
            output: 1,
            owner: GenKey::Meas { meas: a },
        })
    );
    // Stopped and faded out, the output is free.
    r.c.ok(Command::GenStop {
        which: GenWhich::All,
    });
    run(&mut r.d, 0.2);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match r.c.call(Command::StreamOutputEnable {
            output: 1,
            enabled: false,
        }) {
            Ok(_) => break,
            Err(e) => {
                assert!(Instant::now() < deadline, "{e:?}");
                run(&mut r.d, 0.05);
            }
        }
    }
    assert_eq!(enabled(&r.c.state().stream), [0, 2]);
    // Not an output of the stream: invalid.
    let e =
        r.c.call(Command::StreamOutputEnable {
            output: 3,
            enabled: true,
        })
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Invalid, "{e:?}");
    shutdown_driving(r.h, Some(r.d));
}

#[test]
fn a_reopen_keeps_the_enabled_outputs() {
    let mut r = start("enable-reopen", false);
    enable(&mut r.c, 1, false);
    let before = r.c.state().stream;
    // A new session reopens the stream on its own configuration.
    r.c.ok(Command::FileNew { discard: true });
    let after = r.c.state().stream;
    assert!(after.epoch > before.epoch, "{after:?}");
    assert_eq!(enabled(&after), [0, 2]);
    // No graph on this backend: each output is a device channel.
    assert_eq!(after.open.unwrap().links, None);
    shutdown_driving(r.h, Some(r.d));
}

pub(crate) fn wait_connected(b: &FakeBackend, want: &[u16]) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while b.connected_outputs() != want {
        assert!(
            Instant::now() < deadline,
            "connected {:?}, not {want:?}",
            b.connected_outputs()
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

pub(crate) fn link_of(c: &mut Client, output: u16) -> OutputLink {
    let s = c.state().stream;
    let links = s.open.unwrap().links.unwrap();
    links.into_iter().find(|l| l.output == output).unwrap().link
}

/// The generator never links: arming and firing leave the graph as the enabled set made it.
/// Disabling removes only ac2's own link; a link made by hand stays and is shown, and one of
/// ac2's removed by hand is not made again.
#[test]
fn graph_links_follow_the_enabled_outputs_never_the_generator() {
    let mut r = start("enable-graph", true);
    wait_connected(&r.backend, &[0, 1, 2]);
    enable(&mut r.c, 2, false);
    wait_connected(&r.backend, &[0, 1]);
    assert_eq!(link_of(&mut r.c, 2), OutputLink::NotLinked);

    let tok = r.c.acquire();
    let a = with_stim(&mut r.c, "A", sine(1000.0, &[(1, 0.0)]));
    r.c.ok(arm(tok, a));
    fire(&mut r.c, tok, a);
    run(&mut r.d, 0.1);
    assert_eq!(
        r.backend.connected_outputs(),
        [0, 1],
        "firing links nothing"
    );
    r.c.ok(Command::GenStop {
        which: GenWhich::All,
    });
    run(&mut r.d, 0.2);
    assert_eq!(
        r.backend.connected_outputs(),
        [0, 1],
        "a fade's end unlinks nothing"
    );

    // Linked by hand while disabled: shown as someone else's, still silent, and enabling
    // does not take it over; disabling leaves it.
    r.backend.link_by_hand(2, "fake:playback_3");
    let s = enable(&mut r.c, 2, true);
    let l = s.open.unwrap().links.unwrap();
    assert_eq!(
        l[2].link,
        OutputLink::Others {
            ports: vec!["fake:playback_3".into()]
        }
    );
    enable(&mut r.c, 2, false);
    assert_eq!(r.backend.connected_outputs(), [0, 1, 2], "never removed");
    // A generator firing on output 1 meanwhile: output 2's loop hears not one sample.
    r.c.ok(arm(tok, a));
    fire(&mut r.c, tok, a);
    let m = r.c.measurement(Command::MeasCreate {
        config: spl("out 3 loop", 3),
    });
    r.c.ok(Command::MeasStart { meas: m.id });
    let mut meter = crate::stimulus::Meter {
        sub: Sub::connect(
            r.h.context(),
            r.h.data_endpoint(),
            &[format!("d/{}/levels", m.id.0).as_bytes()],
        ),
        seen_end: end_sample(&r.d),
    };
    let _ = meter.level(&mut r.d, 0.1);
    let (p, _) = meter.level(&mut r.d, 0.3);
    assert_eq!(p, f32::NEG_INFINITY, "linked by hand while disabled: zeros");
    r.c.ok(Command::GenStop {
        which: GenWhich::All,
    });
    run(&mut r.d, 0.2);

    // ac2's link on output 1 removed by hand: shown as not linked at the next look, and
    // not made again until the output is disabled and enabled.
    r.backend.unlink_by_hand(1, "fake:playback_2");
    let deadline = Instant::now() + Duration::from_secs(10);
    while link_of(&mut r.c, 1) != OutputLink::NotLinked {
        assert!(Instant::now() < deadline, "the removal never shows");
        run(&mut r.d, 0.05);
    }
    assert_eq!(r.backend.connected_outputs(), [0, 2]);
    enable(&mut r.c, 1, false);
    enable(&mut r.c, 1, true);
    assert_eq!(r.backend.connected_outputs(), [0, 1, 2]);
    shutdown_driving(r.h, Some(r.d));
}

/// A link made outside ac2 is carried to the new ports at a reopen, still someone else's.
#[test]
fn a_reopen_carries_links_made_outside() {
    let mut r = start("enable-carry", true);
    enable(&mut r.c, 2, false);
    r.backend.link_by_hand(2, "fake:in_9");
    let by_hand = OutputLink::Others {
        ports: vec!["fake:in_9".into()],
    };
    until_link(&mut r, 2, &by_hand);
    audio_after(&mut r);
    r.c.ok(Command::FileNew { discard: true });
    assert_eq!(
        link_of(&mut r.c, 2),
        OutputLink::Others {
            ports: vec!["fake:in_9".into()]
        }
    );
    assert!(matches!(link_of(&mut r.c, 0), OutputLink::Ours { .. }));
    shutdown_driving(r.h, Some(r.d));
}

/// Waits, driving the audio, until the keepalive's reading shows output `output` as `want`.
pub(crate) fn until_link(r: &mut crate::gen_fades::Rig, output: u16, want: &OutputLink) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while link_of(&mut r.c, output) != *want {
        assert!(
            Instant::now() < deadline,
            "output {} never {want:?}",
            output + 1
        );
        run(&mut r.d, 0.05);
    }
}

/// Waits, the audio standing still, until the keepalive's reading shows output `output` as
/// `want`: no audio flows after that reading.
fn until_link_still(c: &mut Client, output: u16, want: &OutputLink) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while link_of(c, output) != *want {
        assert!(
            Instant::now() < deadline,
            "output {} never {want:?}",
            output + 1
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Audio taken well after the reading the client has seen: the reading counts as the
/// graph's state, the host having lived on past it. Returns once a keepalive reports that
/// audio taken in, so the daemon's record of when audio last came is certain to be past it.
pub(crate) fn audio_after(r: &mut crate::gen_fades::Rig) {
    let ka = Sub::connect(r.h.context(), r.h.data_endpoint(), &[b"ka"]);
    std::thread::sleep(Duration::from_millis(300));
    run(&mut r.d, 0.1);
    handed_on(&ka, end_sample(&r.d));
}

/// Output 1's link of ac2's removed by hand and output 2 linked by hand to a spare input,
/// read by the keepalive and confirmed by the audio after it.
pub(crate) fn remove_and_link_by_hand(r: &mut crate::gen_fades::Rig) {
    wait_connected(&r.backend, &[0, 1, 2]);
    r.backend.unlink_by_hand(1, "fake:playback_2");
    r.backend.link_by_hand(2, "fake:in_9");
    until_link(r, 1, &OutputLink::NotLinked);
    until_link(r, 2, &ours_and_in_9());
    audio_after(r);
}

pub(crate) fn ours_and_in_9() -> OutputLink {
    OutputLink::Ours {
        port: "fake:playback_3".into(),
        others: vec!["fake:in_9".into()],
    }
}

/// ac2's link removed by hand stays removed through a reopen of the daemon's own: the new
/// ports are not linked behind the operator's back, also through a reopen that never
/// delivered a block. Disabled and enabled, it is linked again, also after the next reopen.
/// A link made by hand to an enabled output is carried, ac2's own link beside it.
#[test]
fn a_reopen_does_not_make_again_a_link_removed_by_hand() {
    let mut r = start("enable-held", true);
    remove_and_link_by_hand(&mut r);
    r.c.ok(Command::FileNew { discard: true });
    r.d = driver(&r.backend);
    assert_eq!(r.backend.connected_outputs(), [0, 2]);
    assert_eq!(link_of(&mut r.c, 1), OutputLink::NotLinked);
    assert_eq!(
        link_of(&mut r.c, 2),
        OutputLink::Ours {
            port: "fake:playback_3".into(),
            others: vec!["fake:in_9".into()],
        }
    );
    // And again, the stream between never stepped: still held, still carried.
    r.c.ok(Command::FileNew { discard: true });
    r.d = driver(&r.backend);
    assert_eq!(r.backend.connected_outputs(), [0, 2]);
    assert_eq!(link_of(&mut r.c, 1), OutputLink::NotLinked);
    r.c.ok(Command::FileNew { discard: true });
    r.d = driver(&r.backend);
    assert_eq!(r.backend.connected_outputs(), [0, 2]);
    enable(&mut r.c, 1, false);
    enable(&mut r.c, 1, true);
    assert_eq!(r.backend.connected_outputs(), [0, 1, 2]);
    until_link(&mut r, 2, &ours_and_in_9());
    // Released for good: the next reopen links it.
    r.c.ok(Command::FileNew { discard: true });
    r.d = driver(&r.backend);
    assert_eq!(r.backend.connected_outputs(), [0, 1, 2]);
    shutdown_driving(r.h, Some(r.d));
}

/// A reading taken after the last audio is no evidence: a host dying with the audio shows
/// our ports linked to nothing. The output is linked on the next stream.
#[test]
fn a_reading_after_the_last_audio_holds_nothing() {
    let mut r = start("enable-dying", true);
    wait_connected(&r.backend, &[0, 1, 2]);
    run(&mut r.d, 0.1);
    r.backend.unlink_by_hand(1, "fake:playback_2");
    until_link_still(&mut r.c, 1, &OutputLink::NotLinked);
    r.c.ok(Command::FileNew { discard: true });
    r.d = driver(&r.backend);
    assert_eq!(r.backend.connected_outputs(), [0, 1, 2]);
    shutdown_driving(r.h, Some(r.d));
}

/// Each output device has its own record: an output held on one is linked on another, and
/// held again back on the first.
#[test]
fn another_output_device_has_its_own_record() {
    use ac2_proto::model::{DeviceId, DeviceSelector};
    let mut r = start("enable-device", true);
    r.backend.second_output();
    remove_and_link_by_hand(&mut r);
    let first = r.c.state().stream.open.unwrap().config;
    let other = StreamConfig {
        output_device: DeviceSelector::Id {
            id: DeviceId(ac2_audio::fake::FAKE_SECOND_OUTPUT_ID.into()),
        },
        ..first.clone()
    };
    let s = r.c.stream(Command::StreamOpen { config: other });
    assert_eq!(
        s.open.unwrap().output_device.0,
        ac2_audio::fake::FAKE_SECOND_OUTPUT_ID
    );
    r.d = driver(&r.backend);
    assert_eq!(r.backend.connected_outputs(), [0, 1, 2]);
    assert!(matches!(link_of(&mut r.c, 2), OutputLink::Ours { others, .. } if others.is_empty()));
    r.c.ok(Command::StreamOpen { config: first });
    r.d = driver(&r.backend);
    assert_eq!(r.backend.connected_outputs(), [0, 2]);
    assert_eq!(link_of(&mut r.c, 2), ours_and_in_9());
    shutdown_driving(r.h, Some(r.d));
}

/// The record belongs to the device the stream opened, however the client named it: opened
/// as the default and then by its id, the output held stays held and the link made by hand
/// is made again.
#[test]
fn the_default_device_named_by_its_id_keeps_its_record() {
    use ac2_proto::model::{DeviceId, DeviceSelector};
    let mut r = start("enable-device-id", true);
    remove_and_link_by_hand(&mut r);
    let default = r.c.state().stream.open.unwrap().config;
    assert_eq!(default.output_device, DeviceSelector::Default);
    let named = StreamConfig {
        output_device: DeviceSelector::Id {
            id: DeviceId(ac2_audio::fake::FAKE_DEVICE_ID.into()),
        },
        ..default
    };
    r.c.ok(Command::StreamOpen { config: named });
    r.d = driver(&r.backend);
    assert_eq!(r.backend.connected_outputs(), [0, 2]);
    assert_eq!(link_of(&mut r.c, 1), OutputLink::NotLinked);
    assert_eq!(link_of(&mut r.c, 2), ours_and_in_9());
    shutdown_driving(r.h, Some(r.d));
}

/// A replay has no graph and says nothing of its links: after a detour through one, the live
/// stream opened again on the same device keeps the output whose link was removed by hand
/// unlinked and makes again the link made by hand.
#[test]
fn a_replay_between_keeps_what_was_linked_by_hand() {
    use ac2_proto::model::{RecordingRef, ReplayPace};
    let mut r = start("enable-replay", true);
    remove_and_link_by_hand(&mut r);
    let live = r.c.state().stream.open.unwrap().config;
    crate::gen_fades::record(&mut r.c, "detour");
    run(&mut r.d, 0.2);
    r.c.ok(Command::RecStop);
    let s = r.c.stream(Command::StreamReplay {
        recording: RecordingRef::Name {
            name: "detour".into(),
        },
        pace: ReplayPace::Fast,
    });
    assert_eq!(s.open.unwrap().links, None, "a replay has no graph");
    r.c.ok(Command::StreamOpen { config: live });
    r.d = driver(&r.backend);
    assert_eq!(r.backend.connected_outputs(), [0, 2]);
    assert_eq!(link_of(&mut r.c, 1), OutputLink::NotLinked);
    assert_eq!(
        link_of(&mut r.c, 2),
        OutputLink::Ours {
            port: "fake:playback_3".into(),
            others: vec!["fake:in_9".into()],
        }
    );
    shutdown_driving(r.h, Some(r.d));
}

/// Waits until the stream is as `ok` says.
fn wait_stream(c: &mut Client, what: &str, ok: &dyn Fn(&Stream) -> bool) -> Stream {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let s = c.state().stream;
        if ok(&s) {
            return s;
        }
        assert!(Instant::now() < deadline, "{what}: {s:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A daemon on a device running in real time, outputs 0 and 1 enabled; output 1's link of
/// ac2's removed by hand and output 0 linked by hand to a spare input, read by the keepalive
/// and the audio run on past that reading. The stream as it then stands.
fn recovery_rig(name: &str) -> (ac2d::Handle, Client, FakeBackend, Stream) {
    init_log();
    let backend = realtime_rig();
    backend.patch_graph();
    let h = ac2d::Daemon::start(config(backend.clone(), inproc(name))).unwrap();
    let (mut c, _sub) = connect(&h, &[]);
    c.ok(Command::StreamOpen {
        config: StreamConfig {
            output_channels: 2,
            enabled_outputs: vec![0, 1],
            ..stream(true)
        },
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    while backend.connected_outputs() != [0, 1] {
        assert!(
            Instant::now() < deadline,
            "{:?}",
            backend.connected_outputs()
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    backend.unlink_by_hand(1, "fake:playback_2");
    backend.link_by_hand(0, "fake:in_9");
    let before =
        wait_stream(&mut c, "the keepalive's reading", &|s| {
            s.open.as_ref().and_then(|o| o.links.as_ref()).is_some_and(|l| {
            l[1].link == OutputLink::NotLinked
                && matches!(&l[0].link, OutputLink::Ours { others, .. } if !others.is_empty())
        })
        });
    // The record takes the reading once audio has flowed well past it.
    std::thread::sleep(Duration::from_millis(400));
    (h, c, backend, before)
}

/// Output 1 unlinked and output 0 linked to its playback port and, by hand, the spare input.
fn assert_held_and_carried(s: Stream, backend: &FakeBackend) {
    assert_eq!(enabled(&s), [0, 1], "the set kept");
    let links = s.open.unwrap().links.unwrap();
    assert_eq!(links[1].link, OutputLink::NotLinked, "{links:?}");
    assert_eq!(
        links[0].link,
        OutputLink::Ours {
            port: "fake:playback_1".into(),
            others: vec!["fake:in_9".into()],
        }
    );
    assert_eq!(backend.connected_outputs(), [0]);
}

/// A reopen after the audio stopped (the driver reset itself) keeps the enabled set, the
/// output whose link of ac2's was removed by hand unlinked, and the links made by hand.
#[test]
fn a_recovery_reopen_keeps_the_set_and_what_was_removed_by_hand() {
    let (h, mut c, backend, before) = recovery_rig("enable-recovery");
    backend.driver_reset(FS, BLOCK);
    let after = wait_stream(&mut c, "the stream reopened", &|s| {
        s.epoch != before.epoch && s.stopped.is_none() && s.open.is_some()
    });
    assert_held_and_carried(after, &backend);
    drop(c);
    h.shutdown();
}

/// A recovery reopen that opens but never delivers a block stops in turn; the attempt after
/// it still leaves the output held: nothing read on the silent stream releases it.
#[test]
fn slow_a_recovery_reopen_that_never_delivers_keeps_the_held_output() {
    let (h, mut c, backend, before) = recovery_rig("enable-recovery-silent");
    backend.open_silent(1);
    backend.driver_reset(FS, BLOCK);
    // The reset's reopen is silent and stops in turn; the attempt after it delivers.
    let after = wait_stream(&mut c, "the stream reopened after the silent one", &|s| {
        s.epoch.0 >= before.epoch.0 + 2 && s.stopped.is_none() && s.open.is_some()
    });
    assert_held_and_carried(after, &backend);
    drop(c);
    h.shutdown();
}

/// A toggle is stored as the rig's resume stream at once, and the next daemon reopens with it.
#[test]
fn a_toggle_is_stored_to_resume_and_survives_a_restart() {
    use crate::resume::{on_disk, opened, resume, start_on};
    let dir = tempfile::tempdir().unwrap();
    let backend = manual_rig();
    let h = start_on("enable-resume-1", dir.path(), backend.clone());
    let (mut c, _sub) = connect(&h, &[]);
    resume(&mut c, true);
    c.ok(Command::StreamOpen {
        config: stream(true),
    });
    enable(&mut c, 1, false);
    assert_eq!(on_disk(dir.path()).unwrap().enabled_outputs, [0]);
    assert_eq!(c.state().rig.resume_stream.unwrap().enabled_outputs, [0]);
    drop(c);
    h.shutdown();

    let h = start_on("enable-resume-2", dir.path(), manual_rig());
    let (mut c, _sub) = connect(&h, &[]);
    assert_eq!(opened(&mut c, "the resume").config.enabled_outputs, [0]);
    drop(c);
    h.shutdown();
}

/// The loopback's output disabled by hand stays disabled across a restart: the resume opens
/// the stored set as it is, while a client's open naming the loopback enables it again.
#[test]
fn a_loopback_output_disabled_by_hand_stays_disabled_after_a_restart() {
    use crate::resume::{on_disk, opened, resume, start_on};
    let dir = tempfile::tempdir().unwrap();
    let h = start_on("enable-loop-resume-1", dir.path(), manual_rig());
    let (mut c, _sub) = connect(&h, &[]);
    resume(&mut c, true);
    c.ok(Command::StreamOpen {
        config: stream(true),
    });
    assert_eq!(enabled(&enable(&mut c, 0, false)), [1]);
    assert_eq!(on_disk(dir.path()).unwrap().enabled_outputs, [1]);
    drop(c);
    h.shutdown();

    let h = start_on("enable-loop-resume-2", dir.path(), manual_rig());
    let (mut c, _sub) = connect(&h, &[]);
    let o = opened(&mut c, "the resume");
    assert_eq!(
        o.config.enabled_outputs,
        [1],
        "the resume keeps the loopback disabled"
    );
    let s = c.stream(Command::StreamOpen { config: o.config });
    assert_eq!(enabled(&s), [0, 1], "a client's open names the loopback");
    drop(c);
    h.shutdown();
}

/// A loopback detection's burst on an output the open stream has disabled is refused,
/// naming the output: a disabled output never sounds.
#[test]
fn a_detection_on_a_disabled_output_is_refused_naming_it() {
    let mut r = start("enable-detect", false);
    enable(&mut r.c, 2, false);
    let open = r.c.state().stream.open.unwrap();
    let tok = r.c.acquire();
    let e =
        r.c.call(Command::StreamDetectLoopback {
            lease_token: tok,
            backend: open.backend,
            input_device: open.input_device.clone(),
            output_device: open.output_device.clone(),
            output: 2,
            level: ac2_proto::units::Dbfs(-30.0),
        })
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    assert_eq!(e.detail, Some(ErrorDetail::OutputDisabled { output: 2 }));
    assert!(e.msg.contains("output 3 is disabled"), "{}", e.msg);
    shutdown_driving(r.h, Some(r.d));
}

/// Naming the loopback enables its output, whatever the open names: the reference hears only
/// what that output plays, so a fresh open never leaves the transfer and the timing check
/// without it.
#[test]
fn the_loopback_output_opens_enabled() {
    let h = ac2d::Daemon::start(config(manual_rig(), inproc("enable-loopback"))).unwrap();
    let (mut c, _sub) = connect(&h, &[]);
    let s = c.stream(Command::StreamOpen {
        config: StreamConfig {
            enabled_outputs: Vec::new(),
            ..stream(true)
        },
    });
    assert_eq!(enabled(&s), [0]);
    let s = c.stream(Command::StreamOpen {
        config: StreamConfig {
            enabled_outputs: vec![1],
            ..stream(true)
        },
    });
    assert_eq!(enabled(&s), [0, 1]);
    // Without a loopback nothing is added.
    let s = c.stream(Command::StreamOpen {
        config: StreamConfig {
            enabled_outputs: Vec::new(),
            ..stream(false)
        },
    });
    assert_eq!(enabled(&s), [] as [u16; 0]);
    drop(c);
    h.shutdown();
}
