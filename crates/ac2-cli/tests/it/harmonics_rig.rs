//! `meas harmonics` against a real daemon (fake backend, the generator's sine on its loop):
//! the plate's rows of the next reading, its numbers as JSON, what it says without a sine,
//! and the refusals.
#![allow(clippy::unwrap_used)]

use ac2_client::OnDrop;
use ac2_proto::model::{GeneratorSettings, Signal};
use ac2_proto::units::{Dbfs, Hz};

use super::common::{ac2, client, rig};

const LEVEL: f64 = -20.0;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn harmonics_reads_the_generators_sine() {
    let (_h, ep) = rig();
    let c = client(&ep, "harmonics-rig-test").await;
    for args in [
        &["stream", "open", "--backend", "fake", "--in", "1-2"][..],
        &[
            "meas", "new", "spectrum", "--input", "1", "--name", "Spec", "--start",
        ][..],
        &[
            "meas", "new", "tf", "--ref", "1", "--meas", "2", "--name", "Tf",
        ][..],
    ] {
        let (code, text) = ac2(&ep, true, args).await.text();
        assert_eq!(code, 0, "{args:?}: {text}");
    }

    // Before the generator fires, the frames carry no reading: said, not an error.
    let (code, text) = ac2(&ep, false, &["meas", "harmonics", "Spec"]).await.text();
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("Spec · in 1"), "{text}");
    assert!(text.contains("generator is not firing a sine"), "{text}");

    let lease = c.acquire_lease(OnDrop::StopAndRelease).await.unwrap();
    lease
        .arm(GeneratorSettings {
            signal: Signal::Sine {
                freq: Hz(1000.0),
                on_bin: false,
            },
            level: Dbfs(LEVEL),
            band: None,
            outputs: vec![0],
        })
        .await
        .unwrap();
    lease.fire().await.unwrap();

    let (code, text) = ac2(&ep, false, &["meas", "harmonics", "Spec"]).await.text();
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("sine 1"), "{text}");
    assert!(text.contains("H1"), "{text}");
    assert!(text.contains("THD+N"), "{text}");

    let run = ac2(&ep, true, &["meas", "harmonics", "Spec"]).await;
    assert_eq!(run.code, 0, "{} {}", run.stdout, run.stderr);
    let j = run.json(&["meas", "harmonics", "Spec"]);
    assert_eq!(j["name"], "Spec", "{j}");
    assert_eq!(j["input"], "1", "{j}");
    assert_eq!(j["stale"], false, "{j}");
    let h = &j["harmonics"];
    assert_eq!(h["f0"], 1000.0, "{j}");
    assert_eq!(h["reading"]["type"], "read", "{j}");
    let fundamental = h["reading"]["fundamental"].as_f64().unwrap();
    assert!((fundamental - LEVEL).abs() < 0.5, "{j}");
    assert_eq!(h["thd_n"]["type"], "read", "{j}");
    // A digital loopback leaves the samples' rounding alone: a bound, with no percentage.
    assert!(j["thd_percent"].is_null(), "{j}");
    assert!(j["thd_n_percent"].is_null(), "{j}");
    let rows: Vec<&str> = j["text"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t.as_str())
        .collect();
    for name in ["THD  ", "THD+N  "] {
        let row = rows.iter().find(|r| r.starts_with(name)).unwrap();
        assert!(row.contains("< \u{2212}144.4 dB"), "{j}");
    }
    assert!(j["text"][0].as_str().unwrap().starts_with("sine 1"), "{j}");

    // A wait too short for any frame is an error naming `--wait`, not a silent exit 0.
    let (code, text) = ac2(&ep, false, &["meas", "harmonics", "Spec", "--wait", "1ms"])
        .await
        .text();
    assert_ne!(code, 0, "{text}");
    assert!(text.contains("--wait"), "{text}");

    // A long average is still settling after a short wait: said as an error.
    for args in [
        &["meas", "new", "spectrum", "--input", "1", "--name", "Slow"][..],
        &["meas", "set", "Slow", "--average", "exp:60s"][..],
        &["meas", "start", "Slow"][..],
    ] {
        let (code, text) = ac2(&ep, true, args).await.text();
        assert_eq!(code, 0, "{args:?}: {text}");
    }
    let (code, text) = ac2(&ep, false, &["meas", "harmonics", "Slow", "--wait", "2s"])
        .await
        .text();
    assert_ne!(code, 0, "{text}");
    assert!(text.contains("Slow is still settling after"), "{text}");
    assert!(text.contains("--wait"), "{text}");

    // The live view starts at once, a line per new frame until `--for` ends it.
    let run = ac2(
        &ep,
        true,
        &["meas", "harmonics", "Slow", "--watch", "--for", "500ms"],
    )
    .await;
    assert_eq!(run.code, 0, "{} {}", run.stdout, run.stderr);
    let views: Vec<serde_json::Value> = run
        .stdout
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert!(!views.is_empty(), "{}", run.stdout);
    for v in &views {
        assert!(v["frame"].is_null() || v["name"] == "Slow", "{v}");
    }

    // Not a spectrum, or not running: refused.
    let (code, text) = ac2(&ep, false, &["meas", "harmonics", "Tf"]).await.text();
    assert_ne!(code, 0, "{text}");
    assert!(text.contains("Tf is not a spectrum"), "{text}");
    let (code, text) = ac2(&ep, false, &["meas", "stop", "Spec"]).await.text();
    assert_eq!(code, 0, "{text}");
    let (code, text) = ac2(&ep, false, &["meas", "harmonics", "Spec"]).await.text();
    assert_ne!(code, 0, "{text}");
    assert!(text.contains("Spec is not running"), "{text}");
}
