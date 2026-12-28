//! The stimulus bar's values as text: levels, bands, periods and sweeps written and read
//! back, and the steps the bar's wheel and buttons take.

use ac2_proto::model::{BandLimit, EssSpec};
use ac2_proto::units::{Dbfs, Hz};

use crate::format;

/// The lowest level the − button and ↓ reach: below it nothing measures above the noise.
pub const LEVEL_FLOOR: f64 = -90.0;

/// The level a rig starts at before the operator sets one: quiet enough for any system to
/// be switched on into, loud enough to read on a mic in a quiet room. A rig whose max level
/// is lower starts at its max level.
pub const DEFAULT_LEVEL: Dbfs = Dbfs(-50.0);

/// The level as the bar says it.
pub fn level_text(l: Dbfs) -> String {
    format::dbfs(l.0)
}

/// Running time: `0:42`, `12:03`.
pub fn running(seconds: f64) -> String {
    let s = seconds.max(0.0).floor() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// A noise's band: `full band`, `100 Hz–10 kHz`, `above 100 Hz`, `below 10 kHz`.
pub fn band_text(band: Option<&BandLimit>) -> String {
    match band.map(|b| (b.highpass, b.lowpass)) {
        None | Some((None, None)) => FULL_BAND.to_owned(),
        Some((Some(h), Some(l))) => format!("{}–{}", corner(h.0), corner(l.0)),
        Some((Some(h), None)) => format!("above {}", corner(h.0)),
        Some((None, Some(l))) => format!("below {}", corner(l.0)),
    }
}

/// A corner or a sweep's end as typed: `100 Hz`, `31.5 Hz`, `10 kHz`, `12.5 kHz`.
fn corner(hz: f64) -> String {
    let t = format::freq_tick(hz);
    match t.strip_suffix('k') {
        Some(k) => format!("{k} kHz"),
        None => format!("{t} Hz"),
    }
}

/// The band of a noise with no limit.
pub const FULL_BAND: &str = "full band";

/// A periodic noise's period: `65536 samples · 1.37 s` (the seconds at `rate_hz`).
pub fn period_text(period: u32, rate_hz: Option<u32>) -> String {
    match rate_hz.filter(|r| *r > 0) {
        Some(r) => format!(
            "{period} samples · {} s",
            format::fixed(f64::from(period) / f64::from(r), 2)
        ),
        None => format!("{period} samples"),
    }
}

/// A sweep's range and length: `20 Hz–20 kHz · 3 s × 2`.
pub fn sweep_text(sweep: &EssSpec, repeats: u8) -> String {
    format!(
        "{}–{} · {} s × {repeats}",
        corner(sweep.start.0),
        corner(sweep.end.0),
        format::fixed(sweep.duration.0, 1)
            .trim_end_matches(".0")
            .to_owned()
    )
}

/// Typed band corners: `full` (or nothing) for no limit; `100-10k` for both; `100-` a
/// high-pass alone, `-10k` a low-pass alone. Slopes are 24 dB/octave: steep enough to keep
/// a band-limited noise out of a driver it must not reach.
pub fn parse_band(text: &str, rate_hz: Option<u32>) -> Result<Option<BandLimit>, String> {
    let t = text.trim();
    if t.is_empty() || t.eq_ignore_ascii_case("full") || t.eq_ignore_ascii_case(FULL_BAND) {
        return Ok(None);
    }
    let Some((lo, hi)) = t.split_once(['-', '–']) else {
        return Err(BAND_FORMS.to_owned());
    };
    let corner = |s: &str| -> Result<Option<Hz>, String> {
        let s = s.trim();
        if s.is_empty() {
            return Ok(None);
        }
        crate::unit_text::in_field::<crate::unit_text::Freq>(s, "hz")
            .map(|f| Some(f.0))
            .map_err(|e| e.to_string())
    };
    let (highpass, lowpass) = (corner(lo)?, corner(hi)?);
    if let Some(fs) = rate_hz
        && [highpass, lowpass]
            .into_iter()
            .flatten()
            .any(|c| !band_fits(c, fs))
    {
        return Err(corner_above_half(fs));
    }
    if let (Some(h), Some(l)) = (highpass, lowpass)
        && h.0 >= l.0
    {
        return Err("the low corner must be below the high one".to_owned());
    }
    if highpass.is_none() && lowpass.is_none() {
        return Ok(None);
    }
    Ok(Some(BandLimit {
        highpass,
        lowpass,
        order: ac2_proto::model::FilterOrder::Fourth,
    }))
}

/// The band's text when Enter takes it in Settings: corners or `full` ([`parse_band`]);
/// nothing typed is no band, not the full one.
pub fn typed_band(text: &str, rate_hz: Option<u32>) -> Result<Option<BandLimit>, String> {
    if text.trim().is_empty() {
        return Err(BAND_FORMS.to_owned());
    }
    parse_band(text, rate_hz)
}

/// What a band is typed as, said when it cannot be read.
pub const BAND_FORMS: &str = "type corners as 100-10k, 100- or -10k, or full";

/// A typed period: a power of two in samples, 2^10 … 2^24.
pub fn parse_period(text: &str) -> Result<u32, String> {
    let (lo, hi) = crate::stimulus::PERIOD_RANGE;
    let refuse = || format!("a period is a power of two from {lo} to {hi} samples");
    let p: u32 = text.trim().parse().map_err(|_| refuse())?;
    if p.is_power_of_two() && (lo..=hi).contains(&p) {
        Ok(p)
    } else {
        Err(refuse())
    }
}

/// The level typed in the bar, checked against full scale and the max level.
pub fn parse_level(text: &str, ceiling: Option<Dbfs>) -> Result<Dbfs, String> {
    let v = crate::unit_text::in_field::<crate::unit_text::LevelDbfs>(text, "dbfs")
        .map_err(|e| e.to_string())?
        .0
        .0;
    if let Some(c) = ceiling
        && v > c.0
    {
        return Err(crate::stim_rows::above_max(c));
    }
    let floor = level_floor(ceiling);
    if v < floor {
        return Err(format!(
            "below the lowest level, {}",
            level_text(Dbfs(floor))
        ));
    }
    Ok(Dbfs(v))
}

/// The lowest level typed or stepped: [`LEVEL_FLOOR`], or a max level below it.
pub fn level_floor(ceiling: Option<Dbfs>) -> f64 {
    ceiling.map_or(LEVEL_FLOOR, |c| LEVEL_FLOOR.min(c.0))
}

/// `level` stepped by `db`: on a tenth of a decibel (so ↑ then ↓ returns exactly), then
/// kept between the floor and the max level (and 0 dBFS), never above the max level
/// whatever the rounding.
pub fn stepped_level(level: Dbfs, db: f64, ceiling: Option<Dbfs>) -> Dbfs {
    let top = ceiling.map_or(0.0, |c| c.0.min(0.0));
    let floor = level_floor(ceiling).min(top);
    let v = ((level.0 + db) * 10.0).round() / 10.0;
    Dbfs(v.clamp(floor, top))
}

/// A band corner the stream can carry: below half its sample rate.
pub fn band_fits(corner: Hz, rate_hz: u32) -> bool {
    corner.0 < f64::from(rate_hz) / 2.0
}

/// A band corner refused at `rate_hz`.
pub fn corner_above_half(rate_hz: u32) -> String {
    format!(
        "the corners must be below {}, half the sample rate",
        format::freq_exact(f64::from(rate_hz) / 2.0)
    )
}

/// A sine kept from before that the stream's rate cannot play: said once, as it falls
/// back.
pub fn sine_refit(was: Hz, now: Hz, rate_hz: u32) -> String {
    format!(
        "sine {} is above half the {} rate: back to {}",
        format::freq_exact(was.0),
        crate::audio::rate_text(rate_hz),
        format::freq_exact(now.0)
    )
}

/// A sine or band the stream's rate cannot carry while the stimulus is armed or playing:
/// nothing is changed under it until it stops.
pub fn refit_later(rate_hz: u32) -> String {
    format!(
        "the stimulus's sine or band does not fit the {} rate: it falls back once stopped",
        crate::audio::rate_text(rate_hz)
    )
}

/// A band kept from before with a corner the stream's rate cannot carry.
pub fn band_refit(rate_hz: u32) -> String {
    format!(
        "the noise band reaches half the {} rate: back to {FULL_BAND}",
        crate::audio::rate_text(rate_hz)
    )
}

/// The third-octave centre `steps` from `hz` (the nearest centre first), within the
/// sine's range: the mouse wheel over the frequency.
pub fn step_third_octave(hz: f64, steps: i32, rate_hz: Option<u32>) -> f64 {
    let all = &ac2_proto::model::THIRD_OCTAVE_NOMINAL_HZ;
    // Only the centres a sine can be played at: below half the sample rate.
    let fit = all
        .iter()
        .take_while(|c| rate_hz.is_none_or(|r| **c < f64::from(r) / 2.0))
        .count()
        .max(1);
    let centres = &all[..fit];
    let near = centres
        .iter()
        .enumerate()
        .min_by(|a, b| {
            (a.1.ln() - hz.ln())
                .abs()
                .total_cmp(&(b.1.ln() - hz.ln()).abs())
        })
        .map_or(0, |(i, _)| i as i32);
    // Off a centre, the first step lands on the nearest one in that direction.
    let at = centres[near as usize];
    let from = if (at - hz).abs() < 1e-6 * hz || steps == 0 {
        near
    } else if (at > hz) == (steps > 0) {
        near - steps.signum()
    } else {
        near
    };
    centres[(from + steps).clamp(0, centres.len() as i32 - 1) as usize]
}
