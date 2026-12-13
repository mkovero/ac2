//! ac2-client's data path against the real daemon, its device run by hand so that frames
//! come exactly while the test plays audio: the newest frame held until it goes STALE,
//! consumers that sleep until data is queued, a frame queued at unsubscribe dropped, grids
//! fetched once. Delta-chain breaks, frames of an old epoch or another daemon and a skewed
//! daemon clock are the unit tests of `ac2_client::data`; chains on the wire are `chain`.
#![allow(clippy::unwrap_used)]

use crate::common;

use std::sync::Arc;
use std::time::Duration;

use ac2_audio::{FakeBackend, FakeDriver};
use ac2_client::{Client, OnDrop, StimulusLease};
use ac2_proto::model::{GeneratorSettings, Signal};
use ac2_proto::units::{Dbfs, MeasId};
use ac2_proto::{Command, ErrorCode, GridId, Stream, Subscription, Topic};
use ac2d::{Daemon, Handle};
use common::*;

const T: Duration = Duration::from_secs(30);
const TF1: Topic = Topic::Data {
    meas: MeasId(1),
    stream: Stream::Tf,
};

/// A transfer measurement on the manual fake device, pink noise round the loopback.
struct TfRig {
    h: Handle,
    d: FakeDriver,
    c: Client,
    lease: StimulusLease,
}

impl TfRig {
    async fn start() -> Self {
        init_log();
        let backend: FakeBackend = manual_rig();
        let h = Daemon::start(steady_config(backend.clone(), local_ipc())).unwrap();
        let c = mirror(&h, "ac2-client-test").await;
        c.call(Command::StreamOpen {
            config: stream(true),
        })
        .await
        .unwrap();
        c.call(Command::MeasCreate {
            config: transfer("tf"),
        })
        .await
        .unwrap();
        c.call(Command::MeasStart { meas: MeasId(1) })
            .await
            .unwrap();
        let lease = c.acquire_lease(false, OnDrop::Release).await.unwrap();
        lease
            .arm(GeneratorSettings {
                signal: Signal::Pink,
                level: Dbfs(-20.0),
                band: None,
                outputs: vec![0],
            })
            .await
            .unwrap();
        lease.fire().await.unwrap();
        let d = tokio::task::block_in_place(|| driver(&backend));
        Self { h, d, c, lease }
    }

    /// Plays `seconds` of audio, each step once the daemon has taken the last.
    fn play(&mut self, seconds: f64) {
        tokio::task::block_in_place(|| run(&mut self.d, seconds));
    }

    /// The newest `tf` frame's `seq`, playing audio until one arrives.
    async fn first_frame(&mut self) -> u64 {
        for _ in 0..20 {
            self.play(0.25);
            if let Some(t) = self.c.latest().unwrap().get(&TF1) {
                return t.frame.stamp.seq;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("no tf frame");
    }

    /// Drains into `view` until the frame covering all audio played is held and nothing
    /// more is queued: the daemon's analysis may trail the device by a few frames.
    async fn settle(&self, view: &mut ac2_client::Latest) {
        let end = end_sample(&self.d);
        until("frame covering the audio", T, || {
            self.c.latest_into(view).unwrap();
            view.get(&TF1)
                .is_some_and(|t| t.frame.stamp.audio_sample.0 + 1 >= end)
        })
        .await;
        for _ in 0..20 {
            if !self.c.wait_data(Duration::from_millis(150)) {
                return;
            }
            self.c.latest_into(view).unwrap();
        }
        panic!("frames kept coming without audio");
    }

    async fn stop(self) {
        let Self { h, d, c, lease } = self;
        lease.end().await.unwrap();
        drop(c);
        tokio::task::spawn_blocking(move || shutdown_driving(h, Some(d)))
            .await
            .unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn latest_keeps_the_newest_frame_until_it_goes_stale() {
    let mut r = TfRig::start().await;
    r.c.subscribe(Subscription::Meas(MeasId(1))).unwrap();
    let first = r.first_frame().await;
    // More audio: only the newest of what queued is kept.
    r.play(0.5);
    let end = end_sample(&r.d);
    until("newest frame", T, || {
        r.c.latest()
            .unwrap()
            .get(&TF1)
            .is_some_and(|t| t.frame.stamp.seq > first && t.frame.stamp.audio_sample.0 + 1 >= end)
    })
    .await;
    let l = r.c.latest().unwrap();
    let tf = l.get(&TF1).unwrap();
    assert!(!tf.stale);
    let age = tf.age.unwrap();
    assert!((0.0..1.0).contains(&age), "age {age}");
    assert_eq!(
        (l.malformed_total, l.refused_total, l.discarded_total),
        (0, 0, 0)
    );
    // No audio, so no frame: STALE after a second.
    until("stale", T, || {
        r.c.latest().unwrap().get(&TF1).is_some_and(|t| t.stale)
    })
    .await;
    // Unsubscribing drops the topic.
    r.c.unsubscribe(Subscription::Meas(MeasId(1))).unwrap();
    assert!(r.c.latest().unwrap().get(&TF1).is_none());
    r.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn consumers_wait_for_data_and_reuse_their_view() {
    let mut r = TfRig::start().await;
    r.c.subscribe(Subscription::Topic(TF1)).unwrap();
    r.first_frame().await;
    let mut view = ac2_client::Latest::default();
    r.settle(&mut view).await;
    let name = view.frames.keys().next().cloned().unwrap();
    let before = view.get(&TF1).unwrap().frame.stamp.seq;

    // No audio, nothing new: the wait times out, the async wait does not resolve.
    assert!(!r.c.wait_data(Duration::from_millis(100)));
    assert!(
        tokio::time::timeout(Duration::from_millis(100), r.c.data_changed())
            .await
            .is_err()
    );

    // A frame wakes both, and stays pending until drained.
    let waiter = {
        let c = r.c.clone();
        tokio::spawn(async move { c.data_changed().await })
    };
    tokio::time::sleep(Duration::from_millis(50)).await;
    r.play(0.1);
    tokio::time::timeout(T, waiter).await.unwrap().unwrap();
    assert!(r.c.wait_data(Duration::ZERO));
    r.c.latest_into(&mut view).unwrap();
    assert!(view.read >= 1);
    r.settle(&mut view).await;
    assert!(!r.c.wait_data(Duration::ZERO));
    assert!(view.get(&TF1).unwrap().frame.stamp.seq > before);
    // The view is updated in place: the topic's name is the same allocation.
    assert_eq!(view.frames.len(), 1);
    assert!(Arc::ptr_eq(&name, view.frames.keys().next().unwrap()));
    r.stop().await;
}

/// A frame waiting when its topic is dropped is not kept: the socket's readiness check has
/// already taken it in, so the socket's own filter no longer sees it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_frame_waiting_at_unsubscribe_is_not_kept() {
    let mut r = TfRig::start().await;
    r.c.subscribe(Subscription::Topic(TF1)).unwrap();
    r.first_frame().await;
    r.settle(&mut ac2_client::Latest::default()).await;
    r.play(0.1);
    assert!(r.c.wait_data(T), "the frame arrives");
    r.c.unsubscribe(Subscription::Topic(TF1)).unwrap();
    assert!(
        r.c.latest().unwrap().get(&TF1).is_none(),
        "kept after unsubscribe"
    );
    r.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn grids_are_fetched_once_for_unknown_ids() {
    let mut r = TfRig::start().await;
    r.c.subscribe(Subscription::Topic(TF1)).unwrap();
    r.first_frame().await;
    let gid = r.c.latest().unwrap().get(&TF1).unwrap().frame.stamp.grid_id;
    let gid = gid.expect("a tf frame names its grid");
    assert!(!r.c.grid_cached(gid));
    let (_, grids) = r.c.latest_with_grids().await.unwrap();
    assert_eq!(grids.get(&gid).map(|g| g.id()), Some(gid));
    assert!(r.c.grid_cached(gid));
    let (_, again) = r.c.latest_with_grids().await.unwrap();
    assert!(Arc::ptr_eq(&grids[&gid], &again[&gid]), "fetched once");
    let missing = r.c.grid(GridId(42)).await.err().and_then(|e| e.code());
    assert_eq!(missing, Some(ErrorCode::NotFound));
    r.stop().await;
}

/// One network key holds eight live data connections, two per client. A fifth client of the
/// key is refused, and its first wait for frames says so at once rather than running out;
/// once a client of the key is gone and its connections have been quiet past the daemon's
/// limit, a new client of the key is served.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn slow_a_client_past_its_keys_data_connections_is_told_why() {
    use ac2_client::{ClientConfig, ClientError, Endpoints};
    use ac2_zmq::{AuthorizedKeys, CurveClient, KeyPair};
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let laptop = KeyPair::generate().unwrap();
    let mut keys = AuthorizedKeys::new();
    keys.insert("laptop", laptop.public, ac2_zmq::Role::Operator)
        .unwrap();
    let authorized = dir.path().join("authorized_clients");
    keys.save(&authorized).unwrap();
    let security = ac2d::NetworkSecurity {
        server_key_file: dir.path().join("server.key"),
        authorized_clients_file: authorized,
    };
    let h = Daemon::start(net_config(manual_rig(), security)).unwrap();
    let server_key = h.server_public_key().unwrap();
    let (ctrl, data) = net_endpoints(&h);
    let config = || {
        let mut cc = ClientConfig::new(
            Endpoints {
                ctrl: ctrl.clone(),
                data: data.clone(),
            },
            "cap",
        );
        cc.curve = Some(CurveClient {
            keys: laptop.clone(),
            server_key,
        });
        cc
    };
    // A held client's drain that failed ends its task with the error; one still draining
    // when the test is done with it is stopped.
    async fn stop(task: tokio::task::JoinHandle<ClientError>) {
        assert!(
            !task.is_finished(),
            "a held client stopped draining: {:?}",
            task.await
        );
        task.abort();
    }
    // Each held client drains its data connection, as a consumer does: all eight are live.
    let mut held = Vec::new();
    for _ in 0..4 {
        let c = Client::connect(config()).await.unwrap();
        c.wait_synced(T).await.unwrap();
        let drains = c.clone();
        let task = tokio::spawn(async move {
            loop {
                if let Err(e) = drains.latest() {
                    return e;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        });
        held.push((c, task));
    }
    tokio::time::sleep(Duration::from_millis(500)).await;

    let t0 = std::time::Instant::now();
    let fifth = Client::connect(config()).await.unwrap();
    let e = loop {
        match fifth.latest() {
            Err(e) => break e,
            Ok(_) => {
                assert!(t0.elapsed() < Duration::from_secs(3), "never told");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
    };
    assert!(matches!(e, ClientError::DataRefused { limit: 8 }), "{e}");
    assert!(
        t0.elapsed() < ac2_client::DEAD_AFTER / 2,
        "told well before a keepalive wait would run out: {:?}",
        t0.elapsed()
    );
    assert!(fifth.data_refused().is_some());
    assert!(matches!(
        fifth.wait_synced(Duration::from_millis(500)).await,
        Err(ClientError::DataRefused { limit: 8 })
    ));
    drop(fifth);

    // One client goes, and its connections fall quiet past the daemon's 5 s.
    let (gone, task) = held.pop().unwrap();
    stop(task).await;
    drop(gone);
    tokio::time::sleep(Duration::from_secs(6)).await;
    let next = Client::connect(config()).await.unwrap();
    next.wait_synced(T).await.unwrap();
    let end = std::time::Instant::now() + Duration::from_secs(2);
    while std::time::Instant::now() < end {
        next.latest().unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(next.data_refused(), None);
    for (_, task) in held {
        stop(task).await;
    }
    h.shutdown();
}
