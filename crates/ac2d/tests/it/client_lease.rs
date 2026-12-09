//! ac2-client's stimulus lease against the real daemon: refreshed in the background while
//! held, stopped and released on drop (even when the client closes at once), side by side
//! with another client's, and reported lost after the daemon let it expire.
#![allow(clippy::unwrap_used)]

use crate::common;

use std::time::Duration;

use ac2_audio::FakeBackend;
use ac2_client::{Client, OnDrop};
use ac2_proto::Command;
use ac2_proto::model::{GenAction, Generator, GeneratorSettings, Signal};
use ac2_proto::units::Dbfs;
use ac2d::{Daemon, Handle};
use common::*;

const T: Duration = Duration::from_secs(30);

fn pink() -> GeneratorSettings {
    GeneratorSettings {
        signal: Signal::Pink,
        level: Dbfs(-30.0),
        band: None,
        outputs: vec![0],
    }
}

/// A daemon on the manual fake device with leases expiring after `expiry`, a stream open
/// (firing needs one), and a client on it.
async fn rig(expiry: Duration) -> (Handle, FakeBackend, Client) {
    init_log();
    let backend = manual_rig();
    let mut cfg = config(backend.clone(), local_ipc());
    cfg.lease_expiry = expiry;
    let h = Daemon::start(cfg).unwrap();
    let c = mirror(&h, "ac2-client-test").await;
    c.call(Command::StreamOpen {
        config: stream(false),
    })
    .await
    .unwrap();
    (h, backend, c)
}

fn generator(c: &Client) -> Generator {
    c.view().state.as_ref().unwrap().generator.clone()
}

async fn stop(h: Handle, backend: FakeBackend) {
    tokio::task::spawn_blocking(move || shutdown_driving(h, backend.take_driver()))
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lease_is_refreshed_while_held_and_stopped_on_drop() {
    // Twice the client's 500 ms refresh period: only refreshes keep it past its expiry.
    let expiry = Duration::from_millis(1000);
    let (h, backend, c) = rig(expiry).await;
    let lease = c.acquire_lease(OnDrop::StopAndRelease).await.unwrap();
    assert!(play(&lease, pink()).await.unwrap().firing());
    tokio::time::sleep(expiry * 5 / 2).await;
    assert!(lease.lost().is_none());
    let g = generator(&c);
    assert!(g.firing(), "{g:?}");
    assert_eq!(g.owner(), Some(c.client_id()));
    drop(lease);
    until("stop + release", T, || {
        let g = generator(&c);
        !g.firing() && !g.armed() && g.owner().is_none()
    })
    .await;
    let audit = generator(&c).last_action.unwrap();
    assert_eq!(audit.action, GenAction::Release, "{audit:?}");
    drop(c);
    stop(h, backend).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn release_queued_on_drop_leaves_even_when_the_client_closes_at_once() {
    // Long enough that only the release can end it within the test.
    let (h, backend, c) = rig(Duration::from_secs(60)).await;
    let watcher = mirror(&h, "watcher").await;
    let lease = c.acquire_lease(OnDrop::StopAndRelease).await.unwrap();
    play(&lease, pink()).await.unwrap();
    until("firing", T, || generator(&watcher).firing()).await;
    // A foreground CLI ending: lease and client go together, nothing is awaited.
    drop(lease);
    drop(c);
    until("release", T, || generator(&watcher).owner().is_none()).await;
    let g = generator(&watcher);
    assert!(!g.firing() && !g.armed(), "{g:?}");
    assert_eq!(g.last_action.unwrap().action, GenAction::Release);
    drop(watcher);
    stop(h, backend).await;
}

/// A lease that expires sooner than the client refreshes it: the daemon stops and disarms
/// on its own with an expiry audit naming the holder, as when the network goes away, and
/// the next refresh is refused, so the lease reports itself lost.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lease_expires_daemon_side_when_refreshes_stop() {
    let (h, backend, c) = rig(Duration::from_millis(250)).await;
    let lease = c.acquire_lease(OnDrop::Release).await.unwrap();
    // The set itself may come after the expiry on a loaded machine; then it is refused.
    let _ = play(&lease, pink()).await;
    until("expiry", T, || {
        generator(&c)
            .last_action
            .is_some_and(|a| a.action == GenAction::Expiry)
    })
    .await;
    let g = generator(&c);
    assert!(!g.firing() && !g.armed() && g.owner().is_none(), "{g:?}");
    assert_eq!(g.last_action.unwrap().client, Some(c.client_id()));
    until("lost", T, || lease.lost().is_some()).await;
    drop((lease, c));
    stop(h, backend).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn leases_side_by_side_and_a_drop_stops_only_its_own() {
    let (h, backend, a) = rig(Duration::from_secs(60)).await;
    let b = mirror(&h, "b").await;
    let la = a.acquire_lease(OnDrop::StopAndRelease).await.unwrap();
    let lb = b.acquire_lease(OnDrop::Release).await.unwrap();
    play(&lb, pink()).await.unwrap();
    assert!(la.lost().is_none(), "another lease takes nothing from a");
    drop(la);
    // A dropped lease stops only the generators it armed: b's plays on.
    until("a's lease gone", T, || generator(&b).leases.len() == 1).await;
    until("b's firing mirrored", T, || generator(&b).firing()).await;
    let g = generator(&b);
    assert_eq!(g.owner(), Some(b.client_id()));
    assert_ne!(g.last_action.unwrap().action, GenAction::Stop);
    lb.end().await.unwrap();
    until("b stopped", T, || !generator(&b).firing()).await;
    drop((a, b));
    stop(h, backend).await;
}

/// A lease that armed a measurement's generator and fired it: ending the lease stops that
/// generator by its key, not only the lease's own ad-hoc one, then releases.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ending_a_lease_stops_the_measurement_it_armed() {
    let (h, backend, c) = rig(Duration::from_secs(60)).await;
    let mut config = transfer("main");
    config.stimulus = Some(ac2_proto::model::StimSpec::of(&pink()));
    let meas = match c.call(Command::MeasCreate { config }).await.unwrap() {
        ac2_proto::ReplyBody::Measurement(m) => m.id,
        r => panic!("{r:?}"),
    };
    let lease = c.acquire_lease(OnDrop::StopAndRelease).await.unwrap();
    lease.arm_meas(meas).await.unwrap();
    let g = lease
        .fire_gen(ac2_proto::model::GenKey::Meas { meas })
        .await
        .unwrap();
    assert!(g.firing(), "{g:?}");
    let firing = g.rev;
    let at = lease
        .end_at()
        .await
        .unwrap()
        .expect("stop and release sent");
    // Stop and release each moved the generator on.
    assert!(at.0 >= firing.0 + 2, "{firing:?} → {at:?}");
    until("stopped and released", T, || {
        let g = generator(&c);
        !g.firing() && !g.armed() && g.owner().is_none()
    })
    .await;
    drop(c);
    stop(h, backend).await;
}

/// An arm takes the place of the generator the same lease armed before: its own ad-hoc
/// generator on an output, then a measurement's on the same output, then back again; each
/// arm stops the one before rather than being refused for the outputs it reserved.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_arm_takes_the_place_of_the_leases_last() {
    let (h, backend, c) = rig(Duration::from_secs(60)).await;
    let mut config = transfer("main");
    config.stimulus = Some(ac2_proto::model::StimSpec::of(&pink()));
    let meas = match c.call(Command::MeasCreate { config }).await.unwrap() {
        ac2_proto::ReplyBody::Measurement(m) => m.id,
        r => panic!("{r:?}"),
    };
    // The callback drains each route change: the output path queues only a few.
    let mut d = backend.take_driver().unwrap();
    let lease = c.acquire_lease(OnDrop::StopAndRelease).await.unwrap();
    let own = lease.own_key();
    let key = ac2_proto::model::GenKey::Meas { meas };
    lease.arm(pink()).await.unwrap();
    run(&mut d, 0.1);
    let g = lease.arm_meas(meas).await.unwrap();
    run(&mut d, 0.1);
    assert!(
        g.gen_of(own).is_none() && g.gen_of(key).is_some_and(|s| s.armed),
        "{g:?}"
    );
    let g = lease.arm(pink()).await.unwrap();
    assert!(
        g.gen_of(key).is_none() && g.gen_of(own).is_some_and(|s| s.armed),
        "{g:?}"
    );
    lease.end().await.unwrap();
    drop((c, backend));
    tokio::task::spawn_blocking(move || shutdown_driving(h, Some(d)))
        .await
        .unwrap();
}
