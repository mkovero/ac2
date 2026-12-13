//! `meas noise` against a real daemon (fake backend): the plate's two rows of the next
//! settled reading, its numbers as JSON, the error while the average is still filling,
//! and what a captured spectrum trace keeps (`trace show`).
#![allow(clippy::unwrap_used)]

use super::common::{ac2, rig};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn noise_reads_the_band_level_of_a_spectrum() {
    let (_h, ep) = rig();
    for args in [
        &["stream", "open", "--backend", "fake", "--in", "1-2"][..],
        &[
            "meas", "new", "spectrum", "--input", "1", "--name", "Spec", "--start",
        ][..],
    ] {
        let (code, text) = ac2(&ep, true, args).await.text();
        assert_eq!(code, 0, "{args:?}: {text}");
    }

    let (code, text) = ac2(&ep, false, &["meas", "noise", "Spec"]).await.text();
    assert_eq!(code, 0, "{text}");
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 3, "{text}");
    assert!(lines[0].starts_with("Spec · in 1 · "), "{text}");
    assert!(lines[1].starts_with("20 Hz – 20 kHz  "), "{text}");
    assert!(lines[1].ends_with(" dBFS"), "{text}");
    assert!(lines[2].starts_with("A-weighted  "), "{text}");
    assert!(lines[2].ends_with(" dBFS"), "{text}");

    let run = ac2(&ep, true, &["meas", "noise", "Spec"]).await;
    assert_eq!(run.code, 0, "{} {}", run.stdout, run.stderr);
    let j = run.json(&["meas", "noise", "Spec"]);
    assert_eq!(j["name"], "Spec", "{j}");
    assert_eq!(j["input"], "1", "{j}");
    assert_eq!(j["band"]["lo_hz"], 20.0, "{j}");
    assert_eq!(j["band"]["hi_hz"], 20_000.0, "{j}");
    assert_eq!(j["scale"], "dbfs", "{j}");
    assert_eq!(j["settling"], false, "{j}");
    assert!(j["level"].as_f64().is_some(), "{j}");
    assert!(j["a_weighted"].as_f64().is_some(), "{j}");
    assert_eq!(j["text"].as_array().unwrap().len(), 2, "{j}");

    // A captured spectrum keeps its analysis and its band levels.
    let (code, text) = ac2(&ep, false, &["trace", "capture", "Spec", "--name", "Floor"])
        .await
        .text();
    assert_eq!(code, 0, "{text}");
    let (code, text) = ac2(&ep, false, &["trace", "show", "Floor"]).await.text();
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("\n  spectrum    "), "{text}");
    assert!(text.contains(" window · "), "{text}");
    assert!(text.contains("\n  levels      20 Hz – 20 kHz  "), "{text}");
    assert!(text.contains("\n              A-weighted  "), "{text}");

    // A long average is still settling after a short wait: said as an error.
    for args in [
        &["meas", "new", "spectrum", "--input", "1", "--name", "Slow"][..],
        &["meas", "set", "Slow", "--average", "exp:60s"][..],
        &["meas", "start", "Slow"][..],
    ] {
        let (code, text) = ac2(&ep, true, args).await.text();
        assert_eq!(code, 0, "{args:?}: {text}");
    }
    let (code, text) = ac2(&ep, false, &["meas", "noise", "Slow", "--wait", "2s"])
        .await
        .text();
    assert_ne!(code, 0, "{text}");
    assert!(
        text.contains("Slow is still settling after 2.0 s: give it longer with --wait"),
        "{text}"
    );

    // The live view, a line per new frame until `--for` ends it.
    let run = ac2(
        &ep,
        true,
        &["meas", "noise", "Slow", "--watch", "--for", "500ms"],
    )
    .await;
    assert_eq!(run.code, 0, "{} {}", run.stdout, run.stderr);
    for l in run.stdout.lines() {
        let v: serde_json::Value = serde_json::from_str(l).unwrap();
        assert!(v["frame"].is_null() || v["name"] == "Slow", "{v}");
    }
}
