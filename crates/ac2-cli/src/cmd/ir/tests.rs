//! `ir capture` settings and the summary, on the simulated rig.

use super::*;
use crate::args::LfHarmonicsArg;
use crate::output::Out;
use ac2_scene::unit_text::{Channels, Freq, InputChannel, InputChannels, LevelDbfs, Time};
use tokio::sync::mpsc;

fn args() -> IrCaptureArgs {
    IrCaptureArgs {
        reference: Some(InputChannel::Local(1)),
        mic: Some(InputChannels(vec![InputChannel::Local(0)])),
        crosstalk: None,
        now: false,
        meas: None,
        outputs: Channels(vec![0, 1]),
        level: vec![LevelDbfs(Dbfs(-50.0))],
        from: Freq(Hz(20.0)),
        to: Freq(Hz(20_000.0)),
        duration: Time(Seconds(3.0)),
        repeats: 1,
        gate: None,
        tail: None,
        lf_harmonics: LfHarmonicsArg::Standard,
        resolution: crate::args::ResolutionArg::Grid(Resolution::FortyEighth),
        name: None,
    }
}

#[test]
fn the_request_carries_the_typed_values() {
    let r = request(&args(), (1, vec![0], vec![])).expect("request");
    assert_eq!(
        (r.reference_input, r.measurement_inputs.clone()),
        (1, vec![0])
    );
    assert_eq!(r.levels, vec![Dbfs(-50.0)]);
    assert_eq!(r.outputs, vec![0, 1]);
    assert_eq!(
        r.sweep,
        EssSpec::with_fades(Hz(20.0), Hz(20_000.0), Seconds(3.0))
    );
    assert_eq!(
        describe(&r, &StreamInputNames::new(&[], None)),
        "sweep 20.0 Hz – 20.0 kHz, 3.0 s × 1 at −50.0 dBFS on out 1,2 · in 1 re in 2 · resolution 1/48 oct"
    );
    let mut a = args();
    a.lf_harmonics = LfHarmonicsArg::Fine;
    let r = request(&a, (1, vec![0], vec![])).expect("request");
    assert_eq!(r.lf_harmonics, LfHarmonics::Fine);
    assert_eq!(
        describe(&r, &StreamInputNames::new(&[], None)),
        "sweep 20.0 Hz – 20.0 kHz, 3.0 s × 1 at −50.0 dBFS on out 1,2 · in 1 re in 2 · \
         resolution 1/48 oct · LF harmonics fine"
    );
    let mut a = args();
    a.from = Freq(Hz(30_000.0));
    assert!(request(&a, (1, vec![0], vec![])).is_err());
    assert!(request(&args(), (1, vec![1], vec![])).is_err());
    let r = request(&args(), (1, vec![0, 2], vec![])).expect("two mics");
    assert_eq!(r.measurement_inputs, vec![0, 2]);
    assert!(describe(&r, &StreamInputNames::new(&[], None)).contains("in 1,3 re in 2"));
    assert!(request(&args(), (1, vec![0, 1], vec![])).is_err());
    assert!(request(&args(), (1, vec![], vec![])).is_err());
    // A sweep has no bins of its own to offer.
    let mut a = args();
    a.resolution = crate::args::ResolutionArg::Bins;
    let e = request(&a, (1, vec![0], vec![])).expect_err("bins");
    assert!(
        matches!(&e, CliError::Usage(m) if m.contains("bins is a tf's")),
        "{e}"
    );
}

#[test]
fn ir_capture_takes_lf_harmonics_by_name() {
    use clap::Parser;
    let parse = |extra: &[&str]| {
        let base = [
            "ac2", "ir", "capture", "--ref", "2", "--mic", "1", "--out", "1,2",
        ];
        let argv: Vec<&str> = base
            .iter()
            .chain(&["--level", "-50dbfs"])
            .chain(extra)
            .copied()
            .collect();
        let cli = Cli::try_parse_from(argv).expect("parse");
        let crate::args::Cmd::Ir {
            cmd: IrCmd::Capture(a),
        } = cli.cmd
        else {
            panic!("not ir capture");
        };
        a.lf_harmonics
    };
    assert_eq!(parse(&[]), LfHarmonicsArg::Standard);
    assert_eq!(parse(&["--lf-harmonics", "fine"]), LfHarmonicsArg::Fine);
}

type R<T = ()> = Result<T, Box<dyn std::error::Error>>;

async fn ac2(ep: &ac2_client::Endpoints, args: &[&str]) -> R<(u8, String)> {
    use clap::Parser;
    let argv: Vec<&str> = [
        "ac2",
        "--ctrl-endpoint",
        &ep.ctrl,
        "--data-endpoint",
        &ep.data,
    ]
    .into_iter()
    .chain(args.iter().copied())
    .collect();
    let cli = Cli::try_parse_from(argv)?;
    let (mut so, mut se) = (Vec::new(), Vec::new());
    let code = {
        let mut out = Out::new(cli.json, &mut so);
        crate::run_reporting(&cli, &mut out, &mut se).await
    };
    Ok((code, String::from_utf8(so)? + &String::from_utf8_lossy(&se)))
}

/// From an empty daemon on the simulated rig: open the stream with the CLI, capture a
/// sweep (Enter plays it), read the summary, export every curve.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn slow_ir_capture_on_the_simulated_rig() -> R {
    use ac2_client::{ClientConfig, Endpoints};
    use ac2d::{BackendChoice, DaemonConfig, Listen};
    let backend = ac2d::backend(BackendChoice::Fake)?;
    let listen = Listen::apart();
    let mut config = DaemonConfig::new(backend, listen);
    // The host's clock never decides a test: a synchronised clock, an RTC agreeing.
    config.system_clock = ac2d::SystemClockSource::Stated(ac2_proto::model::SystemClock::Synced {
        maxerror_us: 1000,
    });
    config.rtc = ac2d::RtcSource::Following(ac2d::FollowingRtc::new(0, 0));
    let h = ac2d::Daemon::start(config)?;
    let ep = Endpoints {
        ctrl: h.ctrl_endpoint().to_owned(),
        data: h.data_endpoint().to_owned(),
    };
    let (code, text) = ac2(
        &ep,
        &[
            "stream",
            "open",
            "--backend",
            "fake",
            "--in",
            "1-3",
            "--loopback-out",
            "1",
            "--loopback-in",
            "1",
        ],
    )
    .await?;
    assert_eq!(code, 0, "{text}");

    let mut cfg = ClientConfig::new(ep.clone(), "ir-capture-test");
    cfg.mirror = true;
    let c = Client::connect(cfg).await?;
    c.wait_synced(std::time::Duration::from_secs(5)).await?;
    // The rig: out 1 → in 1 loopback, out 1 → in 2 through the distorting "speaker".
    let mut a = args();
    a.reference = Some(InputChannel::Local(0));
    a.mic = Some(InputChannels(vec![InputChannel::Local(1)]));
    a.outputs = Channels(vec![0]);
    a.level = vec![LevelDbfs(Dbfs(-20.0))];
    a.from = Freq(Hz(100.0));
    a.to = Freq(Hz(5000.0));
    a.duration = Time(Seconds(1.0));
    a.name = Some("rig sweep".into());
    let req = request(&a, (0, vec![1], vec![]))?;
    let st = c.snapshot().await?.state;
    let meas = sweep_meas_for(&c, &st, &req).await?;
    assert_eq!(meas.config.name, "Sweep 1");
    let lease = c.acquire_lease(OnDrop::StopAndRelease).await?;
    let (tx, rx) = mpsc::unbounded_channel();
    let mut buf = Vec::new();
    let mut out = Out::new(true, &mut buf);
    tx.send(Input::Key(Key::Enter))?;
    foreground(
        &c,
        lease,
        &meas,
        a.name.clone(),
        &mut out,
        Fire::Keys(None, rx),
    )
    .await?;
    let lines: Vec<serde_json::Value> = String::from_utf8(buf)?
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    let events: Vec<&str> = lines.iter().filter_map(|v| v["event"].as_str()).collect();
    assert_eq!(events.first(), Some(&"armed"));
    assert!(events.contains(&"playing") && events.contains(&"analysing"));
    let done = lines.last().ok_or("no output")?;
    assert_eq!(done["event"], "done", "{lines:?}");
    assert_eq!(done["name"], "rig sweep");
    // The fake rig's driver: H2 −40 dB, H3 −50 dB at −20 dBFS.
    let max = |k: u64| {
        done["max"]
            .as_array()
            .and_then(|m| m.iter().find(|x| x["order"] == k))
            .and_then(|x| x["db"].as_f64())
            .unwrap_or(f64::NAN)
    };
    assert!((max(2) + 40.0).abs() < 1.0, "H2 {}", max(2));
    // H3 sits near the rig's noise (about −76 dBFS against −80 dBFS of noise), so its
    // per-frequency estimate scatters and the maximum over the sweep is biased up (−49.0
    // on Linux, −48.9 on macOS); the level itself is checked as the median below.
    assert!((max(3) + 50.0).abs() < 2.0, "H3 {}", max(3));
    let thd_1k = &done["thd"][1];
    assert_eq!(thd_1k["hz"], 1000.0);
    assert!((thd_1k["db"].as_f64().unwrap_or(f64::NAN) + 39.6).abs() < 1.0);
    // The human summary of the same trace.
    let id: u32 = done["trace"].as_u64().ok_or("trace id")?.try_into()?;
    let data = c
        .call(Command::TraceGet {
            trace: TraceId(id),
            peaks: Vec::new(),
        })
        .await?;
    let ReplyBody::TraceData(data) = data else {
        return Err("trace data".into());
    };
    let freqs = c.grid(data.meta.grid_id).await?.centres();
    // The rig's H3 is c3·A²/4 re the fundamental (A = 0.1 at −20 dBFS, the fundamental
    // itself gaining 3/4·c3·A²): −50.08 dB at every frequency. Its median over the band
    // where H3 lies inside the sweep (3·f ≤ 5 kHz) reads it without the noise's bias.
    let sweep = data.sweep.as_ref().ok_or("sweep data")?;
    let h3 = &sweep
        .harmonics
        .iter()
        .find(|h| h.order == 3)
        .ok_or("H3 curve")?
        .curve
        .level_db;
    let mut band: Vec<f64> = freqs
        .iter()
        .zip(h3)
        .filter(|(f, l)| (200.0..=1500.0).contains(*f) && l.is_finite())
        .map(|(_, l)| f64::from(*l))
        .collect();
    band.sort_by(f64::total_cmp);
    assert!(band.len() > 20, "{} H3 columns", band.len());
    let median = band[band.len() / 2];
    assert!((median + 50.08).abs() < 0.5, "H3 median {median}");
    let mut human = Vec::new();
    print_summary(&mut Out::new(false, &mut human), &data);
    let human = String::from_utf8(human)?;
    eprintln!("{human}");
    assert!(human.starts_with("DONE   trace "), "{human}");
    assert!(human.contains("THD at  1.00 kHz"), "{human}");
    assert!(human.contains("THD at  10.0 kHz             —"), "{human}");
    assert!(human.contains("max H2 "), "{human}");
    // The loopback's own orders, each a line of its own (a clean digital loopback: within
    // the noise or far below the driver's).
    assert_eq!(
        done["reference_max"].as_array().map(Vec::len),
        Some(4),
        "{done}"
    );
    assert!(human.contains("max reference H2"), "{human}");
    // A line input's run (a device under test, not a room) names the room table's
    // command in place of printing it.
    let mut line = data.clone();
    if let ac2_proto::model::TraceSource::Sweep { input_kind, .. } = &mut line.meta.source {
        *input_kind = ac2_proto::model::SweepInputKind::Line;
    }
    let mut lh = Vec::new();
    print_summary(&mut Out::new(false, &mut lh), &line);
    let lh = String::from_utf8(lh)?;
    assert!(
        lh.contains(&format!("  room parameters: ac2 ir metrics {id}\n")),
        "{lh}"
    );
    assert!(!lh.contains("T30 (s)") && human.contains("T30 (s)"), "{lh}");
    // Released and disarmed.
    let st = c.snapshot().await?.state;
    assert!(st.generator.leases.is_empty() && st.generator.generators.is_empty());

    let dir = tempfile::tempdir()?;
    let path = dir.path().join("sweep.csv").to_string_lossy().into_owned();
    let trace = done["trace"].to_string();
    let (code, text) = ac2(&ep, &["trace", "export", &trace, "--csv", &path]).await?;
    assert_eq!(code, 0, "{text}");
    let csv = std::fs::read_to_string(&path)?;
    assert!(csv.contains("# kind: sweep"));
    assert!(csv.contains(",h2_db,h2_floor_db,h3_db,h3_floor_db,h4_db,h4_floor_db,h5_db,h5_floor_db,thd_db,thd_floor_db,ref_h2_db,ref_h2_floor_db,"));
    assert!(csv.contains("\n# room_metrics: {"));

    // The rig's hall (in 3, T60 0.8 s): a sweep with 2 s of silence after it, then its
    // room parameters by name, as a table and as JSON.
    let mut a = args();
    a.reference = Some(InputChannel::Local(0));
    a.mic = Some(InputChannels(vec![InputChannel::Local(2)]));
    a.outputs = Channels(vec![0]);
    a.level = vec![LevelDbfs(Dbfs(-20.0))];
    a.from = Freq(Hz(100.0));
    a.to = Freq(Hz(10_000.0));
    a.duration = Time(Seconds(1.0));
    a.tail = Some(Time(Seconds(2.0)));
    a.name = Some("hall".into());
    let req = request(&a, (0, vec![2], vec![]))?;
    assert_eq!(req.tail, Some(Seconds(2.0)));
    let st = c.snapshot().await?.state;
    let hall = sweep_meas_for(&c, &st, &req).await?;
    assert_eq!(hall.config.name, "Sweep 2");
    let lease = c.acquire_lease(OnDrop::StopAndRelease).await?;
    let (tx, rx) = mpsc::unbounded_channel();
    let mut buf = Vec::new();
    let mut out = Out::new(true, &mut buf);
    tx.send(Input::Key(Key::Enter))?;
    foreground(
        &c,
        lease,
        &hall,
        a.name.clone(),
        &mut out,
        Fire::Keys(None, rx),
    )
    .await?;
    let (code, text) = ac2(&ep, &["ir", "metrics", "hall"]).await?;
    assert_eq!(code, 0, "{text}");
    eprintln!("{text}");
    assert!(
        text.starts_with("Room (ISO 3382-1) · octave bands · decay to "),
        "{text}"
    );
    assert!(text.contains("\nT30 (s)"), "{text}");
    let (code, text) = ac2(&ep, &["--json", "ir", "metrics", "hall"]).await?;
    assert_eq!(code, 0, "{text}");
    let j: serde_json::Value = serde_json::from_str(&text)?;
    let t30_1k = j["room"]["octave"]
        .as_array()
        .and_then(|b| b.iter().find(|b| b["centre"] == 1000.0))
        .map(|b| b["t30"].clone())
        .ok_or("no 1 kHz band")?;
    assert_eq!(t30_1k["type"], "value", "{t30_1k}");
    let t30 = t30_1k["value"].as_f64().unwrap_or(f64::NAN);
    assert!((t30 / 0.8 - 1.0).abs() < 0.1, "T30 at 1 kHz {t30}");
    let (code, text) = ac2(&ep, &["ir", "metrics", "rig sweep", "--third"]).await?;
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("⅓-octave bands"), "{text}");
    drop(c);
    h.shutdown();
    Ok(())
}

/// A sweep trace whose only distortion reading is crosstalk from "pupu in 6": below its
/// noise floor from 20 Hz to 310 Hz, −86.2 dB at 1 kHz, highest −71.4 dB at 18.2 kHz.
fn crosstalk_trace() -> (TraceData, Vec<f64>) {
    use ac2_proto::model::{CrosstalkCurve, DistortionCurve};
    let freqs = vec![20.0, 100.0, 310.0, 1000.0, 18_200.0, 20_000.0];
    let mut data = ac2_proto::samples::replies()
        .into_iter()
        .find_map(|r| match r {
            Ok(ReplyBody::TraceData(t)) if t.sweep.is_some() => Some(*t),
            _ => None,
        })
        .expect("a sweep trace sample");
    let s = data.sweep.as_mut().expect("sweep");
    let n = freqs.len();
    s.harmonics.clear();
    s.reference_harmonics = None;
    s.room = None;
    s.info.floor_margin = ac2_proto::units::Db(6.0);
    s.thd = DistortionCurve {
        level_db: vec![f32::NAN; n],
        floor_db: vec![f32::NAN; n],
    };
    s.crosstalk = vec![
        CrosstalkCurve {
            input: 32_773,
            name: "pupu in 6".into(),
            mic: None,
            mic_curve: None,
            curve: DistortionCurve {
                level_db: vec![-105.0, -104.0, -103.0, -86.2, -71.4, -75.0],
                floor_db: vec![-101.3, -101.3, -101.3, -110.0, -110.0, -110.0],
            },
        },
        CrosstalkCurve {
            input: 2,
            name: "Input 3".into(),
            mic: None,
            mic_curve: None,
            curve: DistortionCurve {
                level_db: vec![-120.0; n],
                floor_db: vec![-118.0; n],
            },
        },
    ];
    data.mag_db = vec![-6.0; n];
    data.phase_deg = None;
    ac2_traces::readings::read(&mut data, &freqs);
    (data, freqs)
}

#[test]
fn the_summary_reads_each_crosstalk_input() -> R {
    let (data, _) = crosstalk_trace();
    let mut human = Vec::new();
    print_summary(&mut Out::new(false, &mut human), &data);
    let human = String::from_utf8(human)?;
    let lines: Vec<&str> = human.lines().filter(|l| l.contains("crosstalk")).collect();
    assert_eq!(
        lines,
        [
            "  crosstalk pupu in 6   at 1.00 kHz  \u{2212}86.2 dB · highest \u{2212}71.4 dB at 18.2 kHz",
            "  crosstalk pupu in 6   less than 6 dB above the noise floor at 3 of 6 points (20.0 Hz – 310 Hz)",
            "  crosstalk Input 3     at 1.00 kHz  < \u{2212}112.0 dB · less than 6 dB above the noise floor everywhere",
            "  crosstalk Input 3     less than 6 dB above the noise floor at 6 of 6 points (20.0 Hz – 20.0 kHz)",
        ],
        "{human}"
    );
    let mut j = Vec::new();
    print_summary(&mut Out::new(true, &mut j), &data);
    let done: serde_json::Value = serde_json::from_slice(&j)?;
    let db = |v: f32| -> f64 { v.into() };
    assert_eq!(
        done["crosstalk"],
        json!([
            {
                "input": 32_773,
                "name": "pupu in 6",
                "at": [{
                    "hz": 1000.0,
                    "db": db(-86.2),
                    "percent": ac2_scene::distortion::percent(db(-86.2)),
                }],
                "max": { "hz": 18_200.0, "db": db(-71.4) },
                "below_floor": { "points": 3, "of": 6, "lo_hz": 20.0, "hi_hz": 310.0 },
            },
            {
                "input": 2,
                "name": "Input 3",
                "at": [{ "hz": 1000.0, "below_floor": true, "bound_db": db(-118.0) + 6.0 }],
                "max": null,
                "below_floor": { "points": 6, "of": 6, "lo_hz": 20.0, "hi_hz": 20_000.0 },
            },
        ])
    );
    Ok(())
}

/// An undriven input of digital silence reads level and floor at the ETC's floor: no value
/// and no bound, not −200 dB.
#[test]
fn a_silent_crosstalk_input_reads_no_value() -> R {
    let (mut data, freqs) = crosstalk_trace();
    let n = freqs.len();
    let floor = ac2_core::ir_view::FLOOR_DB as f32;
    let s = data.sweep.as_mut().expect("sweep");
    s.crosstalk[1].curve = ac2_proto::model::DistortionCurve {
        level_db: vec![floor; n],
        floor_db: vec![floor; n],
    };
    ac2_traces::readings::read(&mut data, &freqs);
    let mut human = Vec::new();
    print_summary(&mut Out::new(false, &mut human), &data);
    let human = String::from_utf8(human)?;
    let lines: Vec<&str> = human.lines().filter(|l| l.contains("Input 3")).collect();
    assert_eq!(
        lines,
        [
            "  crosstalk Input 3     at 1.00 kHz  — · less than 6 dB above the noise floor everywhere",
            "  crosstalk Input 3     less than 6 dB above the noise floor at 6 of 6 points (20.0 Hz – 20.0 kHz)",
        ],
        "{human}"
    );
    let mut j = Vec::new();
    print_summary(&mut Out::new(true, &mut j), &data);
    let done: serde_json::Value = serde_json::from_slice(&j)?;
    assert_eq!(
        done["crosstalk"][1]["at"],
        json!([{ "hz": 1000.0, "below_floor": true, "bound_db": null }])
    );
    Ok(())
}

/// A digital loopback's reference has no noise: its orders' residue is under what a 24-bit
/// sample resolves, and reads as that bound, not as a level.
#[test]
fn a_digital_loopbacks_residue_reads_as_a_bound() -> R {
    let (mut data, freqs) = crosstalk_trace();
    let n = freqs.len();
    let s = data.sweep.as_mut().expect("sweep");
    s.reference_harmonics = Some(vec![ac2_proto::model::HarmonicCurve {
        order: 3,
        curve: ac2_proto::model::DistortionCurve {
            level_db: vec![-179.8; n],
            floor_db: vec![f32::NEG_INFINITY; n],
        },
    }]);
    s.thd = ac2_proto::model::DistortionCurve {
        level_db: vec![-179.8; n],
        floor_db: vec![f32::NEG_INFINITY; n],
    };
    ac2_traces::readings::read(&mut data, &freqs);
    let mut human = Vec::new();
    print_summary(&mut Out::new(false, &mut human), &data);
    let human = String::from_utf8(human)?;
    assert!(
        human.contains("  max reference H3 < \u{2212}144.4 dB everywhere\n"),
        "{human}"
    );
    assert!(
        human.contains("  THD at  1.00 kHz   < \u{2212}144.4 dB"),
        "{human}"
    );
    assert!(!human.contains("179.8"), "{human}");
    let mut j = Vec::new();
    print_summary(&mut Out::new(true, &mut j), &data);
    let done: serde_json::Value = serde_json::from_slice(&j)?;
    assert_eq!(
        done["reference_max"],
        json!([{ "order": 3, "hz": null, "db": null, "below_floor": true, "bound_db": -144.4 }])
    );
    assert_eq!(
        done["thd"][1],
        json!({ "hz": 1000.0, "below_floor": true, "bound_db": -144.4 })
    );
    Ok(())
}

/// A run that ended early says of what it kept that the clocks did not hold through it;
/// one whose clocks held says only that it ended.
#[test]
fn a_run_cut_short_says_its_clocks_did_not_hold() {
    let state = ac2_proto::samples::state();
    let rig = state.remote.rigs[0].rig;
    for lost in [None, Some(rig)] {
        let mut r = state.sweep.clone().expect("a run");
        r.status = SweepStatus::Failed {
            reason: ac2_proto::model::SweepFailure::Dropout,
            msg: "audio was lost".into(),
            traces: vec![ac2_proto::units::TraceId(9)],
            missing: Vec::new(),
        };
        r.clocks_lost = lost.into_iter().collect();
        let mut b = Vec::new();
        say_incomplete(&mut Out::new(false, &mut b), false, &r, Some(&state));
        let said = String::from_utf8(b).expect("utf-8");
        assert!(said.starts_with("INCOMPLETE: audio was lost"), "{said}");
        assert_eq!(
            said.contains("did not hold through it"),
            lost.is_some(),
            "{said}"
        );
    }
}
