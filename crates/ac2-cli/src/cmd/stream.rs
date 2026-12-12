//! `ac2 devices` and `ac2 stream open|close|status|replay|inputs|link-offset|panel`: the
//! live audio stream.

use ac2_client::expect_body;
use ac2_proto::model::*;
use ac2_proto::{Command, ReplyBody};
use serde_json::json;

use super::{connect, devsel, state};
use crate::CliError;
use crate::args::*;
use crate::output::{self, Out};
use ac2_audio::Direction;

pub(crate) async fn devices(cli: &Cli, out: &mut Out<'_>) -> Result<(), CliError> {
    let c = connect(cli, false).await?;
    let r = c.call(Command::StreamDevices).await?;
    let d = expect_body!("stream.devices", r, ReplyBody::Backends(d) => d)?;
    out.emit(&d, || output::devices(&d))?;
    Ok(())
}

/// The device channels of `n` spare inputs on `dev`: the ones after its physical inputs.
fn spare_channels(dev: &DeviceInfo, n: u16) -> Result<Vec<u16>, CliError> {
    if n == 0 {
        return Ok(Vec::new());
    }
    let (physical, max) = dev
        .input
        .as_ref()
        .map_or((0, 0), |d| (d.max_channels, d.spare_channels));
    if n > max {
        return Err(CliError::Usage(if max == 0 {
            format!("{} has no spare inputs (only JACK opens them)", dev.name)
        } else {
            format!("{} opens at most {max} spare inputs", dev.name)
        }));
    }
    Ok((physical..physical + n).collect())
}

fn backend(b: BackendArg) -> BackendKind {
    match b {
        BackendArg::Jack => BackendKind::Jack,
        BackendArg::CoreAudio => BackendKind::CoreAudio,
        BackendArg::Asio => BackendKind::Asio,
        BackendArg::Fake => BackendKind::Fake,
    }
}

pub(crate) async fn stream(cli: &Cli, cmd: &StreamCmd, out: &mut Out<'_>) -> Result<(), CliError> {
    let c = connect(cli, false).await?;
    match cmd {
        StreamCmd::Open(o) => {
            let r = c.call(Command::StreamDevices).await?;
            let backends = expect_body!("stream.devices", r, ReplyBody::Backends(d) => d)?;
            let want = backend(o.backend);
            let Some(b) = backends.iter().find(|b| b.kind == want) else {
                return Err(CliError::Usage(format!(
                    "the daemon offers no {want:?} backend (see `ac2 devices`)"
                )));
            };
            if let Availability::Unavailable { reason } = &b.availability {
                return Err(CliError::Usage(format!(
                    "{want:?} is unavailable: {reason}"
                )));
            }
            let of_backend: Vec<&DeviceInfo> = b.devices.iter().collect();
            let (dev, out_dev) = pick(&of_backend, o.device.as_deref(), o.out_device.as_deref())
                .map_err(|e| match e {
                    CliError::Usage(m) => CliError::Usage(format!("{want:?}: {m}")),
                    e => e,
                })?;
            let rate = match o.rate {
                None => None,
                Some(f) if f.0.0.fract() == 0.0 && f.0.0 <= f64::from(u32::MAX) => {
                    Some(f.0.0 as u32)
                }
                Some(f) => {
                    return Err(CliError::Usage(format!(
                        "sample rate {} Hz is not a whole number",
                        f.0.0
                    )));
                }
            };
            let buffer = match o.buffer {
                None => None,
                Some(n) => Some(
                    u32::try_from(n.0)
                        .map_err(|_| CliError::Usage(format!("buffer of {} samples", n.0)))?,
                ),
            };
            let loopback = match (o.loopback_out, o.loopback_in) {
                (Some(out_ch), Some(in_ch)) => Some(LoopbackRoute {
                    output: out_ch.0,
                    input: in_ch.0,
                }),
                _ => None,
            };
            let has_outputs = out_dev.output.as_ref().is_some_and(|d| d.max_channels > 0);
            if o.outputs > 0 && !has_outputs {
                return Err(CliError::Usage(format!(
                    "{} has no outputs: choose the playback device with --out-device, or \
                     --outputs 0 (see `ac2 devices`)",
                    out_dev.name
                )));
            }
            let mut input_channels = o.inputs.0.clone();
            input_channels.extend(spare_channels(dev, o.spare_inputs)?);
            let remote_inputs = if o.remote_in.is_empty() {
                Vec::new()
            } else {
                super::remote::remote_inputs(&super::state(&c).await?, &o.remote_in)?
            };
            input_channels.extend(remote_inputs.iter().map(RemoteInput::stream_channel));
            let config = StreamConfig {
                backend: Some(want),
                input_device: DeviceSelector::Id { id: dev.id.clone() },
                output_device: DeviceSelector::Id {
                    id: out_dev.id.clone(),
                },
                input_channels,
                spare_inputs: o.spare_inputs,
                output_channels: o.outputs,
                sample_rate_hz: rate,
                buffer_frames: buffer,
                loopback,
                remote_inputs,
                link_offset: o.link_offset.map(|t| t.0),
                enabled_outputs: {
                    let mut e = o.enable.as_ref().map(|c| c.0.clone()).unwrap_or_default();
                    e.sort_unstable();
                    e.dedup();
                    e
                },
            };
            let (r, warnings) = c.call_warned(Command::StreamOpen { config }).await?;
            let s = expect_body!("stream.open", r, ReplyBody::Stream(s) => s)?;
            super::osc::note_warnings(&c, &warnings, out).await;
            let inputs = if o.mics.is_empty() {
                None
            } else {
                Some(
                    super::cal::set_inputs(
                        &c,
                        &crate::args::StreamInputs {
                            mics: o.mics.clone(),
                            ..crate::args::StreamInputs::default()
                        },
                    )
                    .await?,
                )
            };
            out.emit(&s, || match &inputs {
                None => output::stream(&s),
                Some(i) => format!(
                    "{}\n{}",
                    output::stream(&s),
                    output::inputs(i, crate::watch::now_wall())
                ),
            })?;
        }
        StreamCmd::LinkOffset { offset } => {
            let st = state(&c).await?;
            let Some(open) = st.stream.open else {
                return Err(CliError::Usage("no audio I/O open: open one first".into()));
            };
            let mut config = open.config;
            config.link_offset = match offset {
                crate::args::LinkOffsetArg::Default => None,
                crate::args::LinkOffsetArg::Set(t) => Some(t.0),
            };
            let (r, warnings) = c.call_warned(Command::StreamOpen { config }).await?;
            let s = expect_body!("stream.open", r, ReplyBody::Stream(s) => s)?;
            super::osc::note_warnings(&c, &warnings, out).await;
            out.emit(&s, || output::stream(&s))?;
        }
        StreamCmd::Close => {
            let (r, warnings) = c.call_warned(Command::StreamClose).await?;
            let rev = expect_body!("stream.close", r, ReplyBody::Ack { rev } => rev)?;
            super::osc::note_warnings(&c, &warnings, out).await;
            out.emit(&json!({ "rev": rev }), || "audio I/O closed".to_owned())?;
        }
        StreamCmd::Status => {
            let r = c.call(Command::StreamStatus).await?;
            let s = expect_body!("stream.status", r, ReplyBody::Stream(s) => s)?;
            let st = state(&c).await?;
            let recording = &st.recording;
            let mut j = json!(s);
            j["recording"] = json!(recording);
            out.emit(&j, || {
                let mut t = output::stream(&s);
                if let Some(r) = recording {
                    let names = ac2_scene::remote_inputs::StreamInputNames::of(&st);
                    t.push_str(&format!(
                        "\nrecording    {}",
                        output::recording_line(r, &names)
                    ));
                }
                t
            })?;
        }
        StreamCmd::Enable { outputs } | StreamCmd::Disable { outputs } => {
            let enabled = matches!(cmd, StreamCmd::Enable { .. });
            let mut last = None;
            for (i, &output) in outputs.0.iter().enumerate() {
                let r = match c
                    .call(Command::StreamOutputEnable { output, enabled })
                    .await
                {
                    Ok(r) => r,
                    Err(ac2_client::ClientError::Daemon(mut p)) => {
                        p.msg = partly_applied(&outputs.0, i, enabled, &p.msg);
                        return Err(ac2_client::ClientError::Daemon(p).into());
                    }
                    Err(e) => return Err(e.into()),
                };
                last = Some(expect_body!("stream.output_enable", r, ReplyBody::Stream(s) => s)?);
            }
            let Some(s) = last else {
                return Err(CliError::Usage("name at least one output".into()));
            };
            out.emit(&json!(s), || {
                s.open.as_ref().map_or_else(String::new, |o| {
                    ac2_scene::audio::output_lines(o)
                        .into_iter()
                        .enumerate()
                        .filter(|(k, _)| outputs.0.contains(&(*k as u16)))
                        .map(|(_, l)| l)
                        .collect::<Vec<_>>()
                        .join("\n")
                })
            })?;
        }
        StreamCmd::Replay { recording, fast } => {
            super::rec::replay(cli, &c, recording, *fast, out).await?;
        }
        StreamCmd::Inputs(a) => return super::cal::stream_inputs(cli, a, out).await,
        StreamCmd::Panel { backend: b, device } => {
            let (kind, id) = panel_target(&c, b.map(backend), device.as_deref()).await?;
            let r = c
                .call(Command::StreamControlPanel {
                    backend: kind,
                    device: id.clone(),
                })
                .await?;
            expect_body!("stream.control_panel", r, ReplyBody::Ack { rev } => rev)?;
            out.emit(&json!({ "backend": kind, "device": id }), || {
                let panel = match kind {
                    BackendKind::CoreAudio => "Audio MIDI Setup",
                    _ => "the driver's control panel",
                };
                format!(
                    "{}: {panel} is open on the daemon's host; a change there reopens the \
                     audio I/O at the driver's new settings",
                    id.0
                )
            })?;
        }
    }
    Ok(())
}

/// The device whose control panel `stream panel` opens: the one named, else the open
/// stream's, else the backend's default.
async fn panel_target(
    c: &ac2_client::Client,
    want: Option<BackendKind>,
    device: Option<&str>,
) -> Result<(BackendKind, DeviceId), CliError> {
    let st = state(c).await?;
    let open = st.stream.open.as_ref().filter(|o| o.replay.is_none());
    let kind = match (want, open) {
        (Some(k), _) => k,
        (None, Some(o)) => o.backend,
        (None, None) => {
            return Err(CliError::Usage(
                "no audio I/O is open: name the backend (--backend asio, --backend coreaudio)"
                    .into(),
            ));
        }
    };
    if device.is_none()
        && let Some(o) = open.filter(|o| o.backend == kind)
    {
        return Ok((kind, o.input_device.clone()));
    }
    let r = c.call(Command::StreamDevices).await?;
    let backends = expect_body!("stream.devices", r, ReplyBody::Backends(d) => d)?;
    let Some(b) = backends.iter().find(|b| b.kind == kind) else {
        return Err(CliError::Usage(format!(
            "the daemon offers no {kind:?} backend (see `ac2 devices`)"
        )));
    };
    let devices: Vec<&DeviceInfo> = b.devices.iter().collect();
    let (dev, _) = pick(&devices, device, None)?;
    Ok((kind, dev.id.clone()))
}

/// The capture and playback devices `stream open` asks for. Unnamed capture: the host's
/// default capture device (or the only one). Unnamed playback: the capture device itself
/// when it plays (one device, one clock where the host allows it), else the host's default
/// playback device, else the capture device (which then has no outputs to offer).
fn pick<'a>(
    devices: &[&'a DeviceInfo],
    device: Option<&str>,
    out_device: Option<&str>,
) -> Result<(&'a DeviceInfo, &'a DeviceInfo), CliError> {
    let dev = match device {
        Some(sel) => devsel::named(devices, sel, Direction::Input)?,
        None => match devsel::default_for(devices, Direction::Input) {
            Some(d) => d,
            None => {
                return Err(CliError::Usage(
                    match devsel::count(devices, Direction::Input) {
                        0 => "no capture device listed".to_owned(),
                        n => format!(
                            "{n} capture devices and no system default; choose one with \
                             --device (see `ac2 devices`)"
                        ),
                    },
                ));
            }
        },
    };
    let out_dev = match out_device {
        Some(sel) => devsel::named(devices, sel, Direction::Output)?,
        None if dev.output.is_some() => dev,
        None => devices
            .iter()
            .find(|d| d.output.as_ref().is_some_and(|o| o.system_default))
            .copied()
            .unwrap_or(dev),
    };
    Ok((dev, out_dev))
}

/// The refusal `why` of output `outputs[at]` (zero-based) in `ac2 stream enable|disable`, with
/// what was applied before it and what was not tried after it: the outputs are toggled one
/// by one, and a refusal mid-way leaves the first ones changed.
fn partly_applied(outputs: &[u16], at: usize, enabled: bool, why: &str) -> String {
    let names = |o: &[u16]| {
        let n: Vec<String> = o.iter().map(|k| (k + 1).to_string()).collect();
        format!(
            "output{} {}",
            if o.len() == 1 { "" } else { "s" },
            n.join(", ")
        )
    };
    // The daemon's refusal names the output it refused.
    let mut t = why.to_owned();
    let done = &outputs[..at];
    let rest = &outputs[at + 1..];
    if !done.is_empty() {
        t.push_str(&format!(
            "; {} {} before it",
            names(done),
            if enabled { "enabled" } else { "disabled" }
        ));
    }
    if !rest.is_empty() {
        t.push_str(&format!("; {} not tried", names(rest)));
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd::devsel::tests::info;

    #[test]
    fn a_refusal_mid_way_says_what_was_applied_and_what_not() {
        assert_eq!(
            partly_applied(
                &[2, 3, 4, 5],
                2,
                false,
                "output 5 is played by A: stop it first"
            ),
            "output 5 is played by A: stop it first; outputs 3, 4 disabled before it; output 6 \
             not tried"
        );
        assert_eq!(
            partly_applied(&[0], 0, true, "no open stream"),
            "no open stream"
        );
    }

    #[test]
    fn unnamed_devices_follow_the_system_defaults_among_many() {
        let devs = [
            info("{play}", "Speakers (USB Audio)", 0, 2, true),
            info("{rec}", "Speakers (USB Audio)", 2, 0, true),
            info("{mic}", "Microphone (Webcam)", 1, 0, false),
            info("{hdmi}", "HDMI", 0, 8, false),
        ];
        let refs: Vec<&DeviceInfo> = devs.iter().collect();
        let (i, o) = pick(&refs, None, None).expect("defaults");
        assert_eq!((i.id.0.as_str(), o.id.0.as_str()), ("{rec}", "{play}"));

        let (i, o) = pick(
            &refs,
            Some("Speakers (USB Audio)"),
            Some("Speakers (USB Audio)"),
        )
        .expect("same name, both directions");
        assert_eq!((i.id.0.as_str(), o.id.0.as_str()), ("{rec}", "{play}"));

        let (i, o) = pick(&refs, Some("microphone (webcam)"), Some("HDMI")).expect("named");
        assert_eq!((i.id.0.as_str(), o.id.0.as_str()), ("{mic}", "{hdmi}"));
        assert!(pick(&refs, Some("HDMI"), None).is_err());
    }

    #[test]
    fn a_duplex_device_plays_through_itself_and_ambiguity_is_refused() {
        let devs = [
            info("a", "Interface", 8, 8, false),
            info("b", "Speakers", 0, 2, true),
        ];
        let refs: Vec<&DeviceInfo> = devs.iter().collect();
        let (i, o) = pick(&refs, None, None).expect("the only capture device");
        assert_eq!((i.id.0.as_str(), o.id.0.as_str()), ("a", "a"));

        let devs = [info("a", "A", 2, 0, false), info("b", "B", 2, 0, false)];
        let refs: Vec<&DeviceInfo> = devs.iter().collect();
        let e = pick(&refs, None, None).expect_err("refused");
        assert!(e.to_string().contains("choose one with --device"), "{e}");
        assert!(pick(&[], None, None).is_err());
    }

    #[test]
    fn spare_inputs_follow_the_physical_ones_within_what_the_device_opens() {
        let mut jack = info("jack", "JACK server", 18, 18, true);
        if let Some(d) = jack.input.as_mut() {
            d.spare_channels = 46;
        }
        assert_eq!(spare_channels(&jack, 0).expect("none"), Vec::<u16>::new());
        assert_eq!(spare_channels(&jack, 2).expect("two"), [18, 19]);
        assert!(spare_channels(&jack, 47).is_err());
        let asio = info("a", "Interface", 8, 8, false);
        let e = spare_channels(&asio, 1).expect_err("ASIO has none");
        assert!(e.to_string().contains("no spare inputs"), "{e}");
    }

    #[test]
    fn stream_open_takes_a_count_of_spare_inputs() {
        use clap::Parser;
        let argv = ["ac2", "stream", "open", "--backend", "jack", "--in", "1-2"];
        let spare = |extra: &[&str]| match crate::Cli::try_parse_from(argv.iter().chain(extra))
            .map(|c| c.cmd)
        {
            Ok(crate::args::Cmd::Stream {
                cmd: StreamCmd::Open(o),
            }) => Some(o.spare_inputs),
            _ => None,
        };
        assert_eq!(spare(&[]), Some(0));
        assert_eq!(spare(&["--spare-inputs", "2"]), Some(2));
        assert_eq!(spare(&["--spare-inputs", "-1"]), None);
    }
}
