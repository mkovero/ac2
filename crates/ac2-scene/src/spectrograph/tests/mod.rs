use std::sync::Arc;

use super::*;
use crate::canvas::MARGINS;
use crate::primitives::Colormap;
use crate::view::FreqRange;
use ac2_proto::frame::ValidityMask;
use ac2_proto::model::LevelScale;
use ac2_proto::units::Hz;
use ac2_proto::{GridDef, GridId};

pub(crate) mod plates;
mod times;

/// Frames 1/30 s apart, as a short FFT publishes them.
const FRAME_NS: u64 = 33_333_334;
const T0: u64 = 1_000 * 1_000_000_000;

fn third_octaves() -> GridDef {
    GridDef::IecBands {
        fraction: ac2_proto::model::BandFraction::Third,
        centres: (-17..=13)
            .map(|x| Hz(1000.0 * 10f64.powf(f64::from(x) / 10.0)))
            .collect(),
    }
}

fn log_bins() -> GridDef {
    GridDef::LogBins {
        fs: Hz(48_000.0),
        n: 16_384,
        ppo: 96,
    }
}

struct Feed {
    edges: Vec<(f64, f64)>,
    grid: GridId,
    seq: u64,
}

impl Feed {
    fn new(g: &GridDef) -> Self {
        Self {
            edges: g.edges(),
            grid: g.id(),
            seq: 0,
        }
    }

    /// A frame at `at_ns` with every column at `level`.
    fn push(&mut self, h: &mut SpectrographHistory, at_ns: u64, level: f32) -> bool {
        let l = vec![level; self.edges.len()];
        self.push_levels(h, at_ns, &l, LevelScale::Dbfs)
    }

    fn push_levels(
        &mut self,
        h: &mut SpectrographHistory,
        at_ns: u64,
        level: &[f32],
        scale: LevelScale,
    ) -> bool {
        self.seq += 1;
        h.push(&SpectrographFrame {
            times: &[],
            seq: self.seq,
            at_ns,
            grid: self.grid,
            edges: &self.edges,
            scale,
            quantity: crate::spectrum::Quantity::Tone,
            level,
            validity: None,
        })
    }
}

fn slot_ns(h: &SpectrographHistory) -> u64 {
    (h.slot_s() * 1e9).round() as u64
}

/// The audio time of the middle of the slot `back` before the newest, s.
fn back_s(h: &SpectrographHistory, back: usize) -> Option<f64> {
    Some(h.newest_end_s()? - (back as f64 + 0.5) * h.slot_s())
}

/// The level shown `back` slots before the newest at 1 kHz.
fn at(h: &SpectrographHistory, back: usize) -> Option<f32> {
    h.value_at(1000.0, back_s(h, back)?)
}

#[test]
fn rows_are_even_in_log_frequency_and_keep_narrow_peaks() {
    let g = log_bins();
    let edges = g.edges();
    let m = RowMap::new(&edges).expect("rows");
    let octaves = (m.hi_hz() / m.lo_hz()).log2();
    assert_eq!(m.rows(), (octaves * ROWS_PER_OCTAVE).ceil() as usize);
    // Up to the top column's upper edge, half a bin above Nyquist.
    assert!(m.lo_hz() > 0.0 && m.hi_hz() < 24_002.0, "{}", m.hi_hz());
    // A tone in one column near 10 kHz keeps its level in its row; elsewhere the floor.
    let freqs = g.centres();
    let k = crate::grid::nearest_column(&freqs, 10_000.0).expect("column");
    let mut level = vec![-100.0f32; edges.len()];
    level[k] = -20.0;
    let rows = m.resample(&level, None, false);
    let r = m.row_of(freqs[k]).expect("row");
    assert_eq!(rows[r], -20.0);
    assert!(rows.iter().filter(|v| **v == -20.0).count() <= 2);
    // A single-bin column at 40 Hz (bins 2.9 Hz apart) spans several rows: all of them
    // show it, with no gap.
    let k = crate::grid::nearest_column(&freqs, 40.0).expect("column");
    let (lo, hi) = edges[k];
    let r0 = m.row_of(lo * 1.0001).expect("row");
    let r1 = m.row_of(hi * 0.9999).expect("row");
    assert!(r1 > r0 + 1, "{r0}..{r1}");
    let mut level = vec![f32::NAN; edges.len()];
    level[k] = -40.0;
    let rows = m.resample(&level, None, false);
    assert!((r0..=r1).all(|r| rows[r] == -40.0));
}

/// A density row is the power mean of its columns, as a density column of the spectrum is
/// of its bins: on a fine linear grid, where many bins share a row, one loud bin moves a
/// noise row by its share, as it moves the spectrum's column, not to its own level.
#[test]
fn a_density_row_is_the_mean_of_its_columns() {
    let g = GridDef::Linear {
        fs: Hz(48_000.0),
        n: 65_536,
    };
    let (freqs, edges) = (g.centres(), g.edges());
    let m = RowMap::new(&edges).expect("rows");
    let k = crate::grid::nearest_column(&freqs, 10_000.0).expect("column");
    let r = m.row_of(freqs[k]).expect("row");
    let cols = (1..freqs.len())
        .filter(|&i| m.row_of(freqs[i]) == Some(r))
        .count();
    assert!(cols > 1, "{cols}");
    let mut level = vec![-100.0f32; edges.len()];
    level[k] = -20.0;
    let mean = 10.0 * ((1e-2 + (cols - 1) as f64 * 1e-10) / cols as f64).log10();
    let rows = m.resample(&level, None, true);
    // The row takes the bins its band overlaps, a bin at either edge more or less than
    // the centres counted here: a few hundredths of a dB.
    assert!(
        (f64::from(rows[r]) - mean).abs() < 0.1,
        "{} vs {mean}",
        rows[r]
    );
    assert_eq!(m.resample(&level, None, false)[r], -20.0);
}

#[test]
fn bands_fill_their_rows_and_invalid_bands_are_gaps() {
    let g = third_octaves();
    let edges = g.edges();
    let m = RowMap::new(&edges).expect("rows");
    let level: Vec<f32> = (0..edges.len()).map(|i| i as f32).collect();
    let mut validity = vec![ValidityMask::NONE; edges.len()];
    validity[17] = ValidityMask(1);
    let rows = m.resample(&level, Some(&validity), false);
    // The 1 kHz band (index 17) is invalid: its middle row has no value; 2 kHz (index 20)
    // reads its own level.
    assert!(rows[m.row_of(1000.0).expect("row")].is_nan());
    assert_eq!(rows[m.row_of(2000.0).expect("row")], 20.0);
}

#[test]
fn frames_scroll_through_a_bounded_ring() {
    let mut h = SpectrographHistory::new(30);
    let mut f = Feed::new(&third_octaves());
    assert!(h.is_empty() && at(&h, 0).is_none());
    for i in 0..10u64 {
        assert!(f.push(&mut h, T0 + i * FRAME_NS, i as f32));
    }
    assert_eq!(at(&h, 0), Some(9.0));
    assert_eq!(at(&h, 9), Some(0.0));
    // The newest is drawn at the top: the oldest ring position follows it.
    let newest = (T0 + 9 * FRAME_NS) / slot_ns(&h);
    let n = h.slots();
    assert_eq!(u64::from(h.scroll()), (newest + 1) % n as u64);
    // A full history later the first frames are gone and memory stays `n` columns.
    for i in 10..(n as u64 + 20) {
        f.push(&mut h, T0 + i * FRAME_NS, i as f32);
    }
    assert_eq!(h.ring().len(), n);
    assert!(at(&h, n - 1).is_some_and(|v| v >= 19.0));
    assert_eq!(
        h.value_at(1000.0, h.newest_end_s().expect("frames") - 31.0),
        None
    );
    // The same frame delivered again changes nothing.
    let level = vec![99.0; f.edges.len()];
    assert!(!h.push(&SpectrographFrame {
        times: &[],
        seq: f.seq,
        at_ns: T0,
        grid: f.grid,
        edges: &f.edges,
        scale: LevelScale::Dbfs,
        quantity: crate::spectrum::Quantity::Tone,
        level: &level,
        validity: None,
    }));
}

#[test]
fn a_frame_stands_for_the_time_since_the_previous_one() {
    let mut h = SpectrographHistory::new(30);
    let mut f = Feed::new(&third_octaves());
    // A long FFT: a new spectrum every 0.17 s; the slots in between hold the previous one.
    f.push(&mut h, T0, -50.0);
    f.push(&mut h, T0 + 170_000_000, -40.0);
    assert_eq!(at(&h, 0), Some(-40.0));
    assert!((1..=4).all(|b| at(&h, b) == Some(-50.0)));
    // The held column is one allocation: holding copies nothing.
    let filled: Vec<_> = h.ring().iter().flatten().collect();
    assert!(
        filled
            .windows(2)
            .filter(|w| Arc::ptr_eq(w[0], w[1]))
            .count()
            >= 3
    );
}

#[test]
fn breaks_show_as_gaps() {
    let mut h = SpectrographHistory::new(30);
    let mut f = Feed::new(&third_octaves());
    f.push(&mut h, T0, -50.0);
    // STALE (or stopped) for 2 s, then frames again: the 2 s are empty, not −50.
    h.mark_break();
    f.push(&mut h, T0 + 2_000_000_000, -30.0);
    assert_eq!(at(&h, 0), Some(-30.0));
    let back = (2.0 / h.slot_s()) as usize;
    assert!((1..back - 1).all(|b| at(&h, b).is_none()));
    assert!((back - 1..=back + 1).any(|b| at(&h, b) == Some(-50.0)));
    // Longer than the history away: only the new frame is left.
    f.push(&mut h, T0 + 60_000_000_000, -10.0);
    assert_eq!(h.ring().iter().flatten().count(), 1);
    // The clock going back starts over too.
    f.push(&mut h, T0, -20.0);
    assert_eq!(h.ring().iter().flatten().count(), 1);
    assert_eq!(at(&h, 0), Some(-20.0));
}

#[test]
fn frames_in_one_slot_keep_the_highest_level() {
    let mut h = SpectrographHistory::new(30);
    let mut f = Feed::new(&third_octaves());
    let t0 = 1_000 * slot_ns(&h);
    f.push(&mut h, t0, -50.0);
    f.push(&mut h, t0 + 1, -60.0);
    assert_eq!(at(&h, 0), Some(-50.0));
    f.push(&mut h, t0 + 2, -40.0);
    assert_eq!(at(&h, 0), Some(-40.0));
}

#[test]
fn a_new_grid_or_scale_starts_over() {
    let mut h = SpectrographHistory::new(30);
    let mut a = Feed::new(&third_octaves());
    a.push(&mut h, T0, -50.0);
    a.push(&mut h, T0 + FRAME_NS, -50.0);
    let mut b = Feed::new(&log_bins());
    b.seq = a.seq;
    b.push(&mut h, T0 + 2 * FRAME_NS, -30.0);
    assert_eq!(h.ring().iter().flatten().count(), 1);
    assert_eq!(at(&h, 0), Some(-30.0));
    let l = vec![80.0; b.edges.len()];
    b.push_levels(&mut h, T0 + 3 * FRAME_NS, &l, LevelScale::DbSpl);
    assert_eq!(h.ring().iter().flatten().count(), 1);
    assert_eq!(h.scale(), Some(LevelScale::DbSpl));
}

fn scene_of(h: &SpectrographHistory, view: &ViewState) -> SpectrographScene {
    scene_coloured(h, view, Colormap::default())
}

/// `h` as a pane shows it, its rows at their places.
fn input(h: &SpectrographHistory) -> SpectrographInput<'_> {
    SpectrographInput {
        key: crate::trace::TraceKey::Live(ac2_proto::units::MeasId(1)),
        history: h,
        name: "Main".into(),
        range: Range::new(-100.0, 0.0),
        offset_db: 0.0,
        freshness: None,
        colours: Colormap::default(),
        lead_slots: 0.0,
    }
}

fn scene_coloured(
    h: &SpectrographHistory,
    view: &ViewState,
    colours: Colormap,
) -> SpectrographScene {
    let input = SpectrographInput {
        colours,
        ..input(h)
    };
    spectrograph_scene(
        &[],
        &Status::default(),
        Ok(&input),
        view,
        &Theme::dark(),
        Viewport::new(800.0, 500.0),
    )
}

/// The measurement's colours reach the history and its colour bar alike, so the bar always
/// reads the picture it stands beside.
#[test]
fn the_chosen_colours_reach_the_picture_and_its_bar() {
    let mut h = SpectrographHistory::new(30);
    let mut f = Feed::new(&log_bins());
    f.push(&mut h, T0, -40.0);
    let view = ViewState::default();
    let maps = |s: &SpectrographScene| -> Vec<Colormap> {
        heatmaps(&s.scene).iter().map(|m| m.colormap).collect()
    };
    assert_eq!(maps(&scene_of(&h, &view)), vec![Colormap::Viridis; 2]);
    for map in Colormap::ALL {
        assert_eq!(maps(&scene_coloured(&h, &view, map)), vec![map; 2]);
    }
}

#[test]
fn colour_maps_step_round_and_have_names() {
    assert_eq!(Colormap::default(), Colormap::Viridis);
    assert_eq!(Colormap::Viridis.step(1), Colormap::Magma);
    assert_eq!(Colormap::Viridis.step(-1), Colormap::Ice);
    assert_eq!(Colormap::Grey.step(1), Colormap::Ice);
    assert_eq!(Colormap::Ice.step(1), Colormap::Viridis);
    let names: Vec<_> = Colormap::ALL.iter().map(|m| m.name()).collect();
    assert_eq!(
        names,
        ["viridis", "magma", "inferno", "cividis", "grey", "ice"]
    );
}

fn heatmaps(s: &Scene) -> Vec<&Heatmap> {
    s.layers.iter().flat_map(|l| l.heatmaps.iter()).collect()
}

/// The cursor's time `before_s` seconds before the newest frame of `h`.
fn ago(h: &SpectrographHistory, before_s: f64) -> Option<f64> {
    Some(h.newest_end_s().expect("frames") - before_s)
}

#[test]
fn the_picture_follows_the_frequency_axis_without_new_columns() {
    let mut h = SpectrographHistory::new(30);
    let mut f = Feed::new(&log_bins());
    f.push(&mut h, T0, -40.0);
    let mut view = ViewState::default();
    let a = scene_of(&h, &view);
    let hm = heatmaps(&a.scene);
    assert_eq!(hm.len(), 2, "history and colour bar");
    let g = hm[1];
    assert_eq!(g.axes, HeatmapAxes::TimeUp);
    assert_eq!((g.columns, g.range), (900, [-100.0, 0.0]));
    let rows = h.rows().expect("rows");
    // The rows span the pixels the frequency axis gives their edges.
    let xm = a.x_axis.mapping;
    assert!((g.rect.x - xm.to_px(rows.lo_hz())).abs() < 1e-3);
    assert!((g.rect.right() - xm.to_px(rows.hi_hz())).abs() < 0.1);
    assert_eq!(g.clip, Some(a.plot));
    // Zoomed: the rect moves, the columns are the very same.
    view.freq = FreqRange::default().zoom(1000.0, 4.0);
    let b = scene_of(&h, &view);
    let gb = heatmaps(&b.scene)[1];
    assert_ne!(gb.rect, g.rect);
    assert!(g.data.iter().zip(&gb.data).all(|(x, y)| match (x, y) {
        (Some(x), Some(y)) => Arc::ptr_eq(x, y),
        (None, None) => true,
        _ => false,
    }));
}

#[test]
fn axes_bar_caption_and_cursor_read_as_numbers() {
    let mut h = SpectrographHistory::new(30);
    let mut f = Feed::new(&third_octaves());
    f.push(&mut h, T0, -23.5);
    f.push(&mut h, T0 + 5_000_000_000, -60.0);
    let mut view = ViewState::default();
    let s = scene_of(&h, &view);
    // No legend names the curve: the caption does, first.
    assert_eq!(s.caption, "Main · last 30 s · dBFS (tone)");
    assert_eq!(
        s.time_axis.labels(),
        ["0 s", "5 s", "10 s", "15 s", "20 s", "25 s", "30 s"]
    );
    assert!((s.time_axis.mapping.to_px(0.0) - s.plot.y).abs() < 1e-3);
    assert!(s.bar_axis.labels().contains(&"\u{2212}50"));
    assert_eq!((s.bar.y, s.bar.h), (s.plot.y, s.plot.h));
    assert_eq!(s.cursor, None);
    assert_eq!(s.message, None);
    // A point 4.2 s ago at 1 kHz: the hold of the −23.5 dB frame.
    view.cursor_hz = Some(1000.0);
    view.spectrum.spectrograph.cursor_at_s = ago(&h, 4.2);
    let s = scene_of(&h, &view);
    assert_eq!(
        s.cursor.expect("cursor").lines,
        ["1.00 kHz", "4.2 s ago  \u{2212}23.5 dBFS (tone)"]
    );
    // Before the first frame: no value.
    view.spectrum.spectrograph.cursor_at_s = ago(&h, 12.0);
    let s = scene_of(&h, &view);
    assert_eq!(s.cursor.expect("cursor").lines, ["1.00 kHz", "12 s ago  —"]);
}

#[test]
fn the_cursor_reads_on_the_plate_of_every_view() {
    let mut h = SpectrographHistory::new(30);
    let mut f = Feed::new(&third_octaves());
    f.push(&mut h, T0, -23.5);
    f.push(&mut h, T0 + 5_000_000_000, -60.0);
    let mut view = ViewState {
        cursor_hz: Some(1000.0),
        ..ViewState::default()
    };
    view.spectrum.spectrograph.cursor_at_s = ago(&h, 4.2);
    let line = "4.2 s ago  \u{2212}23.5 dBFS (tone)";
    let texts = |s: &SpectrographScene| -> Vec<String> {
        s.scene
            .layers
            .iter()
            .flat_map(|l| &l.labels)
            .map(|l| l.text.clone())
            .collect()
    };
    // Its own plate, the frequency over the line, where the caption had to make room.
    view.spectrum.mode = SpectrumMode::Spectrograph;
    let alone = scene_of(&h, &view);
    let b = alone.readout_box.expect("the plate");
    assert!(b.rect.y >= alone.plot.y && b.rect.right() <= alone.plot.right());
    assert!(
        alone
            .plates()
            .iter()
            .any(|p| p.kind == crate::plate::PlateKind::Readout)
    );
    let t = texts(&alone);
    assert!(
        t.iter().any(|t| t == line) && t.iter().any(|t| t == "1.00 kHz"),
        "{t:?}"
    );
    assert!(
        alone.caption.starts_with("Main · last 30 s"),
        "{}",
        alone.caption
    );
}

#[test]
fn stale_dims_offset_shifts_and_empty_says_so() {
    let mut h = SpectrographHistory::new(10);
    let theme = Theme::dark();
    let size = Viewport::new(600.0, 400.0);
    let view = ViewState::default();
    let input = |h: &SpectrographHistory, off: f64, fr: Option<Freshness>| {
        let s = SpectrographInput {
            key: crate::trace::TraceKey::Live(ac2_proto::units::MeasId(1)),
            history: h,
            name: "Sub".into(),
            range: Range::new(-90.0, -10.0),
            offset_db: off,
            freshness: fr,
            colours: Default::default(),
            lead_slots: 0.0,
        };
        spectrograph_scene(&[], &Status::default(), Ok(&s), &view, &theme, size)
    };
    let s = input(&h, 0.0, None);
    assert_eq!(s.message.as_deref(), Some("Sub: no frames yet"));
    assert_eq!(heatmaps(&s.scene).len(), 1, "colour bar only");
    // No measurement to draw: the text the pane was given, which says what brings one.
    let why = crate::missing::none_text("spectrum or RTA measurement", "N");
    let none = spectrograph_scene(&[], &Status::default(), Err(&why), &view, &theme, size);
    assert_eq!(
        none.message.as_deref(),
        Some("no spectrum or RTA measurement — N makes one")
    );
    let mut f = Feed::new(&third_octaves());
    f.push(&mut h, T0, -40.0);
    let s = input(&h, 6.0, Some(Freshness::Stale { age_s: 2.0 }));
    let g = heatmaps(&s.scene)[1];
    assert_eq!(g.opacity, theme.stale_alpha);
    assert_eq!(g.range, [-96.0, -16.0]);
    // No curve in a legend to tag it: the caption does.
    assert_eq!(
        s.caption,
        "Sub · offset +6.0 dB · last 10 s · dBFS (tone) · STALE 2.0 s"
    );
    let s = input(&h, 0.0, Some(Freshness::Stopped { age_s: 2.0 }));
    assert!(s.caption.ends_with(" · stopped"), "{}", s.caption);
}

/// G's second view: the spectrograph takes the whole pane under its banners, with its
/// frequency axis, colour bar and cursor; its caption carries the calibration the
/// spectrum's would, shortened before it ever meets the cursor readout.
#[test]
fn the_spectrograph_alone_takes_the_pane() {
    let mut h = SpectrographHistory::new(30);
    let mut f = Feed::new(&third_octaves());
    f.push(&mut h, T0, -23.5);
    let mut view = ViewState::default();
    view.spectrum.mode = SpectrumMode::Spectrograph;
    let alone = scene_of(&h, &view);
    assert!(alone.banners.is_empty());
    assert!(alone.plot.y < 40.0, "{:?}", alone.plot);
    assert!(alone.plot.bottom() > 500.0 - 40.0, "{:?}", alone.plot);
    assert_eq!(alone.plot.x, MARGINS.left);
    assert_eq!(alone.caption, "Main · last 30 s · dBFS (tone)");
    assert_eq!((alone.bar.y, alone.bar.h), (alone.plot.y, alone.plot.h));
    view.cursor_hz = Some(1000.0);
    view.spectrum.spectrograph.cursor_at_s = ago(&h, 0.0);
    let s = scene_of(&h, &view);
    assert!(s.cursor.is_some());

    // Banners above it, and the calibration of the pane's curve in its caption.
    let g = third_octaves();
    let (freqs, edges) = (g.centres(), g.edges());
    let level = vec![-40.0f32; freqs.len()];
    let rig = "1/3 oct · Z · electrical cal 1 kHz (data sheet 15.0 mV/Pa) ±1 dB · 2 d ago";
    let trace = SpectrumTrace {
        weighting: None,
        key: crate::trace::TraceKey::Stored(ac2_proto::units::TraceId(1)),
        name: "Main".into(),
        color: crate::primitives::Color::WHITE,
        freqs: &freqs,
        edges: &edges,
        level: &level,
        drawn: None,
        validity: None,
        peak: None,
        min_max: None,
        tracked: None,
        scale: LevelScale::Dbfs,
        quantity: crate::spectrum::Quantity::Tone,
        bin_hz: None,
        caption: rig.into(),
        freshness: None,
        stale: Vec::new(),
        clocks_lost: None,
        offset_db: 0.0,
        selected: false,
        compared: false,
        mic_range: None,
        bands: None,
        harmonics: None,
        captured_tones: &[],
        no_tone: None,
        noise: None,
        style: ac2_proto::model::SpectrumStyle::Line,
        layer: 0,
    };
    let input = SpectrographInput {
        key: crate::trace::TraceKey::Live(ac2_proto::units::MeasId(1)),
        history: &h,
        name: "Main".into(),
        range: Range::new(-100.0, 0.0),
        offset_db: 0.0,
        freshness: Some(Freshness::AudioStopped { age_s: 4.8 }),
        colours: Default::default(),
        lead_slots: 0.0,
    };
    view.cursor_hz = None;
    let status = Status {
        no_delay_estimate: Some(crate::banner::NoDelayEstimate::NotFound),
        ..Status::default()
    };
    let draw = |w: f32| {
        spectrograph_scene(
            std::slice::from_ref(&trace),
            &status,
            Ok(&input),
            &view,
            &Theme::dark(),
            Viewport::new(w, 500.0),
        )
    };
    let s = draw(1200.0);
    assert_eq!(s.banners.len(), 1);
    assert!(s.banners[0].rect.bottom() < s.plot.y);
    assert_eq!(
        s.caption,
        format!("Main · last 30 s · dBFS (tone) · {rig} · audio stopped")
    );
    let shown = |s: &SpectrographScene| {
        s.scene
            .layers
            .iter()
            .flat_map(|l| &l.labels)
            // On the band above the plot, at its right as every caption.
            .find(|l| l.pos == [s.plot.right() - 6.0, s.plot.y - 12.0])
            .map(|l| l.text.clone())
            .unwrap_or_default()
    };
    assert_eq!(shown(&s), s.caption);
    let narrow = draw(420.0);
    let text = shown(&narrow);
    // The details go first, the state tag never.
    assert!(text.starts_with("Main"), "{text}");
    assert!(text.ends_with("audio stopped"), "{text}");
    assert!(
        crate::canvas::text_width(&text, Theme::dark().small_font_size) <= narrow.plot.w,
        "{text}"
    );
    assert!(shown(&draw(300.0)).ends_with("audio stopped"));
    // Narrower than the state tag itself: it goes whole, never cut or run over the title.
    for w in [200.0, 140.0] {
        let d = draw(w);
        let text = shown(&d);
        assert!(
            text.is_empty() || text.ends_with("audio stopped"),
            "{w}: {text}"
        );
        assert!(
            crate::canvas::text_width(&text, Theme::dark().small_font_size) <= d.plot.w,
            "{w}: {text}"
        );
    }
    // A legend naming the curve: the caption leaves the name to it.
    let input = SpectrographInput {
        key: trace.key,
        ..input
    };
    let named = spectrograph_scene(
        std::slice::from_ref(&trace),
        &status,
        Ok(&input),
        &view,
        &Theme::dark(),
        Viewport::new(1200.0, 500.0),
    );
    assert!(named.caption.starts_with("last 30 s"), "{}", named.caption);
}

#[test]
fn a_slot_is_as_long_at_every_history_length() {
    for (span, n) in [(10, 300), (30, 900), (60, 1800), (120, 3600)] {
        let h = SpectrographHistory::new(span);
        assert_eq!(h.slots(), n, "{span} s");
        assert!(
            (h.slot_s() - 1.0 / 30.0).abs() < 1e-6,
            "{span} s: {}",
            h.slot_s()
        );
    }
    // Past the texture limit the slots grow instead.
    assert_eq!(slots(600), MAX_SLOTS);
    // A spectrum updating 30 times a second keeps every update over two minutes: each
    // frame has its own slot, a minute and a half back as at the top.
    let mut h = SpectrographHistory::new(120);
    let mut f = Feed::new(&third_octaves());
    let frames = 100 * 30;
    for i in 0..frames {
        f.push(&mut h, T0 + i * FRAME_NS, (i % 7) as f32);
    }
    for back in [0u64, 1, 2, 2700, 2701, 2702] {
        assert_eq!(
            at(&h, back as usize),
            Some(((frames - 1 - back) % 7) as f32),
            "{back}"
        );
    }
}

/// A multi-resolution spectrum's window changes cross the history too, labelled there.
#[test]
fn multires_stitches_cross_the_history() {
    let bands = crate::stitch::tests::bands_96k();
    let freqs: Vec<f64> = (0..40)
        .map(|i| 20.0 * 2f64.powf(f64::from(i) / 4.0))
        .collect();
    let edges = vec![(0.0, 0.0); freqs.len()];
    let level = vec![-40.0f32; freqs.len()];
    let trace = SpectrumTrace {
        weighting: None,
        key: crate::trace::TraceKey::Live(ac2_proto::units::MeasId(1)),
        name: "Main".into(),
        color: crate::primitives::Color::WHITE,
        freqs: &freqs,
        edges: &edges,
        level: &level,
        drawn: None,
        validity: None,
        peak: None,
        min_max: None,
        tracked: None,
        scale: LevelScale::Dbfs,
        quantity: crate::spectrum::Quantity::narrow(ac2_proto::model::SpecLevel::Tone, None, false),
        bin_hz: None,
        caption: String::new(),
        freshness: None,
        stale: Vec::new(),
        clocks_lost: None,
        offset_db: 0.0,
        selected: false,
        compared: false,
        mic_range: None,
        bands: Some(&bands),
        harmonics: None,
        captured_tones: &[],
        no_tone: None,
        noise: None,
        style: ac2_proto::model::SpectrumStyle::Line,
        layer: 0,
    };
    let mut view = ViewState::default();
    let size = Viewport::new(900.0, 500.0);
    let labels = |s: &SpectrographScene| {
        s.scene
            .layers
            .iter()
            .flat_map(|l| &l.labels)
            .filter(|l| l.text == "21 ms")
            .count()
    };
    view.spectrum.mode = crate::view::SpectrumMode::Spectrograph;
    let alone = spectrograph_scene(
        std::slice::from_ref(&trace),
        &Status::default(),
        Err(""),
        &view,
        &Theme::dark(),
        size,
    );
    assert_eq!(alone.stitches.len(), 6);
    assert_eq!(labels(&alone), 1, "labelled on the history");
    view.unresolved = false;
    let off = spectrograph_scene(
        std::slice::from_ref(&trace),
        &Status::default(),
        Err(""),
        &view,
        &Theme::dark(),
        size,
    );
    assert!(off.stitches.is_empty());
}

/// A density spectrum's spectrograph names its unit per hertz, and a change of level
/// starts the history over: the colours of tone and density levels do not compare.
#[test]
fn a_density_reads_per_hertz_and_a_level_change_starts_over() {
    use crate::spectrum::Quantity;
    let mut h = SpectrographHistory::new(30);
    let f = Feed::new(&log_bins());
    let l = vec![-90.0f32; f.edges.len()];
    let frame = |seq: u64, at: u64, quantity| SpectrographFrame {
        times: &[],
        seq,
        at_ns: at,
        grid: f.grid,
        edges: &f.edges,
        scale: LevelScale::Dbfs,
        quantity,
        level: &l,
        validity: None,
    };
    h.push(&frame(1, T0, Quantity::Density));
    h.push(&frame(2, T0 + FRAME_NS, Quantity::Density));
    assert_eq!(h.unit(), Some("dBFS/Hz"));
    assert_eq!(h.ring().iter().flatten().count(), 2);
    let s = scene_of(&h, &ViewState::default());
    assert_eq!(s.caption, "Main · last 30 s · dBFS/Hz (density)");
    h.push(&frame(3, T0 + 2 * FRAME_NS, Quantity::Tone));
    assert_eq!(h.ring().iter().flatten().count(), 1);
    assert_eq!(h.unit(), Some("dBFS"));
}

/// The sine starting on a smoothed spectrum moves its tones out of the smoothing: the
/// history goes on, a cursor names each slot by what its own frame was, and the colour bar
/// says what holds of all of them.
#[test]
fn a_sine_starting_keeps_the_history_and_each_slot_its_own_label() {
    use crate::spectrum::Quantity;
    use ac2_proto::model::SmoothingFraction::Sixth;
    let mut h = SpectrographHistory::new(30);
    let f = Feed::new(&log_bins());
    let l = vec![-90.0f32; f.edges.len()];
    let slot_ns = slot_ns(&h);
    let push = |h: &mut SpectrographHistory, k: u64, quantity| {
        h.push(&SpectrographFrame {
            times: &[],
            seq: k,
            at_ns: T0 + k * slot_ns,
            grid: f.grid,
            edges: &f.edges,
            scale: LevelScale::Dbfs,
            quantity,
            level: &l,
            validity: None,
        })
    };
    push(&mut h, 1, Quantity::SmoothedTone(Sixth));
    assert_eq!(
        h.unit_noted().as_deref(),
        Some("dBFS (tone, 1/6 oct smoothed)")
    );
    push(&mut h, 3, Quantity::SmoothedFloor(Sixth));
    assert_eq!(h.ring().iter().flatten().count(), 3);
    let read = |back: usize| h.level_noted(-90.0, back_s(&h, back).expect("frames"));
    assert_eq!(
        read(0),
        "−90.0 dBFS (generator's tones unsmoothed, rest 1/6 oct smoothed)"
    );
    // The slot between held what the one before it showed.
    for back in [1, 2] {
        assert_eq!(read(back), "−90.0 dBFS (tone, 1/6 oct smoothed)");
    }
    assert_eq!(
        h.unit_noted().as_deref(),
        Some("dBFS (rest 1/6 oct smoothed)")
    );
}

/// A column's reserve gives every frequency picture in it the spectrograph's plot edges:
/// one frequency at one x in a spectrum, a spectrograph, a transfer and a distortion pane
/// of one width. Without one, the spectrum keeps its narrow margin.
#[test]
fn a_column_reserve_lines_up_the_frequency_axes() {
    use crate::freq_column::{FreqPlot, natural_right};
    let size = Viewport::new(800.0, 500.0);
    let theme = Theme::dark();
    let status = Status::default();
    let h = SpectrographHistory::new(30);
    let mut sg_view = ViewState::default();
    sg_view.spectrum.mode = SpectrumMode::Spectrograph;
    let reserve = natural_right(FreqPlot::Spectrum, &sg_view);
    assert_eq!(reserve, RIGHT_MARGIN);
    let spectrum_view = ViewState::default();
    let alone = crate::spectrum::spectrum_scene(&[], &status, &spectrum_view, &theme, size);
    assert_eq!(alone.plot.right(), size.width - MARGINS.right);

    let column = |v: ViewState| ViewState {
        freq_right: reserve,
        ..v
    };
    let sg = scene_of(&h, &column(sg_view));
    let sp = crate::spectrum::spectrum_scene(&[], &status, &column(spectrum_view), &theme, size);
    let cache = crate::trace::DisplayCache::default();
    let all = column(ViewState::default());
    let tf = crate::tf::transfer_scene(&[], &cache, &status, &all, &theme, size);
    let dist = crate::distortion::distortion_scene(None, &[], "", &status, &all, &theme, size);
    // The spectrograph's own reserve changes nothing on it.
    assert_eq!(sg.plot.right(), size.width - RIGHT_MARGIN);
    let tf_right = tf.panes[0].plot.right();
    for (name, right, x_1k) in [
        ("spectrum", sp.plot.right(), sp.x_axis.mapping.to_px(1000.0)),
        ("transfer", tf_right, tf.x_axis.mapping.to_px(1000.0)),
        (
            "distortion",
            dist.plot.right(),
            dist.x_axis.mapping.to_px(1000.0),
        ),
    ] {
        assert_eq!(right, sg.plot.right(), "{name}");
        assert_eq!(x_1k, sg.x_axis.mapping.to_px(1000.0), "{name}");
    }
}

/// A layout that names the 3D view on a GPU without it: the spectrograph alone, as
/// G steps to it, and a caption that says why it is flat, kept when the caption shortens.
#[test]
fn the_3d_view_on_a_gpu_without_it_is_the_spectrograph_with_a_note() {
    let mut h = SpectrographHistory::new(30);
    let mut f = Feed::new(&log_bins());
    f.push(&mut h, T0, -40.0);
    let mut view = ViewState::default();
    view.spectrum.mode = SpectrumMode::Spectrograph;
    let flat = scene_of(&h, &view);
    view.spectrum.mode = SpectrumMode::Spectrograph3d;
    let s = scene_of(&h, &view);
    assert_eq!(s.plot, flat.plot);
    assert_eq!(
        s.caption,
        "Main · last 30 s · dBFS (tone) · 3D needs a faster GPU"
    );
    let shown = |s: &SpectrographScene| -> Vec<String> {
        s.scene
            .layers
            .iter()
            .flat_map(|l| l.labels.iter())
            .map(|l| l.text.clone())
            .collect()
    };
    assert!(shown(&s).contains(&s.caption), "{:?}", shown(&s));
    assert!(!shown(&flat).iter().any(|t| t.contains(NO_3D)));
    // Without a measurement the note is the whole caption.
    let none = spectrograph_scene(
        &[],
        &Status::default(),
        Err(""),
        &view,
        &Theme::dark(),
        Viewport::new(800.0, 500.0),
    );
    assert_eq!(none.caption, NO_3D);
    assert!(shown(&none).contains(&NO_3D.to_string()));
}
