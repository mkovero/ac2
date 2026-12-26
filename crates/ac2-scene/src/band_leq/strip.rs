//! The history strip under the bars: one band window over time against its limit, drawn as
//! the Leq windows' strip is.

use super::*;
use crate::leq::{
    DrawnStrip, LeqHistory, LeqStripView, StripOf, StripWindow, draw_strip, series_key,
};

/// The band window whose history the strip draws.
#[derive(Clone, Debug, PartialEq)]
pub struct ShownBand {
    /// Its index in the frame and the configuration.
    pub window: usize,
    pub id: BandWindowId,
    /// `63 Hz band LZeq 60 min`.
    pub name: String,
    /// Why it is this one, after its name: `worst band` while the strip follows the headline.
    pub note: Option<&'static str>,
}

/// The band of `t` a strip draws: the one picked, else the one `held` while it looks back,
/// each while the meter still has it; else the worst, else (nothing judged) the first bar.
/// `None` without a bar.
pub fn shown_band(
    t: &BandLeqText,
    pick: Option<BandWindowId>,
    held: Option<BandWindowId>,
) -> Option<ShownBand> {
    let find = |id: Option<BandWindowId>| {
        let id = id?;
        t.rows.iter().flat_map(|r| &r.bars).find(|b| b.id == id)
    };
    let at = |(row, bar): (usize, usize)| t.rows.get(row)?.bars.get(bar);
    let worst = t.worst.and_then(at);
    let picked = find(pick);
    let bar = picked
        .or_else(|| find(held))
        .or(worst)
        .or_else(|| at((0, 0)))?;
    let is_worst = worst.is_some_and(|w| w.id == bar.id);
    Some(ShownBand {
        window: bar.window,
        id: bar.id,
        name: bar.name.clone(),
        note: (picked.is_none() && is_worst).then_some("worst band"),
    })
}

/// The strip's band, its history and where it looks.
#[derive(Clone, Debug, PartialEq)]
pub struct BandStripView<'a> {
    pub shown: ShownBand,
    /// What was received of the band.
    pub history: &'a LeqHistory,
    /// The strip's length while live, s ([`crate::leq::band_history_span`]).
    pub live_s: f64,
    pub look: LeqStripView<'a>,
}

impl BandStripView<'_> {
    /// Draws it in `plot`; `pane` holds the cursor values' plate.
    pub(super) fn draw(
        &self,
        c: &mut Canvas,
        plot: Rect,
        pane: Rect,
        chrome: PlotChrome,
        theme: &Theme,
    ) -> DrawnStrip {
        let window = StripWindow {
            key: series_key(self.shown.id.duration, self.shown.id.weighting),
            name: self.shown.name.clone(),
            // Its limit steps between day and night: each point carries its own.
            limit: None,
        };
        let of = StripOf {
            windows: &[window],
            live_s: self.live_s,
            history: self.history,
            view: &self.look,
            shared: None,
            note: self.shown.note,
            fitted: true,
            pane,
        };
        draw_strip(c, &of, plot, chrome, theme)
    }
}
