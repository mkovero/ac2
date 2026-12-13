//! `gen run` and a held `gen fire` against the daemon on its simulated rig: keys and
//! signals come from the test.

use std::time::Duration;

use ac2_client::{Client, OnDrop, expect_body};
use ac2_proto::model::{MeasConfig, MeasKind, MeasScope, Route, SpectrumConfig, StimSpec};
use ac2_proto::units::{Dbfs, MeasId};
use ac2_proto::{Command, ReplyBody};
use tokio::sync::{mpsc, oneshot};

use super::super::tests::{R, daemon, generator, until};
use super::super::{Input, Target, foreground};
use super::{Until, held};
use crate::output::Out;
use crate::watch::Key;

/// A spectrum measurement playing pink noise at −30 dBFS on output `out`.
async fn live(c: &Client, name: &str, out: u16) -> R<MeasId> {
    let r = c
        .call(Command::MeasCreate {
            config: MeasConfig {
                scope: MeasScope::Session,
                name: name.into(),
                kind: MeasKind::Spectrum {
                    config: SpectrumConfig::on_input(0),
                },
                stimulus: Some(StimSpec {
                    signal: ac2_proto::model::StimSignal::Noise {
                        colour: ac2_proto::model::NoiseColour::Pink,
                        band: None,
                        level: Dbfs(-30.0),
                    },
                    routes: vec![Route::unity(out)],
                }),
            },
        })
        .await?;
    Ok(expect_body!("meas.create", r, ReplyBody::Measurement(m) => m.id)?)
}

fn events(buf: Vec<u8>) -> R<Vec<String>> {
    Ok(String::from_utf8(buf)?
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .filter_map(|v| v["event"].as_str().map(str::to_owned))
        .collect())
}

#[tokio::test(flavor = "multi_thread")]
async fn run_arms_enter_fires_quit_stops_and_releases() -> R {
    let (_h, c) = daemon().await?;
    let main = live(&c, "main", 0).await?;
    let sub = live(&c, "sub", 1).await?;
    let other = c.acquire_lease(OnDrop::Release).await?;
    other.arm_meas(sub).await?;
    other.end().await?;
    let lease = c.acquire_lease(OnDrop::StopAndRelease).await?;
    let (tx, rx) = mpsc::unbounded_channel();
    let mut buf = Vec::new();
    let mut out = Out::new(true, &mut buf);
    let key = ac2_proto::model::GenKey::Meas { meas: main };
    let drive = async {
        until("armed", || {
            generator(&c).is_some_and(|g| g.gen_of(key).is_some_and(|o| o.armed))
        })
        .await?;
        assert!(
            generator(&c).is_some_and(|g| !g.firing()),
            "arming alone never emits"
        );
        tx.send(Input::Key(Key::Enter))?;
        until("firing", || generator(&c).is_some_and(|g| g.firing())).await?;
        tx.send(Input::Key(Key::Enter))?;
        until("held", || {
            generator(&c).is_some_and(|g| g.gen_of(key).is_some_and(|o| o.armed && !o.firing))
        })
        .await?;
        tx.send(Input::Key(Key::Enter))?;
        until("firing again", || generator(&c).is_some_and(|g| g.firing())).await?;
        tx.send(Input::Key(Key::Quit))?;
        R::Ok(())
    };
    let target = Target::Meas(main);
    let (ran, drove) = tokio::join!(
        foreground(&c, lease, &target, "main", &mut out, (None, rx), false),
        drive
    );
    drove?;
    ran?;
    until("released", || {
        generator(&c).is_some_and(|g| g.leases.is_empty() && g.gen_of(key).is_none())
    })
    .await?;
    let sub_key = ac2_proto::model::GenKey::Meas { meas: sub };
    assert!(
        generator(&c).is_some_and(|g| g.gen_of(sub_key).is_some_and(|o| o.armed)),
        "another measurement's generator stays armed"
    );
    assert_eq!(
        events(buf)?,
        ["armed", "firing", "holding", "firing", "stopped"]
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_signal_during_fire_stops_cleanly() -> R {
    let (_h, c) = daemon().await?;
    let main = live(&c, "main", 0).await?;
    let mut buf = Vec::new();
    let mut out = Out::new(false, &mut buf);
    let (tx, rx) = oneshot::channel::<()>();
    let signal = async {
        until("firing", || generator(&c).is_some_and(|g| g.firing())).await?;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(generator(&c).is_some_and(|g| g.firing()));
        tx.send(()).map_err(|()| "hold already ended")?;
        R::Ok(())
    };
    let quit = async {
        let _ = rx.await;
    };
    let (ran, signalled) = tokio::join!(
        held(&c, main, "main", &mut out, Until::Stopped, quit),
        signal
    );
    signalled?;
    ran?;
    until("released", || {
        generator(&c).is_some_and(|g| g.leases.is_empty() && g.generators.is_empty())
    })
    .await?;
    let text = String::from_utf8(buf)?;
    assert!(
        text.contains("stopped (signal): main faded out and disarmed, lease released"),
        "{text}"
    );
    Ok(())
}
