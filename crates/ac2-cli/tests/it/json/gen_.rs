//! The generator: refusals and the output ceiling.

use serde_json::json;

use super::{R, ac2, fake, ok_json};

#[tokio::test(flavor = "multi_thread")]
async fn gen_refusals_never_touch_the_lease() -> R {
    let f = fake()?;
    // The daemon's ceiling is −10 dBFS.
    let r = ac2(
        &f,
        &["gen", "pink", "--out", "1", "--level", "-3dbfs", "--json"],
    )
    .await?;
    assert_eq!(r.code, 4);
    assert_eq!(r.json()?["error"]["code"], "refused");
    // No stream open.
    let r = ac2(
        &f,
        &["gen", "pink", "--out", "1", "--level", "-30dbfs", "--json"],
    )
    .await?;
    assert_eq!(r.code, 1);
    assert_eq!(r.json()?["error"]["code"], "usage");
    // Band limits on a sine.
    let r = ac2(
        &f,
        &[
            "gen", "sine", "--freq", "1khz", "--hp", "30hz", "--out", "1", "--level", "-30dbfs",
        ],
    )
    .await?;
    assert_eq!(r.code, 1);
    // Nobody took the generator.
    let dump = ok_json(&f, &["state", "dump"]).await?;
    assert_eq!(dump["state"]["generator"]["leases"], json!([]), "{dump}");
    assert_eq!(dump["state"]["generator"]["generators"], json!([]));

    let v = ok_json(&f, &["gen", "stop", "--json"]).await?;
    assert_eq!(v["stopped"], true);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn gen_ceiling_shows_lowers_and_raises_only_with_yes() -> R {
    let f = fake()?;
    // The daemon's ceiling and bound are −10 dBFS.
    let v = ok_json(&f, &["gen", "ceiling", "--json"]).await?;
    assert_eq!(
        (v["ceiling"].as_f64(), v["bound"].as_f64()),
        (Some(-10.0), Some(-10.0))
    );
    let v = ok_json(&f, &["gen", "ceiling", "-40dbfs", "--json"]).await?;
    assert_eq!(
        (v["ceiling"].as_f64(), v["previous"].as_f64()),
        (Some(-40.0), Some(-10.0))
    );
    let r = ac2(&f, &["gen", "ceiling", "-30dbfs"]).await?;
    assert_eq!(
        r.code, 4,
        "a raise without --yes is refused before anything is sent"
    );
    let v = ok_json(&f, &["gen", "ceiling", "--json"]).await?;
    assert_eq!(v["ceiling"].as_f64(), Some(-40.0), "nothing was sent");
    let v = ok_json(&f, &["gen", "ceiling", "-30dbfs", "--yes", "--json"]).await?;
    assert_eq!(v["ceiling"].as_f64(), Some(-30.0));
    // Above the bound: the daemon refuses it whatever the confirmation.
    let r = ac2(&f, &["gen", "ceiling", "-3dbfs", "--yes", "--json"]).await?;
    assert_ne!(r.code, 0);
    let r = ac2(&f, &["gen", "ceiling"]).await?;
    assert_eq!(r.code, 0);
    assert!(
        r.stdout.contains(
            "system max level \u{2212}30.0 dBFS · below the rig's bound \u{2212}10.0 dBFS"
        ) && r.stdout.contains("(raised by "),
        "{}",
        r.stdout
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn gen_bound_needs_the_value_twice_and_says_until_when() -> R {
    let f = fake()?;
    // The daemon's ceiling and bound are −10 dBFS.
    let r = ac2(&f, &["gen", "bound"]).await?;
    assert_eq!(r.code, 0);
    assert!(
        r.stdout
            .contains("system max level \u{2212}10.0 dBFS · the rig's bound (ac2d --max-level)"),
        "{}",
        r.stdout
    );
    let r = ac2(&f, &["gen", "bound", "-3dbfs"]).await;
    assert!(
        !matches!(r, Ok(ref o) if o.code == 0),
        "no confirmation: a usage error"
    );
    let r = ac2(&f, &["gen", "bound", "-3dbfs", "--confirm", "-30dbfs"]).await?;
    assert_ne!(r.code, 0, "the two values differ: refused");
    let v = ok_json(&f, &["gen", "bound", "--json"]).await?;
    assert_eq!(v["bound"].as_f64(), Some(-10.0), "nothing changed");
    let v = ok_json(
        &f,
        &["gen", "bound", "-3dbfs", "--confirm", "-3dbfs", "--json"],
    )
    .await?;
    assert_eq!(
        (
            v["ceiling"].as_f64(),
            v["bound"].as_f64(),
            v["bound_at_start"].as_f64(),
            v["previous_bound"].as_f64()
        ),
        (Some(-10.0), Some(-3.0), Some(-10.0), Some(-10.0))
    );
    let reopen = "audio I/O reopened with the new bound (epoch ";
    assert!(!format!("{v}").contains(reopen), "not in JSON");
    let r = ac2(&f, &["gen", "bound", "-2dbfs", "--confirm", "-2dbfs"]).await?;
    assert_eq!(r.code, 0);
    assert!(
        !r.stdout.contains(reopen),
        "no stream to reopen: {}",
        r.stdout
    );
    let open = ok_json(
        &f,
        &["stream", "open", "--backend", "fake", "--in", "1", "--json"],
    )
    .await?;
    let r = ac2(&f, &["gen", "bound", "-1dbfs", "--confirm", "-1dbfs"]).await?;
    assert_eq!(r.code, 0);
    assert!(r.stdout.contains(reopen), "a raise says so: {}", r.stdout);
    let now = ok_json(&f, &["stream", "status", "--json"]).await?;
    assert_eq!(
        now["epoch"].as_u64(),
        open["epoch"].as_u64().map(|e| e + 1),
        "reopened once: {now}"
    );
    let r = ac2(&f, &["gen", "bound", "-3dbfs", "--confirm", "-3dbfs"]).await?;
    assert_eq!(r.code, 0);
    assert!(
        !r.stdout.contains(reopen),
        "a lowering does not: {}",
        r.stdout
    );
    ok_json(&f, &["gen", "ceiling", "-3dbfs", "--yes", "--json"]).await?;
    for cmd in [["gen", "bound"], ["gen", "ceiling"]] {
        let r = ac2(&f, &cmd).await?;
        assert_eq!(r.code, 0);
        assert!(!r.stdout.contains(reopen), "{}", r.stdout);
        assert!(
            r.stdout.contains(
                "system max level \u{2212}3.0 dBFS · the rig's bound, changed from \
                 \u{2212}10.0 dBFS until ac2d restarts"
            ),
            "{}",
            r.stdout
        );
    }
    Ok(())
}

/// A held generator stopped by `gen stop` from another client says so, releases its lease
/// and ends as on any other stop; the next generator then gets the lease.
#[tokio::test(flavor = "multi_thread")]
async fn gen_until_stopped_ends_on_gen_stop_from_another_client() -> R {
    let f = fake()?;
    ok_json(
        &f,
        &["stream", "open", "--backend", "fake", "--in", "1", "--json"],
    )
    .await?;
    let watcher = f.client().await?;
    let held = ac2(
        &f,
        &[
            "gen",
            "pink",
            "--out",
            "1",
            "--level",
            "-40dbfs",
            "--until-stopped",
        ],
    );
    let stop = async {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !watcher
            .view()
            .state
            .as_ref()
            .is_some_and(|s| s.generator.firing())
        {
            assert!(std::time::Instant::now() < end, "never fired");
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        ok_json(&f, &["gen", "stop", "--json"]).await
    };
    let (held, stopped) = tokio::time::timeout(std::time::Duration::from_secs(20), async {
        tokio::join!(held, stop)
    })
    .await
    .map_err(|_| "the held generator never ended")?;
    assert_eq!(stopped?["stopped"], true);
    let held = held?;
    assert_eq!(held.code, 0, "{} {}", held.stdout, held.stderr);
    assert!(
        held.stdout.contains(
            "stopped (stopped by `gen stop`): output faded out, disarmed, lease released"
        ),
        "{}",
        held.stdout
    );
    let dump = ok_json(&f, &["state", "dump"]).await?;
    assert_eq!(dump["state"]["generator"]["leases"], json!([]), "{dump}");
    Ok(())
}
