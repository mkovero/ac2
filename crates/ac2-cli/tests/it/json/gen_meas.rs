//! A measurement's generator by name: `gen arm | fire | stop | list` against the daemon on
//! its simulated rig (no audio leaves the process).

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{R, Rig, ac2, fake, ok_json};

/// A rig with audio I/O open and spectrum measurements `main` (pink on output 1) and `sub`
/// (pink on output 2), both at −30 dBFS.
async fn two() -> R<Rig> {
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
    for (name, out) in [("main", "1"), ("sub", "2")] {
        live(&f, name, out).await?;
    }
    Ok(f)
}

async fn live(f: &Rig, name: &str, out: &str) -> R {
    ok_json(
        f,
        &[
            "meas",
            "new",
            "spectrum",
            "--input",
            "1",
            "--name",
            name,
            "--stim",
            "pink",
            "--stim-level",
            "-30dbfs",
            "--stim-out",
            out,
            "--json",
        ],
    )
    .await?;
    Ok(())
}

async fn generator(f: &Rig) -> R<Value> {
    let dump = ok_json(f, &["state", "dump"]).await?;
    Ok(dump["state"]["generator"].clone())
}

/// The generator of measurement `name` as the state lists it.
async fn gen_of(f: &Rig, name: &str) -> R<Option<Value>> {
    let dump = ok_json(f, &["state", "dump"]).await?;
    let st = &dump["state"];
    let id = st["measurements"]
        .as_array()
        .and_then(|ms| ms.iter().find(|m| m["config"]["name"] == name))
        .map(|m| m["id"].clone())
        .ok_or("no such measurement")?;
    Ok(st["generator"]["generators"]
        .as_array()
        .and_then(|gs| {
            gs.iter()
                .find(|g| g["key"]["type"] == "meas" && g["key"]["meas"] == id)
        })
        .cloned())
}

async fn firing(f: &Rig, name: &str) -> R<bool> {
    Ok(gen_of(f, name).await?.is_some_and(|g| g["firing"] == true))
}

async fn wait_firing(f: &Rig, name: &str) -> R {
    let end = Instant::now() + Duration::from_secs(20);
    while !firing(f, name).await? {
        if Instant::now() > end {
            return Err(format!("{name} never fired").into());
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    Ok(())
}

fn check(r: &super::Run) -> R {
    if r.code != 0 {
        return Err(format!("exited {}: {} {}", r.code, r.stdout, r.stderr).into());
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn arm_returns_and_the_generator_stays_armed() -> R {
    let f = two().await?;
    let r = ac2(&f, &["gen", "arm", "main"]).await?;
    check(&r)?;
    assert!(
        r.stdout
            .contains("ARMED  main: pink noise at \u{2212}30.0 dBFS on 1 · ")
            && r.stdout.contains("· armed")
            && r.stdout.contains("ac2 gen fire main"),
        "{}",
        r.stdout
    );
    let g = gen_of(&f, "main").await?.ok_or("not armed")?;
    assert_eq!(
        (g["armed"].clone(), g["firing"].clone()),
        (json!(true), json!(false))
    );
    assert_eq!(
        generator(&f).await?["leases"],
        json!([]),
        "no lease outlives the command"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn fire_holds_refreshes_and_ends_when_stopped_from_another_client() -> R {
    let f = two().await?;
    let held = ac2(&f, &["gen", "fire", "main", "--until-stopped"]);
    let stop = async {
        wait_firing(&f, "main").await?;
        // Held: its lease is there while it plays.
        assert_eq!(
            generator(&f).await?["leases"].as_array().map(Vec::len),
            Some(1)
        );
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(firing(&f, "main").await?, "nothing but the stop ends it");
        ok_json(&f, &["gen", "stop", "main", "--json"]).await
    };
    let (held, stopped) =
        tokio::time::timeout(Duration::from_secs(30), async { tokio::join!(held, stop) })
            .await
            .map_err(|_| "the held generator never ended")?;
    assert_eq!(stopped?["generators"], json!(["main"]));
    let held = held?;
    check(&held)?;
    assert!(
        held.stdout.contains("FIRING main: pink noise")
            && held.stdout.contains("stopped (stopped by `gen stop`)"),
        "{}",
        held.stdout
    );
    let g = generator(&f).await?;
    assert_eq!(
        (g["leases"].clone(), g["generators"].clone()),
        (json!([]), json!([]))
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn fire_for_stops_its_own_generator_only() -> R {
    let f = two().await?;
    check(&ac2(&f, &["gen", "fire", "sub", "--detach"]).await?)?;
    let t0 = Instant::now();
    let r = ac2(&f, &["gen", "fire", "main", "--for", "300ms"]).await?;
    check(&r)?;
    assert!(t0.elapsed() >= Duration::from_millis(300));
    assert!(r.stdout.contains("stopped (time up)"), "{}", r.stdout);
    assert!(
        gen_of(&f, "main").await?.is_none(),
        "its own stopped and disarmed"
    );
    assert!(firing(&f, "sub").await?, "the other plays on");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn two_measurements_fire_on_distinct_outputs_and_list_shows_both() -> R {
    let f = two().await?;
    let r = ac2(&f, &["gen", "fire", "main", "--detach"]).await?;
    check(&r)?;
    assert!(
        r.stdout.contains("detached until stopped") && r.stdout.contains("ac2 gen stop main"),
        "{}",
        r.stdout
    );
    check(&ac2(&f, &["gen", "fire", "sub", "--detach", "--for", "10min"]).await?)?;
    let r = ac2(&f, &["gen", "list"]).await?;
    check(&r)?;
    let lines: Vec<&str> = r.stdout.lines().collect();
    assert_eq!(lines.len(), 2, "{}", r.stdout);
    assert!(
        lines[0].starts_with("main: pink noise at \u{2212}30.0 dBFS on 1 · ")
            && lines[0].ends_with("· firing, detached until stopped"),
        "{}",
        r.stdout
    );
    assert!(
        lines[1].starts_with("sub: pink noise at \u{2212}30.0 dBFS on 2 · ")
            && lines[1].contains("· firing, detached, ")
            && lines[1].ends_with(" left"),
        "{}",
        r.stdout
    );
    let v = ok_json(&f, &["gen", "list", "--json"]).await?;
    let gens = v["generators"].as_array().ok_or("no generators")?;
    assert_eq!(gens.len(), 2, "{v}");
    let outs: Vec<Value> = gens
        .iter()
        .map(|g| g["outputs"][0]["output"].clone())
        .collect();
    assert_eq!(outs, [json!(0), json!(1)]);
    assert!(gens[0]["detached"]["until"].is_null() && gens[1]["detached"]["until"].is_string());
    assert_eq!(v["leases"], json!([]));
    assert_eq!(v["detecting"], false);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_named_stops_only_those() -> R {
    let f = two().await?;
    for m in ["main", "sub"] {
        check(&ac2(&f, &["gen", "arm", m]).await?)?;
    }
    let r = ac2(&f, &["gen", "stop", "main"]).await?;
    check(&r)?;
    assert!(
        r.stdout.contains("stopped: main faded out and disarmed"),
        "{}",
        r.stdout
    );
    assert!(gen_of(&f, "main").await?.is_none());
    assert!(gen_of(&f, "sub").await?.is_some_and(|g| g["armed"] == true));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_without_names_stops_all() -> R {
    let f = two().await?;
    check(&ac2(&f, &["gen", "arm", "main"]).await?)?;
    check(&ac2(&f, &["gen", "fire", "sub", "--detach"]).await?)?;
    let r = ac2(&f, &["gen", "stop"]).await?;
    check(&r)?;
    assert!(
        r.stdout
            .contains("stopped: main, sub faded out and disarmed"),
        "{}",
        r.stdout
    );
    assert_eq!(generator(&f).await?["generators"], json!([]));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_of_nothing_says_so() -> R {
    let f = two().await?;
    let r = ac2(&f, &["gen", "stop", "main"]).await?;
    check(&r)?;
    assert!(
        r.stdout.contains("nothing armed: nothing stopped") && r.stdout.contains("main: not armed"),
        "{}",
        r.stdout
    );
    let v = ok_json(&f, &["gen", "stop", "main", "sub", "--json"]).await?;
    assert_eq!(v["not_armed"], json!(["main", "sub"]));
    let r = ac2(&f, &["gen", "list"]).await?;
    assert_eq!(r.stdout.trim(), "nothing armed");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn arm_on_an_owned_output_names_output_and_owner() -> R {
    let f = two().await?;
    live(&f, "other", "1").await?;
    check(&ac2(&f, &["gen", "arm", "main"]).await?)?;
    let r = ac2(&f, &["gen", "arm", "other"]).await?;
    assert_eq!(r.code, 4, "{} {}", r.stdout, r.stderr);
    assert!(
        r.stderr.contains("output 1 · ") && r.stderr.contains(" is main's: stop it there first"),
        "{}",
        r.stderr
    );
    // An ad-hoc generator's output is said as one.
    check(&ac2(&f, &["gen", "stop"]).await?)?;
    let (_c, _lease) = f
        .tone(ac2_proto::model::Signal::Pink, -40.0, vec![0])
        .await?;
    let r = ac2(&f, &["gen", "fire", "other", "--detach"]).await?;
    assert_eq!(r.code, 4, "{} {}", r.stdout, r.stderr);
    assert!(
        r.stderr.contains("is an ad-hoc generator's"),
        "{}",
        r.stderr
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn fire_on_a_sweep_measurement_names_sweep_run() -> R {
    let f = two().await?;
    ok_json(
        &f,
        &[
            "meas", "new", "sweep", "--name", "sw", "--ref", "1", "--meas", "2", "--out", "1",
            "--level", "-40dbfs", "--json",
        ],
    )
    .await?;
    for args in [&["gen", "fire", "sw"][..], &["gen", "run", "sw"][..]] {
        let r = ac2(&f, args).await?;
        assert_eq!(r.code, 1, "{} {}", r.stdout, r.stderr);
        assert!(r.stderr.contains("`ac2 sweep run sw`"), "{}", r.stderr);
    }
    assert_eq!(
        generator(&f).await?["generators"],
        json!([]),
        "nothing armed"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_adhoc_sine_still_plays_and_its_quit_leaves_others_playing() -> R {
    let f = two().await?;
    check(&ac2(&f, &["gen", "fire", "main", "--detach"]).await?)?;
    let r = ac2(
        &f,
        &[
            "gen", "sine", "--freq", "1khz", "--out", "2", "--level", "-30dbfs", "--for", "300ms",
        ],
    )
    .await?;
    check(&r)?;
    assert!(r.stdout.contains("FIRING sine 1000 Hz"), "{}", r.stdout);
    assert!(r.stdout.contains("stopped (time up)"), "{}", r.stdout);
    assert!(
        firing(&f, "main").await?,
        "the measurement's generator plays on"
    );
    assert_eq!(generator(&f).await?["leases"], json!([]));
    Ok(())
}
