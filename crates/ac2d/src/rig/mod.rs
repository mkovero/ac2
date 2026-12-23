//! The rig's settings the daemon keeps across restarts: the max level, the output labels, the rig's own SPL meters, whether the daemon
//! reopens their audio at start, whether it resumes the stream it had open, and where cues
//! go. They belong to the rig, not to a
//! session: a loaded session must never raise the level limit, the wiring outlives any
//! session, and a meter watching a noise limit must keep watching whatever session a client
//! loads.
//!
//! One small JSON file in the daemon's config directory, written atomically (temporary file,
//! synced, renamed), the copy before the last write kept beside it. Read section by section
//! ([`file`]): a section that cannot be read costs only itself — the file is set aside as
//! damaged, that section taken from the previous copy where it reads there, the rest kept,
//! and the file written again with what was read. A file that cannot be read at all is set
//! aside and its previous copy read instead. A file that cannot be moved out of the way is
//! never written: every change is refused with the reason, so a lowered limit is never
//! silently replaced. A file of the format version before the current one is upgraded and
//! read like a current one ([`upgrade`]), its original kept beside it; one of any other
//! version, older or newer, is set aside (renamed, never deleted) and nothing is read
//! from it.

mod file;
pub(crate) use file::VERSION as FILE_VERSION;
mod keep;
mod upgrade;

use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use ac2_proto::ProtoError;
use ac2_proto::model::{
    ArtnetFade, ArtnetTarget, ColourFamily, LevelsSettings, MaxLevelNotStored, MeasConfig,
    Measurement, OutputSetup, PaneLayout, RigPeer, StreamConfig,
};
use ac2_proto::units::{Db, Dbfs, MeasId};
use ac2_traces::session::SavedMeasurement;
use serde::Serialize;

use crate::util::{internal, refused};
use file::{Read, VERSION};
use keep::set_aside;

/// A rig SPL meter as the rig settings keep it: what the operator set for it, and nothing
/// a session measurement holds for its session (compare picks, display offset, delay).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct RigMeter {
    pub(crate) id: MeasId,
    pub(crate) config: MeasConfig,
    /// Running when last changed (restarted at start when a stream opens).
    pub(crate) running: bool,
    /// Colour family the operator chose; `None`: the one the id gives.
    pub(crate) colour: Option<ColourFamily>,
    /// The panes clients show while it is selected; `None`: none of its own.
    pub(crate) layout: Option<PaneLayout>,
    /// Whether its live curves are drawn (its level on the meter wall).
    pub(crate) visible: bool,
}

impl RigMeter {
    /// What the rig settings keep of `m`.
    pub(crate) fn of(m: &Measurement) -> Self {
        Self {
            id: m.id,
            config: m.config.clone(),
            running: m.running,
            colour: m.colour,
            layout: m.layout.clone(),
            visible: m.visible,
        }
    }

    /// As a session file keeps a measurement (the rig log directory's manifest is one).
    pub(crate) fn saved(&self) -> SavedMeasurement {
        SavedMeasurement {
            id: self.id,
            config: self.config.clone(),
            running: self.running,
            delay: None,
            colour: self.colour,
            layout: self.layout.clone(),
            offset: Db(0.0),
            polarity: ac2_proto::model::Polarity::Normal,
            coherence_mask: None,
            phase_reference: None,
            visible: self.visible,
            eq: Vec::new(),
            // An SPL meter makes no runs.
            next_run: 1,
        }
    }
}

/// What the file holds.
#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct RigSettings {
    /// The max level last set; `None`: never set.
    pub(crate) max_level_dbfs: Option<f64>,
    /// Who set it, by name ([`ac2_proto::model::MaxLevelBy`]); `None`: nobody, it is the
    /// level a start took by itself.
    pub(crate) max_level_by: Option<String>,
    /// Labelled outputs, sorted by channel.
    pub(crate) outputs: Vec<OutputSetup>,
    /// The rig's SPL meters, by id; session files never hold them.
    pub(crate) meters: Vec<RigMeter>,
    /// Reopen `monitor_stream` capture-only when the daemon starts.
    pub(crate) monitor_at_start: bool,
    /// The audio configuration of the last `stream.open` while rig meters existed.
    pub(crate) monitor_stream: Option<StreamConfig>,
    /// Reopen `resume_stream` whole (outputs and all, the generator disarmed) when the
    /// daemon starts.
    pub(crate) resume_at_start: bool,
    /// The stream a client opened and the daemon has open, while `resume_at_start` is on;
    /// `None` once a client closes it.
    pub(crate) resume_stream: Option<StreamConfig>,
    /// Where OSC cues go; `None`: nowhere.
    pub(crate) osc_target: Option<SocketAddr>,
    /// Where the Art-Net universe goes; `None`: nowhere.
    pub(crate) artnet_target: Option<ArtnetTarget>,
    /// How long the DMX channels take to move to a new cue frame.
    pub(crate) artnet_fade: ArtnetFade,
    /// Where the sACN universe goes; `None`: nowhere.
    pub(crate) sacn_target: Option<ac2_proto::model::SacnTarget>,
    /// The programme meters: ballistic, correlation window, over threshold, gate.
    pub(crate) levels: LevelsSettings,
    /// The rigs this one may take audio from (`rig.pair`, `rig.unpair`).
    pub(crate) peers: Vec<RigPeer>,
}

/// Where the rig settings live.
#[derive(Debug)]
pub(crate) struct RigStore {
    path: Option<PathBuf>,
    /// Why nothing may be written; the store is then read-only.
    read_only: Option<ReadOnly>,
    /// What reads a file of an older format version ([`upgrade::upgrade`]).
    upgrade: upgrade::Upgrader,
    /// The file was damaged at start and set aside.
    damage: Option<crate::damage::Damage>,
    /// The max level the file on disk holds, as last read whole or written: `None` when
    /// the file was missing, set aside, recovered or salvaged and not written since.
    stored: std::cell::Cell<Option<f64>>,
    /// The file on disk is damaged (kept as a copy, its replacement not yet written): it is
    /// never kept as the previous copy, so every write is [`Self::write`]'s damaged one
    /// until one succeeds.
    damaged_in_place: std::cell::Cell<bool>,
    /// What a write puts in the file's max level.
    level: LevelWrites,
}

/// Why the rig settings may not be written.
#[derive(Debug)]
enum ReadOnly {
    /// The file could not be read: a write would replace what was not read.
    Unreadable(String),
    /// The file was upgraded, or recovered from damage, and is in force, but its original
    /// (the old format's, or the damaged file) could not be kept beside it: a write would
    /// replace the only copy of it.
    NotStored(String),
}

/// A write of the rig settings that did not happen: the error for the journal and the
/// command's reply, and `why`, the same without the file's path for the state every
/// client reads.
#[derive(Debug)]
pub(crate) struct NotWritten {
    pub(crate) err: ProtoError,
    pub(crate) why: String,
}

/// What [`RigStore::store_level`] did with a level.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum LevelStored {
    /// The file holds it.
    Written,
    /// Not a level the file keeps (the outputs reach nothing).
    NotKept,
    /// A lowering the file could not keep: in force for this run only.
    ForThisRun(MaxLevelNotStored),
}

/// What a write of the rig settings puts in the file's max level.
#[derive(Debug, Clone, PartialEq)]
enum LevelWrites {
    /// The level in force: the outputs may reach loudspeakers, and it was set for them.
    InForce,
    /// The level the file held at start and who set it, unchanged (`None`: none). A level set while the
    /// outputs reach nothing (the simulated rig) says nothing about what loudspeakers on
    /// a real rig take: stored, the next start of a real daemon on the same settings would
    /// read it as the operator's and skip the quiet start.
    AsRead {
        level: Option<f64>,
        by: Option<String>,
    },
}

impl RigStore {
    /// Settings kept in memory only (tests, ephemeral daemons).
    pub(crate) fn memory() -> Self {
        Self {
            path: None,
            read_only: None,
            upgrade: upgrade::upgrade,
            damage: None,
            stored: std::cell::Cell::new(None),
            damaged_in_place: std::cell::Cell::new(false),
            level: LevelWrites::InForce,
        }
    }

    /// Where the daemon's outputs go, and the level the file held at start: where they
    /// reach nothing, the file keeps that level and the level in force lives only in memory.
    pub(crate) fn for_outputs(&mut self, reach: OutputsReach, read: &RigSettings) {
        self.level = match reach {
            OutputsReach::Loudspeakers => LevelWrites::InForce,
            OutputsReach::Nothing => LevelWrites::AsRead {
                level: read.max_level_dbfs,
                by: read.max_level_by.clone(),
            },
        };
    }

    /// Keeps a new max level in force (`gen.max_level`, the start's own level) with the rest
    /// of `s`; `in_force`: the level in force now. Where the outputs reach nothing the level
    /// is not stored and nothing else changed, so nothing is written and nothing can refuse
    /// it. A level below `in_force` that cannot be stored (the store read-only, or the
    /// write failing) is taken for this run anyway, with a warning: a lower level is always
    /// safe, and refusing it would keep the outputs louder than asked. The next start does
    /// not know of it. Anything else that cannot be stored is refused. Says which it was.
    pub(crate) fn store_level(
        &self,
        s: &RigSettings,
        in_force: f64,
    ) -> Result<LevelStored, ProtoError> {
        if self.level != LevelWrites::InForce {
            return Ok(LevelStored::NotKept);
        }
        let Err(NotWritten { err: e, why }) = self.persist_saying(s) else {
            return Ok(LevelStored::Written);
        };
        let lowering = s.max_level_dbfs.is_some_and(|l| l < in_force);
        let (true, Some(path)) = (lowering, &self.path) else {
            return Err(e);
        };
        // What a restart takes is said only as the file was read or last written.
        let (why, next, reason, restart_takes) = match &self.read_only {
            Some(ReadOnly::Unreadable(r)) => (
                format!("are unreadable ({r})"),
                "takes its level as this start did",
                format!("the rig settings are unreadable: {r}"),
                None,
            ),
            Some(ReadOnly::NotStored(r)) => (
                format!("cannot be stored ({r})"),
                "takes its level as this start did",
                format!("the rig settings cannot be stored: {r}"),
                None,
            ),
            None => (
                format!("could not be written ({})", e.msg),
                "takes the level last stored",
                why,
                self.stored_level(),
            ),
        };
        tracing::warn!(
            "max level lowered to {} for this run only, not stored: rig settings {} \
             {why}; the next start does not know of it and {next}",
            s.max_level_dbfs
                .map_or_else(|| "none".to_owned(), |l| format!("{l:.1} dBFS")),
            path.display()
        );
        Ok(LevelStored::ForThisRun(MaxLevelNotStored {
            reason,
            restart_takes: restart_takes.map(Dbfs),
        }))
    }

    /// The max level the file on disk holds, as last read whole or written; `None` when
    /// it may hold none or another.
    pub(crate) fn stored_level(&self) -> Option<f64> {
        self.stored.get()
    }

    /// What was found damaged at start, once.
    pub(crate) fn take_damage(&mut self) -> Option<crate::damage::Damage> {
        self.damage.take()
    }

    /// Reads `path`. Missing → nothing set. The previous format version → upgraded and read
    /// as a current file ([`upgrade`]). Another format version, older or newer → set aside,
    /// nothing set. Not a rig settings file at all (torn, garbage) → kept as damaged and
    /// replaced by its previous copy where that reads, else by nothing set
    /// ([`Self::recover_torn`]). Sections that cannot be read → kept as damaged, those
    /// sections from the previous copy where they read there, the rest kept, and the file
    /// replaced ([`Self::replace_damaged`]). The file is never moved away before it is
    /// replaced. A file that cannot be read at all, or kept → what could be read, and
    /// read-only.
    pub(crate) fn open(path: &Path) -> (Self, RigSettings) {
        Self::open_with(path, upgrade::upgrade)
    }

    /// [`Self::open`] with `upgrade` reading older formats; only tests pass another.
    fn open_with(path: &Path, upgrade: upgrade::Upgrader) -> (Self, RigSettings) {
        let mut store = Self {
            path: Some(path.to_owned()),
            read_only: None,
            upgrade,
            damage: None,
            stored: std::cell::Cell::new(None),
            damaged_in_place: std::cell::Cell::new(false),
            level: LevelWrites::InForce,
        };
        let text = match std::fs::read(path) {
            Ok(t) => t,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return (store, RigSettings::default());
            }
            Err(e) => {
                store.refuse(format!("cannot read it: {e}"));
                return (store, RigSettings::default());
            }
        };
        let (sections, lost) = match file::read(&text) {
            Ok(Read::File { sections, lost }) => (*sections, lost),
            Ok(Read::OtherVersion(v)) => {
                if let Some(r) = upgrade(v, &text) {
                    let s = store.open_previous(path, v, &text, r);
                    return (store, s);
                }
                let s = RigSettings {
                    max_level_dbfs: upgrade::lower_than_quiet(&text),
                    ..RigSettings::default()
                };
                store.other_version(path, v, s.max_level_dbfs);
                return (store, s);
            }
            Err(reason) => {
                let s = store.recover_torn(path, &text, &reason);
                return (store, s);
            }
        };
        if lost.is_empty() {
            let s = sections.settings();
            store.stored.set(s.max_level_dbfs);
            return (store, s);
        }
        let (s, reason) = salvage(path, sections, &lost, upgrade);
        // Written now, so that the next start reads it whole; what was not read stays in
        // the damaged copy.
        store.replace_damaged(path, &text, &s, reason);
        (store, s)
    }

    /// A file of another format version at `path`, `v`, that this build does not read: set
    /// aside whole, and the journal says what is lost with it. `lower`: the max level it
    /// holds, where that is below the quiet start: a lower limit is kept from any file.
    fn other_version(&mut self, path: &Path, v: u32, lower: Option<f64>) {
        let level = lower.map(|l| format!("its max level {l:.1} dBFS, below the quiet start"));
        let now_s = crate::util::wall_ns() / 1_000_000_000;
        let to = match set_aside(path, &format!("v{v}"), now_s) {
            Ok(to) => to,
            Err(e) => {
                self.refuse(format!(
                    "format version {v} (this ac2d reads {VERSION}) and it cannot be renamed \
                     out of the way ({e})"
                ));
                // The level in force is the start's to say (`Control::new`).
                self.damage = Some(crate::damage::Damage::other_version(
                    ac2_proto::model::StateFile::RigSettings,
                    path.to_owned(),
                    None,
                    (v, VERSION),
                    match &level {
                        Some(l) => format!("read only {l}; never written over ({e})"),
                        None => format!("never written over ({e})"),
                    },
                ));
                return;
            }
        };
        tracing::warn!(
            "rig settings {} are format version {v} (this ac2d reads {VERSION}); set aside as \
             {} and nothing read from it but {} — {LOST_WITH_IT} until set again",
            path.display(),
            to.display(),
            level.as_deref().unwrap_or(
                "that it holds no max level below the quiet start: the max level starts as \
                 with none stored (−50 dBFS; −10 dBFS on a simulated rig)"
            )
        );
        // The level in force is the start's to say (`Control::new`), once it is settled.
        self.damage = Some(crate::damage::Damage::other_version(
            ac2_proto::model::StateFile::RigSettings,
            path.to_owned(),
            Some(to),
            (v, VERSION),
            match &level {
                Some(l) => format!("read only {l}; {LOST_WITH_IT}"),
                None => format!("nothing read from it; {LOST_WITH_IT}"),
            },
        ));
    }

    pub(crate) fn refuse(&mut self, reason: String) {
        if let Some(p) = &self.path {
            tracing::error!(
                "rig settings {} are unreadable ({reason}); they will not be written — the \
                 max level starts as with none stored (−50 dBFS; −10 dBFS on a simulated rig) \
                 and cannot be raised, as a raise must be stored, until the file is fixed or \
                 moved away and ac2d restarted",
                p.display()
            );
        }
        self.read_only = Some(ReadOnly::Unreadable(reason));
    }

    /// Ok unless the file could not be read at start, or its upgrade cannot be stored.
    pub(crate) fn check(&self) -> Result<(), ProtoError> {
        match (&self.read_only, &self.path) {
            (Some(ReadOnly::Unreadable(reason)), Some(path)) => Err(refused(format!(
                "rig settings {} are unreadable ({reason}); they are never overwritten — \
                 fix or move the file away and restart ac2d",
                path.display()
            ))),
            (Some(ReadOnly::NotStored(reason)), Some(path)) => Err(refused(format!(
                "rig settings {} are in force but cannot be stored ({reason}); keep the file \
                 where it is, free space or make its directory writable, then restart ac2d",
                path.display()
            ))),
            _ => Ok(()),
        }
    }

    /// Writes `s` atomically. `Err` (the store read-only, or a write failed) leaves the file
    /// as it was, and the caller changes nothing.
    pub(crate) fn persist(&self, s: &RigSettings) -> Result<(), ProtoError> {
        self.persist_saying(s).map_err(|n| n.err)
    }

    /// [`Self::persist`], saying why a write did not happen in words that name no path on
    /// this host: they go to every client, the network's among them.
    pub(crate) fn persist_saying(&self, s: &RigSettings) -> Result<(), NotWritten> {
        self.write(s, self.damaged_in_place.get())
    }

    /// Why the store refuses every write, as [`Self::check`] says it, without the path.
    fn refused_why(&self) -> String {
        match &self.read_only {
            Some(ReadOnly::Unreadable(r)) => format!(
                "the rig settings are unreadable ({r}); fix or move the file away and restart \
                 ac2d"
            ),
            Some(ReadOnly::NotStored(r)) => format!(
                "the rig settings cannot be stored ({r}); free space or make their directory \
                 writable, then restart ac2d"
            ),
            None => "the rig settings cannot be stored".to_owned(),
        }
    }

    /// [`Self::persist`]; `damaged`: the file now there is damaged and kept elsewhere, so it
    /// is neither weighed nor kept as the previous copy, which stays as it is unless it
    /// holds a higher level.
    fn write(&self, s: &RigSettings, damaged: bool) -> Result<(), NotWritten> {
        self.check().map_err(|err| NotWritten {
            err,
            why: self.refused_why(),
        })?;
        let as_read;
        let s = match &self.level {
            LevelWrites::InForce => s,
            LevelWrites::AsRead { level, by } => {
                as_read = RigSettings {
                    max_level_dbfs: *level,
                    max_level_by: by.clone(),
                    ..s.clone()
                };
                &as_read
            }
        };
        let Some(path) = &self.path else {
            self.stored.set(s.max_level_dbfs);
            return Ok(());
        };
        let text = file::write(s).map_err(|e| {
            let why = format!("rig settings: {e}");
            NotWritten {
                err: internal(why.clone()),
                why,
            }
        })?;
        let failed = |e: std::io::Error| NotWritten {
            err: internal(format!("cannot write rig settings {}: {e}", path.display())),
            why: format!("cannot write rig settings: {e}"),
        };
        // The previous copy is what a start reads when this file is torn: it must never
        // hold a higher max level than the one now in force, or a torn write would raise
        // it. A copy that may (an old file or copy above the new level, holding none, or
        // unreadable as settings) is replaced by the new text first, and only then the file
        // itself: a failure or crash at either step leaves the file as it was and the copy
        // no higher. A copy holding no level counts as higher, as a start without one
        // comes up at −10 dBFS on a daemon whose outputs reach nothing; one holding a
        // level counts as higher than a write of none (a simulated daemon's, keeping the
        // file's own none), whose start is quiet.
        let above = |bytes: Option<Vec<u8>>| {
            bytes.is_some_and(|b| {
                copy_above(
                    sections_of_any(&b, self.upgrade)
                        .ok()
                        .map(|p| p.settings().max_level_dbfs),
                    s.max_level_dbfs,
                )
            })
        };
        let prev = crate::damage::prev_path(path);
        if damaged {
            if above(std::fs::read(&prev).ok()) {
                ac2_paths::write_private_atomic(&prev, &text).map_err(failed)?;
            }
            ac2_paths::write_private_atomic(path, &text).map_err(failed)?;
        } else if above(std::fs::read(path).ok()) || above(std::fs::read(&prev).ok()) {
            ac2_paths::write_private_atomic(&prev, &text).map_err(failed)?;
            ac2_paths::write_private_atomic(path, &text).map_err(failed)?;
        } else {
            crate::damage::write_with_prev(path, &text).map_err(failed)?;
        }
        self.damaged_in_place.set(false);
        self.stored.set(s.max_level_dbfs);
        Ok(())
    }
}

/// The settings of a file of which `lost` could not be read: each section not read taken
/// from the previous copy where it reads there, else as never set. Returns them and the
/// reason to report, naming every section and meter lost.
fn salvage(
    path: &Path,
    sections: file::Sections,
    lost: &[String],
    upgrade: upgrade::Upgrader,
) -> (RigSettings, String) {
    let unread = sections.unread();
    let sections = match previous(path, upgrade) {
        Some(prev) if !unread.is_empty() => sections.or(prev),
        _ => sections,
    };
    let still = sections.unread();
    let from_prev: Vec<_> = unread.iter().filter(|k| !still.contains(k)).collect();
    let mut what = String::from("read the rest");
    if !from_prev.is_empty() {
        what += &format!(
            "; {} from the previous copy {}",
            join(&from_prev),
            keep::name_of(&crate::damage::prev_path(path))
        );
    }
    if !still.is_empty() {
        what += &format!("; started without {}", join(&still));
    }
    (
        sections.settings(),
        format!("not read: {}; {what}", lost.join("; ")),
    )
}

/// The settings in a previous copy, each section not read there as never set. One of the
/// previous format version is upgraded; one whose upgrade is refused holds only the level
/// it carries ([`upgrade::Refused::carry`]), so a torn file never starts above it.
fn read_whole(text: &[u8], upgrade: upgrade::Upgrader) -> Result<RigSettings, String> {
    sections_of(text, upgrade).map(file::Sections::settings)
}

/// Whether a copy on disk whose max level reads `was` (`None`: unreadable as settings;
/// `Some(None)`: no level) may let a torn write start louder than `now`, the level being
/// written: then the copy is replaced first.
fn copy_above(was: Option<Option<f64>>, now: Option<f64>) -> bool {
    match (was, now) {
        (Some(Some(was)), Some(now)) => was > now,
        (Some(Some(_)), None) => true,
        (_, None) => false,
        _ => true,
    }
}

/// The sections of the previous copy of `path`, read as [`read_whole`] reads it.
fn previous(path: &Path, upgrade: upgrade::Upgrader) -> Option<file::Sections> {
    let text = std::fs::read(crate::damage::prev_path(path)).ok()?;
    sections_of(&text, upgrade).ok()
}

/// The sections of `text`, a previous copy: a current file or one of the previous version
/// (upgraded, or refused: only its carried level); never resume stream at start, and never a
/// max level above the quiet start.
fn sections_of(text: &[u8], upgrade: upgrade::Upgrader) -> Result<file::Sections, String> {
    sections_of_any(text, upgrade).map(|mut s| {
        // A previous copy is older than the last write, which may have been a client's
        // close or the setting turned off: neither the setting nor the stream it names
        // opens anything on its word, and a section lost with the file reads as off.
        s.resume_at_start = None;
        s.resume_stream = None;
        // Nor does its max level pass for the operator's: it was in force once, and a
        // lowering since may be the very write that was lost.
        s.max_level_dbfs = s.max_level_dbfs.map(upgrade::held_quiet);
        s.max_level_by = None;
        s
    })
}

fn sections_of_any(text: &[u8], upgrade: upgrade::Upgrader) -> Result<file::Sections, String> {
    match file::read(text)? {
        Read::File { sections, .. } => Ok(*sections),
        Read::OtherVersion(v) => match upgrade(v, text) {
            Some(Ok(u)) => Ok(u.sections),
            Some(Err(r)) => Ok(file::Sections {
                max_level_dbfs: r.carry.map(Some),
                ..file::Sections::default()
            }),
            None => Err(format!("format version {v} (this ac2d reads {VERSION})")),
        },
    }
}

fn join(keys: &[impl AsRef<str>]) -> String {
    keys.iter()
        .map(AsRef::as_ref)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Everything but the max level a rig settings file holds, as the journal names it when
/// the file is not read.
pub(crate) const LOST_WITH_IT: &str = "the rig meters, output labels, monitor at start, resume stream at \
                            start, cue targets (OSC, Art-Net, sACN), programme meter settings \
                            and paired rigs it held are gone";

/// The max level a rig starts with when none was stored and its outputs can reach
/// loudspeakers, dBFS RMS. A rig nobody has set up
/// yet, or one whose file was lost, may have any amplifier and speaker behind its outputs:
/// it must not start able to play loud. −50 dBFS still reaches the speakers audibly enough
/// to check the wiring, and the operator raises it, live, to what the system takes.
pub(crate) const UNSTORED_START_DBFS: f64 = -50.0;

/// The max level a daemon whose outputs reach nothing starts with when none was stored,
/// dBFS RMS: a simulated rig is ready to measure, and nobody can hear it.
pub(crate) const SIMULATED_START_DBFS: f64 = -10.0;

/// Where a daemon's outputs can go, which decides how it starts with no level stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OutputsReach {
    /// At least one offered backend is a real audio API: loudspeakers may be behind it.
    Loudspeakers,
    /// Only the simulated device or a replay: nothing outside the process hears it.
    Nothing,
}

impl OutputsReach {
    /// Of the backends a daemon offers: any one that reaches loudspeakers decides it, as a
    /// stream may open on it.
    pub(crate) fn of(kinds: impl IntoIterator<Item = ac2_audio::BackendKind>) -> Self {
        if kinds
            .into_iter()
            .any(ac2_audio::BackendKind::reaches_loudspeakers)
        {
            Self::Loudspeakers
        } else {
            Self::Nothing
        }
    }
}

/// The level a start takes with none stored.
pub(crate) fn unstored_level(reach: OutputsReach) -> f64 {
    match reach {
        OutputsReach::Loudspeakers => UNSTORED_START_DBFS,
        OutputsReach::Nothing => SIMULATED_START_DBFS,
    }
}

/// The max level the daemon starts with: the one stored, else [`unstored_level`]; the start
/// stores what this returns. A level the file holds but that cannot be read is `None` here,
/// so the start is the same as with no file.
pub(crate) fn start_level(saved: Option<f64>, reach: OutputsReach) -> f64 {
    saved.unwrap_or_else(|| unstored_level(reach))
}

/// `current` with `rows` applied by channel (a `None` label removes the row), sorted.
pub(crate) fn upsert_outputs(current: &[OutputSetup], rows: &[OutputSetup]) -> Vec<OutputSetup> {
    let mut out: Vec<OutputSetup> = current
        .iter()
        .filter(|c| rows.iter().all(|r| r.channel != c.channel))
        .cloned()
        .collect();
    out.extend(rows.iter().filter(|r| r.label.is_some()).cloned());
    out.sort_by_key(|o| o.channel);
    out
}

#[cfg(test)]
mod tests;
