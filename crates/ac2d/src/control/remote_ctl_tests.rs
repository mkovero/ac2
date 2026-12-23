use super::*;

/// A new joiner counts its streams from 0 again: a `Track` sent for an old joiner's stream
/// would otherwise read as sent for the new one's and never be sent.
#[test]
fn track_sent_is_cleared_with_the_joiner() {
    let mut r = RemoteCtl::new();
    r.track_sent.insert(RigId(2), 0);
    r.forget_joined();
    assert!(r.track_sent.is_empty());
    assert!(r.unvouched_frozen.is_empty());
}

/// Audio arriving counts as the audio's link whatever the control connection says; with none
/// arriving only a link that is up does.
#[test]
fn arriving_audio_counts_as_its_link() {
    let gone = RemoteLink::Unreachable { since: WallNs(1) };
    assert!(audio_up(&gone, 390_000.0));
    assert!(audio_up(&RemoteLink::Connecting, 390_000.0));
    assert!(audio_up(&RemoteLink::Up, 0.0));
    assert!(!audio_up(&gone, 0.0));
    assert!(!audio_up(&RemoteLink::NetworkOff, 0.0));
}
