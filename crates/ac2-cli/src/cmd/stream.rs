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

/// Numbers, 1-based, as one list: `11, 12`; `what` takes an `s` for more than one.
fn named(what: &str, items: &[String]) -> String {
    format!(
        "{what}{} {}",
        if items.len() == 1 { "" } else { "s" },
        items.join(", ")
    )
}

/// `stream edit`: `config` (the open stream's, on input device `dev`) with exactly the parts
/// `e` names changed, and a line per change. Every refusal comes before anything is sent.
fn edited(
    config: &StreamConfig,
    dev: Option<&DeviceInfo>,
    st: &State,
    e: &StreamEdit,
) -> Result<(StreamConfig, Vec<String>), CliError> {
    let usage = |m: String| CliError::Usage(m);
    let one = |ch: u16| (u32::from(ch) + 1).to_string();
    let mut c = config.clone();
    let mut lines = Vec::new();

    // Spare inputs: the channels after the device's physical ones, the last ones go.
    if e.add_spare.is_some() || e.remove_spare.is_some() {
        let dev = dev.ok_or_else(|| {
            usage("the open input device is not listed: its spare inputs cannot be counted (see `ac2 devices`)".into())
        })?;
        let physical = dev.input.as_ref().map_or(0, |d| d.max_channels);
        let have = config.spare_inputs;
        if let Some(n) = e.add_spare {
            if n == 0 {
                return Err(usage("--add-spare 0 adds nothing".into()));
            }
            let total = have
                .checked_add(n)
                .ok_or_else(|| usage(format!("{} opens fewer spare inputs", dev.name)))?;
            let new: Vec<u16> = spare_channels(dev, total)?
                .into_iter()
                .filter(|ch| *ch >= physical + have)
                .collect();
            // After the stream's own inputs, before the remote ones.
            let at = c
                .input_channels
                .iter()
                .rposition(|ch| remote_slot(*ch).is_none())
                .map_or(0, |i| i + 1);
            c.input_channels.splice(at..at, new.iter().copied());
            c.spare_inputs = total;
            let names: Vec<String> = new.iter().map(|ch| one(*ch)).collect();
            lines.push(format!("+ {}", named("spare input", &names)));
        }
        if let Some(n) = e.remove_spare {
            if n == 0 {
                return Err(usage("--remove-spare 0 removes nothing".into()));
            }
            if n > have {
                return Err(usage(format!(
                    "--remove-spare {n}: the stream has {have} spare input{}",
                    if have == 1 { "" } else { "s" }
                )));
            }
            let gone = physical + have - n..physical + have;
            c.input_channels.retain(|ch| !gone.contains(ch));
            c.spare_inputs = have - n;
            let names: Vec<String> = gone.map(one).collect();
            lines.push(format!("- {}", named("spare input", &names)));
        }
    }

    // Remote inputs: each keeps its slot; a new one takes a slot no input had.
    let same = |a: &RemoteIn, b: &RemoteIn| a.rig == b.rig && a.input == b.input;
    let text = |a: &RemoteIn| format!("{}:{}", a.rig, one(a.input.0));
    if let Some(a) = e
        .add_remote_in
        .iter()
        .find(|a| e.remove_remote_in.iter().any(|b| same(a, b)))
    {
        return Err(usage(format!("{} is named to add and to remove", text(a))));
    }
    let mut removed = Vec::new();
    for a in &e.remove_remote_in {
        let id = st
            .remote
            .peers
            .iter()
            .find(|p| p.name == a.rig)
            .map(|p| p.rig);
        let Some(i) = c
            .remote_inputs
            .iter()
            .position(|x| (Some(x.rig) == id || x.rig_name == a.rig) && x.channel == a.input.0)
        else {
            return Err(usage(format!(
                "{} is not a remote input of the stream",
                text(a)
            )));
        };
        let x = c.remote_inputs.remove(i);
        c.input_channels.retain(|ch| *ch != x.stream_channel());
        removed.push(remote_name(&x.rig_name, x.channel, None));
    }
    if !removed.is_empty() {
        lines.push(format!("- {}", named("remote input", &removed)));
    }
    if !e.add_remote_in.is_empty() {
        let mut wanted: Vec<_> = c
            .remote_inputs
            .iter()
            .map(|x| (x.rig, x.rig_name.clone(), x.channel))
            .collect();
        for a in &e.add_remote_in {
            let w = super::remote::paired(st, a)?;
            if config
                .remote_inputs
                .iter()
                .any(|x| x.rig == w.0 && x.channel == w.2)
            {
                return Err(usage(format!(
                    "{} is a remote input of the stream already",
                    text(a)
                )));
            }
            wanted.push(w);
        }
        let all = super::remote::slots(st, &wanted)?;
        let mut added = Vec::new();
        for x in &all {
            if !c.input_channels.contains(&x.stream_channel()) {
                c.input_channels.push(x.stream_channel());
                added.push(remote_name(&x.rig_name, x.channel, None));
            }
        }
        c.remote_inputs = all;
        lines.push(format!("+ {}", named("remote input", &added)));
    }

    // Stimulus outputs. The loopback output is not one of them and is never touched here.
    let adds: Vec<u16> = e
        .add_stimulus
        .iter()
        .flat_map(|c| c.0.iter().copied())
        .collect();
    let removes: Vec<u16> = e
        .remove_stimulus
        .iter()
        .flat_map(|c| c.0.iter().copied())
        .collect();
    if let Some(ch) = adds.iter().find(|ch| removes.contains(ch)) {
        return Err(usage(format!(
            "output {} is named to add and to remove",
            one(*ch)
        )));
    }
    for ch in &removes {
        let Some(i) = c.stimulus_outputs.iter().position(|x| x == ch) else {
            return Err(usage(format!(
                "output {} is not a stimulus output",
                one(*ch)
            )));
        };
        c.stimulus_outputs.remove(i);
    }
    if !removes.is_empty() {
        lines.push(format!(
            "- stimulus {}",
            ac2_scene::rig::stimulus_outputs(&removes, &st.outputs)
        ));
    }
    for ch in &adds {
        if *ch >= c.output_channels {
            return Err(usage(format!(
                "output {}: the stream has {} outputs (reopen with --outputs)",
                one(*ch),
                c.output_channels
            )));
        }
        if c.stimulus_outputs.contains(ch) {
            return Err(usage(format!(
                "output {} is a stimulus output already",
                one(*ch)
            )));
        }
        c.stimulus_outputs.push(*ch);
    }
    if !adds.is_empty() {
        lines.push(format!(
            "+ stimulus {}",
            ac2_scene::rig::stimulus_outputs(&adds, &st.outputs)
        ));
    }
    Ok((c, lines))
}

/// The input device of the open stream as the daemon lists it now.
/// Why `stream edit` refuses on `st`: its reopen would stop every armed or playing
/// generator, which an edit of the stream must not do behind the operator's back.
fn playing_refusal(st: &State) -> Option<String> {
    let g = &st.generator;
    if !g.armed_or_firing() {
        return None;
    }
    let names: Vec<String> = g
        .generators
        .iter()
        .filter(|s| s.armed || s.firing)
        .map(|s| {
            super::gen_::owner_name(st, s.key)
                .unwrap_or_else(|| ac2_scene::stim_bar::ADHOC.to_owned())
        })
        .collect();
    let (verb, them) = if names.len() == 1 {
        ("is", "it")
    } else {
        ("are", "them")
    };
    Some(format!(
        "{} {verb} armed or playing: stop {them} first (ac2 gen stop); stream edit reopens \
         audio I/O, which stops every generator",
        names.join(", ")
    ))
}

async fn open_device(
    c: &ac2_client::Client,
    open: &OpenStream,
) -> Result<Option<DeviceInfo>, CliError> {
    let r = c.call(Command::StreamDevices).await?;
    let backends = expect_body!("stream.devices", r, ReplyBody::Backends(d) => d)?;
    Ok(backends
        .into_iter()
        .filter(|b| b.kind == open.backend)
        .flat_map(|b| b.devices)
        .find(|d| d.id == open.input_device))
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
                stimulus_outputs: o.stimulus.as_ref().map(|c| c.0.clone()).unwrap_or_default(),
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
                None => output::stream(&s, None),
                Some(i) => format!(
                    "{}\n{}",
                    output::stream(&s, None),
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
            out.emit(&s, || output::stream(&s, None))?;
        }
        StreamCmd::Edit(e) => {
            let st = state(&c).await?;
            let Some(open) = st.stream.open.as_ref() else {
                return Err(CliError::Usage(
                    "no audio I/O open: ac2 stream open …".into(),
                ));
            };
            if open.replay.is_some() {
                return Err(CliError::Usage(
                    "the open stream replays a recording: stream edit changes a device's \
                     stream (ac2 stream open …)"
                        .into(),
                ));
            }
            if let Some(why) = playing_refusal(&st) {
                return Err(CliError::Refused(why));
            }
            let dev = if e.add_spare.is_some() || e.remove_spare.is_some() {
                open_device(&c, open).await?
            } else {
                None
            };
            let (config, changes) = edited(&open.config, dev.as_ref(), &st, e)?;
            let (r, warnings) = c.call_warned(Command::StreamOpen { config }).await?;
            let s = expect_body!("stream.open", r, ReplyBody::Stream(s) => s)?;
            super::osc::note_warnings(&c, &warnings, out).await;
            let st = state(&c).await?;
            out.emit(&s, || {
                let mut t = format!(
                    "audio I/O reopened (epoch {}): the open stream with\n",
                    s.epoch
                );
                for l in &changes {
                    t.push_str(&format!("  {l}\n"));
                }
                // The status without its first line: the line above says the epoch.
                let status = output::stream(&s, Some(&st));
                t.push_str(status.split_once('\n').map_or("", |(_, rest)| rest));
                t.push_str("\nevery average restarts");
                if s.open
                    .as_ref()
                    .is_some_and(|o| !o.config.remote_inputs.is_empty())
                {
                    t.push_str("; remote inputs: clocks are measured again (about 40 s)");
                }
                t
            })?;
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
                let mut t = output::stream(&s, Some(&st));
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd::devsel::tests::info;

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

    /// pupu on JACK: inputs 1–8 of 18, spare input 19, pupu's ketunkolo in 1 on slot 0, six
    /// outputs with out 1 the stimulus; and the device, 46 spare inputs open at most.
    fn open_pupu() -> (StreamConfig, DeviceInfo, State) {
        use ac2_proto::units::RigId;
        let mut jack = info("jack", "JACK server", 18, 18, true);
        if let Some(d) = jack.input.as_mut() {
            d.spare_channels = 46;
        }
        let mut st = ac2_proto::samples::state();
        st.measurements.clear();
        st.outputs.clear();
        st.remote.peers = ["ketunkolo", "pupu2"]
            .iter()
            .enumerate()
            .map(|(i, n)| RigPeer {
                rig: RigId(i as u64 + 7),
                name: (*n).to_owned(),
                ctrl: "tcp://192.0.2.1:5555".into(),
                key: String::new(),
                shared_clock: false,
            })
            .collect();
        let remote = RemoteInput {
            slot: 0,
            rig: RigId(7),
            rig_name: "ketunkolo".into(),
            channel: 0,
        };
        let mut input_channels: Vec<u16> = (0..8).collect();
        input_channels.push(18);
        input_channels.push(remote.stream_channel());
        let config = StreamConfig {
            backend: Some(BackendKind::Jack),
            input_device: DeviceSelector::Id {
                id: DeviceId("jack".into()),
            },
            output_device: DeviceSelector::Id {
                id: DeviceId("jack".into()),
            },
            input_channels,
            spare_inputs: 1,
            output_channels: 6,
            sample_rate_hz: Some(96_000),
            buffer_frames: None,
            loopback: Some(LoopbackRoute {
                output: 4,
                input: 6,
            }),
            remote_inputs: vec![remote],
            link_offset: None,
            stimulus_outputs: vec![0],
        };
        if let Some(o) = st.stream.open.as_mut() {
            o.config = config.clone();
        }
        (config, jack, st)
    }

    fn edit(args: &[&str]) -> StreamEdit {
        use clap::Parser;
        let argv = ["ac2", "stream", "edit"].iter().chain(args);
        match crate::Cli::try_parse_from(argv).map(|c| c.cmd) {
            Ok(crate::args::Cmd::Stream {
                cmd: StreamCmd::Edit(e),
            }) => e,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn stream_edit_adds_and_removes_each_kind_keeping_earlier_places() {
        let (config, dev, st) = open_pupu();
        let run = |args: &[&str]| edited(&config, Some(&dev), &st, &edit(args));

        let (c, lines) = run(&[
            "--add-spare",
            "2",
            "--add-remote-in",
            "pupu2:5",
            "--add-remote-in",
            "pupu2:6",
            "--add-stimulus",
            "5,6",
        ])
        .expect("added");
        let new_remote: Vec<u16> = c.remote_inputs[1..]
            .iter()
            .map(RemoteInput::stream_channel)
            .collect();
        assert_eq!(
            c.remote_inputs[0], config.remote_inputs[0],
            "kept on its slot"
        );
        assert_eq!(
            c.input_channels,
            [
                &[0, 1, 2, 3, 4, 5, 6, 7, 18, 19, 20][..],
                &[config.remote_inputs[0].stream_channel()],
                &new_remote,
            ]
            .concat()
        );
        assert_eq!(c.spare_inputs, 3);
        assert_eq!(c.stimulus_outputs, [0, 4, 5]);
        assert_eq!(
            (c.loopback, c.output_channels, c.link_offset),
            (config.loopback, 6, None),
            "the device itself untouched"
        );
        assert_eq!(
            lines,
            [
                "+ spare inputs 20, 21",
                "+ remote inputs pupu2 in 5, pupu2 in 6",
                "+ stimulus out 5, 6",
            ]
        );

        let (c, lines) = run(&[
            "--remove-spare",
            "1",
            "--remove-remote-in",
            "ketunkolo:1",
            "--remove-stimulus",
            "1",
        ])
        .expect("removed");
        assert_eq!(c.input_channels, [0, 1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(
            (
                c.spare_inputs,
                c.remote_inputs.len(),
                c.stimulus_outputs.len()
            ),
            (0, 0, 0)
        );
        assert_eq!(
            lines,
            [
                "- spare input 19",
                "- remote input ketunkolo in 1",
                "- stimulus out 1",
            ]
        );
    }

    #[test]
    fn stream_edit_refuses_in_words() {
        let (config, dev, st) = open_pupu();
        let refused = |args: &[&str]| {
            edited(&config, Some(&dev), &st, &edit(args))
                .expect_err("refused")
                .to_string()
        };
        for (args, says) in [
            (
                &["--add-stimulus", "7"][..],
                "output 7: the stream has 6 outputs (reopen with --outputs)",
            ),
            (
                &["--add-stimulus", "1"],
                "output 1 is a stimulus output already",
            ),
            (
                &["--remove-stimulus", "2"],
                "output 2 is not a stimulus output",
            ),
            (
                &["--add-stimulus", "2", "--remove-stimulus", "2"],
                "output 2 is named to add and to remove",
            ),
            (
                &["--add-spare", "46"],
                "JACK server opens at most 46 spare inputs",
            ),
            (
                &["--remove-spare", "2"],
                "--remove-spare 2: the stream has 1 spare input",
            ),
            (
                &["--add-remote-in", "ketunkolo:1"],
                "ketunkolo:1 is a remote input of the stream already",
            ),
            (
                &["--remove-remote-in", "ketunkolo:2"],
                "ketunkolo:2 is not a remote input of the stream",
            ),
            (
                &["--add-remote-in", "pupu2:1", "--add-remote-in", "pupu2:1"],
                "--remote-in pupu2:1 is given twice",
            ),
            (&["--add-remote-in", "far:1"], "not paired with \"far\""),
        ] {
            let e = refused(args);
            assert!(e.contains(says), "{args:?}: {e}");
        }
        let e = edited(&config, None, &st, &edit(&["--add-spare", "1"])).expect_err("no device");
        assert!(e.to_string().contains("not listed"), "{e}");
        use clap::Parser;
        assert!(
            crate::Cli::try_parse_from(["ac2", "stream", "edit"]).is_err(),
            "nothing to change: a usage error"
        );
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
