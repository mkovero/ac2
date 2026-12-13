//! The stream the dialog opens: Enter turns the rows into a plan.

use super::*;

impl StreamDialog {
    // ----- the stream -------------------------------------------------------------------

    /// A detection burst is playing.
    pub fn detecting(&self) -> bool {
        self.detect
            .as_ref()
            .is_some_and(|d| d.phase == DetectPhase::Running)
    }

    /// The open stream as the daemon has it now: a toggle (E, another client) or a reopen
    /// while the dialog is up must not be undone by Enter.
    pub fn follow_open(&mut self, open: Option<&OpenStream>) {
        self.open = open.cloned();
    }

    /// The rig's stored stream, as the daemon has it now.
    pub fn set_last(&mut self, last: Option<&StreamConfig>) {
        self.last = last.cloned();
    }

    /// The enabled outputs a stream on the chosen backend and output device keeps: those
    /// of the open stream, or with none open those of the rig's stored stream, when it ran
    /// on the same backend and output device (the same speakers). `None` on another one:
    /// its output k is another speaker, and the new stream enables the outputs marked S
    /// here (the loopback's among them), the ones the operator named in this dialog.
    pub fn kept_outputs(&self) -> Option<Vec<u16>> {
        let kind = self.backend_kind()?;
        let out = self.output_info().or_else(|| self.device_info())?;
        let set = match (&self.open, &self.last) {
            (Some(o), _) => (o.backend == kind && o.output_device == out.id)
                .then_some(&o.config.enabled_outputs)?,
            (None, Some(l)) => (l.backend == Some(kind)
                && l.output_device == (DeviceSelector::Id { id: out.id.clone() }))
            .then_some(&l.enabled_outputs)?,
            (None, None) => return None,
        };
        Some(
            set.iter()
                .copied()
                .filter(|&k| k < self.out_count)
                .collect(),
        )
    }

    /// Why an output marked S stays disabled in the stream Enter opens: the same device
    /// keeps its enabled outputs, so the mark alone enables nothing there. The loopback's
    /// output is the exception: naming the loopback enables it, so the daemon enables it on
    /// Enter, and one this device has disabled is said to be enabled again.
    pub fn enable_note(&self) -> Option<String> {
        let kept = self.kept_outputs()?;
        let loopback = self.loopback_output();
        let off: Vec<u16> = self
            .outputs
            .iter()
            .filter(|o| o.stimulus && o.channel < self.out_count && !kept.contains(&o.channel))
            .map(|o| o.channel)
            .filter(|&k| Some(k) != loopback)
            .collect();
        let again = loopback
            .filter(|l| !kept.contains(l))
            .map(ac2_scene::audio::loopback_enabled);
        match (ac2_scene::audio::marked_but_disabled(&off), again) {
            (Some(a), Some(b)) => Some(format!("{a} {b}")),
            (a, b) => a.or(b),
        }
    }

    /// The output the loopback Enter names plays on: the first output marked S, once an input
    /// in the stream is the reference.
    fn loopback_output(&self) -> Option<u16> {
        self.inputs.iter().find(|r| r.reference && r.in_stream)?;
        self.outputs
            .iter()
            .find(|o| o.stimulus && o.channel < self.out_count)
            .map(|o| o.channel)
    }

    /// Enter: what to open, or why not (in plain words).
    pub fn plan(&self) -> Result<StreamPlan, String> {
        if self.detecting() {
            return Err(
                "The loopback detection is still playing: wait for its result, then Enter.".into(),
            );
        }
        let Some(backends) = &self.backends else {
            return Err("The device list has not arrived yet.".into());
        };
        let Some(b) = backends.get(self.backend) else {
            return Err("The daemon offers no audio backend.".into());
        };
        if let Availability::Unavailable { reason } = &b.availability {
            // The reason carries its own remedy; another backend is a way out only where
            // the daemon offers one.
            let other = if backends.len() > 1 {
                " Or pick another backend (← → on the first row)."
            } else {
                ""
            };
            return Err(format!(
                "{} is not available: {reason}.{other}",
                backend_name(b.kind)
            ));
        }
        let Some(dev) = self.device_info() else {
            return Err(format!("{} lists no device.", backend_name(b.kind)));
        };
        let inputs: Vec<u16> = self
            .inputs
            .iter()
            .filter(|r| r.in_stream)
            .map(|r| r.channel)
            .collect();
        if inputs.is_empty() {
            return Err(
                "Choose at least one input: Space adds the focused input to the audio I/O.".into(),
            );
        }
        let reference = self
            .inputs
            .iter()
            .find(|r| r.reference && r.in_stream)
            .map(|r| r.channel);
        let mics: Vec<&InputRow> = self
            .inputs
            .iter()
            .filter(|r| r.in_stream && r.is_mic())
            .collect();
        let stimulus: Vec<u16> = self
            .outputs
            .iter()
            .filter(|o| o.stimulus && o.channel < self.out_count)
            .map(|o| o.channel)
            .collect();
        // No reference is needed to open: a mic alone meters SPL and spectra, and a
        // transfer or sweep says it needs one when it is asked for. The reference is the
        // loopback of the stimulus output, though, so one without the other names nothing.
        if reference.is_some() && stimulus.is_empty() {
            return Err(
                "Pick the stimulus output: the output that feeds your speakers and the loopback \
                 (S on its row)."
                    .into(),
            );
        }
        let mut seen: Vec<&str> = Vec::new();
        for m in &mics {
            let Some(name) = m.mic() else {
                continue;
            };
            if seen.contains(&name) {
                return Err(format!(
                    "Two mics are named {name:?}: give each its own name (N on its row)."
                ));
            }
            seen.push(name);
        }
        let setup: Vec<InputSetup> = self
            .inputs
            .iter()
            .enumerate()
            .filter(|(_, r)| r.in_stream)
            .filter_map(|(i, _)| self.row_setup(i))
            .collect();
        // The daemon's own rules of a pair, applied here first so the refusal names the
        // inputs before anything is sent.
        let captured = |c: u16| inputs.contains(&c);
        ac2_proto::cal::check_pairs(&setup, &self.pairs, Some(&captured))
            .map_err(|e| format!("Pair: {e} (pair on either row unpairs it)."))?;
        let rate = parse_rate(&self.rate).map_err(|e| format!("Sample rate: {e}."))?;
        let buffer = parse_buffer(&self.buffer).map_err(|e| format!("Buffer: {e}."))?;
        let loopback = reference.and_then(|input| {
            stimulus
                .first()
                .map(|&output| LoopbackRoute { output, input })
        });
        let out_dev = self.output_info().unwrap_or(dev);
        if self.out_count > 0 && out_dev.output.is_none() {
            return Err(format!(
                "{} has no outputs: choose the output device on the Audio I/O page.",
                out_dev.name
            ));
        }
        let config = StreamConfig {
            backend: Some(b.kind),
            input_device: DeviceSelector::Id { id: dev.id.clone() },
            output_device: DeviceSelector::Id {
                id: out_dev.id.clone(),
            },
            // The remote inputs stay: they are the stream's channels whatever the device.
            input_channels: inputs
                .iter()
                .copied()
                .chain(self.remote.iter().map(RemoteInput::stream_channel))
                .collect(),
            spare_inputs: self.spares,
            output_channels: self.out_count,
            sample_rate_hz: rate,
            buffer_frames: buffer,
            loopback,
            remote_inputs: self.remote.clone(),
            link_offset: self
                .open
                .as_ref()
                .and_then(|o| o.config.link_offset)
                .filter(|_| !self.remote.is_empty()),
            enabled_outputs: self.kept_outputs().unwrap_or_else(|| {
                let mut s = stimulus.clone();
                s.sort_unstable();
                s.dedup();
                s
            }),
        };
        let roles = DeviceRoles {
            outputs: self.out_count,
            reference,
            mics: mics.iter().map(|m| m.channel).collect(),
            stimulus,
            spare_inputs: self.spares,
            // Every row's last mic name, mic or not now: M gives it back.
            mic_names: self
                .inputs
                .iter()
                .filter_map(|r| {
                    let name = r
                        .mic()
                        .or_else(|| self.mic_names.get(&r.channel).map(String::as_str))?;
                    Some((r.channel, name.to_owned()))
                })
                .collect(),
            kinds: setup
                .iter()
                .map(|s| (s.channel, KindPref::of(&s.kind)))
                .collect(),
            pairs: self.pairs.clone(),
            output_device: (out_dev.id != dev.id).then(|| out_dev.id.0.clone()),
            inputs,
        };
        Ok(StreamPlan {
            config,
            device_name: if out_dev.id == dev.id {
                dev.name.clone()
            } else {
                format!("{} (output {})", dev.name, out_dev.name)
            },
            device_id: dev.id.0.clone(),
            output_device_id: out_dev.id.0.clone(),
            roles,
            inputs: InputSetups {
                inputs: setup,
                pairs: self.pairs.clone(),
            },
        })
    }
}
