//! Command implementations.

mod align;
mod artnet;
mod auth;
mod bands;
mod cal;
mod capture;
mod clients;
pub(crate) mod daemon;
mod delay;
mod devsel;
mod discover;
mod dynamics;
mod eq;
mod gen_;
mod harmonics;
mod inputs;
mod ir;
mod leq;
mod levels;
mod math;
mod meas;
mod meas_config;
mod meas_stim;
mod noise;
mod osc;
mod readouts;
mod rec;
mod remote;
mod run_fire;
mod sacn;
mod salvage;
mod selftest;
mod selftest_frames;
mod selftest_net;
mod selftest_stamps;
mod server;
mod sessions;
mod sim;
mod steps;
mod stream;
mod stream_edit;
mod tf;
mod traces;
mod walk;

use std::time::Duration;

use ac2_client::{Client, ClientConfig, ClientError, Endpoints, KeyDir, Retry};
use ac2_proto::model::{Measurement, State, Stream, TraceMeta};

use crate::args::{Cli, Cmd, MeasRef, StreamCmd};
use crate::output::Out;
use crate::{BUILD_ID, CliError};

/// Refuses to write an export over a file that exists, unless `force`; a device or a pipe
/// (`/dev/stdout`) holds nothing to lose.
pub(crate) fn may_write(path: &std::path::Path, force: bool) -> Result<(), CliError> {
    if path.is_file() && !force {
        return Err(CliError::Refused(format!(
            "{} exists: pass --force to replace it",
            path.display()
        )));
    }
    Ok(())
}

pub(crate) async fn dispatch(cli: &Cli, out: &mut Out<'_>) -> Result<(), CliError> {
    match &cli.cmd {
        Cmd::Devices => stream::devices(cli, out).await,
        Cmd::Status { verbose } => daemon::status(cli, *verbose, out).await,
        Cmd::Daemon { cmd } => daemon::run(cli, cmd, out).await,
        Cmd::Stream {
            cmd: StreamCmd::Inputs(a),
        } => cal::stream_inputs(cli, a, out).await,
        Cmd::Stream { cmd } => stream::stream(cli, cmd, out).await,
        Cmd::Session { cmd } => {
            let c = connect(cli, false).await?;
            sessions::session(cli, &c, cmd, out).await
        }
        Cmd::Gen { cmd } => gen_::run(cli, cmd, out).await,
        Cmd::Meas { cmd } => meas::meas(cli, cmd, out).await,
        Cmd::Math { cmd } => math::run(cli, cmd, out).await,
        Cmd::Align { cmd } => align::run(cli, cmd, out).await,
        Cmd::Delay { cmd } => delay::delay(cli, cmd, out).await,
        Cmd::Spl { cmd } => readouts::spl(cli, cmd, out).await,
        Cmd::Cal { cmd } => cal::run(cli, cmd, out).await,
        Cmd::Timing { watch } => readouts::timing(cli, *watch, out).await,
        Cmd::Ir { cmd } => ir::run(cli, cmd, out).await,
        Cmd::Sweep { cmd } => ir::sweep(cli, cmd, out).await,
        Cmd::Dynamics { cmd } => dynamics::run(cli, cmd, out).await,
        Cmd::Steps { cmd } => steps::run(cli, cmd, out).await,
        Cmd::Tf { cmd } => tf::run(cli, cmd, out).await,
        Cmd::Rec { cmd } => rec::run(cli, cmd, out).await,
        Cmd::Trace { cmd } => traces::trace(cli, cmd, out).await,
        Cmd::Plan { cmd } => walk::plan(cli, cmd, out).await,
        Cmd::Walk { cmd } => walk::walk(cli, cmd, out).await,
        Cmd::Sim { cmd } => sim::run(cli, cmd, out).await,
        Cmd::Osc { cmd } => osc::osc(cli, cmd, out).await,
        Cmd::Artnet { cmd } => artnet::artnet(cli, cmd, out).await,
        Cmd::Sacn { cmd } => sacn::sacn(cli, cmd, out).await,
        Cmd::Levels { cmd } => levels::run(cli, cmd.as_ref(), out).await,
        Cmd::Cue(a) => osc::cue(cli, a, out).await,
        Cmd::Rig { cmd } => osc::rig(cli, cmd, out).await,
        Cmd::State { cmd } => readouts::state_dump(cli, cmd, out).await,
        Cmd::Selftest { cmd } => selftest::run(cli, cmd, out).await,
        Cmd::Discover(a) => discover::run(cli, a, out),
        Cmd::Auth { cmd } => auth::run(cli, cmd, out).await,
        Cmd::Server { cmd } => server::run(cli, cmd, out).await,
    }
}

pub(crate) fn key_dir(cli: &Cli) -> KeyDir {
    KeyDir::new(
        cli.key_dir
            .clone()
            .unwrap_or_else(ac2_client::keys::default_key_dir),
    )
}

/// Endpoints, CURVE settings and a description for messages.
pub(crate) fn target(cli: &Cli) -> Result<(ClientConfig, String), CliError> {
    let (endpoints, curve, what) = match (&cli.ctrl_endpoint, &cli.data_endpoint, &cli.remote) {
        (Some(c), Some(d), _) => (
            Endpoints {
                ctrl: c.clone(),
                data: d.clone(),
            },
            None,
            format!("daemon at {c}"),
        ),
        (_, _, Some(r)) => (
            Endpoints::remote(r),
            Some(key_dir(cli).curve_client(&r.host)?),
            format!("daemon at {r}"),
        ),
        _ => (Endpoints::local(), None, "local daemon".to_owned()),
    };
    let mut cfg = ClientConfig::new(endpoints, format!("ac2-cli {BUILD_ID}"));
    cfg.curve = curve;
    cfg.retry = Retry {
        timeout: Duration::from_secs_f64(cli.timeout.0.0.max(0.01)),
        retries: 2,
    };
    Ok((cfg, what))
}

pub(crate) fn is_local(cli: &Cli) -> bool {
    cli.remote.is_none() && cli.ctrl_endpoint.is_none()
}

/// Connects; `mirror` turns on state mirroring (live views only).
pub(crate) async fn connect(cli: &Cli, mirror: bool) -> Result<Client, CliError> {
    connect_with(cli, |cfg| cfg.mirror = mirror).await
}

/// Connects with the settings `adjust` makes on the target's.
pub(crate) async fn connect_with(
    cli: &Cli,
    adjust: impl FnOnce(&mut ClientConfig),
) -> Result<Client, CliError> {
    let (mut cfg, what) = target(cli)?;
    adjust(&mut cfg);
    if is_local(cli) {
        // An ipc connect to a missing socket file would just wait; say so at once. Not
        // followed: a Windows AF_UNIX socket file is a reparse point a following look
        // cannot open, so `exists` would read it as missing.
        let sock = ac2_client::endpoint::runtime_dir().join("ctrl.sock");
        if std::fs::symlink_metadata(&sock).is_err() {
            return Err(CliError::NotRunning(format!(
                "local daemon is not running (no {}); start it with `ac2 daemon start`",
                sock.display()
            )));
        }
    }
    let silent = format!("{what} is not responding{}", cfg.not_responding_hints());
    match Client::connect(cfg).await {
        Ok(c) => Ok(c),
        Err(ClientError::Timeout { .. }) => Err(CliError::NotRunning(silent)),
        Err(e) => Err(e.into()),
    }
}

/// The state and its stream for a status, which a daemon still restoring its session has too
/// and says so.
pub(crate) async fn state_as_is(c: &Client) -> Result<(State, Stream), CliError> {
    let st = c.snapshot_as_is().await?.state;
    let stream = st.stream.clone();
    Ok((st, stream))
}

pub(crate) async fn state(c: &Client) -> Result<State, CliError> {
    Ok(c.snapshot().await?.state)
}

/// Resolves `r` among `items` (`what` names them in messages): the item whose id it is,
/// else the one item of that name. A reference that is one item's id and another item's
/// name is refused, naming both.
fn resolve<'s, T>(
    items: &'s [T],
    r: &MeasRef,
    what: &str,
    id: impl Fn(&T) -> u32,
    name: impl Fn(&T) -> &str,
) -> Result<&'s T, CliError> {
    let text = r.0.as_str();
    let by_id = r.id().and_then(|n| items.iter().find(|t| id(t) == n));
    let by_name: Vec<&T> = items.iter().filter(|t| name(t) == text).collect();
    let describe = |t: &T| format!("{what} {} ({:?})", id(t), name(t));
    match (by_id, by_name.as_slice()) {
        (Some(t), named) if named.iter().all(|n| id(n) == id(t)) => Ok(t),
        (Some(t), named) => {
            let mut all = vec![format!("{} by id", describe(t))];
            all.extend(named.iter().map(|n| format!("{} by name", describe(n))));
            Err(CliError::Usage(format!(
                "{text:?} is ambiguous: it matches {}; rename one of them",
                all.join(" and ")
            )))
        }
        (None, [t]) => Ok(t),
        (None, []) if r.id().is_some() => {
            Err(CliError::Usage(format!("no {what} with id or name {text}")))
        }
        (None, []) => Err(CliError::Usage(format!("no {what} named {text:?}"))),
        (None, named) => Err(CliError::Usage(format!(
            "{} {what}s are named {text:?} (ids {}); use the id",
            named.len(),
            named
                .iter()
                .map(|t| id(t).to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

pub(crate) fn find_meas<'s>(s: &'s State, r: &MeasRef) -> Result<&'s Measurement, CliError> {
    resolve(
        &s.measurements,
        r,
        "measurement",
        |m| m.id.0,
        |m| &m.config.name,
    )
}

pub(crate) fn find_trace<'s>(s: &'s State, r: &MeasRef) -> Result<&'s TraceMeta, CliError> {
    resolve(&s.traces, r, "trace", |t| t.id.0, |t| &t.edit.name)
}

/// The open stream's sample rate.
pub(crate) fn rate(s: &State) -> Option<u32> {
    s.stream.open.as_ref().map(|o| o.sample_rate_hz)
}
