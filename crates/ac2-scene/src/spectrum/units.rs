//! Units and captions: what a level value reads in, the axis unit for a bin width, and
//! the labels of a band fraction, weighting and window.

use ac2_proto::GridDef;
use ac2_proto::model::{CalState, TraceKind, TraceMeta};

use super::*;

/// The unit a value of `q` in `scale` reads in: `dBFS`, `dB SPL`, `dBFS/Hz`, `dB SPL/Hz`;
/// a level difference in `dB`, whatever scale its operands are in.
pub fn value_unit(scale: LevelScale, q: Quantity) -> &'static str {
    if q.is_difference() {
        return "dB";
    }
    match (scale, q.is_density()) {
        (LevelScale::Dbfs, false) => "dBFS",
        (LevelScale::DbSpl, false) => "dB SPL",
        (LevelScale::Dbfs, true) => "dBFS/Hz",
        (LevelScale::DbSpl, true) => "dB SPL/Hz",
    }
}

/// A level of `q` in `scale` with its unit, as a readout says it: `−23.5 dBFS`,
/// `+3.0 dBFS/Hz`, `94.0 dB SPL` ([`format::scaled_level`]: a digital level is signed, so
/// one above full scale cannot read as one below); a level difference `+3.2 dB`; a dash
/// for none. A digital level where nothing was measured reads `< −200.0 dBFS`
/// ([`format::MEASURED_DB_MIN`]).
pub fn level_text(v: f64, scale: LevelScale, q: Quantity) -> String {
    offset_level_text(v, 0.0, scale, q)
}

/// [`level_text`] of a level `v` drawn `offset_db` off what was measured: the floor is
/// drawn off by as much.
pub(crate) fn offset_level_text(v: f64, offset_db: f64, scale: LevelScale, q: Quantity) -> String {
    if q.is_difference() {
        return format::db_readout(v);
    }
    let text = |v| {
        let s = format::scaled_level(v, scale);
        if q.is_density() && s != format::NO_VALUE {
            s + "/Hz"
        } else {
            s
        }
    };
    match scale {
        LevelScale::Dbfs => format::over_floor(v, format::MEASURED_DB_MIN + offset_db, text),
        LevelScale::DbSpl => text(v),
    }
}

/// [`level_text`] with what the level is: `−23.5 dBFS (tone)`; a dash for none.
pub fn level_noted(v: f64, scale: LevelScale, q: Quantity) -> String {
    noted(level_text(v, scale, q), q)
}

/// A level's text `s` with what a level of `q` is.
pub(super) fn noted(s: String, q: Quantity) -> String {
    if s == format::NO_VALUE {
        s
    } else {
        format!("{s} ({})", quantity_note(q))
    }
}

/// What a value of `q` is, as the axis unit's parentheses say it: `tone`, `density`,
/// `band`, with the smoothing when there is one, and what it leaves out (`generator's
/// tones unsmoothed, rest 1/6 oct smoothed`): a tone of any other source is in the rest.
/// A tone and a density of the same signal differ by the bin width in dB, so a reading
/// without it can't be compared.
pub fn quantity_note(q: Quantity) -> String {
    match q {
        Quantity::Tone => "tone".to_string(),
        Quantity::Density => "density".to_string(),
        Quantity::Band => "band".to_string(),
        Quantity::Difference(None) | Quantity::BandDifference => LEVEL_DIFFERENCE.to_string(),
        Quantity::Difference(Some(f)) => format!("{LEVEL_DIFFERENCE}, {}", smoothed_text(f)),
        Quantity::SmoothedTone(f) => format!("tone, {}", smoothed_text(f)),
        Quantity::SmoothedDensity(f) => format!("density, {}", smoothed_text(f)),
        Quantity::SmoothedFloor(f) => {
            format!("{GENERATORS_TONES}, rest {}", smoothed_text(f))
        }
        Quantity::SmoothedDensityFloor(f) => {
            format!("density, {GENERATORS_TONES}, rest {}", smoothed_text(f))
        }
    }
}

/// What a difference of two levels is called where its unit is said.
pub(super) const LEVEL_DIFFERENCE: &str = "level difference";

/// What a smoothing leaves out while the generator's sine is read.
pub(super) const GENERATORS_TONES: &str = "generator's tones unsmoothed";

/// What a level read on one of those tones is.
pub(super) const GENERATORS_TONE: &str = "generator's tone, unsmoothed";

/// A reading `s` with the short form of its note, where the long one has no room:
/// `−110.0 dBFS (rest 1/6 oct smoothed)`, `−20.0 dBFS (tone, unsmoothed)`.
pub(crate) fn short_note(s: &str) -> String {
    s.replace(&format!("{GENERATORS_TONES}, "), "")
        .replace(GENERATORS_TONE, "tone, unsmoothed")
}

/// `1/6 oct smoothed`.
fn smoothed_text(f: SmoothingFraction) -> String {
    format!("{} smoothed", format::octave_fraction(f))
}

/// [`quantity_note`] of levels of `q` of which only some have the sine's tones kept out of
/// their smoothing: that the rest is smoothed holds of all.
pub(crate) fn rest_note(q: Quantity) -> String {
    match q.smoothing() {
        Some(f) if q.is_density() => format!("density, rest {}", smoothed_text(f)),
        Some(f) => format!("rest {}", smoothed_text(f)),
        None => quantity_note(q),
    }
}

/// Caption suffix for a calibrated trace (decisions 7a/7b): the calibration's age and the mic-curve note ([`crate::cal::curve_note`]: which curve was
/// subtracted, or why none was). Uncalibrated says nothing: the axis unit is dBFS. The age
/// is `captured − calibrated_at`, both on the daemon clock
/// (`docs/design/q7-calibration.md` §3), so no client clock offset enters it.
pub fn cal_caption(cal: CalStatus, curve: Option<&str>, captured: WallNs) -> String {
    let mut s = String::new();
    if let CalStatus::Verified { calibrated_at, .. } = cal {
        let age = captured.0.saturating_sub(calibrated_at.0) as f64 / 1e9;
        if let Some(t) = crate::cal::status_text(cal, age) {
            s.push_str(" · ");
            s.push_str(&t);
        }
    }
    if let Some(c) = curve {
        s.push_str(" · ");
        s.push_str(c);
    }
    s
}

/// What a narrowband level is "per": the FFT bin spacing of its grid.
///
/// The width named is the bin spacing `fs / N`, not the window's equivalent noise bandwidth.
/// With tone normalisation a broadband signal of density `S` reads `S · ENBW` in a bin, and
/// ENBW is 1.5 bins for Hann (1.76 dB above `S · fs / N`), 1.0 for rectangular, about 3.8
/// for flat-top: it is a property of the window, while the spacing is what the FFT length
/// sets and what every spectrum grid, live or stored, carries. The label's job is to say
/// which readings are comparable (same spacing and window: same broadband reading) and how
/// a change of FFT length moves broadband sound (3 dB per doubling, whatever the window);
/// a noise density would need the window's ENBW and is not what this axis claims.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BinWidth {
    /// Not an FFT grid (an imported spectrum on another grid).
    Unknown,
    /// Spacing, Hz.
    Hz(f64),
    /// Curves on different spacings share the axis.
    Mixed,
    /// A multi-resolution spectrum: each column's bandwidth is its window's, wider the
    /// higher the column.
    MultiRes,
}

impl BinWidth {
    pub fn of(bin_hz: Option<f64>) -> Self {
        bin_hz.map_or(BinWidth::Unknown, BinWidth::Hz)
    }
}

/// Axis unit, longest form: `dBFS per 1.46 Hz bin (tone)`, `dB SPL (band)`,
/// `dBFS per 11.7 Hz bin (tone, 1/6 oct smoothed)`, `dBFS/Hz (density, multi-res)`.
pub fn level_unit(scale: LevelScale, q: Quantity, bin: BinWidth) -> String {
    level_unit_forms(scale, q, bin).swap_remove(0)
}

/// The axis unit from its longest form to its shortest, for a pane too narrow for the full
/// one: what goes first is what the pane title or the RTA's own axis also says (`tone`,
/// the smoothing), the scale always stays.
pub fn level_unit_forms(scale: LevelScale, q: Quantity, bin: BinWidth) -> Vec<String> {
    let smoothed = q.smoothing().map(|f| {
        if q.tones_out() {
            format!("rest {}", smoothed_text(f))
        } else {
            smoothed_text(f)
        }
    });
    unit_forms_noted(scale, q, bin, quantity_note(q), smoothed)
}

/// [`level_unit_forms`] for curves of `q` of which only some have the sine's tones kept
/// out of their smoothing ([`rest_note`]).
pub(super) fn rest_unit_forms(scale: LevelScale, q: Quantity, bin: BinWidth) -> Vec<String> {
    unit_forms_noted(scale, q, bin, rest_note(q), Some(rest_note(q)))
}

/// The forms with `note` in the longest's parentheses and `smoothed` (the smoothing alone)
/// in the next one's.
fn unit_forms_noted(
    scale: LevelScale,
    q: Quantity,
    bin: BinWidth,
    note: String,
    smoothed: Option<String>,
) -> Vec<String> {
    if q.is_difference() {
        // The bin width cancels in a difference as the scale's reference does.
        let mut v = vec![
            format!("dB ({note})"),
            format!("dB ({LEVEL_DIFFERENCE})"),
            "dB".to_owned(),
        ];
        v.dedup();
        return v;
    }
    let s = scale.unit();
    if q.is_density() {
        // A density is per hertz whatever the bin width: no bin to name.
        let d = value_unit(scale, q);
        let what = note;
        let mut v = match bin {
            BinWidth::MultiRes => vec![format!("{d} ({what}, multi-res)")],
            _ => vec![],
        };
        v.push(format!("{d} ({what})"));
        if smoothed.is_some() {
            v.push(format!("{d} (density)"));
        }
        v.push(d.to_string());
        v.dedup();
        return v;
    }
    let tone = note;
    let mut v = match (q, bin) {
        (Quantity::Band, _) => vec![format!("{s} (band)")],
        (_, BinWidth::Unknown) => vec![format!("{s} ({tone})")],
        (_, BinWidth::Hz(b)) => {
            let per = format!("{s} per {} bin", format::freq_readout(b));
            let mut v = vec![format!("{per} ({tone})")];
            if let Some(sm) = &smoothed {
                v.push(format!("{per} ({sm})"));
            }
            v.push(per);
            v.push(format!("{s}/bin"));
            v
        }
        (_, BinWidth::MultiRes) => {
            let mut v = vec![format!("{s} ({tone}, multi-res)")];
            if let Some(sm) = &smoothed {
                v.push(format!("{s} ({sm}, multi-res)"));
            }
            v.push(format!("{s} (multi-res)"));
            v
        }
        (_, BinWidth::Mixed) => {
            let per = format!("{s} per bin, mixed widths");
            vec![format!("{per} ({tone})"), per, format!("{s}/bin")]
        }
    };
    v.push(s.to_string());
    v.dedup();
    v
}

/// What the level axis of a narrowband spectrum or a level difference of quantity `q`
/// means, for its tooltip and the help.
pub fn narrow_unit_help(q: Quantity, bin: BinWidth) -> String {
    if q.is_difference() {
        "One level less another: 0 dB where they are equal".to_owned()
    } else if q.is_density() {
        density_unit_help()
    } else {
        tone_unit_help(bin)
    }
}

/// What a density axis means. The user guide's "What the spectrum's level means" says why.
pub fn density_unit_help() -> String {
    "Power per hertz: noise reads true, a sine reads low".to_owned()
}

/// What the level axis of a narrowband spectrum means, for its tooltip and the help.
pub fn tone_unit_help(bin: BinWidth) -> String {
    let per = match bin {
        BinWidth::MultiRes => return "Tone level: a sine reads its RMS, noise tilts up".into(),
        BinWidth::Hz(b) => format!("Level per bin ({})", format::freq_readout(b)),
        BinWidth::Mixed | BinWidth::Unknown => "Level per bin".to_owned(),
    };
    format!("{per}: a sine reads its RMS, noise reads low")
}

/// `1/3 oct`.
pub fn fraction_label(f: BandFraction) -> String {
    format!("1/{} oct", f.b())
}

/// `A-weighted`, `C-weighted`, `Z (unweighted)`.
pub fn weighting_label(w: Weighting) -> &'static str {
    match w {
        Weighting::A => "A-weighted",
        Weighting::C => "C-weighted",
        Weighting::Z => "Z (unweighted)",
    }
}

/// The weighting of an RTA's bands ([`weighting_label`]); `weighting not recorded` for
/// stored bands older than its keeping.
pub fn rta_weighting(w: Option<Weighting>) -> &'static str {
    w.map_or("weighting not recorded", weighting_label)
}

/// The caption of a stored spectrum or RTA: `stored`, an RTA's bands and weighting as its
/// live curve names them (`stored · 1/3 oct · A-weighted`), then the mic curve's note.
/// Levels scaled by a calibration made with another mic than the one measured with name
/// that mic first: they are off by the two mics' difference.
pub fn stored_caption(t: &TraceMeta, grid: &GridDef) -> String {
    let mut parts = vec!["stored".to_owned()];
    if let (CalState::Calibrated { key, .. }, Some(mic)) = (&t.cal, &t.mic)
        && key.mic != mic.name
    {
        parts.push(format!("calibrated with another mic ({})", key.mic));
    }
    if let TraceKind::Rta { weighting, .. } = t.kind {
        if let GridDef::IecBands { fraction, .. } = grid {
            parts.push(fraction_label(*fraction));
        }
        parts.push(rta_weighting(weighting).to_owned());
    }
    parts.extend(crate::trace::curve_note(
        t.mic.as_ref(),
        t.mic_curve.as_deref(),
    ));
    parts.join(" · ")
}

pub fn window_label(w: Window) -> &'static str {
    match w {
        Window::Hann => "Hann window",
        Window::BlackmanHarris4 => "Blackman-Harris window",
        Window::FlatTop => "flat-top window",
        Window::Rectangular => "rectangular window",
    }
}
