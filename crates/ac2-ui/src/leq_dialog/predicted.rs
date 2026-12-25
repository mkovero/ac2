//! The predicted window's row in the band section of the Leq dialog
//! (`docs/design/band-leq.md`, *The transfer*): off or on, its length, the day and the night
//! LAeq limit and the warn margin, as the band windows have theirs.

use ac2_proto::model::{LeqWindow, PredictedWindow, Weighting};
use ac2_proto::units::{Db, DbSpl, Seconds};

use super::number_text;

/// A cell of the predicted window's row, left to right.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PredictedCol {
    /// Off or on.
    On,
    Length,
    /// The limit 07:00–22:00.
    Day,
    /// The limit 22:00–07:00.
    Night,
    Margin,
}

impl PredictedCol {
    /// Left to right.
    pub const ALL: [PredictedCol; 5] = [
        PredictedCol::On,
        PredictedCol::Length,
        PredictedCol::Day,
        PredictedCol::Night,
        PredictedCol::Margin,
    ];

    /// Column heading.
    pub fn title(self) -> &'static str {
        match self {
            PredictedCol::On => "",
            PredictedCol::Length => "Predicted window",
            PredictedCol::Day => "Day limit (dB)",
            PredictedCol::Night => "Night limit (dB)",
            PredictedCol::Margin => "Warn within (dB)",
        }
    }

    pub(super) fn is_text(self) -> bool {
        matches!(
            self,
            PredictedCol::Day | PredictedCol::Night | PredictedCol::Margin
        )
    }
}

/// The predicted window being edited. Turned off it keeps what was set, for on again.
#[derive(Clone, Debug, PartialEq)]
pub struct PredictedRow {
    pub on: bool,
    pub seconds: u32,
    /// Typed limits; empty: none.
    pub day: String,
    pub night: String,
    /// Typed warn margin.
    pub margin: String,
}

impl PredictedRow {
    /// The row of `p`; `None`: off, LAeq 60 min without limits once on.
    pub(super) fn of(p: Option<&PredictedWindow>) -> Self {
        let limit = |l: Option<DbSpl>| l.map_or_else(String::new, |l| number_text(l.0));
        Self {
            on: p.is_some(),
            seconds: p.map_or(3600, |p| p.duration.0 as u32),
            day: limit(p.and_then(|p| p.day)),
            night: limit(p.and_then(|p| p.night)),
            margin: number_text(p.map_or(LeqWindow::DEFAULT_WARN_MARGIN_DB, |p| p.warn_margin.0)),
        }
    }

    /// The cell as the dialog shows it.
    pub fn cell(&self, c: PredictedCol) -> String {
        match c {
            PredictedCol::On => if self.on { "on" } else { "off" }.to_owned(),
            PredictedCol::Length => {
                ac2_scene::band_leq::window_name(f64::from(self.seconds), Weighting::A)
            }
            PredictedCol::Day => self.day.clone(),
            PredictedCol::Night => self.night.clone(),
            PredictedCol::Margin => self.margin.clone(),
        }
    }

    pub(super) fn text_mut(&mut self, c: PredictedCol) -> Option<&mut String> {
        match c {
            PredictedCol::Day => Some(&mut self.day),
            PredictedCol::Night => Some(&mut self.night),
            PredictedCol::Margin => Some(&mut self.margin),
            PredictedCol::On | PredictedCol::Length => None,
        }
    }

    /// The window, checked; `None`: off. Its cue is the cue rows'.
    pub(super) fn window(&self) -> Result<Option<PredictedWindow>, String> {
        if !self.on {
            return Ok(None);
        }
        let parse = |t: &str, what: &str| {
            ac2_scene::unit_text::in_field::<ac2_scene::unit_text::Gain>(t, "db")
                .map(|g| g.0.0)
                .map_err(|e| format!("predicted LAeq {what}: {e}"))
        };
        let limit = |t: &str, what: &str| {
            if t.trim().is_empty() {
                return Ok(None);
            }
            let v = parse(t, what)?;
            if !(0.0..=150.0).contains(&v) {
                return Err(format!(
                    "predicted LAeq {what}: a limit is 0 … 150 dB SPL (empty for none)"
                ));
            }
            Ok(Some(DbSpl(v)))
        };
        let margin = parse(&self.margin, "warn margin")?;
        if !(0.0..=20.0).contains(&margin) {
            return Err("predicted LAeq: the warn margin is 0 … 20 dB".into());
        }
        Ok(Some(PredictedWindow {
            duration: Seconds(f64::from(self.seconds)),
            day: limit(&self.day, "day limit")?,
            night: limit(&self.night, "night limit")?,
            warn_margin: Db(margin),
            cue: None,
        }))
    }
}
