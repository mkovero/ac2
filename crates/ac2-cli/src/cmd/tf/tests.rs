//! `tf run` ended by a signal, against the daemon on its simulated rig.

use std::time::Duration;

use clap::Parser;
use tokio::sync::oneshot;

use super::*;
use crate::args::{BandArg, Cmd, MeasCmd};
use crate::cmd::gen_::tests::{R, daemon_on, generator, until};
use ac2_scene::unit_text::Time;

#[tokio::test(flavor = "multi_thread")]
async fn a_signal_stops_the_stimulus_and_captures_nothing() -> R {
    let (_h, c) = daemon_on(vec![0, 1]).await?;
    let cli = Cli::try_parse_from([
        "ac2",
        "meas",
        "new",
        "tf",
        "--name",
        "TF L",
        "--ref",
        "1",
        "--meas",
        "2",
        "--stim",
        "pink",
        "--stim-level",
        "-30dbfs",
        "--stim-out",
        "1",
    ])?;
    let Cmd::Meas {
        cmd: MeasCmd::New(n),
    } = &cli.cmd
    else {
        return Err("not meas new".into());
    };
    let config = crate::cmd::meas_config::meas_config(n, None)?;
    let m = expect_body!(
        "meas.create",
        c.call(Command::MeasCreate { config }).await?,
        ReplyBody::Measurement(m) => m
    )?;
    let a = TfRunArgs {
        meas: crate::args::MeasRef(m.config.name.clone()),
        name: "never".into(),
        slot: None,
        timeout: Time(ac2_proto::units::Seconds(60.0)),
        band: BandArg::Auto,
    };
    let mut buf = Vec::new();
    let mut out = Out::new(true, &mut buf);
    let (tx, rx) = oneshot::channel::<()>();
    let signal = async {
        until("firing", || generator(&c).is_some_and(|g| g.firing())).await?;
        tx.send(()).map_err(|()| "run already ended")?;
        R::Ok(())
    };
    let quit = async {
        let _ = rx.await;
    };
    let (ran, signalled) = tokio::join!(
        measure(&c, &a, Duration::from_secs(60), &mut out, quit),
        signal
    );
    signalled?;
    let e = ran.expect_err("a signal ends the run with an error");
    assert!(e.to_string().contains("stopped by a signal"), "{e}");
    until("stopped and released", || {
        generator(&c).is_some_and(|g| !g.firing() && g.leases.is_empty())
    })
    .await?;
    let st = c.snapshot().await?.state;
    assert!(st.traces.is_empty(), "{:?}", st.traces);
    let m = st
        .measurements
        .iter()
        .find(|x| x.id == m.id)
        .ok_or("gone")?;
    assert!(!m.running, "started by the run, stopped again");
    let events: Vec<String> = String::from_utf8(buf)?
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .filter_map(|v| v["event"].as_str().map(str::to_owned))
        .collect();
    assert_eq!(events.first().map(String::as_str), Some("armed"));
    assert_eq!(events.last().map(String::as_str), Some("stopped"));
    Ok(())
}
