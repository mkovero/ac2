//! Number formatting for every displayed string.
//!
//! Rules (each one is asserted in the tests, `format/tests.rs`):
//! - Negative numbers use the typographic minus `−` (U+2212), which the bundled font has and
//!   which lines up with `+` in tabular columns; a value that rounds to zero carries no sign.
//! - A missing or invalid value is `—` (em dash), never `NaN`, `inf` or a stale number.
//! - Frequencies at or above 1 kHz use a `k` suffix; tick labels use as few decimals as the
//!   value needs (`20`, `31.5`, `1k`, `1.05k`), readouts use three significant digits with
//!   the unit (`63.1 Hz`, `1.00 kHz`).
//! - Units are separated from numbers by a space (`−3.2 dB`, `12.34 ms`), except degrees
//!   (`+45°`).

/// Typographic minus sign.
pub const MINUS: char = '\u{2212}';
/// Shown in place of a value that is missing or invalid.
pub const NO_VALUE: &str = "—";

mod delay;
pub use delay::{
    DelayStep, arrival_offset, delay, delay_and_offset, delay_both, delay_entry_ms,
    delay_step_toast, from_arrival, meas_delay, meas_delay_both, sample_step, trace_delay,
    trace_delay_toast, typed_delay_toast, without_stated_latency,
};

/// `v` with exactly `decimals` decimals, typographic minus, no sign on a rounded zero.
pub fn fixed(v: f64, decimals: usize) -> String {
    if !v.is_finite() {
        return NO_VALUE.to_string();
    }
    let s = format!("{:.*}", decimals, v.abs());
    if v < 0.0 && !is_zero_text(&s) {
        format!("{MINUS}{s}")
    } else {
        s
    }
}

/// Like [`fixed`] but always signed (`+3.0`, `−3.0`, `0.0`).
pub fn signed(v: f64, decimals: usize) -> String {
    if !v.is_finite() {
        return NO_VALUE.to_string();
    }
    let s = fixed(v, decimals);
    if v > 0.0 && !is_zero_text(&s) {
        format!("+{s}")
    } else {
        s
    }
}

fn is_zero_text(s: &str) -> bool {
    s.chars().all(|c| c == '0' || c == '.')
}

/// Fewest decimals (up to `max`) that represent `v` exactly to within float noise.
fn needed_decimals(v: f64, max: usize) -> usize {
    (0..=max)
        .find(|&d| {
            let scale = 10f64.powi(d as i32);
            let x = v * scale;
            (x - x.round()).abs() < 1e-6 * x.abs().max(1.0)
        })
        .unwrap_or(max)
}

/// Frequency tick label: `20`, `31.5`, `500`, `1k`, `1.05k`, `12.5k`, `20k`.
pub fn freq_tick(hz: f64) -> String {
    if !hz.is_finite() {
        return NO_VALUE.to_string();
    }
    if hz.abs() >= 1000.0 {
        let k = hz / 1000.0;
        format!("{}k", fixed(k, needed_decimals(k, 3)))
    } else {
        fixed(hz, needed_decimals(hz, 3))
    }
}

/// `v` rounded to `sig` significant digits.
fn round_sig(v: f64, sig: i32) -> f64 {
    if v == 0.0 || !v.is_finite() {
        return v;
    }
    let mag = v.abs().log10().floor() as i32;
    let scale = 10f64.powi(sig - 1 - mag);
    (v * scale).round() / scale
}

/// Decimals that show three significant digits of a value already rounded to three.
fn three_sig_decimals(v: f64) -> usize {
    let a = v.abs();
    if a < 10.0 {
        2
    } else if a < 100.0 {
        1
    } else {
        0
    }
}

/// Frequency readout, three significant digits with unit: `20.0 Hz`, `63.1 Hz`, `125 Hz`,
/// `1.00 kHz`, `12.5 kHz`.
pub fn freq_readout(hz: f64) -> String {
    if !hz.is_finite() || hz <= 0.0 {
        return NO_VALUE.to_string();
    }
    let r = round_sig(hz, 3);
    if r >= 1000.0 {
        let k = r / 1000.0;
        format!("{} kHz", fixed(k, three_sig_decimals(k)))
    } else {
        format!("{} Hz", fixed(r, three_sig_decimals(r)))
    }
}

/// A frequency to the hundredth of a hertz, no more decimals than it has: `1000 Hz`,
/// `999.02 Hz`, `10007.32 Hz`. For a generator's sine, whose FFT bin (a fraction of a
/// hertz wide) three significant digits cannot tell from its neighbours.
pub fn freq_exact(hz: f64) -> String {
    if !hz.is_finite() || hz <= 0.0 {
        return NO_VALUE.to_string();
    }
    let r = (hz * 100.0).round() / 100.0;
    format!("{} Hz", fixed(r, needed_decimals(r, 2)))
}

/// A band edge, no more decimals than it has: `20 Hz`, `16 kHz`, `22.05 kHz`.
pub fn freq_edge(hz: f64) -> String {
    if !hz.is_finite() || hz <= 0.0 {
        return NO_VALUE.to_string();
    }
    if hz >= 1000.0 {
        let k = hz / 1000.0;
        format!("{} kHz", fixed(k, needed_decimals(k, 3)))
    } else {
        format!("{} Hz", fixed(hz, needed_decimals(hz, 2)))
    }
}

/// A frequency named only roughly, two significant digits: `68 Hz`, `410 Hz`, `1.6 kHz`.
/// For edges that are themselves estimates (where a resolution runs out).
pub fn freq_rough(hz: f64) -> String {
    if !hz.is_finite() || hz <= 0.0 {
        return NO_VALUE.to_string();
    }
    let r = round_sig(hz, 2);
    if r >= 1000.0 {
        let k = r / 1000.0;
        format!("{} kHz", fixed(k, needed_decimals(k, 1)))
    } else {
        format!("{} Hz", fixed(r, needed_decimals(r, 1)))
    }
}

/// An FFT bin width: two significant digits, and no finer than a tenth of a hertz once it
/// reads 1 Hz or more at that step: `0.24 Hz`, `0.49 Hz`, `1 Hz`, `2.9 Hz`, `12 Hz`. A bin
/// is a sample rate over a power of two, so the even-looking widths are not exact
/// (`48 kHz / 49152 = 0.977 Hz`); below 1 Hz the hundredths tell the stages apart, above
/// it a tenth already does, and `0.98 Hz` would read as a different width from `1 Hz`.
pub fn bin_width(hz: f64) -> String {
    if !hz.is_finite() || hz <= 0.0 {
        return NO_VALUE.to_string();
    }
    let tenth = (hz * 10.0).round() / 10.0;
    let r = round_sig(if tenth >= 1.0 { tenth } else { hz }, 2);
    if r >= 1000.0 {
        let k = r / 1000.0;
        format!("{} kHz", fixed(k, needed_decimals(k, 3)))
    } else {
        format!("{} Hz", fixed(r, needed_decimals(r, 4)))
    }
}

/// Voltage, four significant digits (a bench meter's resolution) in µV, mV or V:
/// `15.03 mV`, `1.500 V`, `250.0 µV`.
pub fn volts(v: f64) -> String {
    if !v.is_finite() || v <= 0.0 {
        return NO_VALUE.to_string();
    }
    let r = round_sig(v, 4);
    let (x, unit) = if r >= 1.0 {
        (r, "V")
    } else if r >= 1e-3 {
        (r * 1e3, "mV")
    } else {
        (r * 1e6, "µV")
    };
    let decimals = if x < 10.0 {
        3
    } else if x < 100.0 {
        2
    } else if x < 1000.0 {
        1
    } else {
        0
    };
    format!("{} {unit}", fixed(x, decimals))
}

/// Impedance: whole ohms below 1 kΩ (a decimal only when given), else kΩ or MΩ with at
/// least one decimal: `330 Ω`, `47.5 Ω`, `2.0 kΩ`, `1.37 kΩ`, `1.0 MΩ`.
pub fn ohms(z: f64) -> String {
    if !z.is_finite() || z <= 0.0 {
        return NO_VALUE.to_string();
    }
    if z < 1e3 {
        return format!("{} Ω", fixed(z, needed_decimals(z, 1)));
    }
    let (x, unit) = if z < 1e6 {
        (z / 1e3, "kΩ")
    } else {
        (z / 1e6, "MΩ")
    };
    format!("{} {unit}", fixed(x, needed_decimals(x, 2).max(1)))
}

/// The lowest level a measurement gives, dB re full scale for a level, re its reference for
/// a ratio (a transfer function's magnitude). A sample path
/// of 24-bit mantissas rounds near −144 dB re full scale and the longest FFT spreads that
/// over some 50 dB more of bins, so nothing measured lies below about −200 dB: a value under
/// it only says the arithmetic found nothing, and reads as below this limit.
///
/// A sound level in dB SPL has no such limit here: where −200 dBFS lies in dB SPL is the
/// input's sensitivity, which a level does not carry.
pub const MEASURED_DB_MIN: f64 = -200.0;

/// `v` as `text` writes it, or `< floor` at or below `floor`: digits there would say more
/// than was measured. A dash for no value stays one.
pub fn over_floor(v: f64, floor: f64, text: impl Fn(f64) -> String) -> String {
    if v.is_finite() && v <= floor {
        format!("< {}", text(floor))
    } else {
        text(v)
    }
}

/// A measured ratio: `+3.2 dB`, `−12.0 dB`, `< −200.0 dB` where nothing was measured
/// ([`MEASURED_DB_MIN`]). A set value or a difference of two readings is [`db_readout`]'s.
pub fn ratio_readout(db: f64) -> String {
    over_floor(db, MEASURED_DB_MIN, db_readout)
}

/// Level difference readout: `+3.2 dB`, `−12.0 dB`.
pub fn db_readout(db: f64) -> String {
    with_unit(signed(db, 1), " dB")
}

/// Phase readout, whole degrees: `+45°`, `−170°`, `0°`.
pub fn phase_readout(deg: f64) -> String {
    with_unit(signed(deg, 0), "°")
}

/// Coherence γ² readout: `0.93`.
pub fn coherence_readout(g2: f64) -> String {
    fixed(g2, 2)
}

/// How far apart two clocks read, in the unit that fits it, keeping the sign: `-12.3 ms`,
/// `1.25 s`, `-4.2 min`, `3.0 h`, `-365 d`.
pub fn clock_offset(seconds: f64) -> String {
    // The unit is chosen on the rounded figure, so a value just under a unit's top never
    // reads as a full one of the next (1000.0 ms, 60.00 s).
    const UNITS: [(f64, &str, usize, f64); 4] = [
        (1e-3, "ms", 1, 1000.0),
        (1.0, "s", 2, 60.0),
        (60.0, "min", 1, 60.0),
        (3600.0, "h", 1, 24.0),
    ];
    for (scale, unit, decimals, top) in UNITS {
        let v = seconds / scale;
        let p = 10f64.powi(decimals as i32);
        if (v.abs() * p).round() / p < top {
            return format!("{} {unit}", fixed(v, decimals));
        }
    }
    format!("{} d", fixed(seconds / 86_400.0, 0))
}

/// A slip of remote audio: a delay to the sample's tenth below a second ([`delay`]), past
/// that (a re-anchor across clocks that disagree) in the unit that fits ([`clock_offset`]).
pub fn slip(seconds: f64) -> String {
    if seconds.abs() < 0.999 {
        delay(seconds)
    } else {
        clock_offset(seconds)
    }
}

/// Milliseconds with `decimals`: `12.34 ms`.
pub fn ms(seconds: f64, decimals: usize) -> String {
    with_unit(fixed(seconds * 1000.0, decimals), " ms")
}

/// A small span of time, unsigned, in the unit that fits it: `0.4 µs`, `104 µs`, `1.2 ms`,
/// `2.5 s`. Below 10 µs one decimal, since a clock's offset and bound are read there to the
/// tenth; whole µs up to a millisecond, then [`ms`] and seconds to one decimal. The unit is
/// chosen on the rounded figure, so a span just under a unit's top never reads as a full one
/// of the next (`1000 µs`, `1000.0 ms`).
pub fn small_time(seconds: f64) -> String {
    if !seconds.is_finite() {
        return NO_VALUE.to_string();
    }
    let s = seconds.abs();
    let us = s * 1e6;
    if (us * 10.0).round() < 100.0 {
        format!("{} µs", fixed(us, 1))
    } else if us.round() < 1000.0 {
        format!("{} µs", fixed(us, 0))
    } else if (s * 1e4).round() < 10_000.0 {
        ms(s, 1)
    } else {
        format!("{} s", fixed(s, 1))
    }
}

/// Fractional-octave smoothing: `1/6 oct` (magnitude and phase, what front ends set),
/// `1/12 oct mag only` (phase as measured), `off`.
pub fn smoothing(s: Option<ac2_proto::model::Smoothing>) -> String {
    match s {
        None => "off".into(),
        Some(s) => match s.mode {
            ac2_proto::model::SmoothingMode::MagnitudePhase => octave_fraction(s.fraction),
            ac2_proto::model::SmoothingMode::Magnitude => {
                format!("{} mag only", octave_fraction(s.fraction))
            }
        },
    }
}

/// A measurement's stored points per octave: `1/48 oct`. Spelled like a smoothing width
/// on purpose (both are 1/N octave); the labels around it say which one it is.
pub fn resolution(r: ac2_proto::model::Resolution) -> String {
    format!("1/{} oct", r.ppo())
}

/// A transfer's resolution: its grid as [`resolution`] (`1/96 oct`), or `bins`.
pub fn transfer_resolution(r: ac2_proto::model::TransferResolution) -> String {
    use ac2_proto::model::TransferResolution;
    match r {
        TransferResolution::Grid { grid } => resolution(grid),
        TransferResolution::Bins => "bins".into(),
    }
}

/// `1/6 oct`.
pub fn octave_fraction(f: ac2_proto::model::SmoothingFraction) -> String {
    format!("1/{} oct", f.b())
}

/// Spectrum / RTA averaging (always on power): `off`, `FIFO 16 frames`, `exp τ 2 s`. The CLI
/// takes the same as `off`, `fifo:16`, `exp:2s`.
pub fn spec_averaging(a: ac2_proto::model::SpecAveraging) -> String {
    use ac2_proto::model::SpecAveraging;
    match a {
        SpecAveraging::Off => "off".into(),
        SpecAveraging::Fifo { frames: 1 } => "FIFO 1 frame".into(),
        SpecAveraging::Fifo { frames } => format!("FIFO {frames} frames"),
        SpecAveraging::Exponential { time_constant } => {
            let t = format!("{:.3}", time_constant.0);
            let t = t.trim_end_matches('0').trim_end_matches('.');
            format!("exp τ {t} s")
        }
    }
}

/// Transfer averaging: `FIFO 8 blocks`, `exp τ 2 s`, as [`spec_averaging`] says a spectrum's.
pub fn tf_averaging(a: ac2_proto::model::TfAveraging) -> String {
    use ac2_proto::model::{SpecAveraging, TfAveraging};
    match a {
        TfAveraging::Fifo { blocks: 1 } => "FIFO 1 block".into(),
        TfAveraging::Fifo { blocks } => format!("FIFO {blocks} blocks"),
        TfAveraging::Exponential { time_constant } => {
            spec_averaging(SpecAveraging::Exponential { time_constant })
        }
    }
}

/// An FFT length as the measurement list and `ac2 meas list` state it: `65536 pt`.
pub fn fft_len(n: u32) -> String {
    format!("{n} pt")
}

/// What the multi-resolution bands trade, for a dialog: the longest and shortest window
/// (65 536 and 2048 points at 96 kHz, 32 768 and 1024 at 48 kHz).
pub const MULTIRES_HINT: &str = "0.68 s window at LF … 21 ms at HF";

/// How a spectrum resolves frequency, the same in a measurement row, legend, dialog and
/// the CLI: `65536 pt` for one FFT, `multi-res 1/48 oct` for the multi-resolution bands.
pub fn spec_resolution(r: ac2_proto::model::SpecResolution) -> String {
    use ac2_proto::model::SpecResolution;
    match r {
        SpecResolution::Fixed { fft_len: n } => fft_len(n),
        SpecResolution::Multi { grid } => format!("multi-res {}", resolution(grid)),
    }
}

/// `tone`, `density`: what a spectrum's levels are, as rows, menus and the CLI name it.
pub fn spec_level(l: ac2_proto::model::SpecLevel) -> &'static str {
    match l {
        ac2_proto::model::SpecLevel::Tone => "tone",
        ac2_proto::model::SpecLevel::Density => "density",
    }
}

/// The level mode a spectrum's row names, if any. An unmarked row reads tone level, as one
/// FFT always has; density, and tone on a multi-resolution spectrum (whose default is
/// density), are named.
pub fn spec_level_shown(
    resolution: ac2_proto::model::SpecResolution,
    level: ac2_proto::model::SpecLevel,
) -> Option<&'static str> {
    (level == ac2_proto::model::SpecLevel::Density
        || matches!(resolution, ac2_proto::model::SpecResolution::Multi { .. }))
    .then(|| spec_level(level))
}

/// What an `n`-point spectrum at `fs` on a device delivering `period` samples at a time
/// resolves, over how long a window, and how often it updates: `0.73 Hz bins · 1365 ms
/// window · 5.7 updates/s`. The update rate is the daemon's: a spectrum per hop
/// ([`ac2_proto::model::SpectrumConfig::display_hop`]), at most one per frame
/// ([`ac2_proto::model::SpectrumConfig::frame_hop`]); the spectrograph keeps a
/// row per update up to its [`crate::spectrograph::SLOTS_PER_S`] rows a second, which a
/// faster spectrum says (`· 94 updates/s, 30 rows/s`): a longer window resolves finer and
/// gives the spectrograph fewer rows.
pub fn fft_resolution(n: u32, fs: u32, period: u32) -> String {
    if n == 0 || fs == 0 {
        return NO_VALUE.to_string();
    }
    let bin = f64::from(fs) / f64::from(n);
    let window_s = f64::from(n) / f64::from(fs);
    let window = ms(window_s, if window_s < 0.1 { 1 } else { 0 });
    let hop = ac2_proto::model::SpectrumConfig::display_hop(n, fs, period)
        .max(ac2_proto::model::SpectrumConfig::frame_hop(fs, period));
    let rate = f64::from(fs) / f64::from(hop);
    let rows = crate::spectrograph::SLOTS_PER_S;
    let updates = fixed(rate, if rate < 10.0 { 1 } else { 0 });
    let rows = if rate > f64::from(rows) {
        format!(", {rows} rows/s")
    } else {
        String::new()
    };
    format!(
        "{} bins · {window} window · {updates} updates/s{rows}",
        freq_readout(bin)
    )
}

/// A measurement's own pane layout of `n` panes, as the list, the toasts and the CLI say
/// it: `1 own pane`, `3 own panes`.
pub fn own_panes(n: usize) -> String {
    match n {
        1 => "1 own pane".to_owned(),
        n => format!("{n} own panes"),
    }
}

/// A measurement's colour family as the operator names it: `colour 1` … `colour 8`, `grey`.
/// The CLI's `--colour` takes `1` … `8` and `grey`.
pub fn colour_family(c: ac2_proto::model::ColourFamily) -> String {
    match c {
        ac2_proto::model::ColourFamily::Hue { index } => format!("colour {}", index + 1),
        ac2_proto::model::ColourFamily::Neutral => "grey".into(),
    }
}

/// Absolute level with one decimal: `94.0`, `−23.5`.
pub fn level(v: f64) -> String {
    fixed(v, 1)
}

/// [`level`] of a reading whose unit stands elsewhere: signed on a digital scale, as
/// [`scaled_level`] writes it.
pub fn level_on(v: f64, scale: ac2_proto::model::LevelScale) -> String {
    match scale {
        ac2_proto::model::LevelScale::Dbfs => signed(v, 1),
        ac2_proto::model::LevelScale::DbSpl => level(v),
    }
}

/// A digital level, signed so a level above full scale cannot read as one below it:
/// `−40.0 dBFS`, `+3.0 dBFS`, `0.0 dBFS`.
pub fn dbfs(v: f64) -> String {
    with_unit(signed(v, 1), " dBFS")
}

/// A level with its scale's unit: `94.0 dB SPL`, `−20.0 dBFS` (signed, as [`dbfs`]). The
/// unit has no weighting: a level is shown this way next to its quantity's name (`LAeq`),
/// which carries it; without the name, [`LevelScale::weighted_unit`] says it. Bare `dB` is
/// for differences only.
///
/// [`LevelScale::weighted_unit`]: ac2_proto::model::LevelScale::weighted_unit
pub fn scaled_level(v: f64, scale: ac2_proto::model::LevelScale) -> String {
    match scale {
        ac2_proto::model::LevelScale::Dbfs => dbfs(v),
        ac2_proto::model::LevelScale::DbSpl => with_unit(level(v), " dB SPL"),
    }
}

/// A sound level in dB SPL, as limits are: `99.0 dB SPL`.
pub fn spl(v: f64) -> String {
    scaled_level(v, ac2_proto::model::LevelScale::DbSpl)
}

fn with_unit(num: String, unit: &str) -> String {
    if num == NO_VALUE { num } else { num + unit }
}

/// Age of displayed data: `0.4 s`, `9.9 s`, `12 s`, `3 min`, `2 h`, `3 d`.
/// Below 10 s one decimal, because the STALE threshold (1 s) is read against it.
pub fn age(seconds: f64) -> String {
    if !seconds.is_finite() || seconds < 0.0 {
        return NO_VALUE.to_string();
    }
    if seconds < 9.95 {
        format!("{} s", fixed(seconds, 1))
    } else if seconds < 59.5 {
        format!("{} s", fixed(seconds, 0))
    } else if seconds < 3600.0 {
        format!("{} min", (seconds / 60.0).floor().max(1.0))
    } else if seconds < 86_400.0 {
        format!("{} h", (seconds / 3600.0).floor())
    } else {
        format!("{} d", (seconds / 86_400.0).floor())
    }
}

/// Seconds until [`age`] of an age growing from `seconds` reads differently: a counting
/// `STALE · 4.2 s` needs redrawing ten times a second, `STALE · 3 min` once a minute.
pub fn age_changes_in(seconds: f64) -> f64 {
    if seconds.is_nan() || seconds == f64::INFINITY {
        return f64::INFINITY;
    }
    if seconds < 0.0 {
        return -seconds;
    }
    let next = if seconds < 9.95 {
        (((seconds * 10.0).round() + 0.5) / 10.0).min(9.95)
    } else if seconds < 59.5 {
        (seconds.round() + 0.5).min(59.5)
    } else if seconds < 3600.0 {
        (((seconds / 60.0).floor().max(1.0) + 1.0) * 60.0).min(3600.0)
    } else if seconds < 86_400.0 {
        (((seconds / 3600.0).floor() + 1.0) * 3600.0).min(86_400.0)
    } else {
        ((seconds / 86_400.0).floor() + 1.0) * 86_400.0
    };
    (next - seconds).max(0.0)
}

/// The step [`age`] counts in at `seconds`: 0.1 s, 1 s, a minute, an hour, a day.
pub fn age_step(seconds: f64) -> f64 {
    if seconds < 9.95 {
        0.1
    } else if seconds < 59.5 {
        1.0
    } else if seconds < 3600.0 {
        60.0
    } else if seconds < 86_400.0 {
        3600.0
    } else {
        86_400.0
    }
}

/// How long ago something happened, coarse: `just now`, `5 min ago`, `3 h ago`, `2 d ago`.
pub fn ago(seconds: f64) -> String {
    if !seconds.is_finite() || seconds < 0.0 {
        return NO_VALUE.to_string();
    }
    if seconds < 60.0 {
        "just now".to_string()
    } else if seconds < 3600.0 {
        format!("{} min ago", (seconds / 60.0).floor())
    } else if seconds < 86_400.0 {
        format!("{} h ago", (seconds / 3600.0).floor())
    } else {
        format!("{} d ago", (seconds / 86_400.0).floor())
    }
}

/// Duration of an integration interval: `12.0 s`, `1 min 23 s`, `2 h 05 min`.
pub fn duration(seconds: f64) -> String {
    if !seconds.is_finite() || seconds < 0.0 {
        return NO_VALUE.to_string();
    }
    if seconds < 60.0 {
        format!("{} s", fixed(seconds, 1))
    } else if seconds < 3600.0 {
        let s = seconds.floor() as u64;
        format!("{} min {:02} s", s / 60, s % 60)
    } else {
        let m = (seconds / 60.0).floor() as u64;
        format!("{} h {:02} min", m / 60, m % 60)
    }
}

/// Impulse-response amplitude, signed (polarity is what the linear view shows), three
/// significant digits re full scale: `+0.500 FS`, `−0.0123 FS`, `0 FS`.
pub fn amplitude_readout(v: f64) -> String {
    if !v.is_finite() {
        return NO_VALUE.to_string();
    }
    let r = round_sig(v, 3);
    if r == 0.0 {
        return "0 FS".to_string();
    }
    // Three significant digits whatever the decade, down to a millionth of full scale.
    let decimals = (2 - r.abs().log10().floor() as i32).clamp(0, 8) as usize;
    with_unit(signed(r, decimals), " FS")
}

/// A time on an impulse response, ms with the decimals one sample `dt_ms` apart needs
/// (at 48 kHz, 0.021 ms: two): `1.25 ms`, `−0.23 ms`; three without a spacing.
pub fn ir_time(t_ms: f64, dt_ms: f64) -> String {
    let decimals = if dt_ms > 0.0 && dt_ms.is_finite() {
        (-(dt_ms.log10()).floor()).clamp(0.0, 6.0) as usize
    } else {
        3
    };
    ms(t_ms / 1000.0, decimals)
}

/// Temperature: `20 °C`, `22.5 °C`, `−5 °C`.
pub fn celsius(t: f64) -> String {
    with_unit(fixed(t, needed_decimals(t, 1)), " °C")
}

#[cfg(test)]
mod tests;
