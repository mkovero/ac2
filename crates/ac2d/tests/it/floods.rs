//! A client that sends faster than it is served: the others are answered in their turn, and
//! what is over its bound is refused, a `gen.stop` never.
#![allow(clippy::unwrap_used)]

use crate::common;

use std::time::{Duration, Instant};

use ac2_proto::model::{GenWhich, GeneratorSettings, Signal};
use ac2_proto::units::{Dbfs, Hz, RequestId};
use ac2_proto::{Command, ErrorCode, Request, encode_request};
use ac2_zmq::{AuthorizedKeys, CurveClient, KeyPair, Role};
use ac2d::{Daemon, Handle, NetworkSecurity};

use common::*;

const T: Duration = Duration::from_secs(20);

/// A daemon on the network with an operator and a viewer connected, and measurements that
/// give its state some size.
struct Net {
    h: Handle,
    op: Client,
    view: Client,
    _dir: tempfile::TempDir,
}

fn net(lease_expiry: Duration) -> Net {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let (op, view) = (KeyPair::generate().unwrap(), KeyPair::generate().unwrap());
    let mut keys = AuthorizedKeys::new();
    keys.insert("laptop", op.public, Role::Operator).unwrap();
    keys.insert("phone", view.public, Role::Viewer).unwrap();
    let security = NetworkSecurity {
        server_key_file: dir.path().join("server.key"),
        authorized_clients_file: dir.path().join("authorized_clients"),
    };
    keys.save(&security.authorized_clients_file).unwrap();
    let mut cfg = net_config(realtime_rig(), security);
    cfg.lease_expiry = lease_expiry;
    let h = Daemon::start(cfg).unwrap();
    let ep = net_endpoints(&h).0;
    let connect = |keys: KeyPair| {
        let c = CurveClient {
            keys,
            server_key: h.server_public_key().unwrap(),
        };
        let mut c = Client::connect_with(h.context(), ep.as_str(), Some(&c));
        c.ok(Command::Hello {
            client: "flood".into(),
        });
        c
    };
    let (mut op, view) = (connect(op), connect(view));
    for i in 0..20 {
        op.ok(Command::MeasCreate {
            config: spl(&format!("m{i}"), 0),
        });
    }
    Net {
        h,
        op,
        view,
        _dir: dir,
    }
}

fn snapshot(id: u64) -> Vec<u8> {
    encode_request(&Request::new(RequestId(id), Command::StateSnapshot)).unwrap()
}

/// `meas.create`, which a viewer may not send, with 1 MiB of one-byte integers where its
/// arguments belong, ahead of its name: decoded, each becomes a value of its own.
fn wide(id: u64) -> Vec<u8> {
    let n = (1u32 << 20) - 100;
    let mut o = snapshot(id);
    let cut = o.windows(3).position(|w| w == b"cmd").unwrap() + 3;
    o.truncate(cut);
    o.extend(b"\x82\xa4args\xdd");
    o.extend(n.to_be_bytes());
    o.extend(std::iter::repeat_n(1u8, n as usize));
    o.extend(b"\xa2op\xabmeas.create");
    o
}

/// `n` requests of the viewer, sent as fast as its connection takes them.
fn flood(view: &Client, n: u64, mk: impl Fn(u64) -> Vec<u8>) {
    let t0 = Instant::now();
    for i in 0..n {
        let m = mk(1_000_000 + i);
        while view.sock.try_send(std::slice::from_ref(&m)).is_err() {
            assert!(t0.elapsed() < T, "the flood never left");
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

/// An operator holding the stimulus refreshes its lease as its client does while the viewer
/// floods and never reads a reply.
fn the_lease_survives(n: u64, mk: impl Fn(u64) -> Vec<u8> + Send + 'static) {
    let mut r =
        net(ac2d::DaemonConfig::new(std::sync::Arc::new(manual_rig()), local_ipc()).lease_expiry);
    let token = r.op.acquire();
    let view = r.view;
    // The viewer keeps its connection to the end: closed, it would take its flood with it.
    let flooding = std::thread::spawn(move || {
        flood(&view, n, mk);
        view
    });
    let t0 = Instant::now();
    let mut worst = Duration::ZERO;
    while !flooding.is_finished() || t0.elapsed() < Duration::from_secs(4) {
        let t = Instant::now();
        let id = r.op.next_id();
        let refresh = Command::GenRefresh { lease_token: token };
        r.op.send(&Request::new(id, refresh));
        let reply = r.op.recv(T).expect("the refresh is answered");
        worst = worst.max(t.elapsed());
        let refused = reply.result.err();
        assert!(refused.is_none(), "{refused:?}, slowest answer {worst:?}");
        std::thread::sleep(Duration::from_millis(500));
    }
    let _view = flooding.join().unwrap();
    println!("slowest refresh {worst:?}");
    r.h.shutdown();
}

#[test]
fn slow_a_viewers_flood_of_reads_costs_no_lease() {
    the_lease_survives(20_000, snapshot);
}

#[test]
fn slow_a_viewers_flood_of_large_requests_costs_no_lease() {
    the_lease_survives(300, wide);
}

/// Past what may wait, a request is refused by its id, whole or not; the viewer's stop goes
/// through behind them all.
#[test]
fn a_flood_is_refused_past_its_bound_and_a_stop_is_not() {
    // No lease ends meanwhile: only the stop silences it.
    let mut r = net(Duration::from_secs(60));
    r.op.ok(Command::StreamOpen {
        config: stream(false),
    });
    let token = r.op.acquire();
    r.op.sound(
        token,
        GeneratorSettings {
            signal: Signal::Sine {
                freq: Hz(1000.0),
                on_bin: false,
            },
            level: Dbfs(-30.0),
            band: None,
            outputs: vec![0],
        },
    );
    flood(&r.view, 6000, snapshot);
    flood(&r.view, 1, |_| {
        let which = GenWhich::All;
        encode_request(&Request::new(RequestId(1), Command::GenStop { which })).unwrap()
    });
    let t0 = Instant::now();
    let mut refused = 0;
    while let Some(reply) = r.view.recv(Duration::from_millis(500)) {
        assert!(t0.elapsed() < T);
        match reply.result {
            Ok(_) => {}
            Err(e) => {
                assert_ne!(reply.id, RequestId(1), "{}", e.msg);
                assert_eq!(e.code, ErrorCode::Refused, "{}", e.msg);
                assert!(e.msg.contains("already wait"), "{}", e.msg);
                refused += 1;
            }
        }
    }
    assert!(refused > 0, "nothing was over the bound");
    assert!(!r.op.state().generator.firing(), "the stop was lost");
    r.h.shutdown();
}
