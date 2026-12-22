//! The `[[dialogs."<rig id>"]]` tables of `ui.toml`: the settings each kind of measurement
//! was last made with in its dialog on that rig, one table per kind, in the wire's shape.
//! The next dialog of the kind opens on them, every one shown in its field.
//!
//! ```toml
//! [[dialogs.000000000000fa4e]]
//! type = "level_steps"
//!
//! [dialogs.000000000000fa4e.config]
//! reference_input = 1
//! measurement_inputs = [3]
//! outputs = [5, 6]
//! frequencies = [1000.0]
//! levels = [-40.0, -30.0]
//! dwell = 2.0
//! ```
//!
//! Only what a dialog made: nothing here starts, arms or plays anything. A table that is
//! not a measurement's settings of this shape is dropped, logged, and that kind's dialog
//! starts from its defaults, the rest of the file kept.

use std::collections::BTreeMap;
use std::mem::discriminant;

use ac2_proto::model::MeasKind;
use ac2_proto::units::RigId;
use serde::Deserialize as _;

use super::rig_file::parse_rig_id;

/// The settings last used on one rig, at most one entry per kind.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LastUsed(Vec<MeasKind>);

impl LastUsed {
    pub fn iter(&self) -> impl Iterator<Item = &MeasKind> {
        self.0.iter()
    }

    /// `kind` used now: in the place of the last of its kind. Whether that changed anything.
    pub fn note(&mut self, kind: &MeasKind) -> bool {
        match self
            .0
            .iter_mut()
            .find(|k| discriminant(*k) == discriminant(kind))
        {
            Some(k) if k == kind => false,
            Some(k) => {
                k.clone_from(kind);
                true
            }
            None => {
                self.0.push(kind.clone());
                true
            }
        }
    }
}

/// Every channel `kind` names.
fn channels(kind: &mut MeasKind) -> Vec<&mut u16> {
    match kind {
        MeasKind::Transfer { config: c } => {
            vec![&mut c.reference_input, &mut c.measurement_input]
        }
        MeasKind::Spectrum { config: c } => vec![&mut c.input],
        MeasKind::Rta { config: c } => vec![&mut c.input],
        MeasKind::Spl { config: c } => vec![&mut c.input],
        MeasKind::Sweep { config: c } => std::iter::once(&mut c.reference_input)
            .chain(&mut c.measurement_inputs)
            .chain(&mut c.crosstalk_inputs)
            .chain(&mut c.outputs)
            .collect(),
        MeasKind::Dynamics { config: c } => std::iter::once(&mut c.reference_input)
            .chain(&mut c.measurement_inputs)
            .chain(&mut c.outputs)
            .collect(),
        MeasKind::LevelSteps { config: c } => std::iter::once(&mut c.reference_input)
            .chain(&mut c.measurement_inputs)
            .chain(&mut c.outputs)
            .collect(),
        MeasKind::Math { .. } => Vec::new(),
    }
}

/// `kind` with each channel moved by `by` (the file counts from 1); `None` for a channel
/// that cannot be.
fn moved(mut kind: MeasKind, by: i16) -> Option<MeasKind> {
    for c in channels(&mut kind) {
        *c = c.checked_add_signed(by)?;
    }
    Some(kind)
}

fn read_one(v: &toml::Value) -> Result<MeasKind, String> {
    let kind = MeasKind::deserialize(v.clone()).map_err(|e| e.to_string())?;
    moved(kind, -1).ok_or_else(|| "channels count from 1".into())
}

pub(super) fn read(f: &BTreeMap<String, toml::Value>) -> BTreeMap<RigId, LastUsed> {
    f.iter()
        .filter_map(|(k, v)| {
            let rig = parse_rig_id(k)?;
            let mut used = LastUsed::default();
            for t in v.as_array().into_iter().flatten() {
                match read_one(t) {
                    Ok(kind) => {
                        used.note(&kind);
                    }
                    Err(e) => tracing::warn!(
                        "ui.toml: a table of dialogs.{k} is not a measurement's settings ({e}); \
                         left out"
                    ),
                }
            }
            Some((rig, used))
        })
        .filter(|(_, used)| !used.0.is_empty())
        .collect()
}

pub(super) fn write(p: &BTreeMap<RigId, LastUsed>) -> BTreeMap<String, toml::Value> {
    p.iter()
        .map(|(rig, used)| {
            let tables = used
                .iter()
                .filter_map(|k| toml::Value::try_from(moved(k.clone(), 1)?).ok())
                .collect();
            (rig.to_string(), toml::Value::Array(tables))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::UiPrefs;
    use super::*;
    use ac2_proto::model::{
        BandFraction, DynamicsConfig, DynamicsOnset, EssSpec, LevelStepsConfig, OUT_BASE,
        REMOTE_BASE, RtaConfig, SpectrumConfig, SplConfig, SweepConfig, TimeWeighting,
        TransferConfig, Weighting,
    };
    use ac2_proto::units::{Dbfs, Hz, Seconds};

    fn every_kind() -> Vec<MeasKind> {
        vec![
            MeasKind::Transfer {
                config: TransferConfig::with_inputs(OUT_BASE + 4, REMOTE_BASE + 2),
            },
            MeasKind::Spectrum {
                config: SpectrumConfig::on_input(3),
            },
            MeasKind::Rta {
                config: RtaConfig::on_input(0, BandFraction::Third),
            },
            MeasKind::Spl {
                config: SplConfig::on_input(1, Weighting::C, TimeWeighting::Slow),
            },
            MeasKind::Sweep {
                config: SweepConfig {
                    reference_input: 0,
                    measurement_inputs: vec![1],
                    crosstalk_inputs: vec![2],
                    outputs: vec![4, 5],
                    levels: vec![Dbfs(-40.0), Dbfs(-30.0)],
                    sweep: EssSpec::with_fades(Hz(20.0), Hz(20_000.0), Seconds(3.0)),
                    repeats: 2,
                    gate: None,
                    tail: Some(Seconds(2.0)),
                    lf_harmonics: Default::default(),
                    resolution: Default::default(),
                },
            },
            MeasKind::Dynamics {
                config: DynamicsConfig {
                    reference_input: 0,
                    measurement_inputs: vec![1, 2],
                    outputs: vec![3],
                    carrier: Hz(1000.0),
                    onset: DynamicsOnset::Peak,
                    pilot: Dbfs(-40.0),
                    bursts: vec![Dbfs(-14.0)],
                    durations: vec![Seconds(0.01)],
                    rest_max: Seconds(30.0),
                },
            },
            MeasKind::LevelSteps {
                config: LevelStepsConfig {
                    reference_input: 0,
                    measurement_inputs: vec![2],
                    outputs: vec![4],
                    frequencies: vec![Hz(1000.0)],
                    levels: vec![Dbfs(-40.0), Dbfs(-30.0)],
                    dwell: Seconds(2.0),
                },
            },
        ]
    }

    /// Every kind goes out counting channels from 1 and comes back as it was.
    #[test]
    fn the_settings_last_used_round_trip_per_rig() {
        let mut p = UiPrefs::default();
        let used = p.dialogs.entry(RigId(0xfa4e)).or_default();
        for k in every_kind() {
            assert!(used.note(&k));
            assert!(!used.note(&k), "noted again changes nothing");
        }
        let text = p.to_toml();
        assert!(text.contains("[[dialogs.000000000000fa4e]]"), "{text}");
        assert!(text.contains("crosstalk_inputs = [3]"), "{text}");
        assert_eq!(UiPrefs::from_toml(&text).expect("parse"), p);
    }

    /// A table of another shape, one counting channels from 0 and one of no rig are left
    /// out; the rest of the file and the other kinds load.
    #[test]
    fn a_table_that_is_no_measurement_is_dropped_alone() {
        let mut p = UiPrefs::default();
        let kinds = every_kind();
        p.dialogs.entry(RigId(0xfa4e)).or_default().note(&kinds[1]);
        let text = p.to_toml()
            + "\n[[dialogs.000000000000fa4e]]\ntype = \"sweep\"\nlevel = -20.0\n\
               \n[[dialogs.nonsense]]\ntype = \"sweep\"\n";
        assert_eq!(UiPrefs::from_toml(&text).expect("loads whole"), p);
        let zero = p.to_toml().replace("input = 4", "input = 0");
        assert!(UiPrefs::from_toml(&zero).expect("loads").dialogs.is_empty());
    }
}
