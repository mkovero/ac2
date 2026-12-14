//! `tf run`: a transfer measurement's stimulus fired, the first arrival inserted, the
//! average waited for, one trace captured, and the stimulus stopped and released in every
//! case. Against the daemon on its simulated rig (no audio leaves the process).

use std::time::Duration;

use serde_json::{Value, json};

use super::{R, Rig, ac2, fake, ok_json};

/// The simulated rig with audio I/O open on inputs 1 and 2 and transfer measurement `TF L`
/// (in 2 re in 1, `blocks` blocks at full rate), with pink noise on out 1 as its stimulus
/// unless `stim` is false.
async fn tf_rig(blocks: &str, stim: bool) -> R<Rig> {
    let f = fake()?;
    ok_json(
        &f,
        &[
            "stream",
            "open",
            "--backend",
            "fake",
            "--in",
            "1,2",
            "--json",
        ],
    )
    .await?;
    let mut args = vec![
        "meas", "new", "tf", "--name", "TF L", "--ref", "1", "--meas", "2", "--blocks", blocks,
    ];
    if stim {
        args.extend([
            "--stim",
            "pink",
            "--stim-level",
            "-30dbfs",
            "--stim-out",
            "1",
        ]);
    }
    args.push("--json");
    ok_json(&f, &args).await?;
    Ok(f)
}

fn events(stdout: &str) -> Vec<Value> {
    stdout
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

async fn state(f: &Rig) -> R<Value> {
    Ok(ok_json(f, &["state", "dump"]).await?["state"].clone())
}

/// Nothing plays, no lease is held, no trace stored, the measurement stopped again.
async fn left_as_found(f: &Rig) -> R {
    let st = state(f).await?;
    let g = &st["generator"];
    assert_eq!(
        (g["leases"].clone(), g["generators"].clone()),
        (json!([]), json!([])),
        "{g}"
    );
    assert_eq!(st["measurements"][0]["running"], false, "{st}");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn tf_run_stores_one_settled_capture_with_the_found_delay_and_stops() -> R {
    let f = tf_rig("1", true).await?;
    let r = tokio::time::timeout(
        Duration::from_secs(120),
        ac2(&f, &["--json", "tf", "run", "TF L", "--name", "L pink -30"]),
    )
    .await??;
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    let lines = events(&r.stdout);
    let names: Vec<&str> = lines.iter().filter_map(|v| v["event"].as_str()).collect();
    assert_eq!(
        names,
        ["armed", "firing", "delay", "settled", "stored", "stopped"],
        "{}",
        r.stdout
    );
    let inserted = lines[2]["inserted"]["applied"]
        .as_f64()
        .ok_or("no inserted delay")?;
    assert_eq!(
        lines[2]["finding"]["outcome"]["type"], "accepted",
        "{}",
        lines[2]
    );
    assert_eq!(lines[3]["filled"], 1.0);
    let trace = &lines[4]["trace"];
    assert_eq!(trace["edit"]["name"], "L pink -30");
    assert_eq!(trace["delay"].as_f64(), Some(inserted), "{trace}");
    left_as_found(&f).await
}

#[tokio::test(flavor = "multi_thread")]
async fn tf_run_says_each_stage_in_words() -> R {
    let f = tf_rig("1", true).await?;
    let r = tokio::time::timeout(
        Duration::from_secs(120),
        ac2(&f, &["tf", "run", "TF L", "--name", "words"]),
    )
    .await??;
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    let lines: Vec<&str> = r.stdout.lines().collect();
    assert_eq!(lines.len(), 6, "{}", r.stdout);
    assert_eq!(
        lines[0],
        "ARMED   TF L: pink noise at −30.0 dBFS on 1 · Output 1"
    );
    assert_eq!(lines[1], "FIRING");
    assert!(
        lines[2].starts_with("delay   ") && lines[2].contains(" inserted (ACCEPTED, PSR "),
        "{}",
        lines[2]
    );
    assert!(
        lines[3].starts_with("settled after ") && lines[3].ends_with(": average full"),
        "{}",
        lines[3]
    );
    assert!(
        lines[4].starts_with("stored  trace ") && lines[4].ends_with(" \"words\" under TF L"),
        "{}",
        lines[4]
    );
    assert_eq!(
        lines[5],
        "stopped: output faded out, disarmed, lease released"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn tf_run_without_a_stimulus_names_the_fix_and_arms_nothing() -> R {
    let f = tf_rig("1", false).await?;
    let r = ac2(&f, &["tf", "run", "TF L", "--name", "x"]).await?;
    assert_eq!(r.code, 1, "{} {}", r.stdout, r.stderr);
    assert!(
        r.stderr.contains(
            "TF L has no stimulus: ac2 meas set \"TF L\" --stim pink --stim-level … --stim-out …"
        ),
        "{}",
        r.stderr
    );
    assert!(r.stdout.is_empty(), "{}", r.stdout);
    left_as_found(&f).await
}

#[tokio::test(flavor = "multi_thread")]
async fn tf_run_gives_up_at_its_timeout_stores_nothing_and_stops() -> R {
    // An average this deep is still filling at the timeout; the finder needs a fraction of
    // it on the fast-stepped device.
    let f = tf_rig("100000", true).await?;
    let r = tokio::time::timeout(
        Duration::from_secs(120),
        ac2(
            &f,
            &["tf", "run", "TF L", "--name", "never", "--timeout", "2s"],
        ),
    )
    .await??;
    assert_eq!(r.code, 1, "{} {}", r.stdout, r.stderr);
    assert!(r.stderr.contains("; not captured"), "{}", r.stderr);
    assert!(
        r.stdout
            .ends_with("stopped: output faded out, disarmed, lease released\n"),
        "{}",
        r.stdout
    );
    assert!(!r.stdout.contains("stored"), "{}", r.stdout);
    assert_eq!(state(&f).await?["traces"], json!([]));
    left_as_found(&f).await
}

#[tokio::test(flavor = "multi_thread")]
async fn tf_run_on_a_measurement_running_with_a_silent_reference_waits_for_the_audio() -> R {
    // Started at once and left running without its stimulus: the reference reads silent
    // until the fire, and the finder's first answers say so beside *not enough audio yet*.
    let f = tf_rig("1", true).await?;
    ok_json(&f, &["meas", "start", "TF L", "--json"]).await?;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let r = tokio::time::timeout(
        Duration::from_secs(120),
        ac2(&f, &["--json", "tf", "run", "TF L", "--name", "was silent"]),
    )
    .await??;
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    let lines = events(&r.stdout);
    assert_eq!(
        lines[2]["finding"]["outcome"]["type"], "accepted",
        "{}",
        r.stdout
    );
    Ok(())
}
