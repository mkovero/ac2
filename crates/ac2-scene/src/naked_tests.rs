//! What every pane's tests use to check traces only (T), and the one test that walks every
//! pane kind on the naked stage: the measured data and nothing else ([`cases`]).

use crate::banner::{BannerRow, Status};
use crate::primitives::{Color, Layer, Scene};

mod cases;

/// Audio stopped (a fault) and a state file of another format set aside (a notice).
pub(crate) fn fault_and_notice() -> Status {
    Status {
        audio_stopped: Some(crate::audio::AudioStoppedText {
            banner: "AUDIO STOPPED · device not delivering".into(),
            detail: "reopening".into(),
            bar: String::new(),
            status: String::new(),
        }),
        file_damaged: Some(crate::autosave::DamageText {
            banner: "OTHER FORMAT · rig meters' logs".into(),
            detail: String::new(),
            note: String::new(),
            hover: String::new(),
        }),
        inputs: "Loop return → Room mic".into(),
        ..Status::default()
    }
}

/// [`fault_and_notice`] with the frames stale as well: every kind of banner a pane may
/// carry over its picture.
pub(crate) fn everything_on() -> Status {
    Status {
        frame_age_s: Some(60.0),
        ..fault_and_notice()
    }
}

/// Every label `scene` draws that is not a banner's headline or detail.
pub(crate) fn words<'a>(scene: &'a Scene, banners: &[BannerRow]) -> Vec<&'a str> {
    scene
        .layers
        .iter()
        .flat_map(|l| l.labels.iter().map(|l| l.text.as_str()))
        .filter(|w| {
            !banners
                .iter()
                .any(|b| b.text == *w || b.detail.as_deref() == Some(*w))
        })
        .collect()
}

/// The texts of the topmost row: the caption, when no banner is up.
pub(crate) fn top_row(s: &crate::primitives::Scene) -> Vec<&str> {
    let labels = || s.layers.iter().flat_map(|l| &l.labels);
    let top = labels().map(|l| l.pos[1]).fold(f32::INFINITY, f32::min);
    labels()
        .filter(|l| l.pos[1] == top)
        .map(|l| l.text.as_str())
        .collect()
}

/// A colour as integers, so primitives sort and compare exactly.
pub(crate) fn rgba(c: Color) -> [i32; 4] {
    [c.r, c.g, c.b, c.a].map(|v| (v * 1000.0).round() as i32)
}

/// What a primitive is, without where: the naked picture fills more of the pane than the
/// windowed one, so the same curve lands at other pixels (and a curve thinned to its
/// pixels has another number of points; a stroke that scales with its column, another
/// width).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Sig {
    Rect([i32; 4]),
    Heatmap(u64, u32, u32),
    Skyline(u64, u32, u32, bool),
    Polygon([i32; 4]),
    Band([i32; 4]),
    Grid,
    Polyline([i32; 4], bool),
    Points(usize),
    Glow(u64),
    Label(String),
}

/// Every primitive of `l` as its [`Sig`], sorted.
pub(crate) fn sigs(l: &Layer) -> Vec<Sig> {
    let mut out = Vec::new();
    out.extend(l.rects.iter().map(|r| Sig::Rect(rgba(r.color))));
    out.extend(
        l.heatmaps
            .iter()
            .map(|h| Sig::Heatmap(h.id.0, h.columns, h.rows)),
    );
    out.extend(
        l.skylines
            .iter()
            .map(|s| Sig::Skyline(s.id.0, s.cols, s.rows, s.mirror.is_some())),
    );
    out.extend(l.polygons.iter().map(|p| Sig::Polygon(rgba(p.color))));
    out.extend(l.bands.iter().map(|b| Sig::Band(rgba(b.color))));
    out.extend(l.grids.iter().map(|_| Sig::Grid));
    out.extend(
        l.polylines
            .iter()
            .map(|p| Sig::Polyline(rgba(p.stroke.color), p.stroke.dash.is_some())),
    );
    out.extend(l.points.iter().map(|p| Sig::Points(p.points.len())));
    out.extend(l.glows.iter().map(|g| Sig::Glow(g.id.0)));
    out.extend(l.labels.iter().map(|l| Sig::Label(l.text.clone())));
    out.sort();
    out
}

/// Every layer's primitives, for reading what a scene draws when an assertion fails.
pub(crate) fn dump(s: &Scene) -> String {
    s.layers
        .iter()
        .enumerate()
        .map(|(i, l)| format!("  layer {i}: {:?}\n", sigs(l)))
        .collect()
}

/// Drawn naked a reading loses the unit it was written with and nothing else: a reading
/// that is no plain number keeps every sign.
#[test]
fn a_naked_reading_drops_only_its_unit() {
    use crate::canvas::without_unit;
    assert_eq!(without_unit("\u{2212}12.3 dBTP", "dBTP"), "\u{2212}12.3");
    assert_eq!(without_unit("94.0 dB SPL", "dB SPL"), "94.0");
    assert_eq!(
        without_unit("\u{2212}\u{221e} dBFS", "dBFS"),
        "\u{2212}\u{221e}"
    );
    for kept in [
        "\u{2014}",
        "> 60",
        "< 20",
        "\u{2212}\u{221e}",
        "\u{00b1}2",
        "1 234",
        "NaN",
    ] {
        assert_eq!(without_unit(kept, "dB"), kept);
    }
    // Only its own unit, after a space.
    assert_eq!(without_unit("12 ms", "s"), "12 ms");
    assert_eq!(without_unit("> 60 dB", "dB"), "> 60");
    assert_eq!(without_unit("dB", "dB"), "dB");
}
