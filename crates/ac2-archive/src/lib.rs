//! Session archives (`.ac2session`): a session directory (`ac2_traces::session`) as one
//! gzip-compressed tar, so a session can travel as a single file — from a USB stick on the
//! machine running the app to a daemon on another host, and back.
//!
//! An archive holds only the files a session directory can hold, at their places:
//!
//! ```text
//! session.json  session.prev.json  traces/<file>  spl/<file>
//! ```
//!
//! [`pack_dir`] writes them in name order with fixed metadata (mode 0644, time 0), so the same
//! directory always packs to the same bytes. [`unpack`] accepts nothing else: no links, no
//! absolute or `..` paths, no hidden names, so an archive cannot write outside the
//! directory it is unpacked into, and it stops at [`MAX_UNPACKED_BYTES`] and [`MAX_ENTRIES`]
//! (a small archive may expand to a lot). The archive does not look inside `session.json`:
//! a session of another format version packs and unpacks the same (and can then be
//! refused by version, or its traces salvaged).
//!
//! An archive streams both ways ([`pack_dir_to`], [`unpack_from`]): a daemon spools one on
//! disk and never holds it in memory. [`pack_dir`] and [`unpack`] are the in-memory forms
//! for a client that has the bytes anyway.
//!
//! No DSP and no I/O beyond the paths given: the app (which links no DSP) packs and
//! checks archives with it as the daemon does.

#![forbid(unsafe_code)]

use std::fs;
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};

use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use sha2::{Digest, Sha256};
use thiserror::Error;

/// File name extension of an archive.
pub const EXTENSION: &str = "ac2session";
/// Largest archive accepted, bytes (compressed): one limit for uploads and downloads, so
/// a session a daemon hands out always goes back in.
pub const MAX_ARCHIVE_BYTES: u64 = 1 << 30;
/// Largest total of the files an archive unpacks to, bytes.
pub const MAX_UNPACKED_BYTES: u64 = 4 << 30;
/// Most entries an archive may hold.
pub const MAX_ENTRIES: usize = 20_000;
/// The manifest every session directory has.
pub const MANIFEST: &str = "session.json";
const TOP_FILES: [&str; 2] = [MANIFEST, "session.prev.json"];
const SUBDIRS: [&str; 2] = ["traces", "spl"];
/// Longest a file's name may be when it travels in an entry of its own, bytes: such an entry
/// is held in memory whole. No file system takes a name near this.
const MAX_NAME_BYTES: u64 = 64 << 10;

/// Why an archive could not be packed or unpacked.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ArchiveError {
    /// The directory has no `session.json`.
    #[error("{0} is not an ac2 session (no session.json)")]
    NotASession(PathBuf),
    /// The archive is larger than allowed.
    #[error("the session archive is {bytes} bytes; at most {max} are accepted")]
    TooLarge {
        /// Size found (for unpacked contents: the size reached when it stopped).
        bytes: u64,
        /// The limit.
        max: u64,
    },
    /// More entries than allowed.
    #[error("the session archive has more than {MAX_ENTRIES} entries")]
    TooManyEntries,
    /// An entry that has no place in a session directory.
    #[error("the session archive holds {0:?}, which is not part of a session")]
    Foreign(String),
    /// No `session.json` in the archive.
    #[error("the archive holds no session.json: not an ac2 session")]
    NoManifest,
    /// Not a gzip-compressed tar, or cut short.
    #[error("not a readable session archive: {0}")]
    Corrupt(String),
    /// The files it unpacks to would not leave the file system the room it must keep.
    #[error(
        "the session archive unpacks to more than the {room} bytes the disk can spare \
         (at least {needed} bytes)"
    )]
    NoRoom {
        /// Bytes the entries declared so far.
        needed: u64,
        /// Bytes the caller allowed.
        room: u64,
    },
    /// The content does not match its SHA-256.
    #[error("the session archive does not match its checksum (damaged in transfer)")]
    Checksum,
    /// The file system refused.
    #[error("{path}: {msg}")]
    Io {
        /// Where.
        path: PathBuf,
        /// What the OS said.
        msg: String,
    },
}

fn io_err(path: &Path) -> impl FnOnce(io::Error) -> ArchiveError + '_ {
    move |e| ArchiveError::Io {
        path: path.to_owned(),
        msg: e.to_string(),
    }
}

/// SHA-256 of `bytes`, lowercase hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A SHA-256 computed piece by piece, for a file that arrives or is written in parts.
#[derive(Clone, Default)]
pub struct Hasher(Sha256);

impl Hasher {
    /// Adds `bytes`.
    pub fn update(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    /// The digest of everything added, lowercase hex.
    pub fn hex(self) -> String {
        self.0
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }
}

impl std::fmt::Debug for Hasher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Hasher")
    }
}

/// A writer that hashes and counts what goes through, and refuses past `max` bytes so an
/// archive never grows past its limit on disk.
struct Counted<W> {
    inner: W,
    hasher: Hasher,
    written: u64,
    max: u64,
}

impl<W: Write> Write for Counted<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.written + buf.len() as u64 > self.max {
            return Err(io::Error::other(LIMIT));
        }
        let n = self.inner.write(buf)?;
        self.hasher.update(&buf[..n]);
        self.written += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Checks `bytes` against the SHA-256 `hex` (case-insensitive).
pub fn verify(bytes: &[u8], hex: &str) -> Result<(), ArchiveError> {
    if sha256_hex(bytes).eq_ignore_ascii_case(hex.trim()) {
        Ok(())
    } else {
        Err(ArchiveError::Checksum)
    }
}

/// Whether `dir` is a session directory (holds a `session.json`).
pub fn is_session_dir(dir: &Path) -> bool {
    dir.join(MANIFEST).is_file()
}

/// Whether `path` names an archive by its extension.
pub fn is_archive_name(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(EXTENSION))
}

/// A file name allowed inside a session directory: plain, not hidden, and one every OS a
/// daemon runs on can create as itself. Windows drops a trailing dot or space (two names,
/// one file), reads `name:x` as a stream of `name`, and keeps device names for devices.
/// Nor a set-aside file's name (`<name>.damaged-<time>`): one the daemon set aside stays
/// on its own disk for the operator, and a save keeps any file of that shape it finds, so
/// one that travelled in an archive would ride along in every later save and archive.
fn plain_name(s: &str) -> bool {
    !s.is_empty()
        && !ac2_paths::is_set_aside(s)
        && !s.starts_with('.')
        && !s.ends_with(['.', ' '])
        && !s.contains(['/', '\\', '\0', ':'])
        && !windows_device(s)
}

/// Whether `name` is a Windows device name, which no file there may take whatever its
/// extension (`nul.csv` too).
pub fn windows_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    let upper = stem.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|p| {
        upper.strip_prefix(p).is_some_and(|d| {
            matches!(
                d,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    })
}

/// The session files of `dir` as (archive path, file path), in name order.
fn session_files(dir: &Path) -> Result<Vec<(String, PathBuf)>, ArchiveError> {
    let mut out = Vec::new();
    for f in TOP_FILES {
        let p = dir.join(f);
        if p.is_file() {
            out.push((f.to_owned(), p));
        }
    }
    for sub in SUBDIRS {
        let d = dir.join(sub);
        let rd = match fs::read_dir(&d) {
            Ok(rd) => rd,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(io_err(&d)(e)),
        };
        let mut names = Vec::new();
        for e in rd {
            let e = e.map_err(io_err(&d))?;
            let name = e.file_name().to_string_lossy().into_owned();
            // A session holds regular files only; anything else in these folders (a
            // temporary file of an interrupted write, a link) is not part of it.
            let is_file = e.file_type().map_err(io_err(&d))?.is_file();
            if is_file && plain_name(&name) {
                names.push(name);
            }
        }
        names.sort();
        out.extend(names.into_iter().map(|n| (format!("{sub}/{n}"), d.join(n))));
    }
    Ok(out)
}

/// Bytes of the files [`pack_dir_to`] would pack from `dir`: what packing it may take on
/// disk at most (compression only shrinks session files).
pub fn session_bytes(dir: &Path) -> Result<u64, ArchiveError> {
    let mut total = 0u64;
    for (_, path) in session_files(dir)? {
        total += fs::metadata(&path).map_err(io_err(&path))?.len();
    }
    Ok(total)
}

/// Packs the session directory `dir` into an archive in memory. Refused as
/// [`pack_dir_to`] is.
pub fn pack_dir(dir: &Path) -> Result<Vec<u8>, ArchiveError> {
    let mut out = Vec::new();
    pack_dir_to(dir, &mut out)?;
    Ok(out)
}

/// What [`pack_dir_to`] wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packed {
    /// Size, bytes.
    pub bytes: u64,
    /// SHA-256, lowercase hex.
    pub sha256: String,
}

/// Packs the session directory `dir` into `out`, one file at a time (nothing is held whole
/// in memory). Refused when it has no `session.json` or packs larger than
/// [`MAX_ARCHIVE_BYTES`]; on an error, whatever was written stays for the caller to remove.
pub fn pack_dir_to(dir: &Path, out: impl Write) -> Result<Packed, ArchiveError> {
    pack_within(dir, out, MAX_ARCHIVE_BYTES)
}

fn pack_within(dir: &Path, out: impl Write, max: u64) -> Result<Packed, ArchiveError> {
    if !is_session_dir(dir) {
        return Err(ArchiveError::NotASession(dir.to_owned()));
    }
    let files = session_files(dir)?;
    if files.len() > MAX_ENTRIES {
        return Err(ArchiveError::TooManyEntries);
    }
    let counted = Counted {
        inner: out,
        hasher: Hasher::default(),
        written: 0,
        max,
    };
    let too_large = |e: io::Error, path: &Path| {
        if e.get_ref().is_some_and(|i| i.to_string() == LIMIT) {
            ArchiveError::TooLarge {
                bytes: max + 1,
                max,
            }
        } else {
            io_err(path)(e)
        }
    };
    let mut tar = tar::Builder::new(GzEncoder::new(counted, Compression::default()));
    let mut total = 0u64;
    for (name, path) in &files {
        let f = fs::File::open(path).map_err(io_err(path))?;
        let len = f.metadata().map_err(io_err(path))?.len();
        total += len;
        if total > MAX_UNPACKED_BYTES {
            return Err(ArchiveError::TooLarge {
                bytes: total,
                max: MAX_UNPACKED_BYTES,
            });
        }
        let mut h = tar::Header::new_ustar();
        h.set_size(len);
        h.set_mode(0o644);
        h.set_mtime(0);
        h.set_entry_type(tar::EntryType::Regular);
        // Exactly the length in the header: a file that grows while it is packed must not
        // shift the entries after it.
        tar.append_data(&mut h, name, f.take(len))
            .map_err(|e| too_large(e, path))?;
    }
    let gz = tar.into_inner().map_err(|e| too_large(e, dir))?;
    let mut counted = gz.finish().map_err(|e| too_large(e, dir))?;
    counted.flush().map_err(io_err(dir))?;
    Ok(Packed {
        bytes: counted.written,
        sha256: counted.hasher.hex(),
    })
}

/// Where an entry goes inside the session directory, or why it has no place there.
fn entry_place(path: &Path, is_dir: bool) -> Result<Option<PathBuf>, ArchiveError> {
    let foreign = || ArchiveError::Foreign(path.to_string_lossy().into_owned());
    let mut parts = Vec::new();
    for c in path.components() {
        match c {
            Component::Normal(s) => parts.push(s.to_str().ok_or_else(foreign)?.to_owned()),
            Component::CurDir => {}
            _ => return Err(foreign()),
        }
    }
    match (parts.as_slice(), is_dir) {
        ([d], true) if SUBDIRS.contains(&d.as_str()) => Ok(None),
        ([f], false) if TOP_FILES.contains(&f.as_str()) => Ok(Some(PathBuf::from(f))),
        ([d, f], false) if SUBDIRS.contains(&d.as_str()) && plain_name(f) => {
            Ok(Some(Path::new(d).join(f)))
        }
        _ => Err(foreign()),
    }
}

/// Counts what goes through, and stops a stream larger than `max`.
struct Limited<R> {
    inner: R,
    read: u64,
    max: u64,
}

impl<R: Read> Read for Limited<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.read += n as u64;
        if self.read > self.max {
            return Err(io::Error::other(LIMIT));
        }
        Ok(n)
    }
}

const LIMIT: &str = "unpacked size limit";

/// A read error: the size limit stopping the stream, or a damaged archive.
fn read_err(e: io::Error, max: u64) -> ArchiveError {
    if e.get_ref().is_some_and(|i| i.to_string() == LIMIT) {
        ArchiveError::TooLarge { bytes: max, max }
    } else {
        ArchiveError::Corrupt(e.to_string())
    }
}

/// Unpacks the archive `bytes` into `into`, which must not exist yet (it is created). On an
/// error, whatever was written stays for the caller to remove.
pub fn unpack(bytes: &[u8], into: &Path) -> Result<(), ArchiveError> {
    if bytes.len() as u64 > MAX_ARCHIVE_BYTES {
        return Err(ArchiveError::TooLarge {
            bytes: bytes.len() as u64,
            max: MAX_ARCHIVE_BYTES,
        });
    }
    unpack_from(bytes, into, u64::MAX)
}

/// Unpacks the archive read from `archive` into `into`, as [`unpack`], writing at most
/// `room` bytes of files: the entries' declared sizes are counted before each is written,
/// so an archive that would fill the disk stops at the entry that would pass it
/// ([`ArchiveError::NoRoom`]). The caller bounds the archive's own size.
pub fn unpack_from(archive: impl Read, into: &Path, room: u64) -> Result<(), ArchiveError> {
    unpack_within(archive, into, room, MAX_UNPACKED_BYTES)
}

/// The name in a long-name entry, which [`pack_dir_to`] writes before a file whose name does
/// not fit its header.
fn read_name(entry: &mut tar::Entry<'_, impl Read>, max: u64) -> Result<PathBuf, ArchiveError> {
    let corrupt = |m: String| ArchiveError::Corrupt(m);
    let len = entry.header().size().map_err(|e| corrupt(e.to_string()))?;
    if len > MAX_NAME_BYTES {
        return Err(corrupt(format!("a file name of {len} bytes")));
    }
    let mut name = Vec::new();
    entry.read_to_end(&mut name).map_err(|e| read_err(e, max))?;
    if name.last() == Some(&0) {
        name.pop();
    }
    let name = String::from_utf8(name).map_err(|e| corrupt(e.to_string()))?;
    Ok(PathBuf::from(name))
}

fn unpack_within(
    archive: impl Read,
    into: &Path,
    room: u64,
    max_unpacked: u64,
) -> Result<(), ArchiveError> {
    fs::create_dir(into).map_err(io_err(into))?;
    // The tar framing is counted with the content: a few KiB over the files' total.
    let limited = Limited {
        inner: GzDecoder::new(archive),
        read: 0,
        max: max_unpacked + (MAX_ENTRIES as u64) * 1024,
    };
    let read_err = |e: io::Error| read_err(e, max_unpacked);
    let mut ar = tar::Archive::new(limited);
    let mut entries = 0usize;
    let mut total = 0u64;
    let mut manifest = false;
    let mut made = Vec::new();
    // Every entry as it stands: left to interpret them, the tar reader holds an entry that
    // only describes the next one whole in memory, whatever its size.
    let mut long_name = None;
    for entry in ar.entries().map_err(read_err)?.raw(true) {
        let mut entry = entry.map_err(read_err)?;
        if entry.header().entry_type() == tar::EntryType::GNULongName {
            let name = read_name(&mut entry, max_unpacked)?;
            if long_name.replace(name).is_some() {
                return Err(ArchiveError::Corrupt("two names for one entry".into()));
            }
            continue;
        }
        entries += 1;
        if entries > MAX_ENTRIES {
            return Err(ArchiveError::TooManyEntries);
        }
        let kind = entry.header().entry_type();
        let path = match long_name.take() {
            Some(name) => name,
            None => entry
                .path()
                .map_err(|e| ArchiveError::Corrupt(e.to_string()))?
                .into_owned(),
        };
        let is_dir = match kind {
            tar::EntryType::Regular => false,
            tar::EntryType::Directory => true,
            _ => {
                return Err(ArchiveError::Foreign(path.to_string_lossy().into_owned()));
            }
        };
        let Some(rel) = entry_place(&path, is_dir)? else {
            continue;
        };
        total += entry.header().size().unwrap_or(0);
        if total > max_unpacked {
            return Err(ArchiveError::TooLarge {
                bytes: total,
                max: max_unpacked,
            });
        }
        if total > room {
            return Err(ArchiveError::NoRoom {
                needed: total,
                room,
            });
        }
        if let Some(parent) = rel.parent().filter(|p| !p.as_os_str().is_empty())
            && !made.contains(&parent.to_owned())
        {
            let d = into.join(parent);
            fs::create_dir_all(&d).map_err(io_err(&d))?;
            made.push(parent.to_owned());
        }
        let target = into.join(&rel);
        if target.exists() {
            return Err(ArchiveError::Corrupt(format!(
                "{} appears twice",
                rel.display()
            )));
        }
        let mut f = fs::File::create(&target).map_err(io_err(&target))?;
        io::copy(&mut entry, &mut f).map_err(read_err)?;
        f.flush().map_err(io_err(&target))?;
        manifest |= rel == Path::new(MANIFEST);
    }
    if long_name.is_some() {
        return Err(ArchiveError::Corrupt("a name without its entry".into()));
    }
    if manifest {
        Ok(())
    } else {
        Err(ArchiveError::NoManifest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(dir: &Path) {
        fs::create_dir_all(dir.join("traces")).expect("dir");
        fs::create_dir_all(dir.join("spl")).expect("dir");
        fs::write(
            dir.join(MANIFEST),
            br#"{"format":"ac2-session","version":20}"#,
        )
        .expect("w");
        fs::write(dir.join("traces/1-abc.csv"), b"# ac2 trace\n1,2\n").expect("w");
        fs::write(dir.join("spl/Main.csv"), b"t,la\n").expect("w");
        // Not part of a session: skipped by pack.
        fs::write(dir.join("traces/.tmp-1"), b"x").expect("w");
        fs::write(dir.join("notes.txt"), b"x").expect("w");
        // Set aside by the daemon on this disk: the operator's, not the session's.
        fs::write(dir.join("spl/Main.csv.damaged-1795867200"), b"x").expect("w");
    }

    fn tar_gz(entries: &[(&str, tar::EntryType, &[u8])]) -> Vec<u8> {
        let mut t = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
        for (name, kind, data) in entries {
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(*kind);
            h.set_size(data.len() as u64);
            h.set_mode(0o644);
            // Bypass the builder's own path checks: hostile names go in raw.
            let raw = &mut h.as_old_mut().name;
            raw[..name.len()].copy_from_slice(name.as_bytes());
            if *kind == tar::EntryType::Symlink {
                h.set_link_name("/etc/passwd").expect("link");
            }
            h.set_cksum();
            t.append(&h, *data).expect("append");
        }
        t.into_inner().expect("tar").finish().expect("gz")
    }

    #[test]
    fn a_session_round_trips_and_packs_reproducibly() {
        let tmp = tempfile::tempdir().expect("tmp");
        let src = tmp.path().join("show");
        session(&src);
        let a = pack_dir(&src).expect("pack");
        assert_eq!(a, pack_dir(&src).expect("pack again"));
        let out = tmp.path().join("out");
        unpack(&a, &out).expect("unpack");
        assert_eq!(
            fs::read(out.join("traces/1-abc.csv")).expect("r"),
            b"# ac2 trace\n1,2\n"
        );
        assert!(out.join("spl/Main.csv").is_file());
        assert!(!out.join("notes.txt").exists());
        assert!(!out.join("traces/.tmp-1").exists());
        assert!(!out.join("spl/Main.csv.damaged-1795867200").exists());
        verify(&a, &sha256_hex(&a)).expect("checksum");
        assert_eq!(verify(&a, &"0".repeat(64)), Err(ArchiveError::Checksum));
    }

    #[test]
    fn a_folder_without_a_manifest_is_not_a_session() {
        let tmp = tempfile::tempdir().expect("tmp");
        assert!(matches!(
            pack_dir(tmp.path()),
            Err(ArchiveError::NotASession(_))
        ));
        let a = tar_gz(&[("traces/a.csv", tar::EntryType::Regular, b"x")]);
        assert_eq!(
            unpack(&a, &tmp.path().join("o")),
            Err(ArchiveError::NoManifest)
        );
    }

    /// Names Windows cannot create as given (a device, a stream, a trailing dot or space)
    /// are foreign as well: an archive made on another OS unpacks the same everywhere.
    #[test]
    fn nothing_escapes_the_target_directory() {
        let tmp = tempfile::tempdir().expect("tmp");
        for (i, (name, kind)) in [
            ("../evil", tar::EntryType::Regular),
            ("/etc/evil", tar::EntryType::Regular),
            ("traces/../../evil", tar::EntryType::Regular),
            ("traces/link", tar::EntryType::Symlink),
            ("other/x.csv", tar::EntryType::Regular),
            ("traces/.hidden", tar::EntryType::Regular),
            ("traces/sub/x", tar::EntryType::Regular),
            ("traces/nul.csv", tar::EntryType::Regular),
            ("traces/COM1", tar::EntryType::Regular),
            ("traces/a.csv:stream", tar::EntryType::Regular),
            ("traces/a.csv.", tar::EntryType::Regular),
            ("traces/a.csv ", tar::EntryType::Regular),
            ("spl/0-1.csv.damaged-1795867200", tar::EntryType::Regular),
            ("traces/a.csv.v2-1795867200-2", tar::EntryType::Regular),
        ]
        .into_iter()
        .enumerate()
        {
            let a = tar_gz(&[
                (MANIFEST, tar::EntryType::Regular, b"{}"),
                (name, kind, b"x"),
            ]);
            let r = unpack(&a, &tmp.path().join(format!("o{i}")));
            assert!(matches!(r, Err(ArchiveError::Foreign(_))), "{name}: {r:?}");
        }
        assert!(!tmp.path().join("evil").exists());
    }

    #[test]
    fn garbage_is_refused() {
        let tmp = tempfile::tempdir().expect("tmp");
        assert!(matches!(
            unpack(b"not an archive", &tmp.path().join("a")),
            Err(ArchiveError::Corrupt(_))
        ));
    }

    #[test]
    fn packing_streams_and_stops_at_its_limit() {
        let tmp = tempfile::tempdir().expect("tmp");
        let src = tmp.path().join("show");
        session(&src);
        let mut out = Vec::new();
        let p = pack_dir_to(&src, &mut out).expect("pack");
        assert_eq!(p.bytes, out.len() as u64);
        assert_eq!(p.sha256, sha256_hex(&out));
        assert_eq!(out, pack_dir(&src).expect("in memory"));
        let mut h = Hasher::default();
        let (a, b) = out.split_at(out.len() / 2);
        h.update(a);
        h.update(b);
        assert_eq!(h.hex(), p.sha256);
        assert!(session_bytes(&src).expect("size") >= 40);
        assert!(matches!(
            pack_within(&src, &mut Vec::new(), 16),
            Err(ArchiveError::TooLarge { max: 16, .. })
        ));
    }

    #[test]
    fn an_archive_larger_than_its_room_stops_before_the_entry_that_passes_it() {
        let tmp = tempfile::tempdir().expect("tmp");
        let src = tmp.path().join("show");
        session(&src);
        let a = pack_dir(&src).expect("pack");
        let r = unpack_from(a.as_slice(), &tmp.path().join("o"), 20);
        assert!(
            matches!(r, Err(ArchiveError::NoRoom { room: 20, .. })),
            "{r:?}"
        );
        unpack_from(a.as_slice(), &tmp.path().join("p"), 1 << 20).expect("room enough");
    }

    #[test]
    fn a_bomb_stops_at_the_unpacked_limit() {
        // Zeros compress about 1000:1: a few hundred KiB claim more than the limit.
        struct Zeros(u64);
        impl Read for Zeros {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                let n = (buf.len() as u64).min(self.0) as usize;
                buf[..n].fill(0);
                self.0 -= n as u64;
                Ok(n)
            }
        }
        let mut t = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::best()));
        let mut h = tar::Header::new_ustar();
        h.set_size(2);
        h.set_mode(0o644);
        t.append_data(&mut h, MANIFEST, &b"{}"[..]).expect("m");
        let max = 1 << 20;
        let size = max + 1;
        let mut h = tar::Header::new_ustar();
        h.set_size(size);
        h.set_mode(0o644);
        t.append_data(&mut h, "traces/big.csv", Zeros(size))
            .expect("big");
        let a = t.into_inner().expect("tar").finish().expect("gz");
        assert!((a.len() as u64) < MAX_ARCHIVE_BYTES);
        let tmp = tempfile::tempdir().expect("tmp");
        assert!(matches!(
            unpack_within(a.as_slice(), &tmp.path().join("o"), u64::MAX, max),
            Err(ArchiveError::TooLarge { .. })
        ));
    }

    /// A name too long for the header travels in an entry of its own before the file's.
    #[test]
    fn long_file_names_round_trip() {
        let tmp = tempfile::tempdir().expect("tmp");
        let src = tmp.path().join("show");
        session(&src);
        // The longest a file system takes is 255, which with its folder is 262.
        let names = [95, 100, 101, 180, 251, 255].map(|n| {
            let stem = n - ".csv".len();
            format!(
                "traces/{}.csv",
                format!("{n}-").repeat(stem)[..stem].to_owned()
            )
        });
        for n in &names {
            fs::write(src.join(n), n).expect("w");
        }
        let out = tmp.path().join("out");
        unpack(&pack_dir(&src).expect("pack"), &out).expect("unpack");
        for n in &names {
            assert_eq!(fs::read_to_string(out.join(n)).expect("r"), *n);
        }
        // The names' own entries do not count as files.
        assert_eq!(session_files(&out).expect("files").len(), 3 + names.len());
    }

    /// Whatever an entry before a file's claims to say of it, no more than a name's worth is
    /// read before it is refused.
    #[test]
    fn an_entry_that_is_no_file_is_refused_before_it_is_read() {
        struct Taken<'a>(&'a [u8], u64);
        impl Read for Taken<'_> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                let n = self.0.read(buf)?;
                self.1 += n as u64;
                Ok(n)
            }
        }
        let tmp = tempfile::tempdir().expect("tmp");
        let long = vec![b'a'; 8 << 20];
        for (i, kind) in [
            tar::EntryType::GNULongName,
            tar::EntryType::GNULongLink,
            tar::EntryType::XHeader,
            tar::EntryType::XGlobalHeader,
        ]
        .into_iter()
        .enumerate()
        {
            // Stored, not compressed: what is read of the archive is what is unpacked.
            let mut gz = GzEncoder::new(Vec::new(), Compression::none());
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(kind);
            h.set_size(long.len() as u64);
            h.set_path("long").expect("path");
            h.set_cksum();
            gz.write_all(h.as_bytes()).expect("w");
            gz.write_all(&long).expect("w");
            gz.write_all(&tar_of(MANIFEST, b"{}")).expect("w");
            let a = gz.finish().expect("gz");
            let mut taken = Taken(&a, 0);
            let r = unpack_from(&mut taken, &tmp.path().join(format!("o{i}")), u64::MAX);
            assert!(r.is_err(), "{kind:?}");
            assert!(taken.1 < 256 << 10, "{kind:?}: {} bytes read", taken.1);
        }
    }

    /// A tar of one file, uncompressed.
    fn tar_of(name: &str, data: &[u8]) -> Vec<u8> {
        let mut t = tar::Builder::new(Vec::new());
        let mut h = tar::Header::new_ustar();
        h.set_size(data.len() as u64);
        t.append_data(&mut h, name, data).expect("append");
        t.into_inner().expect("tar")
    }

    #[test]
    fn a_long_name_belongs_to_the_file_after_it() {
        let tmp = tempfile::tempdir().expect("tmp");
        let name = |n: &'static [u8]| ("long", tar::EntryType::GNULongName, n);
        let file = |n: &'static str| (n, tar::EntryType::Regular, &b"{}"[..]);
        let unpack = |entries: &[_], into: &str| unpack(&tar_gz(entries), &tmp.path().join(into));
        unpack(&[name(b"session.json\0"), file("x")], "named").expect("named");
        assert!(tmp.path().join("named/session.json").is_file());
        for (into, entries) in [
            (
                "twice",
                vec![name(b"a\0"), name(b"session.json\0"), file("x")],
            ),
            ("nothing", vec![file(MANIFEST), name(b"traces/a.csv\0")]),
        ] {
            let r = unpack(&entries, into);
            assert!(matches!(r, Err(ArchiveError::Corrupt(_))), "{into}: {r:?}");
        }
        let r = unpack(&[file(MANIFEST), name(b"../evil\0"), file("x")], "out");
        assert!(matches!(r, Err(ArchiveError::Foreign(_))), "{r:?}");
    }
}
