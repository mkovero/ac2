//! `sweep run --now` and `dynamics run --now`: the run plays right after arming, with no
//! key read (stdin is never touched), and the command returns with the result; a stop from
//! another client ends it with nothing stored and its lease released. Against the daemon on
//! its simulated rig (no audio leaves the process).

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{R, Rig, ac2, fake, ok_json};

/// The simulated rig with audio I/O open on inputs 1 and 2.
async fn opened() -> R<Rig> {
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
    Ok(f)
}

/// Sweep measurement `sw`: out 1, in 2 re in 1, −40 dBFS, `duration` long.
async fn sweep(f: &Rig, duration: &str) -> R {
    ok_json(
        f,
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
            "--duration",
            duration,
            "--json",
        ],
    )
    .await?;
    Ok(())
}

fn events(stdout: &str) -> Vec<Value> {
    stdout
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

async fn generator(f: &Rig) -> R<Value> {
    let dump = ok_json(f, &["state", "dump"]).await?;
    Ok(dump["state"]["generator"].clone())
}

#[tokio::test(flavor = "multi_thread")]
async fn sweep_run_now_plays_without_a_key_and_prints_the_result() -> R {
    let f = opened().await?;
    sweep(&f, "1s").await?;
    let r = tokio::time::timeout(
        Duration::from_secs(60),
        ac2(
            &f,
            &["--json", "sweep", "run", "sw", "--now", "--name", "now"],
        ),
    )
    .await??;
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    let lines = events(&r.stdout);
    let names: Vec<&str> = lines.iter().filter_map(|v| v["event"].as_str()).collect();
    assert_eq!(names.first(), Some(&"armed"), "{names:?}");
    assert!(
        names.contains(&"playing") && names.contains(&"analysing"),
        "{names:?}"
    );
    let done = lines.last().ok_or("no output")?;
    assert_eq!(done["event"], "done", "{lines:?}");
    assert_eq!(done["name"], "now");
    let g = generator(&f).await?;
    assert_eq!(
        (g["leases"].clone(), g["generators"].clone()),
        (json!([]), json!([]))
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn sweep_run_now_says_what_stops_it() -> R {
    let f = opened().await?;
    sweep(&f, "1s").await?;
    let r = tokio::time::timeout(
        Duration::from_secs(60),
        ac2(&f, &["sweep", "run", "sw", "--now"]),
    )
    .await??;
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    assert!(r.stdout.starts_with("ARMED  sw · "), "{}", r.stdout);
    assert!(!r.stdout.contains("Enter"), "{}", r.stdout);
    assert!(
        r.stdout.contains("· Ctrl-C or `ac2 gen stop` stops"),
        "{}",
        r.stdout
    );
    assert!(r.stdout.contains("ANALYSING"), "{}", r.stdout);
    Ok(())
}

/// Without `--now` the run waits for Enter; stdin of a test is not a terminal and ends at
/// once, which cancels before anything plays.
#[tokio::test(flavor = "multi_thread")]
async fn sweep_run_without_now_plays_nothing_on_end_of_input() -> R {
    let f = opened().await?;
    sweep(&f, "1s").await?;
    let r = ac2(&f, &["sweep", "run", "sw"]).await?;
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    assert!(
        r.stdout.contains("cancelled: nothing played"),
        "{}",
        r.stdout
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn gen_stop_from_another_client_ends_a_now_run() -> R {
    let f = opened().await?;
    sweep(&f, "20s").await?;
    let run = ac2(&f, &["sweep", "run", "sw", "--now"]);
    let stop = async {
        let end = Instant::now() + Duration::from_secs(30);
        loop {
            let g = generator(&f).await?;
            let firing = g["generators"]
                .as_array()
                .is_some_and(|gs| gs.iter().any(|g| g["firing"] == true));
            if firing {
                break;
            }
            if Instant::now() > end {
                return Err::<Instant, Box<dyn std::error::Error>>("never fired".into());
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        ok_json(&f, &["gen", "stop", "--json"]).await?;
        Ok(Instant::now())
    };
    let (run, stopped) =
        tokio::time::timeout(Duration::from_secs(60), async { tokio::join!(run, stop) })
            .await
            .map_err(|_| "the run never ended")?;
    let stopped = stopped?;
    let run = run?;
    let took = stopped.elapsed();
    assert_ne!(run.code, 0, "{} {}", run.stdout, run.stderr);
    assert!(
        took < Duration::from_secs(1),
        "ended {took:?} after the stop"
    );
    assert!(run.stdout.contains("FAILED"), "{}", run.stdout);
    let g = generator(&f).await?;
    assert_eq!(
        (g["leases"].clone(), g["generators"].clone()),
        (json!([]), json!([]))
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn slow_dynamics_run_now_prints_the_table_and_returns() -> R {
    let f = opened().await?;
    ok_json(
        &f,
        &[
            "meas",
            "new",
            "dynamics",
            "--name",
            "VCA",
            "--ref",
            "1",
            "--meas",
            "2",
            "--out",
            "1",
            "--carrier",
            "1khz",
            "--pilot",
            "-33dbfs",
            "--bursts",
            "-20dbfs",
            "--durations",
            "10ms,100ms",
            "--rest-max",
            "2s",
            "--json",
        ],
    )
    .await?;
    let r = tokio::time::timeout(
        Duration::from_secs(120),
        ac2(&f, &["dynamics", "run", "VCA", "--now"]),
    )
    .await??;
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    assert!(r.stdout.starts_with("ARMED  VCA · 2 steps"), "{}", r.stdout);
    assert!(!r.stdout.contains("Enter"), "{}", r.stdout);
    assert!(
        r.stdout.contains("· Ctrl-C or `ac2 gen stop` stops"),
        "{}",
        r.stdout
    );
    let g = generator(&f).await?;
    assert_eq!(g["leases"], json!([]));
    Ok(())
}
