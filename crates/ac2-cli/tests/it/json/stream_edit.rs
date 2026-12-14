//! `stream edit`: the open stream with spare inputs or stimulus outputs added or removed, in
//! one reopen, everything else as it was; refusals before anything is sent.

use serde_json::Value;

use ac2_audio::FakeConfig;

use super::{R, Rig, ac2, ok_json};

fn config(s: &Value) -> &Value {
    &s["open"]["config"]
}

#[tokio::test(flavor = "multi_thread")]
async fn stream_edit_changes_only_what_it_names_in_one_reopen() -> R {
    // A fake device with four outputs.
    let f = Rig::on(FakeConfig {
        outputs: 4,
        ..FakeConfig::default()
    })?;
    let r = ac2(&f, &["stream", "edit", "--add-stimulus", "2"]).await?;
    assert_ne!(r.code, 0);
    assert!(r.stderr.contains("no audio I/O open"), "{}", r.stderr);

    let open = ok_json(
        &f,
        &[
            "stream",
            "open",
            "--backend",
            "fake",
            "--in",
            "1-2",
            "--outputs",
            "4",
            "--stimulus",
            "1",
            "--json",
        ],
    )
    .await?;
    let epoch = open["epoch"].as_u64().ok_or("epoch")?;
    // One reopen over an open stream, as `stream open` makes it: the close and the open each
    // take an epoch.
    let reopened = epoch + 2;

    // Three flags, one reopen: the stimulus outputs change and nothing else.
    let edited = ok_json(
        &f,
        &[
            "stream",
            "edit",
            "--add-stimulus",
            "2",
            "--add-stimulus",
            "3",
            "--remove-stimulus",
            "1",
            "--json",
        ],
    )
    .await?;
    assert_eq!(edited["epoch"].as_u64(), Some(reopened), "{edited}");
    let mut want = config(&open).clone();
    want["stimulus_outputs"] = serde_json::json!([1, 2]);
    assert_eq!(config(&edited), &want);
    let status = ok_json(&f, &["stream", "status", "--json"]).await?;
    assert_eq!(status["epoch"].as_u64(), Some(reopened));

    // Refused, nothing sent: the epoch stays.
    for (args, says) in [
        (
            &["--add-stimulus", "5"][..],
            "output 5: the stream has 4 outputs (reopen with --outputs)",
        ),
        (
            &["--add-stimulus", "2"],
            "output 2 is a stimulus output already",
        ),
        (
            &["--remove-stimulus", "1"],
            "output 1 is not a stimulus output",
        ),
        (
            &["--remove-spare", "1"],
            "--remove-spare 1: the stream has 0 spare inputs",
        ),
        (
            &["--add-remote-in", "nowhere:1"],
            "not paired with \"nowhere\"",
        ),
        (
            &["--remove-remote-in", "nowhere:1"],
            "nowhere:1 is not a remote input of the stream",
        ),
    ] {
        let argv: Vec<&str> = ["stream", "edit"].iter().chain(args).copied().collect();
        let r = ac2(&f, &argv).await?;
        assert_ne!(r.code, 0, "{args:?}");
        assert!(r.stderr.contains(says), "{args:?}: {}", r.stderr);
    }
    let status = ok_json(&f, &["stream", "status", "--json"]).await?;
    assert_eq!(status["epoch"].as_u64(), Some(reopened), "nothing reopened");

    // Spare inputs: added after the stream's own inputs, the last ones removed.
    let r = ac2(&f, &["stream", "edit", "--add-spare", "2"]).await?;
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(
        r.stdout.starts_with(&format!(
            "audio I/O reopened (epoch {}): the open stream with\n  + spare inputs ",
            reopened + 2
        )),
        "{}",
        r.stdout
    );
    assert!(
        r.stdout.trim_end().ends_with("every average restarts"),
        "{}",
        r.stdout
    );
    let status = ok_json(&f, &["stream", "status", "--json"]).await?;
    let c = config(&status);
    assert_eq!(c["spare_inputs"].as_u64(), Some(2));
    let inputs: Vec<u64> = c["input_channels"]
        .as_array()
        .ok_or("inputs")?
        .iter()
        .filter_map(Value::as_u64)
        .collect();
    assert_eq!(inputs.len(), 4);
    assert_eq!(&inputs[..2], [0, 1], "the earlier inputs keep their places");
    assert_eq!(inputs[3], inputs[2] + 1);
    assert_eq!(c["stimulus_outputs"], serde_json::json!([1, 2]));
    let edited = ok_json(&f, &["stream", "edit", "--remove-spare", "1", "--json"]).await?;
    let c = config(&edited);
    assert_eq!(c["spare_inputs"].as_u64(), Some(1));
    assert_eq!(
        c["input_channels"],
        serde_json::json!([0, 1, inputs[2]]),
        "the last spare went"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn stream_edit_refuses_while_a_generator_plays() -> R {
    let f = Rig::on(FakeConfig {
        outputs: 4,
        ..FakeConfig::default()
    })?;
    let open = ok_json(
        &f,
        &[
            "stream",
            "open",
            "--backend",
            "fake",
            "--in",
            "1-2",
            "--outputs",
            "4",
            "--stimulus",
            "1",
            "--json",
        ],
    )
    .await?;
    for (name, out) in [("main", "1"), ("sub", "2")] {
        ok_json(
            &f,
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
    }
    let r = ac2(&f, &["gen", "arm", "main"]).await?;
    assert_eq!(r.code, 0, "{}", r.stderr);
    let r = ac2(&f, &["gen", "fire", "sub", "--detach"]).await?;
    assert_eq!(r.code, 0, "{}", r.stderr);
    let playing = || async {
        let dump = ok_json(&f, &["state", "dump"]).await?;
        R::Ok(
            dump["state"]["generator"]["generators"]
                .as_array()
                .map_or(0, Vec::len),
        )
    };
    assert_eq!(playing().await?, 2);

    // Refused: nothing reopened, the generators still play.
    let r = ac2(&f, &["stream", "edit", "--add-stimulus", "2"]).await?;
    assert_ne!(r.code, 0);
    assert!(
        r.stderr.contains(
            "main, sub are armed or playing: stop them first (ac2 gen stop); stream edit \
             reopens audio I/O, which stops every generator"
        ),
        "{}",
        r.stderr
    );
    let status = ok_json(&f, &["stream", "status", "--json"]).await?;
    assert_eq!(status["epoch"], open["epoch"], "nothing reopened");
    assert_eq!(config(&status), config(&open));
    assert_eq!(playing().await?, 2);

    // Once they are stopped, the same edit reopens.
    let r = ac2(&f, &["gen", "stop"]).await?;
    assert_eq!(r.code, 0, "{}", r.stderr);
    let edited = ok_json(&f, &["stream", "edit", "--add-stimulus", "2", "--json"]).await?;
    assert_eq!(
        config(&edited)["stimulus_outputs"],
        serde_json::json!([0, 1])
    );
    Ok(())
}
