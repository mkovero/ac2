//! `daemon start|stop|status`, `status`.
//!
//! Staleness is decided by build id: the daemon reports `… (build <id>)` in
//! `welcome.server`; a local daemon whose id differs from this binary's is stale (an older
//! `ac2d` still running after an upgrade). File modification times are never consulted.

use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, Instant};

use ac2_client::{Client, Retry, expect_body};
use ac2_proto::frame::DaemonHealth;
use ac2_proto::{Command, ReplyBody};
use serde_json::json;

use super::{connect, is_local, target};
use crate::args::{Cli, DaemonCmd};
use crate::output::{self, Out};
use crate::status::Build;
use crate::{BUILD_ID, CliError};

/// The build id in a `welcome.server` string such as `ac2d 0.1.0 (build 0.1.0+1a2b3c4d5e6f)`.
pub fn parse_build_id(server: &str) -> Option<&str> {
    let rest = &server[server.find("(build ")? + "(build ".len()..];
    let id = &rest[..rest.find(')')?];
    let id = id.trim();
    (!id.is_empty() && !id.contains(char::is_whitespace)).then_some(id)
}

pub(crate) async fn run(cli: &Cli, cmd: &DaemonCmd, out: &mut Out<'_>) -> Result<(), CliError> {
    match cmd {
        DaemonCmd::Status { verbose } => status(cli, *verbose, out).await,
        DaemonCmd::Start => start(cli, out).await,
        DaemonCmd::Stop => stop(cli, out).await,
    }
}

fn status_json(
    c: &Client,
    stream: &ac2_proto::model::Stream,
    st: &ac2_proto::model::State,
    local: bool,
    health: Option<&DaemonHealth>,
) -> serde_json::Value {
    let w = c.welcome();
    let build = parse_build_id(&w.server);
    let matches = build.map(|b| b == BUILD_ID);
    json!({
        "server": w.server,
        "name": w.name,
        "rig_id": w.rig_id.to_string(),
        "build_id": build,
        "client_build_id": BUILD_ID,
        "build_matches": matches,
        // Every reply carries the sender's protocol version and one that differs fails to
        // decode, so a status printed at all is the daemon's version as well as ours.
        "proto": ac2_proto::PROTO_VERSION,
        // Only a local daemon can be "stale": a remote one is simply another build.
        "stale": if local { matches.map(|m| !m) } else { None },
        "client_id": w.client_id,
        "daemon_incarnation": format!("{:016x}", w.daemon_incarnation.0),
        "stream_epoch": w.stream_epoch,
        "rev": w.rev,
        "stream": stream,
        "timing": st.timing,
        "clocks": st.clocks,
        "remote": st.remote,
        "autosave": st.autosave,
        "inputs": output::inputs_json(st),
        "health": health,
    })
}

fn status_text(
    c: &Client,
    stream: &ac2_proto::model::Stream,
    st: &ac2_proto::model::State,
    local: bool,
    verbose: bool,
    health: Option<&DaemonHealth>,
) -> String {
    let w = c.welcome();
    let build = match parse_build_id(&w.server) {
        Some(b) if b == BUILD_ID => Build::Same,
        Some(b) if local => Build::Stale {
            daemon: b.to_owned(),
            ours: BUILD_ID.to_owned(),
        },
        Some(b) => Build::Other {
            daemon: b.to_owned(),
            ours: BUILD_ID.to_owned(),
        },
        None => Build::Unknown,
    };
    crate::status::text(&crate::status::Input {
        welcome: &w,
        stream,
        state: st,
        build,
        now: crate::watch::now_wall(),
        offset_s: &output::local_offset_s,
        verbose,
        health,
    })
}

/// Longest `status` waits for the daemon's figures: keepalives come every 250 ms and a
/// window of figures ends every second, so one that spans a window arrives well within.
const HEALTH_WAIT: Duration = Duration::from_millis(2500);

/// The daemon's health from its keepalives; with a stream open, the first whose figures
/// span a window (one sent before anyone listened may not yet), else the latest by
/// [`HEALTH_WAIT`].
async fn health(c: &Client, stream_open: bool) -> Option<DaemonHealth> {
    let mut rx = c.watch();
    let deadline = tokio::time::Instant::now() + HEALTH_WAIT;
    loop {
        let h = rx.borrow_and_update().health.clone();
        let complete = h
            .as_ref()
            .is_some_and(|h| !stream_open || h.audio.is_some_and(|a| a.busiest.is_some()));
        if complete {
            return h;
        }
        match tokio::time::timeout_at(deadline, rx.changed()).await {
            Ok(Ok(())) => {}
            _ => return h,
        }
    }
}

pub(crate) async fn status(cli: &Cli, verbose: bool, out: &mut Out<'_>) -> Result<(), CliError> {
    let c = connect(cli, false).await?;
    let r = c.call(Command::StreamStatus).await?;
    let stream = expect_body!("stream.status", r, ReplyBody::Stream(s) => s)?;
    let st = super::state(&c).await?;
    let local = is_local(cli);
    let h = health(&c, stream.open.is_some()).await;
    out.emit(&status_json(&c, &stream, &st, local, h.as_ref()), || {
        status_text(&c, &stream, &st, local, verbose, h.as_ref())
    })?;
    Ok(())
}

/// `ac2d`'s exit code when another `ac2d` already runs for this user, holding the instance
/// lock (`ac2d::instance::exit::ANOTHER_RUNNING`).
const EXIT_ANOTHER_RUNNING: i32 = 3;

/// The lock holder's endpoints when they are not the default local ones (it was started
/// with its own --ctrl/--data), which the default target never reaches.
fn elsewhere_winner() -> Option<ac2_client::endpoint::Endpoints> {
    let ep = ac2_client::endpoint::LockHolder::read()?.endpoints;
    (ep != ac2_client::endpoint::Endpoints::local()).then_some(ep)
}

/// A quick probe: hello with a short deadline. Only an answer counts: a `ctrl.sock` left
/// by a crashed daemon is still there, and a daemon may be up before its socket is seen.
async fn probe(cli: &Cli) -> Option<Client> {
    let (mut cfg, _) = target(cli).ok()?;
    cfg.mirror = false;
    cfg.retry = Retry {
        timeout: Duration::from_millis(300),
        retries: 1,
    };
    Client::connect(cfg).await.ok()
}

fn local_only(cli: &Cli, what: &str) -> Result<(), CliError> {
    if is_local(cli) {
        Ok(())
    } else {
        Err(CliError::Usage(format!(
            "`daemon {what}` manages the local daemon only"
        )))
    }
}

fn exe_name() -> String {
    format!("ac2d{}", std::env::consts::EXE_SUFFIX)
}

/// `ac2d` next to this binary, else the first on PATH.
pub fn find_ac2d() -> Option<PathBuf> {
    let name = exe_name();
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(PathBuf::from))
    {
        let p = dir.join(&name);
        if p.is_file() {
            return Some(p);
        }
    }
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|d| d.join(&name))
        .find(|p| p.is_file())
}

async fn start(cli: &Cli, out: &mut Out<'_>) -> Result<(), CliError> {
    local_only(cli, "start")?;
    if let Some(c) = probe(cli).await {
        let r = c.call(Command::StreamStatus).await?;
        let stream = expect_body!("stream.status", r, ReplyBody::Stream(s) => s)?;
        let st = super::state(&c).await?;
        let mut j = status_json(&c, &stream, &st, true, None);
        j["started"] = json!(false);
        j["already_running"] = json!(true);
        out.emit(&j, || {
            format!(
                "already running\n{}",
                status_text(&c, &stream, &st, true, false, None)
            )
        })?;
        return Ok(());
    }
    let exe = find_ac2d().ok_or_else(|| {
        CliError::Usage(format!(
            "{} not found next to this binary or on PATH",
            exe_name()
        ))
    })?;
    let mut cmd = std::process::Command::new(&exe);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Own process group: Ctrl-C in this terminal must not reach the daemon.
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| CliError::Usage(format!("cannot start {}: {e}", exe.display())))?;
    let pid = child.id();
    let deadline = Instant::now() + Duration::from_secs(10);
    // Set once the child lost the instance lock to a daemon that did not answer the probe
    // above (one still starting, or hung): that one is waited for instead.
    let mut lost_lock = false;
    let c = loop {
        if !lost_lock && let Ok(Some(st)) = child.try_wait() {
            if st.code() != Some(EXIT_ANOTHER_RUNNING) {
                return Err(CliError::NotRunning(format!(
                    "{} exited at start ({st}); run it in a terminal to see why",
                    exe.display()
                )));
            }
            if let Some(ep) = elsewhere_winner() {
                return Err(CliError::NotRunning(format!(
                    "another ac2d is running for this user, on {} and {}; reach it with \
                     --ctrl-endpoint and --data-endpoint",
                    ep.ctrl, ep.data
                )));
            }
            lost_lock = true;
        }
        if let Some(c) = probe(cli).await {
            break c;
        }
        if Instant::now() > deadline {
            return Err(CliError::NotRunning(if lost_lock {
                "another ac2d is running for this user, but it did not answer within 10 s"
                    .to_owned()
            } else {
                format!("{} (pid {pid}) did not answer within 10 s", exe.display())
            }));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    let r = c.call(Command::StreamStatus).await?;
    let stream = expect_body!("stream.status", r, ReplyBody::Stream(s) => s)?;
    let st = super::state(&c).await?;
    let mut j = status_json(&c, &stream, &st, true, None);
    if lost_lock {
        j["started"] = json!(false);
        j["already_running"] = json!(true);
        out.emit(&j, || {
            format!(
                "another ac2d is running for this user\n{}",
                status_text(&c, &stream, &st, true, false, None)
            )
        })?;
        return Ok(());
    }
    j["started"] = json!(true);
    j["pid"] = json!(pid);
    j["exe"] = json!(exe);
    out.emit(&j, || {
        format!(
            "started {} (pid {pid})\n{}",
            exe.display(),
            status_text(&c, &stream, &st, true, false, None)
        )
    })?;
    Ok(())
}

fn signal_terminate(pid: u32) -> Result<(), CliError> {
    #[cfg(unix)]
    let st = std::process::Command::new("kill")
        .args(["-TERM", &pid.to_string()])
        .status();
    // A detached console process has no window to receive taskkill's close request, so
    // Windows can only end it forcefully; `stop` has already faded the output out and
    // closed the stream through the daemon itself.
    // taskkill reports success on stdout, which would corrupt `--json` output.
    #[cfg(windows)]
    let st = std::process::Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/F"])
        .stdout(std::process::Stdio::null())
        .status();
    match st {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(CliError::Usage(format!("cannot signal pid {pid} ({s})"))),
        Err(e) => Err(CliError::Usage(format!("cannot signal pid {pid}: {e}"))),
    }
}

async fn stop(cli: &Cli, out: &mut Out<'_>) -> Result<(), CliError> {
    local_only(cli, "stop")?;
    let pid_file = ac2_client::endpoint::pid_file();
    let pid = match std::fs::read_to_string(&pid_file) {
        Ok(t) => t
            .trim()
            .parse::<u32>()
            .map_err(|_| CliError::Usage(format!("{}: not a pid", pid_file.display())))?,
        Err(_) => {
            if probe(cli).await.is_some() {
                return Err(CliError::Usage(format!(
                    "the daemon answers but wrote no {}",
                    pid_file.display()
                )));
            }
            out.emit(&json!({ "stopped": false, "running": false }), || {
                "not running".to_owned()
            })?;
            return Ok(());
        }
    };
    #[cfg(windows)]
    if let Some(c) = probe(cli).await {
        // The forced end below skips the daemon's own shutdown, so do its safety part
        // first: stop (fade out) any stimulus, then close the stream.
        let _ = c
            .call(Command::GenStop {
                which: ac2_proto::model::GenWhich::All,
            })
            .await;
        let _ = c.call(Command::StreamClose).await;
    }
    signal_terminate(pid)?;
    let deadline = Instant::now() + Duration::from_secs(10);
    while probe(cli).await.is_some() {
        if Instant::now() > deadline {
            return Err(CliError::Usage(format!(
                "pid {pid} still answers 10 s after SIGTERM"
            )));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    out.emit(&json!({ "stopped": true, "pid": pid }), || {
        format!("stopped (pid {pid})")
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_code_and_endpoints_file_match_the_daemon() {
        assert_eq!(
            EXIT_ANOTHER_RUNNING,
            i32::from(ac2d::instance::exit::ANOTHER_RUNNING)
        );
        assert_eq!(
            ac2_client::endpoint::endpoints_file(),
            ac2d::instance::endpoints_file()
        );
        // The app and this CLI read the line the daemon writes.
        assert_eq!(
            ac2_client::endpoint::parse_listening(&ac2d::instance::listening_line("a", "b")),
            Some(ac2_client::Endpoints {
                ctrl: "a".into(),
                data: "b".into()
            })
        );
    }

    #[test]
    fn build_ids() {
        assert_eq!(
            parse_build_id("ac2d 0.1.0 (build 0.1.0+1a2b3c4d5e6f)"),
            Some("0.1.0+1a2b3c4d5e6f")
        );
        assert_eq!(parse_build_id("ac2d 0.0.0 (build fake)"), Some("fake"));
        for s in ["ac2d 0.1.0", "(build )", "(build a b)", "(build x", ""] {
            assert_eq!(parse_build_id(s), None, "{s}");
        }
    }
}
