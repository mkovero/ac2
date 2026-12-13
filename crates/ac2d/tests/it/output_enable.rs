//! Enabled outputs: only an enabled output takes a generator, disabling one a generator holds
//! is refused naming it, the set survives a reopen, and on a graph host the links follow the
//! enabled set alone: the generator never links, and a link made outside ac2 is never removed
//! nor made again behind the operator's back. Against the real daemon on the fake rig of
//! `gen_fades` (three outputs, the loopback on output 0).
#![allow(clippy::unwrap_used)]

use std::time::{Duration, Instant};

use ac2_audio::FakeBackend;
use ac2_proto::model::{GenKey, GenWhich, OutputLink, Stream};
use ac2_proto::{Command, ErrorCode, ErrorDetail, ReplyBody};

use crate::common::*;
use crate::gen_fades::{arm, fire, sine, start, with_stim};

fn enable(c: &mut Client, output: u16, enabled: bool) -> Stream {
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

fn wait_connected(b: &FakeBackend, want: &[u16]) {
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

fn link_of(c: &mut Client, output: u16) -> OutputLink {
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
