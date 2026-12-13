//! Another rig's input named on the command line against a real daemon on the simulated
//! rig: `ketunkolo:11` or `ketunkolo in 11` resolves to its stream channel, the output names
//! it back in the same words, and a reopen keeps the slot a measurement names it by.
#![allow(clippy::unwrap_used)]

use ac2_client::Endpoints;
use ac2_proto::Command;
use ac2_proto::model::{REMOTE_BASE, RigPeer};
use ac2_proto::units::RigId;
use clap::Parser;
use serde_json::Value;

use super::common::{self, client, rig};

async fn ok(ep: &Endpoints, args: &[&str]) -> Value {
    let r = common::ac2(ep, true, args).await;
    assert_eq!(r.code, 0, "{args:?}: {} {}", r.stdout, r.stderr);
    r.json(args)
}

async fn text(ep: &Endpoints, args: &[&str]) -> String {
    let (code, t) = common::run_plain(ep, args).await;
    assert_eq!(code, 0, "{args:?}: {t}");
    t
}

async fn refused(ep: &Endpoints, args: &[&str]) -> String {
    let (code, t) = common::run_plain(ep, args).await;
    assert_ne!(code, 0, "{args:?}: {t}");
    t
}

/// The parse error of `ac2 <args>`.
fn unparsed(args: &[&str]) -> String {
    match ac2_cli::Cli::try_parse_from(std::iter::once("ac2").chain(args.iter().copied())) {
        Ok(_) => panic!("{args:?} parsed"),
        Err(e) => e.to_string(),
    }
}

/// Pairs the daemon with two rigs that never answer: a remote input of a paired rig is
/// opened (and named) whether or not that rig is reachable.
async fn pair(ep: &Endpoints) {
    let c = client(ep, "pair").await;
    let me = c.welcome().rig_id.0;
    for (i, name) in [(1, "ketunkolo"), (2, "ac2pi-0ab1c6")] {
        let key = ac2_zmq::KeyPair::generate().unwrap().public.to_z85();
        c.call(Command::RigPair {
            peer: RigPeer {
                rig: RigId(me ^ i),
                name: name.into(),
                ctrl: format!("tcp://127.0.0.1:{}", 9 + i),
                key,
                shared_clock: false,
            },
        })
        .await
        .unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_remote_input_is_named_as_the_cli_shows_it() {
    let (h, ep) = rig();
    pair(&ep).await;

    // No stream: nothing to resolve a name against.
    let e = refused(
        &ep,
        &[
            "meas",
            "new",
            "spl",
            "--name",
            "x",
            "--input",
            "ketunkolo:11",
        ],
    )
    .await;
    assert!(e.contains("no audio I/O is open"), "{e}");

    let open = [
        "stream",
        "open",
        "--backend",
        "fake",
        "--in",
        "1-2",
        "--remote-in",
        "ac2pi-0ab1c6:1",
        "--remote-in",
        "ketunkolo:11",
    ];
    ok(&ep, &open).await;
    let s = text(&ep, &["stream", "status"]).await;
    assert!(
        s.contains("ch 1,2,ac2pi-0ab1c6 in 1,ketunkolo in 11"),
        "{s}"
    );
    // What is on another rig's input is that rig's to say: these rigs never answer, so
    // nothing is claimed of them, not this rig's default mic.
    let t = text(&ep, &["stream", "inputs"]).await;
    let far = t
        .lines()
        .find(|l| l.starts_with("in ketunkolo in 11"))
        .unwrap_or_else(|| panic!("{t}"));
    assert_eq!(far, "in ketunkolo in 11 · not heard from ketunkolo yet · —");
    let rows = ok(&ep, &["stream", "inputs"]).await;
    let row = rows
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["remote"] == "ketunkolo:11")
        .unwrap_or_else(|| panic!("{rows}"));
    assert_eq!(row["kind"], Value::Null, "{row}");
    assert_eq!(row["cal"]["type"], "uncalibrated", "{row}");

    // Both forms name it; the stream channel is its slot's.
    let m = ok(
        &ep,
        &[
            "meas",
            "new",
            "spl",
            "--name",
            "far",
            "--input",
            "ketunkolo:11",
        ],
    )
    .await;
    let far = u64::from(REMOTE_BASE + 1);
    assert_eq!(m["config"]["kind"]["config"]["input"], far, "{m}");
    let m = ok(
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
            "2,KETUNKOLO in 11",
            "--out",
            "1,2",
            "--level",
            "-50dbfs",
        ],
    )
    .await;
    let ins = &m["config"]["kind"]["config"]["measurement_inputs"];
    assert_eq!(ins, &serde_json::json!([1, far]), "{m}");

    // The text names it in the words it was typed in, never by the raw number.
    let list = text(&ep, &["meas", "list"]).await;
    assert!(list.contains("spl in ketunkolo in 11"), "{list}");
    assert!(
        list.contains("sweep in 2,ketunkolo in 11 re in 1"),
        "{list}"
    );
    assert!(!list.contains("32770"), "{list}");

    // An input the stream does not have: the error lists the ones it has.
    let e = refused(
        &ep,
        &[
            "meas",
            "new",
            "spl",
            "--name",
            "y",
            "--input",
            "ketunkolo:2",
        ],
    )
    .await;
    assert!(
        e.contains("remote inputs here: ac2pi-0ab1c6:1, ketunkolo:11"),
        "{e}"
    );
    // A raw stream channel is no input number.
    let e = unparsed(&["meas", "new", "spl", "--name", "y", "--input", "32770"]);
    assert!(e.contains("channel above 256"), "{e}");
    // What an input carries is set on the rig it is on.
    let e = unparsed(&["stream", "inputs", "--kind", "ketunkolo:11=mic"]);
    assert!(e.contains("set on ketunkolo"), "{e}");
    // So is its calibration and its curve: refused before this rig's tables are read, in
    // the words the app's Calibration page refuses them with.
    let set_on = ac2_scene::remote_inputs::set_on_rig("ketunkolo");
    for args in [
        &["cal", "spl", "--channel", "ketunkolo:11"][..],
        &["cal", "electrical", "--channel", "ketunkolo:11"],
        &["cal", "line", "--channel", "ketunkolo:11"],
        &["cal", "use", "ketunkolo:11", "90°"],
        &["stream", "inputs", "--mic", "ketunkolo:11=MM1"],
        &["stream", "inputs", "--pair", "1,ketunkolo:11"],
    ] {
        let e = unparsed(args);
        assert!(
            e.contains(&format!("ketunkolo in 11 is ketunkolo's input: {set_on}")),
            "{args:?}: {e}"
        );
    }

    h.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_reopen_in_another_order_keeps_what_a_measurement_names() {
    let (h, ep) = rig();
    pair(&ep).await;
    let open = |first: &'static str, second: &'static str| {
        [
            "stream",
            "open",
            "--backend",
            "fake",
            "--in",
            "1",
            "--remote-in",
            first,
            "--remote-in",
            second,
        ]
    };
    ok(&ep, &open("ac2pi-0ab1c6:1", "ketunkolo:11")).await;
    ok(
        &ep,
        &[
            "meas",
            "new",
            "spl",
            "--name",
            "far",
            "--input",
            "ketunkolo in 11",
        ],
    )
    .await;
    // Reopened over the open stream in the reversed order: each input keeps its slot.
    ok(&ep, &open("ketunkolo:11", "ac2pi-0ab1c6:1")).await;
    let list = text(&ep, &["meas", "list"]).await;
    assert!(list.contains("spl in ketunkolo in 11"), "{list}");
    // Closed, the stream no longer says which input a slot was: the same command as at
    // first gives the same slots by position, and the measurement names its input again.
    ok(&ep, &["stream", "close"]).await;
    ok(&ep, &open("ac2pi-0ab1c6:1", "ketunkolo:11")).await;
    let list = text(&ep, &["meas", "list"]).await;
    assert!(list.contains("spl in ketunkolo in 11"), "{list}");
    h.shutdown();
}

/// `auth peer-shared-clock` states a paired rig's shared sample clock and takes it back; the
/// daemon keeps it on the entry, and `status` says it as stated, not as measured.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_shared_clock_is_stated_and_taken_back_by_name() {
    let (h, ep) = rig();
    pair(&ep).await;
    let c = client(&ep, "check").await;
    let stated = |name: &'static str| {
        let c = &c;
        async move {
            let s = c.snapshot().await.unwrap().state;
            s.remote
                .peers
                .iter()
                .find(|p| p.name == name)
                .unwrap()
                .shared_clock
        }
    };
    let v = ok(&ep, &["auth", "peer-shared-clock", "ketunkolo", "on"]).await;
    assert_eq!(v["shared_clock"], true, "{v}");
    assert!(stated("ketunkolo").await);
    assert!(!stated("ac2pi-0ab1c6").await);
    let open = [
        "stream",
        "open",
        "--backend",
        "fake",
        "--in",
        "1",
        "--remote-in",
        "ketunkolo:1",
    ];
    ok(&ep, &open).await;
    let s = text(&ep, &["status"]).await;
    let row = s
        .lines()
        .find(|l| l.contains("ketunkolo") && l.contains("shared clock (stated)"))
        .unwrap_or_else(|| panic!("{s}"));
    assert!(!row.contains("clocks agree"), "{row}");

    let t = text(&ep, &["auth", "peer-shared-clock", "ketunkolo", "off"]).await;
    assert!(t.contains("measured again"), "{t}");
    assert!(!stated("ketunkolo").await);
    let s = text(&ep, &["status"]).await;
    assert!(!s.contains("shared clock (stated)"), "{s}");

    let e = refused(&ep, &["auth", "peer-shared-clock", "nobody", "on"]).await;
    assert!(e.contains("not paired with \"nobody\""), "{e}");
    let e = unparsed(&["auth", "peer-shared-clock", "ketunkolo", "maybe"]);
    assert!(e.contains("maybe"), "{e}");
    h.shutdown();
}
