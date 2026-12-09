//! The generator state's own types: each variant survives both encodings, carries its tag
//! as the document writes it, and a stimulus spec says what the settings it came from say.

use std::fmt::Debug;

use ac2_proto::model::{
    BandLimit, EssSpec, FilterOrder, GenKey, GenKind, GenState, GenWhich, GeneratorSettings,
    LeaseInfo, NoiseColour, Played, Route, Signal, StimSignal, StimSpec,
};
use ac2_proto::units::{ClientId, Db, Dbfs, Hz, MeasId, Rev, Samples, Seconds};
use serde::Serialize;
use serde::de::DeserializeOwned;

/// `v` through JSON and named msgpack, unchanged; its JSON.
fn both_ways<T: Serialize + DeserializeOwned + PartialEq + Debug>(v: &T) -> serde_json::Value {
    let json = serde_json::to_value(v).expect("to json");
    assert_eq!(
        &serde_json::from_value::<T>(json.clone()).expect("from json"),
        v
    );
    let mp = rmp_serde::to_vec_named(v).expect("to msgpack");
    assert_eq!(&rmp_serde::from_slice::<T>(&mp).expect("from msgpack"), v);
    json
}

fn settings(signal: Signal, band: Option<BandLimit>) -> GeneratorSettings {
    GeneratorSettings {
        signal,
        level: Dbfs(-18.0),
        band,
        outputs: vec![0, 3],
    }
}

#[test]
fn keys_kinds_and_which_round_trip_with_their_tags() {
    let keys = [
        (GenKey::Meas { meas: MeasId(7) }, "meas"),
        (GenKey::Adhoc { lease: Rev(40) }, "adhoc"),
    ];
    for (k, tag) in &keys {
        assert_eq!(both_ways(k)["type"], *tag);
    }
    let which = [
        GenWhich::All,
        GenWhich::Gens {
            gens: keys.iter().map(|(k, _)| *k).collect(),
        },
    ];
    for (w, tag) in which.iter().zip(["all", "gens"]) {
        assert_eq!(both_ways(w)["type"], tag);
    }
    let spec = StimSpec::of(&settings(
        Signal::Sine {
            freq: Hz(997.0),
            on_bin: true,
        },
        None,
    ));
    let kinds = [
        (GenKind::Live { spec }, "live"),
        (GenKind::Live { spec: None }, "live"),
        (GenKind::Run { level: Dbfs(-9.0) }, "run"),
    ];
    for (k, tag) in &kinds {
        assert_eq!(both_ways(k)["type"], *tag);
    }
    for (k, _) in kinds {
        both_ways(&GenState {
            key: GenKey::Adhoc { lease: Rev(3) },
            kind: k,
            outputs: vec![
                Route::unity(0),
                Route {
                    output: 1,
                    trim: Db(-6.0),
                },
            ],
            played: Some(Played {
                freq: Hz(996.09375),
                bins_of: Some(65536),
            }),
            armed: true,
            firing: false,
        });
    }
    both_ways(&LeaseInfo {
        lease: Rev(40),
        client: ClientId("alice".into()),
        local: true,
    });
}

/// Every signal but a sweep is a stimulus spec, which gives back the settings it came from
/// (each output at unity).
#[test]
fn a_spec_gives_back_its_settings() {
    let band = BandLimit {
        highpass: Some(Hz(30.0)),
        lowpass: None,
        order: FilterOrder::Fourth,
    };
    let cases = [
        (settings(Signal::White, Some(band)), "noise"),
        (settings(Signal::Pink, None), "noise"),
        (
            settings(
                Signal::PeriodicPink {
                    period: Samples(65536),
                },
                None,
            ),
            "noise",
        ),
        (
            settings(
                Signal::Sine {
                    freq: Hz(1000.0),
                    on_bin: false,
                },
                None,
            ),
            "sine",
        ),
    ];
    for (s, tag) in cases {
        let spec = StimSpec::of(&s).expect("a measurable signal has a spec");
        assert_eq!(both_ways(&spec)["signal"]["type"], tag);
        assert_eq!(spec.signal.level(), s.level);
        assert_eq!(spec.routes, [Route::unity(0), Route::unity(3)]);
        assert_eq!(spec.settings(), s);
    }
    let pp = StimSignal::Noise {
        colour: NoiseColour::PeriodicPink {
            period: Samples(4096),
        },
        band: None,
        level: Dbfs(-20.0),
    };
    assert_eq!(both_ways(&pp)["colour"]["type"], "periodic_pink");
    let sweep = settings(
        Signal::Ess {
            sweep: EssSpec {
                start: Hz(20.0),
                end: Hz(20000.0),
                duration: Seconds(2.0),
                fade_in: Seconds(0.01),
                fade_out: Seconds(0.01),
            },
        },
        None,
    );
    assert_eq!(StimSpec::of(&sweep), None, "a sweep is a run's");
}
