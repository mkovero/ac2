//! The math dialog's alignment rows: the overlap band (asked, prefilled from where the
//! daemon finds the two curves alike) and the longest delay to look at.

use ac2_proto::model::{ALIGN_MAX_DELAY_DEFAULT, AlignBand, Operand};
use ac2_proto::units::{Hz, Seconds};
use ac2_scene::unit_text::{Freq, Time, in_field};

use super::{Choice, MathForm, Picks};
use crate::forms::{Field, FieldId, Form};

/// The two curves of an alignment, A and B.
pub type Pair = (Operand, Operand);

/// What the daemon answers of the pairs asked about while the dialog is open.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Bands {
    /// Asked, so not asked again for every frame.
    asked: Vec<Pair>,
    /// Where they overlap.
    found: Vec<(Pair, AlignBand)>,
    /// When a pair without an answer may be asked about again, on the app's clock (s).
    again_s: f64,
}

/// How long after no answer the dialog asks again: a live curve whose averaging has just
/// begun has its first columns within a second or so.
const ASK_AGAIN_S: f64 = 1.0;

/// The band row's hint, when the band is prefilled.
pub const PREFILLED: &str = "where both curves are alike: check it";
/// The band row's hint, when the curves did not say.
pub const ASKED: &str = "type where the two overlap";

/// A frequency as the band rows hold it: `65 Hz`, `1300 Hz`.
pub(super) fn hz_text(hz: f64) -> String {
    format!("{hz} Hz")
}

/// A delay as the max-delay row holds it.
pub(super) fn ms_text(s: Seconds) -> String {
    format!("{} ms", (s.0 * 1e6).round() / 1e3)
}

/// The max-delay row's text for a new alignment.
pub(super) fn default_max_delay() -> String {
    ms_text(ALIGN_MAX_DELAY_DEFAULT)
}

impl MathForm {
    /// The band where A's and B's curves overlap, as the rows hold it; `None` until the
    /// daemon says, and where it finds none.
    pub(super) fn band_prefill(
        &self,
        a: Option<Operand>,
        b: Option<Operand>,
    ) -> Option<(String, String)> {
        let pair = a.zip(b)?;
        let (_, band) = self.bands.found.iter().find(|(p, _)| *p == pair)?;
        Some(band_texts(*band))
    }
}

impl MathForm {
    /// An alignment's rows after B: the band (following A and B while it still holds what
    /// was prefilled) and the max delay.
    pub(super) fn align_fields(&mut self, p: &mut Picks, fields: &mut Vec<Field>) {
        let prefill = self.band_prefill(p.a, p.b);
        if p.band == self.auto_band || (p.band.0.is_empty() && p.band.1.is_empty()) {
            self.auto_band = prefill.clone().unwrap_or_default();
            p.band = self.auto_band.clone();
        }
        let hint = if prefill.as_ref() == Some(&p.band) {
            PREFILLED
        } else if p.band.0.is_empty() && p.band.1.is_empty() {
            ASKED
        } else {
            ""
        };
        fields.push(Field::text(
            FieldId::AlignFrom,
            "Overlap from",
            p.band.0.clone(),
            hint,
        ));
        fields.push(Field::text(
            FieldId::AlignTo,
            "Overlap to",
            p.band.1.clone(),
            "",
        ));
        fields.push(Field::text(
            FieldId::MaxDelay,
            "Max delay",
            p.max_delay.clone(),
            "the longest delay looked at",
        ));
    }
}

impl Form {
    /// The pair whose overlap the rows want and nobody asked the daemon for yet at `now_s`;
    /// from now on it counts as asked.
    pub(crate) fn ask_overlap(&mut self, now_s: f64) -> Option<Pair> {
        let p = self.picks()?;
        let pair = p.a.zip(p.b).filter(|_| p.choice == Choice::Align)?;
        let bands = &mut self.math.as_mut()?.bands;
        if bands.asked.contains(&pair) || now_s < bands.again_s {
            return None;
        }
        bands.asked.push(pair);
        Some(pair)
    }

    /// The daemon found no overlap of `pair`, or did not answer: asked again a while after
    /// `now_s`.
    pub(crate) fn overlap_not_found(&mut self, pair: Pair, now_s: f64) {
        if let Some(m) = self.math.as_mut() {
            m.bands.asked.retain(|p| *p != pair);
            m.bands.again_s = now_s + ASK_AGAIN_S;
        }
    }

    /// The daemon found `pair` overlapping in `band`.
    pub fn overlap_found(&mut self, pair: Pair, band: AlignBand) {
        if let Some(m) = self.math.as_mut() {
            m.bands.found.push((pair, band));
            self.math_changed();
        }
    }

    /// The math dialog's operator set to align (Alt+M), the focus on B.
    pub fn choose_align(&mut self) {
        if let Some(mut p) = self.picks() {
            p.choice = Choice::Align;
            self.lay_out(p, Some(FieldId::OperandB));
        }
    }

    /// The typed overlap band and max delay.
    pub(super) fn align_rows(&self) -> Result<(AlignBand, Seconds), String> {
        let hz = |id: FieldId, what: &str| {
            in_field::<Freq>(self.text(id), "hz")
                .map(|f| f.0)
                .map_err(|e| format!("overlap {what}: {}", e.0))
        };
        let band = AlignBand {
            lo_hz: hz(FieldId::AlignFrom, "from")?,
            hi_hz: hz(FieldId::AlignTo, "to")?,
        };
        if !band.is_valid() {
            return Err("the overlap band needs from below to (Hz)".into());
        }
        let max_delay = in_field::<Time>(self.text(FieldId::MaxDelay), "ms")
            .map(|t| t.0)
            .map_err(|e| format!("max delay: {}", e.0))?;
        Ok((band, max_delay))
    }
}

/// `band` as the rows hold it.
pub(super) fn band_texts(band: AlignBand) -> (String, String) {
    let Hz(lo) = band.lo_hz;
    let Hz(hi) = band.hi_hz;
    (hz_text(lo), hz_text(hi))
}
