//! The curve keys on the sweep pane: the run it shows takes an offset as a transfer curve
//! does, with no trace selected as with one.

use super::fixtures::*;
use super::sweep::sweep_once;
use super::*;

/// A run on the sweep pane, its data in, nothing selected.
fn shown_run() -> T {
    let mut t = T::new();
    sweep_once(&mut t);
    let (d, g) = sweep_data(7);
    t.conn(ConnEvent::Trace(d, g));
    t.st.rig.selected_trace = None;
    assert_eq!(t.focus_kind(), PaneKind::Distortion);
    t
}

#[test]
fn the_offset_keys_shift_the_run_the_sweep_pane_shows() {
    let mut t = shown_run();
    let (id, edit, what) = trace_update(&t.key("Alt+Shift+Up"));
    assert_eq!((id, edit.offset), (TraceId(7), Db(3.0)));
    assert!(what.ends_with(": offset +3.0 dB"), "{what}");
    // J types it, on the same run.
    t.type_key("J", "j");
    assert!(matches!(
        &t.st.overlay,
        Overlay::Prompt(p) if p.kind == PromptKind::TraceOffset(TraceId(7))
    ));
    t.key("Esc");
}

/// K / Shift+K and the presets smooth the run the sweep pane shows (its response and
/// orders, served smoothed by the daemon), and the pane's title says it, as on a transfer
/// pane.
#[test]
fn the_smoothing_keys_smooth_the_run_the_sweep_pane_shows() {
    let mut t = shown_run();
    let pane = t.st.layout.focus;
    let caption = t.st.smoothing_caption(pane).expect("a caption");
    assert!(caption.ends_with(": smoothing off"), "{caption}");
    let (id, edit, what) = trace_update(&t.key("K"));
    assert_eq!(id, TraceId(7));
    assert_eq!(
        edit.smoothing.map(|s| s.fraction),
        Some(SmoothingFraction::FortyEighth)
    );
    assert!(what.ends_with(": smoothing 1/48 oct"), "{what}");
    let keys = t.keys.clone();
    let out = t.st.apply(Msg::Command(CommandId::Smooth6), &keys);
    let (_, edit, _) = trace_update(&out);
    assert_eq!(
        edit.smoothing.map(|s| s.fraction),
        Some(SmoothingFraction::Sixth)
    );
}
