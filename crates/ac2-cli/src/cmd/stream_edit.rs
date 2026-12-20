//! `ac2 stream edit`: the open stream with the settings given changed, in one reopen.

use ac2_client::expect_body;
use ac2_proto::model::*;
use ac2_proto::{Command, ReplyBody};

use super::stream::{assemble, buffer_frames, named, rate_hz};
use super::{devsel, state};
use crate::CliError;
use crate::args::*;
use crate::output::{self, Out};
use ac2_audio::Direction;

/// `stream edit` on the open stream `open` (its backend's devices `devices`): its config with
/// exactly the parts `e` names changed, built and checked by the code `stream open` uses, and
/// a line per change. Every refusal comes before anything is sent.
pub(super) fn edited(
    open: &OpenStream,
    devices: &[&DeviceInfo],
    st: &State,
    e: &StreamEdit,
) -> Result<(StreamConfig, Vec<String>), CliError> {
    let usage = CliError::Usage;
    let one = |ch: u16| (u32::from(ch) + 1).to_string();
    let config = &open.config;
    let mut c = config.clone();
    let mut lines = Vec::new();

    // Devices: one named replaces the open one, the other stays.
    let listed = |id: &DeviceId, side: &str, flag: &str| {
        devices
            .iter()
            .copied()
            .find(|d| d.id == *id)
            .ok_or_else(|| {
                usage(format!(
                    "the open {side} device is not listed (see `ac2 devices`): name one with {flag}"
                ))
            })
    };
    let dev = match &e.device {
        Some(sel) => {
            let d = devsel::named(devices, sel, Direction::Input)?;
            if d.id != open.input_device {
                c.input_device = DeviceSelector::Id { id: d.id.clone() };
                lines.push(format!("device {}", d.name));
            }
            d
        }
        None => listed(&open.input_device, "input", "--device")?,
    };
    let out_dev = match &e.out_device {
        Some(sel) => {
            let d = devsel::named(devices, sel, Direction::Output)?;
            if d.id != open.output_device {
                c.output_device = DeviceSelector::Id { id: d.id.clone() };
                lines.push(format!("output device {}", d.name));
            }
            d
        }
        None => listed(&open.output_device, "output", "--out-device")?,
    };

    // The stream's own inputs as `--in` gave them: its local inputs before the spare ones.
    let locals: Vec<u16> = config
        .input_channels
        .iter()
        .copied()
        .filter(|ch| remote_slot(*ch).is_none() && output_source(*ch).is_none())
        .collect();
    let mut inputs = locals[..locals
        .len()
        .saturating_sub(usize::from(config.spare_inputs))]
        .to_vec();
    if let Some(i) = &e.inputs
        && i.0 != inputs
    {
        inputs = i.0.clone();
        let names: Vec<String> = inputs.iter().map(|ch| one(*ch)).collect();
        lines.push(named("input", &names));
    }

    // Spare inputs: the channels after the device's physical ones, the last ones go.
    let physical = dev.input.as_ref().map_or(0, |d| d.max_channels);
    let have = config.spare_inputs;
    if let Some(n) = e.spare_inputs
        && n != have
    {
        c.spare_inputs = n;
        lines.push(format!("spare inputs {n}"));
    }
    if let Some(n) = e.add_spare {
        if n == 0 {
            return Err(usage("--add-spare 0 adds nothing".into()));
        }
        let total = have
            .checked_add(n)
            .ok_or_else(|| usage(format!("{} opens fewer spare inputs", dev.name)))?;
        c.spare_inputs = total;
        let names: Vec<String> = (physical + have..physical.saturating_add(total))
            .map(one)
            .collect();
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
        c.spare_inputs = have - n;
        let names: Vec<String> = (physical + have - n..physical + have).map(one).collect();
        lines.push(format!("- {}", named("spare input", &names)));
    }

    remote_edit(&mut c, st, e, &mut lines)?;
    stimulus_edit(&mut c, st, e, &mut lines)?;
    let out_sources = out_source_edit(config, e, &mut lines)?;

    if let Some(n) = e.outputs
        && n != c.output_channels
    {
        c.output_channels = n;
        lines.push(format!("outputs {n}"));
    }
    if let Some(f) = e.rate {
        let hz = rate_hz(f)?;
        if c.sample_rate_hz != Some(hz) {
            c.sample_rate_hz = Some(hz);
            lines.push(format!("rate {hz} Hz"));
        }
    }
    if let Some(n) = e.buffer {
        let frames = buffer_frames(n)?;
        if c.buffer_frames != Some(frames) {
            c.buffer_frames = Some(frames);
            lines.push(format!("buffer {frames} samples"));
        }
    }
    if e.no_loopback && c.loopback.is_some() {
        c.loopback = None;
        lines.push("no loopback".into());
    }
    if let Some((out_ch, in_ch)) = e.loopback_out.zip(e.loopback_in) {
        let l = LoopbackRoute {
            output: out_ch.0,
            input: in_ch.0,
        };
        if c.loopback != Some(l) {
            c.loopback = Some(l);
            lines.push(format!("loopback out {out_ch} → in {in_ch}"));
        }
    }
    if let Some(t) = e.link_offset
        && c.link_offset != Some(t.0)
    {
        c.link_offset = Some(t.0);
        lines.push(format!("link offset {} ms", t.0.0 * 1e3));
    }

    let c = assemble(c, &inputs, &out_sources, dev, out_dev)?;
    Ok((c, lines))
}

/// The outputs the reopened stream opens as sources: `config`'s with `e`'s changes.
fn out_source_edit(
    config: &StreamConfig,
    e: &StreamEdit,
    lines: &mut Vec<String>,
) -> Result<Vec<u16>, CliError> {
    let usage = CliError::Usage;
    let outs = |chs: &[u16]| {
        chs.iter()
            .map(|ch| format!("out {}", u32::from(*ch) + 1))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut have: Vec<u16> = config
        .input_channels
        .iter()
        .filter_map(|ch| output_source(*ch))
        .collect();
    if let Some(s) = &e.out_source {
        if s.0 != have {
            lines.push(format!("output sources {}", outs(&s.0)));
        }
        return Ok(s.0.clone());
    }
    let adds: Vec<u16> = e.add_out_source.iter().flat_map(|c| c.0.clone()).collect();
    let removes: Vec<u16> = e
        .remove_out_source
        .iter()
        .flat_map(|c| c.0.clone())
        .collect();
    for ch in &removes {
        let Some(i) = have.iter().position(|x| x == ch) else {
            return Err(usage(format!("{} is not an output source", outs(&[*ch]))));
        };
        have.remove(i);
    }
    if !removes.is_empty() {
        lines.push(format!("- output sources {}", outs(&removes)));
    }
    for ch in &adds {
        if have.contains(ch) {
            return Err(usage(format!(
                "{} is an output source already",
                outs(&[*ch])
            )));
        }
        have.push(*ch);
    }
    if !adds.is_empty() {
        lines.push(format!("+ output sources {}", outs(&adds)));
    }
    Ok(have)
}

/// Remote inputs: each keeps its slot; a new one takes a slot no input had.
fn remote_edit(
    c: &mut StreamConfig,
    st: &State,
    e: &StreamEdit,
    lines: &mut Vec<String>,
) -> Result<(), CliError> {
    let usage = CliError::Usage;
    let one = |ch: u16| (u32::from(ch) + 1).to_string();
    let same = |a: &RemoteIn, b: &RemoteIn| a.rig == b.rig && a.input == b.input;
    let text = |a: &RemoteIn| format!("{}:{}", a.rig, one(a.input.0));
    let names = |l: &[RemoteInput]| -> Vec<String> {
        l.iter()
            .map(|x| remote_name(&x.rig_name, x.channel, None))
            .collect()
    };
    if !e.remote_in.is_empty() {
        let all = super::remote::remote_inputs(st, &e.remote_in)?;
        if all != c.remote_inputs {
            lines.push(named("remote input", &names(&all)));
            c.remote_inputs = all;
        }
        return Ok(());
    }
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
        removed.push(c.remote_inputs.remove(i));
    }
    if !removed.is_empty() {
        lines.push(format!("- {}", named("remote input", &names(&removed))));
    }
    if !e.add_remote_in.is_empty() {
        let mut wanted: Vec<_> = c
            .remote_inputs
            .iter()
            .map(|x| (x.rig, x.rig_name.clone(), x.channel))
            .collect();
        for a in &e.add_remote_in {
            let w = super::remote::paired(st, a)?;
            if c.remote_inputs
                .iter()
                .chain(&removed)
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
        let added: Vec<RemoteInput> = all
            .iter()
            .filter(|x| {
                !c.remote_inputs
                    .iter()
                    .any(|y| y.rig == x.rig && y.channel == x.channel)
            })
            .cloned()
            .collect();
        c.remote_inputs = all;
        lines.push(format!("+ {}", named("remote input", &names(&added))));
    }
    Ok(())
}

/// Stimulus outputs. The loopback output is not one of them and is never touched here; an
/// output beyond the stream's is refused where `stream open` refuses it.
fn stimulus_edit(
    c: &mut StreamConfig,
    st: &State,
    e: &StreamEdit,
    lines: &mut Vec<String>,
) -> Result<(), CliError> {
    let usage = CliError::Usage;
    let one = |ch: u16| (u32::from(ch) + 1).to_string();
    if let Some(s) = &e.stimulus {
        if s.0 != c.stimulus_outputs {
            c.stimulus_outputs = s.0.clone();
            lines.push(format!(
                "stimulus {}",
                ac2_scene::rig::stimulus_outputs(&s.0, &st.outputs)
            ));
        }
        return Ok(());
    }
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
    Ok(())
}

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

/// `ac2 stream edit`.
pub(super) async fn edit(
    c: &ac2_client::Client,
    e: &StreamEdit,
    out: &mut Out<'_>,
) -> Result<(), CliError> {
    let st = state(c).await?;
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
    let r = c.call(Command::StreamDevices).await?;
    let backends = expect_body!("stream.devices", r, ReplyBody::Backends(d) => d)?;
    let devices: Vec<&DeviceInfo> = backends
        .iter()
        .filter(|b| b.kind == open.backend)
        .flat_map(|b| &b.devices)
        .collect();
    let (config, changes) = edited(open, &devices, &st, e)?;
    let mics = (!e.mics.is_empty()).then(|| StreamInputs {
        mics: e.mics.clone(),
        ..StreamInputs::default()
    });
    if config == open.config {
        let s = st.stream.clone();
        let inputs = match &mics {
            Some(m) => Some(super::cal::set_inputs(c, m).await?),
            None => None,
        };
        out.emit(&s, || {
            let mut t = "the open stream has these settings already: nothing reopened".to_owned();
            if let Some(i) = &inputs {
                t.push('\n');
                t.push_str(&output::inputs(i, crate::watch::now_wall()));
            }
            t
        })?;
        return Ok(());
    }
    if let Some(why) = playing_refusal(&st) {
        return Err(CliError::Refused(why));
    }
    let (r, warnings) = c.call_warned(Command::StreamOpen { config }).await?;
    let s = expect_body!("stream.open", r, ReplyBody::Stream(s) => s)?;
    super::osc::note_warnings(c, &warnings, out).await;
    let st = match &mics {
        Some(m) => super::cal::set_inputs(c, m).await?,
        None => state(c).await?,
    };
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
        if mics.is_some() {
            t.push('\n');
            t.push_str(&output::inputs(&st, crate::watch::now_wall()));
        }
        t.push_str("\nevery average restarts");
        if s.open
            .as_ref()
            .is_some_and(|o| !o.config.remote_inputs.is_empty())
        {
            t.push_str("; remote inputs: clocks are measured again (about 40 s)");
        }
        t
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd::devsel::tests::info;

    /// pupu on JACK: inputs 1–8 of 18, spare input 19, pupu's ketunkolo in 1 on slot 0, six
    /// outputs with out 1 the stimulus; and the device, 46 spare inputs open at most.
    fn open_pupu() -> (OpenStream, DeviceInfo, State) {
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
        let o = st.stream.open.as_mut().expect("open");
        o.config = config;
        o.backend = BackendKind::Jack;
        o.input_device = DeviceId("jack".into());
        o.output_device = DeviceId("jack".into());
        o.replay = None;
        let open = o.clone();
        (open, jack, st)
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
        let (open, dev, st) = open_pupu();
        let config = &open.config;
        let run = |args: &[&str]| edited(&open, &[&dev], &st, &edit(args));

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
        let (open, dev, st) = open_pupu();
        let refused = |args: &[&str]| {
            edited(&open, &[&dev], &st, &edit(args))
                .expect_err("refused")
                .to_string()
        };
        for (args, says) in [
            (
                &["--add-stimulus", "7"][..],
                "output 7: the stream has 6 outputs (--outputs)",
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
        let e = edited(&open, &[], &st, &edit(&["--add-spare", "1"])).expect_err("no device");
        assert!(e.to_string().contains("not listed"), "{e}");
        use clap::Parser;
        assert!(
            crate::Cli::try_parse_from(["ac2", "stream", "edit"]).is_err(),
            "nothing to change: a usage error"
        );
    }
}
