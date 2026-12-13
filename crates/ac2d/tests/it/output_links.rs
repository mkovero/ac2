//! The output devices' link records across what a stream goes through: a daemon restart
//! with the host graph still up, a link made outside ac2 whose port is not back yet at a
//! reopen, and a playback port that vanishes mid-stream. Against the real daemon on the fake
//! rig with its simulated host graph.
#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::time::{Duration, Instant};

use ac2_audio::FakeBackend;
use ac2_proto::Command;
use ac2_proto::model::{OutputLink, StreamConfig};

use crate::common::*;
use crate::gen_fades::start;
use crate::output_enable::{audio_after, link_of, until_link, wait_connected};

/// Runs the audio until `ok` holds for the stream's links as the client sees them.
fn until_links(
    c: &mut Client,
    d: &mut ac2_audio::FakeDriver,
    what: &str,
    ok: &dyn Fn(&[ac2_proto::model::OutputLinks]) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let s = c.state().stream;
        if s.open
            .as_ref()
            .and_then(|o| o.links.as_deref())
            .is_some_and(ok)
        {
            return;
        }
        assert!(Instant::now() < deadline, "{what}: {s:?}");
        run(d, 0.05);
    }
}

/// Runs the audio until the rig settings' `output_links` satisfy `ok`.
fn until_stored(
    dir: &Path,
    d: &mut ac2_audio::FakeDriver,
    ok: &dyn Fn(&serde_json::Value) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        std::thread::sleep(Duration::from_millis(100));
        run(d, 0.1);
        let rj = crate::rig_meas::rig_json(dir);
        let l = &rj["output_links"];
        if ok(l) {
            return;
        }
        assert!(Instant::now() < deadline, "never stored: {l}");
    }
}

/// A daemon on `dir`'s rig settings, the host's boot named `boot`.
fn start_boot(name: &str, dir: &Path, backend: FakeBackend, boot: &str) -> ac2d::Handle {
    let mut cfg = crate::resume::daemon(name, dir, backend, false);
    cfg.boot_id = ac2d::BootIdSource::Stated(boot.into());
    ac2d::Daemon::start(cfg).unwrap()
}

fn graph_rig() -> FakeBackend {
    let b = manual_rig();
    b.patch_graph();
    b
}

/// The output held and the link made by hand are kept in the rig settings: the daemon
/// started again (a deploy, the host graph still up) resumes the stream with the held
/// output unlinked and the link made by hand made again.
#[test]
fn what_was_linked_by_hand_survives_a_daemon_restart() {
    use crate::resume::{opened, resume};
    let dir = tempfile::tempdir().unwrap();
    let backend = graph_rig();
    let h = start_boot("links-restart-1", dir.path(), backend.clone(), "boot-a");
    let (mut c, _sub) = connect(&h, &[]);
    resume(&mut c, true);
    c.ok(Command::StreamOpen {
        config: stream(true),
    });
    let mut d = driver(&backend);
    wait_connected(&backend, &[0, 1]);
    backend.unlink_by_hand(1, "fake:playback_2");
    backend.link_by_hand(0, "fake:in_9");
    until_links(&mut c, &mut d, "the keepalive's reading", &|l| {
        l[1].link == OutputLink::NotLinked
            && matches!(&l[0].link, OutputLink::Ours { others, .. } if !others.is_empty())
    });
    // Audio after the reading confirms it; the record then goes to the rig settings.
    until_stored(dir.path(), &mut d, &|l| {
        l[0]["held"] == serde_json::json!([1]) && l[0]["foreign"]["0"][0] == "fake:in_9"
    });
    let l = &crate::rig_meas::rig_json(dir.path())["output_links"];
    assert_eq!(l[0]["backend"], "fake", "{l}");
    assert_eq!(l[0]["device"], ac2_audio::fake::FAKE_DEVICE_ID, "{l}");
    assert_eq!(l[0]["boot"], "boot-a", "{l}");
    drop(c);
    shutdown_driving(h, Some(d));

    let backend = graph_rig();
    let h = start_boot("links-restart-2", dir.path(), backend.clone(), "boot-a");
    let (mut c, _sub) = connect(&h, &[]);
    let o = opened(&mut c, "the resume");
    let links = o.links.unwrap();
    assert_eq!(links[1].link, OutputLink::NotLinked, "{links:?}");
    assert_eq!(
        links[0].link,
        OutputLink::Ours {
            port: "fake:playback_1".into(),
            others: vec!["fake:in_9".into()],
        }
    );
    assert_eq!(backend.connected_outputs(), [0]);
    drop(c);
    shutdown_driving(h, backend.take_driver());
}

/// A link made by hand whose other end is not there at a reopen (the other client not
/// started again yet) stays recorded through the readings without it, and is made as soon
/// as that port is back.
#[test]
fn a_link_made_outside_is_made_again_once_its_port_is_back() {
    let mut r = start("links-remake", true);
    wait_connected(&r.backend, &[0, 1, 2]);
    r.backend.link_by_hand(2, "other:in_1");
    let carried = OutputLink::Ours {
        port: "fake:playback_3".into(),
        others: vec!["other:in_1".into()],
    };
    until_link(&mut r, 2, &carried);
    audio_after(&mut r);
    // The other client goes as the stream reopens: its port and its links are gone.
    r.backend.port_absent("other:in_1", true);
    r.c.ok(Command::FileNew { discard: true });
    r.d = driver(&r.backend);
    assert!(matches!(link_of(&mut r.c, 2), OutputLink::Ours { others, .. } if others.is_empty()));
    // Readings without the link, the audio flowing well past them: no evidence it was
    // removed. Another reopen still tries it.
    run(&mut r.d, 1.0);
    audio_after(&mut r);
    r.c.ok(Command::FileNew { discard: true });
    r.d = driver(&r.backend);
    run(&mut r.d, 0.5);
    assert!(matches!(link_of(&mut r.c, 2), OutputLink::Ours { others, .. } if others.is_empty()));
    r.backend.port_absent("other:in_1", false);
    until_link(&mut r, 2, &carried);
    shutdown_driving(r.h, Some(r.d));
}

/// A playback port that vanishes mid-stream (its device unplugged) reads as no port, never
/// as ac2's link removed by hand: back, the next stream links it.
#[test]
fn a_vanished_playback_port_is_no_port_and_holds_nothing() {
    let mut r = start("links-vanish", true);
    wait_connected(&r.backend, &[0, 1, 2]);
    r.backend.port_absent("fake:playback_2", true);
    until_link(&mut r, 1, &OutputLink::NoPort);
    audio_after(&mut r);
    r.backend.port_absent("fake:playback_2", false);
    r.c.ok(Command::FileNew { discard: true });
    r.d = driver(&r.backend);
    assert_eq!(r.backend.connected_outputs(), [0, 1, 2]);
    shutdown_driving(r.h, Some(r.d));
}

/// A change by hand made just before a client closes the stream, within one keepalive, is
/// read at the close and counted once the audio passes it.
#[test]
fn a_removal_just_before_a_close_is_seen() {
    let backend = realtime_rig();
    backend.patch_graph();
    let h = ac2d::Daemon::start(config(backend.clone(), inproc("links-close"))).unwrap();
    let (mut c, _sub) = connect(&h, &[]);
    let open = StreamConfig {
        output_channels: 2,
        enabled_outputs: vec![0, 1],
        ..stream(true)
    };
    c.ok(Command::StreamOpen {
        config: open.clone(),
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    while backend.connected_outputs() != [0, 1] {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    // Long after the open's own reading, so a keepalive has read the links as they were.
    std::thread::sleep(Duration::from_millis(600));
    backend.unlink_by_hand(1, "fake:playback_2");
    c.ok(Command::StreamClose);
    c.ok(Command::StreamOpen { config: open });
    assert_eq!(backend.connected_outputs(), [0]);
    drop(c);
    h.shutdown();
}

/// After a reboot or a power cut the host's graph is new: nothing in it was removed by hand
/// and no link made outside ac2 is left. The record of the earlier boot is dropped: the
/// held output is linked again, the link made by hand is not made, and the rig settings
/// keep no record.
#[test]
fn a_reboot_ends_what_was_linked_or_unlinked_by_hand() {
    use crate::resume::{opened, resume};
    let dir = tempfile::tempdir().unwrap();
    let backend = graph_rig();
    let h = start_boot("links-reboot-1", dir.path(), backend.clone(), "boot-a");
    let (mut c, _sub) = connect(&h, &[]);
    resume(&mut c, true);
    c.ok(Command::StreamOpen {
        config: stream(true),
    });
    let mut d = driver(&backend);
    wait_connected(&backend, &[0, 1]);
    backend.unlink_by_hand(1, "fake:playback_2");
    backend.link_by_hand(0, "fake:in_9");
    until_stored(dir.path(), &mut d, &|l| {
        l[0]["held"] == serde_json::json!([1]) && l[0]["foreign"]["0"][0] == "fake:in_9"
    });
    drop(c);
    shutdown_driving(h, Some(d));

    let backend = graph_rig();
    let h = start_boot("links-reboot-2", dir.path(), backend.clone(), "boot-b");
    let (mut c, _sub) = connect(&h, &[]);
    let links = opened(&mut c, "the resume").links.unwrap();
    let plain = |k: u16| OutputLink::Ours {
        port: format!("fake:playback_{}", k + 1),
        others: Vec::new(),
    };
    assert_eq!(links[0].link, plain(0), "{links:?}");
    assert_eq!(links[1].link, plain(1), "{links:?}");
    assert_eq!(backend.connected_outputs(), [0, 1]);
    let mut d = driver(&backend);
    until_stored(dir.path(), &mut d, &|l| l == &serde_json::json!([]));
    drop(c);
    shutdown_driving(h, Some(d));
}

/// A playback port that vanishes from an output also linked by hand elsewhere reads as no
/// port: its link of ac2's went with the port, not by hand, and nothing is held.
#[test]
fn a_vanished_playback_port_beside_a_link_by_hand_holds_nothing() {
    let mut r = start("links-vanish-foreign", true);
    wait_connected(&r.backend, &[0, 1, 2]);
    r.backend.link_by_hand(1, "fake:in_9");
    until_link(
        &mut r,
        1,
        &OutputLink::Ours {
            port: "fake:playback_2".into(),
            others: vec!["fake:in_9".into()],
        },
    );
    audio_after(&mut r);
    r.backend.port_absent("fake:playback_2", true);
    until_link(&mut r, 1, &OutputLink::NoPort);
    audio_after(&mut r);
    run(&mut r.d, 0.5);
    audio_after(&mut r);
    r.backend.port_absent("fake:playback_2", false);
    r.c.ok(Command::FileNew { discard: true });
    r.d = driver(&r.backend);
    assert_eq!(r.backend.connected_outputs(), [0, 1, 2]);
    shutdown_driving(r.h, Some(r.d));
}

/// Of two links made by hand on one output, the one whose port is not back at a reopen
/// stays recorded, through readings that show only the other, across a daemon restart, and
/// is made again once its port is back.
#[test]
fn of_two_links_by_hand_the_missing_one_is_kept_until_its_port_is_back() {
    use crate::resume::{opened, resume};
    let dir = tempfile::tempdir().unwrap();
    let backend = graph_rig();
    let h = start_boot("links-two-1", dir.path(), backend.clone(), "boot-a");
    let (mut c, _sub) = connect(&h, &[]);
    resume(&mut c, true);
    c.ok(Command::StreamOpen {
        config: stream(true),
    });
    let mut d = driver(&backend);
    wait_connected(&backend, &[0, 1]);
    // Linked in the order the host lists them, not sorted: the record sorts.
    backend.link_by_hand(0, "z:in");
    backend.link_by_hand(0, "a:in");
    let both = serde_json::json!(["a:in", "z:in"]);
    until_stored(dir.path(), &mut d, &|l| l[0]["foreign"]["0"] == both);
    // The other client of `z:in` goes as the stream reopens.
    backend.port_absent("z:in", true);
    c.ok(Command::FileNew { discard: true });
    let mut d = driver(&backend);
    let only_a = |l: &[ac2_proto::model::OutputLinks]| matches!(&l[0].link, OutputLink::Ours { others, .. } if others == &["a:in"]);
    until_links(&mut c, &mut d, "a:in made again", &only_a);
    run(&mut d, 1.0);
    until_stored(dir.path(), &mut d, &|l| l[0]["foreign"]["0"] == both);
    drop(c);
    shutdown_driving(h, Some(d));

    let backend = graph_rig();
    backend.port_absent("z:in", true);
    let h = start_boot("links-two-2", dir.path(), backend.clone(), "boot-a");
    let (mut c, _sub) = connect(&h, &[]);
    let o = opened(&mut c, "the resume");
    assert!(only_a(&o.links.unwrap()));
    let mut d = driver(&backend);
    run(&mut d, 1.0);
    until_stored(dir.path(), &mut d, &|l| l[0]["foreign"]["0"] == both);
    backend.port_absent("z:in", false);
    until_links(&mut c, &mut d, "z:in made again", &|l| {
        matches!(&l[0].link, OutputLink::Ours { others, .. }
            if others.len() == 2 && others.contains(&"z:in".to_owned()))
    });
    drop(c);
    shutdown_driving(h, Some(d));
}
