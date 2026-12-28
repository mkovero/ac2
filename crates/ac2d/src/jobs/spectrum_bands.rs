//! The windows behind a spectrum's columns and when their audio was, as its frames state
//! them.

use ac2_core::spectrum::SpectrumAnalyzer;
use ac2_proto::frame::{AudioCentre, SpecBand, SpecBands};
use ac2_proto::model::Unresolved;
use ac2_proto::units::{Hz, Seconds};

use super::{Engine, Spectrum};

impl Spectrum {
    /// The multi-resolution bands as of audio ending at `end`; `None` for one FFT.
    pub(super) fn bands(&self, end: u64) -> Option<Box<SpecBands>> {
        let Engine::Multi(e) = &self.engine else {
            return None;
        };
        let fs = self.fs();
        let now = self.end.unwrap_or(0);
        let bands = e
            .analyzer
            .ladder()
            .bands
            .iter()
            .enumerate()
            .map(|(b, band)| SpecBand {
                window: Seconds(band.window_s(fs)),
                hop: Seconds(band.hop_s(fs)),
                sole: Hz(band.anchor_hz),
                age: e.analyzer.samples_since_frame(b).map(|since| {
                    let band_end = now.saturating_sub(since);
                    Seconds(end.saturating_sub(band_end) as f64 / fs)
                }),
            })
            .collect();
        Some(Box::new(SpecBands {
            bands,
            unresolved: Unresolved {
                resolution: e.resolution,
                ranges: e.unresolved.clone(),
            },
        }))
    }

    /// When the audio behind the columns was, against audio ending at `end`.
    pub(super) fn centres(&self, end: u64) -> Vec<AudioCentre> {
        let ahead = self.end.unwrap_or(0) as f64 - end as f64;
        let of = |hz: f64, a: &SpectrumAnalyzer| {
            Some(AudioCentre {
                at: Hz(hz),
                age: Seconds((a.centre_age_samples()? - ahead) / self.fs()),
                hop: Seconds(a.config().hop as f64 / self.fs()),
            })
        };
        match &self.engine {
            Engine::Fixed(e) => of(0.0, &e.analyzer).into_iter().collect(),
            Engine::Multi(e) => (e.analyzer.bands())
                .filter_map(|(hz, a)| of(hz, a))
                .collect(),
        }
    }
}
