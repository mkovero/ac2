//! `gen <signal> --for` / `--until-stopped`: fire at once, no keys read, and stop on time,
//! on a signal, on `gen stop` from any client or when the lease is lost. The stop is the
//! same as the keyed quit: fade, disarm, release.

use std::future::Future;
use std::time::Duration;

use ac2_client::{Client, LeaseLost, StimulusLease};
use ac2_proto::model::{GenAction, GenKey, GeneratorSettings};
use serde_json::json;

use super::{say, say_firing, signal_text};
use crate::CliError;
use crate::output::Out;

/// When an unattended generator stops by itself.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Until {
    /// After this long from the fire.
    Elapsed(Duration),
    /// Only on a signal, a stop or a lost lease.
    Stopped,
}

/// Why the hold ended without an error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ended {
    Elapsed,
    Signal,
    GenStop,
}

/// Arms, fires and holds until `until`, `quit` resolving (the process's signals), a
/// `gen stop` or a lost lease; then stops and releases the lease.
pub(crate) async fn unattended(
    c: &Client,
    mut lease: StimulusLease,
    settings: GeneratorSettings,
    out: &mut Out<'_>,
    until: Until,
    quit: impl Future<Output = ()>,
) -> Result<(), CliError> {
    tokio::pin!(quit);
    lease.arm(settings.clone()).await?;
    let what = signal_text(&settings);
    say(
        out,
        false,
        "armed",
        &format!("ARMED  {what}"),
        json!({ "settings": settings, "client_id": c.client_id() }),
    );
    let outcome = tokio::select! {
        // A signal during the fire still stops: the lease's end below fades it out.
        _ = &mut quit => Ok(Ended::Signal),
        r = fire_and_hold(c, &mut lease, &what, out, until) => r,
    };
    let lost = lease.lost().is_some();
    let end = lease.end().await;
    if !lost {
        let (reason, why) = match outcome {
            Ok(Ended::Elapsed) => ("elapsed", "time up"),
            Ok(Ended::Signal) => ("signal", "signal"),
            Ok(Ended::GenStop) => ("gen_stop", "stopped by `gen stop`"),
            Err(_) => ("error", "error"),
        };
        say(
            out,
            false,
            "stopped",
            &format!("stopped ({why}): output faded out, disarmed, lease released"),
            json!({ "reason": reason }),
        );
    }
    outcome?;
    end.map_err(CliError::from)
}

async fn fire_and_hold(
    c: &Client,
    lease: &mut StimulusLease,
    what: &str,
    out: &mut Out<'_>,
    until: Until,
) -> Result<Ended, CliError> {
    let mut view = c.watch();
    let g = lease.fire().await?;
    let fired = g.rev;
    say_firing(c, lease, &g, what, out, false).await?;
    let own = GenKey::Adhoc { lease: lease.id() };
    let elapsed = async {
        match until {
            Until::Elapsed(d) => tokio::time::sleep(d).await,
            Until::Stopped => std::future::pending().await,
        }
    };
    tokio::pin!(elapsed);
    loop {
        tokio::select! {
            _ = &mut elapsed => return Ok(Ended::Elapsed),
            lost = lease.wait_lost() => {
                let LeaseLost::Refused { msg, .. } = &lost;
                say(out, false, "lost", &format!("LEASE LOST: {msg}"), json!({ "reason": msg }));
                return Err(CliError::Refused(format!("stimulus lease lost: {msg}")));
            }
            changed = view.changed() => {
                if changed.is_err() {
                    return Err(CliError::NotRunning("the connection to the daemon closed".into()));
                }
                // Ours no longer firing in a state at least as new as the fire: someone
                // stopped it, or the daemon did.
                let stopped = view.borrow_and_update().state.as_ref().and_then(|st| {
                    let g = &st.generator;
                    let off = g.rev.0 >= fired.0 && !g.gen_of(own).is_some_and(|o| o.firing);
                    off.then(|| g.last_action.as_ref().map(|a| a.action))
                });
                match stopped {
                    None => {}
                    Some(Some(GenAction::Stop)) => return Ok(Ended::GenStop),
                    Some(Some(GenAction::CeilingLowered)) => {
                        return Err(CliError::Refused(
                            "stopped: the system max level was lowered below its level".into(),
                        ));
                    }
                    Some(_) => {
                        return Err(CliError::Refused("stopped: the generator no longer fires".into()));
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use ac2_client::OnDrop;
    use ac2_proto::Command;
    use ac2_proto::model::GenWhich;
    use ac2_proto::units::Dbfs;
    use ac2_scene::unit_text::{Channels, LevelDbfs};
    use tokio::sync::oneshot;

    use super::super::settings;
    use super::super::tests::{R, daemon, generator, until};
    use super::*;
    use crate::args::{GenCmd, GenOpts, SlopeArg};

    fn pink() -> R<GeneratorSettings> {
        let opts = GenOpts {
            outputs: Channels(vec![0, 1]),
            level: LevelDbfs(Dbfs(-30.0)),
            hp: None,
            lp: None,
            slope: SlopeArg::Db24,
            force: false,
            for_: None,
            until_stopped: false,
        };
        Ok(settings(&GenCmd::Pink(opts))?.ok_or("no settings")?.0)
    }

    fn events(buf: Vec<u8>) -> R<Vec<serde_json::Value>> {
        Ok(String::from_utf8(buf)?
            .lines()
            .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
            .collect())
    }

    fn names(ev: &[serde_json::Value]) -> Vec<&str> {
        ev.iter().filter_map(|v| v["event"].as_str()).collect()
    }

    async fn released(c: &Client) -> R {
        until("released", || {
            generator(c).is_some_and(|g| g.generators.is_empty() && g.leases.is_empty())
        })
        .await
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn for_fires_at_once_and_stops_and_releases_when_the_time_is_up() -> R {
        let (_h, c) = daemon().await?;
        let lease = c.acquire_lease(false, OnDrop::StopAndRelease).await?;
        let mut buf = Vec::new();
        let mut out = Out::new(true, &mut buf);
        let wait = Duration::from_millis(300);
        let t0 = Instant::now();
        let watch = async {
            until("firing", || generator(&c).is_some_and(|g| g.firing())).await?;
            R::Ok(())
        };
        let (ran, saw) = tokio::join!(
            unattended(
                &c,
                lease,
                pink()?,
                &mut out,
                Until::Elapsed(wait),
                std::future::pending()
            ),
            watch
        );
        saw?;
        ran?;
        assert!(t0.elapsed() >= wait);
        released(&c).await?;
        let ev = events(buf)?;
        assert_eq!(names(&ev), ["armed", "firing", "stopped"]);
        assert_eq!(ev[2]["reason"], "elapsed");
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn until_stopped_ends_on_gen_stop_from_another_client() -> R {
        let (_h, c) = daemon().await?;
        let lease = c.acquire_lease(false, OnDrop::StopAndRelease).await?;
        let mut buf = Vec::new();
        let mut out = Out::new(true, &mut buf);
        let stop = async {
            until("firing", || generator(&c).is_some_and(|g| g.firing())).await?;
            c.call(Command::GenStop {
                which: GenWhich::All,
            })
            .await?;
            R::Ok(())
        };
        let (ran, stopped) = tokio::join!(
            unattended(
                &c,
                lease,
                pink()?,
                &mut out,
                Until::Stopped,
                std::future::pending()
            ),
            stop
        );
        stopped?;
        ran?;
        released(&c).await?;
        let ev = events(buf)?;
        assert_eq!(names(&ev), ["armed", "firing", "stopped"]);
        assert_eq!(ev[2]["reason"], "gen_stop");
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn until_stopped_ends_on_a_signal() -> R {
        let (_h, c) = daemon().await?;
        let lease = c.acquire_lease(false, OnDrop::StopAndRelease).await?;
        let mut buf = Vec::new();
        let mut out = Out::new(false, &mut buf);
        let (tx, rx) = oneshot::channel::<()>();
        let signal = async {
            until("firing", || generator(&c).is_some_and(|g| g.firing())).await?;
            // Still firing a while later: nothing but the signal ends it.
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert!(generator(&c).is_some_and(|g| g.firing()));
            tx.send(()).map_err(|()| "hold already ended")?;
            R::Ok(())
        };
        let quit = async {
            let _ = rx.await;
        };
        let (ran, signalled) = tokio::join!(
            unattended(&c, lease, pink()?, &mut out, Until::Stopped, quit),
            signal
        );
        signalled?;
        ran?;
        released(&c).await?;
        let text = String::from_utf8(buf)?;
        assert!(text.contains("FIRING pink"), "{text}");
        assert!(
            text.contains("stopped (signal): output faded out, disarmed, lease released"),
            "{text}"
        );
        Ok(())
    }
}
