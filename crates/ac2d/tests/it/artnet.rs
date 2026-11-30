//! Art-Net cues end to end on the fake rig: a UDP receiver on the loopback interface is the
//! rig's Art-Net node. The target is rev-guarded, a test frame arrives, the cue frame (HTP
//! over the cues' current levels) is sent at once on a change and again every second, and a
//! clean shutdown sends every cue's `ok` levels.
#![allow(clippy::unwrap_used)]

use crate::common;

use std::net::{SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use ac2_client::{Client, ClientError};
use ac2_proto::model::{
    ArtnetFade, ArtnetTarget, Cue, CueAction, LeqConfig, LeqWindow, MeasConfig, MeasKind,
    PeakWeighting, PortAddress, SplConfig, TimeWeighting, Weighting, dmx_list_text, parse_dmx_list,
};
use ac2_proto::units::{Db, DbSpl, MeasId, Rev, Seconds};
use ac2_proto::{Command, ErrorCode, ErrorDetail};
use ac2d::Daemon;
use common::*;

const WAIT: Duration = Duration::from_secs(20);

async fn connect(h: &ac2d::Handle) -> Client {
    mirror(h, "ac2d-artnet-test").await
}

/// One received ArtDmx packet.
struct Frame {
    sub_uni: u8,
    net: u8,
    data: Vec<u8>,
    at: Instant,
}

impl Frame {
    /// Channel `n` (1–512).
    fn ch(&self, n: usize) -> u8 {
        self.data[n - 1]
    }
}

/// The node: a socket on the loopback interface.
struct Node(UdpSocket);

impl Node {
    fn new() -> Self {
        let s = UdpSocket::bind("127.0.0.1:0").unwrap();
        s.set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        Self(s)
    }

    fn addr(&self) -> SocketAddr {
        self.0.local_addr().unwrap()
    }

    /// The next frame `want` accepts (others are skipped).
    fn until(&self, what: &str, mut want: impl FnMut(&Frame) -> bool) -> Frame {
        let deadline = Instant::now() + WAIT;
        let mut buf = [0u8; 1024];
        loop {
            assert!(
                Instant::now() < deadline,
                "no frame with {what} within {WAIT:?}"
            );
            let Ok(n) = self.0.recv(&mut buf) else {
                continue;
            };
            let p = &buf[..n];
            assert_eq!(n, 530, "a whole universe");
            assert_eq!(&p[..8], b"Art-Net\0");
            assert_eq!(p[8..10], [0x00, 0x50], "OpCode ArtDmx");
            assert_eq!(p[10..12], [0, 14], "ProtVer 14");
            assert_eq!(p[12], 0, "Sequence disabled");
            assert_eq!(p[16..18], [0x02, 0x00], "Length 512");
            let f = Frame {
                sub_uni: p[14],
                net: p[15],
                data: p[18..].to_vec(),
                at: Instant::now(),
            };
            if want(&f) {
                return f;
            }
        }
    }
}

fn levels<T: ac2_proto::model::DmxEntry>(text: &str) -> Vec<T> {
    parse_dmx_list(text).unwrap()
}

/// A cue holding `ok`/`near`/`over`/`fault` levels, no OSC.
fn cue(ok: &str, near: &str, over: &str, fault: &str) -> Option<Box<Cue>> {
    let a = |t: &str| {
        (!t.is_empty()).then(|| CueAction {
            osc: None,
            dmx: levels(t),
        })
    };
    Some(Box::new(Cue {
        ok: a(ok),
        near: a(near),
        over: a(over),
        fault: a(fault),
    }))
}

fn meter(name: &str, limit: Option<f64>, c: Option<Box<Cue>>) -> MeasConfig {
    MeasConfig {
        scope: ac2_proto::model::MeasScope::Session,
        name: name.into(),
        kind: MeasKind::Spl {
            config: SplConfig {
                cue: None,
                bands: None,
                input: 1,
                weighting: Weighting::A,
                time_weighting: TimeWeighting::Fast,
                peak_weighting: PeakWeighting::C,
                leq: LeqConfig {
                    windows: vec![LeqWindow {
                        cue: c,
                        duration: Seconds(1.0),
                        weighting: Weighting::A,
                        limit: limit.map(DbSpl),
                        warn_margin: Db(3.0),
                    }],
                    horizon: Seconds(2.0),
                    peaks: Default::default(),
                },
                position: None,
            },
        },
        stimulus: None,
    }
}

async fn create(c: &Client, config: MeasConfig) -> MeasId {
    c.call(Command::MeasCreate { config })
        .await
        .unwrap()
        .measurement()
        .id
}

fn rig_rev(c: &Client) -> Rev {
    c.view().state.clone().unwrap().rig.rev
}

/// Waits until the mirror's rig shows the Art-Net target `want`: a reply can reach the
/// client before the event it caused reaches its mirror, so a rev read from the mirror right
/// after a call may still be the one before it.
async fn target_until(c: &Client, want: Option<ArtnetTarget>) {
    let deadline = Instant::now() + WAIT;
    while c.view().state.clone().unwrap().rig.artnet_target != want {
        assert!(
            Instant::now() < deadline,
            "rig.artnet_target never {want:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Waits until the rig entity's lit channels read `want`.
async fn rig_dmx_until(c: &Client, want: &str) {
    let deadline = Instant::now() + WAIT;
    loop {
        let got = dmx_list_text(&c.view().state.clone().unwrap().rig.dmx);
        if got == want {
            return;
        }
        assert!(Instant::now() < deadline, "rig.dmx {got:?}, never {want:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_universe_follows_the_cues_and_keeps_alive() {
    init_log();
    let h = Daemon::start(steady_config(realtime_rig(), local_ipc())).unwrap();
    let c = connect(&h).await;
    let node = Node::new();
    let target = ArtnetTarget {
        addr: node.addr(),
        universe: PortAddress::from_parts(1, 2, 3).unwrap(),
    };

    // Set on the rig's rev: the current frame (no cues: all zero) arrives at once, on the
    // universe asked for. A stale rev is a conflict naming the current one.
    let stale = rig_rev(&c);
    c.call(Command::ArtnetTarget {
        base: stale,
        target: Some(target),
    })
    .await
    .unwrap();
    let f = node.until("the first frame", |_| true);
    // The conflict below names the daemon's rev, which the mirror has once it shows the
    // target.
    target_until(&c, Some(target)).await;
    assert_eq!((f.net, f.sub_uni), (1, 0x23));
    assert!(f.data.iter().all(|v| *v == 0));
    let e = c
        .call(Command::ArtnetTarget {
            base: stale,
            target: None,
        })
        .await
        .unwrap_err();
    match e {
        ClientError::Daemon(p) => {
            assert_eq!(p.code, ErrorCode::Conflict);
            assert_eq!(p.detail, Some(ErrorDetail::Conflict { rev: rig_rev(&c) }));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        c.view().state.clone().unwrap().rig.artnet_target,
        Some(target)
    );

    // A test frame arrives as given, every other channel 0.
    c.call(Command::ArtnetTest {
        channels: levels("12=255 13=40"),
    })
    .await
    .unwrap();
    let f = node.until("the test levels", |f| f.ch(12) == 255);
    assert_eq!(f.ch(13), 40);
    assert_eq!(f.data.iter().filter(|v| **v > 0).count(), 2);

    // A meter with no stream cannot judge: its fault levels go out at once, replacing the
    // test frame. A second meter's fault levels merge HTP.
    create(
        &c,
        meter("A", Some(90.0), cue("21=200", "", "", "20=255 30=10")),
    )
    .await;
    let f = node.until("A's fault", |f| f.ch(20) == 255);
    assert_eq!((f.ch(12), f.ch(13), f.ch(21), f.ch(30)), (0, 0, 0, 10));
    let b = create(&c, meter("B", None, cue("22=255", "", "", "30=99"))).await;
    node.until("A and B's fault, HTP", |f| {
        f.ch(20) == 255 && f.ch(30) == 99
    });
    rig_dmx_until(&c, "20=255 30=99").await;

    // A test frame merges over the cue frame: the cue lights stay, each channel at the
    // higher of the two levels.
    c.call(Command::ArtnetTest {
        channels: levels("12=255 30=50"),
    })
    .await
    .unwrap();
    let f = node.until("the test over the cues", |f| f.ch(12) == 255);
    assert_eq!((f.ch(20), f.ch(30)), (255, 99));

    // Sent twice more at once, then again about every 0.9 s while nothing changes: a gap
    // that long comes within a few frames. A keepalive is never early; a loaded host may
    // make it late, so only a generous upper bound.
    let mut prev = node.until("a repeat", |f| f.ch(30) == 99);
    let mut keepalive = None;
    for _ in 0..6 {
        let f = node.until("the frame again", |f| f.ch(30) == 99);
        assert_eq!(f.data, prev.data);
        let gap = f.at - prev.at;
        prev = f;
        if gap >= Duration::from_millis(450) {
            keepalive = Some(gap);
            break;
        }
    }
    let gap = keepalive.expect("a keepalive gap");
    assert!(gap < Duration::from_secs(5), "{gap:?}");

    // B runs without a limit: ok once its first second is judged, at once on the wire.
    c.call(Command::StreamOpen {
        config: stream(false),
    })
    .await
    .unwrap();
    c.call(Command::MeasStart { meas: b }).await.unwrap();
    let f = node.until("B's ok", |f| f.ch(22) == 255);
    assert_eq!(
        (f.ch(20), f.ch(30)),
        (255, 10),
        "A still fault, alone on 30"
    );
    rig_dmx_until(&c, "20=255 22=255 30=10").await;
    assert!(c.view().state.clone().unwrap().rig.artnet.sent > 0);

    // A clean shutdown leaves every cue's ok levels.
    drop(h);
    let f = node.until("every ok", |f| f.ch(21) == 200);
    assert_eq!((f.ch(20), f.ch(22), f.ch(30)), (0, 255, 0));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn targets_and_tests_are_checked() {
    init_log();
    let h = Daemon::start(steady_config(realtime_rig(), local_ipc())).unwrap();
    let c = connect(&h).await;
    let refused = |e: ClientError| match e {
        ClientError::Daemon(p) => p.code,
        other => panic!("{other:?}"),
    };
    // No target: a test has nowhere to go.
    let e = c
        .call(Command::ArtnetTest {
            channels: levels("1=1"),
        })
        .await
        .unwrap_err();
    assert_eq!(refused(e), ErrorCode::Invalid);
    for addr in ["0.0.0.0:6454", "127.0.0.1:0", "[::1]:6454"] {
        let e = c
            .call(Command::ArtnetTarget {
                base: rig_rev(&c),
                target: Some(ArtnetTarget {
                    addr: addr.parse().unwrap(),
                    universe: PortAddress::new(0).unwrap(),
                }),
            })
            .await
            .unwrap_err();
        assert_eq!(refused(e), ErrorCode::Invalid, "{addr}");
    }
    let node = Node::new();
    c.call(Command::ArtnetTarget {
        base: rig_rev(&c),
        target: Some(ArtnetTarget {
            addr: node.addr(),
            universe: PortAddress::new(0).unwrap(),
        }),
    })
    .await
    .unwrap();
    let one = |t: &str| levels::<ac2_proto::model::DmxLevel>(t)[0];
    let dup = vec![one("5=1"), one("5=2")];
    let e = c
        .call(Command::ArtnetTest { channels: dup })
        .await
        .unwrap_err();
    assert_eq!(refused(e), ErrorCode::Invalid);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cue_change_fades_and_a_zero_fade_jumps() {
    init_log();
    let h = Daemon::start(steady_config(realtime_rig(), local_ipc())).unwrap();
    let c = connect(&h).await;
    let refused = |e: ClientError| match e {
        ClientError::Daemon(p) => p.code,
        other => panic!("{other:?}"),
    };
    assert_eq!(
        c.view().state.clone().unwrap().rig.artnet_fade,
        ArtnetFade::DEFAULT
    );
    for bad in [-1.0, 60.5, f64::NAN] {
        let e = c
            .call(Command::ArtnetFade {
                base: rig_rev(&c),
                seconds: Seconds(bad),
            })
            .await
            .unwrap_err();
        assert_eq!(refused(e), ErrorCode::Invalid, "{bad}");
    }
    let stale = rig_rev(&c);
    c.call(Command::ArtnetFade {
        base: stale,
        seconds: Seconds(0.3),
    })
    .await
    .unwrap();
    let deadline = Instant::now() + WAIT;
    while c.view().state.clone().unwrap().rig.artnet_fade.seconds() != 0.3 {
        assert!(Instant::now() < deadline, "rig.artnet_fade never 0.3 s");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let e = c
        .call(Command::ArtnetFade {
            base: stale,
            seconds: Seconds(0.0),
        })
        .await
        .unwrap_err();
    assert_eq!(refused(e), ErrorCode::Conflict);

    let node = Node::new();
    c.call(Command::ArtnetTarget {
        base: rig_rev(&c),
        target: Some(target_on(&node)),
    })
    .await
    .unwrap();
    node.until("the first frame", |_| true);
    target_until(&c, Some(target_on(&node))).await;

    // A meter with no stream goes to fault: channel 20 climbs through intermediate levels,
    // never down, and stops at its level no sooner than the fade's length after the change.
    // How many steps arrive depends on how often a loaded runner wakes the control loop
    // (one every `FADE_STEP` when idle), so only a fade, not a step count, is asserted.
    let asked = Instant::now();
    create(&c, meter("A", None, cue("", "", "", "20=255"))).await;
    let first = node.until("the fade's first step", |f| f.ch(20) > 0);
    let mut steps = vec![first.ch(20)];
    let last = node.until("the fade's end", |f| {
        steps.push(f.ch(20));
        f.ch(20) == 255
    });
    let took = last.at - asked;
    assert!(
        steps.iter().any(|v| *v < 255),
        "a jump, not a fade: {steps:?}"
    );
    assert!(steps.windows(2).all(|w| w[0] <= w[1]), "steps {steps:?}");
    assert!(
        took >= Duration::from_millis(300) && took < Duration::from_secs(5),
        "{took:?}"
    );

    // A snapping level jumps past the fade: its first frame is at the level.
    rig_dmx_until(&c, "20=255").await;
    create(&c, meter("C", None, cue("", "", "", "50=255!"))).await;
    let f = node.until("C's fault", |f| f.ch(50) > 0);
    assert_eq!((f.ch(50), f.ch(20)), (255, 255));

    // No fade: the next change is one frame at its level. The fault's levels moved the rig's
    // rev; the fade is set on that one.
    rig_dmx_until(&c, "20=255 50=255").await;
    c.call(Command::ArtnetFade {
        base: rig_rev(&c),
        seconds: Seconds(0.0),
    })
    .await
    .unwrap();
    create(&c, meter("B", None, cue("", "", "", "40=255"))).await;
    let f = node.until("B's fault", |f| f.ch(40) > 0);
    assert_eq!((f.ch(40), f.ch(20)), (255, 255));
}

fn target_on(node: &Node) -> ArtnetTarget {
    ArtnetTarget {
        addr: node.addr(),
        universe: PortAddress::new(0).unwrap(),
    }
}
