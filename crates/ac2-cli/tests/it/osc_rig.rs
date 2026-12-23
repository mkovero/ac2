//! `ac2 osc …`, `ac2 cue …`, `ac2 rig …` and `ac2 meas scope` against a real daemon on the simulated rig:
//! a meter made the rig's, its cues set and shown by name, the OSC target and the monitor
//! at start, and the warning a `stream close` prints while a rig meter runs.
#![allow(clippy::unwrap_used)]

use std::net::UdpSocket;

use ac2_client::Endpoints;
use serde_json::Value;

use super::common::{self, fake_backend, rig_on};

/// Exit code, stdout as JSON, stderr.
pub(crate) async fn ac2(ep: &Endpoints, args: &[&str]) -> (u8, Value, String) {
    let r = common::ac2(ep, true, args).await;
    let v = r.json(args);
    (r.code, v, r.stderr)
}

pub(crate) async fn ok(ep: &Endpoints, args: &[&str]) -> (Value, String) {
    let (code, v, se) = ac2(ep, args).await;
    assert_eq!(code, 0, "{args:?}: {v} {se}");
    (v, se)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rig_meter_cues_status_and_close_warning() {
    let dir = tempfile::tempdir().unwrap();
    let (h, ep) = rig_on(fake_backend(), |cfg| {
        cfg.rig_settings = Some(dir.path().join("rig.json"));
        cfg.rig_logs = Some(dir.path().join("rig-logs"));
    });

    ok(&ep, &["stream", "open", "--backend", "fake", "--in", "1-4"]).await;
    ok(
        &ep,
        &["meas", "new", "spl", "--input", "1", "--name", "Stage"],
    )
    .await;
    ok(
        &ep,
        &[
            "spl",
            "leq",
            "set",
            "--meas",
            "Stage",
            "--windows",
            "a:1min,c:15min",
            "--limit",
            "a:1min=99db",
        ],
    )
    .await;
    let (m, _) = ok(&ep, &["meas", "scope", "Stage", "rig"]).await;
    assert_eq!(m["config"]["scope"], "rig", "{m}");

    // A cue on a window by name, then one more state on the same cue by index.
    let (q, _) = ok(
        &ep,
        &[
            "cue",
            "Stage",
            "window:a:1min",
            "--over",
            "/light/red i:1",
            "--ok",
            "/light/off",
            "--append-level",
        ],
    )
    .await;
    assert_eq!(q["label"], "LAeq 1 min", "{q}");
    assert_eq!(q["cue"]["over"]["osc"]["path"], "/light/red", "{q}");
    assert_eq!(q["cue"]["over"]["osc"]["args"][0]["value"], 1, "{q}");
    assert_eq!(q["cue"]["over"]["osc"]["append_level"], true, "{q}");
    let (q, _) = ok(
        &ep,
        &[
            "cue",
            "Stage",
            "window:1",
            "--near",
            "/light/amber 0.5 stage",
        ],
    )
    .await;
    assert_eq!(q["cue"]["near"]["osc"]["args"][0]["type"], "float", "{q}");
    assert_eq!(q["cue"]["near"]["osc"]["args"][1]["value"], "stage", "{q}");
    assert_eq!(q["cue"]["over"]["osc"]["path"], "/light/red", "kept: {q}");
    ok(&ep, &["cue", "Stage", "meter", "--fault", "/light/blink"]).await;
    // No such window: named in words.
    let (code, e, _) = ac2(&ep, &["cue", "Stage", "window:30min", "--ok", "/x"]).await;
    assert_eq!(code, 1, "{e}");
    let msg = e["error"]["msg"].as_str().unwrap();
    assert!(msg.contains("no LZeq 30 min window"), "{msg}");
    assert!(msg.contains("LCeq 15 min"), "{msg}");

    // Target, monitor at start, test message.
    let rx = UdpSocket::bind("127.0.0.1:0").unwrap();
    let addr = rx.local_addr().unwrap().to_string();
    let (rig, _) = ok(&ep, &["osc", "target", &addr]).await;
    assert_eq!(rig["osc_target"], addr.as_str(), "{rig}");
    ok(&ep, &["rig", "monitor-at-start", "on"]).await;
    let (r, _) = ok(&ep, &["rig", "resume-stream-at-start", "on"]).await;
    assert_eq!(r["resume_stream_at_start"], true, "{r}");
    assert!(
        r["resume_stream"].is_object(),
        "the open stream is kept: {r}"
    );
    let (t, _) = ok(&ep, &["osc", "test", "/ping", "i:7", "-3", "s:hi"]).await;
    assert_eq!(t["sent"]["args"][1]["value"], -3, "{t}");

    let (st, _) = ok(&ep, &["rig", "status"]).await;
    assert_eq!(st["osc_target"], addr.as_str(), "{st}");
    assert_eq!(st["monitor_at_start"], true, "{st}");
    assert_eq!(st["resume_stream_at_start"], true, "{st}");
    assert!(st["osc"]["sent"].as_u64().unwrap() >= 1, "{st}");
    let meters = st["meters"].as_array().unwrap();
    assert_eq!(meters.len(), 1, "{st}");
    assert_eq!(meters[0]["name"], "Stage");
    let subjects: Vec<&str> = meters[0]["cues"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["subject"].as_str().unwrap())
        .collect();
    assert_eq!(subjects, ["meter", "LAeq 1 min"], "{st}");

    // Clearing one cue.
    let (q, _) = ok(&ep, &["cue", "Stage", "meter", "--clear"]).await;
    assert!(q["cue"].is_null(), "{q}");

    // Closing the stream leaves the rig meter blind: the reply's warning, by name.
    let (_, se) = ok(&ep, &["stream", "close"]).await;
    let w: Value = serde_json::from_str(se.trim()).unwrap_or_else(|e| panic!("{e}: {se}"));
    let w = w["warning"].as_str().unwrap();
    assert!(
        w.contains("Stage (1)") && w.contains("stop metering"),
        "{w}"
    );
    // Closed already: nothing to warn about.
    let (_, se) = ok(&ep, &["stream", "close"]).await;
    assert!(se.is_empty(), "{se}");
    // A close leaves nothing to resume.
    let (st, _) = ok(&ep, &["rig", "status"]).await;
    assert!(st["resume_stream"].is_null(), "{st}");

    ok(&ep, &["osc", "target", "off"]).await;
    let (m, _) = ok(&ep, &["meas", "scope", "Stage", "session"]).await;
    assert_eq!(m["config"]["scope"], "session", "{m}");
    h.shutdown();
}
