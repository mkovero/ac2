//! `ac2 meas new … --start` against a real daemon on the simulated rig: on an input the
//! open stream does not capture it creates nothing, so a retry cannot make a duplicate.
#![allow(clippy::unwrap_used)]

use ac2_client::Endpoints;
use serde_json::Value;

use super::common::{self, rig};

async fn ac2(ep: &Endpoints, args: &[&str]) -> (u8, Value) {
    let r = common::ac2(ep, true, args).await;
    (r.code, r.json(args))
}

async fn ok(ep: &Endpoints, args: &[&str]) -> Value {
    let (code, v) = ac2(ep, args).await;
    assert_eq!(code, 0, "{args:?}: {v}");
    v
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn meas_new_start_on_an_uncaptured_input_creates_nothing() {
    let (h, ep) = rig();
    let tf = |name: &'static str, start: bool| {
        let mut a = vec![
            "meas", "new", "tf", "--name", name, "--ref", "5", "--meas", "1",
        ];
        if start {
            a.push("--start");
        }
        a
    };

    // No stream: a started measurement waits for one, whatever inputs it names.
    let m = ok(&ep, &tf("early", true)).await;
    assert_eq!(m["running"], true, "{m}");
    ok(&ep, &["meas", "rm", "early"]).await;

    ok(&ep, &["stream", "open", "--backend", "fake", "--in", "1-4"]).await;
    let before = ok(&ep, &["meas", "list"]).await;
    let (code, e) = ac2(&ep, &tf("TF 2", true)).await;
    assert_eq!(code, 1, "{e}");
    assert_eq!(
        e["error"]["msg"], "input 5 is not captured by the audio I/O",
        "{e}"
    );
    assert_eq!(ok(&ep, &["meas", "list"]).await, before);

    // Without --start a stopped measurement is made; the daemon refuses its start in the
    // same words, numbering the input as the operator does.
    ok(&ep, &tf("TF 2", false)).await;
    let (code, e) = ac2(&ep, &["meas", "start", "TF 2"]).await;
    assert_eq!(code, 1, "{e}");
    assert_eq!(e["error"]["code"], "invalid", "{e}");
    assert_eq!(
        e["error"]["msg"], "invalid: input 5 is not captured by the stream",
        "{e}"
    );
    h.shutdown();
}

/// `meas new --stim …` keeps the stimulus with the measurement, `meas set --stim …`
/// replaces it whole and `--no-stim` clears it; one on a sweep, or above the max level, is
/// refused and changes nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_live_measurement_keeps_the_stimulus_given() {
    let (h, ep) = rig();
    ok(&ep, &["stream", "open", "--backend", "fake", "--in", "1-4"]).await;
    let tf = [
        "meas",
        "new",
        "tf",
        "--name",
        "main",
        "--ref",
        "1",
        "--meas",
        "2",
        "--stim",
        "pink",
        "--stim-level",
        "-30dbfs",
        "--stim-out",
        "1",
        "--stim-hp",
        "40hz",
    ];
    let m = ok(&ep, &tf).await;
    let s = &m["config"]["stimulus"];
    assert_eq!(s["signal"]["colour"]["type"], "pink", "{m}");
    assert_eq!(s["signal"]["level"], -30.0, "{m}");
    assert_eq!(
        s["routes"],
        serde_json::json!([{"output": 0, "trim": 0.0}]),
        "{m}"
    );
    assert_eq!(s["signal"]["band"]["highpass"], 40.0, "{m}");

    let set = [
        "meas",
        "set",
        "main",
        "--stim",
        "sine",
        "--stim-freq",
        "1khz",
        "--stim-level",
        "-25dbfs",
        "--stim-out",
        "1,2",
    ];
    let m = ok(&ep, &set).await;
    let s = &m["config"]["stimulus"];
    assert_eq!(
        s["signal"],
        serde_json::json!({"type": "sine", "freq": 1000.0, "on_bin": true, "level": -25.0}),
        "replaced whole: {m}"
    );
    assert_eq!(
        s["routes"],
        serde_json::json!([{"output": 0, "trim": 0.0}, {"output": 1, "trim": 0.0}]),
        "{m}"
    );
    let mut as_typed = set.to_vec();
    as_typed.push("--stim-as-typed");
    let m = ok(&ep, &as_typed).await;
    assert_eq!(m["config"]["stimulus"]["signal"]["on_bin"], false, "{m}");

    let (code, e) = ac2(
        &ep,
        &[
            "meas",
            "set",
            "main",
            "--stim",
            "pink",
            "--stim-level",
            "0dbfs",
            "--stim-out",
            "1",
        ],
    )
    .await;
    assert_ne!(code, 0, "{e}");
    assert_eq!(e["error"]["code"], "refused", "{e}");
    let kept = ok(&ep, &["meas", "list"]).await;
    assert_eq!(
        kept[0]["config"]["stimulus"]["signal"]["level"], -25.0,
        "{kept}"
    );
    let m = ok(&ep, &["meas", "set", "main", "--no-stim"]).await;
    assert_eq!(m["config"]["stimulus"], Value::Null, "{m}");

    let (code, e) = ac2(
        &ep,
        &[
            "meas",
            "new",
            "sweep",
            "--name",
            "sw",
            "--ref",
            "1",
            "--meas",
            "2",
            "--out",
            "1",
            "--level",
            "-40dbfs",
            "--stim",
            "pink",
            "--stim-level",
            "-30dbfs",
            "--stim-out",
            "1",
        ],
    )
    .await;
    assert_eq!(code, 1, "{e}");
    assert_eq!(e["error"]["code"], "usage", "{e}");
    h.shutdown();
}
