//! The daemon's running operation, the stream's inputs and outputs and their meters.

use crate::state::*;

/// `channels` in the order every list of the stream's inputs has: the device inputs, then
/// the outputs opened as sources, each by number, then the remote inputs as the stream lists
/// them. The Audio I/O page reads the same; the order the stream was opened with may differ.
pub fn stream_order(open: &ac2_proto::model::StreamConfig, channels: &[u16]) -> Vec<u16> {
    let mut v = channels.to_vec();
    v.sort_by_key(|&c| {
        let remote = open.remote_inputs.iter();
        let at = remote.map(|r| r.stream_channel()).position(|x| x == c);
        (c >= ac2_proto::model::REMOTE_BASE, at, c)
    });
    v
}

impl AppState {
    /// The multi-step operation running on the daemon (a set of sweeps), as the progress
    /// strip shows it.
    pub fn operation(&self) -> Option<ac2_scene::progress::Progress> {
        let run = self.daemon()?.sweep.as_ref()?;
        let since = self
            .rig
            .sweep
            .step_seen
            .as_ref()
            .filter(|(i, s, _)| *i == run.id && *s == run.status)
            .map_or(0.0, |(_, _, t)| self.now_s - t);
        ac2_scene::progress::sweep(run, since)
    }

    /// Every input the open stream captures, labelled by name and role, with its meter
    /// and what the running sweep (else the selected measurement) uses it as.
    pub fn stream_inputs(&self) -> Vec<ac2_scene::meter::InputRow> {
        use ac2_scene::meter::{InputRole, InputRow, InputUse, MeterReading, input_label};
        let Some(o) = self.open_stream() else {
            return Vec::new();
        };
        let meters = if self.overlay.stream().is_some() {
            // The dialog's meters may be another device's preview.
            BTreeMap::new()
        } else {
            self.input_meters()
        };
        let device_names = self
            .rig
            .devices
            .iter()
            .flatten()
            .filter(|b| b.kind == o.backend)
            .flat_map(|b| &b.devices)
            .find(|d| d.id == o.input_device)
            .and_then(|d| d.input.as_ref())
            .and_then(|i| i.channel_names.clone());
        let ms = self.measurements();
        let loopback = o.config.loopback.map(|l| l.input);
        let run = self
            .daemon()
            .and_then(|s| s.sweep.as_ref())
            .filter(|r| r.active());
        let uses: Vec<(u16, InputUse)> = match (run, self.selected_meas()) {
            (Some(r), _) => std::iter::once((r.reference_input, InputUse::Reference))
                .chain(
                    r.measurement_inputs
                        .iter()
                        .map(|&i| (i, InputUse::Measurement)),
                )
                .collect(),
            (None, Some(m)) => match &m.config.kind {
                MeasKind::Transfer { config } => vec![
                    (config.reference_input, InputUse::Reference),
                    (config.measurement_input, InputUse::Measurement),
                ],
                MeasKind::Spectrum { config } => vec![(config.input, InputUse::Measurement)],
                MeasKind::Rta { config } => vec![(config.input, InputUse::Measurement)],
                MeasKind::Spl { config } => vec![(config.input, InputUse::Measurement)],
                MeasKind::LevelSteps { config } => {
                    std::iter::once((config.reference_input, InputUse::Reference))
                        .chain(
                            config
                                .measurement_inputs
                                .iter()
                                .map(|&i| (i, InputUse::Measurement)),
                        )
                        .collect()
                }
                MeasKind::Dynamics { config } => {
                    std::iter::once((config.reference_input, InputUse::Reference))
                        .chain(
                            config
                                .measurement_inputs
                                .iter()
                                .map(|&i| (i, InputUse::Measurement)),
                        )
                        .collect()
                }
                MeasKind::Sweep { config } => {
                    std::iter::once((config.reference_input, InputUse::Reference))
                        .chain(
                            config
                                .measurement_inputs
                                .iter()
                                .map(|&i| (i, InputUse::Measurement)),
                        )
                        .collect()
                }
                // Every live operand's inputs.
                MeasKind::Math { config } => ms
                    .iter()
                    .filter(|x| config.expr.names(Operand::Meas { meas: x.id }))
                    .flat_map(|x| match &x.config.kind {
                        MeasKind::Transfer { config } => vec![
                            (config.reference_input, InputUse::Reference),
                            (config.measurement_input, InputUse::Measurement),
                        ],
                        MeasKind::Spectrum { config } => {
                            vec![(config.input, InputUse::Measurement)]
                        }
                        MeasKind::Rta { config } => vec![(config.input, InputUse::Measurement)],
                        _ => Vec::new(),
                    })
                    .collect(),
            },
            (None, None) => Vec::new(),
        };
        let now = super::super::sessions_impl::wall_now();
        let offset = self.clock_offset();
        let st = self.daemon();
        let name_of = |c: u16| {
            if let Some(n) = self.remote_input_name(c) {
                return n;
            }
            let mic = self.input_setup(c).mic().map(str::to_owned);
            let dev = device_names
                .as_ref()
                .and_then(|n| n.get(usize::from(c)).cloned());
            ac2_scene::meter::input_name(c, mic.as_deref(), dev.as_deref())
        };
        // Each input's kind and calibration from its owner: a remote input's from its rig,
        // and none claimed for one that rig has not declared.
        let use_of = |c: u16| st.map(|s| ac2_proto::cal::stream_input(s, c));
        let kind_of = |c: u16| match use_of(c) {
            Some(u) => u.kind().map(crate::prefs::KindPref::of),
            None => Some(crate::prefs::KindPref::of(&self.input_setup(c).kind)),
        };
        let role_of = |c: u16| {
            if loopback == Some(c) {
                Some(InputRole::Reference)
            } else {
                kind_of(c).map(crate::stream_dialog::kind_role)
            }
        };
        // A line row's calibration, dBu with its age; an uncalibrated row's numbers carry
        // their unit. A mic's calibration is the SPL meter's business; its row names the
        // curve instead.
        let cal_of = |c: u16| {
            if kind_of(c) == Some(crate::prefs::KindPref::Mic) {
                return None;
            }
            let status = use_of(c).map(|u| u.status);
            match status {
                Some(ac2_proto::model::CalStatus::Line { .. }) => {
                    Some(ac2_scene::spl::cal_text(status?, false, now, offset))
                }
                _ => None,
            }
        };
        let reading = |c: u16| meters.get(&c).cloned().unwrap_or_else(MeterReading::none);
        let pairs = st.map(|s| s.pairs.as_slice()).unwrap_or_default();
        let captured = &stream_order(&o.config, &o.config.input_channels);
        let mut rows = Vec::new();
        for &c in captured {
            let pair = pairs
                .iter()
                .find(|p| p.right == c && captured.contains(&p.left));
            if pair.is_some() {
                // Drawn with its left side.
                continue;
            }
            let pair = pairs
                .iter()
                .find(|p| p.left == c && captured.contains(&p.right));
            let used = uses.iter().find(|(i, _)| *i == c).map(|(_, u)| *u);
            let row = match pair {
                Some(p) => {
                    let name = p.name.clone().unwrap_or_else(|| {
                        ac2_scene::meter::pair_name(&name_of(c), &name_of(p.right))
                    });
                    // A side may be another rig's input, its kind what that rig declares: one
                    // kind is claimed only when both sides are known to be it.
                    let role = role_of(c).filter(|r| role_of(p.right) == Some(*r));
                    InputRow {
                        channel: c,
                        label: ac2_scene::meter::pair_label(
                            [(c, &name_of(c)), (p.right, &name_of(p.right))],
                            &name,
                            role,
                        ),
                        used,
                        reading: reading(c),
                        cal: cal_of(c),
                        right: Some((p.right, reading(p.right))),
                    }
                }
                None => {
                    let curve = use_of(c).and_then(|u| ac2_scene::cal::curve_short(&u.curve));
                    InputRow {
                        channel: c,
                        label: input_label(c, &name_of(c), curve.as_deref(), role_of(c)),
                        used,
                        reading: reading(c),
                        cal: cal_of(c),
                        right: None,
                    }
                }
            };
            rows.push(row);
        }
        rows
    }

    /// Subscribes, opens, renews and closes what [`Self::meter_wants`] changed to. The
    /// input meters follow what this rig's link was last asked: a switch changes the rig in
    /// `rig` between `before` and now.
    /// The preview carries the dialog's kinds and pairs as they stand when it is asked for
    /// (a device change or the renewal), not on every edit: the dialog's rows are the
    /// truth while it is open, the frames' declaration follows at the next renewal.
    pub(in crate::state) fn sync_meters(
        &mut self,
        before: (
            bool,
            Option<(ac2_proto::model::BackendKind, ac2_proto::model::DeviceId)>,
        ),
        tick: bool,
        out: &mut Vec<Request>,
    ) {
        let after = self.meter_wants();
        if self.rig.asked.meters_asked != after.0 {
            self.rig.asked.meters_asked = after.0;
            out.push(Request::Meters(after.0));
        }
        let renew = tick && self.now_s - self.rig.asked.preview_sent_s >= PREVIEW_RENEW_S;
        match (&before.1, &after.1) {
            (_, Some((backend, device))) if before.1 != after.1 || renew => {
                let (inputs, pairs) = self
                    .overlay
                    .stream()
                    .map(|d| d.preview_setup())
                    .unwrap_or_default();
                out.push(Request::Preview {
                    backend: *backend,
                    device: device.clone(),
                    inputs,
                    pairs,
                });
                self.rig.asked.preview_sent_s = self.now_s;
            }
            (Some(_), None) => out.push(Request::PreviewStop),
            _ => {}
        }
    }

    /// Input meters of the stream dialog's device (its preview, or the stream's own
    /// meters when the stream captures it) or, for the measurement dialogs, of the
    /// stream: device input → reading. Stale frames read as nothing.
    pub fn input_meters(&self) -> BTreeMap<u16, ac2_scene::meter::MeterReading> {
        use ac2_proto::FrameData;
        use ac2_proto::topic::Topic;
        let mut out = BTreeMap::new();
        let Some(d) = &self.rig.data else {
            return out;
        };
        let from_preview = self.overlay.stream().and_then(|s| s.preview_target());
        let topic = if from_preview.is_some() {
            Topic::PreviewLevels
        } else {
            Topic::StreamLevels
        };
        let Some(tf) = d.latest.get(&topic).filter(|f| !f.stale) else {
            return out;
        };
        let (channels, peak, rms, clip) = match &tf.frame.data {
            FrameData::StreamLevels(f) => (&f.meta.channels, &f.peak, &f.rms, &f.clip),
            FrameData::PreviewLevels(f) => {
                if from_preview.as_ref() != Some(&(f.meta.backend, f.meta.device.clone())) {
                    return out;
                }
                (&f.meta.channels, &f.peak, &f.rms, &f.clip)
            }
            _ => return out,
        };
        for (i, c) in channels.iter().enumerate() {
            let (Some(p), Some(r), Some(k)) = (peak.get(i), rms.get(i), clip.get(i)) else {
                continue;
            };
            out.insert(
                *c,
                ac2_scene::meter::MeterReading::new(
                    *p,
                    *r,
                    *k != ac2_proto::frame::ClipFlags::NONE,
                ),
            );
        }
        out
    }

    /// The names of the open stream's outputs, as the stimulus bar names them: the rig's
    /// label, else `out N`. One output reads the same in the bar and every dialog.
    pub fn stream_output_names(&self) -> Vec<(u16, String)> {
        let Some(o) = self.open_stream() else {
            return Vec::new();
        };
        let labels = self
            .daemon()
            .map(|s| s.outputs.as_slice())
            .unwrap_or_default();
        (0..o.config.output_channels)
            .map(|c| (c, ac2_scene::rig::stimulus_outputs(&[c], labels)))
            .collect()
    }

    /// The names of the open stream's inputs, as the dialogs show them: mic name, else the
    /// device's channel name, else `Input N`.
    pub fn stream_input_names(&self) -> Vec<(u16, String)> {
        self.stream_input_labels()
            .into_iter()
            .map(|(c, name)| (c, ac2_scene::meter::channel_choice(c, &name)))
            .collect()
    }

    /// The open stream's inputs by name alone: a named pair's side (`Ref L`), else the mic,
    /// else `Input N` for a spare port, else the device channel name or `Input N`.
    pub fn stream_input_labels(&self) -> Vec<(u16, String)> {
        let Some(o) = self.open_stream() else {
            return Vec::new();
        };
        let device_names = self.input_channel_names();
        let captured = &stream_order(&o.config, &o.config.input_channels);
        let pairs = self
            .daemon()
            .map(|s| s.pairs.as_slice())
            .unwrap_or_default();
        // A pair the Inputs list draws as one row: both sides captured.
        let side_of_pair = |c: u16| {
            pairs.iter().find_map(|p| {
                let name = p.name.as_deref()?;
                if !(captured.contains(&p.left) && captured.contains(&p.right)) {
                    return None;
                }
                (p.left == c || p.right == c)
                    .then(|| ac2_scene::meter::pair_side_name(name, p.right == c))
            })
        };
        captured
            .iter()
            .map(|&c| {
                if let Some(n) = self.remote_input_name(c) {
                    return (c, n);
                }
                if let Some(n) = side_of_pair(c) {
                    return (c, n);
                }
                let mic = self.input_setup(c).mic().map(str::to_owned);
                if mic.is_none() && o.spare_ports.iter().any(|s| s.input == c) {
                    return (c, ac2_scene::meter::spare_input_name(c));
                }
                let dev = device_names
                    .as_ref()
                    .and_then(|n| n.get(usize::from(c)).cloned());
                (
                    c,
                    ac2_scene::meter::input_name(c, mic.as_deref(), dev.as_deref()),
                )
            })
            .collect()
    }

    /// The open input device's channel names, as the backend reports them.
    fn input_channel_names(&self) -> Option<Vec<String>> {
        let o = self.open_stream()?;
        self.rig
            .devices
            .iter()
            .flatten()
            .filter(|b| b.kind == o.backend)
            .flat_map(|b| &b.devices)
            .find(|d| d.id == o.input_device)
            .and_then(|d| d.input.as_ref())
            .and_then(|i| i.channel_names.clone())
    }

    /// The name of input `c` of the open device, captured or not: its mic, else the
    /// device's channel name; `None` when it has neither. An output source is its output.
    pub fn input_own_name(&self, c: u16) -> Option<String> {
        if let Some(n) = self.remote_input_name(c) {
            return Some(n);
        }
        if let Some(n) = ac2_proto::model::output_source(c) {
            return Some(ac2_scene::meter::output_source_name(n));
        }
        let mic = self.input_setup(c).mic().map(str::to_owned);
        let dev = self
            .input_channel_names()
            .and_then(|n| n.get(usize::from(c)).cloned());
        [mic, dev]
            .into_iter()
            .flatten()
            .map(|s| s.trim().to_owned())
            .find(|s| !s.is_empty())
    }
    /// `m` reads an input of a rig stated to share this rig's clock, and none of this rig's
    /// outputs: against an output its own drift counts.
    pub fn reads_shared_clock_rig(&self, m: &Measurement) -> bool {
        use ac2_proto::model::MeasKind;
        let with = |r: u16, ms: &[u16]| [&[r], ms].concat();
        let inputs = match &m.config.kind {
            MeasKind::Spectrum { config } => vec![config.input],
            MeasKind::Rta { config } => vec![config.input],
            MeasKind::Spl { config } => vec![config.input],
            MeasKind::Transfer { config } => {
                vec![config.reference_input, config.measurement_input]
            }
            MeasKind::Sweep { config } => with(config.reference_input, &config.measurement_inputs),
            MeasKind::LevelSteps { config } => {
                with(config.reference_input, &config.measurement_inputs)
            }
            MeasKind::Dynamics { config } => {
                with(config.reference_input, &config.measurement_inputs)
            }
            MeasKind::Math { .. } => Vec::new(),
        };
        let (Some(open), Some(d)) = (self.open_stream(), self.daemon()) else {
            return false;
        };
        if inputs
            .iter()
            .any(|&c| ac2_proto::model::output_source(c).is_some())
        {
            return false;
        }
        inputs
            .iter()
            .filter_map(|&c| ac2_proto::model::remote_slot(c))
            .filter_map(|s| open.config.remote_inputs.iter().find(|r| r.slot == s))
            .any(|r| {
                d.remote
                    .peers
                    .iter()
                    .any(|p| p.rig == r.rig && p.shared_clock)
            })
    }

    /// The inputs `m` measures, by name, as a plot's caption names them: the reference to
    /// the measured (`Loop return → Room mic`), or the one input.
    pub fn meas_inputs_text(&self, m: &Measurement) -> String {
        use ac2_proto::model::MeasKind;
        let name = |c: u16| {
            self.input_own_name(c)
                .unwrap_or_else(|| ac2_scene::meter::input_name(c, None, None))
        };
        match &m.config.kind {
            MeasKind::Spectrum { config } => name(config.input),
            MeasKind::Rta { config } => name(config.input),
            MeasKind::Spl { config } => name(config.input),
            MeasKind::Transfer { config } => ac2_scene::caption::inputs(
                Some(&name(config.reference_input)),
                &[name(config.measurement_input)],
            ),
            MeasKind::Sweep { config } => ac2_scene::caption::inputs(
                Some(&name(config.reference_input)),
                &config
                    .measurement_inputs
                    .iter()
                    .map(|&c| name(c))
                    .collect::<Vec<_>>(),
            ),
            MeasKind::LevelSteps { config } => ac2_scene::caption::inputs(
                Some(&name(config.reference_input)),
                &config
                    .measurement_inputs
                    .iter()
                    .map(|&c| name(c))
                    .collect::<Vec<_>>(),
            ),
            MeasKind::Dynamics { config } => ac2_scene::caption::inputs(
                Some(&name(config.reference_input)),
                &config
                    .measurement_inputs
                    .iter()
                    .map(|&c| name(c))
                    .collect::<Vec<_>>(),
            ),
            MeasKind::Math { .. } => String::new(),
        }
    }
}
