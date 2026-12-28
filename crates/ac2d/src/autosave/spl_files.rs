//! The autosave's SPL logs: one file per meter in `<dir>/spl/` that grows a line per logged
//! second, so that a running meter costs the disk its new rows and nothing else.
//!
//! The write thread copies the rows logged since its last append out of the shared log
//! (holding the lock only for that copy), formats them and appends them every
//! [`FLUSH_EVERY`]; it syncs the files every [`SYNC_EVERY`], when a file is closed and at
//! shutdown. Syncing is what costs flash wear and battery, and what it protects against is
//! a power cut, after which a log loses at most its last few minutes and reads up to its
//! last whole line ([`ac2_proto::spl_log::import_csv`]).
//!
//! Each meter has two files: its A/C/Z log ([`ac2_proto::spl_log`]) and its band meter's
//! log beside it ([`ac2_traces::band_log`]) under the A/C/Z file's stem, kept the same way
//! from the same shared log.
//!
//! Beside each A/C/Z log the thread keeps its high-water mark ([`ac2_traces::log_mark`]),
//! written when the meter's job asks for one (a run's start, the next reservation) and
//! exact when the file is closed: the job wakes the thread through the log's waker.
//!
//! A log that ends (`spl.log_new`, another calibration or input, its meter gone, a session
//! loaded over it) is handed to the thread ([`SplFiles::ended`]): its last rows are appended,
//! or its file written if it never had one, and the file is set aside. One that cannot be
//! written stays in memory and is tried again with the next append.
//!
//! A file is written whole only when it starts (a new meter, a loaded session, a new log),
//! before the first append to one of an older version (its peaks are on another scale, which
//! one file never mixes), after a failed append, and when it has grown [`COMPACT_SLACK`] rows past the retention
//! (once a day of logging), each time renamed into place complete.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use ac2_proto::model::{LogCurve, LogWriteFailure, MeterLog, SplLogPage};
use ac2_proto::spl_log::{self, SplLogInfo};
use ac2_proto::units::{MeasId, WallNs};
use ac2_traces::band_log;
use ac2_traces::log_mark::{self, LogMark};
use ac2_traces::session::{SPL_DIR, SavedSplLogFile};

use super::Aside;
use crate::control::ControlMsg;
use crate::leq_log::runs::Waker;
use crate::leq_log::{self, SharedLog};

/// How often logged rows are appended to their files. The kernel holds them in memory
/// until it writes them back on its own schedule, so appending more often costs only the
/// system call; a crash of the daemon alone loses what is not appended yet.
pub(crate) const FLUSH_EVERY: Duration = Duration::from_secs(30);
/// How often the appended rows are synced to the disk: at most this much of a log is lost
/// in a power cut.
pub(crate) const SYNC_EVERY: Duration = Duration::from_secs(300);
/// Rows a file may hold past the retention before it is rewritten with the retained rows
/// only: a day of logging, so the rewrite happens once a day and a restore never reads
/// more than three days of rows.
pub(crate) const COMPACT_SLACK: u64 = 24 * 3600;

/// Writes `bytes` to `path` whole: a temporary file beside it, synced, renamed over it, the
/// directory synced. The
/// temporary file goes on failure too: on a full disk it would hold the space a retry needs.
fn write_whole(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.tmp-{}", std::process::id()));
    let written = File::create(&tmp)
        .and_then(|mut f| f.write_all(bytes).and_then(|()| f.sync_all()))
        .and_then(|()| fs::rename(&tmp, path));
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written?;
    // The manifest written next names this file: its directory entry must survive a cut.
    path.parent().map_or(Ok(()), ac2_paths::sync_dir)
}

/// Where a restored log's file stands, so that appending carries on in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Resume {
    /// File, relative to the autosave directory.
    pub(crate) file: String,
    /// Rows it holds.
    pub(crate) rows: u64,
    /// Bytes up to the end of its last whole line.
    pub(crate) complete_len: u64,
}

/// An SPL meter's log for the write thread to keep on disk.
#[derive(Debug, Clone)]
pub(crate) struct LogSpec {
    pub(crate) meas: MeasId,
    pub(crate) log: SharedLog,
    /// The file header's measurement, name, input and mic.
    pub(crate) info: SplLogInfo,
    /// Set for a log restored from the autosave.
    pub(crate) resume: Option<Resume>,
    /// Where its band log's file stands, when restored with one.
    pub(crate) resume_bands: Option<Resume>,
}

impl LogSpec {
    /// A log no file on disk is carried on for.
    pub(crate) fn new(info: SplLogInfo, log: SharedLog) -> Self {
        Self {
            meas: info.meas,
            log,
            info,
            resume: None,
            resume_bands: None,
        }
    }
}

/// The band file beside A/C/Z file `spl` (`<stem>.bands.csv`).
fn bands_of(spl: &str) -> String {
    let stem = spl.strip_suffix(".csv").unwrap_or(spl);
    format!("{stem}.{}", Kind::Bands.suffix())
}

/// Which of a meter's two logs a file holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    /// The A/C/Z seconds.
    Spl,
    /// The band meter's seconds.
    Bands,
}

impl Kind {
    fn total(self, l: &leq_log::LeqLog) -> u64 {
        match self {
            Kind::Spl => l.total(),
            Kind::Bands => l.band_total(),
        }
    }

    /// The whole file's text of what the log holds, and its row count.
    fn whole(self, l: &leq_log::LeqLog, info: &SplLogInfo) -> (String, u64) {
        // The log's own start and curve: a new log (`spl.log_new`) starts its file before the
        // control thread hands the thread its new header.
        let info = &SplLogInfo {
            started: l.started(),
            curve: l.curve(),
            ..info.clone()
        };
        match self {
            Kind::Spl => {
                let rows = l.rows();
                (spl_log::export_csv(info, &rows), rows.len() as u64)
            }
            Kind::Bands => {
                let rows = l.band_rows();
                (band_log::export_csv(info, &rows), rows.len() as u64)
            }
        }
    }

    /// The lines of the rows numbered `from` on, and their count.
    fn lines_from(self, l: &leq_log::LeqLog, from: u64) -> (String, u64) {
        let mut text = String::new();
        let n = match self {
            Kind::Spl => {
                let rows = l.rows_from(from);
                text.reserve(rows.len() * 100);
                for r in &rows {
                    spl_log::push_row(&mut text, r);
                }
                rows.len()
            }
            Kind::Bands => {
                let rows = l.band_rows_from(from);
                text.reserve(rows.len() * 260);
                for r in &rows {
                    band_log::push_row(&mut text, r);
                }
                rows.len()
            }
        };
        (text, n as u64)
    }

    fn name(self) -> &'static str {
        match self {
            Kind::Spl => "SPL",
            Kind::Bands => "band",
        }
    }

    fn wire(self) -> MeterLog {
        match self {
            Kind::Spl => MeterLog::Spl,
            Kind::Bands => MeterLog::Bands,
        }
    }

    fn suffix(self) -> &'static str {
        match self {
            Kind::Spl => "csv",
            Kind::Bands => "bands.csv",
        }
    }
}

struct LogFile {
    kind: Kind,
    log: SharedLog,
    /// The log's id ([`crate::leq_log::LeqLog::id`]) the file holds.
    id: u64,
    info: SplLogInfo,
    /// The file, relative to the directory; `None` until one was written.
    rel: Option<String>,
    /// Open for appending; `None` after a failure (rewritten whole at the next append).
    file: Option<File>,
    /// Rows numbered below this are in the file.
    written: u64,
    rows_in_file: u64,
    /// The mic curve the file's header names; `None` before one is written or when it was
    /// written before its rows'.
    curve: Option<LogCurve>,
    unsynced: bool,
    /// The A/C/Z file's mark as last written, moved with the file when it is rewritten
    /// under a new name.
    mark: Option<LogMark>,
}

impl LogFile {
    /// Log `s` before any file of it.
    fn new(kind: Kind, s: &LogSpec) -> Self {
        Self {
            kind,
            log: s.log.clone(),
            id: leq_log::lock(&s.log).id(),
            info: s.info.clone(),
            rel: None,
            file: None,
            written: 0,
            rows_in_file: 0,
            curve: None,
            unsynced: false,
            mark: None,
        }
    }
}

/// A log that ended, until its files are whole on disk and set aside.
struct Ending {
    /// What is left of it: its A/C/Z file, then its band file.
    files: Vec<LogFile>,
    /// Its A/C/Z file's name, whose stem the band file takes.
    spl: Option<String>,
}

/// The write thread's SPL log files.
pub(crate) struct SplFiles {
    dir: PathBuf,
    files: BTreeMap<(MeasId, Kind), LogFile>,
    /// Ended logs that could not be written yet.
    ending: Vec<Ending>,
    next_flush: Instant,
    next_sync: Instant,
    /// Bytes written so far (whole files and appends).
    pub(crate) bytes: u64,
    /// The logs whose last write failed, and since when (daemon wall clock).
    failing: BTreeMap<(MeasId, Kind), WallNs>,
    /// Where each log's failure and recovery are reported (the control thread, which
    /// shows them to clients).
    report: Option<Sender<ControlMsg>>,
    /// Handed to every log kept, to wake this thread when its job asks for a mark.
    waker: Option<Waker>,
}

impl SplFiles {
    pub(crate) fn new(dir: PathBuf, now: Instant) -> Self {
        Self {
            dir,
            files: BTreeMap::new(),
            ending: Vec::new(),
            next_flush: now + FLUSH_EVERY,
            next_sync: now + SYNC_EVERY,
            bytes: 0,
            failing: BTreeMap::new(),
            report: None,
            waker: None,
        }
    }

    /// Every log kept wakes the thread through `w` when its job asks for a mark.
    pub(crate) fn waking(mut self, w: Waker) -> Self {
        self.waker = Some(w);
        self
    }

    /// Reports each log's failure and recovery to `to`.
    pub(crate) fn reporting(mut self, to: Option<Sender<ControlMsg>>) -> Self {
        self.report = to;
        self
    }

    /// When the next append or sync is due; `None` without logs.
    pub(crate) fn due(&self) -> Option<Instant> {
        (!self.files.is_empty() || !self.ending.is_empty())
            .then(|| self.next_flush.min(self.next_sync))
    }

    /// Appends and syncs what is due at `now`.
    pub(crate) fn tick(&mut self, now: Instant) {
        if now >= self.next_flush {
            self.append_all();
            self.next_flush = now + FLUSH_EVERY;
        }
        if now >= self.next_sync {
            self.sync_all();
            self.next_sync = now + SYNC_EVERY;
        }
    }

    /// The logs to keep are `specs`: a file for each, carried on where it is the same log,
    /// others closed.
    pub(crate) fn apply(&mut self, specs: Vec<LogSpec>) {
        let gone: Vec<(MeasId, Kind)> = self
            .files
            .keys()
            .filter(|(m, _)| specs.iter().all(|s| s.meas != *m))
            .copied()
            .collect();
        for k in gone {
            if let Some(f) = self.files.remove(&k) {
                self.end(f);
            }
            self.forget(k);
        }
        for s in specs {
            self.keep(s);
        }
    }

    /// Log `s` ended and is no one's to append to any more: puts it on disk whole and sets
    /// it aside. `next` is the log its meter goes on with, which gets its own file at once.
    pub(crate) fn ended(&mut self, s: LogSpec, next: Option<LogSpec>) {
        let id = leq_log::lock(&s.log).id();
        let mut files = Vec::new();
        for kind in [Kind::Spl, Kind::Bands] {
            let key = (s.meas, kind);
            files.push(match self.files.remove(&key) {
                // The file's handle may hold the next log by now.
                Some(f) if f.id == id => LogFile {
                    log: s.log.clone(),
                    info: s.info.clone(),
                    ..f
                },
                other => {
                    if let Some(f) = other {
                        self.files.insert(key, f);
                    }
                    LogFile::new(kind, &s)
                }
            });
        }
        self.ending.push(Ending { files, spl: None });
        self.finish_ended();
        match next {
            Some(n) => self.keep(n),
            None => {
                self.forget((s.meas, Kind::Spl));
                self.forget((s.meas, Kind::Bands));
            }
        }
    }

    /// Writes what is missing of the ended logs and sets aside those whole on disk.
    fn finish_ended(&mut self) {
        for mut e in std::mem::take(&mut self.ending) {
            let mut left = Vec::new();
            for mut f in std::mem::take(&mut e.files) {
                // The band file is named after the A/C/Z file: it waits for that one.
                if !left.is_empty() {
                    left.push(f);
                    continue;
                }
                let whole = self.complete(&mut f, e.spl.as_deref());
                if f.kind == Kind::Spl {
                    e.spl.clone_from(&f.rel);
                }
                if whole {
                    self.end(f);
                } else {
                    left.push(f);
                }
            }
            if !left.is_empty() {
                e.files = left;
                self.ending.push(e);
            }
        }
    }

    /// Brings the file of ended log `f` up to its last row and syncs it, starting one if it
    /// has none. Returns whether all of it is on disk.
    fn complete(&mut self, f: &mut LogFile, spl: Option<&str>) -> bool {
        let meas = f.info.meas;
        if f.rel.is_some() {
            self.append(meas, f);
        } else if f.kind.total(&leq_log::lock(&f.log)) == 0 {
            return true;
        } else {
            let rel = match (f.kind, spl) {
                (Kind::Bands, Some(spl)) => bands_of(spl),
                (Kind::Bands, None) => bands_of(&self.new_name(meas)),
                (Kind::Spl, _) => self.new_name(meas),
            };
            self.rewrite(f, rel);
        }
        let Some(file) = &f.file else {
            return false;
        };
        if f.unsynced
            && let Err(e) = file.sync_all()
        {
            // What reached the disk is not known: written whole at the next try.
            f.file = None;
            let path = f
                .rel
                .as_ref()
                .map_or_else(PathBuf::new, |r| self.dir.join(r));
            self.failed(f, &path, &e);
            return false;
        }
        f.unsynced = false;
        true
    }

    /// Whether an ended log of `key` still waits to be written.
    fn is_ending(&self, (meas, kind): (MeasId, Kind)) -> bool {
        let mut files = self.ending.iter().flat_map(|e| &e.files);
        files.any(|f| f.info.meas == meas && f.kind == kind)
    }

    /// Keeps log `s` on disk: carried on in the file it has, else in a new one.
    fn keep(&mut self, s: LogSpec) {
        let id = leq_log::lock(&s.log).id();
        // The band file takes the SPL file's stem (a reader without the manifest pairs
        // them by name): beside an SPL file started anew it starts anew too.
        let mut spl_new = false;
        for (kind, resume) in [
            (Kind::Spl, s.resume.clone()),
            (Kind::Bands, s.resume_bands.clone()),
        ] {
            let key = (s.meas, kind);
            if let Some(f) = self.files.get_mut(&key)
                && Arc::ptr_eq(&f.log, &s.log)
                && f.id == id
            {
                f.info = s.info.clone();
                continue;
            }
            let given = resume.as_ref().map(|r| r.file.clone());
            let resume = resume.filter(|_| !spl_new);
            if let Some(old) = self.files.remove(&key) {
                self.end(old);
            }
            let mut f = LogFile::new(kind, &s);
            if kind == Kind::Spl
                && let Some(w) = &self.waker
            {
                leq_log::lock(&s.log).attach(w.clone());
            }
            let resumed = resume.is_some_and(|r| self.resume(&mut f, r));
            if !resumed {
                if let Some(file) = given {
                    self.set_aside_unresumed(kind, file);
                }
                spl_new = kind == Kind::Spl;
                self.start(s.meas, &mut f);
            }
            self.files.insert(key, f);
        }
    }

    /// A restored log's file this log does not carry on in (it starts a new one): set aside,
    /// as the next write's sweep would delete it unnamed.
    fn set_aside_unresumed(&self, kind: Kind, file: String) {
        for (_, to) in super::set_logs_aside(&self.dir, &Self::files_of(kind, file), Aside::Unnamed)
        {
            tracing::warn!(
                "autosave: a {} log not carried on is set aside as {}",
                kind.name(),
                to.display()
            );
        }
    }

    /// A log's file and, for an A/C/Z file, its mark.
    fn files_of(kind: Kind, file: String) -> Vec<String> {
        let mark = (kind == Kind::Spl).then(|| log_mark::rel_of(&file));
        std::iter::once(file).chain(mark).collect()
    }

    /// A log that ended while the daemon runs:
    /// its file, closed as it stands, and its mark are set aside, as no manifest names them
    /// from now on and a write's sweep would delete them. The daemon never deletes a log.
    fn set_aside_ended(&self, kind: Kind, file: String) {
        for (_, to) in super::set_logs_aside(&self.dir, &Self::files_of(kind, file), Aside::Ended) {
            tracing::info!(
                "autosave: an ended {} log is set aside as {}",
                kind.name(),
                to.display()
            );
        }
    }

    /// Closes `f` and sets its files aside: its log ended.
    fn end(&mut self, f: LogFile) {
        let (kind, rel) = (f.kind, f.rel.clone());
        self.close(f);
        if let Some(rel) = rel {
            self.set_aside_ended(kind, rel);
        }
    }

    /// Carries on appending to a restored log's file: cut back to its last whole line.
    fn resume(&mut self, f: &mut LogFile, r: Resume) -> bool {
        let total = f.kind.total(&leq_log::lock(&f.log));
        if total < r.rows {
            return false;
        }
        let p = self.dir.join(&r.file);
        // The cut goes through a plain write handle: an append-only handle on Windows lacks
        // the write-data right `set_len` needs.
        let opened = OpenOptions::new()
            .write(true)
            .open(&p)
            .and_then(|file| {
                let len = file.metadata()?.len();
                if len < r.complete_len {
                    return Err(std::io::Error::other("shorter than when it was read"));
                }
                if len > r.complete_len {
                    file.set_len(r.complete_len)?;
                }
                Ok(())
            })
            .and_then(|()| match f.kind {
                Kind::Spl => fs::read(&p),
                Kind::Bands => Ok(Vec::new()),
            })
            .and_then(|b| spl_log::as_current(&b).map_err(io::Error::other));
        // From the file's own rows, so that those past the retention stay too.
        if let Ok(Some(text)) = &opened {
            if let Err(e) = write_whole(&p, text.as_bytes()) {
                // Left as it is, whole and readable: the next append writes the log anew
                // over it.
                self.failed(f, &p, &e);
                f.rel = Some(r.file);
                return true;
            }
            self.bytes += text.len() as u64;
        }
        let opened = opened.and_then(|_| OpenOptions::new().append(true).open(&p));
        match opened {
            Ok(file) => {
                f.file = Some(file);
                f.rel = Some(r.file);
                f.written = r.rows;
                f.rows_in_file = r.rows;
                f.curve = (r.rows > 0).then(|| leq_log::lock(&f.log).curve());
                true
            }
            Err(e) => {
                tracing::warn!(
                    "autosave: SPL log {} cannot be appended to ({e}); writing it anew",
                    p.display()
                );
                false
            }
        }
    }

    /// A new file for the log of `f`, written whole.
    fn start(&mut self, meas: MeasId, f: &mut LogFile) {
        f.rel = None;
        f.file = None;
        // A meter without a band meter keeps no band file; one appears with the first band
        // row (an append finds no file and starts it then).
        if f.kind == Kind::Bands && f.kind.total(&leq_log::lock(&f.log)) == 0 {
            f.written = 0;
            f.rows_in_file = 0;
            return;
        }
        let rel = match f.kind {
            Kind::Spl => self.new_name(meas),
            // A reader without the manifest (`file.salvage` of another version's session)
            // pairs the two logs by file name, so the band file takes the A/C/Z file's
            // stem; until that file exists the band rows wait in the shared log.
            Kind::Bands => match self
                .files
                .get(&(meas, Kind::Spl))
                .and_then(|s| s.rel.as_deref())
            {
                Some(spl) => bands_of(spl),
                None => {
                    f.written = 0;
                    f.rows_in_file = 0;
                    return;
                }
            },
        };
        self.rewrite(f, rel);
    }

    /// `spl/<meas>-<wall ns>.csv`, neither it nor its band file's name taken.
    fn new_name(&self, meas: MeasId) -> String {
        let mut t = crate::util::wall_ns();
        loop {
            let rel = format!("{SPL_DIR}/{}-{t}.{}", meas.0, Kind::Spl.suffix());
            let taken = |r: &str| {
                self.dir.join(r).exists()
                    || self.files.values().any(|f| f.rel.as_deref() == Some(r))
            };
            if !taken(&rel) && !taken(&bands_of(&rel)) {
                return rel;
            }
            t += 1;
        }
    }

    /// Writes the whole log held to `rel` (renamed into place complete) and opens it for
    /// appending.
    fn rewrite(&mut self, f: &mut LogFile, rel: String) {
        let (id, total, curve, (text, rows)) = {
            let l = leq_log::lock(&f.log);
            (
                l.id(),
                f.kind.total(&l),
                l.curve(),
                f.kind.whole(&l, &f.info),
            )
        };
        let p = self.dir.join(&rel);
        let spl_dir = self.dir.join(SPL_DIR);
        let result = fs::create_dir_all(&spl_dir)
            .map_err(|e| (spl_dir.clone(), e))
            .and_then(|()| write_whole(&p, text.as_bytes()).map_err(|e| (p.clone(), e)))
            .and_then(|()| {
                OpenOptions::new()
                    .append(true)
                    .open(&p)
                    .map_err(|e| (p.clone(), e))
            });
        match result {
            Ok(file) => {
                self.bytes += text.len() as u64;
                f.id = id;
                if f.rel.as_ref() != Some(&rel) {
                    self.move_mark(f, &rel);
                }
                f.rel = Some(rel);
                f.file = Some(file);
                f.written = total;
                f.rows_in_file = rows;
                f.curve = Some(curve);
                // `write_atomic` synced it.
                f.unsynced = false;
                self.succeeded(f);
            }
            Err((path, e)) => self.failed(f, &path, &e),
        }
    }

    fn succeeded(&mut self, f: &LogFile) {
        let key = (f.info.meas, f.kind);
        if !self.is_ending(key) && self.failing.remove(&key).is_some() {
            tracing::info!(
                "autosave: the {} log of measurement {} is written again",
                f.kind.name(),
                key.0.0
            );
            self.send(key, None);
        }
    }

    fn failed(&mut self, f: &LogFile, path: &Path, e: &io::Error) {
        let key = (f.info.meas, f.kind);
        if self.failing.contains_key(&key) {
            return;
        }
        tracing::warn!(
            "autosave: cannot write the {} log of measurement {} ({}: {e}); retried every {} s",
            f.kind.name(),
            key.0.0,
            path.display(),
            FLUSH_EVERY.as_secs()
        );
        let since = WallNs(crate::util::wall_ns());
        self.failing.insert(key, since);
        self.send(
            key,
            Some(LogWriteFailure {
                meas: key.0,
                log: key.1.wire(),
                reason: crate::util::io_reason(e),
                since,
            }),
        );
    }

    /// A log that is gone is no longer failing, unless it still waits to be written.
    fn forget(&mut self, key: (MeasId, Kind)) {
        if !self.is_ending(key) && self.failing.remove(&key).is_some() {
            self.send(key, None);
        }
    }

    fn send(&self, (meas, kind): (MeasId, Kind), failure: Option<LogWriteFailure>) {
        if let Some(to) = &self.report {
            let _ = to.send(ControlMsg::LogWrite {
                meas,
                log: kind.wire(),
                failure,
            });
        }
    }

    /// Appends every log's new rows.
    pub(crate) fn append_all(&mut self) {
        self.finish_ended();
        let keys: Vec<(MeasId, Kind)> = self.files.keys().copied().collect();
        for k in keys {
            if let Some(mut f) = self.files.remove(&k) {
                self.append(k.0, &mut f);
                self.files.insert(k, f);
            }
        }
    }

    fn append(&mut self, meas: MeasId, f: &mut LogFile) {
        let (id, total, curve, (text, rows)) = {
            let l = leq_log::lock(&f.log);
            let lines = if l.id() == f.id {
                f.kind.lines_from(&l, f.written)
            } else {
                (String::new(), 0)
            };
            (l.id(), f.kind.total(&l), l.curve(), lines)
        };
        if id != f.id {
            // The log ended and another is in the handle: the ended one, with the rows this
            // file lacks, is on its way to [`Self::ended`], which starts the new one's file.
            return;
        }
        let Some(file) = f.file.as_mut() else {
            match f.rel.clone() {
                Some(rel) => self.rewrite(f, rel),
                None => self.start(meas, f),
            }
            return;
        };
        if rows == 0 {
            return;
        }
        // The file was started before the meter ran, when its rows' curve was not known.
        if f.kind == Kind::Spl
            && f.curve.as_ref() != Some(&curve)
            && let Some(rel) = f.rel.clone()
        {
            self.rewrite(f, rel);
            return;
        }
        match file.write_all(text.as_bytes()) {
            Ok(()) => {
                self.bytes += text.len() as u64;
                f.written = total;
                f.rows_in_file += rows;
                f.unsynced = true;
                self.succeeded(f);
            }
            Err(e) => {
                // What reached the file may end in part of a line: the next append
                // rewrites the file whole.
                f.file = None;
                let path = f
                    .rel
                    .as_ref()
                    .map_or_else(PathBuf::new, |r| self.dir.join(r));
                self.failed(f, &path, &e);
                return;
            }
        }
        if f.rows_in_file > SplLogPage::RETAINED_ROWS as u64 + COMPACT_SLACK
            && let Some(rel) = f.rel.clone()
        {
            self.rewrite(f, rel);
        }
    }

    fn sync_all(&mut self) {
        for f in self.files.values_mut() {
            if f.unsynced
                && let Some(file) = &f.file
            {
                let _ = file.sync_all();
                f.unsynced = false;
            }
        }
    }

    fn close(&mut self, mut f: LogFile) {
        let current = leq_log::lock(&f.log).id() == f.id;
        if f.file.is_some() && current {
            let meas = f.info.meas;
            self.append(meas, &mut f);
        }
        if let Some(file) = &f.file
            && f.unsynced
        {
            let _ = file.sync_all();
        }
        if f.kind == Kind::Spl {
            // A clean stop: the mark exact at the last index served, after the rows it
            // covers are synced.
            let exact = {
                let mut l = leq_log::lock(&f.log);
                l.detach();
                current.then(|| l.exact_mark()).flatten()
            };
            if let (Some(m), Some(rel)) = (exact, &f.rel) {
                let p = log_mark::path_of(&self.dir.join(rel));
                if let Err(e) = log_mark::write(&p, &m) {
                    tracing::warn!("autosave: high-water mark {}: {e}", p.display());
                }
            }
        }
    }

    /// Writes the marks the logs' jobs asked for, beside their A/C/Z files.
    pub(crate) fn marks(&mut self) {
        let keys: Vec<(MeasId, Kind)> = self
            .files
            .keys()
            .filter(|(_, k)| *k == Kind::Spl)
            .copied()
            .collect();
        for k in keys {
            let Some(mut f) = self.files.remove(&k) else {
                continue;
            };
            // A mark asked for a new log belongs beside its new file ([`Self::ended`], which
            // wakes this thread for it).
            if leq_log::lock(&f.log).id() != f.id {
                self.files.insert(k, f);
                continue;
            }
            let want = leq_log::lock(&f.log).take_want();
            if let Some(m) = want {
                let result = match &f.rel {
                    Some(rel) => {
                        let p = log_mark::path_of(&self.dir.join(rel));
                        log_mark::write(&p, &m).map_err(|e| e.to_string())
                    }
                    None => Err("the log has no file".to_owned()),
                };
                if result.is_ok() {
                    f.mark = Some(m.clone());
                }
                leq_log::lock(&f.log).mark_written(k.0, &m, result);
            }
            self.files.insert(k, f);
        }
    }

    /// The A/C/Z file of `f` is now `rel`: its mark is written beside it and the old one
    /// removed, so a mark never lies beside a file it does not bound.
    fn move_mark(&self, f: &LogFile, rel: &str) {
        if f.kind != Kind::Spl {
            return;
        }
        if let Some(m) = &f.mark {
            let p = log_mark::path_of(&self.dir.join(rel));
            if let Err(e) = log_mark::write(&p, m) {
                tracing::warn!("autosave: high-water mark {}: {e}", p.display());
            }
        }
        if let (Some(_), Some(old)) = (&f.mark, &f.rel) {
            let _ = fs::remove_file(log_mark::path_of(&self.dir.join(old)));
        }
    }

    /// Shutdown: every log's rows appended and synced.
    pub(crate) fn close_all(&mut self) {
        self.finish_ended();
        let files = std::mem::take(&mut self.files);
        for (_, f) in files {
            self.close(f);
        }
    }

    /// The files of the logs of `measurements`, for the manifest.
    pub(crate) fn linked(&self, meters: &[MeasId]) -> Vec<SavedSplLogFile> {
        self.files
            .iter()
            .filter(|((m, kind), _)| *kind == Kind::Spl && meters.contains(m))
            .filter_map(|((m, _), f)| {
                f.rel.as_ref().map(|rel| SavedSplLogFile {
                    meas: *m,
                    file: rel.clone(),
                    bands: self
                        .files
                        .get(&(*m, Kind::Bands))
                        .and_then(|b| b.rel.clone()),
                })
            })
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn path_of(&self, meas: MeasId) -> Option<PathBuf> {
        self.files
            .get(&(meas, Kind::Spl))
            .and_then(|f| f.rel.as_ref())
            .map(|r| self.dir.join(r))
    }
}
