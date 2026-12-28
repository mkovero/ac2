//! Settings › Connection keeps its focus on a line by what the line is: a `server.info`
//! answer that adds or drops lines above leaves it there, and a focused line that goes hands
//! the focus on without an action key acting on the new line before it was drawn; a click on
//! a row of lines changed since they were drawn moves the focus and acts on nothing.

use super::*;
use crate::focus_line::LINE_WENT;
use crate::settings::{ConnEdit, ConnLine, Page, RefusedId};
use ac2_proto::model::ServerInfo;

fn page(t: &T) -> &crate::settings::ConnectionPage {
    &t.st.overlay.settings().expect("Settings open").connection
}

fn answer(t: &mut T, info: ServerInfo) {
    t.conn(ConnEvent::Server {
        what: None,
        result: Ok(Box::new(info)),
    });
}

/// The sample daemon's info without the authorized client `name`.
fn without(name: &str) -> ServerInfo {
    let mut info = ac2_proto::samples::server_info();
    info.network.authorized.retain(|a| a.name != name);
    info
}

fn focus(t: &mut T, l: ConnLine) {
    if let Overlay::Settings(s) = &mut t.st.overlay {
        assert!(s.connection.focus_line(l), "listed");
    }
}

fn revoked(r: &[Request]) -> Vec<String> {
    r.iter()
        .filter_map(|r| match r {
            Request::ServerCall {
                cmd: Command::AuthRevoke { name },
                ..
            } => Some(name.clone()),
            _ => None,
        })
        .collect()
}

/// The Connection page shown with `info` answered and drawn.
fn shown(info: ServerInfo) -> T {
    let mut t = T::new();
    t.st.open_settings(Page::Connection, &mut Vec::new());
    answer(&mut t, info);
    t.tick(0.1);
    t
}

/// A client authorized elsewhere lands above the focused one: the focus stays on that
/// client, and Delete twice revokes it, not the one now at its old place.
#[test]
fn a_line_added_above_leaves_the_focus_on_its_line() {
    let mut t = shown(without("laptop"));
    focus(&mut t, ConnLine::Authorized("phone".into()));
    let at = page(&t).focus_index();
    answer(&mut t, ac2_proto::samples::server_info());
    t.tick(0.2);
    assert_eq!(
        page(&t).focused(),
        Some(ConnLine::Authorized("phone".into()))
    );
    assert_eq!(page(&t).focus_index(), at + 1);
    assert!(revoked(&t.key("Delete")).is_empty());
    assert_eq!(revoked(&t.key("Delete")), vec!["phone".to_string()]);
}

/// The focused client revoked elsewhere: the focus goes to the line that took its place
/// (the next client), and a Delete in the same pass, before that was drawn, acts on nothing
/// and says why; once drawn, Delete asks again before it revokes the new line.
#[test]
fn the_focused_line_gone_holds_the_action_key_until_drawn() {
    let mut t = shown(ac2_proto::samples::server_info());
    focus(&mut t, ConnLine::Authorized("laptop".into()));
    assert!(revoked(&t.key("Delete")).is_empty(), "asks first");
    answer(&mut t, without("laptop"));
    assert_eq!(
        page(&t).focused(),
        Some(ConnLine::Authorized("phone".into()))
    );
    // The second press of the pair, in the pass the line went: no revoke, of either.
    assert!(revoked(&t.key("Delete")).is_empty());
    assert_eq!(page(&t).notice.as_deref(), Some(LINE_WENT));
    assert!(t.key("Enter").is_empty());
    t.tick(0.2);
    assert!(
        revoked(&t.key("Delete")).is_empty(),
        "the new line asks first"
    );
    assert_eq!(revoked(&t.key("Delete")), vec!["phone".to_string()]);
}

/// Lines gone: the focus goes to the next line below that is still listed, else the nearest
/// above.
#[test]
fn a_gone_line_hands_the_focus_below_else_above() {
    let mut p = crate::settings::ConnectionPage {
        server: Some(Ok(ac2_proto::samples::server_info())),
        remote: true,
        ..Default::default()
    };
    p.settle(true);
    assert!(p.focus_line(ConnLine::AddKey));
    // A rig reached without CURVE: its keys' lines go, *Pair with rig…* takes the place.
    p.server = Some(Ok(ac2_proto::samples::server_info_fixed()));
    if let Some(Ok(i)) = &mut p.server {
        i.network.server_key = None;
    }
    p.settle(false);
    assert_eq!(p.focused(), Some(ConnLine::PairWith));
    assert!(p.focus.landed());
    p.settle(true);
    assert!(!p.focus.landed(), "drawn");
    // The last line goes: the one above takes the focus.
    assert!(p.focus_line(ConnLine::LinkOffset));
    p.remote = false;
    p.settle(false);
    assert_eq!(p.focused(), Some(ConnLine::PairWith));
    assert_eq!(p.enter(), None);
    assert_eq!(p.notice.as_deref(), Some(LINE_WENT));
}

/// The calibrations view: a calibration taken by another client lands above the one Delete
/// was pressed on once; the second Delete deletes the one asked about, not the newcomer now
/// at its old place.
#[test]
fn a_calibration_added_above_leaves_delete_on_its_line() {
    let mut t = T::new();
    let st = mm1_state(CurveChoice::NotChosen);
    t.conn(mirror(st.clone()));
    t.st.apply(Msg::Command(CommandId::Calibrations), &t.keys);
    t.key("End");
    t.key("ArrowUp");
    let asked = st.calibrations[0].key.clone();
    assert_eq!(
        cal_view(&t).focused(&st),
        Some(crate::cal_view::CalLine::Sensitivity(asked.clone()))
    );
    assert!(t.key("Delete").is_empty(), "asks first");
    let mut more = st.clone();
    let mut other = more.calibrations[0].clone();
    other.key.mic = "AAA first".into();
    more.calibrations.insert(0, other);
    t.conn(mirror(more));
    t.tick(0.2);
    let r = t.key("Delete");
    let deleted: Vec<&CalKey> = r
        .iter()
        .filter_map(|r| match r {
            Request::Call {
                cmd:
                    Command::CalDelete {
                        key: ac2_proto::model::CalRef::Spl(k),
                    },
                ..
            } => Some(k),
            _ => None,
        })
        .collect();
    assert_eq!(deleted, vec![&asked]);
}

fn click(t: &mut T, i: usize) -> Vec<Request> {
    t.st.apply(Msg::Settings(SettingsMsg::Connection(i)), &t.keys)
}

fn row_of(t: &T, l: &ConnLine) -> usize {
    page(t).lines().iter().position(|x| x == l).expect("listed")
}

/// Delete pressed once on a client, which then goes with an answer; in that pass a click
/// lands on its row as drawn, now the next client's: the click moves the focus there but
/// arms nothing, and Delete in the same pass revokes nobody. Once drawn, it acts.
#[test]
fn a_click_in_the_pass_the_focused_line_went_only_moves_the_focus() {
    let mut t = shown(ac2_proto::samples::server_info());
    focus(&mut t, ConnLine::Authorized("laptop".into()));
    let row = row_of(&t, &ConnLine::Authorized("laptop".into()));
    assert!(revoked(&t.key("Delete")).is_empty(), "asks first");
    answer(&mut t, without("laptop"));
    click(&mut t, row);
    assert_eq!(
        page(&t).focused(),
        Some(ConnLine::Authorized("phone".into()))
    );
    assert!(page(&t).focus.landed());
    assert!(revoked(&t.key("Delete")).is_empty());
    assert!(revoked(&t.key("Delete")).is_empty());
    t.tick(0.2);
    assert!(revoked(&t.key("Delete")).is_empty(), "asks first");
    assert_eq!(revoked(&t.key("Delete")), vec!["phone".to_string()]);
}

/// A client added above, the focused line still listed: a click on a row as drawn is now on
/// the line that slid into it, and only moves the focus. Clicked again once drawn, it acts.
#[test]
fn a_click_on_lines_shifted_by_an_answer_does_not_act() {
    let mut t = shown(without("laptop"));
    focus(&mut t, ConnLine::Authorized("phone".into()));
    let row = row_of(&t, &ConnLine::AddKey);
    answer(&mut t, ac2_proto::samples::server_info());
    assert_ne!(page(&t).lines()[row], ConnLine::AddKey, "shifted");
    click(&mut t, row);
    assert_eq!(page(&t).edit, None, "no prompt opened");
    assert_eq!(page(&t).notice.as_deref(), Some(LINE_WENT));
    t.tick(0.2);
    let row = row_of(&t, &ConnLine::AddKey);
    click(&mut t, row);
    assert!(page(&t).edit.is_some(), "the prompt, once drawn");
}

/// With nothing changed since the draw, a click acts at once.
#[test]
fn a_click_on_the_lines_as_drawn_acts() {
    let mut t = shown(ac2_proto::samples::server_info());
    let row = row_of(&t, &ConnLine::AddKey);
    click(&mut t, row);
    assert!(page(&t).edit.is_some());
}

/// The sample daemon's info with its keyed refusal knocking from another address.
fn refused_moved() -> ServerInfo {
    let mut info = ac2_proto::samples::server_info();
    let r = &mut info.network.refused.as_mut().expect("refusals")[0];
    assert!(r.key.is_some());
    r.address = "10.0.0.7".into();
    info
}

fn refused_key() -> RefusedId {
    let info = ac2_proto::samples::server_info();
    RefusedId::Key(
        info.network.refused.expect("refusals")[0]
            .key
            .clone()
            .expect("a key"),
    )
}

/// A refused key knocking from another address is the same line: the focus stays on it and
/// Enter, in the same pass, asks its name.
#[test]
fn a_refused_keys_new_address_keeps_the_focus_on_it() {
    let mut t = shown(ac2_proto::samples::server_info());
    focus(&mut t, ConnLine::Refused(refused_key()));
    answer(&mut t, refused_moved());
    assert_eq!(page(&t).focused(), Some(ConnLine::Refused(refused_key())));
    assert!(!page(&t).focus.landed());
    t.key("Enter");
    assert!(
        matches!(&page(&t).edit, Some((ConnEdit::Name { .. }, _))),
        "{:?}",
        page(&t).notice
    );
}

/// The keyed refusal above the focused keyless one moves address: the lines are the same,
/// and nothing is held.
#[test]
fn a_refused_keys_new_address_above_leaves_the_focus_alone() {
    let mut t = shown(ac2_proto::samples::server_info());
    let keyless = ConnLine::Refused(RefusedId::Keyless {
        address: "192.168.1.41".into(),
    });
    focus(&mut t, keyless.clone());
    let at = page(&t).focus_index();
    answer(&mut t, refused_moved());
    assert_eq!(page(&t).focused(), Some(keyless));
    assert_eq!(page(&t).focus_index(), at);
    assert!(!page(&t).focus.landed());
    t.key("Enter");
    assert_ne!(page(&t).notice.as_deref(), Some(LINE_WENT));
    assert!(page(&t).error.is_some(), "no key to authorize");
}
