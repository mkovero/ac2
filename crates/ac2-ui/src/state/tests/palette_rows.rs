//! The palette finds the tree's measurements and traces by name, and Enter on one does what
//! a click on its row does.

use super::*;
use crate::palette::{Item, Pick};
use ac2_scene::meas_list::TreeKey;

/// Spec L (2) and Spec R (9), two spectra, and a stored trace `t5` under Imported.
fn spec_lr() -> T {
    let mut s = daemon_state();
    s.measurements = vec![meas(2, "Spec L", spectrum()), meas(9, "Spec R", spectrum())];
    s.traces = vec![stored(5, None, 0)];
    let mut t = T::new();
    t.conn(mirror(s));
    t
}

/// The palette's lines for `query`, as drawn.
fn lines(t: &mut T, query: &str) -> Vec<String> {
    t.key("Ctrl+K");
    t.text(query);
    let rows = t.st.palette_rows();
    match &t.st.overlay {
        Overlay::Palette(p) => p
            .items(&t.keys, t.st.scope(), &rows)
            .iter()
            .map(Item::title)
            .collect(),
        o => panic!("{o:?}"),
    }
}

#[test]
fn the_palette_lists_measurements_and_traces_by_name() {
    let mut t = spec_lr();
    let got = lines(&mut t, "Spec L live");
    assert_eq!(got[0], "Measurement · Spec L (live)", "{got:?}");
    assert!(!got.iter().any(|l| l.contains("Spec R")), "{got:?}");
    t.key("Escape");
    let got = lines(&mut t, "spec r");
    assert_eq!(
        got[..2],
        ["Measurement · Spec R", "Measurement · Spec R (live)"]
    );
    t.key("Escape");
    let got = lines(&mut t, "t5");
    assert!(got.contains(&"Trace · t5".to_owned()), "{got:?}");
    // Nothing typed: the commands alone, as before.
    t.key("Escape");
    assert!(lines(&mut t, "").iter().all(|l| !l.contains(" · ")));
}

/// Enter on a found row selects it as a click on its row does: the live row selects its
/// measurement's live curve; the palette closes.
#[test]
fn enter_on_a_found_row_is_a_click_on_it() {
    let mut t = spec_lr();
    lines(&mut t, "Spec R live");
    let rows = t.st.palette_rows();
    let Overlay::Palette(p) = &t.st.overlay else {
        panic!("{:?}", t.st.overlay);
    };
    assert_eq!(
        p.picked(&t.keys, t.st.scope(), &rows),
        Some(Pick::Row {
            rig: RIG,
            key: TreeKey::Live(MeasId(9))
        })
    );
    t.key("Enter");
    assert_eq!(t.st.overlay, Overlay::None);
    assert_eq!(t.st.rig.selected, Some(MeasId(9)));
    assert!(t.st.live_row_selected());
    // The same as the click: the state after Enter is the state after the row's message.
    let mut c = spec_lr();
    let m =
        c.st.row_click(RIG, TreeKey::Live(MeasId(9)))
            .expect("a button");
    c.st.apply(m, &c.keys);
    assert_eq!(c.st.rig.selected, t.st.rig.selected);
    assert_eq!(c.st.layout, t.st.layout);
}

/// A highlight past the last line (the lines got fewer as the query grew) is drawn on the
/// last line, and Enter runs that one.
#[test]
fn enter_runs_the_line_drawn_highlighted() {
    let mut t = spec_lr();
    lines(&mut t, "t5");
    let rows = t.st.palette_rows();
    let scope = t.st.scope();
    let Overlay::Palette(p) = &mut t.st.overlay else {
        panic!("{:?}", t.st.overlay);
    };
    let items = p.items(&t.keys, scope, &rows);
    p.selected = items.len() + 3;
    assert_eq!(
        p.picked(&t.keys, scope, &rows),
        items.last().map(Item::pick)
    );
}
