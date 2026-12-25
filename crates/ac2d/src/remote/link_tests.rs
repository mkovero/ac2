//! How a link reads the other rig: told its network went off, back, lost without a word,
//! and what it finds on return taking precedence.

use std::time::{Duration, Instant};

use ac2_proto::model::RemoteLink;
use ac2_proto::units::RigId;
use ac2_zmq::MonitorEvent;

use super::{Health, KEY_FAILURES, SILENT_AFTER, audio_rate, refuses_the_key};

const PAIRED: RigId = RigId(7);

/// The ctrl connection starting over leaves the data connection's audio the paired rig's
/// until `hello` is answered; a data connection that started over too waits for the answer,
/// and another rig's answer ends it.
#[test]
fn a_ctrl_connection_starting_over_keeps_the_audio() {
    let again = |h: &mut Health, ctrl| {
        h.event(ctrl, MonitorEvent::Disconnected);
        h.event(ctrl, MonitorEvent::Connected);
        h.event(ctrl, MonitorEvent::HandshakeSucceeded);
    };
    let mut h = up(Instant::now());
    again(&mut h, true);
    h.welcomed = false;
    assert!(h.takes_data(), "the data connection never broke");
    again(&mut h, false);
    assert!(!h.takes_data(), "a new one, and nobody has answered yet");
    assert!(h.welcome(PAIRED, PAIRED));
    h.welcomed = false;
    assert!(h.takes_data(), "answered while it was up");
    assert!(!h.welcome(RigId(9), PAIRED));
    assert!(!h.takes_data(), "another rig");

    let mut h = up(Instant::now());
    h.told_network_off();
    assert!(!h.takes_data(), "its network is off");
}

/// A data connection that starts over while the ctrl connection is down is nobody's until
/// `hello` is answered again: the last answer came over a connection that is gone.
#[test]
fn a_new_data_connection_needs_a_ctrl_connection_to_vouch_for_it() {
    let mut h = up(Instant::now());
    dropped(&mut h);
    h.event(false, MonitorEvent::Connected);
    h.event(false, MonitorEvent::HandshakeSucceeded);
    // The ctrl connection is back, and asks who answers.
    h.event(true, MonitorEvent::Connected);
    h.event(true, MonitorEvent::HandshakeSucceeded);
    h.welcomed = false;
    assert!(!h.takes_data());
    assert!(h.welcome(PAIRED, PAIRED));
    assert!(h.takes_data());
}

/// Audio of the second in which the rig said it goes, or another answered, is no audio
/// still arriving: a rate would keep the pair's clocks counted.
#[test]
fn a_rig_said_gone_has_no_audio_rate() {
    let rate = |link| audio_rate(&link, 96_000, Duration::from_millis(500));
    assert_eq!(rate(RemoteLink::NetworkOff), 0.0);
    assert_eq!(rate(RemoteLink::OtherRig { found: RigId(9) }), 0.0);
    assert_eq!(rate(RemoteLink::Up), 192_000.0);
    assert_eq!(
        rate(RemoteLink::Unreachable {
            since: ac2_proto::units::WallNs(1)
        }),
        192_000.0
    );
}

/// A link up and answering at `t0`.
fn up(t0: Instant) -> Health {
    let mut h = Health::new(t0);
    for ctrl in [true, false] {
        h.event(ctrl, MonitorEvent::Connected);
        h.event(ctrl, MonitorEvent::HandshakeSucceeded);
    }
    assert!(h.welcome(PAIRED, PAIRED));
    assert_eq!(h.status(t0), RemoteLink::Up);
    h
}

/// Its connections end as a closing pair ends them.
fn dropped(h: &mut Health) {
    for ctrl in [true, false] {
        h.event(ctrl, MonitorEvent::Disconnected);
    }
}

#[test]
fn told_network_off_it_reads_so_until_welcomed_again() {
    let t0 = Instant::now();
    let mut h = up(t0);
    h.told_network_off();
    dropped(&mut h);
    assert_eq!(h.status(t0), RemoteLink::NetworkOff);
    // Long past the time a silent link reads unreachable.
    let later = t0 + SILENT_AFTER * 4;
    assert_eq!(h.status(later), RemoteLink::NetworkOff);
    for ctrl in [true, false] {
        h.event(ctrl, MonitorEvent::Connected);
        h.event(ctrl, MonitorEvent::HandshakeSucceeded);
    }
    h.heard = later;
    assert!(h.welcome(PAIRED, PAIRED));
    assert_eq!(h.status(later), RemoteLink::Up);
}

#[test]
fn lost_without_a_word_it_reads_unreachable() {
    let t0 = Instant::now();
    let mut h = up(t0);
    dropped(&mut h);
    let later = t0 + SILENT_AFTER + Duration::from_secs(1);
    assert!(matches!(h.status(later), RemoteLink::Unreachable { .. }));
}

#[test]
fn what_it_finds_on_return_comes_before_network_off() {
    let t0 = Instant::now();

    // Another rig answers at the address.
    let mut h = up(t0);
    h.told_network_off();
    dropped(&mut h);
    assert!(!h.welcome(RigId(9), PAIRED));
    assert_eq!(h.status(t0), RemoteLink::OtherRig { found: RigId(9) });

    // It came back without this rig admitted.
    let mut h = up(t0);
    h.told_network_off();
    dropped(&mut h);
    h.event(true, MonitorEvent::Connected);
    h.event(true, MonitorEvent::HandshakeFailedAuth { status: 400 });
    assert_eq!(h.status(t0), RemoteLink::NotAdmitted);

    // It came back with another key.
    let mut h = up(t0);
    h.told_network_off();
    dropped(&mut h);
    for _ in 0..KEY_FAILURES {
        h.event(true, MonitorEvent::Connected);
        h.event(true, MonitorEvent::HandshakeFailedNoDetail { errno: 0 });
    }
    assert_eq!(h.status(t0), RemoteLink::KeyChanged);
}

/// A rig just restarted refuses a request while it reads its session: that is no word on
/// this rig's key, so the link must not read as not admitted.
#[test]
fn a_rig_restoring_its_session_does_not_refuse_the_key() {
    assert!(!refuses_the_key(&ac2_proto::ProtoError::restoring()));
    let revoked = ac2_proto::ProtoError {
        detail: None,
        ..ac2_proto::ProtoError::restoring()
    };
    assert!(refuses_the_key(&revoked));
}
