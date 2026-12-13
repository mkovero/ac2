//! `ac2 session salvage` of sessions saved by earlier format versions (fixtures under
//! `tests/fixtures/salvage`, in the shapes of formats 20, 22, 23 and 24) into a real
//! daemon: measurements with their settings, colours and delays, the trace under its
//! measurement, the math trace on the restored ids, and the running ones started only
//! where the audio I/O captures their inputs. The fixtures were saved from the fake
//! backend; the format 20 and 22 manifests are the format-23 one less the fields those versions
//! lacked (`layout`; `colour` too in 20, which also has a nudged, tracking delay), and the
//! trace's magnitude columns were filled in by hand because the fake input measured silence,
//! which an import refuses.
#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};

use ac2_client::{Client, Endpoints};
use ac2_proto::Command;
use ac2_proto::model::layout::{AxisSpan, PaneContent, PaneKind};
use ac2_proto::model::{
    ColourFamily, CurveRef, MathExpr, MeasKind, Measurement, Operand, Polarity, SessionRef,
    SpecLevel, SpecResolution, TfAveraging, TraceOwner, Weighting, Window,
};
use ac2_proto::{MeasCoherenceMaskArgs, MeasPhaseReferenceArgs, MeasPolarityArgs, MeasVisibleArgs};
use serde_json::Value;

use super::common::{client, document, fake_backend, rig_on, run_json as run, stream};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/salvage")
}

/// The fixture session of `version` as a session folder: its manifest beside the trace
/// and SPL log files the three versions share.
fn session_dir(version: u32, into: &Path) -> PathBuf {
    let dir = into.join(format!("autosave.v{version}"));
    for sub in ["traces", "spl"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
        for e in std::fs::read_dir(fixtures().join("files").join(sub)).unwrap() {
            let e = e.unwrap();
            std::fs::copy(e.path(), dir.join(sub).join(e.file_name())).unwrap();
        }
    }
    std::fs::copy(
        fixtures().join(format!("v{version}/session.json")),
        dir.join("session.json"),
    )
    .unwrap();
    dir
}

struct Rig {
    _h: ac2d::Handle,
    ep: Endpoints,
    c: Client,
    dir: tempfile::TempDir,
}

async fn rig(open_inputs: Option<Vec<u16>>) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let (h, ep) = rig_on(fake_backend(), |cfg| {
        cfg.cal_store = Some(dir.path().join("calibrations.json"));
        // Each daemon its own: a salvage uploads its traces, spooled by transfer number
        // in the session folder, which daemons of other tests would share otherwise.
        cfg.session_dir = Some(dir.path().join("sessions"));
    });
    let c = client(&ep, "salvage-rig-test").await;
    if let Some(inputs) = open_inputs {
        c.call(Command::StreamOpen {
            config: stream(inputs),
        })
        .await
        .unwrap();
    }
    Rig { _h: h, ep, c, dir }
}

async fn salvage(r: &Rig, version: u32) -> Value {
    let dir = session_dir(version, r.dir.path());
    let (code, text) = run(&r.ep, &["session", "salvage", dir.to_str().unwrap()]).await;
    assert_eq!(code, 0, "{text}");
    let report = document(&text);
    assert_eq!(report["version"], version, "{report:#}");
    report
}

fn item<'r>(report: &'r Value, name: &str) -> &'r Value {
    report["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["name"] == name)
        .unwrap_or_else(|| panic!("no item {name}: {report:#}"))
}

fn notes(item: &Value) -> String {
    item["notes"].to_string()
}

async fn meas(c: &Client, name: &str) -> Measurement {
    let s = c.snapshot().await.unwrap().state;
    s.measurements
        .into_iter()
        .find(|m| m.config.name == name)
        .unwrap_or_else(|| panic!("no measurement {name}"))
}

/// The delay of the transfer measurement `m`.
async fn delay(c: &Client, m: &Measurement) -> ac2_proto::model::Delay {
    let s = c.snapshot().await.unwrap().state;
    s.delay(m.id).cloned().expect("delay")
}

/// What every version's fixture holds, restored the same.
async fn check_common(r: &Rig, report: &Value) {
    for name in ["FOH SPL", "TF 1", "Spectrum 1", "TF 1 vs S1", "TF 1 S1"] {
        assert_eq!(item(report, name)["restored"], true, "{report:#}");
    }

    let spl = meas(&r.c, "FOH SPL").await;
    let MeasKind::Spl { config } = &spl.config.kind else {
        panic!("{spl:?}")
    };
    assert_eq!(config.input, 0);
    assert_eq!(config.weighting, Weighting::C);
    let windows: Vec<_> = config
        .leq
        .windows
        .iter()
        .map(|w| (w.duration.0, w.limit.map(|l| l.0)))
        .collect();
    assert_eq!(windows, [(60.0, None), (3600.0, Some(80.0))]);
    assert_eq!(config.leq.horizon.0, 600.0);
    let peaks = &config.leq.peaks;
    assert_eq!(peaks.lcpeak.as_ref().map(|p| p.limit.0), Some(140.0));
    assert_eq!(peaks.lafmax.as_ref().map(|p| p.limit.0), Some(115.0));
    let bands = config.bands.as_ref().expect("band meter");
    assert_eq!(bands.windows.len(), 11);
    assert_eq!(
        bands.predicted.as_ref().map(|p| p.night.map(|n| n.0)),
        Some(Some(25.0))
    );
    assert!(
        !notes(item(report, "FOH SPL")).contains("does not fit"),
        "{report:#}"
    );

    let tf = meas(&r.c, "TF 1").await;
    let MeasKind::Transfer { config } = &tf.config.kind else {
        panic!("{tf:?}")
    };
    assert_eq!((config.reference_input, config.measurement_input), (1, 0));
    assert_eq!(config.averaging, TfAveraging::Fifo { blocks: 16 });
    assert!(config.smoothing.is_some());
    assert!(!tf.running, "TF 1 was saved stopped");

    // Format 23's single FFT length is this version's fixed resolution.
    let spec = meas(&r.c, "Spectrum 1").await;
    let MeasKind::Spectrum { config } = &spec.config.kind else {
        panic!("{spec:?}")
    };
    assert_eq!(config.resolution, SpecResolution::Fixed { fft_len: 65_536 });
    assert_eq!(config.window, Window::Hann);
    assert!(config.smoothing.is_some());
    assert!(
        !notes(item(report, "Spectrum 1")).contains("fft_len"),
        "{report:#}"
    );

    // The math trace computes from the restored TF 1 and its trace.
    let s = r.c.snapshot().await.unwrap().state;
    let trace = s
        .traces
        .iter()
        .find(|t| t.edit.name == "TF 1 S1")
        .expect("trace");
    assert_eq!(trace.edit.owner, TraceOwner::Meas { meas: tf.id });
    assert_eq!(trace.edit.slot, Some(2));
    assert!(trace.edit.smoothing.is_some());
    let math = meas(&r.c, "TF 1 vs S1").await;
    let MeasKind::Math { config } = &math.config.kind else {
        panic!("{math:?}")
    };
    assert_eq!(config.owner, TraceOwner::Meas { meas: tf.id });
    let MathExpr::Binary { a, b, .. } = config.expr else {
        panic!("{config:?}")
    };
    assert_eq!(a, Operand::Meas { meas: tf.id });
    assert_eq!(b, Operand::Trace { trace: trace.id });

    // The Leq history is not taken back, and the summary says so.
    let log = report["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["what"] == "spl_log")
        .expect("spl log row");
    assert_eq!(log["restored"], false);
    assert_eq!(log["name"], "FOH SPL");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn format_22_comes_back_with_colours_and_running_state() {
    let r = rig(Some(vec![0, 1])).await;
    let report = salvage(&r, 22).await;
    check_common(&r, &report).await;
    let tf = meas(&r.c, "TF 1").await;
    assert_eq!(tf.colour, Some(ColourFamily::Hue { index: 2 }));
    let d = delay(&r.c, &tf).await;
    assert!((d.applied.0 - 0.0025).abs() < 1e-9, "{d:?}");
    // Running when saved and its input captured: started.
    assert!(meas(&r.c, "FOH SPL").await.running);
    assert!(meas(&r.c, "Spectrum 1").await.running);
}

/// Format 24 had no level mode: a spectrum read tone power at every resolution, so both
/// the fixed and the multi-resolution one come back as tone (what was on screen, and
/// what their stored traces hold) and the report names the setting it filled in.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn format_24_spectra_come_back_as_tone_and_say_so() {
    let r = rig(Some(vec![0, 1])).await;
    let report = salvage(&r, 24).await;
    check_common(&r, &report).await;
    for (name, resolution) in [
        ("Spectrum 1", SpecResolution::Fixed { fft_len: 65_536 }),
        ("Spectrum MR", SpecResolution::MULTI),
    ] {
        let m = meas(&r.c, name).await;
        let MeasKind::Spectrum { config } = &m.config.kind else {
            panic!("{m:?}")
        };
        assert_eq!(config.resolution, resolution);
        assert_eq!(config.level, SpecLevel::Tone, "{name}");
        let n = notes(item(&report, name));
        assert!(
            n.contains("level") && n.contains("tone"),
            "{name}: {report:#}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn format_20_keeps_the_delay_and_tracking_and_names_the_arrival_it_cannot() {
    let r = rig(Some(vec![0, 1])).await;
    let report = salvage(&r, 20).await;
    check_common(&r, &report).await;
    let tf = meas(&r.c, "TF 1").await;
    assert_eq!(tf.colour, None, "format 20 had no colour choice");
    let d = delay(&r.c, &tf).await;
    assert!((d.applied.0 - 0.0031).abs() < 1e-9, "{d:?}");
    assert!(d.tracking);
    assert!(
        notes(item(&report, "TF 1")).contains("is not kept"),
        "the arrival offset is named: {report:#}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn format_23_without_audio_reports_what_it_could_not_set() {
    let r = rig(None).await;
    let report = salvage(&r, 23).await;
    check_common(&r, &report).await;
    for name in ["FOH SPL", "Spectrum 1"] {
        assert!(
            notes(item(&report, name)).contains("no audio I/O is open"),
            "{report:#}"
        );
        assert!(!meas(&r.c, name).await.running);
    }
    assert!(
        notes(item(&report, "TF 1")).contains("not applied"),
        "{report:#}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_running_measurement_on_an_input_not_captured_is_left_stopped() {
    // Only input 2 is captured: the SPL meter and spectrum on input 1 stay stopped.
    let r = rig(Some(vec![1])).await;
    let report = salvage(&r, 22).await;
    check_common(&r, &report).await;
    assert!(
        notes(item(&report, "FOH SPL")).contains("input 1 is not captured"),
        "{report:#}"
    );
    assert!(!meas(&r.c, "FOH SPL").await.running);
    assert!(!meas(&r.c, "Spectrum 1").await.running);
}

/// Every pane layout under `node` (a map with `chrome` and `content`).
fn each_pane(node: &mut Value, f: &mut impl FnMut(&mut serde_json::Map<String, Value>)) {
    match node {
        Value::Object(o) => {
            if o.contains_key("chrome") && o.contains_key("content") {
                f(o);
            }
            for v in o.values_mut() {
                each_pane(v, f);
            }
        }
        Value::Array(a) => a.iter_mut().for_each(|v| each_pane(v, f)),
        _ => {}
    }
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &to.join(e.file_name()));
        } else {
            std::fs::copy(e.path(), to.join(e.file_name())).unwrap();
        }
    }
}

/// 50 Hz – 8 kHz, the axis `TF 1`'s panes are left on before the save.
const ZOOM: AxisSpan = AxisSpan {
    lo: 50.0,
    hi: 8_000.0,
};

/// The format-23 fixture salvaged into this build, `TF 1` inverted, masked at 0.5, its phase
/// referred to its own live curve, hidden and laid out on [`ZOOM`], saved, and the folder
/// written as format `version` (50 to 53) would have it: less what that version did not
/// keep.
async fn saved_as(version: u32, into: &Path) -> PathBuf {
    let r = rig(Some(vec![0, 1])).await;
    salvage(&r, 23).await;
    let tf = meas(&r.c, "TF 1").await;
    r.c.call(Command::MeasPolarity(MeasPolarityArgs {
        meas: tf.id,
        polarity: Polarity::Inverted,
    }))
    .await
    .unwrap();
    for cmd in [
        Command::MeasCoherenceMask(MeasCoherenceMaskArgs {
            meas: tf.id,
            below: Some(0.5),
        }),
        Command::MeasPhaseReference(MeasPhaseReferenceArgs {
            meas: tf.id,
            reference: Some(CurveRef::Live { meas: tf.id }),
        }),
        Command::MeasVisible(MeasVisibleArgs {
            meas: tf.id,
            visible: false,
        }),
    ] {
        r.c.call(cmd).await.unwrap();
    }
    let mut layout = ac2_proto::samples::pane_layout();
    for p in layout.panes_mut() {
        p.kind = PaneKind::Transfer;
        p.content = PaneContent::group(tf.id);
        p.display.freq_hz = Some(ZOOM);
    }
    r.c.call(Command::MeasLayout {
        meas: tf.id,
        layout: Some(layout),
        automatic: false,
    })
    .await
    .unwrap();
    r.c.call(Command::FileSave {
        session: SessionRef::Name { name: "now".into() },
        overwrite: true,
    })
    .await
    .unwrap();
    let dir = into.join(format!("autosave.v{version}"));
    copy_dir(&r.dir.path().join("sessions/now"), &dir);
    let file = dir.join("session.json");
    let mut doc: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(doc["version"], 57, "this build's save");
    doc["version"] = version.into();
    for m in doc["measurements"].as_array_mut().unwrap() {
        let o = m.as_object_mut().unwrap();
        assert!(o.remove("visible").is_some());
        if version <= 52 {
            for k in ["polarity", "coherence_mask", "phase_reference"] {
                assert!(o.remove(k).is_some(), "{k}");
            }
        }
        if version == 50 {
            o["config"].as_object_mut().unwrap().remove("stimulus");
        }
        each_pane(m, &mut |p| {
            if version <= 51 {
                for k in ["sweep_reference", "sweep_peaks", "min_max", "display"] {
                    p.remove(k);
                }
            } else if version == 52 {
                p["display"].as_object_mut().unwrap().remove("freq_hz");
            }
        });
    }
    std::fs::write(&file, serde_json::to_vec_pretty(&doc).unwrap()).unwrap();
    dir
}

/// A session folder of format 50 to 53 comes over whole: the reader restores every
/// measurement with no note, shown (those formats hold no hidden live curve). A 50 to 52
/// folder holds no polarity, mask, phase reference or pane zoom, so its live curve reads as
/// measured and its panes are on the home frequency range; from a 53 folder the reader
/// carries the polarity, the mask and the phase reference (moved to the measurement's new
/// id) and the panes' zoom.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn formats_50_to_53_come_back_whole() {
    let tmp = tempfile::tempdir().unwrap();
    for version in [50, 51, 52, 53] {
        let dir = saved_as(version, tmp.path()).await;
        let r = rig(Some(vec![0, 1])).await;
        let (code, text) = run(&r.ep, &["session", "salvage", dir.to_str().unwrap()]).await;
        assert_eq!(code, 0, "{text}");
        let report = document(&text);
        assert_eq!(report["version"], version, "{report:#}");
        check_common(&r, &report).await;
        for i in report["items"].as_array().unwrap() {
            if i["what"] != "measurement" {
                continue;
            }
            assert!(
                i["notes"].as_array().is_none_or(Vec::is_empty),
                "{version}: {report:#}"
            );
        }
        let tf = meas(&r.c, "TF 1").await;
        assert!(tf.visible, "{version}");
        let layout = tf.layout.expect("the layout");
        if version <= 52 {
            assert_eq!(
                (tf.polarity, tf.coherence_mask, tf.phase_reference),
                (Polarity::Normal, None, None),
                "{version}"
            );
            assert!(
                layout.panes().iter().all(|p| p.display.freq_hz.is_none()),
                "{version}"
            );
        } else {
            assert_eq!(
                (tf.polarity, tf.coherence_mask, tf.phase_reference),
                (
                    Polarity::Inverted,
                    Some(0.5),
                    Some(CurveRef::Live { meas: tf.id })
                ),
            );
            assert!(
                layout
                    .panes()
                    .iter()
                    .all(|p| p.display.freq_hz == Some(ZOOM))
            );
        }
    }
}

/// The measurements predicting after an EQ set, as (the measurement predicted, the set's
/// name).
async fn predictions(c: &Client) -> Vec<(ac2_proto::units::MeasId, String)> {
    let s = c.snapshot().await.unwrap().state;
    let mut v: Vec<_> = s
        .measurements
        .iter()
        .filter_map(|m| match &m.config.kind {
            MeasKind::Math { config } => match config.expr {
                MathExpr::Binary {
                    b: Operand::Eq { meas, set },
                    ..
                } => {
                    let owner = s.measurements.iter().find(|o| o.id == meas)?;
                    let set = owner.eq.iter().find(|e| e.id == set)?;
                    Some((meas, set.body.name.clone()))
                }
                _ => None,
            },
            _ => None,
        })
        .collect();
    v.sort();
    v
}

/// What salvage reports it did not bring back, by kind.
fn not_restored(report: &Value) -> Vec<(String, u64)> {
    report["not_restored"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| {
            (
                n["what"].as_str().unwrap().to_owned(),
                n["count"].as_u64().unwrap(),
            )
        })
        .collect()
}

/// A folder of this version with EQ sets (one marked as in the console, one bypassed, each
/// predicting the live curve), its next run past 1, and walks, plans and other rigs' inputs
/// (counted only: no client command makes them again) comes back with its EQ sets and
/// predictions, and the summary says what it did not bring back, with counts. Salvaged
/// again into the same daemon, nothing is made twice, and the traces imported again are
/// said.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn eq_sets_come_back_and_what_cannot_is_said_once() {
    let tmp = tempfile::tempdir().unwrap();
    let (dir, _) = eq_folder(tmp.path()).await;
    let r = rig(Some(vec![0, 1])).await;
    let path = dir.to_str().unwrap();
    let (code, text) = run(&r.ep, &["session", "salvage", path]).await;
    assert_eq!(code, 0, "{text}");
    let report = document(&text);
    assert!(
        notes(item(&report, "TF 1")) == "[]",
        "nothing of TF 1 left out: {report:#}"
    );
    let tf = meas(&r.c, "TF 1").await;
    let got: Vec<_> = tf
        .eq
        .iter()
        .map(|s| (s.body.name.as_str(), s.body.enabled, s.in_console.is_some()))
        .collect();
    assert_eq!(got, [("house", true, true), ("bypassed", false, false)]);
    let after = predictions(&r.c).await;
    assert_eq!(
        after,
        [(tf.id, "bypassed".to_owned()), (tf.id, "house".to_owned())],
        "{report:#}"
    );
    let imported = report["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["what"] == "trace" && i["restored"] == true)
        .filter(|i| !notes(i).contains("with its set"))
        .count() as u64;
    assert_eq!(
        not_restored(&report),
        [
            ("walks".to_owned(), 1),
            ("plans".to_owned(), 2),
            ("remote_inputs".to_owned(), 1),
            ("run_numbers".to_owned(), 1),
            ("provenance".to_owned(), imported),
        ],
        "{report:#}"
    );

    // Again: every measurement and every trace of one is already here; nothing is made
    // twice.
    let count = r.c.snapshot().await.unwrap().state.measurements.len();
    let (code, text) = run(&r.ep, &["session", "salvage", path]).await;
    assert_eq!(code, 0, "{text}");
    let again = document(&text);
    let st = r.c.snapshot().await.unwrap().state;
    assert_eq!(st.measurements.len(), count, "{again:#}");
    for i in again["items"].as_array().unwrap() {
        if i["what"] == "measurement" || i["name"] == "TF 1 S1" {
            assert_eq!(i["restored"], false, "{again:#}");
            assert!(notes(i).contains("already here"), "{again:#}");
        }
    }
    assert_eq!(
        st.traces
            .iter()
            .filter(|t| t.edit.name == "TF 1 S1")
            .count(),
        1
    );
    assert_eq!(predictions(&r.c).await, after);
    assert_eq!(again["traces_again"], 0, "{again:#}");
}

/// The 23 fixture taken into a rig, with EQ sets on TF 1 (one marked as in the console,
/// one bypassed, each predicting the live curve), saved, its next run past 1, and walks,
/// plans and other rigs' inputs written in. Returns the folder and TF 1's settings.
async fn eq_folder(tmp: &Path) -> (PathBuf, ac2_proto::model::MeasConfig) {
    use ac2_proto::model::{EqEdit, EqSet};
    let r = rig(Some(vec![0, 1])).await;
    salvage(&r, 23).await;
    let tf = meas(&r.c, "TF 1").await;
    let eq = |edit| Command::MeasEq { meas: tf.id, edit };
    let new = |name: &str| {
        eq(EqEdit::New {
            name: Some(name.into()),
            realisation: None,
            peak_q: None,
            sections: Vec::new(),
        })
    };
    r.c.call(new("house")).await.unwrap();
    r.c.call(new("bypassed")).await.unwrap();
    let sets = meas(&r.c, "TF 1").await.eq;
    let set = |name: &str| -> EqSet { sets.iter().find(|s| s.body.name == name).unwrap().clone() };
    let (house, bypassed) = (set("house"), set("bypassed"));
    let mut body = bypassed.body.clone();
    body.enabled = false;
    for edit in [
        EqEdit::Mark {
            set: house.id,
            clear: false,
        },
        EqEdit::Put {
            set: bypassed.id,
            base: bypassed.rev,
            body,
        },
    ] {
        r.c.call(eq(edit)).await.unwrap();
    }
    let predicted = predictions(&r.c).await.len();
    assert_eq!(predicted, 2, "each set predicts the live curve");
    r.c.call(Command::FileSave {
        session: SessionRef::Name { name: "eq".into() },
        overwrite: true,
    })
    .await
    .unwrap();
    let dir = tmp.join("eq");
    copy_dir(&r.dir.path().join("sessions/eq"), &dir);
    let file = dir.join("session.json");
    let mut doc: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    for m in doc["measurements"].as_array_mut().unwrap() {
        if m["config"]["name"] == "TF 1" {
            m["next_run"] = 3.into();
        }
    }
    doc["walks"] = serde_json::json!([{}]);
    doc["plans"] = serde_json::json!([{}, {}]);
    doc["remote_inputs"] = serde_json::json!([{}]);
    std::fs::write(&file, serde_json::to_vec_pretty(&doc).unwrap()).unwrap();
    (dir, meas(&r.c, "TF 1").await.config)
}

/// A measurement here with an old one's settings that a salvage did not make (the
/// operator's own, or one a first run made before it was cut short, its EQ sets not yet
/// made) is not taken for the old one: that is made again beside it, with its EQ sets and
/// its traces, which are counted as imported beside traces of their name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_measurement_here_a_salvage_did_not_make_is_not_taken_for_the_old_one() {
    use ac2_proto::model::EqEdit;
    let tmp = tempfile::tempdir().unwrap();
    let (dir, config) = eq_folder(tmp.path()).await;
    let path = dir.to_str().unwrap();
    for cut_short in [false, true] {
        let r = rig(Some(vec![0, 1])).await;
        if cut_short {
            let (code, text) = run(&r.ep, &["session", "salvage", path]).await;
            assert_eq!(code, 0, "{text}");
            // As if cut short before the sets: they and their predictions are not there.
            let st = r.c.snapshot().await.unwrap().state;
            for m in &st.measurements {
                if let MeasKind::Math { config } = &m.config.kind
                    && let MathExpr::Binary {
                        b: Operand::Eq { .. },
                        ..
                    } = config.expr
                {
                    r.c.call(Command::MeasDelete {
                        meas: m.id,
                        traces: ac2_proto::model::OwnedTraces::Delete,
                    })
                    .await
                    .unwrap();
                }
            }
            let tf = meas(&r.c, "TF 1").await;
            for s in &tf.eq {
                r.c.call(Command::MeasEq {
                    meas: tf.id,
                    edit: EqEdit::Delete { set: s.id },
                })
                .await
                .unwrap();
            }
        } else {
            r.c.call(Command::MeasCreate {
                config: config.clone(),
            })
            .await
            .unwrap();
        }
        let (code, text) = run(&r.ep, &["session", "salvage", path]).await;
        assert_eq!(code, 0, "{text}");
        let report = document(&text);
        let tf_item = item(&report, "TF 1");
        assert_eq!(tf_item["restored"], true, "{cut_short}: {report:#}");
        let note = notes(tf_item);
        assert!(
            note.contains("made beside measurement") && note.contains("EQ sets"),
            "{cut_short}: {report:#}"
        );
        let st = r.c.snapshot().await.unwrap().state;
        let tfs: Vec<&Measurement> = st
            .measurements
            .iter()
            .filter(|m| m.config.name == "TF 1")
            .collect();
        assert_eq!(tfs.len(), 2, "{cut_short}: {report:#}");
        let made = tfs
            .iter()
            .find(|m| m.id.0 == tf_item["id"].as_u64().unwrap() as u32)
            .unwrap();
        let sets: Vec<&str> = made.eq.iter().map(|s| s.body.name.as_str()).collect();
        assert_eq!(sets, ["house", "bypassed"], "{cut_short}");
        let traces_again = report["traces_again"].as_u64().unwrap();
        assert_eq!(traces_again > 0, cut_short, "{cut_short}: {report:#}");
    }
}
