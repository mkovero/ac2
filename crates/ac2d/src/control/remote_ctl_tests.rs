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

const FAR: RigId = RigId(2);

fn far() -> RigPeer {
    RigPeer {
        rig: FAR,
        name: "far".into(),
        ctrl: "tcp://10.0.0.5:7000".into(),
        key: "k".repeat(40),
        shared_clock: false,
    }
}

/// A rig whose audio arrives is not followed to another address, its control connection
/// silent or not; with no audio it is.
#[test]
fn a_rig_whose_audio_arrives_is_not_followed() {
    let mut r = RemoteCtl::new();
    let p = far();
    r.adverts.insert(
        p.key.clone(),
        ac2_discovery::Rig {
            instance: "far._ac2._tcp.local.".into(),
            advert: ac2_discovery::Advert {
                name: "far".into(),
                version: "0".into(),
                proto: 1,
                fingerprint: "f".into(),
                server_key: p.key.clone(),
            },
            host: "far.local".into(),
            addresses: vec![std::net::Ipv4Addr::new(10, 0, 0, 9).into()],
            port: 7000,
        },
    );
    let gone = RemoteLink::Unreachable { since: WallNs(1) };
    r.link_state.insert(FAR, (gone.clone(), 390_000.0, 0));
    assert_eq!(r.moved(&p, WallNs(2)), None);
    r.link_state.insert(FAR, (gone, 0.0, 0));
    assert_eq!(
        r.moved(&p, WallNs(2)).as_deref(),
        Some("tcp://10.0.0.9:7000")
    );
}

/// An ended link's last report goes with it: its audio's rate would count for the next.
#[test]
fn an_ended_link_leaves_no_state() {
    let mut r = RemoteCtl::new();
    r.link_state.insert(FAR, (RemoteLink::Up, 390_000.0, 0));
    r.keep(&[far()]);
    assert!(r.link_state.is_empty(), "no link to it runs");
}

/// What the other rig last said of its clocks counts for a minute without another word; a
/// stated pair rests on none of it, so nothing of it ends there.
#[test]
fn a_rig_not_heard_from_keeps_its_clocks_a_minute() {
    let mut r = RemoteCtl::new();
    let s = Duration::from_secs;
    assert!(!r.clocks_count(FAR, true, s(1)), "never heard");
    r.sources_at.insert(FAR, s(100));
    assert!(r.clocks_count(FAR, false, s(160)));
    assert!(!r.clocks_count(FAR, false, s(161)));
    assert!(r.clocks_count(FAR, true, s(10_000)));
}
