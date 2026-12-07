//! `ac2d`: the ac2 daemon.

use std::io::Read;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

use clap::Parser;

use ac2d::instance::{Instance, LockError, exit};
use ac2d::{
    AutosaveConfig, BackendChoice, Daemon, DaemonConfig, Ended, FakeShape, FakeSignal, Listen,
    Mdns, NetListen, NetPort, NetworkChoice, NetworkSecurity, RigIdSource, Stopper,
};

/// Stores whose defaults live in the config and data dirs: `--ephemeral` keeps none.
const STORES: [&str; 10] = [
    "settings",
    "rig_logs",
    "cal_store",
    "plans",
    "autosave",
    "no_restore",
    "no_autosave",
    "recordings",
    "key_file",
    "authorized",
];

/// A stdin that ends sooner than this after start was never a pipe a parent holds (a
/// terminal's `</dev/null`, a service manager's null stdin): the flag was misused.
const EARLY_EOF: Duration = Duration::from_secs(1);

/// The ac2 daemon.
///
/// With no options: local mode (ipc in the runtime dir; loopback TCP on Windows), on this
/// platform's audio: JACK on Linux (JACK2, or PipeWire through pipewire-jack), Core Audio
/// on macOS, ASIO on Windows. One ac2d runs per user, whatever its endpoints (an
/// --ephemeral one aside): a second exits with code 3 and touches nothing.
#[derive(Debug, Parser)]
#[command(
    name = "ac2d",
    args_override_self = true,
    version = concat!(env!("CARGO_PKG_VERSION"), " (build ", env!("AC2_BUILD_ID"), ")"),
    after_help = "Logging: RUST_LOG (default warn,ac2=info) to stderr; when not started by \
                  systemd (which keeps stderr in the journal) also to ac2d.log in the ac2 log \
                  directory (~/.local/state/ac2 on Linux), the previous run's kept as ac2d.log.1 \
                  (ac2d-sim.log with --ephemeral).\n\n\
                  Exit codes: 0 stopped in order, 1 failed to start or ended on a fatal error, \
                  2 unusable arguments or instance lock, 3 another ac2d is running for this user \
                  (the lock is ac2d.lock in the runtime directory; --ephemeral takes none)."
)]
struct Args {
    /// Audio backend: jack (Linux), coreaudio (macOS) or asio (Windows), the platform's
    /// default; or fake (a simulated rig: out 1 → in 1 loopback, out 1 → in 2 acoustic
    /// path; only when named here, never as a fallback).
    #[arg(long, value_name = "NAME")]
    backend: Option<BackendChoice>,
    /// With --backend fake (refused otherwise): the simulated device's input channels
    /// (default 4; at least 3: the rig's paths end on inputs 1–3). The simulation runs on
    /// one thread: a shape too large for this host to make in real time counts xruns, which
    /// `ac2 status` shows.
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u16).range(3..=1024))]
    fake_inputs: Option<u16>,
    /// With --backend fake: its output channels (default 2).
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u16).range(1..=1024))]
    fake_outputs: Option<u16>,
    /// With --backend fake: its rate, Hz, the only one it runs at (default 48000).
    #[arg(long, value_name = "HZ",
          value_parser = clap::value_parser!(u32).range(22_050..=768_000))]
    fake_rate: Option<u32>,
    /// With --backend fake: its period, frames, the only one it runs at (default 256).
    #[arg(long, value_name = "FRAMES", value_parser = clap::value_parser!(u32).range(16..=8192))]
    fake_period: Option<u32>,
    /// With --backend fake: its clock against this host's, ppm (default 0); positive = fast
    /// (more samples per host second, stamps advance by period/rate·(1 − ppm·1e-6) per
    /// block).
    #[arg(long, value_name = "PPM", allow_hyphen_values = true, value_parser = fake_ppm)]
    fake_ppm: Option<f64>,
    /// With --backend fake: what its inputs carry beside the rig's paths: silence (the
    /// default), or tones (one sine per input, each its own frequency and level).
    #[arg(long, value_name = "SIGNAL")]
    fake_signal: Option<FakeSignal>,
    /// Also serve the network, fixed for this run: ctrl on port (default 47820), data on
    /// port+1, CURVE on both; IFACE is an interface name, an address or `*`. The local
    /// endpoints are served as well. An interface or address not there yet, or a port
    /// taken, is retried until it binds. Without it the network follows the setting turned
    /// on and off from the app (`server.network`, kept in network.json in the config dir).
    #[arg(long, value_name = "tcp://IFACE[:PORT]", conflicts_with = "ephemeral")]
    listen: Option<String>,
    /// Local ctrl endpoint (ipc:// or tcp://127.0.0.1:port).
    #[arg(long, value_name = "ENDPOINT", requires = "data")]
    ctrl: Option<String>,
    /// Local data endpoint.
    #[arg(long, value_name = "ENDPOINT", requires = "ctrl")]
    data: Option<String>,
    /// Server key pair (generated when the network is on and it is missing; links to other
    /// rigs use it).
    #[arg(long, value_name = "PATH")]
    key_file: Option<PathBuf>,
    /// Authorized clients (created empty when the network is on and it is missing).
    #[arg(long, value_name = "PATH")]
    authorized: Option<PathBuf>,
    /// Rig name, shown by every client and advertised over mDNS while the network listens
    /// (default: ac2 on <hostname>).
    #[arg(long, value_name = "TEXT")]
    name: Option<String>,
    /// No mDNS at all: no advert while the network listens (clients then need the address;
    /// pairing is required either way) and no browse, so paired rigs are dialled at their
    /// saved addresses only and one that moves reads unreachable until paired again.
    #[arg(long)]
    no_mdns: bool,
    /// Hard upper bound of the system max level, dBFS RMS: `-10` or `-10dbfs`; clients lower
    /// the level in force at run time (and raise it up to this bound after a confirmation),
    /// kept in the rig settings.
    #[arg(long, value_name = "DBFS", default_value = "-10", allow_hyphen_values = true,
          value_parser = max_level)]
    max_level: f64,
    /// Rig settings: system max level, output labels, rig SPL meters, monitor at start
    /// (default rig.json in the ac2 config directory); an unreadable file is never
    /// overwritten.
    #[arg(long, value_name = "PATH")]
    settings: Option<PathBuf>,
    /// Where the rig SPL meters keep their logs (default: rig-logs in the ac2 data
    /// directory, ~/.local/share/ac2 on Linux).
    #[arg(long, value_name = "DIR")]
    rig_logs: Option<PathBuf>,
    /// Calibration store (default calibrations.json in the ac2 config directory,
    /// ~/.config/ac2 on Linux); an unreadable file is never overwritten.
    #[arg(long, value_name = "PATH")]
    cal_store: Option<PathBuf>,
    /// The plan library: one room plan per <name>.json (default: plans in the ac2 data
    /// directory, ~/.local/share/ac2 on Linux).
    #[arg(long, value_name = "DIR")]
    plans: Option<PathBuf>,
    /// Where measurements and traces are autosaved (default: autosave in the ac2 data
    /// directory, ~/.local/share/ac2 on Linux); the previous manifest is kept as
    /// <DIR>/session.prev.json.
    #[arg(long, value_name = "DIR")]
    autosave: Option<PathBuf>,
    /// Start empty: the autosave is not loaded but moved aside to <DIR>.unrestored.
    #[arg(long)]
    no_restore: bool,
    /// Keep measurements and traces in memory only.
    #[arg(long, conflicts_with_all = ["autosave", "no_restore"])]
    no_autosave: bool,
    /// Where raw capture files are recorded (default: recordings in the ac2 data directory,
    /// ~/.local/share/ac2 on Linux).
    #[arg(long, value_name = "DIR")]
    recordings: Option<PathBuf>,
    /// Keep nothing: a random rig id and no autosave, calibration store, rig settings,
    /// plans, rig logs or recordings; nothing read or written in the ac2 config and data
    /// directories. Holds no audio interface or store of the user's, so it takes no
    /// instance lock: it needs its own --ctrl/--data. Logs to ac2d-sim.log.
    #[arg(long, conflicts_with_all = STORES, conflicts_with = "listen", requires = "ctrl")]
    ephemeral: bool,
    /// Print the endpoints as bound on one stdout line, `ac2d: listening ctrl=… data=…`
    /// (a `tcp://127.0.0.1:0` request shows its real port).
    #[arg(long)]
    print_endpoints: bool,
    /// Stop in order when stdin reaches its end: for a parent holding a pipe on this
    /// process's stdin, whose exit (or crash) closes it.
    #[arg(long)]
    stop_on_stdin_eof: bool,
}

/// The simulated device's shape when any `--fake-*` option is given (each one not given
/// keeps its default), else none.
fn fake_shape(args: &Args) -> Option<FakeShape> {
    let given = args.fake_inputs.is_some()
        || args.fake_outputs.is_some()
        || args.fake_rate.is_some()
        || args.fake_period.is_some()
        || args.fake_ppm.is_some()
        || args.fake_signal.is_some();
    let d = FakeShape::default();
    given.then(|| FakeShape {
        inputs: args.fake_inputs.unwrap_or(d.inputs),
        outputs: args.fake_outputs.unwrap_or(d.outputs),
        sample_rate: args.fake_rate.unwrap_or(d.sample_rate),
        period: args.fake_period.unwrap_or(d.period),
        clock_ppm: args.fake_ppm.unwrap_or(d.clock_ppm),
        signal: args.fake_signal.unwrap_or(d.signal),
    })
}

/// A clock offset within ±1000 ppm, as far as any interface's crystal is off.
fn fake_ppm(v: &str) -> Result<f64, String> {
    match v.parse::<f64>() {
        Ok(p) if p.is_finite() && p.abs() <= 1000.0 => Ok(p),
        _ => Err(format!("not a clock offset within ±1000 ppm: {v}")),
    }
}

/// `-50` or `-50dbfs`.
fn max_level(v: &str) -> Result<f64, String> {
    let n = v.strip_suffix("dbfs").unwrap_or(v);
    n.parse().map_err(|_| format!("not a number of dBFS: {n}"))
}

fn main() -> ExitCode {
    let started = Instant::now();
    let args = Args::parse();
    let (listen, network) = match listen(&args) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("ac2d: {e}");
            return ExitCode::from(exit::SETUP);
        }
    };
    // First of all, so a second daemon leaves the log, the audio, the stores and the
    // sockets alone. What the lock guards is the user's audio interface and stores, which
    // every daemon but an ephemeral one uses whatever endpoints it listens on.
    let mut instance = if args.ephemeral {
        None
    } else {
        match Instance::lock(&ac2d::runtime_dir()) {
            Ok(i) => Some(i),
            Err(e @ LockError::Held(_)) => {
                eprintln!("ac2d: {e}");
                return ExitCode::from(exit::ANOTHER_RUNNING);
            }
            Err(e @ LockError::Io(..)) => {
                eprintln!("ac2d: {e}");
                return ExitCode::from(exit::SETUP);
            }
        }
    };
    // systemd sets JOURNAL_STREAM when stderr goes to the journal, which already keeps and
    // rotates the log; a second copy on disk would only grow.
    let file_dir = std::env::var_os("JOURNAL_STREAM")
        .is_none()
        .then(ac2_paths::log_dir);
    let log_name = if args.ephemeral { "ac2d-sim" } else { "ac2d" };
    // The audit trail has a file of its own under the journal too: the journal's rotation
    // and rate limits must not decide how long it lasts.
    let audit_dir = ac2_paths::log_dir();
    let audit = ac2_paths::log::AuditLog {
        dir: &audit_dir,
        target: ac2d::AUDIT_TARGET,
    };
    let (log_path, audit_path) =
        ac2_paths::log::init_with(file_dir.as_deref(), Some(audit), log_name);
    if let Some(path) = log_path {
        tracing::info!(
            "ac2d {}: logging to {}",
            env!("CARGO_PKG_VERSION"),
            path.display()
        );
    }
    if let Some(path) = audit_path {
        tracing::info!("audit trail in {}", path.display());
    }
    ac2_paths::log::install_panic_hook("ac2d");
    if args.no_mdns {
        tracing::info!(
            "mDNS off (--no-mdns): no advert and no browse; paired rigs are dialled at their \
             saved addresses only, and one that moved reads unreachable until paired again"
        );
    }
    if let (Some(i), Listen::Local { ctrl, data }) = (&instance, &listen) {
        i.clear_stale_sockets(&[ctrl, data]);
    }
    let backend = args.backend.unwrap_or_else(BackendChoice::platform);
    let shape = fake_shape(&args);
    let backends = match ac2d::backends_shaped(backend, shape) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("ac2d: {e}");
            return ExitCode::from(exit::SETUP);
        }
    };
    let config = config(&args, backends, listen, network);
    let handle = match Daemon::start(config) {
        Ok(h) => h,
        Err(e) => {
            eprintln!("ac2d: {e}");
            return ExitCode::from(exit::FATAL);
        }
    };
    // `ac2 daemon stop` reads this and sends SIGTERM (taskkill on Windows).
    // Beside it, where this daemon listens, for a starter whose own child lost the lock.
    if let Some(i) = &mut instance {
        if let Err(e) = i.write_pid() {
            tracing::warn!("cannot write {}: {e}", i.pid_file().display());
        }
        if let Err(e) = i.write_endpoints(handle.ctrl_endpoint(), handle.data_endpoint()) {
            tracing::warn!("cannot write {}: {e}", i.endpoints_file().display());
        }
    }
    if args.print_endpoints {
        println!(
            "{}",
            ac2d::instance::listening_line(handle.ctrl_endpoint(), handle.data_endpoint())
        );
    }
    let stopper = handle.stopper();
    // SIGINT, SIGTERM and SIGHUP (console close on Windows): orderly shutdown with fade-out.
    let on_signal = stopper.clone();
    if let Err(e) = ctrlc::set_handler(move || on_signal.stop()) {
        tracing::warn!("no signal handler: {e}");
    }
    if args.stop_on_stdin_eof
        && let Err(e) = stop_on_stdin_eof(stopper, started)
    {
        // Serving on would outlive the parent the flag ties this daemon to.
        tracing::error!("cannot watch stdin: {e}");
        handle.shutdown();
        return ExitCode::from(exit::FATAL);
    }
    let ended = handle.wait();
    drop(instance);
    match ended {
        Ended::Stopped => ExitCode::SUCCESS,
        Ended::Fatal(_) => ExitCode::from(exit::FATAL),
    }
}

/// The local endpoints and the network setting. A network port that cannot fit beside the
/// local endpoints is refused here, since no retry would ever bind it.
fn listen(args: &Args) -> Result<(Listen, NetworkChoice), String> {
    let local = match (&args.ctrl, &args.data) {
        (None, None) => Listen::default_local(),
        (Some(c), Some(d)) => Listen::Local {
            ctrl: c.clone(),
            data: d.clone(),
        },
        _ => return Err("give both --ctrl and --data".into()),
    };
    // A local pair that cannot be served is the command line's fault: refused here, before
    // the lock, the log or the audio.
    local
        .validate(&NetworkChoice::Off)
        .map_err(|e| e.to_string())?;
    let network = match &args.listen {
        // An ephemeral daemon keeps no key to serve a network with.
        None if args.ephemeral => NetworkChoice::Off,
        None => NetworkChoice::FromSettings {
            store: Some(ac2_paths::network_settings()),
        },
        Some(l) => {
            let l = NetListen::parse(l).map_err(|e| e.to_string())?;
            if let NetPort::Port(p) = l.port {
                ac2d::check_port(p).map_err(|e| e.to_string())?;
            }
            NetworkChoice::Fixed(l)
        }
    };
    Ok((local, network))
}

fn config(
    args: &Args,
    backends: Vec<Arc<dyn ac2_audio::Backend>>,
    listen: Listen,
    network: NetworkChoice,
) -> DaemonConfig {
    let mut config = DaemonConfig::new(Arc::clone(&backends[0]), listen, args.max_level);
    config.backends = backends;
    if let Some(name) = &args.name {
        config.name.clone_from(name);
    }
    config.systemd_notify = true;
    config.dmx = ac2d::DmxPorts::STANDARD;
    config.network = network;
    config.mdns = (!args.no_mdns).then(|| Mdns {
        options: ac2_discovery::Options::default(),
    });
    if args.ephemeral {
        // `DaemonConfig::new` keeps nothing: an ephemeral id, every store off and a session
        // directory of its own that goes with it.
        return config;
    }
    config.session_dir = Some(ac2_paths::session_dir());
    config.rtc_vouch = Some(ac2d::runtime_dir().join(ac2d::RTC_VOUCH_FILE));
    config.keys = Some(NetworkSecurity {
        server_key_file: args.key_file.clone().unwrap_or_else(ac2_paths::server_key),
        authorized_clients_file: args
            .authorized
            .clone()
            .unwrap_or_else(ac2_paths::authorized_clients),
    });
    config.rig_id = RigIdSource::File(ac2_paths::rig_id());
    config.cal_store = Some(args.cal_store.clone().unwrap_or_else(ac2_paths::cal_store));
    config.plan_dir = Some(args.plans.clone().unwrap_or_else(ac2_paths::plan_dir));
    config.rig_settings = Some(
        args.settings
            .clone()
            .unwrap_or_else(ac2_paths::rig_settings),
    );
    config.rig_logs = Some(args.rig_logs.clone().unwrap_or_else(ac2_paths::rig_log_dir));
    config.autosave = (!args.no_autosave).then(|| AutosaveConfig {
        dir: args
            .autosave
            .clone()
            .unwrap_or_else(ac2_paths::autosave_dir),
        restore: !args.no_restore,
    });
    config.recording_dir = Some(
        args.recordings
            .clone()
            .unwrap_or_else(ac2_paths::recording_dir),
    );
    config
}

/// Reads stdin to its end on a thread of its own, then stops the daemon in order: the
/// parent holding the pipe has let go or died.
fn stop_on_stdin_eof(stopper: Stopper, started: Instant) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name("ac2d-stdin".into())
        .spawn(move || {
            let mut buf = [0u8; 256];
            let mut stdin = std::io::stdin().lock();
            let why = loop {
                match stdin.read(&mut buf) {
                    Ok(0) => break "closed".to_owned(),
                    Ok(_) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(e) => break format!("unreadable ({e})"),
                }
            };
            let after = started.elapsed();
            if after < EARLY_EOF {
                tracing::error!(
                    "stdin {why} {} ms after start: --stop-on-stdin-eof is for a parent \
                     holding a pipe on stdin; stopping",
                    after.as_millis()
                );
            } else {
                tracing::info!("stdin {why}: stopping");
            }
            stopper.stop();
        })
        .map(drop)
}
