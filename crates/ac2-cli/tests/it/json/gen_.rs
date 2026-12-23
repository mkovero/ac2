//! The generator: refusals and the max level.

use serde_json::json;

use super::{R, ac2, fake, ok_json};

#[tokio::test(flavor = "multi_thread")]
async fn gen_refusals_never_touch_the_lease() -> R {
    let f = fake()?;
    // The simulated rig's max level is −10 dBFS.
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

/// `gen max-level`: shown with who set it, lowered at once, raised only with the same level
/// again, never above full scale.
#[tokio::test(flavor = "multi_thread")]
async fn gen_max_level_shows_lowers_and_raises_only_typed_twice() -> R {
    let f = fake()?;
    // The simulated rig starts at −10 dBFS.
    let v = ok_json(&f, &["gen", "max-level", "--json"]).await?;
    assert_eq!(v["max_level"].as_f64(), Some(-10.0));
    assert_eq!(v["set_by"], json!(null), "nobody set it");
    let v = ok_json(&f, &["gen", "max-level", "-40dbfs", "--json"]).await?;
    assert_eq!(
        (v["max_level"].as_f64(), v["previous"].as_f64()),
        (Some(-40.0), Some(-10.0))
    );
    let r = ac2(&f, &["gen", "max-level", "-30dbfs"]).await?;
    assert_eq!(r.code, 4, "a raise typed once is refused");
    assert!(
        r.stderr.contains(
            "raising the max level from \u{2212}40.0 dBFS to \u{2212}30.0 dBFS needs the level \
             again: --confirm -30"
        ),
        "{}",
        r.stderr
    );
    let r = ac2(&f, &["gen", "max-level", "-30dbfs", "--confirm", "-3dbfs"]).await?;
    assert_ne!(r.code, 0, "the two levels differ: refused");
    assert!(
        ac2(&f, &["gen", "max-level", "3dbfs", "--confirm", "3dbfs"])
            .await
            .is_err(),
        "above full scale is no level"
    );
    let v = ok_json(&f, &["gen", "max-level", "--json"]).await?;
    assert_eq!(v["max_level"].as_f64(), Some(-40.0), "nothing changed");
    let r = ac2(&f, &["gen", "max-level", "-30dbfs", "--confirm", "-30dbfs"]).await?;
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(
        r.stdout.contains("max level raised to \u{2212}30.0 dBFS"),
        "{}",
        r.stdout
    );
    let r = ac2(&f, &["gen", "max-level"]).await?;
    assert_eq!(r.code, 0);
    assert!(
        r.stdout
            .contains("max level \u{2212}30.0 dBFS · set by CLI on "),
        "{}",
        r.stdout
    );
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
