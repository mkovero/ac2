//! The Connection page of the Settings view: the link to the daemon, this client's key, the
//! network of a rig on this computer ([`super::network`]), and the authorized and refused
//! clients.

use ac2_proto::model::{ClientRole, NetBind, NetworkServer, ServerInfo, ServerSummary};
use ac2_scene::network::NetChange;

use super::network::NetPicks;
use super::pairing::Pairing;
use crate::focus_line::{LINE_WENT, LineFocus};
use ac2_proto::units::RigId;

/// A line of the Connection page, by what it is (the focus is kept on one).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnLine {
    /// Add a rig (another daemon, or pair with one) in the connect dialog: the rigs held
    /// stay.
    ConnectOther,
    /// Drop the link and connect again now.
    Reconnect,
    /// *Start ac2d when none is running* (←/→ or Enter).
    StartLocal,
    /// *Stop ac2d when the app quits* (←/→ or Enter).
    StopOnQuit,
    /// The network of a rig on this computer: on or off (Enter, ←/→).
    Network,
    /// Where it binds (←/→ picks, Enter applies or types an address).
    Interface,
    /// Its port (Enter types it).
    Port,
    /// An authorized app, by name (a rig admitted to take this rig's inputs is under *Paired
    /// rigs*).
    Authorized(String),
    /// A refused peer, by what tells it from the others.
    Refused(RefusedId),
    /// Authorize a key typed with its name.
    AddKey,
    /// A rig paired with this one, or half paired (Enter mends, Delete twice unpairs).
    Paired(RigId),
    /// Whether that rig shares this rig's clock, as the operator states it (Enter, ←/→),
    /// under each rig this rig lists.
    SharedClock(RigId),
    /// *Pair with rig…*: Enter opens the pick of the rigs the app holds.
    PairWith,
    /// A rig in that pick (Enter pairs both ways).
    PairOffer(RigId),
    /// The fold under the shown rig's clock line (Enter, ←/→): its details.
    ClockDetails(RigId),
    /// The fold under a paired rig's line (Enter, ←/→): its details.
    BetweenDetails(RigId),
    /// *Wait for remote inputs*: the stream's link offset (Enter types it), while it has
    /// remote inputs.
    LinkOffset,
}

/// What a refused peer's line is. A key is the client, wherever it knocks from: its address
/// changes with the network it is on, and is drawn from the daemon's list, never held here. A
/// peer without CURVE has nothing else to be told by.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RefusedId {
    /// Its public key (Z85).
    Key(String),
    /// A peer that did not use CURVE, by its address.
    Keyless { address: String },
}

impl RefusedId {
    fn of(r: &ac2_proto::model::RefusedKey) -> Self {
        match &r.key {
            Some(k) => Self::Key(k.clone()),
            None => Self::Keyless {
                address: r.address.clone(),
            },
        }
    }
}

/// What the Connection page asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum ConnAction {
    Reconnect,
    ConnectOther,
    ToggleStartLocal,
    ToggleStopOnQuit,
    /// `auth.authorize`: a new key, or a role changed (the same key again).
    Authorize {
        name: String,
        key: String,
        role: ClientRole,
    },
    Revoke(String),
    /// `server.network`: `None` keeps what the rig has.
    Network {
        enabled: bool,
        bind: Option<NetBind>,
        port: Option<u16>,
        change: NetChange,
    },
    /// Reopen the stream with this link offset, seconds (`None`: the least that works).
    LinkOffset(Option<f64>),
    /// Open *Pair with rig…*'s pick.
    PairPick,
    /// Pair this rig with that one, both ways.
    Pair(RigId),
    /// Unpair this rig and that one, both ways where the app holds it.
    Unpair(RigId),
    /// The rig shown states (or takes back) that that rig shares its clock.
    SharedClock {
        rig: RigId,
        shared: bool,
    },
}

/// A typed edit of the Connection page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnEdit {
    /// The name a refused key is authorized under.
    Name { key: String },
    /// `name key`, for a key not seen yet.
    NameAndKey,
    /// The link offset: a time or `default`.
    LinkOffset,
    /// An address of the rig's computer for the network.
    Address,
    /// The network's port.
    Port,
}

/// The Connection page.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ConnectionPage {
    /// The focused line, by what it is ([`LineFocus`]).
    pub focus: LineFocus<ConnLine>,
    /// The daemon's last `server.info` (or why it could not be asked).
    pub server: Option<Result<ServerInfo, String>>,
    /// When it was last asked for, `now_s`.
    pub asked_s: Option<f64>,
    pub edit: Option<(ConnEdit, String)>,
    /// The authorized client Delete was pressed on once; a second press revokes.
    pub confirm: Option<String>,
    /// The authorized client ←/→ was pressed on once; a second press changes its role.
    pub role_confirm: Option<String>,
    pub notice: Option<String>,
    pub error: Option<String>,
    /// The open stream takes remote inputs: the link offset line is listed.
    pub remote: bool,
    /// The network's interface and port as picked here, not yet in force.
    pub net: NetPicks,
    /// `State.server` when `server.info` was last asked: a change made anywhere (another
    /// app, the CLI, a retry in the daemon) asks again at once.
    pub seen: Option<ServerSummary>,
    /// *Paired rigs* and *Pair with rig…*'s pick.
    pub pairing: Pairing,
    /// The details folds the page lists: the shown rig's clock, then the other rigs'.
    pub folds: Vec<ConnLine>,
    /// The folds shown: view state, closed whenever the page is made anew.
    pub shown: Vec<ConnLine>,
}

/// Seconds between `server.info` while the Connection page is shown: refused keys appear
/// while the operator watches for a new client to knock.
pub const SERVER_INFO_EVERY_S: f64 = 2.0;

/// The page's lines for `server`, in its three groups: this app's; the daemon's (its link,
/// its clock's details, its network and keys); the paired rigs, each with its shared clock
/// and its details among `folds`, then *Pair with rig…* and, with remote inputs, the link
/// offset.
pub fn conn_lines(
    server: Option<&ServerInfo>,
    pairing: &Pairing,
    folds: &[ConnLine],
    remote: bool,
) -> Vec<ConnLine> {
    let mut v = vec![
        ConnLine::ConnectOther,
        ConnLine::StartLocal,
        ConnLine::StopOnQuit,
        ConnLine::Reconnect,
    ];
    let (own, between): (Vec<_>, Vec<_>) = folds
        .iter()
        .cloned()
        .partition(|l| matches!(l, ConnLine::ClockDetails(_)));
    v.extend(own);
    if server.and_then(super::network::switch).is_some() {
        v.extend([ConnLine::Network, ConnLine::Interface, ConnLine::Port]);
    }
    if let Some(ServerInfo {
        network:
            NetworkServer {
                server_key: Some(_),
                authorized,
                refused,
                ..
            },
        ..
    }) = server
    {
        v.extend(
            authorized
                .iter()
                .filter(|a| a.role.rig_id().is_none())
                .map(|a| ConnLine::Authorized(a.name.clone())),
        );
        v.push(ConnLine::AddKey);
        v.extend(
            refused
                .iter()
                .flatten()
                .map(|r| ConnLine::Refused(RefusedId::of(r))),
        );
    }
    for r in &pairing.rows {
        v.push(ConnLine::Paired(r.rig));
        if r.shared_clock.is_some() {
            v.push(ConnLine::SharedClock(r.rig));
        }
        v.extend(
            between
                .iter()
                .filter(|l| **l == ConnLine::BetweenDetails(r.rig))
                .cloned(),
        );
    }
    // A rig heard but in no pairing the app sees.
    v.extend(
        between
            .into_iter()
            .filter(|l| !matches!(l, ConnLine::BetweenDetails(r) if pairing.row(*r).is_some())),
    );
    v.push(ConnLine::PairWith);
    v.extend(
        pairing
            .offers
            .iter()
            .flatten()
            .map(|o| ConnLine::PairOffer(o.rig)),
    );
    if remote {
        v.push(ConnLine::LinkOffset);
    }
    v
}

impl ConnectionPage {
    pub(super) fn server_info(&self) -> Option<&ServerInfo> {
        self.server.as_ref().and_then(|r| r.as_ref().ok())
    }

    /// The lines as of the last answer.
    pub fn lines(&self) -> Vec<ConnLine> {
        conn_lines(self.server_info(), &self.pairing, &self.folds, self.remote)
    }

    /// Where the focused line is listed.
    pub fn focus_index(&self) -> usize {
        self.focus.index(&self.lines())
    }

    /// The focused line as listed now.
    pub fn focused(&self) -> Option<ConnLine> {
        self.focus.focused(&self.lines())
    }

    /// Focuses `line` if it is listed.
    pub fn focus_line(&mut self, line: ConnLine) -> bool {
        self.focus.set(&self.lines(), line)
    }

    /// Focuses the `i`th line (a click). The click is aimed at the lines of the last pass
    /// and dispatched after this pass's answers: over lines changed since, the focus moves and
    /// the click's action is held as a key's is ([`LineFocus::set_row`]).
    pub fn focus_row(&mut self, i: usize) {
        self.focus.set_row(&self.lines(), i);
    }

    /// Follows the lines after each message ([`LineFocus::settle`]).
    pub fn settle(&mut self, drawn: bool) {
        self.focus.settle(self.lines(), drawn);
    }

    /// An action key (Enter, Delete, ←/→, A) in the pass the focused line went in
    /// ([`LineFocus::landed`]): Delete on the line now focused could revoke a client or unpair
    /// a rig nobody chose. The key only says so; the next press, on the page as drawn, acts.
    fn held(&mut self) -> bool {
        let held = self.focus.landed();
        if held {
            self.notice = Some(LINE_WENT.into());
        }
        held
    }

    /// Whether the details under fold `l` are shown.
    pub fn is_shown(&self, l: &ConnLine) -> bool {
        self.shown.contains(l)
    }

    fn fold(&mut self, l: ConnLine, show: bool) {
        self.shown.retain(|x| *x != l);
        if show {
            self.shown.push(l);
        }
    }

    pub(super) fn clear(&mut self) {
        self.net.confirm_on = false;
        self.confirm = None;
        self.role_confirm = None;
        self.pairing.confirm = None;
        self.notice = None;
        self.error = None;
    }

    pub fn move_focus(&mut self, d: i32) {
        self.clear();
        self.edit = None;
        self.focus.step(&self.lines(), d, true);
    }

    /// Enter: what the focused line does, or the typed edit's result.
    pub fn enter(&mut self) -> Option<ConnAction> {
        self.notice = None;
        self.error = None;
        if let Some((kind, text)) = self.edit.take() {
            let t = text.trim();
            return match kind {
                ConnEdit::Name { key } => {
                    let mut parts = t.split_whitespace();
                    match (parts.next(), parts.next().and_then(role_of), parts.next()) {
                        (Some(name), Some(role), None) => Some(ConnAction::Authorize {
                            name: name.to_owned(),
                            key,
                            role,
                        }),
                        _ => {
                            self.error = Some(
                                "type a name without spaces, a space and viewer or operator \
                                 (e.g. tablet viewer)"
                                    .into(),
                            );
                            self.edit = Some((ConnEdit::Name { key }, text));
                            None
                        }
                    }
                }
                ConnEdit::LinkOffset => match ac2_scene::cross_rig::parse_link_offset(t) {
                    Ok(o) => Some(ConnAction::LinkOffset(o)),
                    Err(e) => {
                        self.error = Some(e);
                        self.edit = Some((ConnEdit::LinkOffset, text));
                        None
                    }
                },
                ConnEdit::Address | ConnEdit::Port => self.net_edit(kind, text),
                ConnEdit::NameAndKey => {
                    let mut parts = t.split_whitespace();
                    match (
                        parts.next(),
                        parts.next(),
                        parts.next().and_then(role_of),
                        parts.next(),
                    ) {
                        (Some(name), Some(key), Some(role), None) => Some(ConnAction::Authorize {
                            name: name.to_owned(),
                            key: key.to_owned(),
                            role,
                        }),
                        _ => {
                            self.error = Some(
                                "type the name, the client's key (40 characters, as `ac2 auth \
                                 show` prints it) and viewer or operator, spaces between"
                                    .into(),
                            );
                            self.edit = Some((ConnEdit::NameAndKey, text));
                            None
                        }
                    }
                }
            };
        }
        if self.held() {
            return None;
        }
        match self.focused()? {
            ConnLine::Reconnect => Some(ConnAction::Reconnect),
            ConnLine::ConnectOther => Some(ConnAction::ConnectOther),
            l @ (ConnLine::ClockDetails(_) | ConnLine::BetweenDetails(_)) => {
                let shown = self.is_shown(&l);
                self.fold(l, !shown);
                None
            }
            ConnLine::StartLocal | ConnLine::StopOnQuit | ConnLine::SharedClock(_) => {
                self.toggle(1)
            }
            l @ (ConnLine::Network | ConnLine::Interface | ConnLine::Port) => self.net_enter(&l),
            ConnLine::AddKey => {
                self.edit = Some((ConnEdit::NameAndKey, String::new()));
                None
            }
            ConnLine::Refused(..) => {
                self.start_authorize();
                None
            }
            ConnLine::Authorized(_) => {
                self.notice = Some(
                    "←/→ twice changes its role (operator or viewer) · Delete twice revokes \
                     this client's key"
                        .into(),
                );
                None
            }
            ConnLine::LinkOffset => {
                self.edit = Some((ConnEdit::LinkOffset, String::new()));
                None
            }
            ConnLine::PairWith if self.pairing.offers.is_some() => {
                self.pairing.offers = None;
                None
            }
            ConnLine::PairWith => Some(ConnAction::PairPick),
            ConnLine::PairOffer(rig) => {
                let o = self.pairing.offer(rig)?;
                match &o.refusal {
                    Some(why) => {
                        self.error = Some(why.clone());
                        None
                    }
                    None => Some(ConnAction::Pair(rig)),
                }
            }
            ConnLine::Paired(rig) => {
                use ac2_scene::pairing as words;
                let r = self.pairing.row(rig)?;
                if r.halves.both_ways() {
                    self.notice = Some(words::unpair_hint(&r.name));
                    return None;
                }
                if !r.mend() {
                    self.notice = Some(words::cant_tell(&r.name, &r.halves));
                    return None;
                }
                match r.unreached {
                    None => Some(ConnAction::Pair(rig)),
                    Some(words::Unseen::NotConnected) => {
                        self.error =
                            Some(words::refusal(&r.name, &words::PairRefusal::NotConnected));
                        None
                    }
                    Some(_) => {
                        self.error = Some(words::not_held(&r.name));
                        None
                    }
                }
            }
        }
    }

    /// ←/→ (`d`) on an `ac2d` row: its choice flipped; on the network's switch as Enter; on
    /// the interface, the next choice; on a paired rig's shared clock, the statement
    /// flipped; nothing elsewhere.
    pub fn toggle(&mut self, d: i32) -> Option<ConnAction> {
        if self.held() {
            return None;
        }
        match self.focused()? {
            ConnLine::StartLocal => Some(ConnAction::ToggleStartLocal),
            ConnLine::StopOnQuit => Some(ConnAction::ToggleStopOnQuit),
            // Two-way, as the Leq dialog's cue fold: → shows, ← hides.
            l @ (ConnLine::ClockDetails(_) | ConnLine::BetweenDetails(_)) => {
                self.fold(l, d > 0);
                None
            }
            ConnLine::Network => self.net_enter(&ConnLine::Network),
            ConnLine::Interface => {
                self.cycle_interface(d);
                None
            }
            ConnLine::Authorized(name) => self.change_role(name),
            ConnLine::SharedClock(rig) => {
                let shared = self.pairing.row(rig)?.shared_clock?;
                Some(ConnAction::SharedClock {
                    rig,
                    shared: !shared,
                })
            }
            _ => None,
        }
    }

    fn authorized(&self, name: &str) -> Option<&ac2_proto::model::AuthorizedClient> {
        self.server_info()?
            .network
            .authorized
            .iter()
            .find(|a| a.name == name)
    }

    /// ←/→ on an authorized client: an operator made a viewer or a viewer an operator, its
    /// key kept, on the second press.
    fn change_role(&mut self, name: String) -> Option<ConnAction> {
        let a = self.authorized(&name)?;
        let (role, says) = match a.role {
            ClientRole::Operator => (
                ClientRole::Viewer,
                "a viewer: it may only look, and loses the generator (output fades out)",
            ),
            ClientRole::Viewer => (ClientRole::Operator, "an operator: it may drive the rig"),
            // Under *Paired rigs*, with no role to choose.
            ClientRole::Rig { .. } => return None,
        };
        let key = a.key.clone();
        if self.role_confirm.as_deref() == Some(name.as_str()) {
            self.role_confirm = None;
            return Some(ConnAction::Authorize { name, key, role });
        }
        self.notice = Some(format!(
            "←/→ again makes {name} {says}; its connections drop and come back"
        ));
        self.role_confirm = Some(name);
        None
    }

    /// A on a refused key: types the name it is authorized under.
    pub fn start_authorize(&mut self) -> bool {
        self.clear();
        if self.held() {
            return false;
        }
        match self.focused() {
            Some(ConnLine::Refused(RefusedId::Key(key))) => {
                self.edit = Some((ConnEdit::Name { key }, String::new()));
                true
            }
            Some(ConnLine::Refused(RefusedId::Keyless { .. })) => {
                self.error = Some(
                    "that peer did not use CURVE: it has no key to authorize (an old or foreign \
                     client)"
                        .into(),
                );
                false
            }
            _ => {
                self.notice =
                    Some("A authorizes a refused key: move to one under Refused keys".into());
                false
            }
        }
    }

    /// Delete: revokes the focused authorized client, or unpairs the focused paired rig, on
    /// the second press.
    pub fn delete(&mut self) -> Option<ConnAction> {
        self.notice = None;
        self.error = None;
        if self.held() {
            return None;
        }
        let name = match self.focused() {
            Some(ConnLine::Authorized(name)) => name,
            Some(ConnLine::Paired(rig)) => {
                let r = self.pairing.row(rig)?;
                let ask = ac2_scene::pairing::unpair_confirm(&r.name, r.unreached, &r.halves);
                if self.pairing.confirm == Some(rig) {
                    self.pairing.confirm = None;
                    return Some(ConnAction::Unpair(rig));
                }
                self.pairing.confirm = Some(rig);
                self.notice = Some(ask);
                return None;
            }
            _ => {
                self.notice = Some(
                    "Delete revokes an authorized client or unpairs a paired rig: move to one"
                        .into(),
                );
                return None;
            }
        };
        if self.confirm.as_deref() == Some(name.as_str()) {
            self.confirm = None;
            return Some(ConnAction::Revoke(name));
        }
        self.confirm = Some(name.clone());
        self.notice = Some(format!(
            "Delete again revokes {name}: it is refused at once and cannot connect again"
        ));
        None
    }

    pub fn typing(&self) -> bool {
        self.edit.is_some()
    }

    pub fn type_text(&mut self, s: &str) {
        if let Some((_, t)) = &mut self.edit {
            t.push_str(s);
            self.error = None;
        }
    }

    pub fn backspace(&mut self) {
        if let Some((_, t)) = &mut self.edit {
            t.pop();
        }
    }

    /// What the edit line says before the typed text.
    pub fn edit_label(&self) -> Option<&'static str> {
        match &self.edit {
            Some((ConnEdit::Name { .. }, _)) => {
                Some("Authorize this key as (name, then viewer or operator):")
            }
            Some((ConnEdit::NameAndKey, _)) => {
                Some("Authorize a client (name, key, then viewer or operator):")
            }
            Some((ConnEdit::LinkOffset, _)) => Some(ac2_scene::cross_rig::LINK_OFFSET_PROMPT),
            Some((ConnEdit::Address, _)) => Some(ac2_scene::network::ADDRESS_PROMPT),
            Some((ConnEdit::Port, _)) => Some(ac2_scene::network::PORT_PROMPT),
            None => None,
        }
    }
}

/// This client's key, as the Connection page shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientKey {
    pub fingerprint: String,
    /// Z85, for the daemon operator to authorize.
    pub key: String,
}

/// The Connection page's *This app* lines: this app's build (`build`, as `ac2 --version`
/// prints it) and its key.
pub fn app_lines(build: &str, key: Option<&ClientKey>) -> Vec<String> {
    vec![
        format!("Version: ac2-ui {build}"),
        match key {
            Some(k) => format!(
                "This app's key: fingerprint {} · {} (what a rig's operator authorizes)",
                k.fingerprint, k.key
            ),
            None => "This app has no key yet: pairing with a rig (Connect a rig…) makes one; this \
                     computer's ac2d needs none"
                .into(),
        },
    ]
}

/// The link to the shown rig's daemon in one line: where it is, how the link stands and as
/// whom the daemon knows this app, its software.
pub fn daemon_line(
    target: &str,
    state: &str,
    client_id: Option<&str>,
    server: Option<&str>,
) -> String {
    let mut s = format!("{target} · {state}");
    if let (Some(c), Some(_)) = (client_id, server) {
        s.push_str(&format!(" as {c}"));
    }
    if let Some(v) = server {
        s.push_str(&format!(" · {v}"));
    }
    s
}

/// The *Start ac2d when none is running* row, and its hover.
pub fn start_local_text(on: bool) -> (String, Option<&'static str>) {
    let (v, tip) = if on {
        ("on", None)
    } else {
        ("off", Some("Off: the app only connects, as to a service"))
    };
    (format!("Start ac2d when none is running: {v} (←→)"), tip)
}

/// The *Stop ac2d when the app quits* row, and its hover; `forced` inside an AppImage.
pub fn stop_on_quit_text(on: bool, forced: bool) -> (String, Option<&'static str>) {
    if forced {
        return (
            "Stop ac2d when the app quits: always on".into(),
            Some("The AppImage's files go away when the app quits"),
        );
    }
    let v = if on { "on" } else { "off" };
    (
        format!("Stop ac2d when the app quits: {v} (←→)"),
        Some("Only an ac2d this app started; a change applies from its next start"),
    )
}

/// The Connection page's action lines (the `ac2d` rows: [`start_local_text`],
/// [`stop_on_quit_text`]).
pub fn conn_line_text(l: &ConnLine, server: Option<&ServerInfo>) -> String {
    match l {
        ConnLine::Reconnect => "Reconnect now (Enter)".into(),
        ConnLine::ConnectOther => {
            "Connect a rig (another daemon, or pair with one)… (Enter)".into()
        }
        ConnLine::Authorized(name) => server
            .and_then(|s| {
                s.network
                    .authorized
                    .iter()
                    .find(|a| &a.name == name)
                    .map(ac2_scene::rig::authorized_row)
            })
            .unwrap_or_else(|| name.clone()),
        // Drawn with what they need from the app (the prefs, the stream, the page's picks:
        // [`ConnectionPage::net_line_text`]).
        ConnLine::Network
        | ConnLine::Interface
        | ConnLine::Port
        | ConnLine::Refused(..)
        | ConnLine::StartLocal
        | ConnLine::StopOnQuit
        | ConnLine::LinkOffset
        | ConnLine::Paired(_)
        | ConnLine::SharedClock(_)
        | ConnLine::PairOffer(_)
        | ConnLine::ClockDetails(_)
        | ConnLine::BetweenDetails(_) => String::new(),
        ConnLine::PairWith => ac2_scene::pairing::PAIR_WITH.into(),
        ConnLine::AddKey => "Authorize a client by its key… (Enter)".into(),
    }
}

/// The role typed after a name: the two an app's key may have.
fn role_of(word: &str) -> Option<ClientRole> {
    match word.to_ascii_lowercase().as_str() {
        "operator" => Some(ClientRole::Operator),
        "viewer" => Some(ClientRole::Viewer),
        _ => None,
    }
}
