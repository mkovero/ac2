//! Readout strings: comparison cursor and delay / distance.

use ac2_proto::model::Delay;
use ac2_proto::units::Seconds;

use crate::comb::Comb;
use crate::format;
use crate::trace::{DisplayTrace, TraceKey};
use crate::unit_text::Celsius;
use crate::view::PhaseView;

/// Acoustic path distance of `delay_s` at `temp_c` (decision A: plain delay × c(T)), m.
pub fn delay_distance_m(delay_s: f64, temp_c: f64) -> f64 {
    delay_s * Celsius(temp_c).speed_of_sound()
}

/// The path a delay stands for: `4.24 m @ 20 °C`.
fn path_at(delay_s: f64, temp_c: f64) -> String {
    format!(
        "{} m @ {}",
        format::fixed(delay_distance_m(delay_s, temp_c), 2),
        format::celsius(temp_c)
    )
}

/// `12.34 ms · 4.24 m @ 20 °C`; the delay to the µs when it has a finer part (`12.502 ms`).
pub fn delay_readout(delay_s: f64, temp_c: f64) -> String {
    if !delay_s.is_finite() {
        return format::NO_VALUE.to_string();
    }
    format!("{} · {}", format::delay(delay_s), path_at(delay_s, temp_c))
}

/// Two delays this close are one: below a tenth of a sample at 192 kHz.
const SAME_DELAY_S: f64 = 5e-7;

/// The line beside a live curve's arrival (`delay` less `nudged`, as its frame was made
/// with) where the device's stated latency is in it: `6.34 ms without stated device
/// latency`. `None` while `d` is not the delay the frame shows (it moved since): the two
/// figures would belong to different delays.
pub fn arrival_without_latency(d: &Delay, delay: Seconds, nudged: Seconds) -> Option<String> {
    let same = (d.applied.0 - delay.0).abs() < SAME_DELAY_S
        && (d.nudged.0 - nudged.0).abs() < SAME_DELAY_S;
    let w = d.without_stated_latency.filter(|_| same)?;
    Some(format::without_stated_latency(w.arrival.0))
}

/// [`arrival_without_latency`] beside the inserted delay of an impulse response.
pub fn inserted_without_latency(d: &Delay, inserted: Seconds) -> Option<String> {
    let same = (d.applied.0 - inserted.0).abs() < SAME_DELAY_S;
    let w = d.without_stated_latency.filter(|_| same)?;
    Some(format::without_stated_latency(w.applied.0))
}

/// A comb read from the spacing of its notches (or peaks): a copy delayed by `τ` summed in
/// cancels every `1/τ` Hz, so the spacing names the delay and the extra path the copy
/// travelled: `comb Δf 1.00 kHz · 1.00 ms · 0.34 m @ 20 °C`.
pub fn comb_text(spacing_hz: f64, temp_c: f64) -> String {
    if !(spacing_hz.is_finite() && spacing_hz > 0.0) {
        return format!("comb Δf {}", format::NO_VALUE);
    }
    let tau = 1.0 / spacing_hz;
    format!(
        "comb Δf {} · {} · {}",
        format::freq_readout(spacing_hz),
        format::ms(tau, 2),
        path_at(tau, temp_c)
    )
}

/// Difference of two arrivals (A − B), to 0.1 µs (a hundredth of a sample at 96 kHz: what
/// aligning a pair needs), with the path-length difference it stands for:
/// `+3.7 µs · +1.3 mm @ 20 °C`.
pub fn arrival_difference(a_s: f64, b_s: f64, temp_c: f64) -> String {
    let d = a_s - b_s;
    if !d.is_finite() {
        return format::NO_VALUE.to_string();
    }
    format!(
        "{} µs · {} mm @ {}",
        format::signed(d * 1e6, 1),
        format::signed(delay_distance_m(d, temp_c) * 1000.0, 1),
        format::celsius(temp_c)
    )
}

/// A time difference on an impulse response, signed, to the IR's sample (`dt_ms`), with the
/// path in air it stands for: `+2.50 ms · +0.86 m @ 20 °C`.
pub fn time_delta(d_ms: f64, dt_ms: f64, temp_c: f64) -> String {
    if !d_ms.is_finite() {
        return format::NO_VALUE.to_string();
    }
    let t = format::ir_time(d_ms.abs(), dt_ms);
    let sign = if d_ms < 0.0 { format::MINUS } else { '+' };
    format!(
        "{sign}{t} · {} m @ {}",
        format::signed(delay_distance_m(d_ms / 1000.0, temp_c), 2),
        format::celsius(temp_c)
    )
}

/// A row of a readout plate: its cells two spaces apart (`Main L  −3.2 dB  +41°`,
/// `4.2 s ago  −23.5 dBFS (tone)`), the gap every plate uses so a row reads the same on
/// each of them. What belongs to one cell (a value and its notes) is joined by ` · `.
pub fn row<S: AsRef<str>>(cells: &[S]) -> String {
    cells
        .iter()
        .map(AsRef::as_ref)
        .collect::<Vec<_>>()
        .join("  ")
}

/// One trace's values at the cursor.
#[derive(Clone, Debug, PartialEq)]
pub struct CursorRow {
    pub key: TraceKey,
    pub name: String,
    /// Frequency of the column read (the trace's own grid).
    pub freq: String,
    pub magnitude: String,
    /// Phase in the pane's mode: degrees, or group delay in ms.
    pub phase: String,
    pub coherence: String,
    /// Where the column read is a stale one ([`crate::stale`]), its age: `STALE 12 s`.
    pub stale: Option<String>,
}

/// The comparison cursor: one frequency, every trace's values at its nearest column.
#[derive(Clone, Debug, PartialEq)]
pub struct CursorReadout {
    /// Column frequency the cursor snapped to (first trace with data), Hz.
    pub freq_hz: f64,
    pub freq: String,
    pub rows: Vec<CursorRow>,
}

/// Values at `hz` for every trace, the same numbers the panes draw: the first at its column
/// nearest `hz` on the frequency axis `axis`, where the cursor's line then stands, the others at theirs nearest that
/// one. Read nearest `hz` itself, a curve with columns the first lacks (a computed one at
/// low frequencies) would be read beside the frequency the plate names. A trace with no column
/// to read (none yet, or every one thinned out) keeps its row, its values `—`: a row gone
/// would read as a curve no longer drawn, and the rows would shift under the eye.
pub fn cursor_readout(
    traces: &[DisplayTrace],
    hz: f64,
    phase: PhaseView,
    axis: &crate::axis::Mapping,
) -> Option<CursorReadout> {
    let mut snapped = None;
    let rows = traces
        .iter()
        .map(|t| {
            let Some(i) = t.nearest_estimate(snapped.unwrap_or(hz), axis) else {
                return CursorRow {
                    key: t.key,
                    name: t.name.clone(),
                    freq: format::NO_VALUE.to_owned(),
                    magnitude: format::NO_VALUE.to_owned(),
                    phase: format::NO_VALUE.to_owned(),
                    coherence: format::NO_VALUE.to_owned(),
                    stale: None,
                };
            };
            let f = t.freqs[i];
            snapped.get_or_insert(f);
            let phase = match phase {
                PhaseView::Wrapped => format::phase_readout(t.phase_wrapped_deg[i]),
                PhaseView::Unwrapped { .. } => format::phase_readout(t.phase_unwrapped_deg[i]),
                PhaseView::GroupDelay { .. } => format::ms(t.group_delay_s[i], 2),
            };
            CursorRow {
                key: t.key,
                name: t.name.clone(),
                freq: format::freq_readout(f),
                magnitude: format::ratio_readout(t.magnitude_db[i]),
                phase,
                coherence: format::coherence_readout(t.coherence[i]),
                stale: crate::stale::at(&t.stale, f).map(|p| p.age.tag()),
            }
        })
        .collect();
    let freq_hz = snapped?;
    Some(CursorReadout {
        freq_hz,
        freq: format::freq_readout(freq_hz),
        rows,
    })
}

/// One curve's values at the cursor or at its mark, as the pane draws them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MarkPoint {
    /// The column read, Hz.
    pub hz: f64,
    /// Level as drawn, dB.
    pub level_db: f64,
    /// Phase in the pane's mode: degrees, or group delay in seconds. `None` on a spectrum.
    pub phase: Option<f64>,
}

/// The cursor mark: where it is and how the cursor differs from it.
#[derive(Clone, Debug, PartialEq)]
pub struct MarkReadout {
    /// The column the mark reads, Hz.
    pub freq_hz: f64,
    /// `mark 1.00 kHz`, `Δ +1.00 kHz · −3.2 dB · +45°`, then, when both ends are peaks or
    /// both notches, what the curve says of the comb they make ([`comb_line`]).
    pub lines: Vec<String>,
}

/// A frequency difference, signed: `+1.00 kHz`, `−250 Hz`, `0 Hz`.
pub fn freq_delta(d_hz: f64) -> String {
    if !d_hz.is_finite() {
        return format::NO_VALUE.to_string();
    }
    let text = format::freq_readout(d_hz.abs());
    if text == format::NO_VALUE {
        return "0 Hz".to_string();
    }
    let sign = if d_hz < 0.0 { format::MINUS } else { '+' };
    format!("{sign}{text}")
}

/// The difference of two phase readings in `phase`'s terms: wrapped degrees folded back
/// into ±180° (a wrapped curve's jump is not a phase change), unwrapped degrees as they
/// are, group delay in ms.
fn phase_delta(cursor: f64, mark: f64, phase: PhaseView) -> String {
    let d = cursor - mark;
    if !d.is_finite() {
        return format::NO_VALUE.to_string();
    }
    match phase {
        PhaseView::Wrapped => format::phase_readout((d + 180.0).rem_euclid(360.0) - 180.0),
        PhaseView::Unwrapped { .. } => format::phase_readout(d),
        PhaseView::GroupDelay { .. } => format!("{} ms", format::signed(d * 1000.0, 2)),
    }
}

/// The comb line of a mark and a cursor `spacing_hz` apart, by what the curve shows of it
/// ([`Comb`]): the numbers ([`comb_text`]) only when a third tooth repeats the spacing;
/// `comb: uneven, no third peak` when none does; `comb: smoothing 1/6 oct hides combs
/// under 335 Hz here` when the smoothing is too wide for a comb that fine.
pub fn comb_line(comb: Comb, spacing_hz: f64, temp_c: f64) -> String {
    match comb {
        Comb::Confirmed => comb_text(spacing_hz, temp_c),
        Comb::Uneven(kind) => format!("comb: uneven, no third {}", kind.name()),
        Comb::Smoothed { fraction, below_hz } => format!(
            "comb: smoothing {} hides combs under {} here",
            format::octave_fraction(fraction),
            format::freq_readout(below_hz)
        ),
    }
}

/// The cursor (`cursor`) read against its mark (`mark`) on one curve, named (`name`) when
/// other curves are shown beside it; `comb`, the evidence for the comb the two ends space
/// when they are like landmarks ([`crate::comb::evidence`]); `temp_c` for the path a comb's
/// delay stands for.
pub fn mark_readout(
    mark: MarkPoint,
    cursor: MarkPoint,
    comb: Option<Comb>,
    phase: PhaseView,
    name: Option<&str>,
    temp_c: f64,
) -> MarkReadout {
    let at = format::freq_readout(mark.hz);
    let head = match name {
        Some(n) => format!("mark {n} {at}"),
        None => format!("mark {at}"),
    };
    let df = cursor.hz - mark.hz;
    let mut delta = format!(
        "Δ {} · {}",
        freq_delta(df),
        format::db_readout(cursor.level_db - mark.level_db)
    );
    if let (Some(c), Some(m)) = (cursor.phase, mark.phase) {
        delta = format!("{delta} · {}", phase_delta(c, m, phase));
    }
    let mut lines = vec![head, delta];
    if let Some(comb) = comb.filter(|_| df.is_finite() && df != 0.0) {
        lines.push(comb_line(comb, df.abs(), temp_c));
    }
    MarkReadout {
        freq_hz: mark.hz,
        lines,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [`cursor_readout`] on an axis over the whole band.
    fn read(traces: &[DisplayTrace], hz: f64, phase: PhaseView) -> Option<CursorReadout> {
        let range = crate::axis::Range::new(20.0, 20_000.0);
        let axis = crate::axis::Mapping::new(range, crate::axis::Scale::Log, 0.0, 1000.0);
        cursor_readout(traces, hz, phase, &axis)
    }
    use crate::cursor_jump::Landmark;
    use crate::primitives::Color;
    use crate::trace::{PhaseRelation, TraceKey};
    use ac2_proto::model::SmoothingFraction;
    use ac2_proto::units::MeasId;

    #[test]
    fn speed_of_sound_formula() {
        assert!((Celsius(0.0).speed_of_sound() - 331.3).abs() < 1e-12);
        // 20 °C: 331.3 · √(293.15 / 273.15) = 343.21 m/s.
        assert!((Celsius(20.0).speed_of_sound() - 343.2146).abs() < 1e-3);
    }

    #[test]
    fn the_figure_without_the_stated_latency_is_of_the_delay_shown() {
        let mut d = Delay::zero(MeasId(1), ac2_proto::units::Rev(1));
        d.applied = Seconds(0.012_44);
        d.nudged = Seconds(0.000_1);
        let frame = |ms: f64| arrival_without_latency(&d, Seconds(ms / 1e3), d.nudged);
        assert_eq!(frame(12.44), None, "none stated");
        d.without_stated_latency = Some(ac2_proto::model::WithoutStatedLatency {
            applied: Seconds(0.006_44),
            arrival: Seconds(0.006_34),
        });
        let frame = |ms: f64| arrival_without_latency(&d, Seconds(ms / 1e3), d.nudged);
        let arrival = "6.34 ms without stated device latency";
        assert_eq!(frame(12.44).as_deref(), Some(arrival));
        // A frame made under another delay.
        assert_eq!(frame(12.54), None);
        assert_eq!(
            inserted_without_latency(&d, d.applied).as_deref(),
            Some("6.44 ms without stated device latency")
        );
        assert_eq!(inserted_without_latency(&d, Seconds(0.01)), None);
    }

    #[test]
    fn delay_distance_strings() {
        // 12.34 ms × 343.2146 m/s = 4.2353 m.
        assert_eq!(delay_readout(0.012_34, 20.0), "12.34 ms · 4.24 m @ 20 °C");
        // 10 ms at 0 °C = 3.313 m.
        assert_eq!(delay_readout(0.010, 0.0), "10.00 ms · 3.31 m @ 0 °C");
        // 30 °C: c = 349.0 m/s; 1 ms → 0.349 m.
        assert_eq!(delay_readout(0.001, 30.0), "1.00 ms · 0.35 m @ 30 °C");
        assert_eq!(delay_readout(-0.0015, 22.5), "−1.50 ms · −0.52 m @ 22.5 °C");
        assert_eq!(
            delay_readout(0.000_003_7, 20.0),
            "0.004 ms · 0.00 m @ 20 °C"
        );
        assert_eq!(delay_readout(f64::NAN, 20.0), "—");
        // 3.69 µs × 343.2146 m/s = 1.27 mm.
        assert_eq!(
            arrival_difference(0.012_503_69, 0.0125, 20.0),
            "+3.7 µs · +1.3 mm @ 20 °C"
        );
        assert_eq!(
            arrival_difference(0.0, 0.000_020_8, 20.0),
            "−20.8 µs · −7.1 mm @ 20 °C"
        );
        assert_eq!(arrival_difference(f64::NAN, 0.0, 20.0), "—");
    }

    #[test]
    fn comb_and_mark_strings() {
        // 1 kHz spacing: τ = 1 ms, 343.21 mm at 20 °C.
        assert_eq!(
            comb_text(1000.0, 20.0),
            "comb Δf 1.00 kHz · 1.00 ms · 0.34 m @ 20 °C"
        );
        // 250 Hz: 4 ms, 1.3729 m.
        assert_eq!(
            comb_text(250.0, 20.0),
            "comb Δf 250 Hz · 4.00 ms · 1.37 m @ 20 °C"
        );
        assert_eq!(comb_text(0.0, 20.0), "comb Δf —");
        assert_eq!(freq_delta(1000.0), "+1.00 kHz");
        assert_eq!(freq_delta(-250.0), "−250 Hz");
        assert_eq!(freq_delta(0.0), "0 Hz");
        assert_eq!(freq_delta(f64::NAN), "—");
        let p = |hz, level_db, phase| MarkPoint {
            hz,
            level_db,
            phase,
        };
        let comb = Some(Comb::Confirmed);
        // Two neighbouring notches of a 1 ms comb, read wrapped: −170° − (+170°) is +20°
        // across the wrap, not −340°.
        let r = mark_readout(
            p(500.0, -30.0, Some(170.0)),
            p(1500.0, -26.75, Some(-170.0)),
            comb,
            PhaseView::Wrapped,
            None,
            20.0,
        );
        assert_eq!(r.freq_hz, 500.0);
        assert_eq!(
            r.lines,
            [
                "mark 500 Hz",
                "Δ +1.00 kHz · +3.2 dB · +20°",
                "comb Δf 1.00 kHz · 1.00 ms · 0.34 m @ 20 °C",
            ]
        );
        let unwrapped = PhaseView::Unwrapped {
            range: crate::axis::Range::new(-720.0, 0.0),
        };
        let r = mark_readout(
            p(2000.0, 0.0, Some(-100.0)),
            p(1000.0, -6.0, Some(-460.0)),
            comb,
            unwrapped,
            Some("m1"),
            0.0,
        );
        assert_eq!(
            r.lines,
            [
                "mark m1 2.00 kHz",
                "Δ −1.00 kHz · −6.0 dB · −360°",
                "comb Δf 1.00 kHz · 1.00 ms · 0.33 m @ 0 °C",
            ]
        );
        let gd = PhaseView::GroupDelay {
            range_ms: crate::axis::Range::new(-5.0, 5.0),
        };
        let r = mark_readout(
            p(100.0, 0.0, Some(0.002)),
            p(100.0, f64::NAN, Some(0.0035)),
            comb,
            gd,
            None,
            20.0,
        );
        // On the mark itself: no spacing, so no comb; a level not drawn reads as none.
        assert_eq!(r.lines, ["mark 100 Hz", "Δ 0 Hz · — · +1.50 ms"]);
        // A spectrum has no phase.
        let (m, c) = (p(1000.0, -20.0, None), p(1250.0, -32.5, None));
        let r = mark_readout(m, c, comb, PhaseView::Wrapped, None, 20.0);
        assert_eq!(r.lines[1], "Δ +250 Hz · −12.5 dB");
        assert_eq!(r.lines[2], "comb Δf 250 Hz · 4.00 ms · 1.37 m @ 20 °C");
        // Like ends with no third tooth, or finer than the smoothing resolves: no numbers.
        let r = mark_readout(
            m,
            c,
            Some(Comb::Uneven(Landmark::Peak)),
            PhaseView::Wrapped,
            None,
            20.0,
        );
        assert_eq!(r.lines[2], "comb: uneven, no third peak");
        let smoothed = Comb::Smoothed {
            fraction: SmoothingFraction::Sixth,
            below_hz: 2.0 * 1450.0 * 0.115_59,
        };
        let r = mark_readout(m, c, Some(smoothed), PhaseView::Wrapped, None, 20.0);
        assert_eq!(
            r.lines[2],
            "comb: smoothing 1/6 oct hides combs under 335 Hz here"
        );
        // Unlike ends (a peak to a notch is half a comb's spacing) or a column that is
        // neither: no comb line.
        let r = mark_readout(m, c, None, PhaseView::Wrapped, None, 20.0);
        assert_eq!(r.lines, ["mark 1.00 kHz", "Δ +250 Hz · −12.5 dB"]);
    }

    fn dt(key: u32, freqs: Vec<f64>, mag: Vec<f64>) -> DisplayTrace {
        let n = freqs.len();
        DisplayTrace {
            key: TraceKey::Live(MeasId(key)),
            name: format!("T{key}"),
            color: Color::WHITE,
            relation: PhaseRelation::Reference,
            shift_s: 0.0,
            offset_db: 0.0,
            inverted: false,
            freqs,
            magnitude_db: mag,
            hold_db: None,
            phase_wrapped_deg: vec![-44.6; n],
            phase_unwrapped_deg: vec![-404.6; n],
            group_delay_s: vec![0.001_234; n],
            coherence: vec![0.987; n],
            alpha: vec![1.0; n],
            freshness: None,
            smoothing: None,
            note: None,
            dashed: false,
            joined: Vec::new(),
            stale: Vec::new(),
        }
    }

    /// The first curve has no column where the pointer is, the second has one there and one
    /// where the first is read: both are read where the plate says and the cursor stands.
    #[test]
    fn every_row_is_read_at_the_frequency_the_plate_names() {
        let a = dt(1, vec![500.0, 1000.0, 2000.0], vec![1.0, -3.0, 2.0]);
        let b = dt(
            2,
            vec![500.0, 1000.0, 1040.0, 2000.0],
            vec![0.0, 5.0, 7.0, 9.0],
        );
        let r = read(&[a, b], 1040.0, PhaseView::Wrapped).expect("readout");
        assert_eq!(r.freq_hz, 1000.0);
        assert_eq!(r.rows[1].magnitude, "+5.0 dB");
    }

    #[test]
    fn cursor_rows() {
        let a = dt(1, vec![500.0, 1000.0, 2000.0], vec![1.0, -3.25, 2.0]);
        let mut b = dt(2, vec![900.0, 1100.0], vec![0.0, f64::NAN]);
        b.coherence = vec![f64::NAN, f64::NAN];
        let r = read(&[a.clone(), b.clone()], 1040.0, PhaseView::Wrapped).expect("readout");
        assert_eq!(r.freq, "1.00 kHz");
        assert_eq!(r.freq_hz, 1000.0);
        assert_eq!(r.rows[0].magnitude, "−3.2 dB");
        assert_eq!(r.rows[0].phase, "−45°");
        assert_eq!(r.rows[0].coherence, "0.99");
        // Second trace snaps to its own column (1.1 kHz is nearer 1.04 kHz than 900 Hz),
        // which is invalid there.
        assert_eq!(r.rows[1].freq, "1.10 kHz");
        assert_eq!(r.rows[1].magnitude, "—");
        assert_eq!(r.rows[1].coherence, "—");
        let r = read(
            std::slice::from_ref(&a),
            1000.0,
            PhaseView::GroupDelay {
                range_ms: crate::axis::Range::new(-5.0, 5.0),
            },
        )
        .expect("readout");
        assert_eq!(r.rows[0].phase, "1.23 ms");
        let r = read(
            &[a],
            1000.0,
            PhaseView::Unwrapped {
                range: crate::axis::Range::new(-720.0, 0.0),
            },
        )
        .expect("readout");
        assert_eq!(r.rows[0].phase, "−405°");
        assert!(read(&[], 1000.0, PhaseView::Wrapped).is_none());
    }

    /// A curve with no column to read keeps its row, every value `—`, in its place.
    #[test]
    fn a_curve_with_nothing_to_read_keeps_its_row() {
        let a = dt(1, vec![500.0, 1000.0, 2000.0], vec![1.0, -3.25, 2.0]);
        let empty = dt(2, Vec::new(), Vec::new());
        let c = dt(3, vec![1000.0], vec![0.5]);
        let r = read(&[a, empty.clone(), c], 1000.0, PhaseView::Wrapped).expect("readout");
        assert_eq!(r.rows.len(), 3);
        let row = &r.rows[1];
        assert_eq!(row.name, "T2");
        assert_eq!(
            [&row.freq, &row.magnitude, &row.phase, &row.coherence],
            ["—"; 4]
        );
        assert_eq!(r.rows[2].magnitude, "+0.5 dB");
        // Nothing to read on any curve: no readout at all.
        assert!(read(&[empty], 1000.0, PhaseView::Wrapped).is_none());
    }
}
