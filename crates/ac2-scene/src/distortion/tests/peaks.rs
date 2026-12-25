//! P on the sweep's response: its peaks and dips marked and listed as the transfer view's.

use super::*;
use crate::spectrum::peaks::TRACKED;

/// −6 dB with a 12 dB peak at 1 kHz and a 12 dB notch at 200 Hz.
fn bumpy() -> TraceData {
    let mut d = data();
    let f = grid().centres();
    let at = |hz| nearest_column(&f, hz).unwrap();
    d.mag_db[at(200.0)] = -18.0;
    d.mag_db[at(1000.0)] = 6.0;
    served(d)
}

/// `d` as the daemon serves it to a pane whose P is on.
pub(super) fn served(mut d: TraceData) -> TraceData {
    let v: Vec<f64> = d.mag_db.iter().map(|m| f64::from(*m)).collect();
    let found = ac2_traces::peaks::Found::transfer(&grid().centres(), &v, |_| false);
    d.peaks = vec![ac2_proto::model::TracePeaks {
        blank_below: None,
        peaks: found.mark(&mut ac2_core::peaks::ExtremeTracker::default()),
    }];
    d
}

#[test]
fn p_marks_and_lists_the_responses_peaks_and_dips() {
    let d = bumpy();
    let f = grid().centres();
    let col = |hz: f64| f[nearest_column(&f, hz).unwrap()];
    let t = SweepView {
        data: &d,
        freqs: &f,
        color: Color::from_rgba8([1, 2, 3, 255]),
        selected: false,
    };
    let mut view = ViewState::default();
    let scene = |view: &ViewState| {
        distortion_scene(Some(t), &[], MISSING, &status(), view, &Theme::dark(), SIZE)
    };
    // Off unless P asks, whatever the curve holds.
    let off = scene(&view);
    assert!(off.extremes.is_none() && off.extremes_list.is_none() && off.extremes_box.is_none());
    view.distortion.peaks = true;
    let on = scene(&view);
    let e = on.extremes.as_ref().expect("peaks");
    // The most outstanding first, as the transfer view lists them.
    assert_eq!(e.max[0].freq_hz, col(1000.0));
    assert_eq!(e.max[0].level, 6.0);
    assert_eq!(e.min[0].freq_hz, col(200.0));
    assert!(e.max.len() <= TRACKED && e.min.len() <= TRACKED);
    // Each mark on the fundamental's plot, where its point is.
    for r in e.max.iter().chain(&e.min) {
        let m = r.mark.expect("marked");
        let (x, y) = (m.x + m.w / 2.0, m.y + m.h / 2.0);
        let p = on.fundamental;
        assert!(
            x > p.x && x < p.right() && y > p.y && y < p.bottom(),
            "{m:?} in {p:?}"
        );
    }
    // The shared list: fixed rows, a place without a peak dim, at the pane's bottom right.
    let list = on.extremes_list.as_deref().expect("list");
    let lines: Vec<&str> = list.lines().collect();
    assert_eq!(lines.len(), 2 * (TRACKED + 1) + 1, "{list}");
    assert_eq!(lines[0], "max");
    assert_eq!(
        lines[1],
        format!("1  {}  +6.0 dB", format::freq_readout(col(1000.0)))
    );
    assert_eq!(lines[TRACKED], format!("{TRACKED}  {}", format::NO_VALUE));
    let b = on.extremes_box.expect("plate");
    assert_eq!(b.kind, PlateKind::Peaks);
    assert_eq!(b.area, on.plot);
    assert!(on.plates().contains(&b));
    // A flat response keeps the rows: the plate never grows or shrinks with the signal.
    let flat = served(data());
    let ft = SweepView { data: &flat, ..t };
    let f_scene = distortion_scene(
        Some(ft),
        &[],
        MISSING,
        &status(),
        &view,
        &Theme::dark(),
        SIZE,
    );
    assert_eq!(f_scene.extremes_list.unwrap().lines().count(), lines.len());
    // Traces only (T) hides the marks and the list, with the legend.
    view.chrome = crate::view::PlotChrome::Bare;
    let bare = scene(&view);
    assert!(bare.extremes_box.is_none() && bare.extremes_list.is_none());
    assert!(bare.extremes.unwrap().max.iter().all(|r| r.mark.is_none()));
    assert!(bare.legend_box.is_none());
}
