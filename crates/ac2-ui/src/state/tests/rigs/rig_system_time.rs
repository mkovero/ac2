//! A rig's system time not corrected, beyond the Connection page: the top bar's note, the
//! rigs drop-down's row, the rig's heading in the list and the strip of its panes beside
//! the rig shown. Not stated is said in hovers alone.

use super::*;
use ac2_proto::model::SystemClock;

const BAD: SystemClock = SystemClock::Unsynced {
    maxerror_us: 16_000_000,
};
const GOOD: SystemClock = SystemClock::Synced { maxerror_us: 504 };

fn pupu_time(t: &mut T, system: SystemClock) {
    let mut s = pupu(t).daemon().cloned().expect("pupu's state");
    s.clocks.system = system;
    to(t, PUPU, mirror(s));
}

fn note(t: &T) -> Option<(String, String)> {
    t.st.system_time_note()
        .map(|n| (n.text, n.hover.unwrap_or_default()))
}

/// The heading of rig `id` in the list: its widest second line and its tooltip.
fn heading(t: &T, id: RigId) -> (String, String) {
    t.st.list_rows()
        .into_iter()
        .find(|(rig, r)| *rig == id && matches!(r.key, ac2_scene::meas_list::TreeKey::RigName(_)))
        .map(|(_, r)| (r.details[0].clone(), r.describe))
        .expect("a heading")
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
    assert!(hover.ends_with("'s system clock unsynchronised"), "{hover}");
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
    assert_eq!(
        note(&t),
        Some((
            "system time not corrected".to_owned(),
            "pupu's system clock unsynchronised".to_owned()
        ))
    );
    assert_eq!(t.st.rig_row_text(PUPU), "pupu · system time not corrected");
    assert_eq!(
        t.st.rig_row_hover(PUPU).as_deref(),
        Some("pupu's system clock unsynchronised")
    );
    assert!(!t.st.rig_row_text(RIG).contains("not corrected"));
    assert_eq!(t.st.rig_row_hover(RIG), None);
    let (line, tip) = heading(&t, PUPU);
    // The clocks between the two cannot be told by pupu's: its tag says so before.
    assert_eq!(line, "48 kHz UNKNOWN · SYSTEM TIME NOT CORRECTED");
    assert!(
        tip.ends_with("\npupu's system clock unsynchronised"),
        "{tip}"
    );
    assert!(!heading(&t, RIG).0.contains("NOT CORRECTED"));

    // A pane of pupu's beside the rig shown says it on its strip, never on the title the
    // stage view's caption is made of.
    drop_pupu(&mut t, p);
    assert!(
        t.st.pane_heading(p)
            .ends_with("Pupu sub · system time not corrected"),
        "{}",
        t.st.pane_heading(p)
    );
    assert!(!t.st.pane_title(p).contains("not corrected"));

    pupu_time(&mut t, GOOD);
    assert_eq!(note(&t), None);
    assert_eq!(t.st.rig_row_text(PUPU), "pupu");
    assert!(!heading(&t, PUPU).0.contains("NOT CORRECTED"));
    assert!(!t.st.pane_heading(p).contains("not corrected"));
}

/// A rig whose OS states nothing: its row and heading hovers say so, nothing else does.
#[test]
fn not_stated_is_said_in_hovers_only() {
    let (mut t, p) = two_lists();
    t.remirror(|s| s.clocks.system = GOOD);
    pupu_time(&mut t, SystemClock::NotStated);
    drop_pupu(&mut t, p);
    assert_eq!(note(&t), None);
    assert_eq!(t.st.rig_row_text(PUPU), "pupu");
    assert_eq!(
        t.st.rig_row_hover(PUPU).as_deref(),
        Some("pupu's system time is not stated")
    );
    let (line, tip) = heading(&t, PUPU);
    assert!(!line.contains("NOT"), "{line}");
    assert!(tip.ends_with("\npupu's system time is not stated"), "{tip}");
    assert!(!t.st.pane_heading(p).contains("not stated"));
}

/// A rig whose link is down has only a stale mirror: its time is not read, so nothing is
/// said of it.
#[test]
fn a_rig_down_is_not_read() {
    let (mut t, _) = two_lists();
    t.remirror(|s| s.clocks.system = GOOD);
    pupu_time(&mut t, BAD);
    assert!(note(&t).is_some());
    to(
        &mut t,
        PUPU,
        ConnEvent::Failed {
            target: "pupu".into(),
            error: "refused".into(),
            down: ac2_scene::chrome::RigDown::Unreachable,
            retry_in: std::time::Duration::from_secs(2),
        },
    );
    assert_eq!(note(&t), None);
    assert_eq!(t.st.rig_row_text(PUPU), "pupu · unreachable · retrying");
}
