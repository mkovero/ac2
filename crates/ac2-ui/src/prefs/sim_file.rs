//! The `[simulation]` table of `ui.toml`: how the simulations started from the app run, each
//! value written only when it is not the default. A value out of range reads as its default.

use ac2_proto::units::{Hz, Seconds};
use ac2_scene::sim_rows::SimSetup;
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct SimFile {
    #[serde(skip_serializing_if = "Option::is_none")]
    rays: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    order: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    budget_s: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    seed: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    map_spacing_m: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    map_band_hz: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    map_window_s: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    map_order: Option<u8>,
}

/// `v` unless it is the default.
fn changed<T: PartialEq>(v: T, default: T) -> Option<T> {
    (v != default).then_some(v)
}

impl SimFile {
    /// The table of `s`; `None` when every value is the default.
    pub(super) fn of(s: &SimSetup) -> Option<Self> {
        let d = SimSetup::default();
        let f = Self {
            rays: changed(s.run.rays_per_band, d.run.rays_per_band),
            order: changed(s.run.image_order, d.run.image_order),
            budget_s: changed(s.run.budget.0, d.run.budget.0),
            seed: changed(s.run.seed, d.run.seed),
            map_spacing_m: changed(s.map_spacing, d.map_spacing),
            map_band_hz: s.map_band.map(|b| b.0),
            map_window_s: changed(s.map_window.0, d.map_window.0),
            map_order: changed(s.map_order, d.map_order),
        };
        changed(f, Self::default())
    }

    /// The setup read, each value the daemon would refuse at its default.
    pub(super) fn setup(self) -> SimSetup {
        let d = SimSetup::default();
        let mut s = d;
        s.run.rays_per_band = self.rays.unwrap_or(d.run.rays_per_band);
        s.run.image_order = self.order.unwrap_or(d.run.image_order);
        s.run.budget = self.budget_s.map_or(d.run.budget, Seconds);
        s.run.seed = self.seed.unwrap_or(d.run.seed);
        s.map_spacing = self.map_spacing_m.unwrap_or(d.map_spacing);
        s.map_band = self.map_band_hz.map(Hz);
        s.map_window = self.map_window_s.map_or(d.map_window, Seconds);
        s.map_order = self.map_order.unwrap_or(d.map_order);
        let checked = s.checked();
        if checked != s {
            tracing::warn!("ui.toml: a [simulation] value is out of range: its default is used");
        }
        checked
    }
}
