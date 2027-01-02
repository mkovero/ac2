//! Texts of the rig monitor and its OSC cues, shared by the measurement tree, the Rig
//! monitor settings page and the SPL limit editor: a cue state's word and colours, a cue
//! message as one typed line (`/light/1 1.0`) and back, the OSC target, the sending status.

use std::net::SocketAddr;

use ac2_proto::model::{
    CueState, DeviceSelector, MeasScope, Measurement, OUT_BASE, OpenStream, OscArg, OscMessage,
    OscPath, RecordingRef, ResumeProgress, Rig, StreamConfig,
};
use ac2_proto::units::MeasId;
use ac2_proto::{SourceNotCaptured, Warning};

use crate::primitives::Color;
use crate::theme::Theme;
use crate::time::Freshness;

/// The scope toggle of an SPL meter, as its row in the limit editor reads.
pub const KEEP_ON_RIG: &str = "Keep on rig (survives session loads)";
/// The rig group's header in the measurement tree.
pub const RIG: &str = "Rig";
/// The header of the session's measurements, under the rig group.
pub const SESSION: &str = "Session";
/// The message Send test starts with.
pub const DEFAULT_TEST: &str = "/ac2/test 1";
/// The Rig monitor settings page, as the sidebar and the tree name it.
pub const PAGE: &str = "Rig monitor";
/// The Rig monitor page's rows.
pub const TARGET_TITLE: &str = "OSC target";
pub const MONITOR_TITLE: &str = "Monitor at start";
pub const RESUME_TITLE: &str = "Resume stream at start";
pub const TEST_TITLE: &str = "Send test";
/// Under the target row.
pub const TARGET_NOTE: &str =
    "IP address and port of the receiver (a lighting desk, a stage display); empty: off";
/// Under the resume row.
pub const RESUME_NOTE: &str =
    "the stream open at the stop, outputs included, generator disarmed; a close leaves nothing";
/// Under the test row.
pub const TEST_NOTE: &str = "Enter sends this message once: an address, then its arguments";
/// The cues' section of an SPL meter's limit editor.
pub const CUES_TITLE: &str = "Cues";
/// What a cue's two lines are, under the cues' heading.
pub const CUES_NOTE: &str = "OSC: sent to the rig's OSC target when a state begins, then every \
                             second: an address, then arguments (/light/1 1.0). DMX: \
                             channel=value levels (12=255 13=0) held in the rig's Art-Net \
                             universe while the state is current";
/// The heading of a cue row's toggle that appends the measured level (`--append-level`).
pub const APPEND_TITLE: &str = "+ dB SPL";
/// What that toggle does, under the cues' heading.
pub const APPEND_NOTE: &str = "+ dB SPL: each OSC message of this row gets the measured level \
                               (dB SPL) as a last float argument; fault and DMX don't";
/// The heading over the rig's meters on the Rig monitor page.
pub const METERS_TITLE: &str = "Meters on the rig";
/// The Rig monitor page with no rig meter.
pub const NO_RIG_METERS: &str =
    "No meter on the rig: on an SPL meter's SPL / Leq page, turn on “Keep on rig”.";

/// The order a limit's cue fields are listed in: what matters most first.
pub const STATES: [CueState; 4] = [
    CueState::Over,
    CueState::Near,
    CueState::Ok,
    CueState::Fault,
];

/// A cue state as its chip and every text say it, in the words of the Leq tiles.
pub fn state_word(s: CueState) -> &'static str {
    match s {
        CueState::Ok => "OK",
        CueState::Near => "NEAR",
        CueState::Over => "OVER",
        CueState::Fault => "FAULT",
    }
}

/// A cue field's label in the limit editor.
pub fn field_title(s: CueState) -> &'static str {
    match s {
        CueState::Over => "Over",
        CueState::Near => "Near",
        CueState::Ok => "OK",
        CueState::Fault => "Fault",
    }
}

/// Background and text of a cue chip: over and near as the Leq tiles colour them; OK plain
/// with the level-OK colour; fault plain in the fault colour (the rig cannot judge, which
/// is not a level over its limit).
pub fn cue_colors(s: CueState, theme: &Theme) -> (Color, Color) {
    match s {
        CueState::Over => (theme.banner_fault.background, theme.banner_fault.text),
        CueState::Near => (theme.banner_warning.background, theme.banner_warning.text),
        CueState::Ok => (theme.plot_background, theme.level_ok),
        CueState::Fault => (theme.plot_background, theme.banner_fault.background),
    }
}

/// The state a meter's chip shows: its meter-wide cue's, else the worst of its cued
/// limits'; `None` when nothing of it is cued.
pub fn meter_state(rig: &Rig, meas: MeasId) -> Option<CueState> {
    let mine = rig.cues.iter().filter(|c| c.meas == meas);
    mine.clone()
        .find(|c| c.subject == ac2_proto::model::CueSubject::Meter)
        .map(|c| c.state)
        .or_else(|| mine.map(|c| c.state).max())
}

/// Whether `m` is kept by the rig rather than the session.
pub fn on_rig(m: &Measurement) -> bool {
    m.config.scope == MeasScope::Rig
}

/// An argument as typed: an integer bare, a float always with its point (so it reads
/// back a float), a string bare unless it would read back as a number or holds a space
/// or a quote: then quoted.
fn arg_text(a: &OscArg) -> String {
    match a {
        OscArg::Int(i) => i.to_string(),
        OscArg::Float(f) => {
            let s = f.to_string();
            if s.contains(['.', 'e', 'E']) || !f.is_finite() {
                s
            } else {
                format!("{s}.0")
            }
        }
        OscArg::Str(s) => {
            let plain = !s.is_empty()
                && !s
                    .chars()
                    .any(|c| c.is_whitespace() || c == '"' || c == '\\')
                && matches!(typed_arg(s), OscArg::Str(_));
            if plain {
                s.clone()
            } else {
                let esc = s.replace('\\', "\\\\").replace('"', "\\\"");
                format!("\"{esc}\"")
            }
        }
    }
}

/// An unquoted token: an `i32`, else a finite float written as a number, else a string.
fn typed_arg(t: &str) -> OscArg {
    if let Ok(i) = t.parse::<i32>() {
        return OscArg::Int(i);
    }
    let numeric = t
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_digit() || matches!(c, '-' | '+' | '.'));
    match t.parse::<f32>() {
        Ok(f) if numeric && f.is_finite() => OscArg::Float(f),
        _ => OscArg::Str(t.to_owned()),
    }
}

/// A cue message as one line: its address, then its arguments (`/light/1 1.0 "red"`).
/// Whether the level is appended is a toggle of its own, not part of the line.
pub fn message_text(m: &OscMessage) -> String {
    let mut s = m.path.as_str().to_owned();
    for a in &m.args {
        s.push(' ');
        s.push_str(&arg_text(a));
    }
    s
}

/// A typed cue line read back: empty is no message; else an address and its arguments,
/// split at spaces, `"…"` for a string with spaces (`\"`, `\\` inside). An integer reads
/// `i`, a number with a point `f`, anything else a string.
pub fn parse_message(text: &str, append_level: bool) -> Result<Option<OscMessage>, String> {
    let tokens = tokens(text)?;
    let Some((path, rest)) = tokens.split_first() else {
        return Ok(None);
    };
    let Token::Bare(path) = path else {
        return Err("an OSC address starts with '/'".into());
    };
    let path = OscPath::new(path.clone()).map_err(|e| e.to_string())?;
    let args = rest
        .iter()
        .map(|t| match t {
            Token::Bare(s) => typed_arg(s),
            Token::Quoted(s) => OscArg::Str(s.clone()),
        })
        .collect();
    Ok(Some(OscMessage {
        path,
        args,
        append_level,
    }))
}

enum Token {
    Bare(String),
    Quoted(String),
}

fn tokens(text: &str) -> Result<Vec<Token>, String> {
    let mut out = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
            continue;
        }
        if c == '"' {
            chars.next();
            let mut s = String::new();
            loop {
                match chars.next() {
                    None => return Err("a quoted argument is missing its closing \"".into()),
                    Some('"') => break,
                    Some('\\') => match chars.next() {
                        Some(e) => s.push(e),
                        None => return Err("a quoted argument is missing its closing \"".into()),
                    },
                    Some(x) => s.push(x),
                }
            }
            out.push(Token::Quoted(s));
        } else {
            let mut s = String::new();
            while let Some(&x) = chars.peek() {
                if x.is_whitespace() {
                    break;
                }
                s.push(x);
                chars.next();
            }
            out.push(Token::Bare(s));
        }
    }
    Ok(out)
}

/// The OSC target as typed: empty (or `off`) sends nowhere; else an IP address and port.
pub fn parse_target(text: &str) -> Result<Option<SocketAddr>, String> {
    let t = text.trim();
    if t.is_empty() || t.eq_ignore_ascii_case("off") {
        return Ok(None);
    }
    match t.parse::<SocketAddr>() {
        Ok(a) if a.port() != 0 => Ok(Some(a)),
        _ => Err(format!(
            "{t:?}: type an IP address and port, like 192.168.1.20:9000 (empty: off)"
        )),
    }
}

/// The OSC target in the field: the address, or empty when off.
pub fn target_text(t: Option<SocketAddr>) -> String {
    t.map_or_else(String::new, |a| a.to_string())
}

/// `OSC to 192.168.1.20:9000 · 12 sent · last error: …`; off: `OSC off`.
pub fn status_line(rig: &Rig) -> String {
    let mut s = match rig.osc_target {
        Some(a) => format!("OSC to {a} · {}", sent_text(rig.osc.sent)),
        None if rig.osc.sent > 0 => format!("OSC off · {}", sent_text(rig.osc.sent)),
        None => "OSC off".to_owned(),
    };
    if let Some(e) = &rig.osc.last_error {
        s.push_str(&format!(" · last error: {e}"));
    }
    s
}

fn sent_text(n: u64) -> String {
    if n == 1 {
        "1 message sent".into()
    } else {
        format!("{n} messages sent")
    }
}

/// The monitor-at-start choice as shown, and that a restart would not have the rig meters
/// or the stream as they are now while the rig settings file could not take them.
pub fn monitor_text(rig: &Rig) -> String {
    let what = if rig.monitor_at_start {
        "on: the rig meters run from daemon start, no client needed"
    } else {
        "off: the rig meters run while a client has the audio I/O open"
    };
    match &rig.monitor_not_stored {
        Some(e) => format!(
            "{what}; a restart takes the rig meters and stream as last stored: the change \
             could not be stored ({e})"
        ),
        None => what.to_owned(),
    }
}

/// A stream's device in words: the input device, and the output device when the stream
/// has outputs on another.
pub fn stream_devices(c: &StreamConfig) -> String {
    let dev = |d: &DeviceSelector| match d {
        DeviceSelector::Default => "default device".to_owned(),
        DeviceSelector::Id { id } => id.0.clone(),
    };
    let mut s = dev(&c.input_device);
    if c.output_channels > 0 && c.output_device != c.input_device {
        s.push_str(&format!(" (out: {})", dev(&c.output_device)));
    }
    s
}

/// A stream in a few words: `hw:UMC1820 · 3 in · 2 out · loopback`. The inputs are the
/// device's: its outputs read as sources are among the outputs already.
pub fn stream_short(c: &StreamConfig) -> String {
    let mut s = format!(
        "{} · {} in · {} out",
        stream_devices(c),
        c.input_channels.iter().filter(|&&c| c < OUT_BASE).count(),
        c.output_channels
    );
    if c.loopback.is_some() {
        s.push_str(" · loopback");
    }
    if !c.remote_inputs.is_empty() {
        s.push_str(&format!(" · {} from other rigs", c.remote_inputs.len()));
    }
    s
}

/// The stored stream's attempts in this run, with a stream open now (`open`) or not;
/// `None` when there are none to tell (resumed, nothing to resume, or a client opened or
/// closed a stream since).
pub fn resume_progress_text(rig: &Rig, open: bool) -> Option<String> {
    let dev = rig
        .resume_stream
        .as_ref()
        .map_or_else(|| "the stored device".to_owned(), stream_devices);
    match &rig.resume_progress {
        ResumeProgress::Idle => None,
        ResumeProgress::Waiting { window_s, error } => Some(format!(
            "resuming: waiting for {dev}, up to {window_s} s after the start ({error})"
        )),
        ResumeProgress::NotResumed {
            error,
            capture_only: false,
        } => Some(format!(
            "not resumed: {dev} did not open ({error}); open the stream by hand"
        )),
        ResumeProgress::NotResumed {
            error,
            capture_only: true,
        } if !open => Some(format!(
            "not resumed: {dev} did not open ({error}); the monitor opens it capture-only when \
             the device comes"
        )),
        ResumeProgress::NotResumed {
            error,
            capture_only: true,
        } => Some(format!(
            "not resumed: {dev} did not open ({error}); capture only for the rig meters \
             (monitor)"
        )),
    }
}

/// What the rig settings file holds to resume, when the last change to it could not be
/// written; `None` when the file holds what is in force.
fn not_stored_text(rig: &Rig) -> Option<String> {
    let e = rig.resume_not_stored.as_ref()?;
    Some(match &rig.resume_stream {
        Some(c) => format!(
            "a restart still reopens {}: the change could not be stored ({e})",
            stream_short(c)
        ),
        None => format!("a restart reopens nothing: the change could not be stored ({e})"),
    })
}

/// The resume-stream-at-start choice as shown: what a restart reopens, as the rig settings
/// file holds it, and this run's attempts (`open`: a stream is open now).
pub fn resume_text(rig: &Rig, open: bool) -> String {
    let on = if rig.resume_stream_at_start {
        "on"
    } else {
        "off"
    };
    let stored = not_stored_text(rig).unwrap_or_else(|| {
        match (rig.resume_stream_at_start, &rig.resume_stream) {
            (false, _) => "a restart does not reopen the stream".to_owned(),
            (true, None) => "nothing to resume (no stream open, or closed)".to_owned(),
            (true, Some(c)) => {
                format!("a restart reopens {}, generator disarmed", stream_short(c))
            }
        }
    });
    match resume_progress_text(rig, open) {
        Some(p) => format!("{on}: {p}; {stored}"),
        None => format!("{on}: {stored}"),
    }
}

/// What a restarted daemon opens by itself, beside the stream open now (`open`, `None`
/// when closed or replaying), with this run's attempts; `None` when it opens nothing and
/// nothing is being tried.
pub fn at_start_text(rig: &Rig, open: Option<&OpenStream>) -> Option<String> {
    let progress = resume_progress_text(rig, open.is_some());
    let open = open.map(OpenStream::as_opened);
    let open = open.as_ref();
    let monitor = rig.monitor_at_start;
    let reopens = match (&rig.resume_stream, rig.resume_not_stored.is_some()) {
        (_, true) => not_stored_text(rig),
        (Some(c), false) if rig.resume_stream_at_start && Some(c) == open => {
            Some("reopens this stream (resume)".to_owned())
        }
        (Some(c), false) if rig.resume_stream_at_start => {
            Some(format!("reopens {} (resume)", stream_short(c)))
        }
        _ if rig.resume_stream_at_start && monitor => {
            Some("nothing to resume; capture only for the rig meters (monitor)".to_owned())
        }
        _ if rig.resume_stream_at_start => Some("nothing to resume (resume on)".to_owned()),
        _ if monitor => Some("capture only for the rig meters (monitor)".to_owned()),
        _ => None,
    };
    match (progress, reopens) {
        (Some(p), Some(r)) => Some(format!("{p}; {r}")),
        (p, r) => p.or(r),
    }
}

/// The scope toggle's value as shown.
pub fn scope_text(on_rig: bool) -> &'static str {
    if on_rig {
        "on: kept by the rig, survives session loads"
    } else {
        "off: saved and loaded with the session"
    }
}

/// The append-level toggle's value as shown.
pub fn append_text(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

/// The rig group's header detail, longest first: the meters and how sending fares.
pub fn rig_details(meters: usize, rig: &Rig) -> Vec<String> {
    let n = if meters == 1 {
        "1 meter".to_owned()
    } else {
        format!("{meters} meters")
    };
    let osc = match rig.osc_target {
        Some(a) => format!("OSC to {a}"),
        None => "OSC off".to_owned(),
    };
    let mut long = format!("{n} · {osc}");
    if rig.osc.last_error.is_some() {
        long.push_str(" · send error");
    }
    vec![long, n]
}

/// A rig meter's line on the Rig monitor page: `FOH SPL · running · OVER`; how current it is
/// as the measurement list says it.
pub fn meter_line(
    m: &Measurement,
    freshness: Option<Freshness>,
    state: Option<CueState>,
) -> String {
    let run = crate::meas_list::state_text(m, freshness);
    match state {
        Some(s) => format!("{} · {run} · {}", m.config.name, state_word(s)),
        None => format!("{} · {run} · no cue", m.config.name),
    }
}

/// The toast after the daemon refused an edit made on settings another client changed
/// first: the shown settings are the rig's again.
pub fn conflict_toast(what: &str) -> String {
    format!("{what}: changed elsewhere — reloaded")
}

/// The warning when a measurement changed elsewhere while edits of it waited to be sent:
/// they were made on what the operator saw before, so none is sent.
pub fn edits_dropped(name: &str, n: usize) -> String {
    let edits = if n == 1 { "edit" } else { "edits" };
    format!("{name}: {n} later {edits} not sent — it changed elsewhere, shown as it is now")
}

/// The warning when the link to a rig went down (or another daemon answers there) while
/// measurement edits waited to be sent: the ids they name may be another measurement's.
pub fn edits_unsent_link(n: usize) -> String {
    let edits = if n == 1 { "edit" } else { "edits" };
    format!("{n} measurement {edits} not sent — the link to the rig went down")
}

/// The toast when the refused edit stays on its page, rebased on the newer settings.
pub fn conflict_kept_toast(what: &str) -> String {
    format!("{what}: changed elsewhere — not applied, your edits kept")
}

/// The line under a page whose Apply was refused as made on settings another client changed
/// first: the edits stay, and the next Apply is made on the newer settings.
pub const CHANGED_ELSEWHERE: &str = "changed elsewhere: Apply again overwrites with your edits";

/// [`CHANGED_ELSEWHERE`] on the Rig monitor page, where Enter applies a row.
pub const CHANGED_ELSEWHERE_ENTER: &str =
    "changed elsewhere: Enter again overwrites with your edit";

/// A reply's warning in words, the rig meters it lists by `names` (in its order); the same
/// sentences the CLI prints.
pub fn reply_warning(w: &Warning, names: &[String]) -> String {
    match w {
        Warning::RigMonitorBlind { .. } => format!(
            "rig SPL meter(s) {} stop metering until a stream opens again; their OSC cues \
             report fault",
            names.join(", ")
        ),
        Warning::RigMonitorMoved { .. } => format!(
            "rig SPL meter(s) {} now meter this device's inputs",
            names.join(", ")
        ),
        Warning::ResumeNotStored { .. }
        | Warning::MaxLevelNotStored { .. }
        | Warning::RecordingEnded { .. }
        | Warning::LineLevelUnusual { .. }
        | Warning::ArtnetNotConforming { .. }
        | Warning::ArtnetCannotOpen { .. }
        | Warning::ArtnetUniverseZero
        | Warning::OutputSourceAdded { .. }
        | Warning::OutputSourceNotCaptured { .. }
        | Warning::DmxSendFailed { .. } => plain_warning(w).unwrap_or_default(),
    }
}

/// A reply's warning that names no meters in words, the same in the app and the CLI;
/// `None` for one that lists meters ([`reply_warning`]).
pub fn plain_warning(w: &Warning) -> Option<String> {
    match w {
        Warning::RigMonitorBlind { .. } | Warning::RigMonitorMoved { .. } => None,
        Warning::MaxLevelNotStored {
            max_level,
            not_stored,
        } => Some(crate::rig::max_level_not_stored_text(
            *max_level, not_stored,
        )),
        Warning::ResumeNotStored { error } => Some(format!(
            "done, but not stored for resume stream at start ({error}): a restart opens what \
             the rig settings file still holds; the daemon keeps trying to write it"
        )),
        Warning::RecordingEnded { recording } => Some(format!(
            "recording {} ended: the audio stream closed or reopened under it (its file is kept)",
            match recording {
                RecordingRef::Name { name } => name,
                RecordingRef::Path { path } => path,
            }
        )),
        Warning::LineLevelUnusual { full_scale } => {
            let (lo, hi) = ac2_proto::cal::LINE_DBU_FS_USUAL;
            Some(format!(
                "line full scale {} dBu stored, outside the usual {lo:+} … {hi:+} dBu: check \
                 the volts typed (V, not mV) and the input's gain or pad",
                crate::format::signed(full_scale.0, 1)
            ))
        }
        Warning::ArtnetNotConforming { from_port, reason } => {
            Some(crate::artnet::not_conforming_text(*from_port, *reason))
        }
        Warning::ArtnetCannotOpen { os_error } => Some(crate::artnet::cannot_open_text(os_error)),
        Warning::ArtnetUniverseZero => Some(crate::artnet::UNIVERSE_ZERO.to_owned()),
        Warning::DmxSendFailed { output, error } => {
            Some(crate::artnet::send_failed_text(*output, error))
        }
        Warning::OutputSourceAdded { output } => Some(format!(
            "added {} as a source",
            crate::meter::output_source_name(*output)
        )),
        Warning::OutputSourceNotCaptured { output, why } => Some(format!(
            "{} not captured: {}",
            crate::meter::output_source_name(*output),
            match why {
                SourceNotCaptured::NotAnOutput => "not an output of the stream",
                SourceNotCaptured::LoopbackOutput => "it is the loopback output",
                SourceNotCaptured::Replay => "a recording plays no outputs",
                SourceNotCaptured::SeparateClocks =>
                    "this device's inputs and outputs run on separate callbacks",
            }
        )),
    }
}

/// The meters a reply's warning lists.
pub fn warning_meas(w: &Warning) -> &[MeasId] {
    match w {
        Warning::RigMonitorBlind { meas } | Warning::RigMonitorMoved { meas } => meas,
        Warning::ResumeNotStored { .. }
        | Warning::MaxLevelNotStored { .. }
        | Warning::RecordingEnded { .. }
        | Warning::LineLevelUnusual { .. }
        | Warning::ArtnetNotConforming { .. }
        | Warning::ArtnetCannotOpen { .. }
        | Warning::ArtnetUniverseZero
        | Warning::OutputSourceAdded { .. }
        | Warning::OutputSourceNotCaptured { .. }
        | Warning::DmxSendFailed { .. } => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ac2_proto::model::{CueSubject, OutputStatus, PeakQuantity, RigCue};

    fn msg(path: &str, args: Vec<OscArg>) -> OscMessage {
        OscMessage {
            path: OscPath::new(path).expect("test value"),
            args,
            append_level: false,
        }
    }

    fn stream() -> StreamConfig {
        StreamConfig {
            backend: None,
            input_device: DeviceSelector::Id {
                id: ac2_proto::model::DeviceId("hw:UMC1820".into()),
            },
            output_device: DeviceSelector::Default,
            input_channels: vec![0, 1, 2],
            spare_inputs: 0,
            output_channels: 2,
            sample_rate_hz: Some(48_000),
            buffer_frames: None,
            loopback: Some(ac2_proto::model::LoopbackRoute {
                output: 1,
                input: 0,
            }),
            remote_inputs: Vec::new(),
            link_offset: None,
            stimulus_outputs: Vec::new(),
        }
    }

    #[test]
    fn resume_says_what_a_restart_reopens() {
        let now = ac2_proto::units::WallNs(1_790_000_000_000_000_000);
        let mut rig = Rig::default();
        assert_eq!(
            resume_text(&rig, false),
            "off: a restart does not reopen the stream"
        );
        assert_eq!(at_start_text(&rig, None), None);
        rig.monitor_at_start = true;
        assert_eq!(
            at_start_text(&rig, None).as_deref(),
            Some("capture only for the rig meters (monitor)")
        );
        rig.resume_stream_at_start = true;
        assert_eq!(
            resume_text(&rig, false),
            "on: nothing to resume (no stream open, or closed)"
        );
        assert_eq!(
            at_start_text(&rig, None).as_deref(),
            Some("nothing to resume; capture only for the rig meters (monitor)")
        );
        rig.monitor_at_start = false;
        assert_eq!(
            at_start_text(&rig, None).as_deref(),
            Some("nothing to resume (resume on)")
        );
        rig.resume_stream = Some(stream());
        assert_eq!(
            resume_text(&rig, false),
            "on: a restart reopens hw:UMC1820 (out: default device) · 3 in · 2 out · loopback, \
             generator disarmed"
        );
        // The stream open now is compared as it opened, as the daemon stores it.
        let open = OpenStream {
            config: stream(),
            backend: ac2_proto::model::BackendKind::Jack,
            input_device: ac2_proto::model::DeviceId("hw:UMC1820".into()),
            output_device: ac2_proto::model::DeviceId("hw:UMC1820".into()),
            sample_rate_hz: 48_000,
            buffer_frames: 256,
            clock: ac2_proto::model::ClockRelation::SingleCallback,
            opened_at: now,
            replay: None,
            clock_source: None,
            driver_change: None,
            driver_reset: None,
            stated_latency: None,
            spare_ports: Vec::new(),
        };
        assert_eq!(
            at_start_text(&rig, Some(&open)).as_deref(),
            Some("reopens hw:UMC1820 (out: default device) · 3 in · 2 out · loopback (resume)"),
            "asked for the default output: not the same stream"
        );
        rig.resume_stream = Some(open.as_opened());
        assert_eq!(
            at_start_text(&rig, Some(&open)).as_deref(),
            Some("reopens this stream (resume)")
        );
        let capture = StreamConfig {
            output_channels: 0,
            loopback: None,
            ..stream()
        };
        assert_eq!(stream_short(&capture), "hw:UMC1820 · 3 in · 0 out");
        let same = StreamConfig {
            output_device: stream().input_device,
            ..stream()
        };
        assert_eq!(stream_short(&same), "hw:UMC1820 · 3 in · 2 out · loopback");
        let mut sources = same.clone();
        (sources.input_channels).extend([OUT_BASE, OUT_BASE + 1, ac2_proto::model::REMOTE_BASE]);
        assert_eq!(stream_short(&sources), stream_short(&same));

        // This run's attempts.
        rig.resume_stream = Some(same.clone());
        rig.resume_progress = ResumeProgress::Waiting {
            window_s: 120,
            error: "no such device".into(),
        };
        assert_eq!(
            resume_text(&rig, false),
            "on: resuming: waiting for hw:UMC1820, up to 120 s after the start (no such \
             device); a restart reopens hw:UMC1820 · 3 in · 2 out · loopback, generator disarmed"
        );
        rig.resume_progress = ResumeProgress::NotResumed {
            error: "no such device".into(),
            capture_only: false,
        };
        assert_eq!(
            at_start_text(&rig, None).as_deref(),
            Some(
                "not resumed: hw:UMC1820 did not open (no such device); open the stream by \
                 hand; reopens hw:UMC1820 · 3 in · 2 out · loopback (resume)"
            )
        );
        // Given up with the monitor's attempts taking over: not done until it opens.
        rig.resume_progress = ResumeProgress::NotResumed {
            error: "no such device".into(),
            capture_only: true,
        };
        assert_eq!(
            resume_progress_text(&rig, false).as_deref(),
            Some(
                "not resumed: hw:UMC1820 did not open (no such device); the monitor opens it \
                 capture-only when the device comes"
            )
        );
        assert_eq!(
            resume_progress_text(&rig, true).as_deref(),
            Some(
                "not resumed: hw:UMC1820 did not open (no such device); capture only for the \
                 rig meters (monitor)"
            )
        );
        rig.resume_progress = ResumeProgress::Idle;

        // A change the file could not take: what the file holds.
        rig.resume_stream_at_start = false;
        rig.resume_not_stored = Some("Read-only file system (os error 30)".into());
        assert_eq!(
            resume_text(&rig, false),
            "off: a restart still reopens hw:UMC1820 · 3 in · 2 out · loopback: the change \
             could not be stored (Read-only file system (os error 30))"
        );
        assert_eq!(
            at_start_text(&rig, None),
            Some(
                "a restart still reopens hw:UMC1820 · 3 in · 2 out · loopback: the change \
                 could not be stored (Read-only file system (os error 30))"
                    .to_owned()
            )
        );
        assert_eq!(
            monitor_text(&rig),
            "off: the rig meters run while a client has the audio I/O open"
        );
        rig.monitor_not_stored = Some("No space left on device (os error 28)".into());
        assert_eq!(
            monitor_text(&rig),
            "off: the rig meters run while a client has the audio I/O open; a restart takes \
             the rig meters and stream as last stored: the change could not be stored (No \
             space left on device (os error 28))"
        );
        rig.resume_stream = None;
        assert_eq!(
            resume_text(&rig, false),
            "off: a restart reopens nothing: the change could not be stored (Read-only file \
             system (os error 30))"
        );
    }

    #[test]
    fn plain_warnings_name_the_recording_and_the_level() {
        let w = Warning::RecordingEnded {
            recording: RecordingRef::Name {
                name: "show".into(),
            },
        };
        assert_eq!(
            reply_warning(&w, &[]),
            "recording show ended: the audio stream closed or reopened under it (its file is kept)"
        );
        assert!(warning_meas(&w).is_empty());
        let w = Warning::LineLevelUnusual {
            full_scale: ac2_proto::units::Dbu(-12.04),
        };
        assert_eq!(
            reply_warning(&w, &[]),
            "line full scale −12.0 dBu stored, outside the usual +4 … +30 dBu: check the volts \
             typed (V, not mV) and the input's gain or pad"
        );
    }

    #[test]
    fn a_message_reads_back_as_typed() {
        let cases = [
            msg("/light/1", vec![OscArg::Float(1.0)]),
            msg("/ac2/test", vec![OscArg::Int(1)]),
            msg(
                "/x",
                vec![
                    OscArg::Int(-3),
                    OscArg::Float(-0.25),
                    OscArg::Str("red".into()),
                    OscArg::Str("12".into()),
                    OscArg::Str("two words".into()),
                    OscArg::Str("say \"hi\"".into()),
                    OscArg::Str(String::new()),
                    OscArg::Str("inf".into()),
                ],
            ),
            msg("/bare", vec![]),
        ];
        for m in cases {
            let t = message_text(&m);
            assert_eq!(parse_message(&t, false), Ok(Some(m.clone())), "{t}");
        }
        assert_eq!(
            message_text(&msg("/light/1", vec![OscArg::Float(1.0)])),
            "/light/1 1.0"
        );
    }

    #[test]
    fn typed_arguments_take_their_type() {
        let m = parse_message("  /light/1 1 1.0 1e3 red \"a b\" ", true)
            .expect("test value")
            .expect("test value");
        assert_eq!(m.path.as_str(), "/light/1");
        assert_eq!(
            m.args,
            vec![
                OscArg::Int(1),
                OscArg::Float(1.0),
                OscArg::Float(1000.0),
                OscArg::Str("red".into()),
                OscArg::Str("a b".into()),
            ]
        );
        assert!(m.append_level);
        assert_eq!(parse_message("   ", false), Ok(None));
    }

    #[test]
    fn a_bad_address_says_why() {
        assert_eq!(
            parse_message("light 1", false),
            Err("an OSC address starts with '/'".into())
        );
        assert_eq!(
            parse_message("/light/* 1", false),
            Err("'*' is not allowed in an OSC address".into())
        );
        assert_eq!(
            parse_message("\"/x\"", false),
            Err("an OSC address starts with '/'".into())
        );
        assert!(parse_message("/x \"open", false).is_err());
    }

    #[test]
    fn the_target_is_an_address_or_off() {
        assert_eq!(parse_target(""), Ok(None));
        assert_eq!(parse_target(" off "), Ok(None));
        assert_eq!(
            parse_target("192.168.1.20:9000"),
            Ok(Some("192.168.1.20:9000".parse().expect("test value")))
        );
        assert_eq!(
            parse_target("[fe80::1]:9000").map(target_text),
            Ok("[fe80::1]:9000".into())
        );
        for bad in ["lights.local:9000", "192.168.1.20", "10.0.0.1:0"] {
            assert!(parse_target(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_status_line_says_target_sent_and_error() {
        let mut rig = Rig::default();
        assert_eq!(status_line(&rig), "OSC off");
        rig.osc_target = Some("10.0.0.5:9000".parse().expect("test value"));
        rig.osc = OutputStatus {
            sent: 12,
            last_error: None,
        };
        assert_eq!(status_line(&rig), "OSC to 10.0.0.5:9000 · 12 messages sent");
        rig.osc.last_error = Some("network unreachable".into());
        assert_eq!(
            status_line(&rig),
            "OSC to 10.0.0.5:9000 · 12 messages sent · last error: network unreachable"
        );
        assert_eq!(
            rig_details(2, &rig),
            ["2 meters · OSC to 10.0.0.5:9000 · send error", "2 meters"]
        );
    }

    #[test]
    fn the_chip_shows_the_meter_cue_else_the_worst_limit() {
        let cue = |meas, subject, state| RigCue {
            meas: MeasId(meas),
            subject,
            state,
        };
        let peak = CueSubject::Peak {
            quantity: PeakQuantity::LcPeak,
        };
        let mut rig = Rig::default();
        assert_eq!(meter_state(&rig, MeasId(1)), None);
        rig.cues = vec![
            cue(1, peak, CueState::Near),
            cue(2, peak, CueState::Over),
            cue(1, CueSubject::Predicted, CueState::Ok),
        ];
        assert_eq!(meter_state(&rig, MeasId(1)), Some(CueState::Near));
        rig.cues.push(cue(1, CueSubject::Meter, CueState::Ok));
        assert_eq!(meter_state(&rig, MeasId(1)), Some(CueState::Ok));
        assert_eq!(state_word(CueState::Over), "OVER");
    }

    /// A rig meter's line says how current it is in the list's words.
    #[test]
    fn a_meter_line_says_that_the_audio_stopped() {
        let mut m = crate::meas_list::tests::tf(1, "FOH");
        let out = Some(Freshness::AudioStopped { age_s: 0.0 });
        let late = Some(Freshness::Stale { age_s: 3.2 });
        let ok = Some(CueState::Ok);
        assert_eq!(meter_line(&m, None, ok), "FOH · running · OK");
        assert_eq!(meter_line(&m, out, ok), "FOH · audio stopped · OK");
        assert_eq!(meter_line(&m, late, None), "FOH · STALE 3.2 s · no cue");
        m.running = false;
        assert_eq!(meter_line(&m, out, None), "FOH · stopped · no cue");
    }

    #[test]
    fn chip_colours_follow_the_leq_tiles() {
        let t = Theme::dark();
        let tile = |s| crate::leq::tile_colors(s, &t);
        use crate::leq::TileState;
        assert_eq!(cue_colors(CueState::Over, &t), tile(TileState::Over));
        assert_eq!(cue_colors(CueState::Near, &t), tile(TileState::Near));
        assert_eq!(cue_colors(CueState::Ok, &t).0, tile(TileState::Ok).0);
    }

    #[test]
    fn reply_warnings_name_the_meters() {
        let names = ["Stage".to_owned(), "FOH".to_owned()];
        let blind = Warning::RigMonitorBlind {
            meas: vec![MeasId(1), MeasId(2)],
        };
        assert_eq!(warning_meas(&blind), &[MeasId(1), MeasId(2)]);
        assert_eq!(
            reply_warning(&blind, &names),
            "rig SPL meter(s) Stage, FOH stop metering until a stream opens again; their OSC \
             cues report fault"
        );
        let moved = Warning::RigMonitorMoved {
            meas: vec![MeasId(1)],
        };
        assert_eq!(
            reply_warning(&moved, &names[..1]),
            "rig SPL meter(s) Stage now meter this device's inputs"
        );
        assert_eq!(
            conflict_kept_toast("FOH SPL: Leq windows set"),
            "FOH SPL: Leq windows set: changed elsewhere — not applied, your edits kept"
        );
    }
}
