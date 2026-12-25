//! Traces only (T): the curves alone, and on the stage filling the pane.

use super::*;
use crate::naked_tests::{fault_and_notice, words};
use crate::view::PlotChrome;

fn at(c: &Cols, chrome: PlotChrome, stage: bool) -> TfScene {
    let view = ViewState {
        cursor_hz: Some(1000.0),
        chrome,
        stage,
        ..ViewState::default()
    };
    let t = trace(c, TraceKey::Live(MeasId(1)), 0.002);
    transfer_scene(
        &[t],
        &DisplayCache::default(),
        &fault_and_notice(),
        &view,
        &Theme::dark(),
        SIZE,
    )
}

#[test]
fn traces_only_draws_the_curves_alone() {
    let c = cols(100);
    let full = at(&c, PlotChrome::Full, false);
    assert!(full.legend_box.is_some() && !full.legend_hits.is_empty());
    let label = |s: &TfScene, w: &str| words(&s.scene, &s.banners).contains(&w);
    assert!(label(&full, "Loop return → Room mic"));
    for stage in [false, true] {
        let s = at(&c, PlotChrome::Bare, stage);
        assert!(s.legend_box.is_none() && s.legend_hits.is_empty());
        assert!(s.plates().is_empty(), "stage {stage}");
        let drawn = words(&s.scene, &s.banners);
        assert!(drawn.is_empty(), "stage {stage}: {drawn:?}");
        let (top, bottom) = (&s.panes[0].plot, &s.panes[s.panes.len() - 1].plot);
        if stage {
            assert!(s.banners.is_empty(), "{:?}", s.banners);
            assert_eq!((top.x, top.right()), (0.0, SIZE.width));
            assert_eq!(bottom.bottom(), SIZE.height);
        } else {
            assert_eq!(s.banners.len(), 2);
            let plots = |s: &TfScene| s.panes.iter().map(|p| p.plot).collect::<Vec<_>>();
            assert_eq!(plots(&s), plots(&full));
        }
    }
    // The legend was never hidden: past traces only it is back.
    let back = at(&c, PlotChrome::Bare.next(), true);
    assert_eq!(back.legend_hits, full.legend_hits);
}

/// A live average with its range across positions and tracked peaks and dips under the
/// cursor and its mark, a stored curve drawn for compare, coherence overlaid or in its own
/// view, with every banner up ([`crate::naked_tests::cases`]).
pub(crate) fn naked_case(stage: bool, placement: CoherencePlacement) -> crate::primitives::Scene {
    let mut c = cols(100);
    for (i, m) in c.mag.iter_mut().enumerate() {
        *m = 6.0 * (i as f32 / 7.0).sin();
    }
    let view = ViewState {
        cursor_hz: Some(1000.0),
        cursor_mark_hz: Some(500.0),
        chrome: PlotChrome::Bare,
        stage,
        tf: TfView {
            show_coherence: true,
            coherence_placement: placement,
            ..TfView::default()
        },
        ..ViewState::default()
    };
    let band = ac2_proto::model::RangeBand {
        lo: vec![-2.0; 100],
        hi: vec![3.0; 100],
        coh: vec![0.9; 100],
    };
    let mut live = trace(&c, TraceKey::Live(MeasId(1)), 0.002);
    live = crate::served_tests::tracking(live);
    live.selected = true;
    live.range = Some(crate::range_band::Source {
        spread: ac2_proto::model::RangeSpread::of(4),
        band: Some(&band),
    });
    let mut stored = trace(&c, TraceKey::Stored(TraceId(4)), 0.002);
    stored.compared = true;
    stored.color = Theme::dark().trace_color(1);
    let s = transfer_scene(
        &[live, stored],
        &DisplayCache::default(),
        &crate::naked_tests::everything_on(),
        &view,
        &Theme::dark(),
        SIZE,
    );
    s.scene
}
