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
            "signal": { "type": "sine", "freq": 1000.0 }, "level": -20.0 } } },
        { "config": { "stimulus": { "signal": { "type": "pink" }, "level": -20.0 } } },
        { "config": { "stimulus": null } },
    ]);
    let new = STEPS.upgrade_value(54, old).unwrap();
    let ms = &new["measurements"];
    assert_eq!(
        ms[0]["config"]["stimulus"]["signal"],
        serde_json::json!({ "type": "sine", "freq": 1000.0, "on_bin": true })
    );
    assert_eq!(
        ms[1]["config"]["stimulus"]["signal"],
        serde_json::json!({ "type": "pink" })
    );
    assert_eq!(ms[2]["config"]["stimulus"], Value::Null);
    // A sine that already says is left as it says.
    let mut said = serde_json::json!({ "type": "sine", "freq": 50.0, "on_bin": false });
    sines_without_lock(&mut said);
    assert_eq!(said["on_bin"], false);
}
