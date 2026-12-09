//! The `[stimulus."<rig id>"]` tables of `ui.toml`: the level and the signal last set for
//! each rig in the stimulus bar, beside the outputs `[stimulus_outputs]` keeps per device.
//!
//! ```toml
//! [stimulus."000000000000fa4e"]
//! level = -32.0
//! signal = "sine"
//! sine_hz = 997.0
//! period = 65536
//! highpass_hz = 100.0
//! lowpass_hz = 10000.0
//! ```
//!
//! Each field is optional: one missing (or out of range) takes the rig's default. A sine's
//! bin lock is not kept here: it is stored with the measurement it is played for, and the
//! rig's own sine starts with it on. An `on_bin` an older app wrote is ignored with the
//! rest of the table read.

use std::collections::BTreeMap;

use ac2_proto::model::{BandLimit, FilterOrder};
use ac2_proto::units::{Dbfs, Hz, RigId};
use ac2_scene::stimulus::{DEFAULT_PERIOD, DEFAULT_SINE, PERIOD_RANGE, SignalKind, SineSetting};
use serde::{Deserialize, Serialize};

use super::rig_file::parse_rig_id;

/// What the stimulus bar remembers of one rig.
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum SignalFile {
    Pink,
    PeriodicPink,
    White,
    Sine,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub(super) struct StimFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    level: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    signal: Option<SignalFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sine_hz: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    period: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    highpass_hz: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lowpass_hz: Option<f64>,
}

impl StimFile {
    fn parse(&self) -> StimPrefs {
        let d = StimPrefs::default();
        let hz = |v: Option<f64>| v.filter(|f| f.is_finite() && *f > 0.0).map(Hz);
        let (highpass, lowpass) = (hz(self.highpass_hz), hz(self.lowpass_hz));
        StimPrefs {
            level: self
                .level
                .filter(|l| l.is_finite() && *l <= 0.0)
                .map_or(d.level, Dbfs),
            signal: match self.signal {
                Some(SignalFile::Pink) | None => SignalKind::Pink,
                Some(SignalFile::PeriodicPink) => SignalKind::PeriodicPink,
                Some(SignalFile::White) => SignalKind::White,
                Some(SignalFile::Sine) => SignalKind::Sine,
            },
            sine: SineSetting {
                freq: hz(self.sine_hz).unwrap_or(d.sine.freq),
                on_bin: d.sine.on_bin,
            },
            period: self
                .period
                .filter(|p| p.is_power_of_two() && (PERIOD_RANGE.0..=PERIOD_RANGE.1).contains(p))
                .unwrap_or(d.period),
            band: (highpass.is_some() || lowpass.is_some()).then_some(BandLimit {
                highpass,
                lowpass,
                order: FilterOrder::Fourth,
            }),
        }
    }

    fn of(p: &StimPrefs) -> Self {
        Self {
            level: Some(p.level.0),
            signal: Some(match p.signal {
                SignalKind::Pink => SignalFile::Pink,
                SignalKind::PeriodicPink => SignalFile::PeriodicPink,
                SignalKind::White => SignalFile::White,
                SignalKind::Sine => SignalFile::Sine,
            }),
            sine_hz: Some(p.sine.freq.0),
            period: Some(p.period),
            highpass_hz: p.band.and_then(|b| b.highpass).map(|h| h.0),
            lowpass_hz: p.band.and_then(|b| b.lowpass).map(|h| h.0),
        }
    }
}

/// The tables read: a key that names no rig is dropped, and the next save leaves it out.
pub(super) fn read(f: &BTreeMap<String, StimFile>) -> BTreeMap<RigId, StimPrefs> {
    f.iter()
        .filter_map(|(k, v)| parse_rig_id(k).map(|r| (r, v.parse())))
        .collect()
}

pub(super) fn write(p: &BTreeMap<RigId, StimPrefs>) -> BTreeMap<String, StimFile> {
    p.iter()
        .map(|(r, s)| (r.to_string(), StimFile::of(s)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::UiPrefs;
    use super::*;

    /// A rig's level and signal go out and come back as they were; a field missing or out of
    /// range takes its default, and a key that names no rig is dropped.
    #[test]
    fn the_stimulus_bar_settings_round_trip_per_rig() {
        let mut p = UiPrefs::default();
        let rig = RigId(0xfa4e);
        let set = StimPrefs {
            level: Dbfs(-32.0),
            signal: SignalKind::Sine,
            sine: SineSetting {
                freq: Hz(997.0),
                on_bin: true,
            },
            period: 1 << 14,
            band: Some(BandLimit {
                highpass: Some(Hz(100.0)),
                lowpass: None,
                order: FilterOrder::Fourth,
            }),
        };
        p.stimulus.insert(rig, set);
        let text = p.to_toml();
        assert!(text.contains("[stimulus.000000000000fa4e]"), "{text}");
        assert!(text.contains("signal = \"sine\""), "{text}");
        assert_eq!(UiPrefs::from_toml(&text).expect("parse"), p);

        let read = UiPrefs::from_toml(
            "[stimulus.000000000000fa4e]\nlevel = 3.0\nsignal = \"periodic_pink\"\nperiod = 1000\n\
             [stimulus.nonsense]\nlevel = -20.0\n",
        )
        .expect("parse");
        let got = read.stimulus.get(&rig).expect("the rig's");
        assert_eq!(read.stimulus.len(), 1);
        assert_eq!(got.signal, SignalKind::PeriodicPink);
        assert_eq!(got.level, StimPrefs::default().level);
        assert_eq!(got.period, DEFAULT_PERIOD);
        assert_eq!(got.band, None);
    }

    /// A table an older app wrote with the sine's bin lock in it loads whole: the lock is
    /// dropped (the measurement keeps it now), the rest of the table and of the file kept,
    /// and the next save leaves it out.
    #[test]
    fn an_old_bin_lock_in_the_file_is_dropped_with_the_rest_kept() {
        use super::super::{RememberedRig, RigAddr};
        let mut p = UiPrefs::default();
        let rig = RigId(0xfa4e);
        p.rigs = vec![RememberedRig {
            id: rig,
            name: "pupu".into(),
            addr: RigAddr::Local,
        }];
        p.stimulus.insert(
            rig,
            StimPrefs {
                level: Dbfs(-32.0),
                signal: SignalKind::Sine,
                sine: SineSetting {
                    freq: Hz(997.0),
                    on_bin: true,
                },
                ..StimPrefs::default()
            },
        );
        let text = p.to_toml().replace(
            "[stimulus.000000000000fa4e]\n",
            "[stimulus.000000000000fa4e]\non_bin = false\n",
        );
        assert!(text.contains("on_bin = false"), "{text}");
        let read = UiPrefs::from_toml(&text).expect("loads whole");
        assert_eq!(read, p);
        assert!(!read.to_toml().contains("on_bin"));
    }
}
