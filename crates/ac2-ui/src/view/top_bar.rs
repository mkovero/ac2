//! What the top bar says, from the app's state: the inputs of [`ac2_scene::top_bar::bar`].
//! No drawing here.

use std::time::Instant;

use ac2_scene::autosave::AutosaveTone;
use ac2_scene::recording::RecordingTone;
use ac2_scene::top_bar::{Bar, BarAudio, BarInputs, BarLink, BarSession, Note, Place, Tone};

use crate::app::App;
use crate::keys::{CommandId, Scope};
use crate::state::ConnState;

/// The first key of a global command, as shown in the bar.
pub(super) fn key_hint(app: &App, c: CommandId) -> String {
    app.keymap
        .chords(c, Scope::Global)
        .first()
        .map_or_else(|| "—".into(), |k| k.label())
}

impl App {
    /// What the line says after the session: an autosave, a recording, a replay.
    fn bar_notes(&self) -> Vec<Note> {
        let st = &self.state;
        let wall = super::now().wall;
        let mut notes = Vec::new();
        if let Some(l) = st.autosave_label(wall) {
            notes.push(Note {
                text: l.text,
                tone: match l.tone {
                    AutosaveTone::Quiet | AutosaveTone::Busy => Tone::Dim,
                    AutosaveTone::Warning => Tone::Warn,
                },
                hover: Some(l.detail),
            });
        }
        if let Some(l) = st.recording_label() {
            notes.push(Note {
                text: l.text,
                tone: match l.tone {
                    RecordingTone::Recording => Tone::Fault,
                    RecordingTone::Quiet => Tone::Dim,
                    RecordingTone::Warning => Tone::Warn,
                },
                hover: Some(l.detail),
            });
        }
        // The banner's detail does not fit a banner row; the note's hover holds it whole.
        if let Some(t) = st.set_aside_files() {
            notes.push(Note {
                text: t.note,
                tone: Tone::Warn,
                hover: Some(t.hover),
            });
        }
        if let Some(t) = st.replay_label() {
            notes.push(Note {
                text: t,
                tone: Tone::Armed,
                hover: Some(ac2_scene::recording::REPLAY_DETAIL.to_owned()),
            });
        }
        notes
    }

    /// The top bar as of `now`: the rig shown and the line after it.
    pub fn top_bar(&self, now: Instant) -> Bar {
        let st = &self.state;
        let wall = super::now().wall;
        let rig = st.rig_name(st.active());
        let host = st.rig_host(&st.rig);
        let place = match &host {
            Some(host) => Place::Remote { host },
            None => Place::Local,
        };
        let (target, server, link) = match &st.rig.conn {
            ConnState::Connecting { target } => (target, None, BarLink::Connecting),
            ConnState::Failed {
                target,
                error,
                down,
            } => (target, None, BarLink::Failed { error, down: *down }),
            ConnState::Connected { target, server, .. } => (
                target,
                Some(server.as_str()),
                BarLink::Connected {
                    responding: st.rig.mirror.as_ref().is_some_and(|m| m.responding(now)),
                    restoring: st.rig.mirror.as_ref().is_some_and(|m| m.restoring),
                    synced: st.rig.mirror.as_ref().is_some_and(|m| m.synced()),
                    view_only: st.view_only(),
                },
            ),
        };
        let stopped = crate::scenes::audio_stopped(st, wall);
        let stopped_hover = stopped
            .as_ref()
            .map(|t| ac2_scene::chrome::stopped_hover(&t.banner, &t.detail));
        let open = st.daemon().and_then(|s| s.stream.open.as_ref());
        let stream_line = open.map(ac2_scene::audio::stream_line);
        let no_audio = st.no_audio_line(&self.keymap);
        let audio = match (open, &stream_line, &stopped, &stopped_hover) {
            (Some(_), _, Some(t), Some(hover)) => Some(BarAudio::Stopped {
                text: &t.bar,
                hover,
            }),
            (Some(o), Some(line), ..) => Some(BarAudio::Open {
                device: &o.input_device.0,
                line,
            }),
            _ if st.daemon().is_some() => Some(BarAudio::None { text: &no_audio }),
            _ => None,
        };
        // A daemon that stopped answering has no current figures.
        let daemon = st
            .rig
            .mirror
            .as_ref()
            .filter(|m| m.responding(now))
            .and_then(|m| m.health.as_ref());
        let wanted_fps = 1.0 / st.display_period().as_secs_f64();
        let health = ac2_scene::health::health_line(&self.health.inputs(
            daemon,
            st.rig.daemon_addr.as_deref(),
            wanted_fps,
            now,
        ));
        let working = st.daemon().map(|_| st.working_label(wall));
        ac2_scene::top_bar::bar(&BarInputs {
            rig: &rig,
            place,
            target,
            server,
            link,
            audio,
            health,
            session: working.as_ref().map(|l| BarSession {
                text: &l.text,
                unsaved: l.unsaved,
                detail: &l.detail,
            }),
            notes: self.bar_notes(),
            alarm: st.system_time_note(now),
        })
    }
}
