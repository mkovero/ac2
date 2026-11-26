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
