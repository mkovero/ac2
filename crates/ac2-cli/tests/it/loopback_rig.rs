//! `ac2 status` on a stream whose loopback is configured: one that returns nothing is said
//! so on the `clock` line, not taken for a drift still waiting for a stimulus.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use ac2_audio::fake::{FakeDrive, FakePath};
use ac2_audio::{FakeBackend, FakeConfig};
use ac2_client::{Endpoints, OnDrop};
use ac2_proto::model::{GeneratorSettings, LoopbackRoute, Signal, StreamConfig, TimingState};
use ac2_proto::units::Dbfs;
use ac2_proto::{Command, ReplyBody};

use super::common::{ac2, client, rig_on, stream};

async fn status(ep: &Endpoints) -> String {
    let r = ac2(ep, false, &["status"]).await;
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    r.stdout
}

/// Opens a stream with loopback output 1 → input 2 on a rig with `paths`, plays pink noise
/// on output 1 for a few seconds of device time and returns the status once the monitor's
/// state is `until`.
async fn play_and_status(paths: Vec<FakePath>, until: fn(&TimingState) -> bool) -> String {
    let backend = FakeBackend::new(FakeConfig {
        drive: FakeDrive::Manual,
        paths,
        ..FakeConfig::default()
    })
    .unwrap();
    // Debug builds run the DSP slower than real time; the lease is not under test.
    let (_h, ep) = rig_on(Arc::new(backend.clone()), |cfg| {
        cfg.lease_expiry = Duration::from_secs(60);
    });
    let c = client(&ep, "loopback-rig-test").await;
    c.call(Command::StreamOpen {
        config: StreamConfig {
            sample_rate_hz: Some(48_000),
            buffer_frames: Some(256),
            loopback: Some(LoopbackRoute {
                output: 0,
                input: 1,
            }),
            ..stream(vec![0, 1])
        },
    })
    .await
    .unwrap();
    let lease = c
        .acquire_lease(false, OnDrop::StopAndRelease)
        .await
        .unwrap();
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
    let mut d = {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(d) = backend.take_driver() {
                break d;
            }
            assert!(Instant::now() < deadline, "no driver parked");
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    };
    // 4 s of device time in 50 ms steps, each once the daemon has read the last.
    for _ in 0..80 {
        d.run_blocks(10);
        let deadline = Instant::now() + Duration::from_secs(30);
        while d.capture_queued() > 0 {
            assert!(
                Instant::now() < deadline,
                "the daemon stopped reading audio"
            );
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }
    let deadline = Instant::now() + Duration::from_secs(30);
    let text = loop {
        let ReplyBody::Snapshot(s) = c.call(Command::StateSnapshot).await.unwrap() else {
            panic!("snapshot");
        };
        if until(&s.state.timing.state) {
            break status(&ep).await;
        }
        assert!(Instant::now() < deadline, "{:?}", s.state.timing);
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    drop(lease);
    text
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_loopback_returning_nothing_is_said_on_the_clock_line() {
    let text = play_and_status(Vec::new(), |s| *s == TimingState::Lost).await;
    // Trouble: the line starts with `!`.
    assert!(
        text.contains(
            "\n! clock   one clock · loopback returns nothing (out 1 → in 2): drift not measured\n"
        ),
        "{text}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_loopback_that_returns_is_no_trouble() {
    let text = play_and_status(vec![FakePath::loopback(0, 1, 32)], |s| {
        matches!(s, TimingState::Locked { .. })
    })
    .await;
    let line = text
        .lines()
        .find(|l| l.contains(" clock "))
        .unwrap_or_else(|| panic!("no clock line in\n{text}"));
    assert!(line.starts_with("  clock   one clock · "), "{line}");
    assert!(!line.contains("loopback"), "{line}");
}
