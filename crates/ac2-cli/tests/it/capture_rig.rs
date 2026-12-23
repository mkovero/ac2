//! `ac2 trace capture [--settle]` against a real daemon on the fake backend: a settled
//! capture waits for a full average, a timed-out one stores nothing, a capture of an average
//! still filling says how full it was, and a kind without a fill figure is refused.
#![allow(clippy::unwrap_used)]

use ac2_client::{Client, Endpoints, OnDrop, StimulusLease};
use ac2_proto::Command;
use ac2_proto::model::{GeneratorSettings, LoopbackRoute, Signal, StreamConfig};
use ac2_proto::units::Dbfs;
use ac2d::Handle;
use serde_json::Value;

use super::common::{self, client, rig, stream};

async fn ok(ep: &Endpoints, args: &[&str]) -> Value {
    let r = common::ac2(ep, true, args).await;
    assert_eq!(r.code, 0, "{args:?}: {} {}", r.stdout, r.stderr);
    r.json(args)
}

fn trace_names(l: &Value) -> Vec<String> {
    l.as_array()
        .unwrap()
        .iter()
        .map(|t| t["edit"]["name"].as_str().unwrap().to_owned())
        .collect()
}

/// A daemon on the fake backend with pink noise on its loop (output 1 to input 1), so a
/// transfer function's averages fill; the client holds the generator's lease.
async fn pink_rig() -> (Handle, Endpoints, Client, StimulusLease) {
    let (h, ep) = rig();
    let c = client(&ep, "capture-rig-test").await;
    c.call(Command::StreamOpen {
        config: StreamConfig {
            loopback: Some(LoopbackRoute {
                output: 0,
                input: 0,
            }),
            ..stream(vec![0, 1, 2, 3])
        },
    })
    .await
    .unwrap();
    let lease = c.acquire_lease(OnDrop::StopAndRelease).await.unwrap();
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
    (h, ep, c, lease)
}

/// A running transfer function `name` whose full-rate stage holds `blocks` blocks.
async fn tf(ep: &Endpoints, name: &str, blocks: &str) {
    ok(
        ep,
        &[
            "meas", "new", "tf", "--ref", "1", "--meas", "2", "--name", name, "--blocks", blocks,
            "--start",
        ],
    )
    .await;
}

/// A deep average is still filling when captured: the capture goes ahead and says how full,
/// in words and as `filled`; `--settle` with a short limit gives up, stores nothing and
/// says how full it got.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_capture_of_a_filling_average_says_how_full() {
    let (h, ep, _c, _lease) = pink_rig().await;
    tf(&ep, "Deep", "100000").await;

    // The plain captures come first: the first frame is in before the short wait. A loaded
    // machine takes a while to that frame, and until then there is nothing to capture.
    let mut r = common::ac2(&ep, false, &["trace", "capture", "Deep", "--name", "half"]).await;
    for _ in 0..100 {
        if !r.stderr.contains("no result to capture") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        r = common::ac2(&ep, false, &["trace", "capture", "Deep", "--name", "half"]).await;
    }
    assert_eq!(r.code, 0, "{}", r.stderr);
    let line = r.stdout.lines().last().unwrap();
    assert!(
        line.starts_with("captured half (average ") && line.ends_with("% full)"),
        "{}",
        r.stdout
    );
    let t = ok(&ep, &["trace", "capture", "Deep", "--name", "half 2"]).await;
    let filled = t["filled"].as_f64().unwrap();
    assert!((0.0..1.0).contains(&filled), "{t}");
    // The most it can have been: from the first frame after the reply, if one came.
    let hi = &t["filled_max"];
    assert!(hi.is_null() || hi.as_f64().unwrap() >= filled, "{t}");
    assert_eq!(t["full"], false, "{t}");
    assert_eq!(t["edit"]["name"], "half 2");
    let before = trace_names(&ok(&ep, &["trace", "list"]).await);
    let args = [
        "trace", "capture", "Deep", "--name", "never", "--settle", "200ms",
    ];
    let r = common::ac2(&ep, false, &args).await;
    assert_eq!(r.code, 1, "{} {}", r.stdout, r.stderr);
    assert!(
        // A loaded machine may not deliver a first frame within the wait.
        (r.stderr.contains("% full after 0.") || r.stderr.contains("frame after 0."))
            && r.stderr.contains("; not captured"),
        "{}",
        r.stderr
    );
    // Off a terminal no progress is printed: the refusal is the only line.
    assert_eq!(r.stderr.trim().lines().count(), 1, "{}", r.stderr);
    assert_eq!(trace_names(&ok(&ep, &["trace", "list"]).await), before);

    h.shutdown();
}

/// A spectrum's frame carries no fill, so `--settle` refuses rather than guess, and
/// captures nothing. So does a stopped transfer function: no frame states its fill.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn settle_on_a_spectrum_is_refused() {
    let (h, ep) = rig();
    ok(&ep, &["stream", "open", "--backend", "fake", "--in", "1-2"]).await;
    ok(
        &ep,
        &[
            "meas", "new", "spectrum", "--input", "1", "--name", "Spec", "--start",
        ],
    )
    .await;
    let args = ["trace", "capture", "Spec", "--name", "s", "--settle"];
    let r = common::ac2(&ep, false, &args).await;
    assert_eq!(r.code, 1, "{} {}", r.stdout, r.stderr);
    assert!(
        r.stderr.contains(
            "Spec is a spectrum, whose frames report no fill of their average; --settle needs \
             a transfer function"
        ),
        "{}",
        r.stderr
    );
    assert!(trace_names(&ok(&ep, &["trace", "list"]).await).is_empty());

    ok(
        &ep,
        &[
            "meas", "new", "tf", "--ref", "1", "--meas", "2", "--name", "Idle",
        ],
    )
    .await;
    let args = ["trace", "capture", "Idle", "--name", "i", "--settle", "5s"];
    let r = common::ac2(&ep, false, &args).await;
    assert_eq!(r.code, 1, "{} {}", r.stdout, r.stderr);
    assert!(
        r.stderr.contains(
            "Idle is not running, so nothing is being averaged and no frame says how full its \
             kept average is"
        ),
        "{}",
        r.stderr
    );
    assert!(trace_names(&ok(&ep, &["trace", "list"]).await).is_empty());
    h.shutdown();
}

/// `--settle` returns once the average is full and captures then: the capture states a
/// full average.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn slow_settle_captures_a_full_average() {
    let (h, ep, _c, _lease) = pink_rig().await;
    tf(&ep, "Quick", "1").await;
    let t = ok(
        &ep,
        &[
            "trace", "capture", "Quick", "--name", "full", "--settle", "60s",
        ],
    )
    .await;
    assert_eq!(t["filled"], 1.0, "{t}");
    assert_eq!(t["filled_max"], 1.0, "{t}");
    assert_eq!(t["full"], true, "{t}");
    let r = common::ac2(
        &ep,
        false,
        &["trace", "capture", "Quick", "--name", "full 2"],
    )
    .await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(!r.stdout.contains("% full"), "{}", r.stdout);

    // A spectrum captures with no fill to state, once it has a result to capture.
    ok(
        &ep,
        &[
            "meas", "new", "spectrum", "--input", "2", "--name", "Spec", "--start",
        ],
    )
    .await;
    let args = ["trace", "capture", "Spec", "--name", "s"];
    let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let t = loop {
        let r = common::ac2(&ep, true, &args).await;
        if r.code == 0 || std::time::Instant::now() > end {
            assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
            break r.json(&args);
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    };
    assert!(t.get("filled").is_none() && t.get("full").is_none(), "{t}");
    h.shutdown();
}
