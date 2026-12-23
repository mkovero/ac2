//! Texts of the rig's settings, shared by the app's Settings view and the CLI: the max
//! level and who set it, output names, and how the daemon serves clients (its mode,
//! the authorized client keys and the keys it refused).

use ac2_proto::model::{
    AuthorizedClient, ClientRole, Generator, LocalServer, MaxLevelNotStored, NetReason,
    NetReasonKind, OutputSetup, RefusedKey, ServerInfo,
};
use ac2_proto::units::{ClientId, Dbfs, WallNs};

use crate::format;
use crate::time::{ClockOffset, age_s};

/// Where the max level is raised, for a reader outside the app's own row.
pub const RAISE_WHERE: &str = "ac2 gen max-level <dBFS> --confirm <dBFS>, or Settings › Audio I/O";

/// The max level and who set it, for the CLI: `−20.0 dBFS · set by CLI on pupu`, or on a rig
/// nobody has set up, `−50.0 dBFS · as the rig started, set by nobody · raise: ac2 gen
/// max-level <dBFS> --confirm <dBFS>, or Settings › Audio I/O`: the start is quiet, and the
/// operator must find the way up. A level the rig settings could not keep reads `−30.0 dBFS
/// · for this run only: not stored · …`.
pub fn max_level_line(g: &Generator) -> String {
    let s = format!("{} · {}", level_in_force(g), max_level_by(g, None));
    match g.max_level_by {
        Some(_) => s,
        None => format!("{s} · raise: {RAISE_WHERE}"),
    }
}

/// The same for the app's Settings › Audio I/O row, which is where the level is typed:
/// `−20.0 dBFS · set by this app · type a level to change it`. `me`: this app's own client
/// id, which its own change is told by where that id is this app's alone.
pub fn max_level_row(g: &Generator, me: Option<&ClientId>) -> String {
    format!(
        "{} · {} · type a level to change it",
        level_in_force(g),
        max_level_by(g, me)
    )
}

/// Who set the max level last: `set by this app`, `set by CLI on pupu`, `set by laptop`. A
/// network client's id is its name in the authorized list, which the app and the CLI of one
/// computer share: a change under it may be either's, so it reads as that name.
fn max_level_by(g: &Generator, me: Option<&ClientId>) -> String {
    match &g.max_level_by {
        None => "as the rig started, set by nobody".to_owned(),
        Some(by)
            if by
                .client
                .as_ref()
                .is_some_and(|c| Some(c) == me && c.0 != by.name) =>
        {
            "set by this app".to_owned()
        }
        Some(by) => format!("set by {}", by.name),
    }
}

/// What a level in force for this run only is marked with.
pub const NOT_STORED: &str = "for this run only: not stored";

/// `−30.0 dBFS · for this run only: not stored` while the level in force is not in the rig
/// settings (`ac2 status`); `None` while it is.
pub fn max_level_unstored(g: &Generator) -> Option<String> {
    g.max_level_not_stored.as_ref()?;
    Some(level_in_force(g))
}

/// The level in force, marked [`NOT_STORED`] while the rig settings do not hold it.
fn level_in_force(g: &Generator) -> String {
    match g.max_level_not_stored {
        Some(_) => format!("{} · {NOT_STORED}", format::dbfs(g.max_level.0)),
        None => format::dbfs(g.max_level.0),
    }
}

/// A lowering the rig settings could not keep, for `ac2 gen max-level` and the app's toast:
/// `max level −30.0 dBFS for this run only: could not be stored (<why>); a restart takes
/// −20.0 dBFS`, or `…; a restart takes the level the next start reads` when the daemon read
/// no level from the file.
pub fn max_level_not_stored_text(max_level: Dbfs, n: &MaxLevelNotStored) -> String {
    let restart = n.restart_takes.map_or_else(
        || "the level the next start reads".to_owned(),
        |l| format::dbfs(l.0),
    );
    format!(
        "max level {} for this run only: could not be stored ({}); a restart takes {restart}",
        format::dbfs(max_level.0),
        n.reason
    )
}

/// What a lowering of the max level stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaxLevelStopped {
    Nothing,
    /// A generator armed or playing above it.
    Stimulus,
    /// A loopback detection's burst above it.
    Detection,
}

/// What a change did, for a toast or the CLI: `max level lowered to −40.0 dBFS`, with what
/// it `stopped`: `…; the stimulus above it was stopped`.
pub fn max_level_changed(from: Dbfs, to: Dbfs, stopped: MaxLevelStopped) -> String {
    let to_text = format::dbfs(to.0);
    let mut s = if to.0 > from.0 {
        format!("max level raised to {to_text}")
    } else if to.0 < from.0 {
        format!("max level lowered to {to_text}")
    } else {
        format!("max level stays {to_text}")
    };
    s.push_str(match stopped {
        MaxLevelStopped::Nothing => "",
        MaxLevelStopped::Stimulus => "; the stimulus above it was stopped",
        MaxLevelStopped::Detection => "; the loopback detection above it was stopped",
    });
    s
}

/// What the change from `before` to `now` stopped: a generator armed or firing before a
/// lowering and gone after it, or a detection's burst that no longer plays.
pub fn max_level_stopped(before: &Generator, now: &Generator) -> MaxLevelStopped {
    if now.max_level.0 >= before.max_level.0 {
        MaxLevelStopped::Nothing
    } else if before
        .generators
        .iter()
        .any(|g| (g.armed || g.firing) && now.gen_of(g.key).is_none())
    {
        MaxLevelStopped::Stimulus
    } else if before.detecting && !now.detecting {
        MaxLevelStopped::Detection
    } else {
        MaxLevelStopped::Nothing
    }
}

/// What a refused change reads as, before the daemon's words.
pub const MAX_LEVEL_NOT_CHANGED: &str = "max level not changed";

/// What a change reads as when it was sent and no answer came: the daemon may or may not
/// have applied it, so the text claims neither.
pub const MAX_LEVEL_NOT_CONFIRMED: &str = "max level change not confirmed";

/// The link's error after a sent change, with where to read the level in force.
pub fn max_level_not_confirmed(error: &str) -> String {
    format!("{error} — check the max level in Settings › Audio I/O or with ac2 gen max-level")
}

/// The confirmation a raise asks for: the level again, as the daemon takes it twice.
pub fn raise_prompt(from: Dbfs, to: Dbfs) -> String {
    format!(
        "Raise the max level from {} to {}? Every client can then play louder. Type the new \
         level again and press Enter.",
        format::dbfs(from.0),
        format::dbfs(to.0)
    )
}

/// Why a raise cannot happen now.
pub const RAISE_WHILE_LIVE: &str =
    "stop the stimulus first: the max level is never raised while anything is armed or playing";

/// What lowering does to a stimulus above the new max level.
pub const LOWER_STOPS: &str =
    "lowering applies at once: a stimulus armed or playing above the new max level is stopped";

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

/// How the daemon serves clients on its own computer, with its hover (the network's rows
/// come after it: [`crate::network`]).
pub fn local_line(s: &ServerInfo) -> Option<(String, Option<&'static str>)> {
    Some(match s.local.as_ref()? {
        LocalServer::Embedded => (
            "In-process: no client outside its program can connect".to_owned(),
            None,
        ),
        LocalServer::Local { ctrl, .. } => (
            format!("Local: {ctrl}"),
            Some("Apps of this user on this computer connect without keys"),
        ),
    })
}

/// What follows the network's rows: the server key, the advert.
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
    use ac2_proto::model::MaxLevelBy;
    use ac2_proto::samples::OneGen;

    fn generator(max_level: f64, by: Option<&str>) -> Generator {
        let mut g = ac2_proto::samples::state().generator;
        g.generators.clear();
        g.max_level = Dbfs(max_level);
        g.max_level_not_stored = None;
        g.max_level_by = by.map(|name| MaxLevelBy {
            name: name.into(),
            client: Some(ClientId("local/00ff".into())),
        });
        g
    }

    /// The level is said with who set it by a name, never by a client id.
    #[test]
    fn the_level_says_who_set_it() {
        let g = generator(-20.0, Some("CLI on pupu"));
        assert_eq!(max_level_line(&g), "−20.0 dBFS · set by CLI on pupu");
        let me = ClientId("local/00ff".into());
        let other = ClientId("local/00fe".into());
        assert_eq!(
            max_level_row(&g, Some(&me)),
            "−20.0 dBFS · set by this app · type a level to change it"
        );
        for not_me in [None, Some(&other)] {
            assert_eq!(
                max_level_row(&g, not_me),
                "−20.0 dBFS · set by CLI on pupu · type a level to change it"
            );
        }
        // Over the network the id is the authorized name, the same for the app and the CLI
        // of one computer: the name says it, whoever of them asks.
        let mut net = generator(-20.0, Some("laptop"));
        let laptop = ClientId("laptop".into());
        net.max_level_by.as_mut().expect("by").client = Some(laptop.clone());
        assert_eq!(
            max_level_row(&net, Some(&laptop)),
            "−20.0 dBFS · set by laptop · type a level to change it"
        );
        // Read back after a restart: the client is gone, and no client passes for it.
        let mut kept = g.clone();
        kept.max_level_by.as_mut().expect("by").client = None;
        assert!(max_level_row(&kept, None).contains("set by CLI on pupu"));
        // The focused row with what is typed stays within a Settings page on a 1280 px
        // screen (body about 1000 px, 8.4 px per monospace character): no sideways scroll.
        let row = max_level_row(&generator(-50.0, None), None);
        assert_eq!(
            row,
            "−50.0 dBFS · as the rig started, set by nobody · type a level to change it"
        );
        assert!(row.chars().count() + "   new level: -10.0▏ dBFS".chars().count() <= 118);
        assert_eq!(
            max_level_line(&generator(-50.0, None)),
            "−50.0 dBFS · as the rig started, set by nobody · raise: ac2 gen max-level <dBFS> \
             --confirm <dBFS>, or Settings › Audio I/O"
        );
    }

    #[test]
    fn a_change_says_what_it_did() {
        let (low, high) = (Dbfs(-50.0), Dbfs(-40.0));
        assert_eq!(
            max_level_changed(low, high, MaxLevelStopped::Nothing),
            "max level raised to −40.0 dBFS"
        );
        assert_eq!(
            max_level_changed(high, low, MaxLevelStopped::Stimulus),
            "max level lowered to −50.0 dBFS; the stimulus above it was stopped"
        );
        assert_eq!(
            max_level_changed(high, low, MaxLevelStopped::Detection),
            "max level lowered to −50.0 dBFS; the loopback detection above it was stopped"
        );
        assert_eq!(
            max_level_changed(low, low, MaxLevelStopped::Nothing),
            "max level stays −50.0 dBFS"
        );
        assert_eq!(
            raise_prompt(low, high),
            "Raise the max level from −50.0 dBFS to −40.0 dBFS? Every client can then play \
             louder. Type the new level again and press Enter."
        );
    }

    /// Only a lowering stops anything, and only what is gone was stopped.
    #[test]
    fn a_stop_is_claimed_only_of_what_the_lowering_ended() {
        let idle = generator(-50.0, None);
        let mut playing = ac2_proto::samples::state().generator;
        playing.set_firing(true);
        playing.max_level = Dbfs(-20.0);
        assert_eq!(
            max_level_stopped(&playing, &idle),
            MaxLevelStopped::Stimulus
        );
        let mut on = playing.clone();
        on.max_level = Dbfs(-30.0);
        assert_eq!(
            max_level_stopped(&playing, &on),
            MaxLevelStopped::Nothing,
            "it plays on"
        );
        let mut raised = idle.clone();
        raised.max_level = Dbfs(-10.0);
        assert_eq!(
            max_level_stopped(&playing, &raised),
            MaxLevelStopped::Nothing
        );
        let mut burst = generator(-20.0, None);
        burst.detecting = true;
        assert_eq!(max_level_stopped(&burst, &idle), MaxLevelStopped::Detection);
        let mut within = burst.clone();
        within.max_level = Dbfs(-30.0);
        assert_eq!(
            max_level_stopped(&burst, &within),
            MaxLevelStopped::Nothing,
            "the burst plays on"
        );
    }

    /// A lowering the rig settings could not keep: marked on the row and in `ac2 status`,
    /// and the reply says what a restart takes only as the file was read.
    #[test]
    fn a_level_for_this_run_only() {
        let mut g = generator(-30.0, Some("foh"));
        assert_eq!(max_level_unstored(&g), None);
        let mut n = MaxLevelNotStored {
            reason: "Read-only file system (os error 30)".into(),
            restart_takes: Some(Dbfs(-20.0)),
        };
        g.max_level_not_stored = Some(n.clone());
        assert_eq!(
            max_level_unstored(&g).as_deref(),
            Some("−30.0 dBFS · for this run only: not stored")
        );
        assert_eq!(
            max_level_row(&g, None),
            "−30.0 dBFS · for this run only: not stored · set by foh · type a level to change it"
        );
        assert_eq!(
            max_level_line(&g),
            "−30.0 dBFS · for this run only: not stored · set by foh"
        );
        assert_eq!(
            max_level_not_stored_text(Dbfs(-30.0), &n),
            "max level −30.0 dBFS for this run only: could not be stored (Read-only file \
             system (os error 30)); a restart takes −20.0 dBFS"
        );
        n.restart_takes = None;
        assert!(
            max_level_not_stored_text(Dbfs(-30.0), &n)
                .ends_with("a restart takes the level the next start reads")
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
            local_line(&s),
            Some((
                "Local: ipc:///run/user/1000/ac2/ctrl.sock".to_owned(),
                Some("Apps of this user on this computer connect without keys")
            ))
        );
        assert_eq!(
            server_lines(&s),
            vec![
                "Server key fingerprint: SHA256:3f1c 9a2e 77b0 51d4",
                "Advertised over mDNS as \"foh-rig\"",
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
            vec!["Server key fingerprint: SHA256:3f1c 9a2e 77b0 51d4",]
        );
        let off = ac2_proto::samples::server_info_off();
        assert_eq!(local_line(&ac2_proto::samples::server_info_fixed()), None);
        assert_eq!(
            server_lines(&off),
            vec!["Server key: created when the network is first turned on",]
        );
    }
}
