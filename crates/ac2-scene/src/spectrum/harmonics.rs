//! The harmonics plate: what a live spectrum reads of the generator's sine — the
//! fundamental, each harmonic re it, THD and THD+N in their band — and the marks of those
//! harmonics on the curve; without a sine, the spectrum's level over the audio band. Orders are named and coloured, and ratios written, as the sweep's distortion
//! view has them ([`crate::distortion`]).

use super::*;
use crate::distortion::{Reading, order_color, order_name, percent_text, reading_text};
use crate::plate::{Metrics, PlateBox, PlateKind, PlatePlace};
use crate::view::DistortionUnit;
use ac2_proto::frame::{
    HarmonicLevel, HarmonicReading, HarmonicUnreadable, NoTone, NoiseReading, SpecHarmonics,
    SpecNoise, ThdnReading, ThdnUnreadable, Unsteady,
};

/// The lowest ratio the plate writes, dB re the fundamental. A sample path of 24-bit
/// mantissas rounds near −144 dB re full scale and the longest FFT spreads that over
/// some 50 dB more of bins, so nothing measured lies below about −200 dB: a ratio under
/// it (down to the wire's `HARMONIC_DB_MIN`, a power of exactly zero) only says the
/// arithmetic found nothing, and reads as below this limit.
pub const RATIO_DB_MIN: f64 = -200.0;

/// THD+N reads as *mostly beside the sine* when more than this share of the residual lies
/// within ±4 bins of it: wander or modulation of the sine itself, which the figure counts
/// but distortion and broadband noise do not explain.
pub const CLOSE_IN_SHARE: f64 = 0.5;

/// One live curve's reading of the sine as listed and marked.
#[derive(Clone, Debug, PartialEq)]
pub struct SpectrumHarmonics {
    /// The curve.
    pub name: String,
    /// Its rows on the plate, each with the order it is about (0: none, drawn as text).
    pub rows: Vec<HarmonicRow>,
    /// The fundamental and each resolved harmonic where it is on the curve; empty at
    /// *traces only* and without a level axis.
    pub marks: Vec<HarmonicMark>,
    /// What the fit found of the sine, for the plate's hover; `None` without a fit.
    pub note: Option<String>,
}

/// A row of the plate.
#[derive(Clone, Debug, PartialEq)]
pub struct HarmonicRow {
    pub text: String,
    /// The order a row of one read harmonic is about (its mark's colour); `None` for
    /// every other row.
    pub order: Option<u8>,
    /// The row has no value now (the sine is not read): it keeps its place, drawn dim.
    pub absent: bool,
}

/// A harmonic's mark on the curve.
#[derive(Clone, Debug, PartialEq)]
pub struct HarmonicMark {
    pub order: u8,
    pub freq_hz: f64,
    /// The point of the curve it sits on, logical pixels.
    pub at: [f32; 2],
    /// `H2`.
    pub label: String,
}

fn row(text: String) -> HarmonicRow {
    HarmonicRow {
        text,
        order: None,
        absent: false,
    }
}

/// The row of `name` while the sine is not read.
fn absent(name: &str, order: Option<u8>) -> HarmonicRow {
    HarmonicRow {
        text: format!("{name}  {}", format::NO_VALUE),
        order,
        absent: true,
    }
}

/// The highest harmonic a spectrum's reading lists.
const MAX_ORDER: u8 = 10;

/// `sine 999.02 Hz · on bin`: the frequency fine enough to tell a sine snapped to a bin
/// from the one asked for.
pub fn sine_line(h: &SpecHarmonics) -> String {
    format!(
        "sine {} · {}",
        format::freq_exact(h.f0.0),
        if h.on_bin { "on bin" } else { "between bins" }
    )
}

/// What a spectrum without a reading says: the daemon reads a spectrum only while the
/// generator fires a sine.
pub const NO_SINE_TEXT: &str = "not read: the generator is not firing a sine";

/// What a spectrum says when several sines fire and none is its own or on the loopback:
/// which one its input hears is not known.
pub const SEVERAL_TONES_TEXT: &str = "not read: several tones playing";

/// The plate's row for `why` no sine is read although sines fire.
pub fn no_tone_text(why: NoTone) -> &'static str {
    match why {
        NoTone::SeveralTones => SEVERAL_TONES_TEXT,
    }
}

/// Why a spectrum has no reading, in words.
pub fn unreadable_text(r: HarmonicUnreadable) -> &'static str {
    match r {
        HarmonicUnreadable::RectangularOffBin => {
            "not read: a rectangular window needs the sine on a bin"
        }
        HarmonicUnreadable::TooLow => "not read: the sine is too low for this FFT length",
        HarmonicUnreadable::OutOfBand => "not read: the sine is above this spectrum's range",
        HarmonicUnreadable::NoFundamental => "not read: no sine on this input",
    }
}

/// A ratio re the fundamental as a reading: a level, or a limit when `limit` or below
/// what can be measured at all ([`RATIO_DB_MIN`]).
fn ratio(db: f64, limit: bool) -> Reading {
    if limit || db < RATIO_DB_MIN {
        Reading::BelowFloor(db.max(RATIO_DB_MIN))
    } else {
        Reading::Level(db)
    }
}

fn ratio_text(db: f64, limit: bool) -> String {
    reading_text(ratio(db, limit), DistortionUnit::Db)
}

/// `−95.1 dB · 0.00176 %`; a limit in dB alone, as a percentage of a limit would read as
/// a measured share.
fn ratio_both(db: f64) -> String {
    match ratio(db, false) {
        Reading::Level(v) => format!("{} · {}", ratio_text(v, false), percent_text(v)),
        _ => ratio_text(db, false),
    }
}

/// What an unresolved harmonic is below: the larger of its level and its floor, as the
/// daemon's distortion limit counts it.
fn limit_of(h: &HarmonicLevel) -> f64 {
    h.level.0.max(h.floor.0)
}

/// `20 Hz–20 kHz`: the band THD and THD+N are summed in.
pub fn band_text(h: &SpecHarmonics) -> String {
    format!(
        "{}–{}",
        format::freq_edge(h.band.lo_hz.0),
        format::freq_edge(h.band.hi_hz.0)
    )
}

/// A fitted frequency, to the hundredth of a hertz: `1000.40 Hz`.
fn fitted(hz: f64) -> String {
    format!("{} Hz", format::fixed(hz, 2))
}

/// The THD row of a reading, in `band`.
fn thd_row(thd: Option<f64>, bound: Option<f64>, band: &str) -> HarmonicRow {
    match (thd, bound) {
        (Some(thd), _) => row(format!("THD  {}  ({band})", ratio_both(thd))),
        (None, Some(bound)) => row(format!("THD  {}  ({band})", ratio_text(bound, true))),
        (None, None) => HarmonicRow {
            text: format!("THD  {} · no harmonic in band", format::NO_VALUE),
            order: None,
            absent: true,
        },
    }
}

/// The THD+N row: the fit's figure in `band`, or why there is none.
pub fn thdn_row(h: &SpecHarmonics, band: &str) -> HarmonicRow {
    let why = match h.thd_n {
        ThdnReading::Read {
            ratio, close_in, ..
        } => {
            let beside = if close_in > CLOSE_IN_SHARE {
                " · mostly beside the sine"
            } else {
                ""
            };
            return row(format!("THD+N  {}  ({band}){beside}", ratio_both(ratio.0)));
        }
        ThdnReading::Unreadable { reason } => match reason {
            ThdnUnreadable::NotSteady { f_fit, why } => format!(
                "sine at {} · {}",
                fitted(f_fit.0),
                match why {
                    Unsteady::FrequencyMoving => "frequency moving",
                    Unsteady::LevelMoving => "level moving",
                    Unsteady::Sweeping => "sweeping",
                }
            ),
            ThdnUnreadable::OffNominal { f_fit } => format!(
                "sine at {} · not the generator's {}",
                fitted(f_fit.0),
                format::freq_exact(h.f0.0)
            ),
            ThdnUnreadable::Settling => "settling".to_owned(),
            ThdnUnreadable::NoSine => {
                format!("no {} sine on this input", format::freq_exact(h.f0.0))
            }
            ThdnUnreadable::TooFewCycles => "fundamental too low for this FFT length".to_owned(),
            // Within the band it is the guard against the sine's own image beyond fs/2.
            ThdnUnreadable::OutOfBand if h.f0.0 >= h.band.lo_hz.0 && h.f0.0 <= h.band.hi_hz.0 => {
                "sine too near half the sample rate".to_owned()
            }
            ThdnUnreadable::OutOfBand => format!("sine outside {band}"),
        },
    };
    HarmonicRow {
        text: format!("THD+N  {} · {why}", format::NO_VALUE),
        order: None,
        absent: true,
    }
}

/// What the fit found of the sine, for the hover: where it is, its offset from the
/// generator's frequency when that exceeds three times its own spread (a smaller offset
/// says nothing), and the share of the residual beside it. `None` without a fitted sine.
pub fn fit_note(h: &SpecHarmonics) -> Option<String> {
    /// What the fit's f64 phase leaves of the frequency, relative.
    const FIT_ARITHMETIC: f64 = 1e-11;
    let (f, sigma, close_in) = match h.thd_n {
        ThdnReading::Read {
            f_fit,
            f_fit_sigma,
            close_in,
            ..
        } => (f_fit.0, Some(f_fit_sigma.0), Some(close_in)),
        ThdnReading::Unreadable {
            reason: ThdnUnreadable::NotSteady { f_fit, .. } | ThdnUnreadable::OffNominal { f_fit },
        } => (f_fit.0, None, None),
        ThdnReading::Unreadable { .. } => return None,
    };
    let mut out = format!("sine fitted at {} Hz", format::fixed(f, 4));
    let off = f - h.f0.0;
    let ppm = off / h.f0.0 * 1e6;
    let decimals = if ppm.abs() >= 1.0 { 1 } else { 3 };
    // Without a stated spread (a sine that did not hold still) the offset is told as
    // found: the row already says the reading is not settled. With one, it is told beyond
    // three times it and the fit's arithmetic (10⁻¹¹ of the frequency); an offset that
    // rounds to nothing is never told.
    let beyond = sigma.is_none_or(|s| off.abs() > 3.0 * s + FIT_ARITHMETIC * h.f0.0);
    if beyond && format::fixed(ppm.abs(), decimals) != format::fixed(0.0, decimals) {
        out.push_str(&format!(
            " · {} ppm from {}",
            format::signed(ppm, decimals),
            format::freq_exact(h.f0.0)
        ));
    }
    if let Some(c) = close_in {
        out.push_str(&format!(
            " · {} % of the residual beside the sine",
            format::fixed(100.0 * c, 0)
        ));
    }
    Some(out)
}

/// The hover note of every curve's fit, each named when there are several.
pub fn fit_notes(list: &[SpectrumHarmonics]) -> Option<String> {
    let several = list.len() > 1;
    let lines: Vec<String> = list
        .iter()
        .filter_map(|h| {
            let n = h.note.as_ref()?;
            Some(if several {
                format!("{}: {n}", h.name)
            } else {
                n.clone()
            })
        })
        .collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// The rows a reading of the sine has, each at its place without a value, under `head`:
/// a sine that is read in one frame and not in the next must not fold the plate away
/// under the eye. A reading lists the harmonics the spectrum reaches.
fn placeholder(h: &SpecHarmonics, head: &str, top_hz: f64, thd: HarmonicRow) -> Vec<HarmonicRow> {
    let mut out = vec![row(format!("sine {} · {head}", format::freq_exact(h.f0.0)))];
    out.push(absent(&order_name(1), Some(1)));
    out.extend(
        (2..=MAX_ORDER)
            .take_while(|&k| f64::from(k) * h.f0.0 < top_hz)
            .map(|k| absent(&order_name(k), Some(k))),
    );
    out.push(thd);
    out
}

/// The plate's rows for one curve's reading `h`, its fundamental in `scale`; `top_hz`
/// is the spectrum's highest frequency. THD+N is read apart from the harmonics, so its
/// row stands whatever they read.
pub fn rows(h: &SpecHarmonics, scale: LevelScale, top_hz: f64) -> Vec<HarmonicRow> {
    let band = band_text(h);
    let mut out = match &h.reading {
        HarmonicReading::Unreadable { reason } => {
            placeholder(h, unreadable_text(*reason), top_hz, absent("THD", None))
        }
        HarmonicReading::Settling => placeholder(
            h,
            "settling",
            top_hz,
            HarmonicRow {
                text: format!("THD  {} · settling", format::NO_VALUE),
                order: None,
                absent: true,
            },
        ),
        HarmonicReading::Read {
            fundamental,
            harmonics,
            thd,
            thd_bound,
        } => {
            let mut out = vec![row(sine_line(h))];
            // The fundamental as the spectrum's cursor reads a tone there.
            out.push(HarmonicRow {
                text: crate::readout::row(&[
                    order_name(1),
                    level_text(*fundamental, scale, Quantity::Tone),
                ]),
                order: Some(1),
                absent: false,
            });
            // A row per order, each at its own place whether it is resolved or not: a
            // harmonic that dips under its floor and comes back must not move the rows the
            // eye is on. An unresolved one is below its own floor.
            for k in harmonics {
                let text = if k.resolved {
                    ratio_text(k.level.0, false)
                } else {
                    ratio_text(limit_of(k), true)
                };
                out.push(HarmonicRow {
                    text: format!("{}  {text}", order_name(k.order)),
                    order: Some(k.order),
                    absent: false,
                });
            }
            out.push(thd_row(thd.map(|t| t.0), thd_bound.map(|b| b.0), &band));
            out
        }
    };
    out.push(thdn_row(h, &band));
    out
}

/// The plate's rows for the reading `h` of a curve drawn `smoothed` or not: [`rows`], the
/// head saying so when the curve is smoothed.
pub fn plate_rows(
    h: &SpecHarmonics,
    scale: LevelScale,
    top_hz: f64,
    smoothed: bool,
) -> Vec<HarmonicRow> {
    let mut rows = rows(h, scale, top_hz);
    if smoothed
        && matches!(h.reading, HarmonicReading::Read { .. })
        && let Some(head) = rows.first_mut()
    {
        // The rows are read from the spectrum before its display smoothing, so they are no
        // point of the smoothed curve beside them.
        head.text.push_str(" · levels unsmoothed");
    }
    rows
}

/// The name a curve's block on the plate is headed with: an offset curve's says so.
fn curve_name(t: &SpectrumTrace<'_>) -> String {
    if t.offset_db != 0.0 {
        offset_note(&t.name, t.offset_db)
    } else {
        t.name.clone()
    }
}

/// The plate's rows for a spectrum's level over the audio band `n`, in `scale`:
/// `20 Hz – 20 kHz  −107.8 dBFS` and `A-weighted  −110.2 dBFS`, `settling` in both value
/// places until the average has filled. The rows name the band and the weighting, not what
/// is measured: whether a programme or a noise reaches the input is not known. A level at
/// the frame's floor (digital silence) reads `—`.
pub fn noise_rows(n: &SpecNoise, scale: LevelScale) -> Vec<HarmonicRow> {
    let band = format!(
        "{} – {}",
        format::freq_edge(n.band.lo_hz.0),
        format::freq_edge(n.band.hi_hz.0)
    );
    // An input of digital silence reads at the frame's floor, which is no level in dB.
    let shown = |v: f64| {
        if v > ac2_proto::frame::NOISE_DB_MIN {
            format::scaled_level(v, scale)
        } else {
            format::NO_VALUE.to_owned()
        }
    };
    let (level, a_weighted, absent) = match n.reading {
        NoiseReading::Read { level, a_weighted } => (shown(level), shown(a_weighted), false),
        NoiseReading::Settling => ("settling".to_owned(), "settling".to_owned(), true),
    };
    [(band, level), ("A-weighted".to_owned(), a_weighted)]
        .into_iter()
        .map(|(name, value)| HarmonicRow {
            text: crate::readout::row(&[name, value]),
            order: None,
            absent,
        })
        .collect()
}

/// Each live curve's reading of the sine, in `traces` order, with its marks while
/// `marks` (T) draws marks at all and there is a level axis `ym` to put them on.
pub(crate) fn harmonics_of(
    traces: &[SpectrumTrace<'_>],
    xm: &crate::axis::Mapping,
    ym: Option<&crate::axis::Mapping>,
    plot: Rect,
    marks: bool,
) -> Vec<SpectrumHarmonics> {
    traces
        .iter()
        .filter_map(|t| {
            let Some(h) = t.harmonics else {
                if let Some(why) = t.no_tone {
                    return Some(SpectrumHarmonics {
                        name: curve_name(t),
                        rows: vec![HarmonicRow {
                            text: no_tone_text(why).to_owned(),
                            order: None,
                            absent: true,
                        }],
                        marks: Vec::new(),
                        note: None,
                    });
                }
                return t.noise.map(|n| SpectrumHarmonics {
                    name: curve_name(t),
                    rows: noise_rows(n, t.scale),
                    marks: Vec::new(),
                    note: None,
                });
            };
            let marks = match (ym, &h.reading) {
                (
                    Some(ym),
                    HarmonicReading::Read {
                        fundamental,
                        harmonics,
                        ..
                    },
                ) if marks => {
                    // A smoothed tone curve spreads each harmonic's power over the kernel,
                    // so its column reads far below the harmonic (a 1/3-octave average
                    // takes a sine at 1 kHz down by over 20 dB on a fine FFT): the mark
                    // stands at the level its row reads, on the same axis, offset as the
                    // curve is. One above the shown level range is listed, not marked, as
                    // a peak zoomed off the plot is. An unsmoothed tone's column is the
                    // harmonic itself, so its mark on the curve is at its level. A density
                    // axis has no place for the rows' tone levels at all: there the mark
                    // can only show where on the curve the harmonic's frequency falls, and
                    // the plate's note says its levels are not the curve's.
                    let read_at = matches!(t.quantity, Quantity::SmoothedTone(_));
                    let level = |order: u8| -> Option<f64> {
                        read_at.then_some(())?;
                        let re_f1 = if order == 1 {
                            0.0
                        } else {
                            harmonics.iter().find(|k| k.order == order)?.level.0
                        };
                        Some(fundamental + re_f1 + t.offset_db)
                    };
                    std::iter::once(1)
                        .chain(harmonics.iter().filter(|k| k.resolved).map(|k| k.order))
                        .filter_map(|order| mark_at(t, h.f0.0, order, level(order), xm, ym, plot))
                        .collect()
                }
                _ => Vec::new(),
            };
            let name = curve_name(t);
            let rows = plate_rows(
                h,
                t.scale,
                t.freqs.last().copied().unwrap_or(f64::INFINITY),
                matches!(
                    t.quantity,
                    Quantity::SmoothedTone(_) | Quantity::SmoothedDensity(_)
                ),
            );
            Some(SpectrumHarmonics {
                name,
                rows,
                marks,
                note: fit_note(h),
            })
        })
        .collect()
}

/// The mark of order `order` of a sine at `f0` on curve `t`: at `level` when given (dB as
/// displayed), else on the curve's own point there (the column holding `order`·`f0`), so
/// it sits on what is drawn whatever the column shows of the bins under it; `None` off the
/// plot (its row stays listed, as a peak's does).
fn mark_at(
    t: &SpectrumTrace<'_>,
    f0: f64,
    order: u8,
    level: Option<f64>,
    xm: &crate::axis::Mapping,
    ym: &crate::axis::Mapping,
    plot: Rect,
) -> Option<HarmonicMark> {
    let hz = f0 * f64::from(order);
    let i = crate::grid::nearest_column(t.freqs, hz)?;
    let (x, y) = (
        xm.to_px(t.freqs[i]),
        ym.to_px(level.unwrap_or_else(|| t.value(i))),
    );
    let inside = x.is_finite()
        && y.is_finite()
        && x >= plot.x
        && x <= plot.right()
        && y >= plot.y
        && y <= plot.bottom();
    inside.then(|| HarmonicMark {
        order,
        freq_hz: hz,
        at: [x, y],
        label: order_name(order),
    })
}

/// Draws the marks of `h` (a diamond on the curve, the order's name over it, both in the
/// order's colour), dimmed like the curve while `stale`. `raised`: the curve's tracked
/// peaks are marked too, whose ranks sit where the name would, so the name goes a line up.
pub(crate) fn draw_marks(
    c: &mut Canvas,
    h: &SpectrumHarmonics,
    plot: Rect,
    stale: bool,
    raised: bool,
    theme: &Theme,
) {
    let font = theme.small_font_size;
    let alpha = if stale { theme.stale_alpha } else { 1.0 };
    for m in &h.marks {
        let color = order_color(theme, m.order).with_alpha(alpha);
        let [x, y] = m.at;
        let r = crate::peak_marks::BOX_HALF;
        c.overlay.polylines.push(Polyline::clipped(
            vec![[x - r, y], [x, y - r], [x + r, y], [x, y + r], [x - r, y]],
            Stroke::solid(color, 1.5),
            plot,
        ));
        let lift = if raised { font * 1.25 } else { 0.0 };
        let mut l = label(
            m.label.clone(),
            [x, y - r - 2.0 - lift],
            anchor(HAlign::Center, VAlign::Bottom),
            font,
            color,
        );
        l.clip = Some(plot);
        c.overlay.labels.push(l);
    }
}

/// The plate's text over `listed`: a block per curve, the curve's name heading its block
/// when the blocks could be read against one another's or its levels are spread by an
/// offset (as the peak list heads its rows). Each line with the order it is about.
pub(crate) fn list_lines(listed: &[(&SpectrumTrace<'_>, &SpectrumHarmonics)]) -> Vec<HarmonicRow> {
    let several = listed.len() > 1;
    let mut lines = Vec::new();
    for (t, h) in listed {
        if several || t.offset_db != 0.0 {
            lines.push(row(h.name.clone()));
        }
        lines.extend(h.rows.iter().cloned());
    }
    lines
}

fn overlaps(a: Rect, b: Rect) -> bool {
    a.x < b.right() && b.x < a.right() && a.y < b.bottom() && b.y < a.bottom()
}

/// Draws the harmonics plate with `lines`. Placed by the scene, it stands in the plot's
/// bottom-left corner, `foot` above the plot's bottom edge (the labels drawn along it):
/// harmonics lie above the fundamental, so the left is where the plate covers none of the
/// marks it names. It goes over each of the plates in `avoid` it would cover (a legend,
/// cursor values or peak list dragged there); with no room left over them it stands beside
/// them instead, to their right. Dragged, it sits where it was dropped.
pub(crate) fn harmonics_plate(
    c: &mut Canvas,
    lines: &[HarmonicRow],
    plot: Rect,
    foot: f32,
    avoid: &[PlateBox],
    view: &ViewState,
    theme: &Theme,
) -> PlateBox {
    let place = &view.plates.harmonics;
    let texts: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
    let (w, h) = Metrics::new(theme, place.scale()).size(&texts);
    let s = crate::plate::fitted(place.scale(), plot, w, h);
    let m = Metrics::new(theme, s);
    let (w, h) = m.size(&texts);
    let gap = 0.5 * theme.small_font_size;
    let rect = match place.at {
        Some(at) => PlatePlace::rect_at(at, plot, w, h),
        None => {
            let inset = crate::legend::INSET;
            let x = plot.x + inset;
            // A plot too low for the plate and the labels under it keeps the plate inside.
            let y = (plot.bottom() - inset - foot - h).max(plot.y + inset);
            let mut r = Rect::new(x, y, w, h);
            // Each plate in the way pushes it up at most once.
            for _ in avoid {
                match avoid.iter().find(|b| overlaps(r, b.rect)) {
                    Some(b) => r.y = b.rect.y - gap - h,
                    None => break,
                }
            }
            if r.y < plot.y + inset && r.y < y {
                let column = avoid
                    .iter()
                    .filter(|b| b.rect.x < x + w)
                    .map(|b| b.rect.right())
                    .fold(x, f32::max);
                r = Rect::new((column + gap).min(plot.right() - inset - w).max(x), y, w, h);
            }
            r
        }
    };
    let colored: Vec<(String, Color)> = lines
        .iter()
        .map(|l| {
            let color = match l.order {
                _ if l.absent => theme.text_dim,
                Some(k) => order_color(theme, k),
                None => theme.text,
            };
            (l.text.clone(), color)
        })
        .collect();
    let hover = view.plate_hover.filter(|h| h.kind == PlateKind::Harmonics);
    crate::plate::draw_lines(
        &mut c.overlay,
        rect,
        &colored,
        HAlign::Left,
        m,
        true,
        hover,
        plot,
        theme,
    );
    PlateBox::new(PlateKind::Harmonics, plot, rect, s)
}

/// The harmonics of `traces` drawn: their marks, and their plate `foot` above the plot's
/// bottom edge clear of `avoid`, unless *traces only* (T) hides marks and lists. Each curve's reading, the
/// plate's text and its box.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw(
    c: &mut Canvas,
    traces: &[SpectrumTrace<'_>],
    xm: &crate::axis::Mapping,
    ym: Option<&crate::axis::Mapping>,
    plot: Rect,
    foot: f32,
    avoid: &[PlateBox],
    view: &ViewState,
    theme: &Theme,
) -> (Vec<SpectrumHarmonics>, Option<String>, Option<PlateBox>) {
    let shown = view.chrome.peak_marks();
    let harmonics = harmonics_of(traces, xm, ym, plot, shown);
    let listed: Vec<(&SpectrumTrace<'_>, &SpectrumHarmonics)> = traces
        .iter()
        .filter(|t| t.harmonics.is_some() || t.no_tone.is_some() || t.noise.is_some())
        .zip(&harmonics)
        .collect();
    if !shown || listed.is_empty() {
        return (harmonics, None, None);
    }
    for (t, h) in &listed {
        draw_marks(c, h, plot, t.is_stale(), t.tracked.is_some(), theme);
    }
    let lines = list_lines(&listed);
    let b = harmonics_plate(c, &lines, plot, foot, avoid, view, theme);
    let text = lines
        .iter()
        .map(|l| l.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    (harmonics, Some(text), Some(b))
}
