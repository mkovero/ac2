//! `ac2 session load` over an open stream says what the load did to its output sources:
//! each one a loaded measurement reads is added, or said not captured and why.
#![allow(clippy::unwrap_used)]

use ac2_proto::Command;
use ac2_proto::model::OUT_BASE;

use super::common::{client, fake_backend, rig_on, run_plain, stream};

#[tokio::test(flavor = "multi_thread")]
async fn a_load_says_which_output_sources_it_added_and_which_it_could_not() {
    let dir = tempfile::tempdir().unwrap();
    let (_h, ep) = rig_on(fake_backend(), |cfg| {
        cfg.session_dir = Some(dir.path().join("sessions"));
    });
    let c = client(&ep, "session-load-test").await;
    c.call(Command::StreamOpen {
        config: stream(vec![0, 1, OUT_BASE, OUT_BASE + 1]),
    })
    .await
    .unwrap();
    for (name, reference, meas) in [("a", "out1", "1"), ("b", "out2", "2")] {
        let (code, text) = run_plain(
            &ep,
            &[
                "meas", "new", "tf", "--name", name, "--ref", reference, "--meas", meas,
            ],
        )
        .await;
        assert_eq!(code, 0, "{text}");
    }
    let (code, text) = run_plain(&ep, &["session", "save-as", "sources"]).await;
    assert_eq!(code, 0, "{text}");

    // Reopened with one output: out 1 is added again, out 2 is not an output of it.
    let mut one = stream(vec![0, 1]);
    one.output_channels = 1;
    c.call(Command::StreamOpen { config: one }).await.unwrap();
    let (code, text) = run_plain(&ep, &["session", "load", "sources", "--discard"]).await;
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("added out 1 as a source"), "{text}");
    assert!(
        text.contains("out 2 not captured: not an output of the stream"),
        "{text}"
    );
}
