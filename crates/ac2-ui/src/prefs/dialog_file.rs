//! The `[[dialogs."<rig id>"]]` tables of `ui.toml`: the settings each kind of measurement
//! was last made with in its dialog on that rig, one table per kind and pair of devices, in
//! the wire's shape, the last made last. The next dialog of the kind opens on them, every
//! one shown in its field.
//!
//! ```toml
//! [[dialogs.000000000000fa4e]]
//! type = "level_steps"
//! input_device = "jack:system"
//! output_device = "jack:system"
//!
//! [dialogs.000000000000fa4e.config]
//! reference_input = 1
//! measurement_inputs = [3]
//! outputs = [5, 6]
//! frequencies = [1000.0]
//! dwell = 2.0
//! ```
//!
//! No level is in it: the next measurement goes through another gain, so a level is set
//! anew each time. A channel number names another socket on another device, so the channels
//! belong to the devices they were picked on. A table that is not a measurement's settings
//! of this shape is dropped, logged, and that kind's dialog starts from its defaults, the
//! rest of the file kept.

use std::collections::BTreeMap;
use std::mem::discriminant;

use ac2_proto::model::{MeasKind, OpenStream, output_source};
use ac2_proto::units::{Dbfs, RigId};
use serde::Deserialize as _;

use super::rig_file::parse_rig_id;

/// The input and output device a stream runs on, by id.
#[derive(Clone, Debug, PartialEq)]
pub struct Devices {
    pub input: String,
    pub output: String,
}

impl Devices {
    pub fn of(open: &OpenStream) -> Self {
        Self {
            input: open.input_device.0.clone(),
            output: open.output_device.0.clone(),
        }
    }
}

/// The settings a dialog made a measurement with, and the devices its channels are on.
#[derive(Clone, Debug, PartialEq)]
struct Made {
    /// Its levels emptied ([`without_levels`]).
    kind: MeasKind,
    on: Devices,
}

impl Made {
    /// Whether its inputs name the same sockets on `now`: an output taken as an input is
    /// the output device's.
    fn inputs_on(&self, now: &Devices) -> bool {
        self.on.input == now.input
            && (self.outputs_on(now)
                || !channels(&mut self.kind.clone(), Side::In)
                    .iter()
                    .any(|c| output_source(**c).is_some()))
    }

    fn outputs_on(&self, now: &Devices) -> bool {
        self.on.output == now.output
    }
}

/// What a new dialog of a kind opens on.
#[derive(Clone, Copy, Debug)]
pub struct Remembered<'a> {
    /// The settings that are no channels; the levels in it are empty.
    pub settings: &'a MeasKind,
    /// The last one made on this input device: its inputs.
    pub inputs: Option<&'a MeasKind>,
    /// The last one made on this output device: its outputs.
    pub outputs: Option<&'a MeasKind>,
}

/// The settings last used on one rig, at most one entry per kind and pair of devices, the
/// last made last.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LastUsed(Vec<Made>);

impl LastUsed {
    /// What was last used, for a dialog of the kind `is` picks on `now`.
    pub fn of(&self, is: impl Fn(&MeasKind) -> bool, now: &Devices) -> Option<Remembered<'_>> {
        let made = || self.0.iter().rev().filter(|m| is(&m.kind));
        Some(Remembered {
            settings: &made().next()?.kind,
            inputs: made().find(|m| m.inputs_on(now)).map(|m| &m.kind),
            outputs: made().find(|m| m.outputs_on(now)).map(|m| &m.kind),
        })
    }

    /// `kind` made now on the devices `on`, its levels left out. Whether that changed anything.
    pub fn note(&mut self, kind: &MeasKind, on: Devices) -> bool {
        self.put(Made {
            kind: without_levels(kind.clone()),
            on,
        })
    }

    fn put(&mut self, made: Made) -> bool {
        if self.0.last() == Some(&made) {
            return false;
        }
        self.0
            .retain(|m| discriminant(&m.kind) != discriminant(&made.kind) || m.on != made.on);
        self.0.push(made);
        true
    }
}

/// `kind` with no level in it. A pilot is one number, so its place holds silence.
fn without_levels(mut kind: MeasKind) -> MeasKind {
    match &mut kind {
        MeasKind::Sweep { config } => config.levels.clear(),
        MeasKind::Dynamics { config } => {
            config.pilot = Dbfs(f64::NEG_INFINITY);
            config.bursts.clear();
        }
        MeasKind::LevelSteps { config } => config.levels.clear(),
        // These play nothing.
        MeasKind::Transfer { .. }
        | MeasKind::Spectrum { .. }
        | MeasKind::Rta { .. }
        | MeasKind::Spl { .. }
        | MeasKind::Math { .. } => {}
    }
    kind
}

/// The keys of a `config` table that hold levels: never in the file.
fn level_keys(kind: &str) -> &'static [&'static str] {
    match kind {
        "sweep" | "level_steps" => &["levels"],
        "dynamics" => &["pilot", "bursts"],
        _ => &[],
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Side {
    In,
    Both,
}

/// Every channel `kind` names on `side`.
fn channels(kind: &mut MeasKind, side: Side) -> Vec<&mut u16> {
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
            .chain(c.outputs.iter_mut().filter(|_| side == Side::Both))
            .collect(),
        MeasKind::Dynamics { config: c } => std::iter::once(&mut c.reference_input)
            .chain(&mut c.measurement_inputs)
            .chain(c.outputs.iter_mut().filter(|_| side == Side::Both))
            .collect(),
        MeasKind::LevelSteps { config: c } => std::iter::once(&mut c.reference_input)
            .chain(&mut c.measurement_inputs)
            .chain(c.outputs.iter_mut().filter(|_| side == Side::Both))
            .collect(),
        MeasKind::Math { .. } => Vec::new(),
    }
}

/// `kind` with each channel moved by `by` (the file counts from 1); `None` for a channel
/// that cannot be.
fn moved(mut kind: MeasKind, by: i16) -> Option<MeasKind> {
    for c in channels(&mut kind, Side::Both) {
        *c = c.checked_add_signed(by)?;
    }
    Some(kind)
}

fn read_one(v: &toml::Value) -> Result<Made, String> {
    let mut t = v.as_table().cloned().ok_or("not a table")?;
    let mut device = |key: &str| match t.remove(key) {
        Some(toml::Value::String(d)) => Ok(d),
        _ => Err(format!("no {key}")),
    };
    let on = Devices {
        input: device("input_device")?,
        output: device("output_device")?,
    };
    let levels = level_keys(t.get("type").and_then(toml::Value::as_str).unwrap_or(""));
    if let Some(toml::Value::Table(c)) = t.get_mut("config") {
        for k in levels {
            // Whatever is written there is no level of this dialog's.
            let empty = match *k {
                "pilot" => toml::Value::Float(f64::NEG_INFINITY),
                _ => toml::Value::Array(Vec::new()),
            };
            c.insert((*k).to_owned(), empty);
        }
    }
    let kind = MeasKind::deserialize(toml::Value::Table(t)).map_err(|e| e.to_string())?;
    Ok(Made {
        kind: moved(kind, -1).ok_or("channels count from 1")?,
        on,
    })
}

fn write_one(m: &Made) -> Option<toml::Value> {
    let mut v = toml::Value::try_from(moved(m.kind.clone(), 1)?).ok()?;
    let t = v.as_table_mut()?;
    let levels = level_keys(t.get("type")?.as_str()?);
    if let Some(toml::Value::Table(c)) = t.get_mut("config") {
        for k in levels {
            c.remove(*k);
        }
    }
    for (key, device) in [
        ("input_device", &m.on.input),
        ("output_device", &m.on.output),
    ] {
        t.insert(key.into(), toml::Value::String(device.clone()));
    }
    Some(v)
}

pub(super) fn read(f: &BTreeMap<String, toml::Value>) -> BTreeMap<RigId, LastUsed> {
    f.iter()
        .filter_map(|(k, v)| {
            let rig = parse_rig_id(k)?;
            let mut used = LastUsed::default();
            for t in v.as_array().into_iter().flatten() {
                match read_one(t) {
                    Ok(made) => {
                        used.put(made);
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
            let tables = used.0.iter().filter_map(write_one).collect();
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
    use ac2_proto::units::{Hz, Seconds};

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

    fn on(input: &str, output: &str) -> Devices {
        Devices {
            input: input.into(),
            output: output.into(),
        }
    }

    /// Every kind goes out counting channels from 1 and comes back as it was, but for its
    /// levels: no key, nor the number of one, is in the file.
    #[test]
    fn the_settings_last_used_round_trip_per_rig_without_levels() {
        let mut p = UiPrefs::default();
        let card = on("card", "card");
        let used = p.dialogs.entry(RigId(0xfa4e)).or_default();
        for k in every_kind() {
            assert!(used.note(&k, card.clone()));
            assert!(!used.note(&k, card.clone()), "noted again changes nothing");
        }
        let text = p.to_toml();
        assert!(text.contains("[[dialogs.000000000000fa4e]]"), "{text}");
        assert!(text.contains("crosstalk_inputs = [3]"), "{text}");
        for level in ["levels", "pilot", "bursts", "-40", "-30", "-14"] {
            assert!(!text.contains(level), "{level}: {text}");
        }
        assert_eq!(UiPrefs::from_toml(&text).expect("parse"), p);
        // A level written there by hand is not taken up.
        let by_hand = text.replace("dwell = 2.0", "dwell = 2.0\nlevels = [-3.0]");
        assert_ne!(by_hand, text);
        assert_eq!(UiPrefs::from_toml(&by_hand).expect("parse"), p);
    }

    /// The channels are the ones last picked on the device open now; the other settings
    /// the last ones on any.
    #[test]
    fn channels_belong_to_the_devices_they_were_picked_on() {
        let mut p = UiPrefs::default();
        let steps = |input: u16, output: u16, dwell: f64| MeasKind::LevelSteps {
            config: LevelStepsConfig {
                reference_input: 0,
                measurement_inputs: vec![input],
                outputs: vec![output],
                frequencies: vec![Hz(1000.0)],
                levels: Vec::new(),
                dwell: Seconds(dwell),
            },
        };
        let (a, b) = (steps(2, 4, 1.0), steps(OUT_BASE + 4, 6, 2.0));
        let used = p.dialogs.entry(RigId(0xfa4e)).or_default();
        used.note(&a, on("A", "A"));
        used.note(&b, on("B", "B"));
        let p = UiPrefs::from_toml(&p.to_toml()).expect("parse");
        let of = |i: &str, o: &str| {
            let r = p.dialogs[&RigId(0xfa4e)]
                .of(|_| true, &on(i, o))
                .expect("remembered");
            assert_eq!(r.settings, &b, "{i} {o}");
            (r.inputs.cloned(), r.outputs.cloned())
        };
        let (a, b) = (Some(a.clone()), Some(b.clone()));
        assert_eq!(of("A", "A"), (a.clone(), a.clone()));
        assert_eq!(of("B", "B"), (b.clone(), b.clone()));
        assert_eq!(of("A", "C"), (a.clone(), None));
        assert_eq!(of("C", "A"), (None, a));
        // Its input is an output of device B: on another output device it is another signal.
        assert_eq!(of("B", "C"), (None, None));
    }

    /// A table of another shape, one counting channels from 0 and one of no rig are left
    /// out; the rest of the file and the other kinds load.
    #[test]
    fn a_table_that_is_no_measurement_is_dropped_alone() {
        let mut p = UiPrefs::default();
        let kinds = every_kind();
        let used = p.dialogs.entry(RigId(0xfa4e)).or_default();
        used.note(&kinds[1], on("A", "A"));
        let text = p.to_toml()
            + "\n[[dialogs.000000000000fa4e]]\ntype = \"sweep\"\nlevel = -20.0\n\
               \n[[dialogs.nonsense]]\ntype = \"sweep\"\n";
        assert_eq!(UiPrefs::from_toml(&text).expect("loads whole"), p);
        let zero = p.to_toml().replace("input = 4", "input = 0");
        assert!(UiPrefs::from_toml(&zero).expect("loads").dialogs.is_empty());
    }
}
