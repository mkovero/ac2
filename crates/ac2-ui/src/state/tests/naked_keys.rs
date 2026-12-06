//! A pane drawn naked (the stage view at traces only) is its measured data alone: a key
//! that changes only what it does not draw (cursor, marks, legend) does nothing there.

use super::*;
use crate::keys::naked::acts_on_naked;
use ac2_scene::view::PlotChrome;

/// What the keys at stake change: the view (cursor, marks) and the panes (legend, peaks).
fn snapshot(t: &T) -> String {
    format!("{:?}\n{:?}", t.st.view, t.st.layout)
}

/// Every pane kind, maximised and full screen, stepped to traces only.
fn naked(kind: PaneKind) -> T {
    let mut t = T::new();
    t.put(kind);
    t.key("W");
    t.key("F11");
    while t.st.pane_modes(t.st.layout.focus).chrome != PlotChrome::Bare {
        t.key("T");
    }
    assert!(t.st.naked_stage(), "{kind:?}");
    t
}

/// Every pane kind's keys and the global ones: each that [`acts_on_naked`] (one match over
/// every command) says is not seen there leaves the state as it was, with no request or
/// toast.
#[test]
fn keys_a_naked_pane_does_not_draw_do_nothing_there() {
    let kinds = [
        PaneKind::Transfer,
        PaneKind::Spectrum,
        PaneKind::Spl,
        PaneKind::Distortion,
        PaneKind::Programme,
        PaneKind::Walk,
        PaneKind::Dynamics,
    ];
    for kind in kinds {
        let mut t = naked(kind);
        let scope = t.st.scope();
        let keys = t.keys.clone();
        for &c in CommandId::ALL
            .iter()
            .filter(|c| !acts_on_naked(**c))
            .filter(|c| {
                c.scopes()
                    .iter()
                    .any(|s| *s == scope || *s == Scope::Global)
            })
        {
            let before = snapshot(&t);
            let toasts = t.st.toasts.list.len();
            let r = t.st.apply(Msg::Command(c), &keys);
            assert!(r.is_empty(), "{kind:?} {c:?}: {r:?}");
            assert_eq!(snapshot(&t), before, "{kind:?} {c:?}");
            assert_eq!(t.st.toasts.list.len(), toasts, "{kind:?} {c:?}");
        }
        // T is seen: it steps the pane back to its full chrome, out of the naked view.
        t.key("T");
        assert!(!t.st.naked_stage(), "{kind:?}");
    }
    // Off the naked view the same keys work: the cursor comes and goes in a window.
    let mut t = T::new();
    t.put(PaneKind::Transfer);
    let before = t.st.view.cursor_hz;
    t.st.apply(Msg::Command(CommandId::ToggleCursor), &t.keys.clone());
    assert_ne!(t.st.view.cursor_hz, before);
}

/// A notice raised on the naked stage pops no toast there or after it: it is in the log.
#[test]
fn a_notice_on_the_naked_stage_is_logged_not_toasted() {
    let mut t = naked(PaneKind::Transfer);
    let toasts = t.st.toasts.list.len();
    let notices = t.st.notices.len();
    t.st.toast("seen nowhere");
    assert_eq!(t.st.toasts.list.len(), toasts);
    assert_eq!(t.st.notices.len(), notices + 1);
    t.key("T");
    assert!(!t.st.naked_stage());
    assert!(t.st.toasts.list.iter().all(|x| x.text != "seen nowhere"));
}
