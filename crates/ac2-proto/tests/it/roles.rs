//! Who may send what: the viewer set exactly, the rig set exactly, an operator everything
//! else.

use std::collections::BTreeSet;

use ac2_proto::model::{ClientRole, SessionRef};
use ac2_proto::units::{RequestId, RigId, TransferId};
use ac2_proto::{Command, Request, encode_request, op_allowed, peek_id, peek_op};

/// What a viewer may send, by wire name: reads that do not act on the rig, and `gen.stop`.
const VIEWER: [&str; 24] = [
    "hello",
    "state.snapshot",
    "state.since",
    "grid.get",
    "stream.status",
    "trace.list",
    "trace.get",
    "trace.export",
    "dynamics.table",
    "dynamics.envelope",
    "align.overlap",
    "cal.list",
    "spl.log_get",
    "spl.history_get",
    "spl.band_history_get",
    "spl.band_log_get",
    "file.list",
    "rec.list",
    "plan.list",
    "server.info",
    "gen.stop",
    "file.download_begin",
    "file.download_chunk",
    "file.download_end",
];

/// Judged by its name alone, a command is refused only when no request naming it is allowed.
#[test]
fn a_name_is_refused_only_when_every_request_of_it_is() {
    let rig = ClientRole::Rig { rig_id: RigId(1) };
    for c in ac2_proto::samples::commands() {
        let n = c.name();
        assert!(op_allowed(n, &ClientRole::Operator), "operator: {n}");
        let viewer = op_allowed(n, &ClientRole::Viewer);
        assert_eq!(viewer, VIEWER.contains(&n), "viewer: {n}");
        assert_eq!(op_allowed(n, &rig), c.allowed(&rig), "rig: {n}");
    }
    assert!(!op_allowed("no.such", &ClientRole::Viewer));
}

/// The name and the id of every request read without its arguments, the id from its head.
#[test]
fn a_request_tells_its_name_and_id_undecoded() {
    for (i, c) in ac2_proto::samples::commands().into_iter().enumerate() {
        let id = RequestId(u64::MAX - i as u64);
        let name = c.name();
        let b = encode_request(&Request::new(id, c)).expect("encodes");
        assert_eq!(peek_op(&b), Some(name));
        assert_eq!(peek_id(&b), Some(id), "{name}");
        assert_eq!(
            peek_id(&b[..32.min(b.len())]),
            Some(id),
            "{name}, cut short"
        );
    }
    for bad in [&b""[..], b"\x93\x01\x02\x03", b"\x81\xa1v\x01", b"\xff\xff"] {
        assert_eq!(peek_id(bad), None);
        assert_eq!(peek_op(bad), None);
    }
}

#[test]
fn every_role_sends_exactly_its_set() {
    let rig = ClientRole::Rig { rig_id: RigId(1) };
    let all = ac2_proto::samples::commands();
    let names: BTreeSet<&str> = all.iter().map(Command::name).collect();
    for want in VIEWER {
        assert!(names.contains(want), "no sample of {want}");
    }
    for c in &all {
        let n = c.name();
        // The samples' download end names a file, so it is an operator's.
        let viewer = VIEWER.contains(&n) && n != "file.download_end";
        assert_eq!(c.allowed(&ClientRole::Viewer), viewer, "viewer: {n}");
        assert_eq!(
            c.allowed(&ClientRole::Operator),
            n != "source.state",
            "operator: {n}"
        );
        assert_eq!(
            c.allowed(&rig),
            matches!(n, "hello" | "source.state"),
            "rig: {n}"
        );
    }
}

#[test]
fn a_viewer_downloads_the_working_state_without_marking_it_saved() {
    let v = ClientRole::Viewer;
    assert!(Command::FileDownloadBegin { session: None }.allowed(&v));
    let named = Command::FileDownloadBegin {
        session: Some(SessionRef::Name {
            name: "friday".into(),
        }),
    };
    assert!(!named.allowed(&v));
    assert!(named.allowed(&ClientRole::Operator));
    let end = |saved_as: Option<String>| Command::FileDownloadEnd {
        transfer: TransferId(1),
        saved_as,
    };
    assert!(end(None).allowed(&v));
    assert!(!end(Some("friday.ac2session".into())).allowed(&v));
}
