use super::*;
use crate::axis::Range;
use crate::view::{PlotChrome, SpectrumView};
use ac2_proto::GridDef;
use ac2_proto::units::{Hz, MeasId};

mod captions;
mod drawing;
mod harmonics;
mod mark;
mod min_max;
pub(crate) mod naked;
mod noise;
mod pointing;
mod smoothing;
mod tracking;

const SIZE: Viewport = Viewport::new(800.0, 400.0);

fn third_octaves() -> GridDef {
    let centres = (-17..=13)
        .map(|x| Hz(1000.0 * 10f64.powf(f64::from(x) / 10.0)))
        .collect();
    GridDef::IecBands {
        fraction: BandFraction::Third,
        centres,
    }
}

fn rta_trace<'a>(
    f: &'a [f64],
    e: &'a [(f64, f64)],
    level: &'a [f32],
    scale: LevelScale,
) -> SpectrumTrace<'a> {
    SpectrumTrace {
        weighting: None,
        key: TraceKey::Live(MeasId(1)),
        name: "RTA".into(),
        color: Color::WHITE,
        freqs: f,
        edges: e,
        level,
        drawn: None,
        validity: None,
        peak: None,
        min_max: None,
        tracked: None,
        scale,
        quantity: Quantity::Band,
        bin_hz: None,
        caption: format!(
            "{} · {}",
            fraction_label(BandFraction::Third),
            weighting_label(Weighting::A)
        ),
        freshness: None,
        stale: Vec::new(),
        clocks_lost: None,
        offset_db: 0.0,
        selected: false,
        compared: false,
        mic_range: None,
        bands: None,
        harmonics: None,
        captured_tones: &[],
        no_tone: None,
        noise: None,
        style: SpectrumStyle::Bars,
        layer: 0,
    }
}
