//! `ac2 steps run`: the table's width, and the CLI's own parse of `meas new steps` played
//! on the real daemon over a linear simulated path.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use ac2_audio::fake::{FakeDrive, FakePath};
use ac2_audio::{FakeBackend, FakeConfig};
use ac2_client::{ClientConfig, Endpoints};
use ac2_proto::model::{DeviceSelector, MeasConfig, StreamConfig};
use clap::Parser;
use tokio::sync::mpsc;

use super::*;
use crate::args::{Cmd, MeasCmd};

type R<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// The narrow table of the widest rows the wire sample holds stays within 100 columns.
#[test]
fn the_narrow_table_fits_100_columns() {
    let d = ac2_proto::samples::level_steps_data();
    let t = table(TraceId(16), &d, Columns::Narrow);
    for l in t.lines() {
        assert!(
            l.chars().count() <= 100,
            "{} columns: {l}",
            l.chars().count()
        );
    }
    assert!(t.contains("(incomplete)"), "{t}");
    assert!(
        t.contains("bin lock does not apply: input of another rig"),
        "{t}"
    );
    assert!(t.contains("can't tell"), "{t}");
    assert!(t.contains("CLIPPED"), "{t}");
    assert!(t.contains("< \u{2212}92.0 dB"), "{t}");
}

#[test]
fn wide_adds_the_levels_read() {
    let d = ac2_proto::samples::level_steps_data();
    let narrow = table(TraceId(16), &d, Columns::Narrow);
    let wide = table(TraceId(16), &d, Columns::Wide);
    assert!(!narrow.contains("ref dBFS"));
    assert!(
        wide.contains("ref dBFS") && wide.contains("out dBFS"),
        "{wide}"
    );
}

/// Steps the device a batch at a time whenever the daemon has read the last, so the steps'
/// seconds of device time take a fraction of that in wall time and no audio is lost.
fn drive(backend: &FakeBackend, stop: &AtomicBool) {
    let mut current = None;
    while !stop.load(Ordering::Relaxed) {
        if let Some(d) = backend.take_driver() {
            current = Some(d);
        }
        match current.as_mut() {
            Some(d) if d.capture_queued() == 0 => d.run_blocks(16),
            _ => std::thread::sleep(Duration::from_millis(1)),
        }
    }
}

/// `ac2 meas new steps …` parsed as the CLI parses it.
fn meas_new(args: &[&str]) -> R<MeasConfig> {
    let cli = Cli::try_parse_from(
        ["ac2", "meas", "new", "steps", "--name", "Amp"]
            .iter()
            .chain(args),
    )?;
    let Cmd::Meas {
        cmd: MeasCmd::New(n),
    } = &cli.cmd
    else {
        return Err("not meas new".into());
    };
    Ok(super::super::meas_config::meas_config(n, None)?)
}

#[test]
fn meas_new_steps_takes_lists_and_refuses_no_levels() -> R {
    let base = [
        "--ref",
        "1",
        "--meas",
        "2,3",
        "--out",
        "1",
        "--freq",
        "100hz,1khz",
    ];
    assert!(meas_new(&base).is_err(), "no default level");
    let one: Vec<&str> = base
        .iter()
        .copied()
        .chain(["--levels", "-20dbfs"])
        .collect();
    assert!(meas_new(&one).is_err(), "one level is no steps");
    let args: Vec<&str> = base
        .iter()
        .copied()
        .chain(["--levels", "-40dbfs,-30dbfs,-20dbfs"])
        .collect();
    let MeasKind::LevelSteps { config } = meas_new(&args)?.kind else {
        return Err("not a level-steps measurement".into());
    };
    assert_eq!(
        (
            config.reference_input,
            &config.measurement_inputs,
            &config.outputs
        ),
        (0, &vec![1, 2], &vec![0])
    );
    assert_eq!(config.frequencies.len(), 2);
    assert_eq!(config.levels.len(), 3);
    assert_eq!(config.dwell.0, LevelStepsConfig::DEFAULT_DWELL);
    Ok(())
}

/// The CLI's own parse of `meas new steps` makes the measurement, and `steps run` plays it
/// on the real daemon (out 1 to in 1 as played, to in 2 at half: −6.02 dB) and prints its
/// table.
#[tokio::test(flavor = "multi_thread")]
async fn meas_new_then_run_prints_the_table() -> R {
    let backend = FakeBackend::new(FakeConfig {
        drive: FakeDrive::Manual,
        paths: vec![
            FakePath::loopback(0, 0, 32),
            FakePath::acoustic(0, 1, 32 + 240, vec![0.5], 1e-6),
        ],
        ..FakeConfig::default()
    })?;
    let stop = Arc::new(AtomicBool::new(false));
    let driver = std::thread::spawn({
        let (b, stop) = (backend.clone(), stop.clone());
        move || drive(&b, &stop)
    });
    let listen = ac2d::Listen::apart();
    let mut config = ac2d::DaemonConfig::new(Arc::new(backend), listen);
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
    let c = Client::connect(ClientConfig::new(ep, "steps-test")).await?;
    c.wait_synced(Duration::from_secs(5)).await?;
    c.call(Command::StreamOpen {
        config: StreamConfig {
            backend: None,
            input_device: DeviceSelector::Default,
            output_device: DeviceSelector::Default,
            input_channels: vec![0, 1],
            spare_inputs: 0,
            output_channels: 2,
            sample_rate_hz: None,
            buffer_frames: None,
            loopback: None,
            remote_inputs: Vec::new(),
            link_offset: None,
            stimulus_outputs: Vec::new(),
        },
    })
    .await?;
    let config = meas_new(&[
        "--ref",
        "1",
        "--meas",
        "2",
        "--out",
        "1",
        "--freq",
        "1khz",
        "--levels",
        "-30dbfs,-20dbfs",
        "--dwell",
        "0.5s",
    ])?;
    let m = expect_body!(
        "meas.create",
        c.call(Command::MeasCreate { config }).await?,
        ReplyBody::Measurement(m) => m
    )?;
    let MeasKind::LevelSteps { config: cfg } = &m.config.kind else {
        return Err("not a level-steps measurement".into());
    };
    let lease = c.acquire_lease(OnDrop::StopAndRelease).await?;
    let (tx, rx) = mpsc::unbounded_channel();
    let mut buf = Vec::new();
    let mut out = Out::new(false, &mut buf);
    let drive_keys = async {
        let end = Instant::now() + Duration::from_secs(10);
        while !c
            .watch()
            .borrow()
            .state
            .as_ref()
            .is_some_and(|s| s.generator.armed_or_firing())
        {
            if Instant::now() > end {
                return Err::<(), Box<dyn std::error::Error>>("never armed".into());
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        tx.send(Input::Key(Key::Enter))?;
        Ok(())
    };
    let run = foreground(
        &c,
        lease,
        &m,
        cfg,
        None,
        Columns::Narrow,
        &mut out,
        Fire::Keys(None, rx),
    );
    let (keys, ran) = tokio::time::timeout(Duration::from_secs(120), async {
        tokio::join!(drive_keys, run)
    })
    .await?;
    keys?;
    ran?;
    stop.store(true, Ordering::Relaxed);
    drop(h);
    let _ = driver.join();
    let text = String::from_utf8(buf)?;
    assert!(
        text.contains("ARMED  Amp · sine 1.00 kHz · 2 levels −30.0 dBFS … −20.0 dBFS · out 1"),
        "{text}"
    );
    assert!(text.contains("2 of 2 steps at "), "{text}");
    assert!(
        text.contains("in Input 2 · gain −6.0 dB at every level"),
        "{text}"
    );
    let rows: Vec<&str> = text.lines().filter(|l| l.contains("  −6.0 dB")).collect();
    assert_eq!(rows.len(), 2, "{text}");
    for l in text.lines() {
        assert!(l.chars().count() <= 100, "{l}");
    }
    Ok(())
}

/// An input that carried no sine reads no level and no gain, not −400 dBFS.
#[test]
fn an_input_with_no_fundamental_reads_no_value() {
    let mut d = ac2_proto::samples::level_steps_data();
    for r in &mut d.inputs[1].rows {
        r.measured = ac2_proto::units::Dbfs(ac2_proto::frame::HARMONIC_DB_MIN);
        r.gain = ac2_proto::units::Db(ac2_proto::frame::HARMONIC_DB_MIN - r.reference.0);
        r.thd = ac2_proto::model::StepLevel::CantTell;
        r.thd_n = ac2_proto::model::StepLevel::CantTell;
        r.clipped = false;
    }
    let t = table(TraceId(16), &d, Columns::Narrow);
    let block: Vec<&str> = t
        .lines()
        .skip_while(|l| !l.starts_with("pupu in 6"))
        .take(6)
        .collect();
    assert_eq!(
        block,
        [
            "pupu in 6 · gain —",
            "  bin lock does not apply: input of another rig",
            "   dBFS  out dBFS      gain         THD       THD+N",
            "  −40.0         —         —  can't tell  can't tell  not read: no sine on this input",
            "  −20.0         —         —  can't tell  can't tell  not read: no sine on this input",
            "   −3.0         —         —  can't tell  can't tell  not read: no sine on this input",
        ],
        "{t}"
    );
}

/// A run that ended early says of what it kept that the clocks did not hold through it;
/// one whose clocks held says only that it ended.
#[test]
fn a_run_cut_short_says_its_clocks_did_not_hold() {
    let state = ac2_proto::samples::state();
    let rig = state.remote.rigs[0].rig;
    for lost in [None, Some(rig)] {
        let mut r = state.level_steps.clone().expect("a run");
        r.status = LevelStepsStatus::Failed {
            reason: LevelStepsFailure::Stopped,
            msg: "stopped".into(),
            trace: Some(TraceId(16)),
        };
        r.clocks_lost = lost.into_iter().collect();
        let mut b = Vec::new();
        say_ended(&mut Out::new(false, &mut b), false, &r, Some(&state));
        let said = String::from_utf8(b).expect("utf-8");
        assert!(said.starts_with("ENDED: stopped"), "{said}");
        assert_eq!(
            said.contains("did not hold through it"),
            lost.is_some(),
            "{said}"
        );
    }
}
