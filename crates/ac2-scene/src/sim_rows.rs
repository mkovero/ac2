//! The simulation rows of Settings › Display: how the room simulations this app starts
//! run ([`SimSetup`]), each value shown, stepped and read as typed.

use ac2_proto::model::{SimMapRequest, SimSettings};
use ac2_proto::units::{Hz, Seconds};

use crate::unit_text::{Distance, Time, in_field};

/// How the simulations started from the app run: *Simulate room* and *Fit simulation to
/// walk* with `run`, *Coverage map* with the rest.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SimSetup {
    pub run: SimSettings,
    /// The map's grid spacing, metres.
    pub map_spacing: f64,
    /// The octave band mapped; `None`: every band summed.
    pub map_band: Option<Hz>,
    /// Energy counted after the direct sound.
    pub map_window: Seconds,
    /// The map's reflection order.
    pub map_order: u8,
}

impl Default for SimSetup {
    fn default() -> Self {
        Self {
            run: SimSettings::default(),
            map_spacing: SimMapRequest::DEFAULT_SPACING_M,
            map_band: None,
            map_window: Seconds(SimMapRequest::DEFAULT_WINDOW_S),
            map_order: SimMapRequest::DEFAULT_IMAGE_ORDER,
        }
    }
}

/// The octave bands a map can be of, Hz.
pub const MAP_BANDS_HZ: [f64; 7] = [125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0];
/// The widest grid spacing typed, metres.
pub const MAX_SPACING_M: f64 = 1000.0;
/// The highest seed typed: what the settings file can hold.
pub const MAX_SEED: u64 = i64::MAX as u64;

/// A row of the simulation settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SimRow {
    Rays,
    Order,
    Budget,
    Seed,
    MapSpacing,
    MapBand,
    MapWindow,
    MapOrder,
}

/// The settings section of the rows.
pub const SIM_SECTION: &str = "Simulation";

impl SimRow {
    /// The rows, top to bottom.
    pub const ALL: [SimRow; 8] = [
        SimRow::Rays,
        SimRow::Order,
        SimRow::Budget,
        SimRow::Seed,
        SimRow::MapSpacing,
        SimRow::MapBand,
        SimRow::MapWindow,
        SimRow::MapOrder,
    ];

    pub fn title(self) -> &'static str {
        match self {
            SimRow::Rays => "Rays",
            SimRow::Order => "Reflection order",
            SimRow::Budget => "Time budget",
            SimRow::Seed => "Seed",
            SimRow::MapSpacing => "Map grid spacing",
            SimRow::MapBand => "Map octave band",
            SimRow::MapWindow => "Map energy window",
            SimRow::MapOrder => "Map reflection order",
        }
    }

    /// The hint line under the row.
    pub fn hint(self) -> &'static str {
        match self {
            SimRow::Rays => "For the next simulation or fit: rays per octave band, 1 … 1000000.",
            SimRow::Order => "For the next simulation or fit: reflections per early path, 0 … 4.",
            SimRow::Budget => {
                "For the next simulation or fit: longest ray tracing per pass, up to 600 s."
            }
            SimRow::Seed => "For the next simulation or fit: the same seed gives the same result.",
            SimRow::MapSpacing => "For the next coverage map: the width of a cell, e.g. 0.5 m.",
            SimRow::MapBand => "For the next coverage map: one octave band, or all summed.",
            SimRow::MapWindow => {
                "For the next coverage map: energy counted after the direct sound, up to 500 ms."
            }
            SimRow::MapOrder => "For the next coverage map: reflections per path, 0 … 4.",
        }
    }

    /// The row takes typed text; the others step with ←/→.
    pub fn typed(self) -> bool {
        !matches!(self, SimRow::Order | SimRow::MapBand | SimRow::MapOrder)
    }
}

impl SimSetup {
    /// The row's value as shown.
    pub fn value(&self, row: SimRow) -> String {
        match row {
            SimRow::Rays => format!("{} per octave band", self.run.rays_per_band),
            SimRow::Order => self.run.image_order.to_string(),
            SimRow::Budget => format!("{} s per pass", self.run.budget.0),
            SimRow::Seed => self.run.seed.to_string(),
            SimRow::MapSpacing => format!("{} m", self.map_spacing),
            SimRow::MapBand => match self.map_band {
                Some(Hz(hz)) => crate::format::freq_edge(hz),
                None => "every band summed".to_owned(),
            },
            SimRow::MapWindow => format!("{} ms", (self.map_window.0 * 1e6).round() / 1e3),
            SimRow::MapOrder => self.map_order.to_string(),
        }
    }

    /// ←/→ on a choice row, stopping at the ends; a typed row stays.
    pub fn step(&mut self, row: SimRow, d: i32) {
        let order = |o: u8| {
            let top = i32::from(SimSettings::MAX_IMAGE_ORDER);
            (i32::from(o) + d.signum()).clamp(0, top) as u8
        };
        match row {
            SimRow::Order => self.run.image_order = order(self.run.image_order),
            SimRow::MapOrder => self.map_order = order(self.map_order),
            SimRow::MapBand => {
                // Every band first, then the bands upwards.
                let at = self
                    .map_band
                    .and_then(|b| MAP_BANDS_HZ.iter().position(|x| *x == b.0))
                    .map_or(0, |i| i as i32 + 1);
                let to = (at + d.signum()).clamp(0, MAP_BANDS_HZ.len() as i32);
                self.map_band = usize::try_from(to - 1).ok().map(|i| Hz(MAP_BANDS_HZ[i]));
            }
            SimRow::Rays
            | SimRow::Budget
            | SimRow::Seed
            | SimRow::MapSpacing
            | SimRow::MapWindow => {}
        }
    }

    /// Enter on a typed row: the value typed, or why it is refused (nothing changed).
    pub fn enter(&mut self, row: SimRow, text: &str) -> Result<(), String> {
        let text = text.trim();
        match row {
            SimRow::Rays => {
                self.run.rays_per_band = text
                    .parse()
                    .ok()
                    .filter(|n| rays_ok(*n))
                    .ok_or_else(|| format!("type whole rays, 1 … {}", SimSettings::MAX_RAYS))?;
            }
            SimRow::Budget => {
                self.run.budget = in_field::<Time>(text, "s")
                    .ok()
                    .map(|t| t.0)
                    .filter(|t| budget_ok(*t))
                    .ok_or_else(|| {
                        format!(
                            "type a time above 0 s, at most {} s (e.g. 10 s)",
                            SimSettings::MAX_BUDGET_S
                        )
                    })?;
            }
            SimRow::Seed => {
                self.run.seed = text
                    .parse()
                    .ok()
                    .filter(|n| *n <= MAX_SEED)
                    .ok_or_else(|| format!("type a whole number, 0 … {MAX_SEED}"))?;
            }
            SimRow::MapSpacing => {
                // A bare number is metres, as the row shows it.
                self.map_spacing = text
                    .parse::<Distance>()
                    .or_else(|_| format!("{text} m").parse::<Distance>())
                    .ok()
                    .map(|d| d.0)
                    .filter(|m| spacing_ok(*m))
                    .ok_or_else(|| {
                        format!("type a length above 0 m, at most {MAX_SPACING_M} m (e.g. 0.5 m)")
                    })?;
            }
            SimRow::MapWindow => {
                self.map_window = in_field::<Time>(text, "ms")
                    .ok()
                    .map(|t| t.0)
                    .filter(|t| window_ok(*t))
                    .ok_or_else(|| {
                        format!(
                            "type a time above 0 ms, at most {} ms (e.g. 50 ms)",
                            SimMapRequest::MAX_WINDOW_S * 1e3
                        )
                    })?;
            }
            SimRow::Order | SimRow::MapBand | SimRow::MapOrder => {}
        }
        Ok(())
    }

    /// `self` with each value the daemon would refuse at its default: a settings file can be
    /// edited by hand.
    pub fn checked(mut self) -> Self {
        let d = Self::default();
        if !rays_ok(self.run.rays_per_band) {
            self.run.rays_per_band = d.run.rays_per_band;
        }
        if self.run.image_order > SimSettings::MAX_IMAGE_ORDER {
            self.run.image_order = d.run.image_order;
        }
        if !budget_ok(self.run.budget) {
            self.run.budget = d.run.budget;
        }
        if !spacing_ok(self.map_spacing) {
            self.map_spacing = d.map_spacing;
        }
        self.map_band = self.map_band.filter(|b| MAP_BANDS_HZ.contains(&b.0));
        if !window_ok(self.map_window) {
            self.map_window = d.map_window;
        }
        if self.map_order > SimSettings::MAX_IMAGE_ORDER {
            self.map_order = d.map_order;
        }
        self
    }
}

fn rays_ok(n: u32) -> bool {
    (1..=SimSettings::MAX_RAYS).contains(&n)
}

fn budget_ok(t: Seconds) -> bool {
    t.0 > 0.0 && t.0 <= SimSettings::MAX_BUDGET_S
}

fn spacing_ok(m: f64) -> bool {
    m > 0.0 && m <= MAX_SPACING_M
}

fn window_ok(t: Seconds) -> bool {
    t.0 > 0.0 && t.0 <= SimMapRequest::MAX_WINDOW_S
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_read_and_are_typed_with_their_units() {
        let mut s = SimSetup::default();
        assert_eq!(
            SimRow::ALL.map(|r| s.value(r)),
            [
                "20000 per octave band",
                "3",
                "10 s per pass",
                "0",
                "1 m",
                "every band summed",
                "50 ms",
                "2"
            ]
        );
        for (row, text, shown) in [
            (SimRow::Rays, "50000", "50000 per octave band"),
            (SimRow::Budget, "500 ms", "0.5 s per pass"),
            (SimRow::Budget, "60", "60 s per pass"),
            (SimRow::Seed, "7", "7"),
            (SimRow::MapSpacing, "50cm", "0.5 m"),
            (SimRow::MapSpacing, "2", "2 m"),
            (SimRow::MapWindow, "80", "80 ms"),
        ] {
            assert_eq!(s.enter(row, text), Ok(()), "{row:?} {text}");
            assert_eq!(s.value(row), shown);
        }
        assert_eq!(s, s.checked());
    }

    #[test]
    fn what_the_daemon_would_refuse_is_refused_here_and_changes_nothing() {
        let before = SimSetup::default();
        for (row, text, why) in [
            (SimRow::Rays, "0", "type whole rays, 1 … 1000000"),
            (SimRow::Rays, "1000001", "type whole rays, 1 … 1000000"),
            (
                SimRow::Budget,
                "601",
                "type a time above 0 s, at most 600 s (e.g. 10 s)",
            ),
            (
                SimRow::MapSpacing,
                "0",
                "type a length above 0 m, at most 1000 m (e.g. 0.5 m)",
            ),
            (
                SimRow::MapWindow,
                "501",
                "type a time above 0 ms, at most 500 ms (e.g. 50 ms)",
            ),
            (
                SimRow::Seed,
                "-1",
                "type a whole number, 0 … 9223372036854775807",
            ),
        ] {
            let mut s = before;
            assert_eq!(s.enter(row, text), Err(why.to_owned()), "{row:?} {text}");
            for bad in ["", "many", "NaN", "inf"] {
                assert!(s.enter(row, bad).is_err(), "{row:?} {bad:?}");
            }
            assert_eq!(s, before);
        }
    }

    #[test]
    fn choices_stop_at_their_ends() {
        let mut s = SimSetup::default();
        let mut seen = Vec::new();
        for _ in 0..9 {
            s.step(SimRow::MapBand, 1);
            seen.push(s.value(SimRow::MapBand));
        }
        assert_eq!(seen[0], "125 Hz");
        assert_eq!(seen[6], "8 kHz");
        assert_eq!(seen[8], "8 kHz");
        for _ in 0..9 {
            s.step(SimRow::MapBand, -1);
            s.step(SimRow::Order, 1);
            s.step(SimRow::MapOrder, -1);
        }
        assert_eq!((s.map_band, s.run.image_order, s.map_order), (None, 4, 0));
    }

    #[test]
    fn a_hand_edited_value_out_of_range_reads_as_its_default() {
        let mut s = SimSetup::default();
        s.run.rays_per_band = 0;
        s.run.image_order = 9;
        s.run.budget = Seconds(f64::NAN);
        s.map_spacing = -1.0;
        s.map_band = Some(Hz(100.0));
        s.map_window = Seconds(9.0);
        s.map_order = 5;
        assert_eq!(s.checked(), SimSetup::default());
    }

    #[test]
    fn hints_are_one_short_line() {
        for r in SimRow::ALL {
            assert!(r.hint().chars().count() <= 80, "{}", r.hint());
        }
    }
}
