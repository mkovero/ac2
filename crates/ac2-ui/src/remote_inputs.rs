//! Remote inputs on the Audio I/O page (`docs/design/remote-inputs.md` §5): the add dialog's
//! model and the pure parts of pairing two rigs (the name one rig is admitted under on the
//! other, the address the stream's rig reaches the source at). The reducer side is in
//! `state/remote_impl.rs`; every word is `ac2_scene::remote_inputs`'.

use ac2_proto::units::RigId;

/// The add dialog (*Add an input from another rig…*), open over the Audio I/O page.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RemotePick {
    /// The focused input among the ones that can be picked.
    pub focus: usize,
    /// Why the last pick was refused.
    pub error: Option<String>,
}

/// The remote-input state of the Audio I/O page.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RemoteRows {
    /// The add dialog, while open.
    pub pick: Option<RemotePick>,
    /// The slot Delete was pressed on once: a second press removes it.
    pub confirm: Option<u16>,
}

/// A line of the add dialog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PickLine {
    /// Words: why a rig's inputs cannot be taken, or why none can.
    Text { text: String, problem: bool },
    /// An input of rig `rig` (its device input `channel`), `added` when the stream has it.
    Input {
        rig: RigId,
        channel: u16,
        text: String,
        added: bool,
    },
}

impl PickLine {
    /// The input this line picks, if it can be picked.
    pub fn pick(&self) -> Option<(RigId, u16)> {
        match self {
            Self::Input {
                rig,
                channel,
                added: false,
                ..
            } => Some((*rig, *channel)),
            _ => None,
        }
    }
}

/// A remote input's row on the Audio I/O page, all its words from `ac2-scene`.
#[derive(Clone, Debug, PartialEq)]
pub struct RemoteRow {
    pub slot: u16,
    /// Its rig, as the heading above it names it.
    pub rig: String,
    /// The row text its rig gives it (input, kind, mic, curve, calibration).
    pub text: String,
    /// Its link and audio in words.
    pub state: String,
    /// How the state is coloured (a problem is said in words too).
    pub tone: ac2_scene::between_rigs::InputTone,
    pub reading: ac2_scene::meter::MeterReading,
}

/// The name rig `label` is admitted under on another rig: an authorized key's name there
/// (`A–Z a–z 0–9 . _ -`, at most 64), marked as a rig's so it never takes the name of an
/// app the operator authorized from the same computer.
pub fn admit_name(label: &str) -> String {
    let mut s: String = format!("rig-{label}")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '-'
            }
        })
        .collect();
    s.truncate(64);
    s
}

/// `tcp://host:port` → (`host`, port), brackets of an IPv6 host removed.
fn split_endpoint(e: &str) -> Option<(String, u16)> {
    let rest = e.strip_prefix("tcp://")?;
    let (host, port) = rest.rsplit_once(':')?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    Some((host.to_owned(), port.parse().ok()?))
}

fn tcp(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("tcp://[{host}]:{port}")
    } else {
        format!("tcp://{host}:{port}")
    }
}

/// Where another rig reaches a source rig whose daemon's ctrl is bound at `ctrl` (its data
/// is on the next port, which the pairing rig derives): at the
/// host this app reaches it at over the network (`via`), else at the address it is bound to,
/// else, bound to every interface of this computer, at this computer's name (`local_host`).
/// `None` when it listens on loopback only: no other rig can reach it.
pub fn peer_endpoints(ctrl: &str, via: Option<&str>, local_host: &str) -> Option<String> {
    let (bound, ctrl_port) = split_endpoint(ctrl)?;
    let ip = bound.parse::<std::net::IpAddr>().ok();
    // Any address in 127/8 or ::1 is this computer only, as is the name `localhost`.
    let loopback = ip.is_some_and(|a| a.is_loopback()) || bound.eq_ignore_ascii_case("localhost");
    let wildcard = bound == "*" || ip.is_some_and(|a| a.is_unspecified());
    let host = match via {
        Some(h) if !loopback => h.to_owned(),
        _ if loopback => return None,
        _ if wildcard => local_host.to_owned(),
        _ => bound,
    };
    Some(tcp(&host, ctrl_port))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rig_is_admitted_under_a_name_of_its_own_kind() {
        assert_eq!(admit_name("pupu"), "rig-pupu");
        assert_eq!(admit_name("ac2 on pupu"), "rig-ac2-on-pupu");
        assert_eq!(admit_name(&"x".repeat(80)).len(), 64);
    }

    #[test]
    fn the_source_is_reached_where_the_app_reaches_it_else_where_it_listens() {
        let ep = peer_endpoints;
        assert_eq!(
            ep("tcp://0.0.0.0:7700", Some("192.168.9.27"), "app"),
            Some("tcp://192.168.9.27:7700".into())
        );
        assert_eq!(
            ep("tcp://0.0.0.0:7700", None, "ketunkolo"),
            Some("tcp://ketunkolo:7700".into())
        );
        assert_eq!(
            ep("tcp://10.0.0.5:7700", None, "ketunkolo"),
            Some("tcp://10.0.0.5:7700".into())
        );
        assert_eq!(ep("tcp://127.0.0.1:7700", None, "ketunkolo"), None);
        // Every loopback address, written any way, and the name localhost.
        for lo in ["127.0.1.1", "[::1]", "[0:0:0:0:0:0:0:1]", "LOCALHOST"] {
            assert_eq!(
                ep(&format!("tcp://{lo}:7700"), Some("192.168.9.27"), "k"),
                None,
                "{lo}"
            );
        }
        assert_eq!(
            ep("tcp://[0:0:0:0:0:0:0:0]:7700", None, "ketunkolo"),
            Some("tcp://ketunkolo:7700".into())
        );
        assert_eq!(
            ep("tcp://[::]:7700", Some("fe80::1"), "x"),
            Some("tcp://[fe80::1]:7700".into())
        );
    }
}
