//! Connections to the network pair that never finish a handshake, from machines with no key:
//! closed soon, while a slow but genuine link gets through.
#![allow(clippy::unwrap_used)]

use crate::common;

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use ac2_proto::Command;
use ac2_zmq::{AuthorizedKeys, Context, CurveClient, KeyPair, Role};
use ac2d::{
    Backoff, Daemon, DaemonConfig, Handle, Interfaces, NetBind, NetInterface, NetListen, NetPort,
    NetStatus, NetworkChoice, NetworkSecurity,
};
use common::*;

fn network(dir: &std::path::Path) -> (DaemonConfig, KeyPair) {
    init_log();
    let laptop = KeyPair::generate().unwrap();
    let mut keys = AuthorizedKeys::new();
    keys.insert("laptop", laptop.public, Role::Operator)
        .unwrap();
    let security = NetworkSecurity {
        server_key_file: dir.join("server.key"),
        authorized_clients_file: dir.join("authorized_clients"),
    };
    keys.save(&security.authorized_clients_file).unwrap();
    (net_config(manual_rig(), security), laptop)
}

fn curve(h: &Handle, keys: KeyPair) -> CurveClient {
    CurveClient {
        keys,
        server_key: h.server_public_key().unwrap(),
    }
}

fn port(endpoint: &str) -> u16 {
    endpoint.rsplit(':').next().unwrap().parse().unwrap()
}

#[test]
fn slow_a_silent_connection_is_closed_within_seconds() {
    let dir = tempfile::tempdir().unwrap();
    let h = Daemon::start(network(dir.path()).0).unwrap();
    let (ctrl, data) = net_endpoints(&h);
    let t0 = Instant::now();
    let open = [ctrl, data].map(|e| TcpStream::connect(("127.0.0.1", port(&e))).unwrap());
    for mut s in open {
        s.set_read_timeout(Some(Duration::from_secs(8))).unwrap();
        // Its greeting, then the end.
        let mut greeting = Vec::new();
        let end = s.read_to_end(&mut greeting);
        assert!(end.is_ok(), "still open after {:?}: {end:?}", t0.elapsed());
    }
    h.shutdown();
}

/// Passes what it reads `after` it came.
fn late(mut from: TcpStream, mut to: TcpStream, after: Duration) {
    let (tx, rx) = mpsc::channel::<(Instant, Vec<u8>)>();
    std::thread::spawn(move || {
        while let Ok((due, b)) = rx.recv() {
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
            if to.write_all(&b).is_err() {
                return;
            }
        }
    });
    let mut buf = vec![0; 65536];
    while let Ok(n @ 1..) = from.read(&mut buf) {
        let _ = tx.send((Instant::now() + after, buf[..n].to_vec()));
    }
}

#[test]
fn slow_a_link_with_a_second_of_round_trip_connects() {
    let one_way = Duration::from_millis(500);
    let dir = tempfile::tempdir().unwrap();
    let (cfg, laptop) = network(dir.path());
    let h = Daemon::start(cfg).unwrap();
    let to = port(&net_endpoints(&h).0);
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = l.local_addr().unwrap().port();
    let (accepted, connections) = mpsc::channel();
    std::thread::spawn(move || {
        for near in l.incoming().map_while(Result::ok) {
            let far = TcpStream::connect(("127.0.0.1", to)).unwrap();
            for s in [&near, &far] {
                s.set_nodelay(true).unwrap();
            }
            let (n, f) = (near.try_clone().unwrap(), far.try_clone().unwrap());
            std::thread::spawn(move || late(near, far, one_way));
            std::thread::spawn(move || late(f, n, one_way));
            let _ = accepted.send(());
        }
    });
    let ctx = Context::new().unwrap();
    let mut c = Client::connect_with(
        &ctx,
        &format!("tcp://127.0.0.1:{at}"),
        Some(&curve(&h, laptop)),
    );
    let t0 = Instant::now();
    let id = c.next_id();
    c.send(&ac2_proto::Request::new(id, Command::ServerInfo));
    let reply = c.recv(Duration::from_secs(12));
    println!("answered after {:?}", t0.elapsed());
    assert!(reply.is_some(), "never connected");
    assert_eq!(connections.try_iter().count(), 1, "at the first try");
    h.shutdown();
}

/// Out of file descriptors the host's interfaces cannot be listed; that is no reason to
/// drop everyone connected.
#[test]
fn an_interface_list_that_fails_leaves_the_network_up() {
    let dir = tempfile::tempdir().unwrap();
    let (mut cfg, laptop) = network(dir.path());
    cfg.network = NetworkChoice::Fixed(NetListen {
        bind: NetBind::Interface {
            name: "stage0".into(),
        },
        port: NetPort::Any,
    });
    let fails = Arc::new(AtomicBool::new(true));
    let f = Arc::clone(&fails);
    cfg.interfaces = Interfaces::fallible(move || {
        if f.load(Ordering::SeqCst) {
            return Err(std::io::Error::other("no descriptor left"));
        }
        Ok(vec![NetInterface {
            name: "stage0".into(),
            addrs: vec![IpAddr::V4(Ipv4Addr::LOCALHOST)],
            up: true,
        }])
    });
    cfg.net_retry = Backoff {
        first: Duration::from_millis(50),
        max: Duration::from_millis(200),
    };
    let h = Daemon::start(cfg).unwrap();
    // Not yet up, it says why it waits rather than that the interface is missing.
    let NetStatus::Waiting { reason } = h.network_status() else {
        panic!("{:?}", h.network_status());
    };
    assert!(reason.to_string().contains("no descriptor left"));
    fails.store(false, Ordering::SeqCst);
    let before = wait_listening(&h, Duration::from_secs(10)).unwrap();
    let ctx = Context::new().unwrap();
    let mut c = Client::connect_with(&ctx, &before.0, Some(&curve(&h, laptop)));
    c.ok(Command::ServerInfo);

    fails.store(true, Ordering::SeqCst);
    // Ten checks of the bound address.
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(wait_listening(&h, Duration::ZERO), Some(before));
    c.ok(Command::ServerInfo);
    h.shutdown();
}
