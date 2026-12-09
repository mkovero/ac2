use super::*;
use ac2_proto::model::layout::{
    EntryRef, PaneContent, PaneEntry, PlotChrome, RigRef, SpectrumView,
};
use ac2_proto::model::{MeasKind, SpecLevel, SpecResolution, SplConfig, Window};
use serde_json::json;

fn spl() -> MeasConfig {
    let c = SplConfig::on_input(2, Weighting::C, TimeWeighting::Slow);
    MeasConfig {
        scope: ac2_proto::model::MeasScope::Session,
        name: "FOH SPL".into(),
        kind: MeasKind::Spl { config: c },
        stimulus: None,
    }
}

#[test]
fn an_osc_cue_of_format_26_becomes_an_action_with_no_levels() {
    let c = spl();
    let msg = json!({ "path": "/light/red", "args": [{ "type": "int", "value": 1 }],
                      "append_level": true });
    let mut v = serde_json::to_value(&c).unwrap();
    let old_cue = json!({ "ok": null, "near": null, "over": msg, "fault": null });
    v["kind"]["config"]["cue"] = old_cue.clone();
    v["kind"]["config"]["leq"]["windows"][0]["cue"] = old_cue;
    let mut notes = Vec::new();
    let got = meas_config(&v, &mut notes).unwrap();
    assert!(notes.is_empty(), "{notes:?}");
    let MeasKind::Spl { config: got } = got.kind else {
        panic!("an spl meter")
    };
    let want = ac2_proto::model::CueAction {
        osc: Some(serde_json::from_value(msg).unwrap()),
        dmx: vec![],
    };
    for cue in [got.cue.as_deref(), got.leq.windows[0].cue.as_deref()] {
        let cue = cue.expect("the cue is kept");
        assert_eq!(cue.over.as_ref(), Some(&want));
        assert_eq!(cue.ok, None);
    }
}

/// A pane in this version's shape.
fn current_pane(content: PaneContent) -> serde_json::Value {
    let auto = json!({ "at": null, "scale": 1.0 });
    let pane = json!({ "kind": "spectrum", "transfer_view": "magnitude",
                       "spectrum_view": "spectrum",
                       "spectrum_camera": ac2_proto::model::layout::SpectrumCamera::default(),
                       "spl_view": "meter_leq", "sweep_view": "response",
                       "programme_view": "meters", "sweep_reference": true,
                       "dynamics": ac2_proto::model::layout::DynamicsPane::default(),
                       "chrome": "no_grid", "min_max": false, "content": content,
                       "display": ac2_proto::model::layout::PaneDisplay::default(),
                       "levels": { "transfer": null, "spectrum_dbfs": null,
                                   "spectrum_spl": null, "distortion": null },
                       "plates": { "legend": auto,
                                   "readout": { "at": [1.0, 0.5], "scale": 1.5 },
                                   "mark": auto, "peaks": auto, "harmonics": auto,
                                   "loudness": auto } });
    json!({ "type": "pane", "pane": pane })
}

fn with_layout(layout: serde_json::Value) -> serde_json::Value {
    json!({ "id": 7, "config": serde_json::to_value(spl()).unwrap(),
            "running": true, "delay": null, "colour": { "type": "hue", "index": 2 }, "layout": layout })
}

/// A layout of this version's shape is taken whole, nothing said.
#[test]
fn a_layout_of_this_version_reads_whole() {
    let content = PaneContent::Curves {
        entries: vec![PaneEntry {
            rig: RigRef::ThisRig,
            what: EntryRef::Live { meas: MeasId(3) },
        }],
    };
    let m = old_meas(&with_layout(current_pane(content.clone()))).unwrap();
    assert!(m.notes.is_empty(), "{:?}", m.notes);
    let layout = m.layout.expect("the layout");
    let panes = layout.panes();
    assert_eq!(panes[0].content, content);
    assert_eq!(panes[0].chrome, PlotChrome::NoGrid);
    assert_eq!(panes[0].plates.readout.at, Some([1.0, 0.5]));
}

/// A layout of an older shape (here format 27's, before panes carried a pick, levels or
/// plates) costs the layout only: the measurement is salvaged with everything else it
/// held, falls back to the default layout, and the note says so.
#[test]
fn a_layout_of_an_older_shape_falls_back_to_the_default() {
    let pane = json!({ "kind": "spl", "transfer_view": "magnitude",
                       "spectrum_view": "spectrogram", "spl_view": "meter_leq",
                       "sweep_view": "response", "chrome": "full" });
    let m = old_meas(&with_layout(json!({ "type": "pane", "pane": pane }))).unwrap();
    assert_eq!(m.layout, None);
    assert_eq!(m.old_id, Some(MeasId(7)));
    assert_eq!(m.config, spl());
    assert!(m.running);
    assert_eq!(m.colour, Some(ColourFamily::Hue { index: 2 }));
    assert_eq!(m.notes.len(), 1, "{:?}", m.notes);
    assert!(m.notes[0].contains("the default layout"), "{:?}", m.notes);
}

/// An older version's compare list is dropped and said so; the rest is read.
#[test]
fn a_compare_list_is_dropped_and_named() {
    let mut v = with_layout(serde_json::Value::Null);
    v["compared"] = json!([{ "type": "meas", "meas": 3 }, { "type": "trace", "trace": 9 }]);
    let m = old_meas(&v).unwrap();
    assert_eq!(m.config, spl());
    assert_eq!(m.notes.len(), 1, "{:?}", m.notes);
    assert!(
        m.notes[0].contains("compare list (2 curve(s))"),
        "{:?}",
        m.notes
    );
}

#[test]
fn a_config_that_fits_is_taken_whole() {
    let c = spl();
    let mut notes = Vec::new();
    let v = serde_json::to_value(&c).unwrap();
    assert_eq!(meas_config(&v, &mut notes).unwrap(), c);
    assert!(notes.is_empty(), "{notes:?}");
}

/// A layout of format 51 comes over whole: its panes take a new pane's display switches,
/// and a spectrum pane over its spectrograph the curve view, with a note.
#[test]
fn a_layout_of_format_51_comes_over_split_view_as_the_curve() {
    let mut layout = current_pane(PaneContent::Nothing);
    let pane = layout["pane"].as_object_mut().unwrap();
    pane.remove("sweep_reference");
    pane.remove("sweep_peaks");
    pane.remove("min_max");
    pane.remove("display");
    pane.insert("spectrum_view".into(), json!("spectrum_spectrograph"));
    let m = old_meas(&with_layout(layout)).unwrap();
    let layout = m.layout.expect("the layout");
    let pane = layout.panes()[0];
    assert_eq!(pane.spectrum_view, SpectrumView::Spectrum);
    assert!(pane.sweep_reference);
    assert!(!pane.sweep_peaks);
    assert!(!pane.min_max);
    assert_eq!(
        pane.display,
        ac2_proto::model::layout::PaneDisplay::default()
    );
    assert_eq!(pane.chrome, PlotChrome::NoGrid);
    assert_eq!(m.notes.len(), 1, "{:?}", m.notes);
    assert!(m.notes[0].contains("pane of its own"), "{:?}", m.notes);
}

/// A measurement of format 52 has no polarity, coherence mask or phase reference of its
/// live curve, nor a frequency axis on its panes: it comes over whole, nothing said (a
/// salvaged curve starts as measured, its panes on the home range).
#[test]
fn a_measurement_of_format_52_comes_over_whole() {
    let mut layout = current_pane(PaneContent::Nothing);
    let display = layout["pane"]["display"].as_object_mut().unwrap();
    assert!(display.remove("freq_hz").is_some());
    let mut v = with_layout(layout);
    let o = v.as_object_mut().unwrap();
    o.insert("offset".into(), json!(0.0));
    o.insert("eq".into(), json!([]));
    o.insert("next_run".into(), json!(1));
    let m = old_meas(&v).unwrap();
    assert!(m.notes.is_empty(), "{:?}", m.notes);
    assert_eq!(m.config, spl());
    assert_eq!(m.old_id, Some(MeasId(7)));
    assert!(m.running);
    let layout = m.layout.expect("the layout");
    assert_eq!(layout.panes()[0].display.freq_hz, None);
}

/// A measurement of format 53 keeps how its live curves read (offset, polarity, coherence
/// mask, phase reference by its old ids) and has no shown-or-hidden: it comes over whole,
/// shown, nothing said.
#[test]
fn a_measurement_of_format_53_keeps_how_its_curves_read() {
    let mut v = with_layout(current_pane(PaneContent::Nothing));
    let o = v.as_object_mut().unwrap();
    o.insert("offset".into(), json!(-3.0));
    o.insert("polarity".into(), json!("inverted"));
    o.insert("coherence_mask".into(), json!(0.5));
    o.insert(
        "phase_reference".into(),
        json!({ "type": "live", "meas": 3 }),
    );
    o.insert("eq".into(), json!([]));
    o.insert("next_run".into(), json!(1));
    let m = old_meas(&v).unwrap();
    assert!(m.notes.is_empty(), "{:?}", m.notes);
    assert_eq!(
        m.curves,
        OldCurves {
            offset: Db(-3.0),
            polarity: Polarity::Inverted,
            coherence_mask: Some(0.5),
            phase_reference: Some(CurveRef::Live { meas: MeasId(3) }),
            visible: true,
        }
    );
    // One of this version's shape keeps its hidden curves.
    v.as_object_mut()
        .unwrap()
        .insert("visible".into(), json!(false));
    let m = old_meas(&v).unwrap();
    assert!(m.notes.is_empty(), "{:?}", m.notes);
    assert!(!m.curves.visible);
    assert_eq!(m.curves.polarity, Polarity::Inverted);
}

/// A measurement of format 50 has no stimulus: it comes over whole, with none set and
/// nothing to say (the app arms the rig's own settings and stores them on first use).
#[test]
fn a_measurement_of_format_50_comes_over_with_no_stimulus() {
    let c = spl();
    let mut v = serde_json::to_value(&c).unwrap();
    v.as_object_mut().unwrap().remove("stimulus");
    let mut notes = Vec::new();
    assert_eq!(meas_config(&v, &mut notes).unwrap(), c);
    assert!(notes.is_empty(), "{notes:?}");
}

/// A measurement's stimulus of format 55 and before comes over as the spec it played:
/// the level in the signal, each output a route at 0 dB trim; a sine of format 54 locked.
#[test]
fn an_old_stimulus_comes_over_as_a_spec() {
    use ac2_proto::model::{Route, StimSignal, StimSpec};
    let c = spl();
    let mut v = serde_json::to_value(&c).unwrap();
    v["stimulus"] = json!({ "signal": { "type": "sine", "freq": 1000.0 }, "level": -30.0,
                            "band": null, "outputs": [0, 2] });
    let mut notes = Vec::new();
    let got = meas_config(&v, &mut notes).unwrap();
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(
        got.stimulus,
        Some(StimSpec {
            signal: StimSignal::Sine {
                freq: ac2_proto::units::Hz(1000.0),
                on_bin: true,
                level: ac2_proto::units::Dbfs(-30.0),
            },
            routes: vec![Route::unity(0), Route::unity(2)],
        })
    );
}

#[test]
fn a_field_this_version_lacks_is_dropped_and_named() {
    let c = spl();
    let mut v = serde_json::to_value(&c).unwrap();
    v["kind"]["config"]["loudness_war"] = json!(true);
    let mut notes = Vec::new();
    assert_eq!(meas_config(&v, &mut notes).unwrap(), c);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(
        notes[0].contains("`kind.config.loudness_war` is not a setting"),
        "{notes:?}"
    );
}

#[test]
fn a_setting_the_old_file_lacks_takes_the_default_and_says_so() {
    let c = spl();
    let mut v = serde_json::to_value(&c).unwrap();
    v["kind"]["config"]
        .as_object_mut()
        .unwrap()
        .remove("weighting");
    let mut notes = Vec::new();
    let got = meas_config(&v, &mut notes).unwrap();
    let MeasKind::Spl { config } = got.kind else {
        panic!("{got:?}")
    };
    // Input and time weighting come from the old file; the weighting is the default.
    assert_eq!(config.input, 2);
    assert_eq!(config.time_weighting, TimeWeighting::Slow);
    assert_eq!(config.weighting, Weighting::A);
    assert!(
        notes
            .iter()
            .any(|n| n.contains("`kind.config.weighting` was not in the old session")),
        "{notes:?}"
    );
}

#[test]
fn a_value_of_the_wrong_shape_keeps_the_default() {
    let c = spl();
    let mut v = serde_json::to_value(&c).unwrap();
    v["kind"]["config"]["input"] = json!("one");
    let mut notes = Vec::new();
    let got = meas_config(&v, &mut notes).unwrap();
    let MeasKind::Spl { config } = got.kind else {
        panic!("{got:?}")
    };
    assert_eq!(config.input, 0);
    assert_eq!(config.weighting, Weighting::C);
    assert!(notes[0].contains("does not fit this version"), "{notes:?}");
}

#[test]
fn an_fft_length_of_format_23_is_a_fixed_resolution() {
    let v = json!({"name": "Spectrum 1", "kind": {"type": "spectrum", "config": {
        "input": 3, "fft_len": 4096, "window": "blackman_harris4", "averaging": {"type": "off"},
        "smoothing": "twenty_fourth"}}});
    let mut notes = Vec::new();
    let got = meas_config(&v, &mut notes).unwrap();
    let MeasKind::Spectrum { config } = got.kind else {
        panic!("{got:?}")
    };
    assert_eq!(config.resolution, SpecResolution::Fixed { fft_len: 4096 });
    assert_eq!(config.input, 3);
    assert_eq!(config.window, Window::BlackmanHarris4);
    // Before format 25 every spectrum read tone power: the level is filled in as
    // tone and named.
    assert_eq!(config.level, SpecLevel::Tone);
    // The display settings of format 28 and the stimulus of format 51 take their
    // defaults too.
    assert_eq!(notes.len(), 3, "{notes:?}");
    assert!(notes[0].contains("kind.config.display"), "{notes:?}");
    assert!(notes[1].contains("kind.config.level"), "{notes:?}");
    assert!(notes[2].contains("`stimulus`"), "{notes:?}");
}

#[test]
fn a_measurement_of_format_27_draws_with_the_defaults() {
    // Format 27 kept no display settings, compare list or offset with a measurement.
    let mut config = serde_json::to_value(MeasConfig {
        scope: ac2_proto::model::MeasScope::Session,
        name: "Spectrum 1".into(),
        kind: MeasKind::Spectrum {
            config: SpectrumConfig::on_input(3),
        },
        stimulus: None,
    })
    .unwrap();
    config["kind"]["config"]
        .as_object_mut()
        .unwrap()
        .remove("display");
    let v = json!({"id": 4, "config": config, "running": true, "delay": null,
                   "colour": null, "layout": null});
    let m = old_meas(&v).unwrap();
    assert_eq!(m.old_id, Some(MeasId(4)));
    assert!(m.running);
    assert_eq!(
        m.config.kind.display(),
        Some(&ac2_proto::model::SpectrumDisplay::default())
    );
    assert_eq!(m.notes.len(), 1, "{:?}", m.notes);
    assert!(m.notes[0].contains("kind.config.display"), "{:?}", m.notes);
}

#[test]
fn a_transfer_resolution_of_the_old_shape_is_named_plainly() {
    let v = json!({"name": "Main", "kind": {"type": "transfer", "config": {
        "reference_input": 0, "measurement_input": 1, "resolution": "ninety_sixth"}}});
    let mut notes = Vec::new();
    let got = meas_config(&v, &mut notes).unwrap();
    let MeasKind::Transfer { config } = got.kind else {
        panic!("{got:?}")
    };
    assert_eq!(config.resolution, TransferResolution::default());
    assert_eq!((config.reference_input, config.measurement_input), (0, 1));
    let note = notes
        .iter()
        .find(|n| n.contains("kind.config.resolution"))
        .unwrap_or_else(|| panic!("{notes:?}"));
    assert_eq!(
        note,
        "`kind.config.resolution` the transfer's resolution was not kept \
         (\"ninety_sixth\" in the old session): now 1/48 oct"
    );
}

#[test]
fn a_sweep_is_never_rebuilt_from_defaults() {
    let v = json!({"name": "Sweep", "kind": {"type": "sweep", "config": {"level": -20.0}}});
    let mut notes = Vec::new();
    assert!(meas_config(&v, &mut notes).is_err());
}
