//! T on the SPL pane: its Leq views' words at each step.

use super::*;

/// T on the SPL pane steps that pane's chrome as on a graph: past full its Leq views drop
/// the state words and limit texts and keep the values; the toast says so in the SPL
/// pane's words, no other pane changes and the step is kept for the next start.
#[test]
fn t_on_the_spl_pane_takes_the_limit_text() {
    use ac2_scene::view::PlotChrome;
    let mut t = T::new();
    let mut s = with_spl();
    for m in &mut s.measurements {
        if let MeasKind::Spl { config } = &mut m.config.kind {
            for w in &mut config.leq.windows {
                w.limit = Some(ac2_proto::units::DbSpl(100.0));
            }
        }
    }
    t.conn(mirror(s));
    use ac2_proto::frame::LeqFlags as F;
    t.conn(leq_data(
        1,
        100,
        120.0,
        F::LIMIT.with(F::JUDGED).with(F::OVER),
    ));
    t.st.prefs_dirty = false;
    t.key("Alt+4");
    let spl = t.st.layout.focus;
    assert_eq!(t.focus_kind(), PaneKind::Spl);
    // Every text drawn, and those of them on the caption's row.
    let drawn = |t: &T| -> (Vec<String>, Vec<String>) {
        let now = crate::scenes::Now {
            instant: std::time::Instant::now(),
            wall: ac2_proto::units::WallNs(0),
        };
        let size = ac2_scene::primitives::Viewport::new(1200.0, 700.0);
        let s = crate::scenes::leq(&t.st, spl, &ac2_scene::theme::Theme::dark(), size, now)
            .expect("the Leq view");
        let labels = || s.scene.layers.iter().flat_map(|l| &l.labels);
        let on = |l: &&ac2_scene::primitives::Label| {
            l.pos[1] >= s.caption.y && l.pos[1] < s.caption.bottom()
        };
        (
            labels().map(|l| l.text.clone()).collect(),
            labels().filter(on).map(|l| l.text.clone()).collect(),
        )
    };
    let texts = |t: &T| drawn(t).0;
    let said = |all: &[String]| {
        all.iter().any(|t| {
            matches!(t.as_str(), "OK" | "NEAR" | "OVER")
                || t.contains("stay ≤")
                || t.starts_with("limit ")
        })
    };
    let (full, full_caption) = drawn(&t);
    assert!(said(&full), "{full:?}");
    assert!(!full_caption.is_empty(), "{full:?}");
    let others = |t: &T| -> Vec<PlotChrome> {
        [PaneKind::Transfer, PaneKind::Spectrum]
            .into_iter()
            .map(|k| t.st.pane_modes(t.pane(k)).chrome)
            .collect()
    };
    let before = others(&t);
    for (want, toast) in [
        (PlotChrome::NoGrid, "SPL: no grid or limit text"),
        (PlotChrome::Bare, "SPL: values only"),
    ] {
        t.key("T");
        assert_eq!(t.st.pane_modes(spl).chrome, want);
        assert_eq!(t.last_toast(), toast);
        let (all, caption) = drawn(&t);
        assert!(!said(&all), "{want:?}: {all:?}");
        // Every other text of the windows (values, names) stays; the scale's numbers,
        // whole tens, go with the labels, and the caption's row is empty at traces only.
        let bare = want == PlotChrome::Bare;
        if bare {
            assert_eq!(caption, Vec::<String>::new());
        }
        let scale = |v: &str| bare && v.parse::<i64>().is_ok_and(|v| v % 10 == 0);
        let captioned = |v: &String| bare && full_caption.contains(v);
        for v in full
            .iter()
            .filter(|v| !said(std::slice::from_ref(*v)) && !scale(v) && !captioned(v))
        {
            assert!(all.contains(v), "{want:?}: {v} kept in {all:?}");
        }
    }
    t.key("T");
    assert_eq!(t.st.pane_modes(spl).chrome, PlotChrome::Full);
    assert_eq!(t.last_toast(), "SPL: grid, scale and limit text");
    assert_eq!(texts(&t), full);
    assert_eq!(others(&t), before);
    // Kept per pane for the next start.
    t.key("T");
    assert!(t.st.prefs_dirty);
    let mut v = T::fresh();
    v.st.set_prefs(t.st.prefs.clone());
    assert_eq!(v.st.pane_modes(spl).chrome, PlotChrome::NoGrid);
}
