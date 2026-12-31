//! `selftest duplex`: the in-process duplex check ([`crate::selftest`]) and its report.

use std::fmt::Write as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use ac2_audio::{
    Backend, ClockRelation, DeviceCaps, DeviceSelector, Direction, FakeBackend, FakeConfig,
    IndexExactness, StaticLatency,
};

use ac2_scene::format;

use super::devsel;
use crate::args::{BackendArg, Cli, SelftestCapture, SelftestCmd, SelftestDuplex};
use crate::output::Out;
use crate::selftest::{self, DuplexReport, DuplexSpec, Emit, SetupError, Spread};
use crate::watch::quit_signal;
use crate::{BUILD_ID, CliError};

pub(crate) async fn run(cli: &Cli, cmd: &SelftestCmd, out: &mut Out<'_>) -> Result<(), CliError> {
    match cmd {
        SelftestCmd::Duplex(a) => duplex(a, out).await,
        SelftestCmd::Stamps(a) => super::selftest_stamps::stamps(a, out).await,
        SelftestCmd::Net(a) => super::selftest_net::net(a, out).await,
        SelftestCmd::Frames(a) => super::selftest_frames::frames(cli, a, out).await,
    }
}

/// The simulated device `--backend fake` tests: output 1 returns on input 1 through a
/// 32-sample cable, in real time.
fn fake() -> Result<FakeBackend, CliError> {
    use ac2_audio::fake::{FakeDrive, FakePath, Pace};
    FakeBackend::new(FakeConfig {
        drive: FakeDrive::Thread(Pace::Realtime),
        inputs: 2,
        outputs: 2,
        paths: vec![FakePath::loopback(0, 0, 32)],
        ..FakeConfig::default()
    })
    .map_err(|e| CliError::Usage(e.to_string()))
}

/// `b`; on JACK a client named `client` (JACK makes it unique when one of that name runs).
pub(super) fn backend(b: BackendArg, client: &str) -> Result<Arc<dyn Backend>, CliError> {
    #[cfg(not(target_os = "linux"))]
    let _ = client;
    match b {
        BackendArg::Fake => Ok(Arc::new(fake()?)),
        #[cfg(target_os = "linux")]
        BackendArg::Jack => Ok(Arc::new(ac2_audio::JackBackend::new(
            ac2_audio::JackConfig {
                client_name: client.into(),
                ..ac2_audio::JackConfig::default()
            },
        ))),
        #[cfg(target_os = "macos")]
        BackendArg::CoreAudio => Ok(Arc::new(ac2_audio::CoreAudioBackend::new())),
        #[cfg(target_os = "linux")]
        BackendArg::CoreAudio => Err(CliError::Usage(
            "Core Audio is macOS only: use --backend jack".into(),
        )),
        #[cfg(windows)]
        BackendArg::CoreAudio => Err(CliError::Usage(
            "Core Audio is macOS only: use --backend asio".into(),
        )),
        #[cfg(target_os = "macos")]
        BackendArg::Jack => Err(CliError::Usage(
            "JACK is supported on Linux only: use --backend coreaudio (Core Audio)".into(),
        )),
        #[cfg(windows)]
        BackendArg::Jack => Err(CliError::Usage(
            "JACK is supported on Linux only: use --backend asio".into(),
        )),
        #[cfg(windows)]
        BackendArg::Asio => Ok(Arc::new(ac2_audio::AsioBackend::new())),
        #[cfg(target_os = "linux")]
        BackendArg::Asio => Err(CliError::Usage(
            "ASIO is supported on Windows only: use --backend jack".into(),
        )),
        #[cfg(target_os = "macos")]
        BackendArg::Asio => Err(CliError::Usage(
            "ASIO is supported on Windows only: use --backend coreaudio (Core Audio)".into(),
        )),
    }
}

/// The capture side chosen from what the backend lists.
pub(super) struct CaptureChoice<'a> {
    pub(super) device: Option<&'a DeviceCaps>,
    pub(super) selector: DeviceSelector,
    pub(super) input_map: Vec<u16>,
    pub(super) rate: Option<u32>,
    pub(super) buffer: Option<u32>,
}

fn selector(name: &Option<String>, dev: Option<&DeviceCaps>) -> DeviceSelector {
    match (name, dev) {
        (Some(_), Some(d)) => DeviceSelector::Id(d.id.clone()),
        _ => DeviceSelector::Default,
    }
}

/// Capture device, inputs, rate and buffer from the arguments and the device listing.
pub(super) fn capture<'a>(
    a: &SelftestCapture,
    devices: &'a [DeviceCaps],
) -> Result<CaptureChoice<'a>, CliError> {
    let listed: Vec<&DeviceCaps> = devices.iter().collect();
    let input = match &a.device {
        Some(n) => Some(devsel::named(&listed, n, Direction::Input)?),
        None => devsel::default_for(&listed, Direction::Input)
            .or_else(|| devices.iter().find(|d| d.input.is_some())),
    };
    let input_map = match (&a.inputs, input.and_then(|d| d.input.as_ref())) {
        (Some(c), _) => c.0.clone(),
        (None, Some(caps)) if caps.max_channels > 0 => (0..caps.max_channels).collect(),
        _ => {
            return Err(CliError::Usage(
                "no input device found to default to: name the inputs with --in".into(),
            ));
        }
    };
    let rate = match a.rate {
        Some(f) if f.0.0.fract() == 0.0 && f.0.0 > 0.0 && f.0.0 <= f64::from(u32::MAX) => {
            Some(f.0.0 as u32)
        }
        Some(f) => {
            return Err(CliError::Usage(format!(
                "--rate {} Hz: a whole number of hertz",
                f.0.0
            )));
        }
        None => None,
    };
    let buffer = match a.buffer {
        Some(b) => Some(
            u32::try_from(b.0)
                .ok()
                .filter(|&b| b > 0)
                .ok_or_else(|| CliError::Usage("--buffer: a positive number of samples".into()))?,
        ),
        None => None,
    };
    Ok(CaptureChoice {
        device: input,
        selector: selector(&a.device, input),
        input_map,
        rate,
        buffer,
    })
}

/// Device selection and channel defaults from what the backend lists.
fn spec(a: &SelftestDuplex, devices: &[DeviceCaps]) -> Result<DuplexSpec, CliError> {
    let c = capture(&a.capture, devices)?;
    let listed: Vec<&DeviceCaps> = devices.iter().collect();
    let output = match &a.out_device {
        Some(n) => Some(devsel::named(&listed, n, Direction::Output)?),
        None => c
            .device
            .filter(|d| d.output.is_some())
            .or_else(|| devsel::default_for(&listed, Direction::Output)),
    };
    let output_channels = a.outputs.unwrap_or_else(|| {
        output
            .and_then(|d| d.output.as_ref())
            .map_or(0, |c| c.max_channels.min(2))
    });
    Ok(DuplexSpec {
        input_device: c.selector,
        output_device: selector(&a.out_device, output),
        input_map: c.input_map,
        output_channels,
        sample_rate: c.rate,
        buffer_frames: c.buffer,
    })
}

/// The backend's device listing, off the async runtime (a driver may block).
pub(super) async fn enumerate(backend: &Arc<dyn Backend>) -> Result<Vec<DeviceCaps>, CliError> {
    let b = Arc::clone(backend);
    tokio::task::spawn_blocking(move || b.enumerate())
        .await
        .map_err(|e| CliError::Io(std::io::Error::other(e)))?
        .map_err(|e| CliError::Usage(format!("cannot list devices: {e}")))
}

async fn duplex(a: &SelftestDuplex, out: &mut Out<'_>) -> Result<(), CliError> {
    let backend = backend(a.capture.backend, "ac2")?;
    let devices = enumerate(&backend).await?;
    let spec = spec(a, &devices)?;
    let emit = match (a.emit, a.loopback_out, a.loopback_in) {
        (Some(level), Some(o), Some(i)) => Some(Emit {
            level_dbfs: level.0.0,
            loopback_out: o.0,
            loopback_in: i.0,
        }),
        _ => None,
    };
    if let Some(e) = emit {
        selftest::check_level(e.level_dbfs).map_err(|e| CliError::Refused(e.to_string()))?;
    }
    let duration = Duration::from_secs_f64(a.duration.0.0.clamp(0.1, 86_400.0));
    match emit {
        Some(e) => eprintln!(
            "ac2: emitting pink noise at {} on output {} for {:.0} s (Ctrl-C fades out)",
            format::dbfs(e.level_dbfs),
            e.loopback_out + 1,
            duration.as_secs_f64()
        ),
        None => eprintln!(
            "ac2: running {:.0} s, outputs silent (Ctrl-C stops early)",
            duration.as_secs_f64()
        ),
    }
    let stop = Arc::new(AtomicBool::new(false));
    let mut task = {
        let (b, stop) = (Arc::clone(&backend), Arc::clone(&stop));
        let spec = spec.clone();
        tokio::task::spawn_blocking(move || selftest::run(&*b, &spec, emit, duration, &stop))
    };
    let joined = tokio::select! {
        r = &mut task => r,
        () = quit_signal() => {
            stop.store(true, Ordering::Release);
            task.await
        }
    };
    let report = joined
        .map_err(|e| CliError::Io(std::io::Error::other(e)))?
        .map_err(|e| match e {
            // A level above the self-test ceiling is a safety refusal; the rest is usage.
            SetupError::Level(m) => CliError::Refused(m),
            other => CliError::Usage(other.to_string()),
        })?;
    out.emit(&report, || text(&report))?;
    if report.pass {
        Ok(())
    } else {
        Err(CliError::CheckFailed)
    }
}

fn spread_ms(s: &Option<Spread>) -> String {
    match s {
        Some(s) => format!(
            "mean {:.3} ms, sd {:.3} ms, min {:.3} ms, max {:.3} ms",
            s.mean_us / 1e3,
            s.stddev_us / 1e3,
            s.min_us / 1e3,
            s.max_us / 1e3
        ),
        None => "—".into(),
    }
}

fn clock_text(c: ClockRelation) -> &'static str {
    match c {
        ClockRelation::SingleCallback => "one callback for both directions",
        ClockRelation::Unknown => "separate devices or endpoints (one clock not proven)",
    }
}

/// The backend's latency statement for the `latency` row, in the words of the app's stream
/// line: a driver's frames per direction with the round trip in frames and ms, JACK's port
/// ranges, or that it states none.
fn latency_text(l: &StaticLatency, rate_hz: u32) -> String {
    match *l {
        StaticLatency::Frames {
            input,
            output,
            driver_buffering,
        } => {
            let t = ac2_scene::audio::stated_latency_text(
                &ac2_proto::model::StatedLatency {
                    input_frames: input,
                    output_frames: output,
                    driver_buffering: driver_buffering.map(|b| ac2_proto::model::DriverBuffering {
                        input_frames: b.input,
                        output_frames: b.output,
                    }),
                },
                rate_hz,
            );
            // The row is labelled `latency` already: `stated 288 frames in / …`.
            match t.strip_prefix("stated latency: ") {
                Some(rest) => format!("stated {rest}"),
                None => t,
            }
        }
        StaticLatency::PortRanges { capture, playback } => format!(
            "port ranges: capture {}–{} frames / playback {}–{} frames",
            capture.min, capture.max, playback.min, playback.max
        ),
        StaticLatency::Unknown => "not stated by the backend".into(),
    }
}

fn channels(list: &[u16]) -> String {
    ac2_scene::unit_text::channels_text(list)
}

/// `1: −6.0`, `2: —`: input `ch`'s highest sample, dBFS.
fn peak_text(ch: u16, peak: Option<f64>) -> String {
    match peak {
        Some(db) => format!("{}: {}", ch + 1, format::signed(db, 1)),
        None => format!("{}: {}", ch + 1, format::NO_VALUE),
    }
}

/// The report as text a tester can paste.
pub(crate) fn text(r: &DuplexReport) -> String {
    let mut s = String::new();
    let verdict = if r.pass { "PASS" } else { "FAIL" };
    let _ = writeln!(s, "ac2 selftest duplex: {verdict}");
    let _ = writeln!(
        s,
        "build        {BUILD_ID} ({} {})",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    let _ = writeln!(
        s,
        "run          {:.1} s, {}",
        r.seconds,
        match &r.emit {
            Some(e) => format!(
                "pink noise {}, output {} → input {}",
                format::dbfs(e.level_dbfs),
                e.loopback_out + 1,
                e.loopback_in + 1
            ),
            None => "outputs silent".into(),
        }
    );
    if let Some(o) = &r.opened {
        let _ = writeln!(
            s,
            "backend      {}",
            format!("{:?}", o.backend).to_lowercase()
        );
        let _ = writeln!(
            s,
            "input        {}: inputs {} of {}, {:?}",
            o.input_device,
            channels(&o.inputs),
            o.device_inputs,
            o.input_format
        );
        let _ = writeln!(
            s,
            "output       {}: {} outputs (device opened with {}){}",
            o.output_device,
            o.outputs,
            o.device_outputs,
            o.output_format
                .map(|f| format!(", {f:?}"))
                .unwrap_or_default()
        );
        let _ = writeln!(
            s,
            "stream       {} Hz, buffer {}",
            o.sample_rate,
            o.buffer_frames
                .map_or_else(|| "varies".to_owned(), |b| format!("{b} frames"))
        );
        let _ = writeln!(
            s,
            "clock        {}; sample index {}",
            clock_text(o.clock),
            match o.index {
                IndexExactness::Exact => "exact",
                IndexExactness::Estimated => "estimated from timestamps",
            }
        );
        let _ = writeln!(
            s,
            "latency      {}",
            latency_text(&o.latency, o.sample_rate)
        );
    }
    if let Some(c) = &r.capture {
        let sizes: Vec<String> = c
            .block_sizes
            .iter()
            .map(|(f, n)| format!("{f}×{n}"))
            .collect();
        let _ = writeln!(
            s,
            "blocks       {} ({} frames); sizes {}",
            c.blocks,
            c.frames,
            sizes.join(" ")
        );
        let _ = writeln!(
            s,
            "flags        xrun {}, discontinuity {}, overflow {}, config change {}, estimated \
             gap {}",
            c.xrun_blocks,
            c.discontinuity_blocks,
            c.overflow_blocks,
            c.config_change_blocks,
            c.estimated_gap_blocks
        );
        let _ = writeln!(
            s,
            "index        gaps {} ({} frames), regressions {}",
            c.index_gaps, c.gap_frames, c.index_regressions
        );
        let _ = writeln!(s, "in callback  {}", spread_ms(&c.callback_interval));
        let _ = writeln!(s, "in capture   {}", spread_ms(&c.capture_interval));
        let _ = writeln!(s, "input lag    {}", spread_ms(&c.input_lag));
        let peaks: Vec<String> = r
            .opened
            .as_ref()
            .map(|o| o.inputs.as_slice())
            .unwrap_or_default()
            .iter()
            .zip(&c.peak_dbfs)
            .map(|(ch, p)| peak_text(*ch, *p))
            .collect();
        let _ = writeln!(s, "input peaks  {} dBFS", peaks.join(", "));
    }
    if let Some(o) = &r.output {
        let _ = writeln!(
            s,
            "out          {} callbacks ({} frames), discontinuities {}",
            o.callbacks, o.frames, o.discontinuities
        );
        let _ = writeln!(s, "out callback {}", spread_ms(&o.callback_interval));
        let _ = writeln!(s, "play lead    {}", spread_ms(&o.playback_lead));
    }
    let rate = |c: &Option<selftest::ClockRate>| match c {
        Some(c) => format!(
            "{:.2} Hz ({} ppm over {:.1} s)",
            c.hz,
            format::signed(c.ppm, 0),
            c.span_s
        ),
        None => "—".into(),
    };
    if let (Some(c), Some(o)) = (&r.capture, &r.output) {
        let _ = writeln!(s, "input rate   {}", rate(&c.rate));
        let _ = writeln!(s, "output rate  {}", rate(&o.rate));
    }
    if let Some(e) = &r.host_events {
        let _ = writeln!(
            s,
            "host events  xruns {}, config changes {}, errors {}, ended {}",
            e.xruns,
            e.config_changes,
            e.errors,
            if e.ended { "yes" } else { "no" }
        );
    }
    if let Some(t) = &r.transport {
        let _ = writeln!(
            s,
            "transport    {} blocks, {} dropped",
            t.blocks_pushed, t.blocks_dropped
        );
    }
    if let Some(l) = &r.loopback {
        let _ = writeln!(
            s,
            "loopback     offset {}; locks {}, jumps {}, lost {}; windows {} ({} timed)",
            match (l.offset_samples, l.offset_ms) {
                (Some(o), Some(ms)) => format!(
                    "{} samples ({})",
                    format::fixed(o as f64, 0),
                    format::ms(ms / 1e3, 3)
                ),
                _ => "none".into(),
            },
            l.locks,
            l.jumps.len(),
            l.lost,
            l.windows,
            l.measured
        );
        let _ = writeln!(
            s,
            "drift        {}",
            match (l.drift_ppm, l.drift_span_s) {
                (Some(p), Some(span)) => {
                    format!("{} ppm over {span:.0} s", format::signed(p, 2))
                }
                _ => "not judged (needs a longer run)".into(),
            }
        );
        if let Some(db) = l.loopback_dbfs {
            let _ = writeln!(
                s,
                "loop level   {}{}",
                format::dbfs(db),
                l.psr_db
                    .map(|p| format!(", peak-to-sidelobe {p:.1} dB"))
                    .unwrap_or_default()
            );
        }
    }
    if let Some(stop) = r.stop {
        let _ = writeln!(s, "stop         {stop:?}");
    }
    if r.failures.is_empty() {
        let _ = writeln!(s, "result       PASS");
    } else {
        for f in &r.failures {
            let _ = writeln!(s, "FAIL         {f}");
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use ac2_audio::DeviceId;

    #[test]
    fn latency_row_states_both_directions_and_the_round_trip_in_frames_and_ms() {
        let l = StaticLatency::Frames {
            input: 288,
            output: 320,
            driver_buffering: None,
        };
        assert_eq!(
            latency_text(&l, 48_000),
            "stated 288 frames in / 320 out / 608 total = 6.00 / 6.67 / 12.67 ms (driver \
             buffering: not reported)"
        );
        let r = crate::selftest::StatedLatency::new(&l, 48_000).expect("frames");
        assert_eq!(r.total_frames, 608);
        assert!((r.total_ms - 608.0 / 48.0).abs() < 1e-9);
        assert_eq!(
            latency_text(&StaticLatency::Unknown, 48_000),
            "not stated by the backend"
        );
        assert_eq!(
            crate::selftest::StatedLatency::new(&StaticLatency::Unknown, 48_000),
            None
        );
    }

    fn device(id: &str, name: &str, inputs: u16, outputs: u16, default: bool) -> DeviceCaps {
        let dir = |n: u16| {
            (n > 0).then(|| ac2_audio::DirectionCaps {
                max_channels: n,
                rates: vec![],
                buffer_frames: None,
                formats: vec![],
                default_rate: None,
                default_buffer: None,
                channel_names: None,
                system_default: default,
                spare_channels: 0,
            })
        };
        DeviceCaps {
            backend: ac2_audio::BackendKind::Fake,
            host: "test".into(),
            id: DeviceId(id.into()),
            name: name.into(),
            input: dir(inputs),
            output: dir(outputs),
            duplex_clock: ClockRelation::SingleCallback,
            index: IndexExactness::Exact,
            latency: ac2_audio::StaticLatency::Unknown,
            clock_sources: Vec::new(),
            notes: vec![],
        }
    }

    fn args(extra: &[&str]) -> SelftestDuplex {
        use clap::Parser;
        let mut argv = vec!["ac2", "selftest", "duplex", "--backend", "fake"];
        argv.extend_from_slice(extra);
        match crate::Cli::parse_from(argv).cmd {
            crate::args::Cmd::Selftest {
                cmd: SelftestCmd::Duplex(a),
            } => a,
            other => panic!("parsed {other:?}"),
        }
    }

    /// Levels and rates carry the typographic minus; silence reads as no value.
    #[test]
    fn the_report_writes_numbers_as_the_app_does() {
        let r = DuplexReport {
            pass: false,
            failures: vec![selftest::Failure::ClockDrift { ppm: -3.456 }],
            seconds: 5.0,
            emit: None,
            opened: None,
            capture: None,
            output: None,
            host_events: None,
            transport: None,
            limited_samples: 0,
            stop: None,
            loopback: Some(selftest::LoopbackReport {
                offset_samples: Some(-12),
                offset_ms: Some(-0.25),
                drift_ppm: Some(-3.456),
                drift_span_s: Some(5.0),
                loopback_dbfs: Some(-40.04),
                ..Default::default()
            }),
        };
        let t = text(&r);
        for want in [
            "−12 samples (−0.250 ms)",
            "drift        −3.46 ppm over 5 s",
            "loop level   −40.0 dBFS",
            "drift −3.46 ppm: they are not on one clock",
        ] {
            assert!(t.contains(want), "{want}: {t}");
        }
        assert_eq!(peak_text(0, Some(-6.02)), "1: −6.0");
        assert_eq!(peak_text(1, None), "2: —");
    }

    #[test]
    fn defaults_take_every_input_of_the_default_device_and_two_outputs() {
        let devs = [
            device("a", "Mic", 1, 0, false),
            device("b", "Interface", 8, 8, true),
        ];
        let s = spec(&args(&[]), &devs).expect("spec");
        assert_eq!(s.input_map, (0..8).collect::<Vec<_>>());
        assert_eq!(s.output_channels, 2);
        assert_eq!(s.input_device, DeviceSelector::Default);

        let s = spec(&args(&["--device", "mic", "--in", "1"]), &devs).expect("by name");
        assert_eq!(s.input_device, DeviceSelector::Id(DeviceId("a".into())));
        assert_eq!(s.input_map, [0]);
        // The capture device plays nothing: the default output device does.
        assert_eq!(s.output_channels, 2);
        assert!(spec(&args(&["--device", "nope"]), &devs).is_err());
    }

    #[test]
    fn a_name_shared_by_two_endpoints_resolves_by_direction() {
        // A host may list playback and capture as separate devices with the same name; the
        // playback one coming first must not be taken for capture.
        let devs = [
            device("play", "USB Audio", 0, 2, true),
            device("rec", "USB Audio", 2, 0, true),
        ];
        let s = spec(
            &args(&["--device", "USB Audio", "--out-device", "usb audio"]),
            &devs,
        )
        .expect("spec");
        assert_eq!(s.input_device, DeviceSelector::Id(DeviceId("rec".into())));
        assert_eq!(s.output_device, DeviceSelector::Id(DeviceId("play".into())));
        assert_eq!(s.input_map, [0, 1]);
        assert_eq!(s.output_channels, 2);
        assert!(spec(&args(&["--device", "play"]), &devs).is_err());
    }

    #[test]
    fn emit_needs_both_loopback_channels() {
        use clap::Parser;
        let base = ["ac2", "selftest", "duplex", "--backend", "fake"];
        let parse = |extra: &[&str]| {
            let mut v = base.to_vec();
            v.extend_from_slice(extra);
            crate::Cli::try_parse_from(v)
        };
        assert!(parse(&["--emit", "-40dbfs"]).is_err());
        assert!(parse(&["--loopback-out", "1"]).is_err());
        assert!(parse(&["--emit", "-40", "--loopback-out", "1", "--loopback-in", "1"]).is_err());
        assert!(
            parse(&[
                "--emit",
                "-40dbfs",
                "--loopback-out",
                "1",
                "--loopback-in",
                "1"
            ])
            .is_ok()
        );
    }
}
