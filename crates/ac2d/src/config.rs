//! Daemon configuration: backend, transports, limits.

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::time::Duration;

use ac2_audio::Backend;

pub use crate::network::{NetBind, NetListen, NetPort, NetworkChoice};

/// How long after the daemon's start a stored stream that does not open is tried again:
/// long enough for a USB interface or a sound server that comes up after ac2d at boot.
/// Outputs never open unattended later than that.
pub const RESUME_WINDOW: Duration = Duration::from_secs(120);

/// Everything [`crate::Daemon::start`] needs.
#[derive(Clone)]
pub struct DaemonConfig {
    /// The audio backends offered, the default one (used when `stream.open` names none)
    /// first. Chosen explicitly by the caller: there is no default and no fallback (a fake
    /// device must never stand in for a missing real one). See [`crate::backends`].
    pub backends: Vec<Arc<dyn Backend>>,
    /// Where the local ctrl and data sockets listen, for the daemon's whole life.
    pub listen: Listen,
    /// Whether the network listener runs beside the local one, and where.
    pub network: NetworkChoice,
    /// The server key pair and authorized-clients files. The key is loaded when it exists
    /// (outgoing rig links use it with the network off too) and generated when the network
    /// first comes on; `None`: no keys at all (in-process daemons).
    pub keys: Option<NetworkSecurity>,
    /// The host's interfaces, read at each bind and while bound.
    pub interfaces: crate::network::Interfaces,
    /// Retry delays of a network that is not listening.
    pub net_retry: crate::network::Backoff,
    /// The hard upper bound of the system max level, dBFS RMS (0 dBFS = RMS of a full-scale
    /// sine). The level clients set at run time (`gen.ceiling`, kept in `rig_settings`)
    /// never exceeds it; requests above the level in force are refused, and the output path
    /// enforces the matching sample peak.
    pub max_level_dbfs: f64,
    /// Rig settings file (system max level, output labels); `None` keeps them in memory
    /// only, and the system max level starts as with no level stored: quiet when an output
    /// reaches hardware, else at `max_level_dbfs`.
    pub rig_settings: Option<PathBuf>,
    /// Where the rig's SPL meters keep their logs (in the session directory format, apart
    /// from the autosave so that no load, new session or set-aside autosave ends them);
    /// `None` keeps them in memory only.
    pub rig_logs: Option<PathBuf>,
    /// Stimulus lease expiry after the last refresh (Q6: 1.5 s).
    pub lease_expiry: Duration,
    /// How long after the start a stored stream that does not open is tried again (resume
    /// stream at start): [`RESUME_WINDOW`].
    pub resume_window: Duration,
    /// What session transfers may take: lifetime and the disk they spool to.
    pub transfers: crate::TransferLimits,
    /// State-event replay buffer.
    pub replay: ReplayLimits,
    /// Per-client request-id dedup window.
    pub dedup: DedupLimits,
    /// Most frames per second per topic, local and network alike: the packed frames
    /// (`docs/design/wire-slim.md`) keep a full tuning session at this rate within a Wi-Fi or
    /// VPN link.
    pub publish_fps: u32,
    /// Keepalive period (Q2: 250 ms).
    pub keepalive: Duration,
    /// Where `file.save` / `file.load` put sessions given by name, and where uploads are
    /// staged. `None`: a directory of the daemon's own under the system temp dir, removed
    /// when it stops.
    pub session_dir: Option<PathBuf>,
    /// Calibration store file (`docs/design/q7-calibration.md` §7); `None` keeps
    /// calibrations in memory only.
    pub cal_store: Option<PathBuf>,
    /// Autosave of the measurements and traces; `None` keeps them in memory only.
    pub autosave: Option<AutosaveConfig>,
    /// What reads a session manifest of an earlier format version, at the autosave's
    /// restore and at `file.load`: [`ac2_traces::session::upgrade::STEPS`], from the
    /// version the hosts last ran.
    pub session_upgrade: &'static ac2_traces::session::upgrade::Steps,
    /// Where raw capture files are written (`rec.start`) and found by name
    /// (`stream.replay`); unfinished ones found there at start are finished as
    /// interrupted. `None`: this daemon does not record.
    pub recording_dir: Option<PathBuf>,
    /// The plan library's directory (`plan.*`); `None` keeps plans in memory only.
    pub plan_dir: Option<PathBuf>,
    /// The rig's name, told every client at hello and advertised while the network listens; display
    /// only (default *ac2 on <hostname>*).
    pub name: String,
    /// Where the daemon's identity comes from, loaded at every start in every mode.
    pub rig_id: RigIdSource,
    /// mDNS: the advert while the network listens, and the browse that follows paired rigs
    /// to new addresses. `None`: no mDNS at all.
    pub mdns: Option<Mdns>,
    /// Local time of day, which decides each band-meter second's day or night limits.
    pub local_clock: LocalClock,
    /// Tell systemd when the daemon serves, ping its watchdog from the control loop and say
    /// when it stops (`ac2_paths::notify`; nothing without `NOTIFY_SOCKET`). Only the `ac2d`
    /// program: a daemon run inside another process (a test) must not ping for its unit.
    pub systemd_notify: bool,
    /// Where the system clock's status comes from.
    pub system_clock: SystemClockSource,
    /// Where the host's RTC is read.
    pub rtc: RtcSource,
    /// Where the boot's id comes from.
    pub boot_id: BootIdSource,
    /// The wall clock the meters stamp their seconds with and judge the clock's trust by.
    pub wall_clock: WallClockSource,
    /// Where the RTC's vouch for the wall clock is kept for a daemon started again on the
    /// same boot (`crate::hostclock`): a file in the runtime directory, which a reboot
    /// clears. `None`: kept in memory only, and a daemon started again compares afresh.
    pub rtc_vouch: Option<PathBuf>,
    /// The DMX outputs' UDP addresses: [`crate::DmxPorts::STANDARD`] for the `ac2d`
    /// program; [`Self::new`] gives the loopback ones, so that a daemon run inside a test
    /// never takes the host's Art-Net port or sends past it.
    pub dmx: crate::DmxPorts,
}

/// Where the daemon reads its system clock's status (`docs/design/multi-rig.md` §4).
#[derive(Clone, Debug, Default)]
pub enum SystemClockSource {
    /// What the OS states (`adjtimex` on Linux, nothing elsewhere).
    #[default]
    Os,
    /// A status stated by whoever started the daemon: a test of a rig whose clock is synced
    /// or not, whatever the machine running it says.
    Stated(ac2_proto::model::SystemClock),
    /// A status whoever started the daemon changes while it runs: a test of a clock that
    /// becomes synchronised (or loses it) mid-run. Read as the OS's is, every few seconds.
    Settable(SettableClock),
}

/// A system clock status shared with the daemon, so a test can change it.
#[derive(Clone, Debug)]
pub struct SettableClock(Arc<std::sync::Mutex<ac2_proto::model::SystemClock>>);

impl SettableClock {
    /// A status of `c`.
    pub fn new(c: ac2_proto::model::SystemClock) -> Self {
        Self(Arc::new(std::sync::Mutex::new(c)))
    }

    /// The daemon reads `c` from its next reading on.
    pub fn set(&self, c: ac2_proto::model::SystemClock) {
        *self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = c;
    }

    fn get(&self) -> ac2_proto::model::SystemClock {
        *self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl SystemClockSource {
    /// The status now.
    pub(crate) fn read(&self) -> ac2_proto::model::SystemClock {
        match self {
            Self::Os => crate::sysclock::read(),
            Self::Stated(c) => *c,
            Self::Settable(c) => c.get(),
        }
    }
}

/// Where the daemon reads the host's RTC (`crate::rtc`).
#[derive(Clone, Debug, Default)]
pub enum RtcSource {
    /// The OS's: `/sys/class/rtc` on Linux; elsewhere none is read.
    #[default]
    Os,
    /// A tree shaped as `/sys/class/rtc` (`rtc<N>/since_epoch`) at this path, on any OS: a
    /// test of a host whose RTC agrees, disagrees, lost power or is absent.
    Tree(PathBuf),
    /// Test-facing: an RTC that keeps the daemon's wall clock's time, a stated offset and
    /// rate apart ([`crate::FollowingRtc`]).
    Following(crate::FollowingRtc),
}

impl RtcSource {
    /// The RTC now, against the system clock at `wall_ns`.
    pub(crate) fn read(&self, wall_ns: u64) -> crate::rtc::RtcReading {
        match self {
            Self::Os => crate::rtc::read_os(wall_ns),
            Self::Tree(root) => crate::rtc::read_tree(root, wall_ns),
            Self::Following(rtc) => rtc.read(wall_ns),
        }
    }
}

/// Where the daemon takes the boot's id from: a log's run compares its boot clock with an
/// earlier process's only on the same boot.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum BootIdSource {
    /// The kernel's on Linux; elsewhere one made per process.
    #[default]
    Os,
    /// An id stated by whoever started the daemon: a test of a restart after a reboot.
    Stated(String),
}

/// The wall clock the meters read: the OS's, or the OS's shifted by an amount a test sets
/// and changes while the daemon runs (a host whose clock is off, or stepped).
#[derive(Clone, Debug, Default)]
pub enum WallClockSource {
    /// The OS's system clock.
    #[default]
    Os,
    /// The OS's shifted by [`WallShift`].
    Shifted(WallShift),
}

/// How far a shifted wall clock is from the OS's, ms; shared, so a test can step it.
#[derive(Clone, Debug, Default)]
pub struct WallShift(Arc<AtomicI64>);

impl WallShift {
    /// A shift of `ms`.
    pub fn new(ms: i64) -> Self {
        Self(Arc::new(AtomicI64::new(ms)))
    }

    /// Steps the clock to `ms` from the OS's.
    pub fn set_ms(&self, ms: i64) {
        self.0.store(ms, Ordering::SeqCst);
    }

    fn ms(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }
}

impl WallClockSource {
    /// `os_ns` (an OS wall time, ns since the Unix epoch) on this clock.
    pub(crate) fn of(&self, os_ns: u64) -> u64 {
        match self {
            Self::Os => os_ns,
            Self::Shifted(s) => os_ns.saturating_add_signed(s.ms().saturating_mul(1_000_000)),
        }
    }

    /// Now on this clock, ns since the Unix epoch.
    pub(crate) fn now_ns(&self) -> u64 {
        self.of(crate::util::wall_ns())
    }
}

/// How the daemon tells the local time of day from its wall clock: the band meter's day
/// (07–22) and night (22–07) limits follow local time (`docs/design/band-leq.md`, *Day
/// and night*).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum LocalClock {
    /// The host's time zone rules (daylight saving included).
    #[default]
    Host,
    /// A fixed offset east of UTC: a rig whose host keeps UTC, and tests that place the
    /// daemon at a chosen time of day.
    FixedOffset {
        /// Seconds east of UTC (−18 h … +18 h).
        east_s: i32,
    },
}

impl LocalClock {
    /// The zone's offset from UTC in force at the wall time `wall_ns` (Unix ns), s east.
    pub fn offset_s(self, wall_ns: u64) -> i32 {
        match self {
            LocalClock::Host => {
                use chrono::{Offset, TimeZone};
                let secs = i64::try_from(wall_ns / 1_000_000_000).unwrap_or(i64::MAX);
                match chrono::Local.timestamp_opt(secs, 0) {
                    chrono::LocalResult::Single(t) | chrono::LocalResult::Ambiguous(t, _) => {
                        t.offset().fix().local_minus_utc()
                    }
                    chrono::LocalResult::None => 0,
                }
            }
            LocalClock::FixedOffset { east_s } => east_s,
        }
    }

    /// Seconds since local midnight of the wall time `wall_ns` (Unix ns).
    pub fn seconds_of_day(self, wall_ns: u64) -> u32 {
        let secs = i64::try_from(wall_ns / 1_000_000_000).unwrap_or(i64::MAX);
        match self {
            LocalClock::Host => {
                use chrono::{TimeZone, Timelike};
                match chrono::Local.timestamp_opt(secs, 0) {
                    chrono::LocalResult::Single(t) | chrono::LocalResult::Ambiguous(t, _) => {
                        t.num_seconds_from_midnight()
                    }
                    // A Unix instant always has a local time; UTC if the zone says not.
                    chrono::LocalResult::None => secs.rem_euclid(86_400) as u32,
                }
            }
            LocalClock::FixedOffset { east_s } => {
                (secs + i64::from(east_s)).rem_euclid(86_400) as u32
            }
        }
    }
}

/// Where the daemon autosaves, and whether it loads that autosave when it starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutosaveConfig {
    /// The autosave (a session directory); the previous manifest stays inside it
    /// (`session.prev.json`), set-aside copies live beside it (`<dir>.damaged`, …).
    pub dir: PathBuf,
    /// Load the autosave at start (disarmed, as `file.load`). `false` moves it aside to
    /// `<dir>.unrestored` (an older one kept: then `<dir>.unrestored-<time>`) and starts empty.
    pub restore: bool,
}

/// Where a daemon's [`RigId`](ac2_proto::units::RigId) comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RigIdSource {
    /// Kept in this file (`ac2_paths::rig_id`): made if absent, set aside and made anew if
    /// unreadable.
    File(PathBuf),
    /// Random per start: a daemon of which nothing persists (the simulated rig, tests).
    Ephemeral,
}

/// The daemon's mDNS. The advert names the rig ([`DaemonConfig::name`]) and its key
/// fingerprint; it never grants anything (clients still need a pinned key and an entry in
/// the authorized-clients file).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mdns {
    /// mDNS port and interfaces (tests confine it to loopback).
    pub options: ac2_discovery::Options,
    /// Advertise while the network listens (`--no-mdns` clears it; the browse that follows
    /// paired rigs runs either way).
    pub advertise: bool,
}

impl fmt::Debug for DaemonConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DaemonConfig")
            .field(
                "backends",
                &self.backends.iter().map(|b| b.kind()).collect::<Vec<_>>(),
            )
            .field("listen", &self.listen)
            .field("network", &self.network)
            .field("keys", &self.keys)
            .field("net_retry", &self.net_retry)
            .field("max_level_dbfs", &self.max_level_dbfs)
            .field("rig_settings", &self.rig_settings)
            .field("rig_logs", &self.rig_logs)
            .field("lease_expiry", &self.lease_expiry)
            .field("resume_window", &self.resume_window)
            .field("transfers", &self.transfers)
            .field("replay", &self.replay)
            .field("dedup", &self.dedup)
            .field("publish_fps", &self.publish_fps)
            .field("keepalive", &self.keepalive)
            .field("session_dir", &self.session_dir)
            .field("cal_store", &self.cal_store)
            .field("autosave", &self.autosave)
            .field("recording_dir", &self.recording_dir)
            .field("plan_dir", &self.plan_dir)
            .field("name", &self.name)
            .field("rig_id", &self.rig_id)
            .field("mdns", &self.mdns)
            .field("local_clock", &self.local_clock)
            .field("system_clock", &self.system_clock)
            .field("systemd_notify", &self.systemd_notify)
            .field("dmx", &self.dmx)
            .finish()
    }
}

impl DaemonConfig {
    /// Default [`Self::publish_fps`]: the display refresh the UI interpolates to.
    pub const PUBLISH_FPS: u32 = 60;

    /// Default limits (Q2/Q5/Q6) for `backend` (the only one offered) listening on
    /// `listen`, with a global maximum of `max_level_dbfs`; an [`RigIdSource::Ephemeral`]
    /// id, which a daemon that keeps state sets to its file.
    pub fn new(backend: Arc<dyn Backend>, listen: Listen, max_level_dbfs: f64) -> Self {
        Self {
            backends: vec![backend],
            listen,
            network: NetworkChoice::Off,
            keys: None,
            interfaces: crate::network::Interfaces::host(),
            net_retry: crate::network::Backoff::default(),
            max_level_dbfs,
            rig_settings: None,
            rig_logs: None,
            lease_expiry: Duration::from_millis(1500),
            resume_window: RESUME_WINDOW,
            transfers: crate::TransferLimits::default(),
            replay: ReplayLimits::default(),
            dedup: DedupLimits::default(),
            publish_fps: Self::PUBLISH_FPS,
            keepalive: Duration::from_millis(250),
            session_dir: None,
            cal_store: None,
            autosave: None,
            session_upgrade: &ac2_traces::session::upgrade::STEPS,
            recording_dir: None,
            plan_dir: None,
            name: ac2_discovery::default_rig_name(),
            rig_id: RigIdSource::Ephemeral,
            mdns: None,
            local_clock: LocalClock::Host,
            systemd_notify: false,
            system_clock: SystemClockSource::Os,
            rtc: RtcSource::Os,
            boot_id: BootIdSource::Os,
            wall_clock: WallClockSource::Os,
            rtc_vouch: None,
            dmx: crate::DmxPorts::LOOPBACK,
        }
    }
}

/// Replay buffer bounds (Q5 decision 5a): whichever holds fewer events wins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReplayLimits {
    /// Most events kept.
    pub events: usize,
    /// Oldest event age kept.
    pub age: Duration,
}

impl Default for ReplayLimits {
    fn default() -> Self {
        Self {
            events: 1024,
            age: Duration::from_secs(60),
        }
    }
}

/// Request-id dedup window per client.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DedupLimits {
    /// Most ids remembered per client.
    pub ids: usize,
    /// How long an id is remembered.
    pub age: Duration,
}

impl Default for DedupLimits {
    fn default() -> Self {
        Self {
            ids: 256,
            age: Duration::from_secs(30),
        }
    }
}

/// The local transport.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Listen {
    /// In-process only (`inproc://<name>/ctrl`, `…/data`), for a daemon inside a test.
    /// Clients must use [`crate::Handle::context`].
    Inproc {
        /// Unique name within the process.
        name: String,
    },
    /// Local machine only: `ipc://` endpoints, on every OS. No authentication: the socket
    /// directory, which only this user may enter, is the trust boundary.
    Local {
        /// Ctrl (ROUTER) endpoint.
        ctrl: String,
        /// Data (ROUTER) endpoint.
        data: String,
    },
}

impl Listen {
    /// A local pair apart from the user's daemon's, for a daemon that keeps nothing (a test,
    /// a simulated rig): socket files named by process and count in one directory of this
    /// user's under the temp directory, which on Windows lies under the profile as the
    /// socket directory must. The daemon removes its socket files when it stops, so the
    /// directory is all that stays.
    pub fn apart() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let user = std::env::var("USER")
            .or_else(|_| std::env::var("USERNAME"))
            .unwrap_or_else(|_| "user".to_owned());
        let dir = std::env::temp_dir().join(format!("ac2-apart-{user}"));
        let name = format!(
            "{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let sock =
            |end: &str| format!("ipc://{}", dir.join(format!("{name}-{end}.sock")).display());
        Self::Local {
            ctrl: sock("ctrl"),
            data: sock("data"),
        }
    }
}

/// Key files of the network.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetworkSecurity {
    /// Server CURVE key pair; generated on first run (atomic write, 0600 on Unix).
    pub server_key_file: PathBuf,
    /// Authorized client keys (`<name> <Z85 key>` per line); created empty if missing.
    pub authorized_clients_file: PathBuf,
}

/// A transport configuration that cannot be served.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListenError(pub String);

impl fmt::Display for ListenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ListenError {}

/// The network's default ctrl port; data is + 1.
pub const DEFAULT_PORT: u16 = 47_820;

/// Per-user directory of the local daemon's sockets, lock and pid file (the same rule as
/// `ac2-client`, one function).
pub use ac2_paths::runtime_dir;

/// The pid file of the local daemon, in [`runtime_dir`].
pub fn pid_file() -> PathBuf {
    runtime_dir().join("ac2d.pid")
}

pub(crate) fn tcp_host_port(endpoint: &str) -> Option<(&str, &str)> {
    let rest = endpoint.strip_prefix("tcp://")?;
    if let Some(v6) = rest.strip_prefix('[') {
        let (host, tail) = v6.split_once(']')?;
        let port = tail.strip_prefix(':')?;
        Some((host, port))
    } else {
        rest.rsplit_once(':')
    }
}

impl Listen {
    /// The default local endpoints, on every OS: `ipc://<runtime dir>/ctrl.sock` and
    /// `data.sock`, reachable only through a directory closed to other users
    /// ([`ac2_paths::socket_dir`]).
    pub fn default_local() -> Self {
        let dir = runtime_dir();
        Self::Local {
            ctrl: format!("ipc://{}", dir.join("ctrl.sock").display()),
            data: format!("ipc://{}", dir.join("data.sock").display()),
        }
    }

    /// Checks that the endpoints are local (`ipc://`, with a path the socket address holds)
    /// and that a fixed `network` port is one ([`crate::network::check_port`]). Loopback TCP
    /// is no local endpoint: any process on the host could reach it as the operator.
    pub fn validate(&self, network: &NetworkChoice) -> Result<(), ListenError> {
        if let NetworkChoice::Fixed(NetListen {
            port: NetPort::Port(p),
            ..
        }) = network
        {
            crate::network::check_port(*p)?;
        }
        match self {
            Self::Inproc { name } => {
                if name.is_empty() || name.contains('\0') {
                    return Err(ListenError("inproc name must be non-empty".into()));
                }
            }
            Self::Local { ctrl, data } => {
                for e in [ctrl, data] {
                    if !e.starts_with("ipc://") {
                        return Err(ListenError(format!(
                            "{e}: the local pair serves only ipc://, whose directory only this \
                             user may enter; TCP is the network's (CURVE)"
                        )));
                    }
                    ac2_paths::socket_dir::check_path(e).map_err(|e| ListenError(e.to_string()))?;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_local_pair_is_ipc_only() {
        let ok = Listen::Local {
            ctrl: "ipc:///tmp/x/ctrl.sock".into(),
            data: "ipc:///tmp/x/data.sock".into(),
        };
        assert!(ok.validate(&NetworkChoice::Off).is_ok());
        for tcp in [
            "tcp://127.0.0.1:1",
            "tcp://[::1]:1",
            "tcp://localhost:1",
            "tcp://0.0.0.0:1",
        ] {
            let bad = Listen::Local {
                ctrl: tcp.into(),
                data: "ipc:///tmp/x/data.sock".into(),
            };
            let e = bad.validate(&NetworkChoice::Off).expect_err("refused");
            assert!(e.0.contains("only ipc://"), "{e}");
        }
    }

    #[test]
    fn a_local_socket_path_the_address_cannot_hold_is_refused() {
        let long = format!(
            "ipc:///{}/ctrl.sock",
            "d".repeat(ac2_paths::socket_dir::MAX_SOCKET_PATH)
        );
        let l = Listen::Local {
            ctrl: long,
            data: "ipc:///tmp/x/data.sock".into(),
        };
        let e = l.validate(&NetworkChoice::Off).expect_err("refused");
        assert!(e.0.contains("bytes"), "{e}");
    }

    #[test]
    fn a_fixed_network_port_needs_room_for_data() {
        let local = Listen::default_local();
        let at = |port| {
            NetworkChoice::Fixed(NetListen {
                bind: NetBind::All,
                port: NetPort::Port(port),
            })
        };
        assert!(local.validate(&at(DEFAULT_PORT)).is_ok());
        assert!(local.validate(&at(0)).is_err());
        assert!(local.validate(&at(u16::MAX)).is_err());
    }

    /// Clients find the daemon where it listens without asking it: both sides must agree.
    #[test]
    fn the_daemons_endpoints_are_the_clients() {
        assert_eq!(DEFAULT_PORT, ac2_client::endpoint::DEFAULT_PORT);
        let ours = Listen::default_local();
        let theirs = ac2_client::Endpoints::local();
        assert_eq!(
            ours,
            Listen::Local {
                ctrl: theirs.ctrl,
                data: theirs.data
            }
        );
    }
}
