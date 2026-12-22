//! A rig's system time not corrected, beyond the Connection page: the top bar's note, the
//! rigs drop-down's row, the rig's heading in the list and the strip of its panes beside
//! the rig shown. Not stated is said in hovers alone.

use super::*;
use ac2_proto::model::SystemClock;
use std::time::{Duration, Instant};

const BAD: SystemClock = SystemClock::Unsynced {
    maxerror_us: 16_000_000,
};
const GOOD: SystemClock = SystemClock::Synced { maxerror_us: 504 };

fn pupu_time(t: &mut T, system: SystemClock) {
    let mut s = pupu(t).daemon().cloned().expect("pupu's state");
    s.clocks.system = system;
    to(t, PUPU, mirror(s));
}

fn now() -> Instant {
    Instant::now()
}

fn note(t: &T) -> Option<(String, String)> {
    t.st.system_time_note(now())
        .map(|n| (n.text, n.hover.unwrap_or_default()))
}

/// The heading of rig `id` in the list as of `at`: its widest second line and its tooltip.
fn heading_at(t: &mut T, id: RigId, at: Instant) -> (String, String) {
    t.st.list_rows(at)
        .into_iter()
        .find(|(rig, r)| *rig == id && matches!(r.key, ac2_scene::meas_list::TreeKey::RigName(_)))
        .map(|(_, r)| (r.details[0].clone(), r.describe))
        .expect("a heading")
}

fn heading(t: &mut T, id: RigId) -> (String, String) {
    heading_at(t, id, now())
}

/// One rig: the note is there only while its time reads not corrected, and goes when it
/// is corrected; not stated is no alarm.
#[test]
fn the_top_bars_note_follows_the_rig_shown() {
    let mut t = T::new();
    t.remirror(|s| s.clocks.system = SystemClock::NotStated);
    assert_eq!(note(&t), None);
    t.remirror(|s| s.clocks.system = GOOD);
    assert_eq!(note(&t), None);
    t.remirror(|s| s.clocks.system = BAD);
    let (text, hover) = note(&t).expect("a note");
    assert_eq!(text, "system time not corrected");
    assert!(hover.ends_with("'s system time unsynchronised"), "{hover}");
    t.remirror(|s| s.clocks.system = GOOD);
    assert_eq!(note(&t), None, "corrected: the note goes");
}

/// Two rigs, pupu's time not corrected: the note names pupu in its hover, pupu's row and
/// heading say it and the rig shown's do not; corrected, every one of them is gone.
#[test]
fn two_rigs_one_not_corrected() {
    let (mut t, p) = two_lists();
    t.remirror(|s| s.clocks.system = GOOD);
    pupu_time(&mut t, BAD);
    let why = "pupu's system time unsynchronised";
    assert_eq!(
        note(&t),
        Some(("system time not corrected".to_owned(), why.to_owned()))
    );
    assert_eq!(
        t.st.rig_row_text(PUPU, now()),
        "pupu · system time not corrected"
    );
    assert_eq!(t.st.rig_row_hover(PUPU, now()).as_deref(), Some(why));
    assert!(!t.st.rig_row_text(RIG, now()).contains("not corrected"));
    assert_eq!(t.st.rig_row_hover(RIG, now()), None);
    let (line, tip) = heading(&mut t, PUPU);
    // The clocks between the two cannot be told by pupu's: its tag says so before.
    assert_eq!(line, "48 kHz UNKNOWN · SYSTEM TIME NOT CORRECTED");
    assert!(tip.ends_with(&format!("\n{why}")), "{tip}");
    assert!(!heading(&mut t, RIG).0.contains("NOT CORRECTED"));

    // A pane of pupu's beside the rig shown says it on its strip; the stage view's caption
    // of the same pane does not.
    drop_pupu(&mut t, p);
    let strip = t.st.pane_heading(p, now());
    assert!(
        strip.ends_with("Pupu sub · system time not corrected"),
        "{strip}"
    );
    let stage = t.st.stage_caption(p).expect("a caption");
    assert!(stage.starts_with("pupu · "), "{stage}");
    assert!(!stage.contains("not corrected"), "{stage}");

    pupu_time(&mut t, GOOD);
    assert_eq!(note(&t), None);
    assert_eq!(t.st.rig_row_text(PUPU, now()), "pupu");
    assert!(!heading(&mut t, PUPU).0.contains("NOT CORRECTED"));
    assert!(!t.st.pane_heading(p, now()).contains("not corrected"));
}

/// A rig whose OS states nothing: its row and heading hovers say so, nothing else does.
#[test]
fn not_stated_is_said_in_hovers_only() {
    let (mut t, p) = two_lists();
    t.remirror(|s| s.clocks.system = GOOD);
    pupu_time(&mut t, SystemClock::NotStated);
    drop_pupu(&mut t, p);
    let why = "pupu's system time not stated by its OS";
    assert_eq!(note(&t), None);
    assert_eq!(t.st.rig_row_text(PUPU, now()), "pupu");
    assert_eq!(t.st.rig_row_hover(PUPU, now()).as_deref(), Some(why));
    let (line, tip) = heading(&mut t, PUPU);
    assert!(!line.contains("NOT"), "{line}");
    assert!(tip.ends_with(&format!("\n{why}")), "{tip}");
    assert!(!t.st.pane_heading(p, now()).contains("not stated"));
}

/// The rig shown down (its session not read, so the bar has none) and a rig in the
/// background not corrected: the note is still there, the background rig's.
#[test]
fn the_note_needs_no_shown_rig() {
    let mut t = two_mirrored();
    t.remirror(|s| s.clocks.system = GOOD);
    pupu_time(&mut t, BAD);
    t.conn(ConnEvent::Failed {
        target: "test".into(),
        error: "refused".into(),
        down: ac2_scene::chrome::RigDown::Unreachable,
        retry_in: Duration::from_secs(2),
    });
    assert!(matches!(t.st.rig.conn, ConnState::Failed { .. }));
    assert_eq!(
        note(&t),
        Some((
            "system time not corrected".to_owned(),
            "pupu's system time unsynchronised".to_owned()
        ))
    );
}

/// A rig whose link is down, or whose daemon stopped answering with the socket up, has
/// only a stale mirror: its time is not read, so nothing is said of it.
#[test]
fn a_rig_not_answering_is_not_read() {
    let (mut t, _) = two_lists();
    t.remirror(|s| s.clocks.system = GOOD);
    pupu_time(&mut t, BAD);
    assert!(note(&t).is_some());
    // No keepalive for a minute: the link still reads connected.
    let later = now() + Duration::from_secs(60);
    assert!(matches!(pupu(&t).conn, ConnState::Connected { .. }));
    assert_eq!(t.st.system_time_note(later), None);
    assert_eq!(t.st.rig_row_text(PUPU, later), "pupu");
    assert_eq!(t.st.rig_row_hover(PUPU, later), None);
    let (line, tip) = heading_at(&mut t, PUPU, later);
    assert!(!line.contains("NOT CORRECTED"), "{line}");
    assert!(!tip.ends_with("(unsynchronised)"), "{tip}");
    to(
        &mut t,
        PUPU,
        ConnEvent::Failed {
            target: "pupu".into(),
            error: "refused".into(),
            down: ac2_scene::chrome::RigDown::Unreachable,
            retry_in: Duration::from_secs(2),
        },
    );
    assert_eq!(note(&t), None);
    assert_eq!(
        t.st.rig_row_text(PUPU, now()),
        "pupu · unreachable · retrying"
    );
}

/// A rig held twice for a moment (the same daemon reached at a second address, before the
/// duplicate is closed) is named once in the note's hover.
#[test]
fn a_rig_held_twice_is_named_once() {
    let mut t = two_mirrored();
    t.remirror(|s| s.clocks.system = GOOD);
    pupu_time(&mut t, BAD);
    let (conn, mirror) = (pupu(&t).conn.clone(), pupu(&t).mirror.clone());
    for duplicate in [None, Some(PUPU)] {
        let slot = t.st.add_rig("pupu-again".into(), None, None);
        let r = t.st.rig_in_slot_mut(slot).expect("added");
        r.id = PUPU;
        r.name = "pupu".into();
        r.conn = conn.clone();
        r.mirror = mirror.clone();
        r.duplicate = duplicate;
    }
    assert_eq!(
        note(&t).map(|n| n.1),
        Some("pupu's system time unsynchronised".to_owned())
    );
    // The first copy's link drops: the copies still answering are the rig's reading.
    to(
        &mut t,
        PUPU,
        ConnEvent::Failed {
            target: "pupu".into(),
            error: "refused".into(),
            down: ac2_scene::chrome::RigDown::Unreachable,
            retry_in: Duration::from_secs(2),
        },
    );
    assert_eq!(
        note(&t).map(|n| n.1),
        Some("pupu's system time unsynchronised".to_owned())
    );
}
