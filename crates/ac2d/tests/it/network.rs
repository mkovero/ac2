//! Network mode: CURVE on both sockets; an authorized client works, an unauthorized one is
//! refused on ctrl and on data.
#![allow(clippy::unwrap_used)]

use crate::common;

use std::time::Duration;

use ac2_proto::{Command, ReplyBody};
use ac2_zmq::{AuthorizedKeys, Context, CurveClient, KeyPair};
use ac2d::{Daemon, NetworkSecurity};
use common::*;

#[test]
fn curve_authorized_ok_unauthorized_refused_on_both_sockets() {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let laptop = KeyPair::generate().unwrap();
    let stranger = KeyPair::generate().unwrap();
    let mut keys = AuthorizedKeys::new();
    keys.insert("laptop", laptop.public, ac2_zmq::Role::Operator)
        .unwrap();
    let authorized = dir.path().join("authorized_clients");
    keys.save(&authorized).unwrap();
    let security = NetworkSecurity {
        server_key_file: dir.path().join("server.key"),
        authorized_clients_file: authorized,
    };
    let security = security.clone();
    let h = Daemon::start(net_config(manual_rig(), security.clone())).unwrap();
    let server_key = h
        .server_public_key()
        .expect("network mode has a server key");
    assert!(
        security.server_key_file.exists(),
        "key pair generated on first run"
    );

    let ctx = Context::new().unwrap();
    let ok = CurveClient {
        keys: laptop,
        server_key,
    };
    let bad = CurveClient {
        keys: stranger,
        server_key,
    };

    // Authorized: ctrl answers with the ZAP identity, data delivers keepalives.
    let mut c = Client::connect_with(&ctx, net_endpoints(&h).0.as_str(), Some(&ok));
    let w = c.welcome(Command::Hello {
        client: "laptop".into(),
    });
    assert_eq!(w.client_id.0, "laptop");
    let sub = Sub::connect_with(
        &ctx,
        net_endpoints(&h).1.as_str(),
        &[b"ka"],
        Some(&ok),
        None,
    );
    assert!(sub.ka(Duration::from_secs(5)).is_some());

    // Unauthorized: nothing comes back on either socket.
    let intruder = Client::connect_with(&ctx, net_endpoints(&h).0.as_str(), Some(&bad));
    let req = ac2_proto::Request::new(
        ac2_proto::units::RequestId(1),
        Command::Hello {
            client: "stranger".into(),
        },
    );
    intruder.offer(&req);
    let sub_bad = Sub::knock(&ctx, net_endpoints(&h).1.as_str(), &[b""], Some(&bad));
    // A plain (non-CURVE) client is refused too.
    let plain = Sub::knock(&ctx, net_endpoints(&h).1.as_str(), &[b""], None);
    assert!(
        intruder.recv(Duration::from_millis(1500)).is_none(),
        "ctrl refused"
    );
    assert!(
        sub_bad.next(Duration::from_millis(500)).is_none(),
        "data refused"
    );
    assert!(
        plain.next(Duration::from_millis(300)).is_none(),
        "plain refused"
    );
    // The authorized client is unaffected.
    assert!(matches!(c.ok(Command::StreamStatus), ReplyBody::Stream(_)));
    h.shutdown();

    // A restart reuses the stored key pair.
    let h2 = Daemon::start(net_config(manual_rig(), security)).unwrap();
    assert_eq!(h2.server_public_key(), Some(server_key));
    h2.shutdown();
}

/// A ninth live data connection of one key is told it is refused, once; a connection that
/// did not pass CURVE and ZAP is sent nothing at all, the refusal included, whether its key
/// is unknown or is the full key's own with a server key that is not this daemon's. Their
/// silence counts only because the daemon answers a later connection meanwhile: it is
/// alive and reading, so nothing it would have sent them is still on its way.
#[test]
fn slow_only_an_authenticated_connection_is_told_it_is_refused() {
    use ac2_proto::{DataMessage, DataRefusal, FlowNotice};
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let laptop = KeyPair::generate().unwrap();
    let mut keys = AuthorizedKeys::new();
    keys.insert("laptop", laptop.public, ac2_zmq::Role::Operator)
        .unwrap();
    let authorized = dir.path().join("authorized_clients");
    keys.save(&authorized).unwrap();
    let security = NetworkSecurity {
        server_key_file: dir.path().join("server.key"),
        authorized_clients_file: authorized,
    };
    let h = Daemon::start(net_config(manual_rig(), security)).unwrap();
    let server_key = h.server_public_key().unwrap();
    let data = net_endpoints(&h).1;
    let ctx = Context::new().unwrap();
    let ok = CurveClient {
        keys: laptop.clone(),
        server_key,
    };
    // Each held one reads a keepalive (and credits it): all eight are live.
    let held: Vec<Sub> = (0..8)
        .map(|_| Sub::connect_with(&ctx, &data, &[b"ka"], Some(&ok), None))
        .collect();
    for s in &held {
        assert!(s.ka(Duration::from_secs(5)).is_some());
    }
    let ninth = Sub::connect_with(&ctx, &data, &[b"ka"], Some(&ok), None);
    let refused = DataMessage::Flow(FlowNotice::Refused {
        reason: DataRefusal::TooManyConnections { limit: 8 },
    });
    assert_eq!(ninth.next(Duration::from_secs(3)), Some(refused.clone()));

    let stranger = CurveClient {
        keys: KeyPair::generate().unwrap(),
        server_key,
    };
    let impostor = CurveClient {
        keys: laptop,
        server_key: KeyPair::generate().unwrap().public,
    };
    let knocks = [
        Sub::knock(&ctx, &data, &[b"ka"], Some(&stranger)),
        Sub::knock(&ctx, &data, &[b"ka"], Some(&impostor)),
        Sub::knock(&ctx, &data, &[b"ka"], None),
    ];
    for k in &knocks {
        assert_eq!(k.next(Duration::from_millis(700)), None, "sent nothing");
    }
    let tenth = Sub::connect_with(&ctx, &data, &[b"ka"], Some(&ok), None);
    assert_eq!(
        tenth.next(Duration::from_secs(3)),
        Some(refused),
        "a connection after the knocks is answered"
    );
    for k in &knocks {
        assert_eq!(k.next(Duration::from_millis(100)), None, "still nothing");
    }
    assert_eq!(ninth.next(Duration::from_millis(300)), None, "told once");
    h.shutdown();
}
