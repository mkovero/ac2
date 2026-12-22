//! Where ac2 keeps its files, shared by the daemon, the CLI and the UI so that every
//! program agrees on one location per kind of file.
//!
//! Two platform-native directories (via `directories::ProjectDirs`):
//!
//! | | Linux | macOS | Windows |
//! |---|---|---|---|
//! | config ([`config_dir`]) | `~/.config/ac2` | `~/Library/Application Support/ac2` | `%APPDATA%\ac2\config` |
//! | data ([`data_dir`]) | `~/.local/share/ac2` | `~/Library/Application Support/ac2` | `%APPDATA%\ac2\data` |
//! | logs ([`log_dir`]) | `~/.local/state/ac2` | `~/Library/Logs/ac2` | `%LOCALAPPDATA%\ac2\logs` |
//!
//! Config holds what belongs to this machine and user: the calibration store (it describes
//! the hardware, not a show), UI preferences, key bindings, the daemon's network keys. Data
//! holds the operator's documents: saved sessions and the daemon's autosave. `XDG_CONFIG_HOME` / `XDG_DATA_HOME` are
//! honoured on Linux; `AC2_CONFIG_DIR` and `AC2_SESSION_DIR` override for tests and
//! unusual setups.
//!
//! Logs are neither: they are disposable diagnostics of this machine, so each OS's own log
//! location ([`log_dir`]). With the `log` feature, [`log`] installs the shared tracing
//! subscriber (stderr plus a per-program file there).
// The exceptions ask the OS for this process's user (`socket_dir`, Unix), for a file
// system's free space (`free_space`) and whether a process runs (`process`).
#![deny(unsafe_code)]

mod free_space;
#[cfg(feature = "log")]
pub mod log;
pub mod notify;
pub mod process;
pub mod socket_dir;

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

pub use free_space::free_space;

fn project() -> Option<directories::ProjectDirs> {
    directories::ProjectDirs::from("", "", "ac2")
}

fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
}

/// Per-user configuration directory: `$AC2_CONFIG_DIR`, else the platform config directory
/// (table above). Without a home directory: `./ac2-config`.
pub fn config_dir() -> PathBuf {
    env_dir("AC2_CONFIG_DIR").unwrap_or_else(|| {
        project().map_or_else(
            || PathBuf::from("ac2-config"),
            |d| d.config_dir().to_path_buf(),
        )
    })
}

/// Per-user directory of the local daemon's sockets, instance lock, pid and endpoints
/// files: `$AC2_RUNTIME_DIR`; else on Windows `%LOCALAPPDATA%\ac2\run`, under the profile
/// whose ACL closes it to other users ([`socket_dir`]) and short, since a socket path holds
/// at most [`socket_dir::MAX_SOCKET_PATH`] bytes; else `$XDG_RUNTIME_DIR/ac2`; else
/// `<temp>/ac2-<user>`.
pub fn runtime_dir() -> PathBuf {
    if let Some(d) = env_dir("AC2_RUNTIME_DIR") {
        return d;
    }
    #[cfg(windows)]
    if let Some(b) = directories::BaseDirs::new() {
        return b.data_local_dir().join("ac2").join("run");
    }
    #[cfg(not(windows))]
    if let Some(d) = env_dir("XDG_RUNTIME_DIR") {
        return d.join("ac2");
    }
    let user = std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_else(|_| "user".to_owned());
    std::env::temp_dir().join(format!("ac2-{user}"))
}

/// Per-user data directory (table above). Without a home directory: `./ac2-data`.
pub fn data_dir() -> PathBuf {
    project().map_or_else(|| PathBuf::from("ac2-data"), |d| d.data_dir().to_path_buf())
}

/// Per-user log directory: `$AC2_LOG_DIR`, else the platform's place for logs (table above).
/// XDG puts logs under state (`$XDG_STATE_HOME`), not data, because they are not documents
/// worth backing up; macOS Console.app lists `~/Library/Logs`; Windows keeps logs out of the
/// roaming profile, in `%LOCALAPPDATA%`. Without a home directory: `./ac2-logs`.
pub fn log_dir() -> PathBuf {
    env_dir("AC2_LOG_DIR").unwrap_or_else(|| {
        directories::BaseDirs::new()
            .map_or_else(|| PathBuf::from("ac2-logs"), |b| platform_log_dir(&b))
    })
}

#[cfg(target_os = "macos")]
fn platform_log_dir(b: &directories::BaseDirs) -> PathBuf {
    b.home_dir().join("Library").join("Logs").join("ac2")
}

#[cfg(windows)]
fn platform_log_dir(b: &directories::BaseDirs) -> PathBuf {
    b.data_local_dir().join("ac2").join("logs")
}

#[cfg(not(any(target_os = "macos", windows)))]
fn platform_log_dir(b: &directories::BaseDirs) -> PathBuf {
    b.state_dir()
        .map_or_else(
            || b.home_dir().join(".local").join("state"),
            Path::to_path_buf,
        )
        .join("ac2")
}

/// The daemon's calibration store: `<config>/calibrations.json`.
pub fn cal_store() -> PathBuf {
    config_dir().join("calibrations.json")
}

/// The daemon's identity, which apps key a rig by: `<config>/rig-id`.
pub fn rig_id() -> PathBuf {
    config_dir().join("rig-id")
}

/// The daemon's rig settings (system max level, output labels): `<config>/rig.json`.
pub fn rig_settings() -> PathBuf {
    config_dir().join("rig.json")
}

/// The daemon's rig SPL meters' logs (a session directory holding only them, apart from
/// the autosave so that loading a session never ends them): `<data>/rig-logs`.
pub fn rig_log_dir() -> PathBuf {
    data_dir().join("rig-logs")
}

/// Saved sessions: `$AC2_SESSION_DIR`, else `<data>/sessions`.
pub fn session_dir() -> PathBuf {
    env_dir("AC2_SESSION_DIR").unwrap_or_else(|| data_dir().join("sessions"))
}

/// The daemon's autosave of measurements and traces (a session directory; its backup
/// `autosave.prev` beside it): `<data>/autosave`.
pub fn autosave_dir() -> PathBuf {
    data_dir().join("autosave")
}

/// The daemon's plan library (room plans, `<name>.json` each): `<data>/plans`.
pub fn plan_dir() -> PathBuf {
    data_dir().join("plans")
}

/// The daemon's raw capture files (`<name>.wav` + `<name>.ac2rec.json`):
/// `<data>/recordings`.
pub fn recording_dir() -> PathBuf {
    data_dir().join("recordings")
}

/// The daemon's network setting (on or off, interface, port): `<config>/network.json`.
pub fn network_settings() -> PathBuf {
    config_dir().join("network.json")
}

/// The daemon's CURVE key pair (created when the network is first turned on):
/// `<config>/server.key`.
pub fn server_key() -> PathBuf {
    config_dir().join("server.key")
}

/// The clients the daemon accepts over the network: `<config>/authorized_clients`.
pub fn authorized_clients() -> PathBuf {
    config_dir().join("authorized_clients")
}

/// A client's own CURVE key pair and the daemon keys it pinned (`ac2 auth pair`):
/// `<config>/keys/`.
pub fn client_key_dir() -> PathBuf {
    config_dir().join("keys")
}

/// The desktop UI's preferences (remembered stimulus outputs): `<config>/ui.toml`.
pub fn ui_prefs() -> PathBuf {
    config_dir().join("ui.toml")
}

/// The desktop UI's key binding overrides: `<config>/keys.toml`.
pub fn keymap() -> PathBuf {
    config_dir().join("keys.toml")
}

/// Writes `contents` to `path` atomically, creating the directory: a temporary file in the
/// same directory, flushed and synced, renamed over `path`, the directory synced. A crash
/// leaves the old file or the new one, never a mix. The file is owner-only on Unix.
pub fn write_private_atomic(path: &Path, contents: &[u8]) -> io::Result<()> {
    write_atomic_mode(path, contents, true)
}

/// As [`write_private_atomic`], readable by others as the umask allows (public keys).
pub fn write_atomic(path: &Path, contents: &[u8]) -> io::Result<()> {
    write_atomic_mode(path, contents, false)
}

fn write_atomic_mode(path: &Path, contents: &[u8], private: bool) -> io::Result<()> {
    let dir = match path.parent() {
        Some(d) if !d.as_os_str().is_empty() => d,
        _ => Path::new("."),
    };
    fs::create_dir_all(dir)?;
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no file name"))?;
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    #[cfg(not(unix))]
    let _ = private;
    // A temporary file left by a power cut mid-write may hold the name this process would
    // take next (a host that boots the same way every night gets the same pid): the next
    // free name is taken, and a file this call did not create is never removed or reused.
    let mut tries = 0;
    let (tmp, mut f) = loop {
        let tmp = dir.join(format!(
            ".{}.tmp-{}-{}",
            name.to_string_lossy(),
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        match opts.open(&tmp) {
            Ok(f) => break (tmp, f),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && tries < 64 => tries += 1,
            Err(e) => return Err(e),
        }
    };
    let written = (|| {
        f.write_all(contents)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written?;
    sync_dir(dir)
}

/// Writes `contents` to `path`, a file that must not exist yet: `AlreadyExists` leaves what
/// is there as it was. A write that fails part way leaves no file.
pub fn write_new(path: &Path, contents: &[u8]) -> io::Result<()> {
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    let written = f.write_all(contents).and_then(|()| f.sync_all());
    drop(f);
    if written.is_err() {
        let _ = fs::remove_file(path);
    }
    written
}

/// `path`, or where that name is taken the first free one beside it: `Run 1 (2).csv`,
/// `Run 1 (3).csv`…
pub fn free_path(path: &Path) -> PathBuf {
    let taken = |p: &Path| p.symlink_metadata().is_ok();
    let part = |s: Option<&std::ffi::OsStr>| s.unwrap_or_default().to_string_lossy().into_owned();
    let stem = part(path.file_stem());
    let ext = path
        .extension()
        .map_or_else(String::new, |e| format!(".{}", e.to_string_lossy()));
    let mut to = path.to_owned();
    let mut n = 2;
    while taken(&to) {
        to = path.with_file_name(format!("{stem} ({n}){ext}"));
        n += 1;
    }
    to
}

/// Syncs directory `dir`, so that a rename or a new file in it survives a power cut.
/// Nothing on Windows, where directories cannot be opened for sync (NTFS journals them).
pub fn sync_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    fs::File::open(dir)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

/// Moves a damaged file out of the way, keeping it for inspection: to
/// `<name>.damaged-<unix seconds>` beside it (`-2`, `-3`… when taken), the directory synced.
/// Returns where it went.
pub fn set_aside_damaged(path: &Path) -> io::Result<PathBuf> {
    set_aside_as(path, "damaged")
}

/// Moves a file out of the way, keeping it, as [`set_aside_damaged`] but to
/// `<name>.<tag>-<unix seconds>`: `tag` says why (`v2` for a file of format version 2).
pub fn set_aside_as(path: &Path, tag: &str) -> io::Result<PathBuf> {
    let name = file_name(path)?;
    let dir = path.parent().unwrap_or(Path::new(""));
    set_aside_into(path, dir, &name, tag)
}

/// Moves `path` into directory `into` as `<name>.<tag>-<unix seconds>` (`-2`, `-3`… when
/// taken: an earlier file set aside is never replaced), both directories synced. Returns
/// where it went.
pub fn set_aside_into(path: &Path, into: &Path, name: &str, tag: &str) -> io::Result<PathBuf> {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let mut to = into.join(format!("{name}.{tag}-{t}"));
    let mut n = 2;
    while to.exists() {
        to = into.join(format!("{name}.{tag}-{t}-{n}"));
        n += 1;
    }
    fs::rename(path, &to)?;
    // The file is moved either way; a failed sync only risks the rename being undone by
    // another power cut, which the next start sets aside again.
    for d in [Some(into), path.parent()].into_iter().flatten() {
        if !d.as_os_str().is_empty() {
            let _ = sync_dir(d);
        }
    }
    Ok(to)
}

/// Whether file name `name` is one [`set_aside_as`] gives (`damaged`, `unnamed`, `ended`
/// or `v<version>`): a directory swept of files it no longer names keeps these, kept for
/// the operator.
pub fn is_set_aside(name: &str) -> bool {
    let Some((_, tail)) = name.rsplit_once('.') else {
        return false;
    };
    let Some((tag, stamp)) = tail.split_once('-') else {
        return false;
    };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let tag_ok =
        matches!(tag, "damaged" | "unnamed" | "ended") || tag.strip_prefix('v').is_some_and(digits);
    let stamp_ok = match stamp.split_once('-') {
        Some((t, n)) => digits(t) && digits(n),
        None => digits(stamp),
    };
    tag_ok && stamp_ok
}

fn file_name(path: &Path) -> io::Result<String> {
    Ok(path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no file name"))?
        .to_string_lossy()
        .into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Temporary files left by a power cut under the names this process would take next
    /// (the same pid after an identical boot): the write takes a free name and leaves them.
    #[test]
    fn a_stale_temporary_file_is_left_and_another_name_taken() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("rig.json");
        let pid = std::process::id();
        let stale: Vec<_> = (0..4)
            .map(|n| dir.path().join(format!(".rig.json.tmp-{pid}-{n}")))
            .collect();
        for (n, p) in stale.iter().enumerate() {
            fs::write(p, format!("stale {n}")).expect("stale");
        }
        write_private_atomic(&path, b"new").expect("write");
        assert_eq!(fs::read(&path).expect("read"), b"new");
        for (n, p) in stale.iter().enumerate() {
            assert_eq!(fs::read_to_string(p).expect("left"), format!("stale {n}"));
        }
        assert_eq!(
            fs::read_dir(dir.path()).expect("dir").count(),
            stale.len() + 1
        );
    }

    #[test]
    fn a_new_file_never_replaces_one_and_a_free_name_is_counted_up() {
        let dir = tempfile::tempdir().expect("tempdir");
        let p = dir.path().join("Run 1.csv");
        for (n, name) in ["Run 1.csv", "Run 1 (2).csv", "Run 1 (3).csv"]
            .iter()
            .enumerate()
        {
            let free = free_path(&p);
            assert_eq!(free, dir.path().join(name));
            write_new(&free, &[n as u8]).expect("new");
        }
        let e = write_new(&p, b"other").expect_err("taken");
        assert_eq!(e.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&p).expect("read"), [0]);
    }

    #[test]
    fn a_damaged_file_is_set_aside_with_a_time_and_never_replaced() {
        let dir = tempfile::tempdir().expect("tempdir");
        let p = dir.path().join("rig.json");
        fs::write(&p, b"{").expect("write");
        let a = set_aside_damaged(&p).expect("aside");
        assert!(!p.exists());
        let name = a.file_name().expect("name").to_string_lossy().into_owned();
        assert!(name.starts_with("rig.json.damaged-"), "{name}");
        fs::write(&p, b"[").expect("write");
        let b = set_aside_damaged(&p).expect("aside");
        assert_ne!(a, b);
        assert_eq!(fs::read(&a).expect("first"), b"{");
        assert_eq!(fs::read(&b).expect("second"), b"[");
    }

    #[test]
    fn set_aside_names_are_told_apart() {
        for n in [
            "4-5.csv.damaged-1795646484",
            "4-5.csv.damaged-1795646484-2",
            "spl_4-5.csv.v2-1795646484",
            "spl_4-5.csv.unnamed-1795646484",
            "spl_4-5.csv.ended-1795646484-3",
        ] {
            assert!(is_set_aside(n), "{n}");
        }
        for n in [
            "4-5.csv",
            "4-5.bands.csv",
            "4-5.csv.mark",
            ".convert-abc",
            "x.vx-1",
            "x.damaged-",
            "x.damaged-1-",
            "x.unnamed-",
            "x.ending-1",
        ] {
            assert!(!is_set_aside(n), "{n}");
        }
    }

    #[test]
    fn files_live_in_their_directories() {
        let c = config_dir();
        assert_eq!(cal_store(), c.join("calibrations.json"));
        assert_eq!(ui_prefs(), c.join("ui.toml"));
        assert_eq!(keymap(), c.join("keys.toml"));
        assert_eq!(autosave_dir(), data_dir().join("autosave"));
        if std::env::var_os("AC2_SESSION_DIR").is_none() {
            assert_eq!(session_dir(), data_dir().join("sessions"));
        }
    }

    /// Logs go where each OS keeps them: XDG state on Linux, `~/Library/Logs` on macOS,
    /// the local (non-roaming) app data on Windows.
    #[test]
    fn log_dir_follows_the_platform() {
        if std::env::var_os("AC2_LOG_DIR").is_some() {
            return;
        }
        let d = log_dir();
        let b = directories::BaseDirs::new().expect("a home directory");
        #[cfg(target_os = "macos")]
        assert_eq!(d, b.home_dir().join("Library/Logs/ac2"));
        #[cfg(windows)]
        {
            assert_eq!(d, b.data_local_dir().join("ac2").join("logs"));
            assert!(d.ends_with("AppData\\Local\\ac2\\logs"), "{}", d.display());
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            assert_eq!(d, b.state_dir().expect("XDG state dir").join("ac2"));
            if std::env::var_os("XDG_STATE_HOME").is_none() {
                assert_eq!(d, b.home_dir().join(".local/state/ac2"));
            }
        }
    }

    /// Linux keeps the XDG layout: `~/.config/ac2` and `~/.local/share/ac2`.
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_uses_xdg_directories() {
        if std::env::var_os("AC2_CONFIG_DIR").is_some() {
            return;
        }
        let home = PathBuf::from(std::env::var_os("HOME").expect("HOME"));
        let config = env_dir("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config"));
        let data = env_dir("XDG_DATA_HOME").unwrap_or_else(|| home.join(".local/share"));
        assert_eq!(config_dir(), config.join("ac2"));
        assert_eq!(data_dir(), data.join("ac2"));
    }

    /// macOS: both under Application Support (sessions in their own subdirectory).
    #[cfg(target_os = "macos")]
    #[test]
    fn macos_uses_application_support() {
        if std::env::var_os("AC2_CONFIG_DIR").is_some() {
            return;
        }
        let home = PathBuf::from(std::env::var_os("HOME").expect("HOME"));
        let support = home.join("Library/Application Support/ac2");
        assert_eq!(config_dir(), support);
        assert_eq!(data_dir(), support);
    }

    /// Windows: roaming AppData, config and data apart.
    #[cfg(windows)]
    #[test]
    fn windows_uses_roaming_appdata() {
        if std::env::var_os("AC2_CONFIG_DIR").is_some() {
            return;
        }
        let c = config_dir();
        let d = data_dir();
        assert!(c.ends_with("ac2\\config"), "{}", c.display());
        assert!(d.ends_with("ac2\\data"), "{}", d.display());
    }

    #[test]
    fn atomic_write_replaces_and_leaves_no_temporary_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        let p = dir.path().join("sub").join("f.toml");
        write_private_atomic(&p, b"one").expect("write");
        write_private_atomic(&p, b"two").expect("write");
        assert_eq!(fs::read(&p).expect("read"), b"two");
        let names: Vec<_> = fs::read_dir(p.parent().expect("dir"))
            .expect("list")
            .map(|e| e.expect("entry").file_name())
            .collect();
        assert_eq!(names, [std::ffi::OsString::from("f.toml")]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&p).expect("meta").permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }
}
