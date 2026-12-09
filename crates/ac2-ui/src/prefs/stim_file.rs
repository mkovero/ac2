//! The `[stimulus."<rig id>"]` tables of `ui.toml`: the rig's own (ad-hoc) generator as
//! last set in the stimulus bar, kept as its spec's signal: the level and what plays, in
//! the wire's shape. Where it plays is kept per output device in `[stimulus_outputs]`.
//!
//! ```toml
//! [stimulus."000000000000fa4e".signal]
//! type = "sine"
//! freq = 997.0
//! on_bin = true
//! level = -32.0
//! ```
//!
//! A noise is `type = "noise"` with its `colour` (`{ type = "periodic_pink", period =
//! 65536 }`), `level` and an optional `band`. A value out of range takes the rig's default;
//! a table that is not a signal of this shape (one an older app wrote) is dropped, logged,
//! and the rig starts from the defaults, the rest of the file kept.

use std::collections::BTreeMap;

use ac2_proto::model::{BandLimit, NoiseColour, StimSignal};
use ac2_proto::units::{Dbfs, Hz, RigId, Samples};
use ac2_scene::stimulus::{DEFAULT_PERIOD, DEFAULT_SINE, PERIOD_RANGE, SignalKind, SineSetting};
use serde::{Deserialize, Serialize};

use super::rig_file::parse_rig_id;

/// What the stimulus bar remembers of one rig: the bar's fields, of which the file keeps
/// the chosen signal's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StimPrefs {
    pub level: Dbfs,
    pub signal: SignalKind,
    pub sine: SineSetting,
    pub period: u32,
    pub band: Option<BandLimit>,
}

impl Default for StimPrefs {
    fn default() -> Self {
        Self {
            level: ac2_scene::stim_bar::DEFAULT_LEVEL,
            signal: SignalKind::Pink,
            sine: DEFAULT_SINE,
            period: DEFAULT_PERIOD,
            band: None,
        }
    }
}

impl StimPrefs {
    /// The chosen signal at the level, as the ad-hoc generator's spec carries it.
    pub fn signal(&self) -> StimSignal {
        let noise = |colour| StimSignal::Noise {
            colour,
            band: self.band,
            level: self.level,
        };
        match self.signal {
            SignalKind::Pink => noise(NoiseColour::Pink),
            SignalKind::White => noise(NoiseColour::White),
            SignalKind::PeriodicPink => noise(NoiseColour::PeriodicPink {
                period: Samples(i64::from(self.period)),
            }),
            SignalKind::Sine => StimSignal::Sine {
                freq: self.sine.freq,
                on_bin: self.sine.on_bin,
                level: self.level,
            },
        }
    }

    /// `s` as the bar's fields: what it does not say (a sine's frequency with a noise, a
    /// band with a sine) and a value out of range take the defaults.
    fn of(s: &StimSignal) -> Self {
        let d = Self::default();
        let hz = |f: Hz| (f.0.is_finite() && f.0 > 0.0).then_some(f);
        let level = Some(s.level()).filter(|l| l.0.is_finite() && l.0 <= 0.0);
        let mut p = Self {
            level: level.unwrap_or(d.level),
            ..d
        };
        match *s {
            StimSignal::Noise { colour, band, .. } => {
                p.signal = match colour {
                    NoiseColour::Pink => SignalKind::Pink,
                    NoiseColour::White => SignalKind::White,
                    NoiseColour::PeriodicPink { period } => {
                        p.period = u32::try_from(period.0)
                            .ok()
                            .filter(|p| {
                                p.is_power_of_two() && (PERIOD_RANGE.0..=PERIOD_RANGE.1).contains(p)
                            })
                            .unwrap_or(d.period);
                        SignalKind::PeriodicPink
                    }
                };
                p.band = band
                    .map(|b| BandLimit {
                        highpass: b.highpass.and_then(hz),
                        lowpass: b.lowpass.and_then(hz),
                        order: b.order,
                    })
                    .filter(|b| b.highpass.is_some() || b.lowpass.is_some());
            }
            StimSignal::Sine { freq, on_bin, .. } => {
                p.signal = SignalKind::Sine;
                p.sine = SineSetting {
                    freq: hz(freq).unwrap_or(d.sine.freq),
                    on_bin,
                };
            }
        }
        p
    }
}

/// One rig's table.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct StimFile {
    signal: StimSignal,
}

/// The tables read: a key that names no rig, or a table that is not a signal of this
/// shape, is dropped (logged), and the next save leaves it out.
pub(super) fn read(f: &BTreeMap<String, toml::Value>) -> BTreeMap<RigId, StimPrefs> {
    f.iter()
        .filter_map(|(k, v)| {
            let rig = parse_rig_id(k)?;
            match StimFile::deserialize(v.clone()) {
                Ok(t) => Some((rig, StimPrefs::of(&t.signal))),
                Err(e) => {
                    tracing::warn!(
                        "ui.toml: stimulus.{k} is not a stimulus signal ({e}); left out"
                    );
                    None
                }
            }
        })
        .collect()
}

pub(super) fn write(p: &BTreeMap<RigId, StimPrefs>) -> BTreeMap<String, StimFile> {
    p.iter()
        .map(|(r, s)| (r.to_string(), StimFile { signal: s.signal() }))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::UiPrefs;
    use super::*;
    use ac2_proto::model::FilterOrder;

    /// A rig's signal goes out as the spec's and comes back as it was: a sine with its bin
    /// lock, a periodic noise with its period and band; a value out of range takes its
    /// default, and a key that names no rig is dropped.
    #[test]
    fn the_stimulus_bar_settings_round_trip_per_rig() {
        let mut p = UiPrefs::default();
        let (rig, other) = (RigId(0xfa4e), RigId(0xb0b));
        p.stimulus.insert(
            rig,
            StimPrefs {
                level: Dbfs(-32.0),
                signal: SignalKind::Sine,
                sine: SineSetting {
                    freq: Hz(997.0),
                    on_bin: false,
                },
                ..StimPrefs::default()
            },
        );
        p.stimulus.insert(
            other,
            StimPrefs {
                level: Dbfs(-20.0),
                signal: SignalKind::PeriodicPink,
                period: 1 << 14,
                band: Some(BandLimit {
                    highpass: Some(Hz(100.0)),
                    lowpass: None,
                    order: FilterOrder::Second,
                }),
                ..StimPrefs::default()
            },
        );
        let text = p.to_toml();
        assert!(
            text.contains("[stimulus.000000000000fa4e.signal]"),
            "{text}"
        );
        assert!(text.contains("type = \"sine\""), "{text}");
        assert!(text.contains("on_bin = false"), "{text}");
        assert_eq!(UiPrefs::from_toml(&text).expect("parse"), p);

        let read = UiPrefs::from_toml(
            "[stimulus.000000000000fa4e.signal]\ntype = \"noise\"\nlevel = 3.0\n\
             colour = { type = \"periodic_pink\", period = 1000 }\n\
             [stimulus.nonsense.signal]\ntype = \"noise\"\nlevel = -20.0\n\
             colour = { type = \"pink\" }\n",
        )
        .expect("parse");
        let got = read.stimulus.get(&rig).expect("the rig's");
        assert_eq!(read.stimulus.len(), 1);
        assert_eq!(got.signal, SignalKind::PeriodicPink);
        assert_eq!(got.level, StimPrefs::default().level);
        assert_eq!(got.period, DEFAULT_PERIOD);
        assert_eq!(got.band, None);
    }

    /// A table an older app wrote (the bar's fields, not a signal) is dropped, the rig
    /// starting from its defaults; the rest of the file loads whole, and the next save
    /// leaves the old table out.
    #[test]
    fn an_old_table_is_dropped_with_the_rest_kept() {
        use super::super::{RememberedRig, RigAddr};
        let mut p = UiPrefs::default();
        let rig = RigId(0xfa4e);
        p.rigs = vec![RememberedRig {
            id: rig,
            name: "pupu".into(),
            addr: RigAddr::Local,
        }];
        let text = p.to_toml()
            + "\n[stimulus.000000000000fa4e]\nlevel = -32.0\nsignal = \"sine\"\n\
               sine_hz = 997.0\non_bin = false\n";
        let read = UiPrefs::from_toml(&text).expect("loads whole");
        assert_eq!(read, p);
        assert!(read.stimulus.is_empty());
        assert!(!read.to_toml().contains("sine_hz"));
    }
}
