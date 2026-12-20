//! `stream edit`: the open stream with any of its settings changed, in one reopen,
//! everything else as it was; refusals as `stream open` refuses, before anything is sent.

use clap::Parser;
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
            "output 5: the stream has 4 outputs (--outputs)",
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

/// Pairs the daemon with a rig that never answers: its input opens as a remote input
/// whether or not it is reachable.
async fn pair_ketunkolo(f: &Rig) -> R {
    let c = super::super::common::client(&f.ep, "pair").await;
    let me = c.welcome().rig_id.0;
    c.call(ac2_proto::Command::RigPair {
        peer: ac2_proto::model::RigPeer {
            rig: ac2_proto::units::RigId(me ^ 1),
            name: "ketunkolo".into(),
            ctrl: "tcp://127.0.0.1:10".into(),
            key: ac2_zmq::KeyPair::generate()?.public.to_z85(),
            shared_clock: false,
        },
    })
    .await?;
    Ok(())
}

async fn epoch(f: &Rig) -> R<Value> {
    Ok(ok_json(f, &["stream", "status", "--json"]).await?["epoch"].clone())
}

#[tokio::test(flavor = "multi_thread")]
async fn stream_edit_changes_any_setting_of_the_open_stream() -> R {
    let f = Rig::on(FakeConfig {
        outputs: 8,
        ..FakeConfig::default()
    })?;
    pair_ketunkolo(&f).await?;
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
            "2",
            "--spare-inputs",
            "1",
            "--remote-in",
            "ketunkolo:3",
            "--stimulus",
            "1",
            "--json",
        ],
    )
    .await?;

    // Outputs 2 → 6: inputs, spares, remote inputs and stimulus kept, one reopen.
    let edited = ok_json(&f, &["stream", "edit", "--outputs", "6", "--json"]).await?;
    assert_eq!(
        edited["epoch"].as_u64(),
        open["epoch"].as_u64().map(|e| e + 2)
    );
    let mut want = config(&open).clone();
    want["output_channels"] = serde_json::json!(6);
    assert_eq!(config(&edited), &want);

    // `--in` changed: the spare input follows the physical ones, the remote input stays last.
    let edited = ok_json(&f, &["stream", "edit", "--in", "1-3", "--json"]).await?;
    let c = config(&edited);
    let inputs = c["input_channels"].as_array().ok_or("inputs")?;
    assert_eq!(inputs.len(), 5, "{c}");
    assert_eq!(&inputs[..3], &[0, 1, 2]);
    assert_eq!(
        inputs[3],
        config(&open)["input_channels"][2],
        "the spare input"
    );
    assert_eq!(
        inputs[4],
        config(&open)["input_channels"][3],
        "the remote input"
    );
    let mut rest = c.clone();
    rest["input_channels"] = want["input_channels"].clone();
    assert_eq!(rest, want, "only the inputs changed");

    // Inconsistent edits are refused as `stream open` refuses them; nothing reopens.
    let before = ok_json(&f, &["stream", "status", "--json"]).await?;
    for (edit, open_args) in [
        (
            &["--stimulus", "1,7"][..],
            &["--outputs", "6", "--stimulus", "1,7"][..],
        ),
        (
            &["--loopback-out", "2", "--loopback-in", "4"],
            &[
                "--outputs",
                "6",
                "--loopback-out",
                "2",
                "--loopback-in",
                "4",
            ],
        ),
    ] {
        let argv: Vec<&str> = ["stream", "edit"].iter().chain(edit).copied().collect();
        let refused = ac2(&f, &argv).await?;
        assert_ne!(refused.code, 0, "{edit:?}");
        let argv: Vec<&str> = ["stream", "open", "--backend", "fake", "--in", "1-3"]
            .iter()
            .chain(open_args)
            .copied()
            .collect();
        let by_open = ac2(&f, &argv).await?;
        assert_ne!(by_open.code, 0, "{open_args:?}");
        assert!(!refused.stderr.trim().is_empty());
        assert_eq!(refused.stderr, by_open.stderr, "{edit:?}");
    }
    let after = ok_json(&f, &["stream", "status", "--json"]).await?;
    assert_eq!(after["epoch"], before["epoch"], "nothing reopened");
    assert_eq!(config(&after), config(&before));

    // An absolute form with its add/remove form is refused by the parser.
    for args in [
        &["--spare-inputs", "2", "--add-spare", "1"][..],
        &["--stimulus", "1", "--remove-stimulus", "1"],
        &[
            "--remote-in",
            "ketunkolo:3",
            "--add-remote-in",
            "ketunkolo:4",
        ],
        &["--no-loopback", "--loopback-out", "1", "--loopback-in", "1"],
    ] {
        let argv = ["ac2", "stream", "edit"].iter().chain(args);
        let e = ac2_cli::Cli::try_parse_from(argv)
            .map(|_| ())
            .expect_err("refused");
        assert!(
            e.to_string().contains("cannot be used with"),
            "{args:?}: {e}"
        );
    }

    // An edit to what the stream has already reopens nothing.
    let was = epoch(&f).await?;
    let r = ac2(&f, &["stream", "edit", "--outputs", "6", "--in", "1-3"]).await?;
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(r.stdout.contains("nothing reopened"), "{}", r.stdout);
    assert_eq!(epoch(&f).await?, was);
    Ok(())
}

/// `--out-source` opens outputs as sources, captured as inputs from `OUT_BASE`; an edit adds
/// and removes them, the other inputs keeping their places.
#[tokio::test(flavor = "multi_thread")]
async fn out_sources_open_and_edit() -> R {
    use ac2_proto::model::OUT_BASE;
    let f = Rig::on(FakeConfig {
        outputs: 4,
        ..FakeConfig::default()
    })?;
    let inputs = |s: &Value| s["open"]["config"]["input_channels"].clone();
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
            "--out-source",
            "2",
            "--json",
        ],
    )
    .await?;
    assert_eq!(inputs(&open), serde_json::json!([0, 1, OUT_BASE + 1]));
    let r = ac2(
        &f,
        &[
            "stream",
            "edit",
            "--add-out-source",
            "4",
            "--remove-out-source",
            "2",
        ],
    )
    .await?;
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(
        r.stdout.contains("- output sources out 2") && r.stdout.contains("+ output sources out 4"),
        "{}",
        r.stdout
    );
    let status = ok_json(&f, &["stream", "status", "--json"]).await?;
    assert_eq!(inputs(&status), serde_json::json!([0, 1, OUT_BASE + 3]));
    for (args, says) in [
        (
            &["--remove-out-source", "2"][..],
            "out 2 is not an output source",
        ),
        (
            &["--add-out-source", "4"],
            "out 4 is an output source already",
        ),
        (
            &["--out-source", "5"],
            "out 5 is not an output of the stream",
        ),
    ] {
        let argv: Vec<&str> = ["stream", "edit"].iter().chain(args).copied().collect();
        let r = ac2(&f, &argv).await?;
        assert_ne!(r.code, 0, "{args:?}");
        assert!(r.stderr.contains(says), "{args:?}: {}", r.stderr);
    }
    Ok(())
}

/// `--ref out2` names the output opened as a source: the transfer is referenced to its
/// stream channel, and the measurement's line names it by its output.
#[tokio::test(flavor = "multi_thread")]
async fn a_transfer_takes_an_output_source_as_its_reference() -> R {
    use ac2_proto::model::OUT_BASE;
    let f = Rig::on(FakeConfig {
        outputs: 2,
        ..FakeConfig::default()
    })?;
    ok_json(
        &f,
        &[
            "stream",
            "open",
            "--backend",
            "fake",
            "--in",
            "1-2",
            "--outputs",
            "2",
            "--out-source",
            "2",
            "--json",
        ],
    )
    .await?;
    let m = ok_json(
        &f,
        &[
            "meas", "new", "tf", "--name", "rack", "--ref", "out2", "--meas", "2", "--json",
        ],
    )
    .await?;
    let tf = &m["config"]["kind"]["config"];
    assert_eq!(
        tf["reference_input"],
        serde_json::json!(OUT_BASE + 1),
        "{m}"
    );
    let r = ac2(&f, &["meas", "list"]).await?;
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(r.stdout.contains("out 2"), "{}", r.stdout);
    Ok(())
}
