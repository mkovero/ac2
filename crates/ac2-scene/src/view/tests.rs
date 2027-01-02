/// The plot steps full → no grid → traces only and wraps; each step names itself.
#[test]
fn plot_chrome_cycle_wraps() {
    let mut c = PlotChrome::default();
    assert_eq!(c, PlotChrome::Full);
    let mut seen = Vec::new();
    for _ in 0..3 {
        seen.push((c.name(), c.grid(), c.labels(), c.cursor()));
        c = c.next();
    }
    assert_eq!(c, PlotChrome::Full);
    assert_eq!(
        seen,
        [
            ("grid, labels and cursor", true, true, true),
            ("no grid or resolution marks", false, true, true),
            ("traces only", false, false, false),
        ]
    );
}

/// Traces only takes the legend and the caption with the rest; only on the stage does the
/// picture also take the room around it.
#[test]
fn traces_only_is_the_picture_alone() {
    let all = [PlotChrome::Full, PlotChrome::NoGrid, PlotChrome::Bare];
    let said: Vec<_> = all
        .iter()
        .map(|c| (c.legend(), c.caption(), c.naked(false), c.naked(true)))
        .collect();
    assert_eq!(
        said,
        [
            (true, true, false, false),
            (true, true, false, false),
            (false, false, false, true),
        ]
    );
    let stage = ViewState {
        chrome: PlotChrome::Bare,
        stage: true,
        ..ViewState::default()
    };
    assert!(stage.naked());
    assert!(
        !ViewState {
            stage: false,
            ..stage
        }
        .naked()
    );
    assert!(
        !ViewState {
            chrome: PlotChrome::NoGrid,
            ..stage
        }
        .naked()
    );
}

/// The time axis of an IR: zoom keeps the time under the pointer, never narrower than a
/// few samples; pan and zoom out stop one IR length outside it.
#[test]
fn ir_time_axis_bounds() {
    // 48 kHz from −1 ms, 4801 samples: −1 … 99 ms.
    let e = IrExtent::of(-0.001, 1.0 / 48_000.0, 4801);
    assert!(close(e.full.lo, -1.0) && close(e.full.hi, 99.0), "{e:?}");
    let b = e.bounds();
    assert_eq!(b.limits, Range::new(-101.0, 199.0));
    let z = b.zoom(e.full, 9.0, 4.0);
    assert!(close(z.span(), 25.0));
    assert!(close((9.0 - z.lo) / z.span(), 0.1));
    // Never narrower than four samples.
    let z = b.zoom(e.full, 0.0, 1e12);
    assert!(close(z.span(), 4.0 / 48.0), "{z:?}");
    // Out and away: the limits hold.
    assert_eq!(b.zoom(e.full, 0.0, 1e-9), b.limits);
    assert_eq!(b.pan(e.full, 1e6), Range::new(99.0, 199.0));
    assert_eq!(b.pan(e.full, -1e6), Range::new(-101.0, -1.0));
    // The nearest sample, clamped to the IR.
    assert_eq!(e.nearest(0.0), Some(48));
    assert_eq!(e.nearest(-50.0), Some(0));
    assert_eq!(e.nearest(1e9), Some(4800));
    assert_eq!(e.nearest(f64::NAN), None);
    assert!(close(e.snap(0.03).expect("snapped"), 1.0 / 48.0));
    // Cursor steps: a sample zoomed in, a hundredth of the span in whole samples out.
    assert!(close(e.cursor_step(Range::new(0.0, 0.1)), 1.0 / 48.0));
    assert!(close(e.cursor_step(e.full), 48.0 / 48.0));
    // A single sample has no span: an axis around zero to draw on.
    assert_eq!(IrExtent::of(0.0, 0.001, 1).full, Range::new(-1.0, 1.0));
}

/// The linear amplitude axis keeps a sign-symmetric picture's centre under the pointer
/// and stays inside ±100 FS.
/// An IR longer than half the time a layout keeps: its navigation stops at that limit, and
/// the widest range it reaches is one the layout's check accepts.
#[test]
fn a_long_ir_navigates_only_as_far_as_a_layout_keeps() {
    use ac2_proto::model::layout::{IR_TIME_LIMIT_MS, PaneDisplay};
    let lim = IR_TIME_LIMIT_MS;
    // 1 kHz from 0, reaching 0.75 of the limit: one length past it would exceed it.
    let n = (0.75 * lim) as usize + 1;
    let e = IrExtent::of(0.0, 0.001, n);
    let b = e.bounds();
    assert_eq!(b.limits, Range::new(-0.75 * lim, lim));
    let widest = b.zoom(e.full, 0.0, 1e-9);
    let mut d = PaneDisplay::default();
    d.ir_axes.time_ms = Some(ac2_proto::model::layout::AxisSpan {
        lo: widest.lo,
        hi: widest.hi,
    });
    assert!(d.check().is_ok(), "{widest:?}");
}

#[test]
fn ir_amplitude_axis_bounds() {
    let b = IR_AMPLITUDE_BOUNDS;
    let r = Range::new(-0.55, 0.55);
    let z = b.zoom(r, 0.0, 2.0);
    assert!(close(z.lo, -0.275) && close(z.hi, 0.275), "{z:?}");
    assert!(close(b.pan(r, 0.1).lo, -0.45));
    assert_eq!(b.zoom(r, 0.0, 1e-9), Range::new(-100.0, 100.0));
    assert!(close(b.zoom(r, 0.0, 1e12).span(), IR_AMPLITUDE_MIN_SPAN));
}

/// dBFS and dB SPL keep their own level ranges: a calibrated spectrum starts on a
/// dB SPL-sized axis, and zooming one scale leaves the other as it was.
#[test]
fn spectrum_level_range_per_scale() {
    use ac2_proto::model::LevelScale;
    let mut v = SpectrumView::default();
    assert_eq!(v.range(LevelScale::Dbfs), Range::new(-100.0, 0.0));
    assert_eq!(v.range(LevelScale::DbSpl), Range::new(20.0, 120.0));
    *v.range_mut(LevelScale::DbSpl) = Range::new(40.0, 100.0);
    assert_eq!(v.range(LevelScale::Dbfs), Range::new(-100.0, 0.0));
    assert_eq!(v.range(LevelScale::DbSpl), Range::new(40.0, 100.0));
}

use super::*;

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9 * a.abs().max(b.abs())
}

#[test]
fn zoom_keeps_the_anchor() {
    let r = FreqRange::default().zoom(1000.0, 2.0);
    // 1 kHz sits at the same fraction of the log axis before and after.
    let t = |r: FreqRange| (1000f64.ln() - r.lo.ln()) / (r.hi.ln() - r.lo.ln());
    assert!((t(r) - t(FreqRange::default())).abs() < 1e-12);
    assert!(close(r.hi / r.lo, 1000f64.sqrt()));
}

/// Every view chain: next walks every view once and wraps, prev undoes next.
#[test]
fn view_chains_wrap_both_ways() {
    let mut v = SweepMode::Response;
    let mut seen = vec![];
    for _ in 0..SweepMode::ALL.len() {
        seen.push(v);
        assert_eq!(v.next(true).prev(true), v);
        v = v.next(true);
    }
    assert_eq!(
        (v, seen.as_slice()),
        (SweepMode::Response, &SweepMode::ALL[..])
    );
    assert_eq!(SweepMode::Response.prev(true), SweepMode::Room);
    // Without a mic the room parameters are not offered: ETC wraps to the response.
    assert_eq!(SweepMode::Ir(IrMode::Etc).next(false), SweepMode::Response);
    assert_eq!(SweepMode::Response.prev(false), SweepMode::Ir(IrMode::Etc));
    // G: curve → spectrograph → 3D → curve, one view at a time; Shift+G the other way.
    let forward: Vec<_> = std::iter::successors(Some(SpectrumMode::Spectrum), |m| {
        Some(m.next(true)).filter(|n| *n != SpectrumMode::Spectrum)
    })
    .collect();
    assert_eq!(
        forward,
        [
            SpectrumMode::Spectrum,
            SpectrumMode::Spectrograph,
            SpectrumMode::Spectrograph3d
        ]
    );
    let back: Vec<_> = std::iter::successors(Some(SpectrumMode::Spectrum), |m| {
        Some(m.prev(true)).filter(|n| *n != SpectrumMode::Spectrum)
    })
    .collect();
    assert_eq!(
        back,
        [
            SpectrumMode::Spectrum,
            SpectrumMode::Spectrograph3d,
            SpectrumMode::Spectrograph
        ]
    );
    for m in forward {
        assert_eq!(m.next(true).prev(true), m);
    }
    // A GPU without the 3D view: the chain is two views, and a layout that named the 3D
    // view steps on as from the spectrograph it is drawn as.
    for m in [SpectrumMode::Spectrum, SpectrumMode::Spectrograph] {
        assert_eq!(m.next(false).prev(false), m);
        assert_ne!(m.next(false), SpectrumMode::Spectrograph3d);
        assert_ne!(m.prev(false), SpectrumMode::Spectrograph3d);
    }
    assert_eq!(
        SpectrumMode::Spectrograph3d.next(false),
        SpectrumMode::Spectrum
    );
    assert_eq!(
        SpectrumMode::Spectrograph3d.prev(false),
        SpectrumMode::Spectrum
    );
    for bands in [false, true] {
        let modes: &[SplMode] = if bands {
            &[
                SplMode::Meter,
                SplMode::Leq,
                SplMode::MeterLeq,
                SplMode::Bands,
            ]
        } else {
            &[SplMode::Meter, SplMode::Leq, SplMode::MeterLeq]
        };
        for m in modes {
            assert_eq!(m.next(bands).prev(bands), *m, "{m:?} {bands}");
        }
    }
    assert_eq!(SplMode::Meter.prev(true), SplMode::Bands);
    assert_eq!(SplMode::Meter.prev(false), SplMode::MeterLeq);
}

/// A range above a stream's Nyquist frequency ends there: the bottom stays, unless the cut
/// would leave less than the narrowest span. One already under it is kept as it is.
#[test]
fn a_range_is_cut_at_a_streams_nyquist() {
    let r = FreqRange {
        lo: 20.0,
        hi: 48_000.0,
    };
    assert_eq!(
        r.below(24_000.0),
        FreqRange {
            lo: 20.0,
            hi: 24_000.0
        }
    );
    assert_eq!(FreqRange::default().below(24_000.0), FreqRange::default());
    let high = FreqRange {
        lo: 30_000.0,
        hi: 40_000.0,
    };
    let c = high.below(24_000.0);
    assert!(
        close(c.hi, 24_000.0) && close(c.hi / c.lo, FREQ_MIN_RATIO),
        "{c:?}"
    );
}

#[test]
fn zoom_and_pan_are_clamped() {
    let r = FreqRange::default().zoom(1000.0, 1e9);
    assert!(close(r.hi / r.lo, FREQ_MIN_RATIO));
    let r = FreqRange::default().zoom(1000.0, 1e-9);
    assert!(close(r.lo, FREQ_LIMIT_LO) && close(r.hi, FREQ_LIMIT_HI));
    let r = FreqRange::default().pan(20.0);
    assert!(close(r.hi, FREQ_LIMIT_HI));
    assert!(close(r.hi / r.lo, 1000.0));
    let r = FreqRange::default().pan(1.0);
    assert!(close(r.lo, 40.0) && close(r.hi, 40_000.0));
}

#[test]
fn level_zoom_keeps_the_anchor_and_limits() {
    let r = Range::new(-100.0, 0.0);
    let z = level::zoom(r, -80.0, 2.0);
    assert!(close(z.span(), 50.0));
    // −80 dB stays a fifth of the way up.
    assert!(close((-80.0 - z.lo) / z.span(), 0.2));
    let back = level::zoom(z, -80.0, 0.5);
    assert!(
        close(back.lo, r.lo) && close(back.hi + 1.0, r.hi + 1.0),
        "{back:?}"
    );
    // The narrowest span and the limits hold however far it goes.
    let z = level::zoom(r, -50.0, 1e9);
    assert!(close(z.span(), LEVEL_MIN_SPAN));
    let z = level::zoom(r, -50.0, 1e-9);
    assert_eq!(z, Range::new(LEVEL_LIMIT_LO, LEVEL_LIMIT_HI));
    // Nonsense leaves it alone.
    assert_eq!(level::zoom(r, f64::NAN, 2.0), r);
    assert_eq!(level::zoom(r, -50.0, 0.0), r);
}

#[test]
fn level_pan_steps_on_round_values() {
    let r = Range::new(-100.0, 0.0);
    assert_eq!(level::pan_step(r), 10.0);
    assert_eq!(level::pan_step(Range::new(-30.0, 30.0)), 10.0);
    assert_eq!(level::pan_step(Range::new(-12.0, 0.0)), 2.0);
    assert!(close(level::pan_step(Range::new(-1.0, 0.0)), 0.1));
    assert_eq!(level::pan(r, -40.0), Range::new(-140.0, -40.0));
    // Against a limit the span stays.
    assert_eq!(level::pan(r, -1000.0), Range::new(-300.0, -200.0));
    assert_eq!(level::pan(r, 1000.0), Range::new(200.0, 300.0));
}

#[test]
fn level_fit_frames_low_signals() {
    // A spectrum of very low levels: noise near −135 dBFS, a tone at −82 dBFS, and a few
    // empty bins far below that a fit must not stretch to.
    let mut v: Vec<f64> = (0..2000).map(|i| -135.0 + f64::from(i % 7)).collect();
    v.push(-82.0);
    v.extend([-300.0, f64::NEG_INFINITY, f64::NAN, -280.0]);
    let r = level::fit(v).expect("finite values");
    assert!(r.lo <= -135.0 && r.lo >= -150.0, "{r:?}");
    assert!(r.hi >= -82.0 && r.hi <= -70.0, "{r:?}");
    // On the grid: whole multiples of the step it picked (5 dB here).
    assert_eq!((r.lo % 5.0, r.hi % 5.0), (0.0, 0.0), "{r:?}");
    // A flat trace still gets a few dB.
    let r = level::fit([3.0; 10]).expect("finite");
    assert!(
        r.span() >= LEVEL_FIT_MIN_SPAN && r.lo < 3.0 && r.hi > 3.0,
        "{r:?}"
    );
    assert_eq!(level::fit([f64::NAN]), None);
    assert_eq!(level::fit(std::iter::empty()), None);
}

/// An automatic range frames again only when the curve's peak rose clearly above it or
/// the whole curve fell below it; a fresh fit never counts as left.
#[test]
fn level_left_is_the_peak_off_the_plot() {
    let r = Range::new(-40.0, 0.0);
    assert!(!level::left(r, [-30.0, 2.0, -90.0]));
    assert!(!level::left(r, [5.9, f64::NAN]));
    assert!(level::left(r, [-30.0, 6.5]));
    assert!(level::left(r, [-45.0, -60.0]));
    assert!(!level::left(r, [f64::NAN, f64::NEG_INFINITY]));
    let v = [-75.0, -50.0, -48.0, -90.0];
    let fit = level::fit(v).expect("finite");
    assert!(!level::left(fit, v));
}

/// Squeezed: low on the axis with much room above it. Never on a narrow range, nor one just
/// framed, a flat curve's included.
#[test]
fn level_squeezed_is_the_peak_low_under_much_empty_room() {
    let silent = Range::new(-20.0, 140.0);
    assert!(level::squeezed(silent, [-3.0, -32.0, f64::NAN]));
    assert!(!level::squeezed(silent, [40.0, -32.0]));
    assert!(!level::squeezed(silent, [f64::NAN, f64::INFINITY]));
    assert!(!level::squeezed(Range::new(-15.0, 5.0), [-14.0]));
    for v in [
        vec![3.0; 10],
        vec![-75.0, -50.0, -48.0, -90.0],
        vec![125.0, -5.0],
    ] {
        let fit = level::fit(v.clone()).expect("finite");
        assert!(!level::squeezed(fit, v.clone()), "{fit:?} {v:?}");
    }
}

#[test]
fn level_ticks_are_readable_at_any_span() {
    use crate::axis::{Steps, axis_with_density};
    let labels = |r: Range| {
        axis_with_density(r, 200.0, 0.0, "dB", Steps::Decimal, 200.0)
            .labels()
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    // A 1 dB span: tenths, with a decimal.
    let l = labels(Range::new(-1.0, 0.0));
    assert!(l.contains(&"\u{2212}0.4".to_owned()), "{l:?}");
    assert!((4..=9).contains(&l.len()), "{l:?}");
    // Very low levels: whole dB at a round step.
    let l = labels(Range::new(-145.0, -75.0));
    assert!(l.contains(&"\u{2212}100".to_owned()), "{l:?}");
    assert!(l.iter().all(|s| !s.contains('.')), "{l:?}");
    // The whole limit span: a few labels, hundreds apart.
    let l = labels(Range::new(LEVEL_LIMIT_LO, LEVEL_LIMIT_HI));
    assert!(l.contains(&"0".to_owned()) && l.len() <= 8, "{l:?}");
}

/// Home is the audio band up to 48 kHz sessions, and runs to Nyquist above.
#[test]
fn home_range_by_rate() {
    let hi = |r| FreqRange::home(r).hi;
    assert_eq!(hi(None), 20_000.0);
    assert_eq!(hi(Some(44_100)), 20_000.0);
    assert_eq!(hi(Some(48_000)), 20_000.0);
    assert_eq!(hi(Some(88_200)), 44_100.0);
    assert_eq!(hi(Some(96_000)), 48_000.0);
    assert_eq!(hi(Some(192_000)), 96_000.0);
    assert_eq!(hi(Some(768_000)), FREQ_LIMIT_HI);
    assert_eq!(FreqRange::home(Some(96_000)).lo, 20.0);
}
