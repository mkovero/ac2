//! `gen <signal>` with keys, against the daemon on its simulated rig.
use std::sync::Arc;
use std::time::{Duration, Instant};

use ac2_client::{ClientConfig, Endpoints};
use ac2_proto::model::{DeviceSelector, Generator, SpecResolution, StreamConfig};
use ac2_proto::units::Dbfs;

use super::*;
use ac2_scene::unit_text::{Channels, LevelDbfs};

/// `gen <signal>`'s keyed mode on `settings`, keys from `rx`.
async fn keyed(
    c: &Client,
    lease: StimulusLease,
    settings: GeneratorSettings,
    out: &mut Out<'_>,
    rx: mpsc::UnboundedReceiver<Input>,
) -> Result<(), CliError> {
    let what = signal_text(&settings);
    foreground(
        c,
        lease,
        &Target::Adhoc(settings),
        &what,
        out,
        (None, rx),
        false,
    )
    .await
}

pub(crate) type R<T = ()> = Result<T, Box<dyn std::error::Error>>;

pub(crate) fn generator(c: &Client) -> Option<Generator> {
    c.watch()
        .borrow()
        .state
        .as_ref()
        .map(|s| s.generator.clone())
}

pub(crate) async fn until(what: &str, mut f: impl FnMut() -> bool) -> R {
    let end = Instant::now() + Duration::from_secs(10);
    while !f() {
        if Instant::now() > end {
            return Err(format!("timed out waiting for {what}").into());
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    Ok(())
}

/// The daemon on its simulated rig (no audio leaves the process), a stream open on
/// both outputs.
pub(crate) async fn daemon() -> R<(ac2d::Handle, Client)> {
    daemon_on(vec![0]).await
}

/// [`daemon`] with the stream's inputs `inputs` (zero-based).
pub(crate) async fn daemon_on(inputs: Vec<u16>) -> R<(ac2d::Handle, Client)> {
    let listen = ac2d::Listen::apart();
    let backend = Arc::new(ac2d::fake_rig()?);
    let mut config = ac2d::DaemonConfig::new(backend, listen, -10.0);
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
    let c = Client::connect(ClientConfig::new(ep, "gen-test")).await?;
    c.wait_synced(Duration::from_secs(5)).await?;
    c.call(Command::StreamOpen {
        config: StreamConfig {
            backend: None,
            input_device: DeviceSelector::Default,
            output_device: DeviceSelector::Default,
            input_channels: inputs,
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
    Ok((h, c))
}

/// A bin of the shortest FFT among several spectra is a bin of each of them, as the
/// analyzer judges it: every length the daemon takes and the multi-resolution
/// spectrum's longest window are powers of two, so the shorter's bins are among the
/// longer's.
#[test]
fn a_bin_of_the_shortest_fft_is_a_bin_of_every_longer_one() {
    use ac2_core::harmonics::is_on_bin;
    use ac2_proto::model::{SpectrumConfig, nearest_bin};
    let lens: Vec<u32> = (0..32)
        .map(|k| 1u32 << k)
        .filter(|n| SpectrumConfig::fft_len_ok(*n))
        .collect();
    assert_eq!(lens.first(), Some(&SpectrumConfig::MIN_FFT_LEN));
    assert_eq!(lens.last(), Some(&SpectrumConfig::MAX_FFT_LEN));
    for fs in [8000.0, 44_100.0, 48_000.0, 88_200.0, 96_000.0, 192_000.0] {
        let all: Vec<SpecResolution> = lens
            .iter()
            .map(|&fft_len| SpecResolution::Fixed { fft_len })
            .chain([SpecResolution::MULTI])
            .collect();
        assert!(SpecResolution::MULTI.sine_fft_len(fs).is_power_of_two());
        assert_eq!(SpecResolution::shared_sine_fft_len([], fs), None);
        for shortest in &all {
            // This one with every one at least as long.
            let n = shortest.sine_fft_len(fs);
            let with: Vec<SpecResolution> = all
                .iter()
                .copied()
                .filter(|r| r.sine_fft_len(fs) >= n)
                .collect();
            assert_eq!(
                SpecResolution::shared_sine_fft_len(with.iter().rev().copied(), fs),
                Some(n)
            );
            for f in [19.9, 997.0, 1000.0, 12_345.678, 0.45 * fs] {
                let bin = nearest_bin(f, fs, n);
                assert_eq!(bin, shortest.nearest_bin(f, fs));
                for r in &with {
                    assert!(
                        is_on_bin(bin, fs, r.sine_fft_len(fs)),
                        "{f} Hz at {fs}: bin {bin} of {n} points is off the bins of {r:?}"
                    );
                }
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn arm_enter_fires_quit_stops_and_releases() -> R {
    let (_h, c) = daemon().await?;
    let opts = GenOpts {
        outputs: Channels(vec![0, 1]),
        level: LevelDbfs(Dbfs(-30.0)),
        hp: None,
        lp: None,
        slope: SlopeArg::Db24,
        for_: None,
        until_stopped: false,
    };
    let settings = settings(&GenCmd::Pink(opts))?.ok_or("no settings")?;
    let lease = c.acquire_lease(OnDrop::StopAndRelease).await?;
    let (tx, rx) = mpsc::unbounded_channel();
    let mut buf = Vec::new();
    let mut out = Out::new(true, &mut buf);
    let drive = async {
        until("armed", || {
            generator(&c).is_some_and(|g| g.generators.iter().any(|o| o.armed))
        })
        .await?;
        // Arming alone never emits.
        assert!(generator(&c).is_some_and(|g| !g.firing()));
        tx.send(Input::Key(Key::Enter))?;
        until("firing", || generator(&c).is_some_and(|g| g.firing())).await?;
        tx.send(Input::Key(Key::Quit))?;
        R::Ok(())
    };
    let (ran, drove) = tokio::join!(keyed(&c, lease, settings, &mut out, rx), drive);
    drove?;
    ran?;
    // Stopped, disarmed and released.
    until("released", || {
        generator(&c).is_some_and(|g| g.generators.is_empty() && g.leases.is_empty())
    })
    .await?;
    let text = String::from_utf8(buf)?;
    let events: Vec<String> = text
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .filter_map(|v| v["event"].as_str().map(str::to_owned))
        .collect();
    assert_eq!(events, ["armed", "firing", "stopped"]);
    Ok(())
}

/// `gen sine` armed, fired and quit on `c`: what it printed.
async fn fire_sine(c: &Client, as_typed: bool, json: bool) -> R<String> {
    let opts = GenOpts {
        outputs: Channels(vec![0]),
        level: LevelDbfs(Dbfs(-30.0)),
        hp: None,
        lp: None,
        slope: SlopeArg::Db24,
        for_: None,
        until_stopped: false,
    };
    let cmd = GenCmd::Sine {
        freq: ac2_scene::unit_text::Freq(ac2_proto::units::Hz(1000.0)),
        as_typed,
        opts,
    };
    let settings = settings(&cmd)?.ok_or("no settings")?;
    let lease = c.acquire_lease(OnDrop::StopAndRelease).await?;
    let (tx, rx) = mpsc::unbounded_channel();
    let mut buf = Vec::new();
    let mut out = Out::new(json, &mut buf);
    let drive = async {
        until("armed", || {
            generator(c).is_some_and(|g| g.generators.iter().any(|o| o.armed))
        })
        .await?;
        tx.send(Input::Key(Key::Enter))?;
        until("firing", || generator(c).is_some_and(|g| g.firing())).await?;
        tx.send(Input::Key(Key::Quit))?;
        R::Ok(())
    };
    let (ran, drove) = tokio::join!(keyed(c, lease, settings, &mut out, rx), drive);
    drove?;
    ran?;
    until("released", || {
        generator(c).is_some_and(|g| g.leases.is_empty())
    })
    .await?;
    Ok(String::from_utf8(buf)?)
}

/// `gen sine` locks by default: the daemon plays it on the nearest bin of the running
/// spectrum, and the firing line says so; with no spectrum, or `--as-typed`, it plays
/// the frequency typed and says why.
#[tokio::test(flavor = "multi_thread")]
async fn a_sine_fires_on_a_bin_unless_as_typed() -> R {
    use ac2_proto::model::{MeasConfig, MeasKind, MeasScope, Played, SpectrumConfig};
    let (_h, c) = daemon().await?;
    let text = fire_sine(&c, false, false).await?;
    assert!(
        text.contains("FIRING sine 1000 Hz at −30.0 dBFS on out 1: 1000 Hz · no spectrum running, played as typed"),
        "{text}"
    );

    let r = c
        .call(Command::MeasCreate {
            config: MeasConfig {
                scope: MeasScope::Session,
                name: "fft".into(),
                kind: MeasKind::Spectrum {
                    config: SpectrumConfig {
                        resolution: SpecResolution::Fixed { fft_len: 4096 },
                        ..SpectrumConfig::on_input(0)
                    },
                },
                stimulus: None,
            },
        })
        .await?;
    let id = expect_body!("meas.create", r, ReplyBody::Measurement(m) => m.id)?;
    c.call(Command::MeasStart { meas: id }).await?;
    let fs = c
        .snapshot()
        .await?
        .state
        .stream
        .open
        .ok_or("no stream")?
        .sample_rate_hz;
    let bin = (1000.0 * 4096.0 / f64::from(fs)).round() * f64::from(fs) / 4096.0;
    let text = fire_sine(&c, false, true).await?;
    let firing: serde_json::Value = text
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .find(|v| v["event"] == "firing")
        .ok_or("no firing line")?;
    let played: Played = serde_json::from_value(firing["played"].clone())?;
    assert_eq!(
        played,
        Played {
            freq: ac2_proto::units::Hz(bin),
            bins_of: Some(4096)
        }
    );
    let text = fire_sine(&c, false, false).await?;
    assert!(
        text.contains(&format!(
            ": {} · on bin",
            ac2_scene::format::freq_exact(bin)
        )),
        "{text}"
    );

    let text = fire_sine(&c, true, false).await?;
    assert!(text.contains(": 1000 Hz · as typed"), "{text}");
    Ok(())
}
