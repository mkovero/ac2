//! Devices and daemon status.

use serde_json::{Value, json};

use super::{R, fake, ok_json};

#[tokio::test(flavor = "multi_thread")]
async fn devices_json() -> R {
    let f = fake()?;
    let v = ok_json(&f, &["devices", "--json"]).await?;
    let dir = |ch, spare, names: serde_json::Value| {
        json!({
            "max_channels": ch,
            "rates_hz": [{ "min": 48000, "max": 48000 }],
            "buffer_frames": { "min": 256, "max": 256 },
            "default_rate_hz": 48000,
            "default_buffer_frames": 256,
            "channel_names": names,
            "spare_channels": spare,
            "system_default": true
        })
    };
    assert_eq!(
        v,
        json!([
            {
                "kind": "fake",
                "description": "Simulated rig (no audio): out 1 returns on in 1 (loop) and in 2 (room)",
                "availability": { "type": "available" },
                "devices": [{
                    "backend": "fake",
                    "host": "fake",
                    "id": "fake",
                    "name": "simulated duplex device",
                    "input": dir(4, 8, json!(["Loop return", "Room mic", "Hall mic", "Line 4"])),
                    "output": dir(2, 0, json!(["Out 1 (speaker + loop)", "Out 2"])),
                    "duplex_clock": "single_callback",
                    "index": "exact",
                    "clock_sources": [],
                    "notes": []
                }]
            }
        ])
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn status_reports_build_ids() -> R {
    let f = fake()?;
    let v = ok_json(&f, &["status", "--json"]).await?;
    // The daemon in this process is built from the same tree as the CLI.
    let id = format!(
        "ac2d {} (build {})",
        env!("CARGO_PKG_VERSION"),
        ac2_cli::BUILD_ID
    );
    assert_eq!(v["server"], id);
    assert_eq!(v["build_id"], ac2_cli::BUILD_ID);
    assert_eq!(v["client_build_id"], ac2_cli::BUILD_ID);
    assert_eq!(v["build_matches"], true);
    assert_eq!(v["proto"], ac2_proto::PROTO_VERSION);
    // Not a local daemon: "stale" is not judged.
    assert_eq!(v["stale"], Value::Null);
    assert!(
        v["daemon_incarnation"]
            .as_str()
            .is_some_and(|s| s.len() == 16 && s.chars().all(|c| c.is_ascii_hexdigit())),
        "{v}"
    );
    assert_eq!(
        v["stream"],
        json!({ "epoch": 0, "open": null, "stopped": null })
    );
    assert_eq!(
        v["autosave"],
        json!({
            "state": { "type": "off" },
            "saved_at": null,
            "log_failures": [],
            "rig_logs_held": false
        })
    );
    let s = ok_json(&f, &["stream", "status", "--json"]).await?;
    assert_eq!(
        s,
        json!({
            "epoch": 0,
            "open": null,
            "recording": null,
            "stopped": null,
        })
    );
    let s = ok_json(&f, &["session", "status", "--json"]).await?;
    assert_eq!(
        s,
        json!({
            "autosave": { "state": { "type": "off" }, "saved_at": null, "log_failures": [], "rig_logs_held": false },
            "working": { "origin": null, "dirty": false, "saved_at": null, "recover": null },
        })
    );
    assert!(
        v["client_id"]
            .as_str()
            .is_some_and(|s| s.starts_with("local-"))
    );
    let d = ok_json(&f, &["daemon", "status", "--json"]).await?;
    assert_eq!(d["build_matches"], true);
    // `-v` is for the text view: the JSON document is the same one.
    let vv = ok_json(&f, &["status", "-v", "--json"]).await?;
    let keys = |x: &Value| x.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>());
    assert_eq!(keys(&vv), keys(&v));
    assert_eq!(vv["session"], v["session"]);
    Ok(())
}

/// With a stream open, `status` carries the daemon's real-time load, named, and what
/// overload cost since the stream opened, in the document and on the page.
#[tokio::test(flavor = "multi_thread")]
async fn status_shows_the_load_and_the_overload_counts() -> R {
    let f = fake()?;
    let v = ok_json(&f, &["status", "--json"]).await?;
    assert!(v["health"]["host"].is_string(), "the daemon's host: {v}");
    assert_eq!(v["health"]["audio"], Value::Null, "no stream, no load: {v}");
    ok_json(
        &f,
        &["stream", "open", "--backend", "fake", "--in", "1", "--json"],
    )
    .await?;
    // The first figures come with the first window to end after the stream opened, and a
    // loaded test host may be slow to run it.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let v = loop {
        let v = ok_json(&f, &["status", "--json"]).await?;
        if !v["health"]["audio"]["busiest"].is_null() {
            break v;
        }
        assert!(std::time::Instant::now() < deadline, "no load named: {v}");
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    };
    let audio = &v["health"]["audio"];
    let owner = audio["busiest"]["owner"].as_str().unwrap_or_default();
    assert!(
        ["callback", "fanout", "job", "queue"].contains(&owner),
        "{audio}"
    );
    assert!(audio["busiest"]["share"].as_f64().is_some(), "{audio}");
    assert_eq!(audio["lost_blocks"], 0, "{audio}");
    // A loaded machine can drop a capture block now and then: a count, whatever it is.
    assert!(audio["dropped_blocks"].is_u64(), "{audio}");
    assert!(audio["discontinuities"].is_u64(), "{audio}");
    #[cfg(target_os = "linux")]
    assert!(v["health"]["memory"].as_u64() > Some(100_000), "{v}");
    let page = super::ac2(&f, &["status"]).await?.stdout;
    let rows: Vec<&str> = page
        .lines()
        // A loaded machine can drop a capture block now and then; the row is then marked.
        .map(|l| l.trim_start().trim_start_matches("! "))
        .filter(|l| l.starts_with("load ") || l.starts_with("lost "))
        .collect();
    assert_eq!(rows.len(), 2, "{page}");
    assert!(rows[0].contains("DSP "), "{page}");
    assert!(rows[1].contains("0 blocks lost · "), "{page}");
    assert!(
        rows[1].ends_with(" since audio opened") && rows[1].contains(" late hand-off"),
        "{page}"
    );
    Ok(())
}

/// `session export` writes a copy: the working session still belongs to the session it
/// was saved as, its unsaved changes still unsaved. One opened from a client's file
/// follows its export, as saving it is writing such a file again.
#[tokio::test(flavor = "multi_thread")]
async fn session_export_writes_a_copy() -> R {
    let f = fake()?;
    let show = json!({ "type": "name", "name": "show" });
    ok_json(&f, &["session", "save-as", "show", "--json"]).await?;
    let out = f.dir().join("out");
    std::fs::create_dir_all(&out)?;
    let out_arg = format!("{}/", out.to_string_lossy());
    let e = ok_json(&f, &["session", "export", &out_arg, "--json"]).await?;
    let file = e["path"].as_str().ok_or("path")?.to_owned();
    let status = ok_json(&f, &["session", "status", "--json"]).await?;
    assert_eq!(status["working"]["origin"], show, "{status}");
    assert_eq!(status["working"]["dirty"], false, "{status}");

    ok_json(&f, &["trace", "target", "tilt", "--json"]).await?;
    // The folder again: the next free name. The first file itself: only when told to.
    let before = std::fs::read(&file)?;
    let e = ok_json(&f, &["session", "export", &out_arg, "--json"]).await?;
    assert_eq!(e["path"], file.replace(".ac2session", " (2).ac2session"));
    assert!(
        ok_json(&f, &["session", "export", &file, "--json"])
            .await
            .is_err()
    );
    assert_eq!(std::fs::read(&file)?, before);
    ok_json(&f, &["session", "export", &file, "--force", "--json"]).await?;
    let status = ok_json(&f, &["session", "status", "--json"]).await?;
    assert_eq!(status["working"]["origin"], show, "{status}");
    assert_eq!(status["working"]["dirty"], true, "{status}");

    ok_json(&f, &["session", "load", &file, "--discard", "--json"]).await?;
    let copy = f.dir().join("copy.ac2session");
    ok_json(
        &f,
        &["session", "export", &copy.to_string_lossy(), "--json"],
    )
    .await?;
    let status = ok_json(&f, &["session", "status", "--json"]).await?;
    assert_eq!(
        status["working"]["origin"],
        json!({ "type": "client", "path": "copy.ac2session" }),
        "{status}"
    );
    assert_eq!(status["working"]["dirty"], false, "{status}");
    Ok(())
}
