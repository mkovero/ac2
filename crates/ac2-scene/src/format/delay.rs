//! A measurement's delay and its steps in words: the delay itself, its offset from the
//! measured arrival, a step in samples or ms, and the toasts after a step or a typed delay.

use super::*;

/// A step of a delay in samples, signed, with as few decimals as it needs (up to 3):
/// `+1 sample`, `−0.1 sample`, `+2 samples`.
pub fn sample_step(samples: f64) -> String {
    if !samples.is_finite() {
        return NO_VALUE.to_string();
    }
    let unit = if samples.abs() > 1.0 {
        "samples"
    } else {
        "sample"
    };
    format!("{} {unit}", signed(samples, needed_decimals(samples, 3)))
}

/// A step in seconds as signed ms with as few decimals as it needs (up to 3): `+0.1 ms`.
fn step_ms(seconds: f64) -> String {
    let ms = seconds * 1000.0;
    with_unit(signed(ms, needed_decimals(ms, 3)), " ms")
}

/// One step of a measurement's delay, in the unit its key steps by.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DelayStep {
    /// Whole or fractional samples of the stream rate (Ctrl / Alt).
    Samples(f64),
    /// Seconds (the plain keys' 0.1 ms).
    Seconds(f64),
}

/// A measurement's delay from its measured arrival, signed, to the precision of
/// [`delay`] (so that a delay and its offset read to the same digit): `+0.02 ms`,
/// `−0.002 ms`.
pub fn arrival_offset(seconds: f64) -> String {
    let ms_value = seconds * 1000.0;
    with_unit(signed(ms_value, needed_decimals(ms_value, 3).max(2)), " ms")
}

/// `+0.02 ms from arrival`: what the legend tags a live curve with and the delay text puts
/// in brackets; `None` when the delay is the arrival (a float residue of the arithmetic
/// included).
pub fn from_arrival(seconds: f64) -> Option<String> {
    let ms_value = seconds * 1000.0;
    if !ms_value.is_finite() || is_zero_text(&fixed(ms_value.abs(), 3)) {
        return None;
    }
    Some(format!("{} from arrival", arrival_offset(seconds)))
}

/// A measurement's one delay and its offset from the measured arrival, as its list row,
/// its toasts and the CLI say it: `delay 0.94 ms (+0.02 ms from arrival)`, `delay 0.94 ms`.
pub fn meas_delay(applied_s: f64, offset_s: f64) -> String {
    format!("delay {}", delay_and_offset(applied_s, offset_s))
}

/// `0.94 ms (+0.02 ms from arrival)`, `0.94 ms`: [`meas_delay`] where a column already says
/// "delay".
pub fn delay_and_offset(applied_s: f64, offset_s: f64) -> String {
    match from_arrival(offset_s) {
        Some(o) => format!("{} ({o})", delay(applied_s)),
        None => delay(applied_s),
    }
}

/// A delay with the latency its device is stated to have taken off, beside the delay as
/// measured: `6.34 ms without stated device latency`. *Stated*: the audio backend's word,
/// which nothing here measured.
pub fn without_stated_latency(seconds: f64) -> String {
    format!("{} without stated device latency", delay(seconds))
}

/// A measurement's delay as [`meas_delay`] says it, then without the stated device latency
/// where the daemon gives that: `delay 12.34 ms · 6.34 ms without stated device latency`.
pub fn meas_delay_both(d: &ac2_proto::model::Delay) -> String {
    format!("delay {}", delay_both(d))
}

/// [`meas_delay_both`] where a column already says "delay".
pub fn delay_both(d: &ac2_proto::model::Delay) -> String {
    let raw = delay_and_offset(d.applied.0, d.nudged.0);
    match d.without_stated_latency {
        Some(w) => format!("{raw} · {}", without_stated_latency(w.applied.0)),
        None => raw,
    }
}

/// The toast after a step of a measurement's delay: the step, then the delay it lands on:
/// `TF 2: delay +0.1 ms → 0.94 ms (+0.02 ms from arrival)`, `TF 2: delay −1 sample → 12.50 ms`.
pub fn delay_step_toast(name: &str, step: DelayStep, applied_s: f64, offset_s: f64) -> String {
    let step = match step {
        DelayStep::Samples(n) => sample_step(n),
        DelayStep::Seconds(s) => step_ms(s),
    };
    format!(
        "{name}: delay {step} \u{2192} {}",
        delay_and_offset(applied_s, offset_s)
    )
}

/// The toast after a typed delay: `TF 2: delay 0.94 ms (+0.02 ms from arrival)`.
pub fn typed_delay_toast(name: &str, applied_s: f64, offset_s: f64) -> String {
    format!("{name}: {}", meas_delay(applied_s, offset_s))
}

/// A stored trace's delay from the arrival it was captured at (its nudge), after its state
/// in its list row: `delay +0.30 ms from arrival`; `None` at the arrival. A stored trace
/// keeps the delay it was measured with only as the time base of its phase, not the
/// arrival it had then, so only the offset is said; an imported or averaged trace's
/// arrival is its own alignment.
pub fn trace_delay(offset_s: f64) -> Option<String> {
    from_arrival(offset_s).map(|o| format!("delay {o}"))
}

/// The toast after a step of a stored trace's delay, in the shape of a measurement's:
/// `1083 94cm: delay −0.1 ms → +0.20 ms from arrival`, `… → at arrival`.
pub fn trace_delay_toast(name: &str, step_s: f64, offset_s: f64) -> String {
    let landed = from_arrival(offset_s).unwrap_or_else(|| "at arrival".to_owned());
    format!("{name}: delay {} \u{2192} {landed}", step_ms(step_s))
}

/// An applied delay: milliseconds to 10 µs as everywhere else, with a third decimal when
/// the delay has a finer part, so that a step of a tenth of a sample (2 µs at 48 kHz)
/// shows: `12.50 ms`, `12.502 ms`.
pub fn delay(seconds: f64) -> String {
    let ms_value = seconds * 1000.0;
    ms(seconds, needed_decimals(ms_value, 3).max(2))
}

/// An applied delay as the number a delay prompt starts from, in ms without the unit and
/// with as many decimals as it needs up to 5 (10 ns), so that confirming it unchanged keeps
/// a fractional-sample delay: `12.5`, `12.50208`.
pub fn delay_entry_ms(seconds: f64) -> String {
    let ms = seconds * 1000.0;
    fixed(ms, needed_decimals(ms, 5))
}
