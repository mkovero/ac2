//! The session format 55 fixture (`tests/data/session-v55`, saved by a build of that
//! format: spectra with a locked and an as-typed sine, a band-limited pink transfer, a
//! periodic-pink RTA, a white SPL meter, a sweep on two outputs and an RTA keeping none)
//! restored by a real daemon: each stimulus comes back as the spec it played, routed at the
//! level; everything else as saved; the original kept as `session.json.v55`.
#![allow(clippy::unwrap_used)]

use std::path::Path;

use ac2_proto::model::{
    BandLimit, FilterOrder, MeasConfig, MeasKind, NoiseColour, Route, StimSignal, StimSpec,
};
use ac2_proto::units::{Dbfs, Hz, MeasId, Samples};
use serde_json::Value;

use crate::common::connect;
use crate::session_upgrade::copy_dir;
use crate::set_aside::start_with;

fn noise(colour: NoiseColour, band: Option<BandLimit>, level: f64, outputs: &[u16]) -> StimSpec {
    StimSpec {
        signal: StimSignal::Noise {
            colour,
            band,
            level: Dbfs(level),
        },
        routes: outputs.iter().copied().map(Route::unity).collect(),
    }
}

fn sine(freq: f64, on_bin: bool, level: f64, outputs: &[u16]) -> StimSpec {
    StimSpec {
        signal: StimSignal::Sine {
            freq: Hz(freq),
            on_bin,
            level: Dbfs(level),
        },
        routes: outputs.iter().copied().map(Route::unity).collect(),
    }
}

#[test]
fn a_session_of_format_55_comes_back_with_its_stimuli_as_specs() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/session-v55");
    let old_bytes = std::fs::read(fixture.join("session.json")).unwrap();
    let old: Value = serde_json::from_slice(&old_bytes).unwrap();
    assert_eq!(old["version"], 55);
    let tmp = tempfile::tempdir().unwrap();
    let autosave = tmp.path().join("autosave");
    copy_dir(&fixture, &autosave);

    let (h, _backend) = start_with("upgrade-stimulus-55", tmp.path(), false, |_| {});
    let (mut c, _sub) = connect(&h, &[]);
    let st = c.state();
    drop(c);
    h.shutdown();
    assert!(
        st.rig.damaged_files.is_empty(),
        "{:?}",
        st.rig.damaged_files
    );

    let band = BandLimit {
        highpass: Some(Hz(40.0)),
        lowpass: Some(Hz(16_000.0)),
        order: FilterOrder::Second,
    };
    let want = [
        (4, Some(sine(1000.0, true, -30.0, &[0]))),
        (5, Some(sine(50.0, false, -40.0, &[1, 2]))),
        (
            6,
            Some(noise(NoiseColour::Pink, Some(band), -24.0, &[0, 1])),
        ),
        (
            7,
            Some(noise(
                NoiseColour::PeriodicPink {
                    period: Samples(65_536),
                },
                None,
                -26.0,
                &[1],
            )),
        ),
        (8, Some(noise(NoiseColour::White, None, -20.0, &[3]))),
        (9, None),
        (10, None),
    ];
    let olds = old["measurements"].as_array().unwrap();
    assert_eq!(olds.len(), want.len());
    assert_eq!(st.measurements.len(), want.len());
    for (id, stimulus) in want {
        let m = st
            .measurements
            .iter()
            .find(|m| m.id == MeasId(id))
            .unwrap_or_else(|| panic!("measurement {id}"));
        assert_eq!(m.config.stimulus, stimulus, "measurement {id}");
        // Everything but the stimulus is as saved.
        let o = olds.iter().find(|o| o["id"] == id).unwrap();
        let mut config = o["config"].clone();
        config["stimulus"] = Value::Null;
        // A sweep's level became a list of one at format 58.
        if config["kind"]["type"] == "sweep" {
            let c = config["kind"]["config"].as_object_mut().unwrap();
            let level = c.remove("level").unwrap();
            c.insert("levels".into(), Value::Array(vec![level]));
            // And it listed no crosstalk inputs before format 59.
            c.insert("crosstalk_inputs".into(), Value::Array(Vec::new()));
        }
        let config: MeasConfig = serde_json::from_value(config).unwrap();
        assert_eq!(
            MeasConfig {
                stimulus: None,
                ..m.config.clone()
            },
            config,
            "measurement {id}"
        );
    }
    let sweep = st.measurements.iter().find(|m| m.id == MeasId(9)).unwrap();
    let MeasKind::Sweep { config } = &sweep.config.kind else {
        panic!("{sweep:?}")
    };
    assert_eq!(config.outputs, vec![0, 1]);

    // The original is kept beside the manifest, byte for byte.
    assert_eq!(
        std::fs::read(autosave.join("session.json.v55")).unwrap(),
        old_bytes
    );
}
