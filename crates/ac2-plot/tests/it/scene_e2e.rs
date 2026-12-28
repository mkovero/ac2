//! End to end: an `ac2-scene` view built from synthetic traces, rendered and compared with
//! a golden image. The values are asserted headless in `ac2-scene`; this checks that the
//! renderer draws what the scene says (panes, gaps, alpha, legend, banner strip above the
//! panes, coherence in its own pane or overlaid on magnitude).

use crate::common;

use ac2_plot::Viewport;
use ac2_proto::frame::ValidityMask;
use ac2_proto::model::Polarity;
use ac2_proto::model::SpectrumStyle;
use ac2_proto::units::{MeasId, Seconds, StreamEpoch};
use ac2_scene::banner::Status;
use ac2_scene::theme::Theme;
use ac2_scene::time::Freshness;
use ac2_scene::trace::{TfTrace, TimeBase, TraceKey, wrap_deg};
use ac2_scene::view::{CoherencePlacement, ViewState};
use ac2_testkit::image::ImageTolerance;
use common::{golden, gpu, render_on, renderer};

const TEXT: ImageTolerance = ImageTolerance {
    channel: 32,
    max_bad_fraction: 0.005,
};

struct Cols {
    freqs: Vec<f64>,
    mag: Vec<f32>,
    phase: Vec<f32>,
    coh: Vec<f32>,
    validity: Vec<ValidityMask>,
}

/// 1/12-octave columns, 20 Hz–20 kHz. A resonance-like bump, a path that arrives `tau`
/// after the delay its own frame was compensated for, coherence falling at the low end.
fn cols(gain_db: f32, tau: f64) -> Cols {
    let freqs: Vec<f64> = (-120..=120)
        .map(|k| 1000.0 * 2f64.powf(f64::from(k) / 12.0))
        .filter(|f| (20.0..=20_000.0).contains(f))
        .collect();
    let mag = freqs
        .iter()
        .map(|f| {
            let x = (f / 2000.0).log2();
            (gain_db as f64 + 6.0 * (-x * x * 2.0).exp() - 3.0 * (f / 60.0).powi(-2).min(4.0))
                as f32
        })
        .collect();
    let phase = freqs
        .iter()
        .map(|f| wrap_deg(-360.0 * f * tau) as f32)
        .collect();
    let coh = freqs
        .iter()
        .map(|f| (1.0 - (40.0 / f).powi(2)).clamp(0.0, 1.0) as f32)
        .collect();
    let mut validity = vec![ValidityMask::NONE; freqs.len()];
    // A thinned stretch: the line must break there.
    for v in validity.iter_mut().skip(30).take(3) {
        *v = ValidityMask::THINNED;
    }
    Cols {
        freqs,
        mag,
        phase,
        coh,
        validity,
    }
}

fn trace<'a>(c: &'a Cols, meas: u32, color: usize, delay: f64) -> TfTrace<'a> {
    TfTrace {
        hold: None,
        min_max: None,
        tracks: false,
        peaks: None,
        bins: None,
        blank_below: None,
        range: None,
        faint_phase: false,
        delay_between: None,
        without_latency: None,
        key: TraceKey::Live(MeasId(meas)),
        name: format!("Meas {meas}"),
        color: Theme::dark().trace_color(color),
        freqs: &c.freqs,
        mag_db: &c.mag,
        phase_deg: Some(&c.phase),
        coherence: Some(&c.coh),
        validity: Some(&c.validity),
        group_delay_s: None,
        phase_turns: None,
        offset_db: 0.0,
        polarity: Polarity::Normal,
        nudge: Seconds(0.0),
        delay_nudge: Seconds(0.0),
        time_base: TimeBase::Shared {
            epoch: StreamEpoch(1),
            delay: Seconds(delay),
        },
        freshness: Some(Freshness::from_age(0.1)),
        smoothing: None,
        note: None,
        stored: None,
        selected: false,
        compared: false,
        mic_range: None,
        settling: None,
        stale: Vec::new(),
        unresolved: None,
    }
}

/// Two traces with a cursor under `status`'s banners (the first reading `first`), rendered
/// and compared with `name`.
fn transfer_golden(name: &str, view: ViewState, status: Status, first: &str) {
    let Some(gpu) = gpu(name) else {
        return;
    };
    let a = cols(0.0, 0.0);
    let b = cols(-4.0, 0.0);
    // Second path 0.25 ms later: shows as a phase slope relative to the first.
    let traces = [trace(&a, 1, 0, 0.010), trace(&b, 2, 1, 0.010_25)];
    let view = ViewState {
        cursor_hz: Some(1000.0),
        ..view
    };
    let theme = Theme::dark();
    let size = Viewport::new(560.0, 360.0);
    let s = ac2_scene::tf::transfer_scene(
        &traces,
        &ac2_scene::trace::DisplayCache::default(),
        &status,
        &view,
        &theme,
        size,
    );
    assert_eq!(s.banners[0].text, first);
    // The strip sits above every pane.
    assert!(s.panes.iter().all(|p| p.plot.y > s.strip.bottom()));
    let mut r = renderer(gpu);
    let img = render_on(gpu, &mut r, &s.scene, 1.0, theme.background);
    golden(name, &img, TEXT);
}

/// The lows of a curve are from before a pause and its highs new, beside a coherence dip at
/// 5 kHz that fades it too: which part is old is told from which part is poor.
#[test]
fn transfer_view_stale_lows() {
    let name = "transfer_view_stale_lows";
    let Some(gpu) = gpu(name) else {
        return;
    };
    let mut a = cols(0.0, 0.000_1);
    for (f, g) in a.freqs.iter().zip(&mut a.coh) {
        let x = (f / 5000.0).log2();
        *g *= (1.0 - 0.8 * (-x * x * 8.0).exp()) as f32;
    }
    let mut t = trace(&a, 1, 0, 0.010);
    t.stale = vec![ac2_scene::stale::Part {
        lo_hz: 7.8,
        hi_hz: 350.0,
        age: ac2_scene::stale::Age::Now(12.2),
    }];
    let view = ViewState {
        cursor_hz: Some(100.0),
        ..ViewState::default()
    };
    let theme = Theme::dark();
    let s = ac2_scene::tf::transfer_scene(
        &[t],
        &ac2_scene::trace::DisplayCache::default(),
        &Status::default(),
        &view,
        &theme,
        Viewport::new(760.0, 520.0),
    );
    assert_eq!(s.legend[0].text, "Meas 1 · ref · STALE 12 s below 350 Hz");
    let mut r = renderer(gpu);
    let img = render_on(gpu, &mut r, &s.scene, 1.0, theme.background);
    golden(name, &img, TEXT);
}

fn stale() -> Status {
    Status {
        frame_age_s: Some(2.4),
        ..Status::default()
    }
}

#[test]
fn transfer_view() {
    transfer_golden(
        "transfer_view",
        ViewState::default(),
        stale(),
        "STALE · 2.4 s",
    );
}

/// The cursor read against its mark on the bump's top: the mark's dashed line in every
/// pane, its plate in a bottom corner of the magnitude view.
#[test]
fn transfer_view_cursor_mark() {
    let view = ViewState {
        cursor_mark_hz: Some(2000.0),
        ..ViewState::default()
    };
    transfer_golden("transfer_view_cursor_mark", view, stale(), "STALE · 2.4 s");
}

/// The cursor values dragged to the bottom-left at 1.5× the text size, the legend to the
/// top-right at 1.25× and the mark's readout to the bottom-right: each plate where it was
/// dropped, grown with its text, inside the plot, with its grip.
#[test]
fn transfer_view_moved_plates() {
    let mut view = ViewState {
        cursor_mark_hz: Some(2000.0),
        ..ViewState::default()
    };
    view.plates.readout.move_to(0.0, 1.0);
    view.plates.readout.set_scale(1.5);
    view.plates.legend.move_to(1.0, 0.0);
    view.plates.legend.set_scale(1.25);
    view.plates.mark.move_to(1.0, 1.0);
    transfer_golden("transfer_view_moved_plates", view, stale(), "STALE · 2.4 s");
}

#[test]
fn transfer_view_coherence_overlay() {
    let mut view = ViewState::default();
    view.tf.coherence_placement = CoherencePlacement::OverlayOnMagnitude;
    // Two banners: the strip grows by a row.
    let status = Status {
        no_delay_estimate: Some(ac2_scene::banner::NoDelayEstimate::NotFound),
        ..stale()
    };
    transfer_golden(
        "transfer_view_coherence_overlay",
        view,
        status,
        "STALE · 2.4 s",
    );
}

/// Headroom advice: an info banner under the delay notice, the cap by the max level said.
#[test]
fn transfer_view_advice() {
    use ac2_scene::advice::{Advice, Stimulus};
    let status = Status {
        no_delay_estimate: Some(ac2_scene::banner::NoDelayEstimate::NotFound),
        advice: Some(Advice::Raise {
            want_db: 18.0,
            coherence: 0.42,
            meas_rms_dbfs: -64.3,
            stimulus: Some(Stimulus {
                level_dbfs: -54.5,
                max_level_dbfs: -50.0,
            }),
            meas_calibrated: false,
        }),
        ..Status::default()
    };
    transfer_golden(
        "transfer_view_advice",
        ViewState::default(),
        status,
        "NO DELAY ESTIMATE",
    );
}

/// The valid-resolution marker of a 1/96-oct curve at 96 kHz: faint shade and dashed edges
/// under the grid and the curves, in every pane, in the dark and the light theme. In the
/// lowest range every other column has no bin of its own: the bins there are points joined
/// by a line across the thinned columns.
#[test]
fn transfer_view_unresolved() {
    use ac2_proto::model::BinRange;
    use ac2_proto::units::Hz;
    // The 1/96 ranges at 96 kHz with the bins of the stages serving them.
    let un: Vec<BinRange> = [
        (19.9, 135.4, 96_000.0 / 98_304.0),
        (203.0, 406.0, 24_000.0 / 8192.0),
        (1625.0, 3250.0, 96_000.0 / 4096.0),
    ]
    .iter()
    .map(|&(lo, hi, bin)| BinRange {
        lo_hz: Hz(lo),
        hi_hz: Hz(hi),
        bin_hz: Hz(bin),
    })
    .collect();
    let mut a = cols(0.0, 0.0);
    for (i, f) in a.freqs.iter().enumerate() {
        if *f < 135.4 && i % 2 == 1 {
            a.validity[i] = ValidityMask::THINNED;
        }
    }
    let mut t = trace(&a, 1, 0, 0.010);
    t.unresolved = Some(ac2_scene::unresolved::Source::Joined(&un));
    for theme in [Theme::dark(), Theme::light()] {
        let name = format!("transfer_view_unresolved_{:?}", theme.name).to_lowercase();
        let Some(gpu) = gpu(&name) else {
            return;
        };
        let view = ViewState {
            cursor_hz: Some(300.0),
            ..ViewState::default()
        };
        let size = Viewport::new(560.0, 360.0);
        let s = ac2_scene::tf::transfer_scene(
            std::slice::from_ref(&t),
            &ac2_scene::trace::DisplayCache::default(),
            &Status::default(),
            &view,
            &theme,
            size,
        );
        assert_eq!(s.unresolved.len(), 3);
        let mut r = renderer(gpu);
        let img = render_on(gpu, &mut r, &s.scene, 1.0, theme.background);
        golden(&name, &img, TEXT);
    }
}

/// An average's range across 8 positions behind its magnitude: faint shade, dashed edges,
/// a gap where one position is below the coherence mask (4–8 kHz) and below 60 Hz, where
/// the curve itself is blanked.
#[test]
fn transfer_view_range_band() {
    use ac2_proto::model::{RangeBand, RangeSpread};
    let name = "transfer_view_range_band";
    let Some(gpu) = gpu(name) else {
        return;
    };
    let a = cols(0.0, 0.0);
    let spread = |f: f64| 1.5 + 4.0 * (f / 8000.0).min(1.0) + 3.0 * (100.0 / f).min(1.0);
    let band = RangeBand {
        lo: a
            .freqs
            .iter()
            .zip(&a.mag)
            .map(|(f, m)| m - (0.7 * spread(*f)) as f32)
            .collect(),
        hi: a
            .freqs
            .iter()
            .zip(&a.mag)
            .map(|(f, m)| m + spread(*f) as f32)
            .collect(),
        coh: a
            .freqs
            .iter()
            .zip(&a.coh)
            .map(|(f, g)| {
                if (4000.0..8000.0).contains(f) {
                    0.3
                } else {
                    *g
                }
            })
            .collect(),
    };
    let mut t = trace(&a, 1, 0, 0.010);
    t.name = "Average of 8".into();
    t.blank_below = Some(0.5);
    t.range = Some(ac2_scene::range_band::Source {
        spread: RangeSpread::of(8),
        band: Some(&band),
    });
    let view = ViewState {
        cursor_hz: Some(1000.0),
        ..ViewState::default()
    };
    let theme = Theme::dark();
    let size = Viewport::new(560.0, 360.0);
    let s = ac2_scene::tf::transfer_scene(
        std::slice::from_ref(&t),
        &ac2_scene::trace::DisplayCache::default(),
        &Status::default(),
        &view,
        &theme,
        size,
    );
    assert_eq!(
        s.legend[0].tags.last().map(String::as_str),
        Some("10–90 % of 8 positions")
    );
    let mut r = renderer(gpu);
    let img = render_on(gpu, &mut r, &s.scene, 1.0, theme.background);
    golden(name, &img, TEXT);
}

/// A live multi-resolution spectrum at 96 kHz: a faint dashed line at each window change,
/// labelled with the window's length at the plot foot, and the shade below what its
/// longest window resolves, in the valid-resolution marker's style.
#[test]
fn spectrum_multires_stitches() {
    spectrum_golden("spectrum_multires_stitches", SpectrumStyle::Line);
}

/// The same spectrum filled: a faint area in the trace colour under the line, down to the
/// plot bottom, with the 1 kHz tone still a spike.
#[test]
fn spectrum_fill() {
    spectrum_golden("spectrum_fill", SpectrumStyle::Fill);
}

/// Peaks tracked on the spectrum with solid plates: the boxes on the curve, the cursor
/// values where the pane puts them, and the peak list dragged to the bottom-left at 1.5×
/// its text size, each plate on the plot's background at full opacity inside its border.
#[test]
fn spectrum_tracked_peaks_solid_plates() {
    let peaks = [
        ac2_scene::spectrum::peaks::Peak {
            freq_hz: 1000.0,
            column: 7 * 48,
            level: -20.0,
        },
        ac2_scene::spectrum::peaks::Peak {
            freq_hz: 100.0,
            column: 7 * 48 - 159,
            level: -60.1,
        },
    ];
    spectrum_golden_with(
        "spectrum_tracked_peaks_solid_plates",
        SpectrumStyle::Line,
        Some(&peaks),
        None,
        |view, theme| {
            view.plates.peaks.move_to(0.0, 1.0);
            view.plates.peaks.set_scale(1.5);
            theme.plate_alpha = ac2_scene::plate::PlateBackground::Solid.alpha();
        },
    );
}

fn spectrum_golden(name: &str, style: SpectrumStyle) {
    spectrum_golden_with(name, style, None, None, |_, _| {});
}

/// A sine fired at 1 kHz with its second and third harmonics standing out of the floor:
/// the harmonics plate in the bottom-left corner over the window labels, clear of the
/// legend and of the marks, each read harmonic's row and its mark on the curve in the
/// order's colour, the unresolved orders one limit row.
#[test]
fn spectrum_harmonics_plate() {
    use ac2_proto::frame::{HarmonicLevel, HarmonicReading, SpecHarmonics};
    use ac2_proto::units::{Db, Hz};
    let order = |order: u8, level: f64, resolved: bool| HarmonicLevel {
        order,
        level: Db(level),
        floor: Db(if resolved { -62.0 } else { level }),
        resolved,
        below: (!resolved).then_some(Db(level)),
    };
    let mut harmonics = vec![order(2, -30.0, true), order(3, -38.0, true)];
    harmonics.extend((4..=10).map(|k| order(k, -58.0 - f64::from(k), false)));
    spectrum_golden_with(
        "spectrum_harmonics_plate",
        SpectrumStyle::Line,
        None,
        Some(SpecHarmonics {
            f0: Hz(1000.0),
            on_bin: true,
            band: ac2_proto::model::FreqRange {
                lo_hz: Hz(20.0),
                hi_hz: Hz(20_000.0),
            },
            reading: HarmonicReading::Read {
                fundamental: -20.0,
                harmonics,
                thd: Some(Db(-29.4)),
                thd_bound: Some(Db(-29.3)),
            },
            lobe_kept: true,
            louder: Vec::new(),
            thd_n: ac2_proto::frame::ThdnReading::Read {
                ratio: Db(-27.1),
                below: None,
                f_fit: Hz(1000.0),
                f_fit_sigma: Hz(1e-6),
                close_in: 0.01,
            },
        }),
        |_, _| {},
    );
}

fn spectrum_golden_with(
    name: &str,
    style: SpectrumStyle,
    tracked: Option<&[ac2_scene::spectrum::peaks::Peak]>,
    harmonics: Option<ac2_proto::frame::SpecHarmonics>,
    adjust: impl FnOnce(&mut ViewState, &mut Theme),
) {
    use ac2_proto::GridDef;
    use ac2_proto::frame::{SpecBand, SpecBands, SpecFrame, SpecMeta};
    use ac2_proto::model::{CalStatus, FreqRange, LevelScale, Resolution, Unresolved, Window};
    use ac2_proto::units::{Hz, WallNs};
    use ac2_scene::spectrum::{SpectrumTrace, spectrum_scene};
    let Some(gpu) = gpu(name) else {
        return;
    };
    let fs = 96_000.0;
    let kappa = 1.0 / (2f64.powf(1.0 / 96.0) - 2f64.powf(-1.0 / 96.0));
    let bands = SpecBands {
        bands: [65_536u32, 32_768, 16_384, 8192, 4096, 2048]
            .iter()
            .zip([8192u32, 4096, 2048, 2048, 2048, 1024])
            .map(|(&n, hop)| SpecBand {
                window: Seconds(f64::from(n) / fs),
                hop: Seconds(f64::from(hop) / fs),
                sole: Hz(2.0 * kappa * fs / f64::from(n)),
                age: Some(Seconds(0.0)),
            })
            .collect(),
        unresolved: Unresolved {
            resolution: Resolution::FortyEighth,
            ranges: vec![FreqRange {
                lo_hz: Hz(7.8125),
                hi_hz: Hz(101.5),
            }],
        },
    };
    let grid = GridDef::Log {
        ppo: 48,
        k_min: -7 * 48,
        k_max: 263,
    };
    let freqs = grid.centres();
    let edges = grid.edges();
    // Pink-like noise floor with a sine at 1 kHz, and its second and third harmonics when
    // a reading of them is shown.
    let tones: &[(f64, f32)] = if harmonics.is_some() {
        &[(1000.0, -20.0), (2000.0, -50.0), (3000.0, -58.0)]
    } else {
        &[(1000.0, -20.0)]
    };
    let level = freqs
        .iter()
        .map(|&f| {
            let floor = -70.0 - 3.0 * (f / 1000.0).log2() as f32;
            tones
                .iter()
                .find(|(hz, _)| (f / hz).log2().abs() < 0.5 / 48.0)
                .map_or(floor, |(_, l)| *l)
        })
        .collect();
    let spec = SpecFrame {
        meas: MeasId(1),
        meta: SpecMeta {
            centres: Vec::new(),
            peaks: None,
            window: Window::Hann,
            scale: LevelScale::Dbfs,
            level: ac2_proto::model::SpecLevel::Tone,
            cal: CalStatus::Uncalibrated,
            mic_curve: false,
            mic_range: None,
            smoothing: None,
            math: None,
            bands: Some(Box::new(bands)),
            harmonics: harmonics.map(Box::new),
            no_tone: None,
            noise: None,
        },
        level,
    };
    let mut t = SpectrumTrace::spectrum(
        &spec,
        ac2_scene::spectrum::LiveMeta {
            captured: WallNs(0),
            curve: None,
            freqs: &freqs,
            edges: &edges,
            name: "Main L".into(),
            color: Theme::dark().trace_color(0),
            freshness: Freshness::from_age(0.0),
        },
    );
    let mut theme = Theme::dark();
    t.style = style;
    t.tracked = tracked.map(|max| ac2_scene::spectrum::peaks::Tracked { max, min: &[] });
    let mut view = ViewState {
        cursor_hz: Some(1000.0),
        ..ViewState::default()
    };
    adjust(&mut view, &mut theme);
    let size = Viewport::new(560.0, 360.0);
    let s = spectrum_scene(
        std::slice::from_ref(&t),
        &Status::default(),
        &view,
        &theme,
        size,
    );
    assert_eq!(s.stitches.len(), 6);
    let mut r = renderer(gpu);
    let img = render_on(gpu, &mut r, &s.scene, 1.0, theme.background);
    golden(name, &img, TEXT);
}

/// The SPL pane's Leq columns over the history strip looked back at, its cursor placed:
/// the line in the cursor's colour as on every plot, and its values (the bucket's time,
/// a row per window in its colour, red where over) on the cursor values' plate under the
/// strip's caption; the strip's axis titled with the meter's unit.
#[test]
fn leq_strip_cursor_on_the_readout_plate() {
    use ac2_proto::frame::{LeqFlags, LeqFrame, LeqMeta};
    use ac2_proto::model::{CalBasis, CalStatus, LeqConfig, LevelScale, SplHistory};
    use ac2_proto::units::{DbSpl, WallNs};
    use ac2_scene::leq::{LeqHistory, LeqStripView, LeqView, StripSpan, leq_scene, leq_tiles};
    use ac2_scene::view::{LeqLayout, LeqStyle, PlotChrome};
    let Some(gpu) = gpu("leq_strip_cursor_on_the_readout_plate") else {
        return;
    };
    let cfg = LeqConfig::default_windows(ac2_proto::model::Weighting::A);
    let n = cfg.windows.len();
    let judged = LeqFlags::LIMIT.with(LeqFlags::JUDGED);
    let frame = LeqFrame {
        meas: MeasId(4),
        meta: LeqMeta {
            scale: LevelScale::DbSpl,
            cal: CalStatus::Verified {
                calibrated_at: WallNs(1),
                basis: CalBasis::Acoustic {
                    calibrator_level: DbSpl(94.0),
                },
            },
            mic_curve: false,
            horizon: Seconds(60.0),
            logged: 3600,
            run: None,
            lcpeak: None,
            lafmax: None,
            position: None,
        },
        leq: vec![96.0; n],
        elapsed: cfg.windows.iter().map(|w| w.duration.0 as f32).collect(),
        measured: cfg.windows.iter().map(|w| w.duration.0 as f32).collect(),
        allowed: vec![f32::NAN; n],
        recover: vec![f32::NAN; n],
        least: vec![96.0; n],
        over_in: vec![f32::NAN; n],
        flags: cfg
            .windows
            .iter()
            .map(|w| {
                if w.limit.is_some() {
                    judged
                } else {
                    LeqFlags::NONE
                }
            })
            .collect(),
    };
    // 30 one-minute buckets ending 17:10 UTC; the first window over in the 8th to 12th.
    let end_s: u64 = 1_791_046_920 + 480;
    let at: Vec<WallNs> = (0..30u64)
        .map(|k| WallNs((end_s - (29 - k) * 60) * 1_000_000_000))
        .collect();
    let level = |i: usize, k: usize| 92.0 + i as f32 * 1.5 + 6.0 * (k as f32 / 5.0).sin();
    let over = |i: usize, k: usize| i == 0 && (7..12).contains(&k);
    let log = SplHistory {
        meas: MeasId(4),
        windows: cfg.windows.clone(),
        scale: LevelScale::DbSpl,
        step_s: 60,
        first_second: Some(0),
        last_second: Some(86_399),
        log_start: Some(WallNs((end_s - 86_400) * 1_000_000_000)),
        log_until: Some(WallNs(end_s * 1_000_000_000)),
        second: (0..30u64).map(|k| 86_399 - (29 - k) * 60).collect(),
        at,
        leq: (0..n)
            .map(|i| (0..30).map(|k| level(i, k)).collect())
            .collect(),
        over: (0..n)
            .map(|i| (0..30).map(|k| over(i, k)).collect())
            .collect(),
    };
    let span = LeqHistory::from_span(&log);
    let live = LeqHistory::default();
    let (from, to) = ((end_s - 30 * 60) as f64, end_s as f64);
    let view = LeqView {
        meter: "FOH SPL".into(),
        cal: "M30 · cal 3 h ago".into(),
        cfg: &cfg,
        tiles: leq_tiles(&cfg, &frame),
        history: Some(&live),
        stale: None,
        scale: LevelScale::DbSpl,
        layout: LeqLayout {
            style: LeqStyle::Columns,
            history: true,
        },
        run: None,
        stage: false,
        chrome: PlotChrome::Full,
        strip: LeqStripView {
            span: StripSpan {
                span: Some((from, to)),
                utc_offset_s: 0,
            },
            points: Some(&span),
            cursor: Some(from + 9.5 * 60.0),
            live_key: Some("Home".into()),
            ..Default::default()
        },
        shared: None,
    };
    let theme = Theme::dark();
    let s = leq_scene(
        &view,
        &Status::default(),
        &theme,
        Viewport::new(760.0, 520.0),
    );
    assert!(s.readout_box.is_some(), "the cursor values' plate");
    let mut r = renderer(gpu);
    let img = render_on(gpu, &mut r, &s.scene, 1.0, theme.background);
    golden("leq_strip_cursor_on_the_readout_plate", &img, TEXT);
}
