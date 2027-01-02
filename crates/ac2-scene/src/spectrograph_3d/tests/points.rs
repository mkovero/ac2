//! Tracked peaks (P) on the newest row, and the legend plate.

use super::*;
use crate::spectrum::Quantity;
use crate::spectrum::peaks::Peak;
use crate::trace::TraceKey;
use ac2_proto::model::SpectrumStyle;
use ac2_proto::units::MeasId;

const KEY: TraceKey = TraceKey::Live(MeasId(1));

/// Every cell at −30 dB below 5 kHz, none above it.
pub(super) fn flat_room() -> (SpectrographHistory, Skyline) {
    let mut h = SpectrographHistory::new(30);
    let mut f = Feed::new(&log_bins());
    // A part-filled newest row: its points slide back with the rows' phase.
    for slot in 0..(h.slots() as u64 + 1) {
        let l: Vec<f32> = f
            .edges
            .iter()
            .map(|e| if e.0 < 5000.0 { -30.0 } else { f32::NAN })
            .collect();
        f.push_with(&mut h, slot, &l, None);
    }
    let mut s = Skyline::default();
    s.update(&h, full_range(), SkylineTier::Full, SpikeCount::Normal);
    (h, s)
}

/// The measurement's curve; `peaks`: its tracked peaks, `None` while its mode does not
/// track.
fn trace(peaks: Option<&[Peak]>) -> SpectrumTrace<'_> {
    SpectrumTrace {
        weighting: None,
        key: KEY,
        name: "Main L".into(),
        color: Color::WHITE,
        freqs: &[],
        edges: &[],
        level: &[],
        drawn: None,
        validity: None,
        peak: None,
        min_max: None,
        tracked: peaks.map(|max| crate::spectrum::peaks::Tracked { max, min: &[] }),
        scale: LevelScale::Dbfs,
        quantity: Quantity::Band,
        bin_hz: None,
        caption: String::new(),
        freshness: None,
        stale: Vec::new(),
        clocks_lost: None,
        offset_db: 0.0,
        selected: false,
        compared: false,
        mic_range: None,
        style: SpectrumStyle::Line,
        layer: 0,
        bands: None,
        harmonics: None,
        captured_tones: &[],
        no_tone: None,
        noise: None,
    }
}

pub(super) fn chrome(chrome: PlotChrome) -> ViewState {
    ViewState {
        chrome,
        ..ViewState::default()
    }
}

fn scene(
    b: &(SpectrographHistory, Skyline),
    peaks: &[Peak],
    view: &ViewState,
    axes: f32,
) -> Spectrograph3dScene {
    scene_of(b, Some(peaks), view, axes)
}

pub(super) fn scene_of(
    b: &(SpectrographHistory, Skyline),
    peaks: Option<&[Peak]>,
    view: &ViewState,
    axes: f32,
) -> Spectrograph3dScene {
    let pose = Pose::from(SpectrumCamera::DEFAULT);
    scene_posed(b, peaks, view, axes, (pose, 0.0, SkylineTier::Full))
}

/// [`scene_of`] from camera `pose`, the time axis `lead_slots` past the newest slot, at
/// `tier`.
pub(super) fn scene_posed(
    (h, s): &(SpectrographHistory, Skyline),
    peaks: Option<&[Peak]>,
    view: &ViewState,
    axes: f32,
    (pose, lead_slots, tier): (Pose, f64, SkylineTier),
) -> Spectrograph3dScene {
    let input = Spectrograph3dInput {
        key: KEY,
        history: h,
        skyline: s,
        name: "Main L".into(),
        range: Range::new(-80.0, 0.0),
        offset_db: 0.0,
        freshness: None,
        colours: Colormap::Ice,
        camera: pose,
        tier,
        tier_forced: false,
        axes,
        axis_s: h.axis_s(lead_slots),
        mirror: None,
    };
    spectrograph_3d_scene(
        &[trace(peaks)],
        &Status::default(),
        Ok(&input),
        view,
        &Theme::dark(),
        Viewport::new(1200.0, 600.0),
    )
}

fn peak(freq_hz: f64, level: f64) -> Peak {
    Peak {
        freq_hz,
        column: 0,
        level,
    }
}

#[test]
fn points_stand_on_the_sliding_newest_row_inside_the_plot() {
    let b = flat_room();
    let peaks = [peak(1000.0, -40.0), peak(100.0, -50.0)];
    let s = scene(&b, &peaks, &chrome(PlotChrome::Full), 1.0);
    assert_eq!(s.points.len(), 2);
    assert!(b.1.phase() < 1.0, "a part-filled row");
    let sk = &b.1;
    let (lo, hi) = sk.span_hz().expect("a span");
    // Each on its column's spike of the newest row, where in the cell the renderer stands it.
    let foot = |hz: f64| {
        let col = ((hz / lo).ln() / (hi / lo).ln() * sk.cols() as f64).floor() as usize;
        let d = sk.drawn(0.0);
        spike_foot(
            sk.cols(),
            sk.rows(),
            (col, 0),
            f64::from(d.phase),
            d.newest_id,
        )
    };
    let inside = |p: [f32; 2]| {
        p[0] >= s.plot.x && p[0] <= s.plot.right() && p[1] >= s.plot.y && p[1] <= s.plot.bottom()
    };
    for p in &s.points {
        let f = foot(p.freq_hz);
        assert!(
            (p.world[0] - f[0]).abs() < 1e-12 && (p.world[2] - f[2]).abs() < 1e-12,
            "{p:?}"
        );
        assert!(inside(p.pos), "{p:?}");
    }
    // Below the cells' top, a point stands at its own level: −40 of −80 … 0.
    assert!((s.points[0].world[1] - MAX_HEIGHT * 0.5).abs() < 1e-9);
    assert_eq!(
        s.points[0].label.as_deref(),
        Some("1  1.00 kHz  −40.0 dBFS")
    );
    assert!(
        s.points[0].pos[0] > s.points[1].pos[0],
        "1 kHz right of 100 Hz"
    );
}

#[test]
fn a_point_is_clamped_to_its_spike_and_keeps_its_value() {
    let b = flat_room();
    let peaks = [peak(1000.0, -10.0)];
    let s = scene(&b, &peaks, &chrome(PlotChrome::Full), 1.0);
    let p = &s.points[0];
    // The cell's spike tops at −30: 50 of 80 dB.
    assert!(
        (p.world[1] - MAX_HEIGHT * 50.0 / 80.0).abs() < 1e-9,
        "{p:?}"
    );
    assert_eq!(p.label.as_deref(), Some("1  1.00 kHz  −10.0 dBFS"));
}

/// A label is its peak's row of the spectrum's peak list: the rank the list gives it
/// (loudest first), also when a louder peak has no point, and a signed digital level.
#[test]
fn a_label_carries_its_rank_and_a_signed_level() {
    let b = flat_room();
    // The loudest is outside the frequency span: no point, and its rank stays its own.
    let peaks = [peak(40_000.0, 6.0), peak(1000.0, 3.0), peak(100.0, -40.0)];
    let s = scene(&b, &peaks, &chrome(PlotChrome::Full), 1.0);
    let labels: Vec<Option<&str>> = s.points.iter().map(|p| p.label.as_deref()).collect();
    assert_eq!(
        labels,
        [
            Some("2  1.00 kHz  +3.0 dBFS"),
            Some("3  100 Hz  −40.0 dBFS")
        ]
    );
}

#[test]
fn no_point_over_an_empty_cell_off_the_range_or_with_a_message() {
    let b = flat_room();
    // 8 kHz: no level in its cell; 1 kHz at −90: under the range.
    let peaks = [peak(8000.0, -40.0), peak(1000.0, -90.0)];
    let s = scene(&b, &peaks, &chrome(PlotChrome::Full), 1.0);
    assert!(s.points.is_empty(), "{:?}", s.points);
    let empty = (SpectrographHistory::new(30), Skyline::default());
    let s = scene(
        &empty,
        &[peak(1000.0, -40.0)],
        &chrome(PlotChrome::Full),
        1.0,
    );
    assert!(s.message.is_some());
    assert!(s.points.is_empty());
}

#[test]
fn points_show_at_rest_and_traces_only_hides_them() {
    let b = flat_room();
    let peaks = [peak(1000.0, -40.0)];
    // At rest: the axes are hidden, the points are not.
    let s = scene(&b, &peaks, &chrome(PlotChrome::Full), 0.0);
    assert!(s.labels.is_empty());
    assert_eq!(s.points.len(), 1);
    let drawn = |s: &Spectrograph3dScene| {
        s.scene
            .layers
            .iter()
            .flat_map(|l| &l.labels)
            .any(|l| l.text == "1  1.00 kHz  −40.0 dBFS")
    };
    assert!(drawn(&s));
    // Listed as every pane lists them, at the plot's bottom right.
    let p = s.peaks_box.expect("list plate").rect;
    assert_eq!(p.right(), s.plot.right() - crate::legend::INSET);
    assert_eq!(p.bottom(), s.plot.bottom() - crate::legend::INSET);
    assert_eq!(
        s.peak_list.as_deref().and_then(|l| l.lines().nth(1)),
        Some("1  1.00 kHz  −40.0 dBFS (band)")
    );
    // Traces only: none, even with the axes revealed, and no list.
    let s = scene(&b, &peaks, &chrome(PlotChrome::Bare), 1.0);
    assert!(s.points.is_empty());
    assert!(!drawn(&s));
    assert_eq!((s.peak_list, s.peaks_box), (None, None));
    // Tracked with no peak found yet: the list still shows, its rows empty.
    let s = scene(&b, &[], &chrome(PlotChrome::Full), 0.0);
    assert!(s.points.is_empty());
    assert!(s.peaks_box.is_some());
    let list = s.peak_list.as_deref().expect("a list of no peaks");
    assert_eq!(list.lines().nth(1), Some("1  —"));
    assert_eq!(list.lines().count(), 1 + crate::spectrum::peaks::TRACKED);
    // Not tracked (P off): none, and no list.
    let s = scene_of(&b, None, &ViewState::default(), 1.0);
    assert!(s.points.is_empty());
    assert_eq!((s.peak_list, s.peaks_box), (None, None));
}

/// The legend plate of every view, at rest too, and in traces only; hidden as every
/// legend is.
#[test]
fn the_legend_is_the_plate_of_every_view() {
    let b = flat_room();
    let s = scene(&b, &[], &chrome(PlotChrome::Full), 0.0);
    assert_eq!(s.legend_shown, ["Main L"]);
    let [hit] = s.legend_hits[..] else {
        panic!("one row: {:?}", s.legend_hits)
    };
    assert_eq!(hit.key, KEY);
    let lb = s.legend_box.as_ref().expect("legend plate");
    assert_eq!(lb.rect.x, s.plot.x + crate::legend::INSET);
    assert_eq!(lb.rect.y, s.plot.y + crate::legend::INSET);
    // P tracks here, with no peak found: the list is up as P asks, every row empty.
    assert_eq!(
        s.plates().iter().map(|p| p.kind).collect::<Vec<_>>(),
        [
            crate::plate::PlateKind::Legend,
            crate::plate::PlateKind::Peaks
        ]
    );
    let list = s.peak_list.as_deref().expect("list");
    assert_eq!(list.lines().next(), Some("max"));
    assert_eq!(list.lines().nth(1), Some("1  —"));
    let bare = scene(&b, &[], &chrome(PlotChrome::Bare), 1.0);
    // Traces only: no legend, and in a window the plot keeps its place.
    assert!(bare.legend_shown.is_empty() && bare.legend_box.is_none());
    assert_eq!(bare.plot, s.plot, "the plate takes no room of its own");
    let mut hidden = chrome(PlotChrome::Full);
    hidden.legend.hidden = true;
    let h = scene(&b, &[], &hidden, 1.0);
    assert!(h.legend_box.is_none() && h.legend_hits.is_empty());
    // No measurement: no legend.
    let none = spectrograph_3d_scene(
        &[],
        &Status::default(),
        Err(""),
        &ViewState::default(),
        &Theme::dark(),
        Viewport::new(1200.0, 600.0),
    );
    assert!(none.caption.is_empty());
    assert!(none.legend_hits.is_empty());
}
