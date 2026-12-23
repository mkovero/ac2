//! `spl watch` against a real daemon on the simulated rig: a 1 kHz tone at −20 dBFS on
//! output 1 returns on input 1 (loopback, −20 dBFS) and input 2 (acoustic path, −6 dB).
//! The watch reads the input it was asked for, on a meter of its own: an older meter on the
//! same input (one a killed watch left behind, integrating since long before the tone)
//! never stands in for it. `spl set` changes a running meter's weightings in place.
#![allow(clippy::unwrap_used)]

use std::time::{Duration, Instant};

use ac2_client::{Endpoints, OnDrop};
use ac2_proto::model::{
    GeneratorSettings, MeasConfig, MeasKind, PeakWeighting, Signal, SplConfig, TimeWeighting,
    Weighting,
};
use ac2_proto::units::{Dbfs, Hz};
use ac2_proto::{Command, ReplyBody};
use clap::Parser;
use serde_json::Value;

use super::common::{ac2, client, rig, stream};

/// The `spl watch` JSON lines of one run.
async fn watch(ep: &Endpoints, args: &[&str]) -> Vec<Value> {
    let args: Vec<&str> = ["spl", "watch"]
        .into_iter()
        .chain(args.iter().copied())
        .collect();
    let r = ac2(ep, true, &args).await;
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    r.stdout
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|v| v["spl"].is_object())
        .collect()
}

fn num(v: &Value, k: &str) -> f64 {
    v["spl"][k].as_f64().unwrap_or(f64::NAN)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn slow_spl_watch_reads_its_input_on_a_fresh_meter() {
    let (h, ep) = rig();
    let c = client(&ep, "spl-rig-test").await;
    c.call(Command::StreamOpen {
        config: stream(vec![0, 1]),
    })
    .await
    .unwrap();

    // A meter left running on input 2 with the same settings, integrating silence.
    let ReplyBody::Measurement(stale) = c
        .call(Command::MeasCreate {
            config: MeasConfig {
                scope: ac2_proto::model::MeasScope::Session,
                name: "spl-in2".into(),
                kind: MeasKind::Spl {
                    config: SplConfig {
                        cue: None,
                        bands: None,
                        input: 1,
                        weighting: Weighting::Z,
                        time_weighting: TimeWeighting::Fast,
                        peak_weighting: PeakWeighting::C,
                        leq: ac2_proto::model::LeqConfig::default_windows(Weighting::A),
                        position: None,
                    },
                },
                stimulus: None,
            },
        })
        .await
        .unwrap()
    else {
        panic!("measurement");
    };
    c.call(Command::MeasStart { meas: stale.id }).await.unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;

    let lease = c.acquire_lease(OnDrop::StopAndRelease).await.unwrap();
    lease
        .arm(GeneratorSettings {
            signal: Signal::Sine {
                freq: Hz(1000.0),
                on_bin: false,
            },
            level: Dbfs(-20.0),
            band: None,
            outputs: vec![0],
        })
        .await
        .unwrap();
    lease.fire().await.unwrap();
    // The tone settles on both inputs.
    tokio::time::sleep(Duration::from_millis(500)).await;

    let started = Instant::now();
    let two = watch(&ep, &["--input", "2", "--weight", "z", "--for", "1.5s"]).await;
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "--for ends the watch"
    );
    let last = two.last().expect("readings");
    assert_eq!(last["input"], 2);
    assert_ne!(
        last["meas"].as_u64(),
        Some(u64::from(stale.id.0)),
        "its own meter"
    );
    assert_eq!(last["spl"]["weighting"], "z");
    assert_eq!(last["spl"]["time_weighting"], "fast");
    for k in ["level", "leq", "lmax"] {
        let v = num(last, k);
        assert!((v + 26.0).abs() < 0.5, "input 2 {k}: {v} dBFS");
    }

    let one = watch(&ep, &["--input", "1", "--weight", "z", "--for", "1.5s"]).await;
    let last1 = one.last().expect("readings");
    assert_eq!(last1["input"], 1);
    assert_ne!(last1["meas"], last["meas"]);
    for k in ["level", "leq"] {
        let v = num(last1, k);
        assert!((v + 20.0).abs() < 0.5, "input 1 {k}: {v} dBFS");
    }
    // Every line of a run is one meter on one input.
    assert!(
        one.iter()
            .all(|v| v["meas"] == last1["meas"] && v["input"] == 1)
    );

    // The watches removed their meters; the older one is untouched.
    let s = c.snapshot().await.unwrap().state;
    let ids: Vec<u32> = s.measurements.iter().map(|m| m.id.0).collect();
    assert_eq!(ids, [stale.id.0]);
    assert!(s.measurements[0].running);

    lease.end().await.unwrap();
    drop(c);
    h.shutdown();
}

/// `spl set` changes a running meter's weightings in place: the same meter (id, running),
/// the new weightings in its configuration, the Leq windows as they were.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn spl_set_changes_the_weightings_in_place() {
    let (h, ep) = rig();
    let c = client(&ep, "spl-set-test").await;
    c.call(Command::StreamOpen {
        config: stream(vec![0, 1]),
    })
    .await
    .unwrap();
    let ReplyBody::Measurement(m) = c
        .call(Command::MeasCreate {
            config: MeasConfig {
                scope: ac2_proto::model::MeasScope::Session,
                name: "FOH SPL".into(),
                kind: MeasKind::Spl {
                    config: SplConfig::on_input(1, Weighting::A, TimeWeighting::Fast),
                },
                stimulus: None,
            },
        })
        .await
        .unwrap()
    else {
        panic!("measurement");
    };
    c.call(Command::MeasStart { meas: m.id }).await.unwrap();

    let run = |args: &'static [&'static str]| {
        let ep = ep.clone();
        async move {
            let args: Vec<&str> = ["spl", "set"]
                .into_iter()
                .chain(args.iter().copied())
                .collect();
            let r = ac2(&ep, false, &args).await;
            (r.code, r.stdout)
        }
    };
    let (code, text) = run(&["--weight", "c", "--time", "slow"]).await;
    assert_eq!(code, 0, "{text}");
    assert_eq!(text.trim(), "FOH SPL: LCS");
    let s = c.snapshot().await.unwrap().state;
    let after = &s.measurements[0];
    assert_eq!(after.id, m.id);
    assert!(after.running);
    let MeasKind::Spl { config } = &after.config.kind else {
        panic!()
    };
    assert_eq!(
        (config.weighting, config.time_weighting),
        (Weighting::C, TimeWeighting::Slow)
    );
    assert_eq!(
        config.leq,
        ac2_proto::model::LeqConfig::default_windows(Weighting::A)
    );
    // One of them alone keeps the other.
    let (code, text) = run(&["--input", "2", "--time", "impulse"]).await;
    assert_eq!(code, 0, "{text}");
    assert_eq!(text.trim(), "FOH SPL: LCI");
    // The meter is C-weighted now, so a window typed without a weighting is LCeq; the limit
    // that goes with its LAeq window is named on stderr, with `--json` too.
    for json in [false, true] {
        for args in [["--windows", "a:30min"], ["--limit", "a:30min=99db"]] {
            let r = ac2(&ep, json, &[&["spl", "leq", "set"], &args[..]].concat()).await;
            assert_eq!((r.code, r.stderr.as_str()), (0, ""), "{}", r.stdout);
        }
        let r = ac2(&ep, json, &["spl", "leq", "set", "--windows", "30min"]).await;
        assert_eq!(r.code, 0, "{}", r.stderr);
        assert!(
            r.stderr
                .contains("limit gone with its window: LAeq 30 min ≤ 99.0 dB"),
            "{}",
            r.stderr
        );
        assert_eq!(r.stderr.lines().count(), 1, "{}", r.stderr);
        assert_eq!(r.stdout.contains("LCeq 30 min"), !json, "{}", r.stdout);
    }
    // Nothing to set is a usage error.
    assert!(ac2_cli::Cli::try_parse_from(["ac2", "spl", "set"]).is_err());
    drop(c);
    h.shutdown();
}
