//! The autosave indicator: `autosaved 5 min ago`, `saving…`, `autosave failed: <reason>`.
//! Shared by the app's top bar and `ac2 session status`. Also the SPL logs the daemon
//! cannot write (`LOG NOT SAVED · disk full`), and the state files the daemon did not read
//! at start, found damaged (`FILE DAMAGED · rig settings`) or written by another format
//! version (`OTHER FORMAT · rig settings`), for the banners and `ac2 status`.

use ac2_proto::model::{
    Autosave, AutosaveState, DamagedFile, LogWriteFailure, MeasScope, Measurement, MeterLog,
    SetAsideCause, StateFile,
};
use ac2_proto::units::{MeasId, WallNs};

use crate::format;
use crate::time::{self, ClockOffset};

/// Longest failure reason in the label; the whole reason is in [`AutosaveLabel::detail`].
pub const MAX_REASON_CHARS: usize = 60;

/// How the label is coloured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutosaveTone {
    /// Saved, or on with nothing to save yet: dim.
    Quiet,
    /// A change is being written.
    Busy,
    /// The last write failed: warning colour.
    Warning,
}

/// The indicator.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutosaveLabel {
    /// Shown text.
    pub text: String,
    /// Colour.
    pub tone: AutosaveTone,
    /// Longer text on hover.
    pub detail: String,
}

fn shorten(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_owned()
    } else {
        let mut t: String = s.chars().take(max.saturating_sub(1)).collect();
        t.push('…');
        t
    }
}

/// A rig that started and is still reading its stored session.
pub const RESTORING: &str = "restoring the session";

/// The indicator for `a`, or `None` when the daemon does not autosave. Ages are on the
/// daemon clock (`offset`).
pub fn autosave_label(
    a: &Autosave,
    client_now: WallNs,
    offset: ClockOffset,
) -> Option<AutosaveLabel> {
    let when = |at: WallNs| format::ago(time::age_s(at, client_now, offset));
    let last = a.saved_at.map_or_else(
        || "nothing written yet".to_owned(),
        |t| format!("last written {}", when(t)),
    );
    Some(match &a.state {
        AutosaveState::Off => return None,
        AutosaveState::Restoring => AutosaveLabel {
            text: format!("{RESTORING}…"),
            tone: AutosaveTone::Busy,
            detail: "The rig started and is still reading its stored session".to_owned(),
        },
        AutosaveState::Saved => match a.saved_at {
            Some(t) => AutosaveLabel {
                text: format!("autosaved {}", when(t)),
                tone: AutosaveTone::Quiet,
                detail: "Restored when the daemon restarts".to_owned(),
            },
            None => AutosaveLabel {
                text: "autosave on".to_owned(),
                tone: AutosaveTone::Quiet,
                detail: "Nothing to save yet".to_owned(),
            },
        },
        AutosaveState::Pending => AutosaveLabel {
            text: "saving…".to_owned(),
            tone: AutosaveTone::Busy,
            detail: last.clone(),
        },
        AutosaveState::Failed { reason } => AutosaveLabel {
            text: format!("autosave failed: {}", shorten(reason, MAX_REASON_CHARS)),
            tone: AutosaveTone::Warning,
            detail: format!("Autosave failed: {reason}. Retrying."),
        },
        AutosaveState::OffThisRun { reason } => AutosaveLabel {
            text: "autosave off".to_owned(),
            tone: AutosaveTone::Warning,
            detail: format!("Off this run: {reason}."),
        },
    })
}

/// What the LOG NOT SAVED banner says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogFailureText {
    /// `LOG NOT SAVED · <reason>` (the longest-failing log's reason).
    pub banner: String,
    /// Which logs, for how long, and that it is retried.
    pub detail: String,
}

/// How often the daemon tries a failing log again (its append interval).
pub const LOG_RETRY_S: u64 = 30;

fn log_name(log: MeterLog) -> &'static str {
    match log {
        MeterLog::Spl => "SPL log",
        MeterLog::Bands => "band log",
    }
}

/// One line per failing log: `SPL log of Main not saved for 12 min: disk full`. `name`
/// gives a meter's name (`None`: the id is shown). Ages are on the daemon clock
/// (`offset`).
pub fn log_failure_lines(
    failures: &[LogWriteFailure],
    name: impl Fn(MeasId) -> Option<String>,
    client_now: WallNs,
    offset: ClockOffset,
) -> Vec<String> {
    failures
        .iter()
        .map(|f| {
            let who = name(f.meas).unwrap_or_else(|| format!("measurement {}", f.meas.0));
            format!(
                "{} of {who} not saved for {}: {}",
                log_name(f.log),
                format::age(time::age_s(f.since, client_now, offset)),
                f.reason
            )
        })
        .collect()
}

/// What a rig meter without a log on disk for the run reads.
pub const NO_LOG_THIS_RUN: &str = "no log this run";

/// One line per rig meter that keeps no log on disk for the run (its log folder held at
/// start, [`Autosave::rig_logs_held`]): `Stage: no log this run`.
pub fn no_log_lines(a: &Autosave, measurements: &[Measurement]) -> Vec<String> {
    if !a.rig_logs_held {
        return Vec::new();
    }
    measurements
        .iter()
        .filter(|m| m.config.scope == MeasScope::Rig)
        .map(|m| format!("{}: {NO_LOG_THIS_RUN}", m.config.name))
        .collect()
}

/// The LOG NOT SAVED banner, or `None` while every log is on disk. The Leq history on
/// screen is complete either way; what is missing is its copy on disk, which a restart, a
/// session save or an export would need. `no_log`: the [`no_log_lines`], never retried.
pub fn log_failure_text(
    failures: &[LogWriteFailure],
    no_log: &[String],
    name: impl Fn(MeasId) -> Option<String>,
    client_now: WallNs,
    offset: ClockOffset,
) -> Option<LogFailureText> {
    let oldest = failures.iter().min_by_key(|f| f.since);
    let reason = match oldest {
        Some(o) => shorten(&o.reason, MAX_REASON_CHARS),
        None if !no_log.is_empty() => NO_LOG_THIS_RUN.to_owned(),
        None => return None,
    };
    let mut detail = Vec::new();
    if oldest.is_some() {
        let lines = log_failure_lines(failures, name, client_now, offset);
        detail.push(format!(
            "{}; retried every {LOG_RETRY_S} s",
            lines.join("; ")
        ));
    }
    detail.extend(no_log.iter().cloned());
    Some(LogFailureText {
        banner: format!("LOG NOT SAVED · {reason}"),
        detail: detail.join("; "),
    })
}

/// What the banner and the top bar note for the files not read at start say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DamageText {
    /// `FILE DAMAGED · <what>` / `OTHER FORMAT · <what>` (one file, or `<n> files`), or
    /// `FILES SET ASIDE · <d> damaged, <o> other format` when both (`FILES NOT READ` when
    /// any of them could not be moved). When rig settings gave
    /// no max level, `started at −50.0 dBFS` comes second, so a narrow row drops it last.
    pub banner: String,
    /// A [`damaged_file_lines`] line per file, joined by `; `: the banner's right side,
    /// drawn only where the row has room.
    pub detail: String,
    /// The top bar note, always shown: `1 file set aside` / `3 files set aside`, or
    /// `… not read` when any of them could not be moved.
    pub note: String,
    /// The note's hover: a [`hover_lines`] line per file, at most [`HOVER_LINES`] lines.
    pub hover: String,
}

/// What a state file holds, as the operator calls it.
pub fn state_file_name(k: StateFile) -> &'static str {
    match k {
        StateFile::Autosave => "autosave",
        StateFile::Trace => "trace file",
        StateFile::SplLog => "SPL log",
        StateFile::BandLog => "band log",
        StateFile::Working => "working state",
        StateFile::RigSettings => "rig settings",
        StateFile::RigLogs => "rig meters' logs",
        StateFile::Calibrations => "calibrations",
        StateFile::ServerKey => "server key",
        StateFile::AuthorizedClients => "authorized clients",
        StateFile::RigId => "rig id",
        StateFile::NetworkSettings => "network setting",
        StateFile::Plan => "plan file",
    }
}

/// Why a file was not read, in a word: the row label of `ac2 status`.
pub fn set_aside_label(c: SetAsideCause) -> &'static str {
    match c {
        SetAsideCause::Damaged => "damaged",
        SetAsideCause::OtherVersion { .. } => "other format",
    }
}

fn file_name(p: &str) -> &str {
    p.rsplit(['/', '\\']).next().unwrap_or(p)
}

/// One line per file not read. Damaged: `rig settings rig.json damaged: <reason>; set aside
/// as rig.json.damaged-1792191433`. Another format version: `rig settings rig.json set
/// aside: written by format 16, this build reads 18; <reason> · kept as rig.json.v16`; such
/// a file is whole, so the line names no fault, only the versions and what the daemon did
/// without it. One left where it was reads `not read:` instead of `set aside:`, and ends
/// `· could not be set aside` (a plan, never moved: `· left where it is`).
pub fn damaged_file_lines(files: &[DamagedFile]) -> Vec<String> {
    files
        .iter()
        .map(|d| {
            let what = state_file_name(d.kind);
            let name = file_name(&d.path);
            match d.cause {
                SetAsideCause::Damaged => {
                    let aside = d
                        .set_aside_as
                        .as_deref()
                        .map_or_else(String::new, |a| format!("; set aside as {}", file_name(a)));
                    format!("{what} {name} damaged: {}{aside}", d.reason)
                }
                SetAsideCause::OtherVersion { found, reads } => {
                    let kept = match (d.set_aside_as.as_deref(), d.kind) {
                        (Some(a), _) => format!("kept as {}", file_name(a)),
                        // A plan of another version is never moved: the library skips it.
                        (None, StateFile::Plan) => "left where it is".to_owned(),
                        (None, _) => "could not be set aside".to_owned(),
                    };
                    // A file never moved is not said to be set aside.
                    let done = if d.set_aside_as.is_some() {
                        "set aside"
                    } else {
                        "not read"
                    };
                    format!(
                        "{what} {name} {done}: written by format {found}, this build reads \
                         {reads}; {} · {kept}",
                        d.reason
                    )
                }
            }
        })
        .collect()
}

/// The most lines the note's hover holds; past it the rest is counted, for `ac2 status`.
pub const HOVER_LINES: usize = 4;

/// The note's hover: a short line per file, `<what> <name>: other format, kept as <name>`,
/// `…: damaged, kept as <name>`, `…: damaged, still in place` or `…: not read, still in place`; past [`HOVER_LINES`]
/// the last line counts the rest (`+3 more · ac2 status`).
pub fn hover_lines(files: &[DamagedFile]) -> Vec<String> {
    let line = |d: &DamagedFile| {
        let what = state_file_name(d.kind);
        let name = file_name(&d.path);
        let done = match (d.cause, d.set_aside_as.as_deref()) {
            (SetAsideCause::Damaged, None) => "damaged, still in place".to_owned(),
            (SetAsideCause::OtherVersion { .. }, None) => "not read, still in place".to_owned(),
            (SetAsideCause::Damaged, Some(a)) => format!("damaged, kept as {}", file_name(a)),
            (SetAsideCause::OtherVersion { .. }, Some(a)) => {
                format!("other format, kept as {}", file_name(a))
            }
        };
        let full = format!("{what} {name}: {done}");
        shorten(&full, 80)
    };
    if files.len() <= HOVER_LINES {
        return files.iter().map(line).collect();
    }
    let shown = HOVER_LINES - 1;
    let mut out: Vec<String> = files[..shown].iter().map(line).collect();
    out.push(format!("+{} more · ac2 status", files.len() - shown));
    out
}

/// The banner for the files not read at start, or `None` when the daemon started on sound
/// files of its own format. It stays until the daemon restarts: what was lost (a trace, a
/// log, a setting, the max level) is for the operator to check, whenever they next look.
pub fn damage_text(files: &[DamagedFile]) -> Option<DamageText> {
    let damaged = files
        .iter()
        .filter(|d| d.cause == SetAsideCause::Damaged)
        .count();
    let other = files.len() - damaged;
    let what = match files {
        [] => return None,
        [one] => state_file_name(one.kind).to_owned(),
        many => format!("{} files", many.len()),
    };
    // A file left where it was is not said to be set aside.
    let all_moved = files.iter().all(|d| d.set_aside_as.is_some());
    let head = match (damaged, other) {
        (_, 0) => "FILE DAMAGED",
        (0, _) => "OTHER FORMAT",
        _ if all_moved => "FILES SET ASIDE",
        _ => "FILES NOT READ",
    };
    let what = match (damaged, other) {
        (d, o) if d > 0 && o > 0 => format!("{d} damaged, {o} other format"),
        _ => what,
    };
    // What the rig may play is the one consequence the operator must see at any width.
    let level = files
        .iter()
        .find_map(|d| d.start_max_level)
        .map(|l| format!(" · started at {} dBFS", format::fixed(l.0, 1)));
    let banner = format!("{head}{} · {what}", level.unwrap_or_default());
    let lines = damaged_file_lines(files);
    Some(DamageText {
        banner,
        detail: lines.join("; "),
        note: match (files.len(), all_moved) {
            (1, true) => "1 file set aside".to_owned(),
            (n, true) => format!("{n} files set aside"),
            (1, false) => "1 file not read".to_owned(),
            (n, false) => format!("{n} files not read"),
        },
        hover: hover_lines(files).join("\n"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn damaged_files() {
        assert_eq!(damage_text(&[]), None);
        let rig = DamagedFile {
            kind: StateFile::RigSettings,
            cause: SetAsideCause::Damaged,
            path: "/home/m/.config/ac2/rig.json".into(),
            set_aside_as: Some("/home/m/.config/ac2/rig.json.damaged-17".into()),
            reason: "EOF while parsing; read the previous copy".into(),
            start_max_level: None,
            at: WallNs(1),
        };
        let t = damage_text(std::slice::from_ref(&rig)).expect("text");
        assert_eq!(t.banner, "FILE DAMAGED · rig settings");
        assert_eq!(
            t.detail,
            "rig settings rig.json damaged: EOF while parsing; read the previous copy; \
             set aside as rig.json.damaged-17"
        );
        let log = DamagedFile {
            kind: StateFile::SplLog,
            cause: SetAsideCause::Damaged,
            path: "spl/1.csv".into(),
            set_aside_as: None,
            reason: "missing".into(),
            start_max_level: None,
            at: WallNs(1),
        };
        let t = damage_text(&[rig, log]).expect("text");
        assert_eq!(t.banner, "FILE DAMAGED · 2 files");
        assert!(
            t.detail.ends_with("; SPL log 1.csv damaged: missing"),
            "{}",
            t.detail
        );
    }

    fn other(
        kind: StateFile,
        path: &str,
        aside: Option<&str>,
        v: (u32, u32),
        r: &str,
    ) -> DamagedFile {
        DamagedFile {
            kind,
            cause: SetAsideCause::OtherVersion {
                found: v.0,
                reads: v.1,
            },
            path: path.into(),
            set_aside_as: aside.map(Into::into),
            reason: r.into(),
            start_max_level: None,
            at: WallNs(1),
        }
    }

    /// A file of another format version reads as whole and set aside, with both versions
    /// and what the daemon did without it; never as damaged.
    #[test]
    fn other_format_files() {
        let mut rig = other(
            StateFile::RigSettings,
            "/home/m/.config/ac2/rig.json",
            Some("/home/m/.config/ac2/rig.json.v16"),
            (16, 18),
            "no max level read: this start began at −50.0 dBFS; the rig meters are gone",
        );
        rig.start_max_level = Some(ac2_proto::units::Dbfs(-50.0));
        let t = damage_text(std::slice::from_ref(&rig)).expect("text");
        assert_eq!(
            t.banner,
            "OTHER FORMAT · started at −50.0 dBFS · rig settings"
        );
        let line = "rig settings rig.json set aside: written by format 16, this build reads 18; \
                    no max level read: this start began at −50.0 dBFS; the rig meters are gone \
                    · kept as rig.json.v16";
        assert_eq!(t.detail, line);
        assert_eq!(t.note, "1 file set aside");
        assert_eq!(
            t.hover,
            "rig settings rig.json: other format, kept as rig.json.v16"
        );
        let autosave = other(
            StateFile::Autosave,
            "/home/m/.local/share/ac2/autosave",
            Some("/home/m/.local/share/ac2/autosave.v53"),
            (53, 54),
            "started with an empty session",
        );
        let cal = other(
            StateFile::Calibrations,
            "/c/calibrations.json",
            None,
            (4, 5),
            "started with an empty store",
        );
        let plan = other(
            StateFile::Plan,
            "/p/hall.json",
            None,
            (2, 1),
            "left on disk, not in the plan library",
        );
        let lines = damaged_file_lines(&[autosave.clone(), cal.clone(), plan.clone()]);
        assert_eq!(
            lines,
            [
                "autosave autosave set aside: written by format 53, this build reads 54; \
                 started with an empty session · kept as autosave.v53",
                "calibrations calibrations.json not read: written by format 4, this build \
                 reads 5; started with an empty store · could not be set aside",
                "plan file hall.json not read: written by format 2, this build reads 1; left \
                 on disk, not in the plan library · left where it is",
            ]
        );
        let two = damage_text(&[autosave.clone(), rig.clone()]).expect("text");
        assert_eq!(two.banner, "OTHER FORMAT · started at −50.0 dBFS · 2 files");
        assert_eq!(two.note, "2 files set aside");
        assert_eq!(two.hover.lines().count(), 2);
        assert_eq!(
            damage_text(std::slice::from_ref(&autosave))
                .expect("text")
                .banner,
            "OTHER FORMAT · autosave"
        );
        let torn = DamagedFile {
            kind: StateFile::Working,
            cause: SetAsideCause::Damaged,
            path: "working.json".into(),
            set_aside_as: None,
            reason: "EOF".into(),
            start_max_level: None,
            at: WallNs(1),
        };
        // One never moved: not read, not set aside.
        let held = damage_text(&[torn.clone(), autosave.clone(), rig.clone()]).expect("text");
        assert_eq!(
            held.banner,
            "FILES NOT READ · started at −50.0 dBFS · 1 damaged, 2 other format"
        );
        assert_eq!(held.note, "3 files not read");
        let moved = DamagedFile {
            set_aside_as: Some("working.json.damaged-1".into()),
            ..torn.clone()
        };
        let all = damage_text(&[moved.clone(), autosave.clone(), rig.clone()]).expect("text");
        assert_eq!(
            all.banner,
            "FILES SET ASIDE · started at −50.0 dBFS · 1 damaged, 2 other format"
        );
        assert_eq!(all.note, "3 files set aside");
        assert_eq!(
            hover_lines(&[moved.clone(), cal.clone(), plan.clone(), torn.clone()]),
            [
                "working state working.json: damaged, kept as working.json.damaged-1",
                "calibrations calibrations.json: not read, still in place",
                "plan file hall.json: not read, still in place",
                "working state working.json: damaged, still in place",
            ]
        );
        let five = hover_lines(&[moved, cal, plan, torn, autosave]);
        assert_eq!(five.len(), HOVER_LINES);
        assert_eq!(five[3], "+2 more · ac2 status");
        assert_eq!(set_aside_label(SetAsideCause::Damaged), "damaged");
        assert_eq!(
            set_aside_label(SetAsideCause::OtherVersion { found: 1, reads: 2 }),
            "other format"
        );
    }

    const S: u64 = 1_000_000_000;

    fn at(state: AutosaveState, saved_at: Option<u64>) -> Autosave {
        Autosave {
            state,
            saved_at: saved_at.map(WallNs),
            log_failures: Vec::new(),
            rig_logs_held: false,
        }
    }

    #[test]
    fn labels() {
        let now = WallNs(10_000 * S);
        let off = ClockOffset::default();
        assert_eq!(
            autosave_label(&at(AutosaveState::Off, None), now, off),
            None
        );
        let l = |a| autosave_label(&a, now, off).expect("label");
        assert_eq!(l(at(AutosaveState::Saved, None)).text, "autosave on");
        assert_eq!(
            l(at(AutosaveState::Restoring, None)).text,
            "restoring the session…"
        );
        let saved = l(at(AutosaveState::Saved, Some(10_000 * S - 5 * S)));
        assert_eq!(saved.text, "autosaved just now");
        assert_eq!(saved.tone, AutosaveTone::Quiet);
        assert_eq!(
            l(at(AutosaveState::Saved, Some(10_000 * S - 300 * S))).text,
            "autosaved 5 min ago"
        );
        let busy = l(at(AutosaveState::Pending, Some(10_000 * S - 300 * S)));
        assert_eq!(
            (busy.text.as_str(), busy.tone),
            ("saving…", AutosaveTone::Busy)
        );
        assert!(
            busy.detail.contains("last written 5 min ago"),
            "{}",
            busy.detail
        );
    }

    #[test]
    fn a_failure_is_a_warning_with_the_reason() {
        let now = WallNs(10_000 * S);
        let reason = "/home/op/.local/share/ac2/autosave: No space left on device (os error 28)";
        let f = autosave_label(
            &at(
                AutosaveState::Failed {
                    reason: reason.into(),
                },
                None,
            ),
            now,
            ClockOffset::default(),
        )
        .expect("label");
        assert_eq!(f.tone, AutosaveTone::Warning);
        assert!(
            f.text.starts_with("autosave failed: /home/op/"),
            "{}",
            f.text
        );
        assert!(f.text.ends_with('…'));
        assert_eq!(
            f.text.chars().count(),
            "autosave failed: ".len() + MAX_REASON_CHARS
        );
        assert_eq!(f.detail, format!("Autosave failed: {reason}. Retrying."));
        let short = autosave_label(
            &at(
                AutosaveState::Failed {
                    reason: "disk full".into(),
                },
                None,
            ),
            now,
            ClockOffset::default(),
        )
        .expect("label");
        assert_eq!(short.text, "autosave failed: disk full");
    }

    /// Off for the run, the folder another version's: a warning saying why in full.
    #[test]
    fn off_this_run_is_a_warning_with_the_reason() {
        let reason = "autosave folder of another format; move it away, restart ac2d";
        let l = autosave_label(
            &at(
                AutosaveState::OffThisRun {
                    reason: reason.into(),
                },
                None,
            ),
            WallNs(S),
            ClockOffset::default(),
        )
        .expect("label");
        assert_eq!(l.text, "autosave off");
        assert_eq!(l.tone, AutosaveTone::Warning);
        assert_eq!(l.detail, format!("Off this run: {reason}."));
        assert!(l.detail.chars().count() <= 80, "{}", l.detail);
    }

    #[test]
    fn failing_logs_name_the_meter_the_reason_and_how_long() {
        let now = WallNs(10_000 * S);
        let off = ClockOffset::default();
        let name = |m: MeasId| (m == MeasId(1)).then(|| "Main".to_owned());
        assert_eq!(log_failure_text(&[], &[], name, now, off), None);
        let fails = [
            LogWriteFailure {
                meas: MeasId(1),
                log: MeterLog::Spl,
                reason: "disk full".into(),
                since: WallNs(10_000 * S - 720 * S),
            },
            LogWriteFailure {
                meas: MeasId(7),
                log: MeterLog::Bands,
                reason: "permission denied".into(),
                since: WallNs(10_000 * S - 5 * S),
            },
        ];
        let t = log_failure_text(&fails, &[], name, now, off).expect("banner");
        assert_eq!(t.banner, "LOG NOT SAVED · disk full");
        assert_eq!(
            t.detail,
            "SPL log of Main not saved for 12 min: disk full; band log of measurement 7 \
             not saved for 5.0 s: permission denied; retried every 30 s"
        );
        assert_eq!(
            log_failure_lines(&fails[..1], name, now, off),
            ["SPL log of Main not saved for 12 min: disk full"]
        );
    }

    /// Rig meters whose log folder was held at start: each named as without a log this
    /// run, in the LOG NOT SAVED banner too, never as retried.
    #[test]
    fn rig_meters_without_a_log_this_run() {
        let mut stage = ac2_proto::samples::spl_measurement();
        stage.config.scope = MeasScope::Rig;
        stage.config.name = "Stage".into();
        let session = ac2_proto::samples::spl_measurement();
        let mut a = at(AutosaveState::Saved, None);
        let ms = [stage, session];
        assert!(no_log_lines(&a, &ms).is_empty());
        a.rig_logs_held = true;
        let lines = no_log_lines(&a, &ms);
        assert_eq!(lines, ["Stage: no log this run"]);
        let name = |_| None;
        let t =
            log_failure_text(&[], &lines, name, WallNs(0), ClockOffset::default()).expect("banner");
        assert_eq!(t.banner, "LOG NOT SAVED · no log this run");
        assert_eq!(t.detail, "Stage: no log this run");
    }

    /// Ages are on the daemon clock: a daemon 2 min ahead wrote "just now" in its time.
    #[test]
    fn ages_use_the_clock_offset() {
        let now = WallNs(10_000 * S);
        let a = at(AutosaveState::Saved, Some(10_000 * S + 120 * S));
        let l = autosave_label(&a, now, ClockOffset(120 * S as i64)).expect("label");
        assert_eq!(l.text, "autosaved just now");
    }
}
