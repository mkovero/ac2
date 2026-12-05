//! Traces only (T): the curves alone, and on the stage filling the pane.

use super::*;
use crate::naked_tests::{fault_and_notice, only_the_fault, words};

fn at(chrome: PlotChrome, stage: bool) -> SpectrumScene {
    let g = third_octaves();
    let (f, e) = (g.centres(), g.edges());
    let level: Vec<f32> = vec![-40.0; f.len()];
    let t = rta_trace(&f, &e, &level, LevelScale::DbSpl);
    let view = ViewState {
        spectrum: SpectrumView {
            level: Range::new(-60.0, 0.0),
            ..SpectrumView::default()
        },
        cursor_hz: Some(1000.0),
        chrome,
        stage,
        ..ViewState::default()
    };
    spectrum_scene(&[t], &fault_and_notice(), &view, &Theme::dark(), SIZE)
}

#[test]
fn traces_only_draws_the_curves_alone() {
    let full = at(PlotChrome::Full, false);
    assert_eq!(full.legend_shown, ["RTA"]);
    assert!(!full.caption.is_empty());
    assert!(!full.plates().is_empty());
    for stage in [false, true] {
        let s = at(PlotChrome::Bare, stage);
        assert!(s.legend_shown.is_empty() && s.legend_hits.is_empty());
        assert_eq!(s.caption, "");
        assert!(s.plates().is_empty(), "stage {stage}");
        let drawn = words(&s.scene, &s.banners);
        assert!(drawn.is_empty(), "stage {stage}: {drawn:?}");
        if stage {
            only_the_fault(&s.banners);
            assert_eq!((s.plot.x, s.plot.right()), (0.0, SIZE.width));
            assert_eq!(s.plot.bottom(), SIZE.height);
        } else {
            assert_eq!(s.banners.len(), 2);
            assert_eq!(s.plot, full.plot);
        }
    }
    // The legend was never hidden: past traces only it is back.
    let back = at(PlotChrome::Bare.next(), true);
    assert_eq!(back.legend_shown, full.legend_shown);
    assert_eq!(back.plot, full.plot);
}
