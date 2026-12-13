//! The window's top bar wording beside its line ([`crate::top_bar`]): the rigs drop-down, the
//! key hints and the stop at its right edge, and what a rig whose link is down reads as.
//!
//! Plain data in, text out, so the bar reads the same in every state the tests can name
//! without a window.

/// How the link's dot is coloured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkTone {
    Ok,
    Warn,
    Fault,
}

/// The stopped-audio segment's hover: the banner and its detail.
pub fn stopped_hover(banner: &str, detail: &str) -> String {
    format!("{banner} · {detail}")
}

/// The key hints at the bar's right edge, for the Help and Palette keys as the keymap
/// names them.
pub fn keys_hint(help: &str, palette: &str) -> String {
    format!("{help} keys · {palette} commands")
}

/// The bar's stop while anything is armed or playing: the key that stops from anywhere,
/// with what it stops, since the bar's other items are measurements that stop with S.
pub fn stop_label(stop: &str) -> String {
    format!("■ Stop stimulus: {stop}")
}

/// The stop's hover with one rig: it stops every generator there, not only the one shown.
pub fn stop_tip(stop: &str) -> String {
    format!("{stop} stops every generator of this rig")
}

/// The key hints' hover: the bar already names the Help and Palette keys, so the hover
/// adds the one it does not.
pub fn keys_tip(key_hints: &str) -> String {
    format!("{key_hints} shows or hides the panes' key hints")
}

/// The rigs drop-down's row for adding a rig.
pub const RIG_CONNECT: &str = "Connect a rig…";

/// Shown when the rig shown cannot change because a window acts on it.
pub const RIG_SWITCH_WINDOW_OPEN: &str = "close the window first: it acts on the rig shown";

/// What a rig whose link lost its daemon is, in the drop-down and on its panes.
pub const RIG_UNREACHABLE: &str = "unreachable · retrying";

/// What a rig whose daemon refuses this app's key is, in the drop-down and on its panes.
pub const RIG_NOT_AUTHORIZED: &str = "has not authorized this app";

/// Why a rig's link is down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RigDown {
    /// No answer yet: the daemon is not running or not reachable from here; the app
    /// retries.
    Unreachable,
    /// The daemon answers but its authorized clients do not list this app's key: retrying
    /// cannot help until the key is added on that host.
    NotAuthorized,
    /// The rig said it turned its network off before the link went: on purpose, not a
    /// fault. The app keeps trying, and connects once it is back on.
    NetworkOff,
    /// The daemon answers but refuses this app's data connection: its key already holds
    /// `limit` live ones there (every ac2 run of this user shares the key). The app tries
    /// again after `retry_s` seconds.
    Refused { limit: u8, retry_s: u64 },
}

/// What a rig refusing this app's data connection reads as, after its name, everywhere the
/// link's state is said.
pub fn rig_refused(limit: u8, retry_s: u64) -> String {
    format!("refused: {limit} connections with this key already live · retrying in {retry_s} s")
}

/// The rigs drop-down's row closing the rig shown.
pub fn rig_close(name: &str) -> String {
    format!("Close {name}")
}

/// A rig's row in the rigs drop-down: its name, and why it is greyed when its link is down.
pub fn rig_row(name: &str, down: Option<RigDown>) -> String {
    match down {
        None => name.to_owned(),
        Some(RigDown::Unreachable) => format!("{name} · {RIG_UNREACHABLE}"),
        Some(RigDown::NotAuthorized) => format!("{name} · {RIG_NOT_AUTHORIZED}"),
        Some(RigDown::NetworkOff) => format!("{name} · {}", crate::network::RIG_NETWORK_OFF),
        Some(RigDown::Refused { limit, retry_s }) => {
            format!("{name} · {}", rig_refused(limit, retry_s))
        }
    }
}

/// The title of a pane showing a rig other than the one shown: whose it is first.
pub fn rig_pane_title(rig: &str, title: &str) -> String {
    format!("{rig} · {title}")
}

/// What a pane of a rig whose link is down shows instead of its content. A refused key
/// points where the line to add is spelled out.
pub fn rig_pane_down(rig: &str, down: RigDown) -> String {
    match down {
        RigDown::Unreachable => format!("{rig} {RIG_UNREACHABLE}"),
        RigDown::NotAuthorized => {
            format!("{rig} {RIG_NOT_AUTHORIZED} · Settings › Connection says what to add")
        }
        RigDown::NetworkOff => format!("{rig} {}", crate::network::RIG_NETWORK_OFF),
        RigDown::Refused { limit, retry_s } => format!("{rig} {}", rig_refused(limit, retry_s)),
    }
}

/// What a pane of a closed rig shows: it stays, saying which rig it was.
pub fn rig_pane_closed(rig: &str) -> String {
    format!("{rig} not connected")
}

/// A key or click on another rig's pane would open a window, which acts on the rig shown.
pub fn rig_window_elsewhere(rig: &str) -> String {
    format!("switch to {rig} to open that window")
}

/// The daemon reached is a rig already held.
pub fn rig_already_connected(rig: &str) -> String {
    format!("{rig} is already connected")
}

/// A rig closed.
pub fn rig_closed(rig: &str) -> String {
    format!("{rig} closed")
}

/// The rigs drop-down's tip.
pub const RIG_MENU_TIP: &str = "Switch, connect or close a rig";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rig_says_why_it_is_down() {
        assert_eq!(rig_row("pupu", None), "pupu");
        assert_eq!(
            rig_row("pupu", Some(RigDown::Unreachable)),
            "pupu · unreachable · retrying"
        );
        assert_eq!(
            rig_row("kiosk", Some(RigDown::NotAuthorized)),
            "kiosk · has not authorized this app"
        );
        assert_eq!(
            rig_pane_down("kiosk", RigDown::NotAuthorized),
            "kiosk has not authorized this app · Settings › Connection says what to add"
        );
    }

    #[test]
    fn keys_and_small_parts() {
        assert_eq!(keys_hint("F1", "P"), "F1 keys · P commands");
        assert_eq!(stop_label("Shift+Esc"), "■ Stop stimulus: Shift+Esc");
        assert_eq!(keys_tip("K"), "K shows or hides the panes' key hints");
        assert_eq!(
            stopped_hover("Audio stopped", "xrun"),
            "Audio stopped · xrun"
        );
    }
}
