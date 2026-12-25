//! A command given while the link to the daemon is down: the client that gave up on it never
//! has it carried out later, whether the daemon went away or the network did; one that a
//! short outage only held up is carried out within its caller's wait.
#![allow(clippy::unwrap_used)]

use crate::common;

use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use ac2_client::{Client as App, ClientConfig, ClientError, Endpoints, Retry};
use ac2_proto::model::OwnedTraces;
use ac2_proto::units::MeasId;
use ac2_proto::{Command, ReplyBody};
use ac2_zmq::{AuthorizedKeys, CurveClient, KeyPair, Role};
use ac2d::{AutosaveConfig, Daemon, Handle, NetworkSecurity};

use common::*;

const T: Duration = Duration::from_secs(10);
/// Long enough for an answer on a loaded machine, short enough to wait out here.
const RETRY: Retry = Retry {
    timeout: Duration::from_millis(400),
    retries: 2,
};

/// Creates `name` through `c`; the measurement's id.
async fn create(c: &App, name: &str) -> MeasId {
    let cmd = Command::MeasCreate {
        config: spl(name, 0),
    };
    match c.call(cmd).await.unwrap() {
        ReplyBody::Measurement(m) => m.id,
        other => panic!("{other:?}"),
    }
}

fn delete(meas: MeasId) -> Command {
    Command::MeasDelete {
        meas,
        traces: OwnedTraces::Delete,
    }
}

/// `cmd` given with the link down: given up on, and said to have gone nowhere.
async fn never_sent(c: &App, cmd: Command) {
    let e = c.call(cmd).await.unwrap_err();
    assert!(matches!(e, ClientError::Timeout { .. }), "{e}");
    assert!(e.to_string().contains("was not sent"), "{e}");
}

/// The measurements' names once `c` is answered again. What it had queued before went out
/// ahead of the request answered here, on the same connection.
async fn names_when_back(c: &App) -> Vec<String> {
    let t0 = std::time::Instant::now();
    loop {
        match c.snapshot().await {
            Ok(s) => {
                return s
                    .state
                    .measurements
                    .into_iter()
                    .map(|m| m.config.name)
                    .collect();
            }
            Err(e) => assert!(t0.elapsed() < T, "never answered again: {e}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_command_given_while_the_daemon_is_down_is_never_carried_out() {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let start = || {
        let mut cfg = config(manual_rig(), local(dir.path()));
        cfg.session_dir = Some(dir.path().join("sessions"));
        cfg.autosave = Some(AutosaveConfig {
            dir: dir.path().join("autosave"),
            restore: true,
        });
        Daemon::start(cfg).unwrap()
    };
    let h = start();
    let mut cfg = ClientConfig::new(
        Endpoints {
            ctrl: h.ctrl_endpoint().to_owned(),
            data: h.data_endpoint().to_owned(),
        },
        "app",
    );
    cfg.retry = RETRY;
    let c = App::connect(cfg).await.unwrap();
    let kept = create(&c, "kept").await;
    h.shutdown();
    never_sent(
        &c,
        Command::MeasCreate {
            config: spl("asked while away", 0),
        },
    )
    .await;
    never_sent(&c, delete(kept)).await;
    let h = start();
    assert_eq!(names_when_back(&c).await, ["kept"]);
    drop(c);
    h.shutdown();
}

/// What a [`Relay`] does with its connections.
const PASSES: u8 = 0;
/// Ends them and every new one.
const DOWN: u8 = 1;
/// Holds what comes, the connections left open.
const HOLDS: u8 = 2;

/// A network between a client and a daemon's ctrl and data ports.
#[derive(Clone, Default)]
struct Relay(Arc<AtomicU8>);

impl Relay {
    fn set(&self, v: u8) {
        self.0.store(v, Ordering::SeqCst);
    }

    fn is(&self, v: u8) -> bool {
        self.0.load(Ordering::SeqCst) == v
    }

    /// The endpoint that leads to `to` through this network.
    fn before(&self, to: &str) -> String {
        let to: u16 = to.rsplit(':').next().unwrap().parse().unwrap();
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = l.local_addr().unwrap().port();
        let net = self.clone();
        std::thread::spawn(move || {
            for near in l.incoming().map_while(Result::ok) {
                if net.is(DOWN) {
                    continue;
                }
                let Ok(far) = TcpStream::connect(("127.0.0.1", to)) else {
                    continue;
                };
                let (n, f) = (near.try_clone().unwrap(), far.try_clone().unwrap());
                let (a, b) = (net.clone(), net.clone());
                std::thread::spawn(move || a.pass(near, far));
                std::thread::spawn(move || b.pass(f, n));
            }
        });
        format!("tcp://127.0.0.1:{at}")
    }

    fn pass(&self, mut from: TcpStream, mut to: TcpStream) {
        from.set_read_timeout(Some(Duration::from_millis(5)))
            .unwrap();
        let mut buf = vec![0; 65536];
        while !self.is(DOWN) {
            if self.is(HOLDS) {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            match from.read(&mut buf) {
                Ok(0) => break,
                Ok(n) if to.write_all(&buf[..n]).is_ok() => {}
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                _ => break,
            }
        }
        let _ = from.shutdown(Shutdown::Both);
        let _ = to.shutdown(Shutdown::Both);
    }
}

/// A daemon on the network and an operator's client of it through a [`Relay`].
async fn through_a_network(dir: &std::path::Path, retry: Retry) -> (Handle, Relay, App) {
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
    let h = Daemon::start(net_config(manual_rig(), security)).unwrap();
    let net = Relay::default();
    let (ctrl, data) = net_endpoints(&h);
    let mut cfg = ClientConfig::new(
        Endpoints {
            ctrl: net.before(&ctrl),
            data: net.before(&data),
        },
        "app",
    );
    cfg.retry = retry;
    cfg.curve = Some(CurveClient {
        keys: laptop,
        server_key: h.server_public_key().unwrap(),
    });
    let c = App::connect(cfg).await.unwrap();
    (h, net, c)
}

/// Waits until `c`'s connections have ended with the network's.
async fn cut(net: &Relay) {
    net.set(DOWN);
    tokio::time::sleep(Duration::from_millis(200)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_command_given_while_the_network_is_down_is_never_carried_out() {
    let dir = tempfile::tempdir().unwrap();
    let (h, net, c) = through_a_network(dir.path(), RETRY).await;
    let kept = create(&c, "kept").await;
    cut(&net).await;
    never_sent(
        &c,
        Command::MeasCreate {
            config: spl("asked while away", 0),
        },
    )
    .await;
    never_sent(&c, delete(kept)).await;
    net.set(PASSES);
    assert_eq!(names_when_back(&c).await, ["kept"]);
    drop(c);
    h.shutdown();
}

/// The wait of a caller covers an outage shorter than it: the command goes out as soon as
/// the link is back, once.
#[tokio::test(flavor = "multi_thread")]
async fn a_command_given_in_a_short_outage_is_carried_out_once() {
    let dir = tempfile::tempdir().unwrap();
    let long = Retry {
        timeout: T,
        retries: 0,
    };
    let (h, net, c) = through_a_network(dir.path(), long).await;
    cut(&net).await;
    let up = tokio::spawn({
        let net = net.clone();
        async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            net.set(PASSES);
        }
    });
    create(&c, "held up").await;
    up.await.unwrap();
    assert_eq!(names_when_back(&c).await, ["held up"]);
    drop(c);
    h.shutdown();
}

/// A network that stops passing without ending the connection: the command is on its way,
/// and nobody here can call it back. Its caller is told that, not that it failed.
#[tokio::test(flavor = "multi_thread")]
async fn a_command_the_network_holds_is_said_to_be_open() {
    let dir = tempfile::tempdir().unwrap();
    let (h, net, c) = through_a_network(dir.path(), RETRY).await;
    net.set(HOLDS);
    tokio::time::sleep(Duration::from_millis(50)).await;
    let e = c
        .call(Command::MeasCreate {
            config: spl("on its way", 0),
        })
        .await
        .unwrap_err();
    assert!(matches!(e, ClientError::Timeout { .. }), "{e}");
    assert!(e.to_string().contains("may still be done"), "{e}");
    net.set(PASSES);
    // Three copies of one id arrive: done once.
    assert_eq!(names_when_back(&c).await, ["on its way"]);
    drop(c);
    h.shutdown();
}
