use super::*;

fn manifest(version: u32) -> Value {
    serde_json::json!({
        "format": FORMAT,
        "version": version,
        "saved_at": 1,
        "measurements": [],
        "spl_logs": [],
        "traces": [],
        "walks": [],
        "plans": [],
        "remote_inputs": [],
    })
}

fn mark(m: &mut Map<String, Value>, at: &str) -> Result<(), String> {
    let seen = m.entry("seen").or_insert_with(|| Value::Array(Vec::new()));
    seen.as_array_mut()
        .ok_or("`seen` is not a list")?
        .push(Value::from(at));
    Ok(())
}

fn first(m: &mut Map<String, Value>) -> Result<(), String> {
    mark(m, "first")
}

fn second(m: &mut Map<String, Value>) -> Result<(), String> {
    mark(m, "second")?;
    m.remove("seen");
    m.insert("walks".into(), Value::Array(Vec::new()));
    Ok(())
}

fn recorded(m: &mut Map<String, Value>) -> Result<(), String> {
    mark(m, "second")
}

fn refuses(_: &mut Map<String, Value>) -> Result<(), String> {
    Err("no `walks` list to read".into())
}

fn renumbers(m: &mut Map<String, Value>) -> Result<(), String> {
    m.insert("version".into(), Value::from(VERSION));
    Ok(())
}

fn one(apply: fn(&mut Map<String, Value>) -> Result<(), String>) -> Steps {
    // Leaked: a `Steps` holds its table for the life of the build, as a `static` does.
    let steps: &'static [Step] = Box::leak(Box::new([Step {
        from: VERSION - 1,
        apply,
    }]));
    Steps::new(VERSION - 1, steps)
}

static TWO: Steps = Steps::new(
    VERSION - 2,
    &[
        Step {
            from: VERSION - 2,
            apply: first,
        },
        Step {
            from: VERSION - 1,
            apply: recorded,
        },
    ],
);

static CLEAN: Steps = Steps::new(
    VERSION - 2,
    &[
        Step {
            from: VERSION - 2,
            apply: first,
        },
        Step {
            from: VERSION - 1,
            apply: second,
        },
    ],
);

#[test]
fn every_version_from_the_floor_up_has_one_step() {
    let from: Vec<u32> = STEPS.each().map(|s| s.from).collect();
    assert_eq!(from, (FLOOR..VERSION).collect::<Vec<_>>());
    assert_eq!(STEPS.floor(), FLOOR);
}

#[test]
fn a_manifest_of_this_version_reads_as_it_is() {
    let m = STEPS.upgrade(VERSION, manifest(VERSION)).unwrap();
    assert_eq!(m.version, VERSION);
    assert!(!STEPS.upgrades(VERSION));
}

#[test]
fn the_steps_run_from_the_version_found_up_in_order() {
    let from_floor = TWO
        .upgrade_value(VERSION - 2, manifest(VERSION - 2))
        .unwrap();
    assert_eq!(from_floor["seen"], serde_json::json!(["first", "second"]));
    assert_eq!(from_floor["version"], VERSION);
    let from_last = TWO
        .upgrade_value(VERSION - 1, manifest(VERSION - 1))
        .unwrap();
    assert_eq!(from_last["seen"], serde_json::json!(["second"]));
    assert!(TWO.upgrades(VERSION - 2) && TWO.upgrades(VERSION - 1));
    assert!(!TWO.upgrades(VERSION - 3) && !TWO.upgrades(VERSION));
}

#[test]
fn an_upgraded_manifest_must_read_as_this_version() {
    // `seen` is no field of a manifest: the steps that leave it are refused.
    assert!(matches!(
        TWO.upgrade(VERSION - 2, manifest(VERSION - 2)),
        Err(UpgradeError::Unreadable(_))
    ));
    let m = CLEAN.upgrade(VERSION - 2, manifest(VERSION - 2)).unwrap();
    assert_eq!(m.version, VERSION);
}

#[test]
fn older_than_the_floor_and_newer_than_this_build_are_not_read() {
    assert_eq!(
        TWO.upgrade(VERSION - 3, manifest(VERSION - 3)).unwrap_err(),
        UpgradeError::Older {
            found: VERSION - 3,
            floor: VERSION - 2
        }
    );
    assert_eq!(
        STEPS
            .upgrade(VERSION + 1, manifest(VERSION + 1))
            .unwrap_err(),
        UpgradeError::Newer { found: VERSION + 1 }
    );
}

#[test]
fn a_step_that_cannot_make_sense_of_the_manifest_refuses_it() {
    assert_eq!(
        one(refuses)
            .upgrade_value(VERSION - 1, manifest(VERSION - 1))
            .unwrap_err(),
        UpgradeError::Step {
            from: VERSION - 1,
            why: "no `walks` list to read".into()
        }
    );
    assert!(matches!(
        one(renumbers).upgrade_value(VERSION - 1, manifest(VERSION - 1)),
        Err(UpgradeError::Step { .. })
    ));
}

#[test]
fn a_manifest_not_of_the_version_found_is_not_upgraded() {
    assert!(matches!(
        one(first).upgrade_value(VERSION - 1, manifest(VERSION)),
        Err(UpgradeError::Unreadable(_))
    ));
}

#[test]
fn a_file_of_another_format_is_not_upgraded() {
    let mut doc = manifest(VERSION - 1);
    doc["format"] = Value::from("something-else");
    assert!(matches!(
        TWO.upgrade_value(VERSION - 1, doc),
        Err(UpgradeError::Unreadable(_))
    ));
}

#[test]
#[should_panic(expected = "one step per version")]
fn a_version_without_a_step_is_refused() {
    let _ = Steps::new(VERSION - 2, &[]);
}

#[test]
#[should_panic(expected = "in order")]
fn steps_out_of_order_are_refused() {
    let _ = Steps::new(
        VERSION - 2,
        &[
            Step {
                from: VERSION - 1,
                apply: first,
            },
            Step {
                from: VERSION - 2,
                apply: first,
            },
        ],
    );
}

#[test]
fn a_sine_of_format_54_is_locked_to_bins_and_nothing_else_moves() {
    let mut old = manifest(54);
    old["measurements"] = serde_json::json!([
        { "config": { "stimulus": {
            "signal": { "type": "sine", "freq": 1000.0 }, "level": -20.0, "band": null,
            "outputs": [0] } } },
        { "config": { "stimulus": {
            "signal": { "type": "pink" }, "level": -20.0, "band": null, "outputs": [1] } } },
        { "config": { "stimulus": null } },
    ]);
    let new = STEPS.upgrade_value(54, old).unwrap();
    let ms = &new["measurements"];
    assert_eq!(
        ms[0]["config"]["stimulus"]["signal"],
        serde_json::json!({ "type": "sine", "freq": 1000.0, "on_bin": true, "level": -20.0 })
    );
    assert_eq!(
        ms[1]["config"]["stimulus"]["signal"]["colour"],
        serde_json::json!({ "type": "pink" })
    );
    assert_eq!(ms[2]["config"]["stimulus"], Value::Null);
    // A sine that already says is left as it says.
    let mut said = serde_json::json!({ "type": "sine", "freq": 50.0, "on_bin": false });
    sines_without_lock(&mut said);
    assert_eq!(said["on_bin"], false);
}

/// Format 55's stimulus as this version's spec: the level into the signal, a noise's colour
/// and band with it, every output a route at 0 dB; nothing else of the manifest moves.
#[test]
fn a_stimulus_of_format_55_is_a_spec_routed_at_the_level() {
    let mut old = manifest(55);
    old["measurements"] = serde_json::json!([
        { "id": 1, "config": { "name": "a", "stimulus": {
            "signal": { "type": "sine", "freq": 50.0, "on_bin": false }, "level": -40.0,
            "band": null, "outputs": [1, 2] } } },
        { "id": 2, "config": { "name": "b", "stimulus": {
            "signal": { "type": "periodic_pink", "period": 65536 }, "level": -26.0,
            "band": { "highpass": 40.0, "lowpass": null, "order": "second" },
            "outputs": [3] } } },
        { "id": 3, "config": { "name": "c", "stimulus": {
            "signal": { "type": "white" }, "level": -20.0, "band": null, "outputs": [0] } } },
        { "id": 4, "config": { "name": "d", "stimulus": null } },
        { "id": 5, "config": { "name": "e" } },
    ]);
    let new = STEPS.upgrade_value(55, old.clone()).unwrap();
    let ms = &new["measurements"];
    assert_eq!(
        ms[0]["config"]["stimulus"],
        serde_json::json!({
            "signal": { "type": "sine", "freq": 50.0, "on_bin": false, "level": -40.0 },
            "routes": [{ "output": 1, "trim": 0.0 }, { "output": 2, "trim": 0.0 }],
        })
    );
    assert_eq!(
        ms[1]["config"]["stimulus"],
        serde_json::json!({
            "signal": { "type": "noise",
                "colour": { "type": "periodic_pink", "period": 65536 },
                "band": { "highpass": 40.0, "lowpass": null, "order": "second" },
                "level": -26.0 },
            "routes": [{ "output": 3, "trim": 0.0 }],
        })
    );
    assert_eq!(
        ms[2]["config"]["stimulus"]["signal"],
        serde_json::json!({ "type": "noise", "colour": { "type": "white" }, "band": null,
            "level": -20.0 })
    );
    assert_eq!(ms[3]["config"]["stimulus"], Value::Null);
    // Everything but the stimuli and the version is as it was.
    let mut back = new.clone();
    for (i, m) in back["measurements"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .enumerate()
    {
        if let Some(st) = m["config"].get_mut("stimulus") {
            *st = old["measurements"][i]["config"]["stimulus"].clone();
        }
    }
    back["version"] = Value::from(55);
    assert_eq!(back, old);
    // Upgraded once, a spec is left as it is.
    let mut spec = ms[0]["config"]["stimulus"].clone();
    stimulus_as_spec(&mut spec).unwrap();
    assert_eq!(spec, ms[0]["config"]["stimulus"]);
}

/// A stimulus the step cannot make sense of refuses the manifest, saying which.
#[test]
fn a_stimulus_of_format_55_without_outputs_refuses_the_manifest() {
    let mut old = manifest(55);
    old["measurements"] = serde_json::json!([
        { "config": { "stimulus": { "signal": { "type": "pink" }, "level": -20.0 } } },
    ]);
    let e = STEPS.upgrade_value(55, old).unwrap_err();
    assert!(
        matches!(&e, UpgradeError::Step { from: 55, why } if why.contains("outputs")),
        "{e:?}"
    );
    for bad in [
        serde_json::json!("pink"),
        serde_json::json!({ "signal": { "type": "sweep" }, "level": -20.0, "outputs": [0] }),
        serde_json::json!({ "signal": { "type": "sine" }, "level": -20.0, "outputs": [0] }),
        serde_json::json!({ "signal": { "type": "pink" }, "outputs": [0] }),
    ] {
        let mut v = bad.clone();
        assert!(stimulus_as_spec(&mut v).is_err(), "{bad}");
    }
}

/// Format 56's traces kept no spectrum analysis: each reads as having none, and nothing
/// else of the manifest moves.
#[test]
fn a_trace_of_format_56_has_no_spectrum_analysis() {
    let mut old = manifest(56);
    old["traces"] = serde_json::json!([
        { "meta": { "id": 1, "lf_window": null }, "file": "traces/1.csv" },
        { "meta": { "id": 2 }, "file": "traces/2.csv" },
    ]);
    let new = STEPS.upgrade_value(56, old.clone()).unwrap();
    for t in new["traces"].as_array().unwrap() {
        assert_eq!(t["meta"]["spectrum"], Value::Null);
    }
    let mut back = new.clone();
    for t in back["traces"].as_array_mut().unwrap() {
        t["meta"].as_object_mut().unwrap().remove("spectrum");
    }
    without_crosstalk_mics(&mut back);
    back["version"] = Value::from(56);
    assert_eq!(back, old);
    let mut bad = manifest(56);
    bad["traces"] = serde_json::json!([{ "file": "traces/1.csv" }]);
    let e = STEPS.upgrade_value(56, bad).unwrap_err();
    assert!(matches!(&e, UpgradeError::Step { from: 56, .. }), "{e:?}");
}

/// Format 57's sweep played one level: it becomes the list's only level. Its traces kept
/// no input name or kind: the name reads as the channel, the kind as a mic where the trace
/// carries one. Nothing else of the manifest moves.
#[test]
fn a_sweep_of_format_57_plays_its_level_as_a_list_of_one() {
    let mut old = manifest(57);
    old["measurements"] = serde_json::json!([
        { "config": { "kind": { "type": "sweep", "config": { "level": -20.0, "repeats": 1 } } } },
        { "config": { "kind": { "type": "transfer", "config": { "level": -3.0 } } } },
    ]);
    old["traces"] = serde_json::json!([
        { "meta": { "id": 1, "mic": { "name": "MM1" },
                    "source": { "type": "sweep", "level": -20.0, "measurement_input": 4 } } },
        { "meta": { "id": 2, "mic": null,
                    "source": { "type": "sweep", "level": -30.0, "measurement_input": 0 } } },
        { "meta": { "id": 3, "source": { "type": "captured" } } },
    ]);
    let new = STEPS.upgrade_value(57, old.clone()).unwrap();
    let sweep = &new["measurements"][0]["config"]["kind"]["config"];
    assert_eq!(sweep["levels"], serde_json::json!([-20.0]));
    assert!(sweep.get("level").is_none());
    let s1 = &new["traces"][0]["meta"]["source"];
    assert_eq!(s1["input_name"], "Input 5");
    assert_eq!(s1["input_kind"], "mic");
    assert_eq!(s1["level"], -20.0);
    let s2 = &new["traces"][1]["meta"]["source"];
    assert_eq!(s2["input_name"], "Input 1");
    assert_eq!(s2["input_kind"], "line");

    let mut back = new.clone();
    let c = back["measurements"][0]["config"]["kind"]["config"]
        .as_object_mut()
        .unwrap();
    let levels = c.remove("levels").unwrap();
    c.insert("level".into(), levels[0].clone());
    // The next step's.
    c.remove("crosstalk_inputs");
    for t in back["traces"].as_array_mut().unwrap().iter_mut().take(2) {
        let src = t["meta"]["source"].as_object_mut().unwrap();
        src.remove("input_name");
        src.remove("input_kind");
    }
    without_crosstalk_mics(&mut back);
    back["version"] = Value::from(57);
    assert_eq!(back, old);

    let mut bad = manifest(57);
    bad["measurements"] =
        serde_json::json!([{ "config": { "kind": { "type": "sweep", "config": {} } } }]);
    let e = STEPS.upgrade_value(57, bad).unwrap_err();
    assert!(matches!(&e, UpgradeError::Step { from: 57, .. }), "{e:?}");
}

/// Format 58's sweep had no crosstalk inputs: it lists none. Nothing else of the manifest
/// moves.
#[test]
fn a_sweep_of_format_58_lists_no_crosstalk_inputs() {
    let mut old = manifest(58);
    old["measurements"] = serde_json::json!([
        { "config": { "kind": { "type": "sweep", "config": { "levels": [-20.0] } } } },
        { "config": { "kind": { "type": "transfer", "config": { "level": -3.0 } } } },
    ]);
    let new = STEPS.upgrade_value(58, old.clone()).unwrap();
    let sweep = &new["measurements"][0]["config"]["kind"]["config"];
    assert_eq!(sweep["crosstalk_inputs"], serde_json::json!([]));
    assert!(
        new["measurements"][1]["config"]["kind"]["config"]
            .get("crosstalk_inputs")
            .is_none()
    );

    let mut back = new.clone();
    back["measurements"][0]["config"]["kind"]["config"]
        .as_object_mut()
        .unwrap()
        .remove("crosstalk_inputs");
    back["version"] = Value::from(58);
    assert_eq!(back, old);

    let mut bad = manifest(58);
    bad["measurements"] =
        serde_json::json!([{ "config": { "kind": { "type": "sweep", "config": null } } }]);
    let e = STEPS.upgrade_value(58, bad).unwrap_err();
    assert!(matches!(&e, UpgradeError::Step { from: 58, .. }), "{e:?}");
}

/// Format 59 had no level-steps kind: a manifest without traces moves on unchanged but for
/// its version.
#[test]
fn a_manifest_of_format_59_moves_on_unchanged() {
    let mut old = manifest(59);
    old["measurements"] = serde_json::json!([
        { "config": { "kind": { "type": "sweep", "config": { "levels": [-20.0] } } } },
    ]);
    let mut new = STEPS.upgrade_value(59, old.clone()).unwrap();
    assert_eq!(new["version"], Value::from(VERSION));
    new["version"] = Value::from(59);
    assert_eq!(new, old);
}

/// Takes off what the step from format 64 gives every trace.
fn without_crosstalk_mics(m: &mut Value) {
    for t in m["traces"].as_array_mut().unwrap() {
        let p = t.as_object_mut().unwrap().remove("crosstalk_mic_points");
        assert_eq!(p, Some(Value::Array(Vec::new())));
    }
    without_crosstalk_mic_rev(m);
}

/// Takes off what the step from format 66 gives every trace.
fn without_crosstalk_mic_rev(m: &mut Value) {
    for t in m["traces"].as_array_mut().unwrap() {
        let p = t["meta"]
            .as_object_mut()
            .unwrap()
            .remove("crosstalk_mic_rev");
        assert_eq!(p, Some(Value::from(0)));
    }
    without_clocks_lost(m);
}

/// Takes off what the step from format 67 gives every trace.
fn without_clocks_lost(m: &mut Value) {
    for t in m["traces"].as_array_mut().unwrap() {
        let p = t["meta"].as_object_mut().unwrap().remove("clocks_lost");
        assert_eq!(p, Some(Value::Array(Vec::new())));
    }
}

/// Format 60's captured spectra kept no tones, and an A-weighted band level beside the
/// plain one: each reads as having no tones and loses that level; a trace without an
/// analysis keeps none, an import holds levels, and nothing else of the manifest moves.
#[test]
fn a_captured_spectrum_of_format_60_has_no_tones() {
    let mut old = manifest(60);
    old["traces"] = serde_json::json!([
        { "meta": { "id": 1, "spectrum": { "window": "hann", "noise": null } } },
        { "meta": { "id": 2, "spectrum": null, "source": { "type": "imported" } } },
        { "meta": { "id": 3, "spectrum": { "tones": [], "noise": { "reading":
            { "type": "read", "level": -77.5, "a_weighted": -80.0 } } } } },
    ]);
    let mut new = STEPS.upgrade_value(60, old.clone()).unwrap();
    assert_eq!(new["version"], Value::from(VERSION));
    let s = new["traces"][0]["meta"]["spectrum"]
        .as_object_mut()
        .unwrap();
    assert_eq!(s.remove("tones"), Some(Value::Array(Vec::new())));
    let s = new["traces"][1]["meta"]["source"].as_object_mut().unwrap();
    assert_eq!(s.remove("level_difference"), Some(Value::Bool(false)));
    without_crosstalk_mics(&mut new);
    new["version"] = Value::from(60);
    old["traces"][2]["meta"]["spectrum"]["noise"]["reading"]
        .as_object_mut()
        .unwrap()
        .remove("a_weighted");
    assert_eq!(new, old);
    let mut bad = manifest(60);
    bad["traces"] = serde_json::json!([{ "file": "traces/1.csv" }]);
    let e = STEPS.upgrade_value(60, bad).unwrap_err();
    assert!(matches!(&e, UpgradeError::Step { from: 60, .. }), "{e:?}");
}

/// Format 60 named no level difference: a capture of spectra subtracted is one, and so is an
/// average holding one; a subtraction of transfer functions, a sum of spectra and an average
/// of levels are not.
#[test]
fn the_level_differences_of_format_60_are_named() {
    let math =
        |op: &str| serde_json::json!({ "type": "math", "expr": { "type": "binary", "op": op } });
    let average = |of: [u32; 2]| serde_json::json!({ "type": "average", "traces": of });
    let mut old = manifest(60);
    old["traces"] = [
        ("spectrum", math("subtract"), true),
        ("transfer", math("subtract"), false),
        ("spectrum", math("add"), false),
        ("spectrum", average([1, 3]), true),
        ("spectrum", average([3, 9]), false),
        ("spectrum", average([3, 4]), true),
    ]
    .iter()
    .enumerate()
    .map(|(i, (kind, source, _))| {
        serde_json::json!({ "meta": { "id": i + 1, "kind": { "type": kind }, "source": source } })
    })
    .collect();
    let new = STEPS.upgrade_value(60, old).unwrap();
    let named: Vec<bool> = new["traces"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["meta"]["source"]["level_difference"].as_bool().unwrap())
        .collect();
    assert_eq!(named, [true, false, false, true, false, true]);
}

/// Format 61's stored RTAs kept no weighting: each reads as one whose weighting was not
/// recorded, and nothing else of the manifest moves.
#[test]
fn the_weighting_of_an_rta_of_format_61_is_not_recorded() {
    let mut old = manifest(61);
    old["traces"] = serde_json::json!([
        { "meta": { "id": 1, "kind": { "type": "rta", "scale": "dbfs" } } },
        { "meta": { "id": 2, "kind": { "type": "transfer" } } },
    ]);
    let mut new = STEPS.upgrade_value(61, old.clone()).unwrap();
    assert_eq!(new["version"], Value::from(VERSION));
    let kind = new["traces"][0]["meta"]["kind"].as_object_mut().unwrap();
    assert_eq!(kind.remove("weighting"), Some(Value::Null));
    without_crosstalk_mics(&mut new);
    new["version"] = Value::from(61);
    assert_eq!(new, old);
}

/// Format 64 kept no mic curve of a crosstalk input: every trace reads as having none, and
/// nothing else of the manifest moves.
#[test]
fn a_trace_of_format_64_has_no_crosstalk_mic_curves() {
    let mut old = manifest(64);
    old["traces"] = serde_json::json!([
        { "meta": { "id": 1 }, "file": "traces/1.csv", "mic_curve_points": [[1000.0, 0.0]] },
    ]);
    let mut new = STEPS.upgrade_value(64, old.clone()).unwrap();
    assert_eq!(new["version"], Value::from(VERSION));
    without_crosstalk_mics(&mut new);
    new["version"] = Value::from(64);
    assert_eq!(new, old);
}

/// A manifest of format 62 or 63 without traces is a current one as it is: only a dynamics
/// trace's file may say more.
#[test]
fn a_manifest_of_format_62_or_63_is_unchanged() {
    for v in [62, 63] {
        let old = manifest(v);
        let mut new = STEPS.upgrade_value(v, old.clone()).unwrap();
        assert_eq!(new["version"], Value::from(VERSION));
        new["version"] = Value::from(v);
        assert_eq!(new, old);
    }
}

/// A trace of format 65 says nothing of a stale part and reads as having none, and one of 66
/// had no crosstalk input's curve changed after its capture.
#[test]
fn a_trace_of_format_65_or_66_counts_no_changed_crosstalk_curve() {
    for v in [65, 66] {
        let mut old = manifest(v);
        old["traces"] = serde_json::json!([
            { "meta": { "id": 1 }, "file": "traces/1.csv", "crosstalk_mic_points": [] },
        ]);
        let mut new = STEPS.upgrade_value(v, old.clone()).unwrap();
        assert_eq!(new["version"], Value::from(VERSION));
        without_crosstalk_mic_rev(&mut new);
        new["version"] = Value::from(v);
        assert_eq!(new, old);
    }
}

/// A trace of format 67 names no rig whose clocks did not hold, and nothing else of the
/// manifest moves.
#[test]
fn a_trace_of_format_67_names_no_lost_clocks() {
    let mut old = manifest(67);
    old["traces"] = serde_json::json!([
        { "meta": { "id": 1, "crosstalk_mic_rev": 2 }, "file": "traces/1.csv" },
    ]);
    let mut new = STEPS.upgrade_value(67, old.clone()).unwrap();
    assert_eq!(new["version"], Value::from(VERSION));
    without_clocks_lost(&mut new);
    new["version"] = Value::from(67);
    assert_eq!(new, old);
    let mut bad = manifest(67);
    bad["traces"] = serde_json::json!([{ "file": "traces/1.csv" }]);
    let e = STEPS.upgrade_value(67, bad).unwrap_err();
    assert!(matches!(&e, UpgradeError::Step { from: 67, .. }), "{e:?}");
}
