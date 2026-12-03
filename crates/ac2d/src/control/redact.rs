//! What a network client reads of the daemon host's file system: the base name of every
//! path, never where it lies. A session, a recording or a damaged file is told by its name;
//! the directories above it say who runs the rig and how its host is laid out, and a
//! network client cannot name a path anyway (`SessionRef::Path`, `RecordingRef::Path` are
//! the local pair's). The local pair (the OS user on the host) reads them whole.
//!
//! Applied to every reply to a network client ([`super::Control::answer`]) and to every
//! event sent on the network pair ([`change`]).

use std::path::Path;

use ac2_proto::event::Change;
use ac2_proto::model::{
    Autosave, AutosaveState, DamagedFile, RecordingRun, Rig, SessionOrigin, State, Stream,
    WorkingSession,
};
use ac2_proto::{ErrorDetail, ProtoError, ReplyBody};

use super::Setup;
use super::transfer::file_part;

/// The directories the state files lie in, longest first: a reason that says where a file
/// is (an error naming it) says it as the file's own `path` is told.
struct Hide(Vec<String>);

impl Hide {
    fn of(s: &Setup) -> Self {
        let files = [
            s.autosave.as_ref().map(|a| a.dir.as_path()),
            s.rig_logs.as_deref(),
            s.rig_settings.as_deref(),
            s.cal_store.as_deref(),
        ];
        Self::of_dirs(files.into_iter().flatten().filter_map(Path::parent))
    }

    /// The directories `dirs`, a root left out: stripping it would take every path apart.
    fn of_dirs<'a>(dirs: impl Iterator<Item = &'a Path>) -> Self {
        let mut dirs: Vec<String> = dirs
            .filter(|d| d.parent().is_some())
            .map(|d| d.display().to_string())
            .filter(|d| !d.is_empty())
            .collect();
        dirs.sort_by_key(|d| std::cmp::Reverse(d.len()));
        dirs.dedup();
        Self(dirs)
    }

    /// `text` with each of `whole` (paths) reduced to its name, and what is left under a
    /// state directory to its path there.
    fn reduce(&self, text: &mut String, whole: &[&str]) {
        for w in whole.iter().filter(|w| !w.is_empty()) {
            *text = text.replace(w, file_part(w));
        }
        // Either separator: Windows shows paths with `\`, and a path may mix them.
        for d in &self.0 {
            for sep in ['/', '\\'] {
                *text = text.replace(&format!("{d}{sep}"), "");
            }
        }
    }
}

fn base(path: &mut String) {
    let b = file_part(path).to_owned();
    *path = b;
}

fn working(w: &mut WorkingSession) {
    if let Some(SessionOrigin::Path { path }) = &mut w.origin {
        base(path);
    }
}

fn recording(r: &mut RecordingRun) {
    base(&mut r.path);
}

fn stream(s: &mut Stream) {
    if let Some(r) = s.open.as_mut().and_then(|o| o.replay.as_mut()) {
        base(&mut r.path);
    }
}

fn damaged(d: &mut DamagedFile, hide: &Hide) {
    let whole = [Some(d.path.clone()), d.set_aside_as.clone()];
    let whole: Vec<&str> = whole.iter().flatten().map(String::as_str).collect();
    hide.reduce(&mut d.reason, &whole);
    base(&mut d.path);
    if let Some(a) = &mut d.set_aside_as {
        base(a);
    }
}

fn rig(r: &mut Rig, hide: &Hide) {
    r.damaged_files.iter_mut().for_each(|d| damaged(d, hide));
}

fn autosave(a: &mut Autosave, hide: &Hide) {
    if let AutosaveState::Failed { reason } = &mut a.state {
        hide.reduce(reason, &[]);
    }
}

fn state(st: &mut State, hide: &Hide) {
    working(&mut st.working);
    if let Some(r) = &mut st.recording {
        recording(r);
    }
    stream(&mut st.stream);
    rig(&mut st.rig, hide);
    autosave(&mut st.autosave, hide);
}

/// A snapshot as a network client is sent it: inline in a reply, or as the bytes of a
/// snapshot transfer, which no reply redaction reaches.
pub(super) fn snapshot(s: &mut ac2_proto::StateSnapshot, setup: &Setup) {
    state(&mut s.state, &Hide::of(setup));
}

/// `c` as a network client is sent it, when that differs from what the local pair is sent.
pub(crate) fn change(c: &Change, setup: &Setup) -> Option<Change> {
    let mut c = match c {
        Change::Working(w) if matches!(w.origin, Some(SessionOrigin::Path { .. })) => c.clone(),
        Change::Recording(_) => c.clone(),
        Change::Stream(s) if s.open.as_ref().is_some_and(|o| o.replay.is_some()) => c.clone(),
        Change::Rig(r) if !r.damaged_files.is_empty() => c.clone(),
        Change::Autosave(a) if matches!(a.state, AutosaveState::Failed { .. }) => c.clone(),
        _ => return None,
    };
    match &mut c {
        Change::Working(w) => working(w),
        Change::Recording(r) => recording(r),
        Change::Stream(s) => stream(s),
        Change::Rig(r) => rig(r, &Hide::of(setup)),
        Change::Autosave(a) => autosave(a, &Hide::of(setup)),
        _ => {}
    }
    Some(c)
}

/// A reply as a network client is sent it.
pub(super) fn reply(result: &mut Result<ReplyBody, ProtoError>, setup: &Setup) {
    match result {
        Ok(body) => body_of(body, setup),
        Err(e) => {
            if let Some(ErrorDetail::CalStore { path, .. }) = &mut e.detail {
                base(path);
            }
        }
    }
}

fn body_of(body: &mut ReplyBody, setup: &Setup) {
    match body {
        ReplyBody::Stream(s) => stream(s),
        ReplyBody::Snapshot(s) => state(&mut s.state, &Hide::of(setup)),
        ReplyBody::Events(evs) => {
            for e in evs {
                if let Some(c) = change(&e.change, setup) {
                    e.change = c;
                }
            }
        }
        ReplyBody::SessionFile(f) => base(&mut f.path),
        ReplyBody::Sessions(fs) => fs.iter_mut().for_each(|f| base(&mut f.path)),
        ReplyBody::Recording(r) => recording(r),
        ReplyBody::Recordings(rs) => rs.iter_mut().for_each(|r| base(&mut r.path)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A state directory is stripped before either separator; a root is never stripped.
    #[test]
    fn a_state_directory_is_stripped_before_either_separator() {
        let hide = Hide::of_dirs(
            [
                Path::new("/"),
                Path::new("/home/op/.local/share/ac2"),
                Path::new(r"C:\Users\op\AppData\ac2"),
            ]
            .into_iter(),
        );
        let mut t = "cannot read /home/op/.local/share/ac2/autosave/session.json; \
                     C:\\Users\\op\\AppData\\ac2\\rig.json torn; /etc/hosts"
            .to_owned();
        hide.reduce(&mut t, &[]);
        assert_eq!(
            t,
            "cannot read autosave/session.json; rig.json torn; /etc/hosts"
        );
    }
}
