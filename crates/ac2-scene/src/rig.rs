//! Texts of the rig's settings, shared by the app's Settings view and the CLI: the system
//! max level and who changed it, output names, and how the daemon serves clients (its mode,
//! the authorized client keys and the keys it refused).

use ac2_proto::model::{
    AuthorizedClient, CeilingNotStored, ClientRole, GenAction, Generator, LocalServer, NetReason,
    NetReasonKind, OutputSetup, Recordings, Recovery, RefusedKey, ServerInfo, State, Stream,
};
use ac2_proto::units::{Dbfs, WallNs};

use crate::format;
use crate::time::{ClockOffset, age_s};

/// The word the operator types to confirm a raise of the system max level: a whole word,
/// so neither a stray key nor a repeated Enter can raise it.
pub const RAISE_WORD: &str = "raise";

/// Where the system max level is raised, for a reader outside the app's own row.
pub const RAISE_WHERE: &str = "ac2 gen ceiling <dBFS> --yes, or Settings › Audio I/O";

/// The system max level with its bound, for the CLI: at the bound, `−10.0 dBFS · the rig's
/// bound (ac2d --max-level)`; below it, the bound and where to raise it, since a rig with
/// no level stored starts well below its bound and the operator must find the way up:
/// `−50.0 dBFS · below the rig's bound −10.0 dBFS (ac2d --max-level) · raise: ac2 gen
/// ceiling <dBFS> --yes, or Settings › Audio I/O`. Whether a level below the bound was set
/// by an operator or is the quiet start is not in the state, so the line does not say.
/// A level in force that the rig settings could not keep reads `−30.0 dBFS · for this run
/// only: not stored · …`. A bound changed since the daemon started (`gen.ceiling_bound`)
/// says so in place of `ac2d --max-level`, which it no longer is: `−10.0 dBFS · the rig's
/// bound, changed from −20.0 dBFS until ac2d restarts`.
pub fn ceiling_line(g: &Generator) -> String {
    let changed = (g.ceiling_bound != g.ceiling_bound_at_start).then(|| {
        format!(
            "changed from {} until ac2d restarts",
            format::dbfs(g.ceiling_bound_at_start.0)
        )
    });
    if g.ceiling.0 >= g.ceiling_bound.0 {
        match changed {
            Some(c) => format!("{} · the rig's bound, {c}", level_in_force(g)),
            None => format!("{} · the rig's bound (ac2d --max-level)", level_in_force(g)),
        }
    } else {
        format!(
            "{} · below the rig's bound {} ({}) · raise: {RAISE_WHERE}",
            level_in_force(g),
            format::dbfs(g.ceiling_bound.0),
            changed.as_deref().unwrap_or("ac2d --max-level")
        )
    }
}

/// What a level in force for this run only is marked with.
pub const NOT_STORED: &str = "for this run only: not stored";

/// `−30.0 dBFS · for this run only: not stored` while the level in force is not in the rig
/// settings (`ac2 status`); `None` while it is.
pub fn ceiling_unstored(g: &Generator) -> Option<String> {
    g.ceiling_not_stored.as_ref()?;
    Some(level_in_force(g))
}

/// The level in force, marked [`NOT_STORED`] while the rig settings do not hold it.
fn level_in_force(g: &Generator) -> String {
    match g.ceiling_not_stored {
        Some(_) => format!("{} · {NOT_STORED}", format::dbfs(g.ceiling.0)),
        None => format::dbfs(g.ceiling.0),
    }
}

/// A lowering the rig settings could not keep, for `ac2 gen ceiling` and the app's toast:
/// `max level −30.0 dBFS for this run only: could not be stored (<why>); a restart takes
/// −20.0 dBFS`, or `…; a restart takes the level the next start reads` when the daemon read
/// no level from the file.
pub fn ceiling_not_stored_text(ceiling: Dbfs, n: &CeilingNotStored) -> String {
    let restart = n.restart_takes.map_or_else(
        || "the level the next start reads".to_owned(),
        |l| format::dbfs(l.0),
    );
    format!(
        "max level {} for this run only: could not be stored ({}); a restart takes {restart}",
        format::dbfs(ceiling.0),
        n.reason
    )
}

/// The same for the app's Settings › Audio I/O row, which is where the level is raised: at
/// the bound as [`ceiling_line`]; below it, `−50.0 dBFS · below the rig's bound −10.0 dBFS ·
/// type a level to raise`.
pub fn ceiling_row(g: &Generator) -> String {
    if g.ceiling.0 >= g.ceiling_bound.0 {
        ceiling_line(g)
    } else {
        format!(
            "{} · below the rig's bound {} · type a level to raise",
            level_in_force(g),
            format::dbfs(g.ceiling_bound.0)
        )
    }
}

/// Who changed the system max level last, if that is the generator's latest action:
/// `lowered by laptop`, `raised by foh`.
pub fn ceiling_change(g: &Generator) -> Option<String> {
    let a = g.last_action.as_ref()?;
    let verb = match a.action {
        GenAction::CeilingLowered => "lowered",
        GenAction::CeilingRaised => "raised",
        _ => return None,
    };
    Some(match &a.client {
        Some(c) => format!("{verb} by {}", c.0),
        None => verb.to_owned(),
    })
}

/// What a change did, for a toast or the CLI: `system max level lowered to −40.0 dBFS`.
pub fn ceiling_changed(from: Dbfs, to: Dbfs) -> String {
    if to.0 > from.0 {
        format!("system max level raised to {}", format::dbfs(to.0))
    } else if to.0 < from.0 {
        format!("system max level lowered to {}", format::dbfs(to.0))
    } else {
        format!("system max level stays {}", format::dbfs(to.0))
    }
}

/// The confirmation a raise asks for.
pub fn raise_prompt(from: Dbfs, to: Dbfs) -> String {
    format!(
        "Raise the system max level from {} to {}? Every client can then play louder. Type \
         {RAISE_WORD} and press Enter.",
        format::dbfs(from.0),
        format::dbfs(to.0)
    )
}

/// Why a raise cannot happen now.
pub const RAISE_WHILE_LIVE: &str = "stop the stimulus first: the system max level is never raised while anything is armed or playing";

/// What lowering does to a stimulus above the new maximum.
pub const LOWER_STOPS: &str =
    "lowering applies at once: a stimulus armed or playing above the new maximum is stopped";

/// The rig's bound row of the app's Settings › Audio I/O page: `bound −10.0 dBFS (ac2d
/// --max-level) · type a level to raise or lower it until ac2d restarts`, or once changed,
/// `bound −6.0 dBFS, changed from −10.0 dBFS until ac2d restarts · type a level to raise or
/// lower it`.
pub fn bound_row(g: &Generator) -> String {
    let now = format::dbfs(g.ceiling_bound.0);
    if g.ceiling_bound == g.ceiling_bound_at_start {
        format!(
            "bound {now} (ac2d --max-level) · type a level to raise or lower it until ac2d \
             restarts"
        )
    } else {
        format!(
            "bound {now}, changed from {} until ac2d restarts · type a level to raise or lower \
             it",
            format::dbfs(g.ceiling_bound_at_start.0)
        )
    }
}

/// Whether raising the bound reopens `stream`: a live stream's output limit is fixed when
/// it opens, so only a reopen takes a raised bound; a replay plays no output.
pub fn bound_reopens(stream: &Stream) -> bool {
    stream.open.as_ref().is_some_and(|o| o.replay.is_none())
}

/// The confirmation a change of the rig's bound asks for: the new level, and what follows
/// from it. A raise reopens an open live stream ([`bound_reopens`]); a lowering below the
/// max level lowers that with it.
pub fn bound_prompt(g: &Generator, stream: &Stream, to: Dbfs) -> String {
    let (from, new) = (format::dbfs(g.ceiling_bound.0), format::dbfs(to.0));
    let stays = format!(
        "The system max level stays {} (raise it on the row above).",
        format::dbfs(g.ceiling.0)
    );
    let then = if to.0 > g.ceiling_bound.0 && bound_reopens(stream) {
        format!("Audio I/O reopens: every average restarts. {stays}")
    } else if to.0 > g.ceiling_bound.0 {
        stays
    } else if to.0 < g.ceiling.0 {
        format!(
            "The system max level is lowered to {new} with it, at once: a stimulus armed or \
             playing above it is stopped."
        )
    } else {
        format!("The system max level stays {}.", format::dbfs(g.ceiling.0))
    };
    let verb = if to.0 > g.ceiling_bound.0 {
        "Raise"
    } else {
        "Lower"
    };
    format!(
        "{verb} the rig's bound from {from} to {new} until ac2d restarts? {then} Type the new \
         bound again and press Enter."
    )
}

/// What a refused change of the rig's bound reads as, before the daemon's words.
pub const BOUND_NOT_CHANGED: &str = "bound not changed";

/// What a change of the rig's bound did besides moving it: whether a stimulus above the new
/// maximum was stopped, and how a reopen of audio I/O went (`None`: none was made). Read
/// from the state before the change (`before`), the generator the daemon answered (`now`)
/// and the stream after it.
#[derive(Clone, Debug, PartialEq)]
pub struct BoundAfter {
    pub stopped: bool,
    pub reopen: Option<String>,
}

/// What a stopped stimulus reads as after a lowering of the bound.
pub const BOUND_STOPPED: &str = "the stimulus above it was stopped";

/// What a change of the rig's bound reads as when it was sent and no answer came: the
/// daemon may or may not have applied it, so the text claims neither.
pub const BOUND_NOT_CONFIRMED: &str = "bound change not confirmed";

/// The link's error after a sent bound change, with where to read the bound in force.
pub fn bound_not_confirmed(error: &str) -> String {
    format!("{error} — check the bound in Settings › Audio I/O or with ac2 gen ceiling")
}

/// The stream after a done bound change, when the state after it could not be read.
pub fn bound_stream_unknown(error: &str) -> String {
    format!("audio I/O state unknown: {error}")
}

pub fn bound_after(before: &State, now: &Generator, after: &Stream) -> BoundAfter {
    let stopped = before.generator.armed_or_firing() && !now.armed_or_firing();
    // A raise reopens an open stream: its epoch moved, or its audio stopped on the way.
    let reopen = if after.epoch == before.stream.epoch {
        None
    } else if let Some(st) = &after.stopped {
        Some(match &st.recovery {
            Recovery::Waiting { error, .. } => {
                format!("audio I/O did not reopen: {error}; ac2d keeps trying")
            }
            Recovery::Opening { .. } => "audio I/O did not reopen yet; ac2d keeps trying".into(),
        })
    } else {
        Some(format!(
            "audio I/O reopened with the new bound (epoch {}): every average restarts",
            after.epoch
        ))
    };
    BoundAfter { stopped, reopen }
}

/// What a change of the rig's bound did, for the app's toast: `rig's bound raised to −6.0
/// dBFS until ac2d restarts; audio I/O reopened with the new bound (epoch 3): every average
/// restarts`, as `ac2 gen bound` says it.
pub fn bound_changed(from: Dbfs, to: Dbfs, after: &BoundAfter) -> String {
    let verb = if to.0 > from.0 {
        "raised to"
    } else if to.0 < from.0 {
        "lowered to"
    } else {
        "stays"
    };
    let mut s = format!(
        "rig's bound {verb} {} until ac2d restarts",
        format::dbfs(to.0)
    );
    if after.stopped {
        s.push_str("; ");
        s.push_str(BOUND_STOPPED);
    }
    if let Some(r) = &after.reopen {
        s.push_str("; ");
        s.push_str(r);
    }
    s
}

/// An output as the Settings view and the stimulus name it: the rig's label, else the
/// device's channel name, else `Output N`.
pub fn output_name(channel: u16, labels: &[OutputSetup], device_name: Option<&str>) -> String {
    labels
        .iter()
        .find(|o| o.channel == channel)
        .and_then(|o| o.label.as_deref())
        .map_or_else(
            || crate::meter::output_name(channel, device_name),
            str::to_owned,
        )
}

/// The outputs a stimulus plays on, by name: `1 · Main L, 2 · Main R`.
pub fn outputs_text(
    channels: &[u16],
    labels: &[OutputSetup],
    device_name: impl Fn(u16) -> Option<String>,
) -> String {
    channels
        .iter()
        .map(|&c| {
            crate::meter::channel_choice(c, &output_name(c, labels, device_name(c).as_deref()))
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The stimulus outputs as the top bar says them: by the rig's labels where there are
/// some (`Main L, out 3`), else by number (`out 1, 2`).
pub fn stimulus_outputs(channels: &[u16], labels: &[OutputSetup]) -> String {
    let label = |c: u16| {
        labels
            .iter()
            .find(|o| o.channel == c)
            .and_then(|o| o.label.clone())
    };
    if channels.iter().any(|c| label(*c).is_some()) {
        channels
            .iter()
            .map(|&c| label(c).unwrap_or_else(|| format!("out {}", u32::from(c) + 1)))
            .collect::<Vec<_>>()
            .join(", ")
    } else {
        format!(
            "out {}",
            channels
                .iter()
                .map(|c| (u32::from(*c) + 1).to_string())
                .collect::<Vec<_>>()
                .join(", ")
        )
    }
}

/// How the daemon serves clients on its own computer, in lines (the network's rows come
/// after them: [`crate::network`]).
pub fn local_lines(s: &ServerInfo) -> Vec<String> {
    match &s.local {
        Some(LocalServer::Embedded) => {
            vec!["In-process: no client outside its program can connect.".to_owned()]
        }
        Some(LocalServer::Local { ctrl, .. }) => vec![
            format!("Local: {ctrl}"),
            "Clients on this computer under the same user connect without keys.".to_owned(),
        ],
        None => Vec::new(),
    }
}

/// What follows the network's rows: the server key, the advert, the recordings.
pub fn server_lines(s: &ServerInfo) -> Vec<String> {
    let n = &s.network;
    let mut v = vec![match &n.fingerprint {
        Some(f) => format!("Server key fingerprint: {f}"),
        None => "Server key: created when the network is first turned on".to_owned(),
    }];
    if n.status.endpoints().is_some() {
        v.push(match &n.advertised_as {
            Some(a) => format!("Advertised over mDNS as {a:?}"),
            None => "Not advertised over mDNS (clients need the address)".to_owned(),
        });
    }
    v.push(match &s.recordings {
        Recordings::Dir { dir } => format!("Recordings: {dir}"),
        Recordings::Kept => "Recordings: on the rig's host".to_owned(),
        Recordings::Off => "Recordings: this daemon does not record".to_owned(),
    });
    v
}

/// Why the network is not listening, in words.
pub fn reason_text(r: &NetReason) -> String {
    match r {
        NetReason::Other { detail } => detail.clone(),
        r => reason_kind_text(r.kind()).to_owned(),
    }
}

/// [`reason_text`] as a network client is told it: by kind.
pub fn reason_kind_text(k: NetReasonKind) -> &'static str {
    match k {
        NetReasonKind::AddressInUse => "the port is in use",
        NetReasonKind::InterfaceMissing => "the interface is not there",
        NetReasonKind::AddressMissing => "the address is not on this computer",
        NetReasonKind::ZapFailed => "key checking stopped",
        NetReasonKind::NoServerKey => "no server key",
        NetReasonKind::NotHandedOver => "the daemon is too busy",
        NetReasonKind::Other => "an error on the rig",
    }
}

/// What an authorized key may do, in one word every list of keys says it with: an
/// `operator` drives the rig, a `viewer` only looks, a `rig` was admitted to take this rig's
/// inputs.
pub fn key_kind(a: &AuthorizedClient) -> &'static str {
    role_word(&a.role)
}

/// [`key_kind`] of a role.
pub fn role_word(r: &ClientRole) -> &'static str {
    match r {
        ClientRole::Operator => "operator",
        ClientRole::Viewer => "viewer",
        ClientRole::Rig { .. } => "rig",
    }
}

/// One authorized client: `laptop · operator · fingerprint 1a2b-…`, `phone · viewer · may
/// only look · fingerprint …`, `rig-pupu · rig · may take this rig's inputs · fingerprint …`.
pub fn authorized_row(a: &AuthorizedClient) -> String {
    // What a viewer or a rig may do, not only who it is: neither drives this rig.
    let may = match a.role {
        ClientRole::Operator => "",
        ClientRole::Viewer => " · may only look",
        ClientRole::Rig { .. } => " · may take this rig's inputs",
    };
    format!(
        "{} · {}{may} · fingerprint {}",
        a.name,
        key_kind(a),
        a.fingerprint
    )
}

/// One refused key: `fingerprint 1a2b-… from 192.168.1.40 · 12 times · 3 min ago`.
pub fn refused_row(r: &RefusedKey, now: WallNs, offset: ClockOffset) -> String {
    let who = match &r.fingerprint {
        Some(f) => format!("fingerprint {f}"),
        None => "a client without CURVE".to_owned(),
    };
    let times = if r.count == 1 {
        "once".to_owned()
    } else {
        format!("{} times", r.count)
    };
    format!(
        "{who} from {} · {times} · {}",
        r.address,
        format::ago(age_s(r.last_at, now, offset))
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ac2_proto::model::GenAudit;
    use ac2_proto::units::ClientId;

    fn generator(ceiling: f64, bound: f64, action: Option<GenAction>) -> Generator {
        Generator {
            bin_lock: Vec::new(),
            rev: ac2_proto::units::Rev(0),
            leases: Vec::new(),
            generators: Vec::new(),
            detecting: false,
            limited: 0,
            ceiling: Dbfs(ceiling),
            ceiling_not_stored: None,
            ceiling_bound: Dbfs(bound),
            ceiling_bound_at_start: Dbfs(bound),
            last_action: action.map(|action| GenAudit {
                action,
                client: Some(ClientId("laptop".into())),
                r#gen: None,
                at: WallNs(0),
            }),
        }
    }

    #[test]
    fn the_bound_row_says_until_when_once() {
        let mut g = generator(-10.0, -10.0, None);
        assert_eq!(
            bound_row(&g),
            "bound \u{2212}10.0 dBFS (ac2d --max-level) · type a level to raise or lower it \
             until ac2d restarts"
        );
        g.ceiling_bound_at_start = Dbfs(-20.0);
        assert_eq!(
            bound_row(&g),
            "bound \u{2212}10.0 dBFS, changed from \u{2212}20.0 dBFS until ac2d restarts · \
             type a level to raise or lower it"
        );
    }

    /// A raise says audio I/O reopens only when a live stream is open to reopen.
    #[test]
    fn a_raise_promises_a_reopen_only_of_a_live_stream() {
        let g = generator(-10.0, -10.0, None);
        let closed = Stream {
            epoch: ac2_proto::units::StreamEpoch(0),
            open: None,
            stopped: None,
        };
        let p = bound_prompt(&g, &closed, Dbfs(-6.0));
        assert!(!p.contains("reopens"), "{p}");
        assert!(p.contains("stays \u{2212}10.0 dBFS"), "{p}");
    }

    /// The four outcomes of a bound change read as `ac2 gen bound` says them.
    #[test]
    fn a_bound_change_says_what_it_did() {
        use ac2_proto::model::{AudioStopped, StopCause};
        use ac2_proto::samples::OneGen;
        use ac2_proto::units::StreamEpoch;
        let mut before = ac2_proto::samples::state();
        before.generator.generators.clear();
        let (from, to) = (Dbfs(-20.0), Dbfs(-6.0));
        let now = before.generator.clone();
        let epoch = before.stream.epoch.0;

        // No stream open: the epoch stays, nothing reopens.
        let mut closed = before.clone();
        closed.stream = Stream {
            epoch: before.stream.epoch,
            open: None,
            stopped: None,
        };
        let done = bound_after(&closed, &now, &closed.stream);
        assert_eq!(
            done,
            BoundAfter {
                stopped: false,
                reopen: None
            }
        );
        assert_eq!(
            bound_changed(from, to, &done),
            "rig's bound raised to \u{2212}6.0 dBFS until ac2d restarts"
        );

        // Reopened: a new epoch with audio running.
        let mut after = before.stream.clone();
        after.epoch = StreamEpoch(epoch + 1);
        after.stopped = None;
        let done = bound_after(&before, &now, &after);
        assert_eq!(
            bound_changed(from, to, &done),
            format!(
                "rig's bound raised to \u{2212}6.0 dBFS until ac2d restarts; audio I/O reopened \
                 with the new bound (epoch {}): every average restarts",
                epoch + 1
            )
        );

        // Did not reopen: a new epoch whose audio stopped, the backend's words kept.
        after.stopped = Some(AudioStopped {
            since: WallNs(0),
            cause: StopCause::DeviceChanged,
            recovery: Recovery::Waiting {
                attempt: 1,
                error: "device busy".into(),
                next_at: WallNs(0),
            },
        });
        assert_eq!(
            bound_changed(from, to, &bound_after(&before, &now, &after)),
            "rig's bound raised to \u{2212}6.0 dBFS until ac2d restarts; audio I/O did not \
             reopen: device busy; ac2d keeps trying"
        );
        after.stopped.as_mut().expect("stopped").recovery = Recovery::Opening {
            attempt: 2,
            started: WallNs(0),
        };
        assert!(
            bound_changed(from, to, &bound_after(&before, &now, &after))
                .ends_with("; audio I/O did not reopen yet; ac2d keeps trying")
        );

        // A lowering below a playing stimulus stops it; the stream stays as it was.
        let mut playing = before.clone();
        playing.generator.set_firing(true);
        let done = bound_after(&playing, &now, &playing.stream);
        assert_eq!(
            bound_changed(to, from, &done),
            "rig's bound lowered to \u{2212}20.0 dBFS until ac2d restarts; the stimulus above \
             it was stopped"
        );
    }

    #[test]
    fn a_changed_bound_says_until_when() {
        let mut g = generator(-10.0, -10.0, None);
        g.ceiling_bound_at_start = Dbfs(-20.0);
        assert_eq!(
            ceiling_line(&g),
            "\u{2212}10.0 dBFS · the rig's bound, changed from \u{2212}20.0 dBFS until ac2d \
             restarts"
        );
        g.ceiling = Dbfs(-30.0);
        assert_eq!(
            ceiling_line(&g),
            "\u{2212}30.0 dBFS · below the rig's bound \u{2212}10.0 dBFS (changed from \
             \u{2212}20.0 dBFS until ac2d restarts) · raise: ac2 gen ceiling <dBFS> --yes, or \
             Settings › Audio I/O"
        );
    }

    #[test]
    fn ceiling_texts() {
        assert_eq!(
            ceiling_line(&generator(-50.0, -10.0, None)),
            "\u{2212}50.0 dBFS · below the rig's bound \u{2212}10.0 dBFS (ac2d --max-level) · \
             raise: ac2 gen ceiling <dBFS> --yes, or Settings › Audio I/O"
        );
        let row = ceiling_row(&generator(-50.0, -10.0, None));
        assert_eq!(
            row,
            "\u{2212}50.0 dBFS · below the rig's bound \u{2212}10.0 dBFS · type a level to raise"
        );
        // With the focused row's `   new level: −10.0▏ dBFS` after it, the row stays within
        // a Settings page on a 1280 px screen (body about 1000 px, 8.4 px per monospace
        // character): no sideways scroll.
        assert!(row.chars().count() + "   new level: -10.0▏ dBFS".len() <= 100);
        assert_eq!(
            ceiling_row(&generator(-10.0, -10.0, None)),
            ceiling_line(&generator(-10.0, -10.0, None))
        );
        assert_eq!(
            ceiling_line(&generator(-10.0, -10.0, None)),
            "\u{2212}10.0 dBFS · the rig's bound (ac2d --max-level)"
        );
        assert_eq!(
            ceiling_change(&generator(-40.0, -10.0, Some(GenAction::CeilingLowered))),
            Some("lowered by laptop".into())
        );
        assert_eq!(
            ceiling_change(&generator(-40.0, -10.0, Some(GenAction::CeilingRaised))),
            Some("raised by laptop".into())
        );
        assert_eq!(
            ceiling_change(&generator(-40.0, -10.0, Some(GenAction::Fire))),
            None
        );
        assert_eq!(
            ceiling_changed(Dbfs(-50.0), Dbfs(-40.0)),
            "system max level raised to \u{2212}40.0 dBFS"
        );
        assert_eq!(
            ceiling_changed(Dbfs(-40.0), Dbfs(-50.0)),
            "system max level lowered to \u{2212}50.0 dBFS"
        );
        assert!(raise_prompt(Dbfs(-50.0), Dbfs(-40.0)).starts_with(
            "Raise the system max level from \u{2212}50.0 dBFS to \u{2212}40.0 dBFS?"
        ));
        assert!(raise_prompt(Dbfs(-50.0), Dbfs(-40.0)).contains("Type raise and press Enter"));
    }

    /// A lowering the rig settings could not keep: marked on the row and in `ac2 status`,
    /// and the reply says what a restart takes only as the file was read.
    #[test]
    fn a_level_for_this_run_only() {
        let mut g = generator(-30.0, -10.0, None);
        assert_eq!(ceiling_unstored(&g), None);
        g.ceiling_not_stored = Some(CeilingNotStored {
            reason: "Read-only file system (os error 30)".into(),
            restart_takes: Some(Dbfs(-20.0)),
        });
        assert_eq!(
            ceiling_unstored(&g).as_deref(),
            Some("−30.0 dBFS · for this run only: not stored")
        );
        assert_eq!(
            ceiling_row(&g),
            "−30.0 dBFS · for this run only: not stored · below the rig's bound −10.0 dBFS · \
             type a level to raise"
        );
        assert!(ceiling_line(&g).starts_with("−30.0 dBFS · for this run only: not stored · "));
        let n = g.ceiling_not_stored.clone().expect("not stored");
        assert_eq!(
            ceiling_not_stored_text(Dbfs(-30.0), &n),
            "max level −30.0 dBFS for this run only: could not be stored (Read-only file \
             system (os error 30)); a restart takes −20.0 dBFS"
        );
        let unknown = CeilingNotStored {
            reason: "the rig settings cannot be stored: x".into(),
            restart_takes: None,
        };
        assert_eq!(
            ceiling_not_stored_text(Dbfs(-30.0), &unknown),
            "max level −30.0 dBFS for this run only: could not be stored (the rig settings \
             cannot be stored: x); a restart takes the level the next start reads"
        );
    }

    #[test]
    fn output_names_prefer_the_rig_label() {
        let labels = vec![OutputSetup {
            channel: 0,
            label: Some("Main L".into()),
        }];
        assert_eq!(output_name(0, &labels, Some("system:playback_1")), "Main L");
        assert_eq!(
            output_name(1, &labels, Some("system:playback_2")),
            "system:playback_2"
        );
        assert_eq!(output_name(2, &labels, None), "Output 3");
        assert_eq!(
            outputs_text(&[0, 2], &labels, |_| None),
            "1 · Main L, 3 · Output 3"
        );
        assert_eq!(stimulus_outputs(&[0, 2], &labels), "Main L, out 3");
        assert_eq!(stimulus_outputs(&[1, 2], &labels), "out 2, 3");
        // One output alone: the name the stimulus bar and the dialogs give it.
        assert_eq!(stimulus_outputs(&[0], &labels), "Main L");
        assert_eq!(stimulus_outputs(&[5], &labels), "out 6");
    }

    #[test]
    fn server_texts() {
        let s = ac2_proto::samples::server_info();
        assert_eq!(
            local_lines(&s),
            vec![
                "Local: ipc:///run/user/1000/ac2/ctrl.sock",
                "Clients on this computer under the same user connect without keys.",
            ]
        );
        assert_eq!(
            server_lines(&s),
            vec![
                "Server key fingerprint: SHA256:3f1c 9a2e 77b0 51d4",
                "Advertised over mDNS as \"foh-rig\"",
                "Recordings: /home/fohtech/.local/share/ac2/recordings",
            ]
        );
        let authorized = &s.network.authorized;
        let Some(refused) = &s.network.refused else {
            panic!("the host sample lists refusals")
        };
        assert_eq!(
            authorized_row(&authorized[0]),
            "laptop · operator · fingerprint SHA256:b2aa 0c3d 9e41 7f60"
        );
        assert_eq!(
            authorized_row(&authorized[1]),
            "phone · viewer · may only look · fingerprint SHA256:51d4 77b0 9a2e 3f1c"
        );
        let rig = AuthorizedClient {
            name: "rig-pupu".into(),
            role: ClientRole::Rig {
                rig_id: ac2_proto::units::RigId(7),
            },
            ..authorized[0].clone()
        };
        assert_eq!(
            authorized_row(&rig),
            "rig-pupu · rig · may take this rig's inputs · fingerprint SHA256:b2aa 0c3d 9e41 7f60"
        );
        let now = WallNs(1_790_000_000_000_000_000 + 180_000_000_000);
        assert_eq!(
            refused_row(&refused[0], now, ClockOffset(0)),
            "fingerprint SHA256:51e0 c2b9 aa13 0d77 from 192.168.1.40 · 12 times · 3 min ago"
        );
        assert_eq!(
            refused_row(&refused[1], now, ClockOffset(0)),
            "a client without CURVE from 192.168.1.41 · once · 3 min ago"
        );
        assert_eq!(
            server_lines(&ac2_proto::samples::server_info_fixed()),
            vec![
                "Server key fingerprint: SHA256:3f1c 9a2e 77b0 51d4",
                "Recordings: on the rig's host",
            ]
        );
        let off = ac2_proto::samples::server_info_off();
        assert!(local_lines(&ac2_proto::samples::server_info_fixed()).is_empty());
        assert_eq!(
            server_lines(&off),
            vec![
                "Server key: created when the network is first turned on",
                "Recordings: this daemon does not record",
            ]
        );
    }
}
