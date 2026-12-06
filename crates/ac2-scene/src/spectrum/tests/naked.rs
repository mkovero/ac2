//! Traces only (T): the curves alone, and on the stage filling the pane.

use super::*;
use crate::naked_tests::{fault_and_notice, words};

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
            assert!(s.banners.is_empty(), "{:?}", s.banners);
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

/// An RTA with tracked peaks under the cursor and its mark, and a stored curve drawn for
/// compare, with every banner up ([`crate::naked_tests::cases`]).
pub(crate) fn naked_case(stage: bool) -> crate::primitives::Scene {
    use crate::spectrum::peaks::{PeakInput, PeakTracker, find_peaks};
    let g = third_octaves();
    let (f, e) = (g.centres(), g.edges());
    let level: Vec<f32> = (0..f.len())
        .map(|i| -50.0 + 12.0 * (i as f32 / 3.0).sin())
        .collect();
    let mut tracker = PeakTracker::default();
    tracker.update(&find_peaks(&PeakInput {
        freqs: &f,
        level: &level,
        validity: None,
        unresolved: None,
        narrow: false,
    }));
    let peaks = tracker.peaks().to_vec();
    let mut live = rta_trace(&f, &e, &level, LevelScale::DbSpl);
    live.tracked = Some(crate::spectrum::peaks::Tracked {
        max: &peaks,
        min: &[],
    });
    live.selected = true;
    let mut stored = rta_trace(&f, &e, &level, LevelScale::DbSpl);
    stored.key = TraceKey::Stored(ac2_proto::units::TraceId(3));
    stored.name = "RTA S1".into();
    stored.compared = true;
    stored.color = Color::rgb(0.2, 0.8, 0.4);
    let view = ViewState {
        spectrum: SpectrumView {
            level: Range::new(-90.0, 0.0),
            follow_shade: 1.0,
            ..SpectrumView::default()
        },
        cursor_hz: Some(1000.0),
        cursor_mark_hz: Some(200.0),
        chrome: PlotChrome::Bare,
        stage,
        ..ViewState::default()
    };
    let s = spectrum_scene(
        &[live, stored],
        &crate::naked_tests::everything_on(),
        &view,
        &Theme::dark(),
        SIZE,
    );
    s.scene
}
