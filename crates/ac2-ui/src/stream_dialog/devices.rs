//! Backend and device choice: the device lists, the output device, rows and remembered roles.

use super::*;

impl StreamDialog {
    // ----- backend and device ------------------------------------------------------------

    /// Fills the backends from `stream.devices` and selects one: the open stream's, else
    /// the first usable real one, else the first usable (a daemon started on the simulated
    /// rig offers only that).
    pub fn set_backends(&mut self, list: Vec<BackendInfo>, prefs: RigPrefs<'_>) {
        let usable =
            |b: &BackendInfo| b.availability == Availability::Available && !b.devices.is_empty();
        // A fresh answer to the dialog's own ask (it shows the cached list at once) that
        // still lists the chosen devices as they were says nothing new about their
        // channels: the rows keep what the operator has ticked meanwhile.
        if let Some((backend, device, out_device)) = self.same_devices_in(&list)
            && usable(&list[backend])
        {
            self.backends = Some(list);
            self.backend = backend;
            self.device = device;
            self.out_device = out_device;
            return;
        }
        let open = self
            .open
            .as_ref()
            .and_then(|o| list.iter().position(|b| b.kind == o.backend && usable(b)));
        self.backend = open
            .or_else(|| {
                list.iter()
                    .position(|b| usable(b) && b.kind != BackendKind::Fake)
            })
            .or_else(|| list.iter().position(usable))
            .unwrap_or(0);
        self.backends = Some(list);
        self.device = self
            .open
            .as_ref()
            .and_then(|o| {
                self.backend_info()?
                    .devices
                    .iter()
                    .position(|d| d.id == o.input_device)
            })
            .or_else(|| self.input_choices().first().copied())
            .unwrap_or(0);
        self.load_device(prefs);
        // The channel rows are new: the focus belongs on one that exists.
        self.keep_focus();
    }

    /// Where `list` holds the chosen input and output devices exactly as listed now:
    /// (backend, input device, output device) in `list`.
    fn same_devices_in(&self, list: &[BackendInfo]) -> Option<(usize, usize, OutputDevice)> {
        let kind = self.backend_kind()?;
        let input = self.device_info()?;
        let backend = list.iter().position(|b| b.kind == kind)?;
        let devices = &list[backend].devices;
        let device = devices.iter().position(|d| d == input)?;
        let out_device = match self.out_device {
            OutputDevice::SameAsInput => OutputDevice::SameAsInput,
            OutputDevice::Other(_) => {
                let output = self.output_info()?;
                OutputDevice::Other(devices.iter().position(|d| d == output)?)
            }
        };
        Some((backend, device, out_device))
    }

    pub fn backend_info(&self) -> Option<&BackendInfo> {
        self.backends.as_ref()?.get(self.backend)
    }

    pub fn device_info(&self) -> Option<&DeviceInfo> {
        self.backend_info()?.devices.get(self.device)
    }

    /// The device the stream plays on, if it has outputs.
    pub fn output_info(&self) -> Option<&DeviceInfo> {
        let d = match self.out_device {
            OutputDevice::SameAsInput => self.device_info(),
            OutputDevice::Other(i) => self.backend_info()?.devices.get(i),
        }?;
        d.output.is_some().then_some(d)
    }

    /// The input device choices: devices with inputs, in listed order (an output-only
    /// endpoint has nothing to capture).
    fn input_choices(&self) -> Vec<usize> {
        self.backend_info().map_or_else(Vec::new, |b| {
            (0..b.devices.len())
                .filter(|&i| b.devices[i].input.is_some())
                .collect()
        })
    }

    /// How many input and output device choices there are.
    pub fn device_counts(&self) -> (usize, usize) {
        (self.input_choices().len(), self.output_choices().len())
    }

    /// The chosen input device's place among the input choices.
    pub fn input_position(&self) -> usize {
        self.input_choices()
            .iter()
            .position(|&i| i == self.device)
            .unwrap_or(0)
    }

    /// The chosen output device's place among the output choices.
    pub fn output_position(&self) -> usize {
        self.output_choices()
            .iter()
            .position(|c| *c == self.out_device)
            .unwrap_or(0)
    }

    /// The output device choices: the input device when it has outputs, then every other
    /// device with outputs.
    pub fn output_choices(&self) -> Vec<OutputDevice> {
        let Some(b) = self.backend_info() else {
            return Vec::new();
        };
        let mut v = Vec::new();
        if self.device_info().is_some_and(|d| d.output.is_some()) {
            v.push(OutputDevice::SameAsInput);
        }
        v.extend(
            (0..b.devices.len())
                .filter(|&i| i != self.device && b.devices[i].output.is_some())
                .map(OutputDevice::Other),
        );
        v
    }

    /// The output device of a device never used before: itself when it has outputs, else
    /// the system's default output, else the first device with outputs.
    fn default_output(&self) -> OutputDevice {
        let Some(b) = self.backend_info() else {
            return OutputDevice::SameAsInput;
        };
        if self.device_info().is_some_and(|d| d.output.is_some()) {
            return OutputDevice::SameAsInput;
        }
        let other = |default: bool| {
            (0..b.devices.len()).find(|&i| {
                i != self.device
                    && b.devices[i]
                        .output
                        .as_ref()
                        .is_some_and(|o| !default || o.system_default)
            })
        };
        other(true)
            .or_else(|| other(false))
            .map_or(OutputDevice::SameAsInput, OutputDevice::Other)
    }

    /// The output device named `id`, when it is listed with outputs.
    fn output_by_id(&self, id: &DeviceId) -> Option<OutputDevice> {
        if self.device_info().is_some_and(|d| &d.id == id) {
            return Some(OutputDevice::SameAsInput);
        }
        self.output_choices().into_iter().find(|c| match c {
            OutputDevice::Other(i) => self
                .backend_info()
                .and_then(|b| b.devices.get(*i))
                .is_some_and(|d| &d.id == id),
            OutputDevice::SameAsInput => false,
        })
    }

    /// The open stream plays on the chosen output device.
    pub fn is_open_output(&self) -> bool {
        match (&self.open, self.output_info()) {
            (Some(o), Some(d)) => self.is_open_device() && o.output_device == d.id,
            _ => false,
        }
    }

    /// The chosen backend kind.
    pub fn backend_kind(&self) -> Option<BackendKind> {
        self.backend_info().map(|b| b.kind)
    }

    /// The open stream runs on the chosen device.
    pub fn is_open_device(&self) -> bool {
        match (&self.open, self.backend_kind(), self.device_info()) {
            (Some(o), Some(k), Some(d)) => o.backend == k && o.input_device == d.id,
            _ => false,
        }
    }

    /// The device whose driver settings P opens: an ASIO driver's own control panel
    /// (rate, buffer size, clock source, routing), or Audio MIDI Setup for a Core Audio
    /// device (rate, format, clock source). Other backends have none.
    pub fn panel_target(&self) -> Option<(BackendKind, DeviceId)> {
        let k = self.backend_kind()?;
        matches!(k, BackendKind::Asio | BackendKind::CoreAudio).then_some(())?;
        Some((k, self.device_info()?.id.clone()))
    }

    /// The chosen device's clock sources, the one in use marked; ASIO devices only.
    pub fn clock_sources_text(&self) -> Option<String> {
        ac2_scene::audio::clock_sources_text(&self.device_info()?.clock_sources)
    }

    /// The open stream, if the dialog opened over one.
    pub fn open_stream(&self) -> Option<&OpenStream> {
        self.open.as_ref()
    }

    /// A note when input and output of the chosen device are not known to share a clock:
    /// the open stream plays on another device than it captures from, or the device's
    /// directions are separate endpoints. Measurements on the loopback reference are
    /// unaffected; the drift is measured once ac2 plays noise or programme
    /// (`docs/design/multi-device.md`).
    pub fn clock_note(&self) -> Option<String> {
        const CHECKED: &str =
            "the loopback monitor measures their drift while ac2 plays noise or programme";
        if self.is_open_device() {
            let o = self.open.as_ref()?;
            return (o.input_device != o.output_device || o.clock == ClockRelation::Unknown).then(
                || {
                    format!(
                        "Output plays on {}, another device than the input: the two may run on \
                         different clocks; {CHECKED}.",
                        o.output_device.0
                    )
                },
            );
        }
        let d = self.device_info()?;
        if let Some(out) = self.output_info()
            && out.id != d.id
        {
            return Some(format!(
                "Output plays on {}, another device than the input: the two may run on \
                 different clocks; {CHECKED}.",
                out.name
            ));
        }
        (d.duplex_clock == ClockRelation::Unknown && d.output.is_some()).then(|| {
            format!(
                "Input and output of this device are separate endpoints and may run on \
                 different clocks; {CHECKED}."
            )
        })
    }

    /// Where meters come from for the chosen device: a capture-only preview, unless the
    /// open stream already captures it (its `stream/levels` are shown then) or a
    /// loopback detection holds the device.
    pub fn preview_target(&self) -> Option<(BackendKind, DeviceId)> {
        if self.is_open_device() || self.detecting() {
            return None;
        }
        let b = self.backend_info()?;
        if b.availability != Availability::Available {
            return None;
        }
        let d = self.device_info()?;
        d.input.as_ref()?;
        Some((b.kind, d.id.clone()))
    }

    /// Builds the rows of the chosen device and applies its remembered roles: the
    /// preferences, else the open stream (on this device), else defaults.
    fn load_device(&mut self, prefs: RigPrefs<'_>) {
        self.detect = None;
        self.notice = None;
        self.error = None;
        self.preview_error = None;
        self.edit = None;
        let Some(d) = self.device_info().cloned() else {
            self.inputs.clear();
            self.default_inputs.clear();
            self.outputs.clear();
            self.out_count = 0;
            return;
        };
        let names = |dir: Option<&ac2_proto::model::DirectionInfo>, ch: u16| {
            dir.and_then(|x| x.channel_names.as_ref())
                .and_then(|n| n.get(usize::from(ch)).cloned())
        };
        let n_in = d.input.as_ref().map_or(0, |i| i.max_channels);
        self.pair_pick = None;
        let marked = prefs.default_inputs_for(&d.id.0).unwrap_or_default();
        self.default_inputs = marked.iter().copied().collect();
        self.inputs = (0..n_in)
            .map(|channel| InputRow {
                channel,
                device_name: names(d.input.as_ref(), channel),
                in_stream: false,
                reference: false,
                kind: InputKind::Line,
            })
            .collect();
        let kind = self.backend_kind().unwrap_or(BackendKind::Fake);
        let key = UiPrefs::device_key(kind, &d.id.0);
        let known = prefs.roles_for(&key);
        let remembered = self.roles_of_open_stream(known).or_else(|| known.cloned());
        self.out_device = remembered
            .as_ref()
            .and_then(|r| r.output_device.as_ref())
            .and_then(|id| self.output_by_id(&DeviceId(id.clone())))
            .unwrap_or_else(|| self.default_output());
        self.load_outputs();
        let n_out = self.outputs.len() as u16;
        let mut roles = remembered.unwrap_or_else(|| default_roles(kind, n_in, n_out));
        // An S mark on open audio counts at once, without the Enter that remembers the roles:
        // the marks are where a new measurement plays now.
        if self.is_open_output()
            && let Some(now) = (self.output_info())
                .and_then(|d| prefs.default_outputs_for(&d.id.0))
                .or_else(|| {
                    let o = self.open.as_ref()?;
                    Some(o.config.stimulus_outputs.as_slice()).filter(|v| !v.is_empty())
                })
        {
            roles.stimulus = now.to_vec();
        }
        self.spares = 0;
        self.add_spare_rows(roles.spare_inputs.min(self.max_spares()), false);
        self.apply_roles(&roles);
        if !self.is_open_device() {
            self.rate.clear();
            self.buffer.clear();
        }
    }

    /// The output rows of the chosen output device, none ticked.
    fn load_outputs(&mut self) {
        let dir = self.output_info().and_then(|d| d.output.clone());
        let n_out = dir.as_ref().map_or(0, |o| o.max_channels);
        self.outputs = (0..n_out)
            .map(|channel| OutputRow {
                channel,
                device_name: dir
                    .as_ref()
                    .and_then(|x| x.channel_names.as_ref())
                    .and_then(|n| n.get(usize::from(channel)).cloned()),
                rig_label: rig_label(&self.labels, channel),
                stimulus: false,
                kept_source: false,
            })
            .collect();
        self.load_sources();
        self.kept_loopback = (self.open.as_ref())
            .filter(|_| self.is_open_output())
            .and_then(|o| o.config.loopback);
    }

    /// The output count the kept sources need: one past the highest.
    fn top_source(&self) -> u16 {
        self.outputs
            .iter()
            .filter(|o| o.kept_source)
            .map(|o| o.channel + 1)
            .max()
            .unwrap_or(0)
    }

    /// The outputs the open stream captures as sources.
    fn open_sources(&self) -> Vec<u16> {
        self.open
            .iter()
            .flat_map(|o| &o.config.input_channels)
            .filter_map(|&c| ac2_proto::model::output_source(c))
            .collect()
    }

    /// Marks the sources of the open stream that no stimulus mark opened, on the rows of its
    /// own output device. One opened as a stimulus output is a source by that mark alone, so
    /// it ends with the mark, also when the page was closed in between.
    fn load_sources(&mut self) {
        let kept: Vec<u16> = match (&self.open, self.is_open_output()) {
            (Some(o), true) => self
                .open_sources()
                .into_iter()
                .filter(|n| !o.config.stimulus_outputs.contains(n))
                .collect(),
            _ => Vec::new(),
        };
        for o in &mut self.outputs {
            o.kept_source = kept.contains(&o.channel);
        }
    }

    /// The chosen devices can give an output as a source: that takes the capture's sample
    /// index, which only one callback for both directions gives.
    fn gives_sources(&self) -> bool {
        let clock = match (&self.open, self.device_info(), self.output_info()) {
            (Some(o), ..) if self.is_open_output() => o.clock,
            (_, Some(d), Some(out)) if out.id == d.id => d.duplex_clock,
            _ => ClockRelation::Unknown,
        };
        clock == ClockRelation::SingleCallback
    }

    /// The outputs Enter opens as sources: the stimulus outputs and the kept ones.
    pub fn sources(&self) -> Vec<u16> {
        if !self.gives_sources() {
            return Vec::new();
        }
        self.outputs
            .iter()
            .filter(|o| (o.stimulus || o.kept_source) && o.channel < self.out_count)
            .map(|o| o.channel)
            .collect()
    }

    /// Which outputs Enter makes sources of the open stream and which stop being one, with
    /// the running ones of `meas` that read those.
    pub fn sources_note(&self, meas: &[&Measurement]) -> Option<String> {
        self.open.as_ref()?;
        self.output_info()?;
        let (now, then) = (self.open_sources(), self.sources());
        let less = |a: &[u16], b: &[u16]| -> Vec<u16> {
            a.iter().copied().filter(|c| !b.contains(c)).collect()
        };
        let ends = less(&now, &then);
        let readers: Vec<&str> = meas
            .iter()
            .filter(|m| {
                m.running
                    && ac2_scene::remote_inputs::meas_channels(&m.config.kind)
                        .into_iter()
                        .filter_map(ac2_proto::model::output_source)
                        .any(|n| ends.contains(&n))
            })
            .map(|m| m.config.name.as_str())
            .collect();
        ac2_scene::stim_rows::sources_note(&less(&then, &now), &ends, &readers)
    }

    /// That the stimulus outputs cannot be sources on this device, when they cannot.
    pub fn stimulus_only_note(&self) -> Option<String> {
        self.output_info()?;
        let marked: Vec<u16> = self
            .outputs
            .iter()
            .filter(|o| o.stimulus)
            .map(|o| o.channel)
            .collect();
        (!marked.is_empty() && !self.gives_sources())
            .then(|| ac2_scene::stim_rows::stimulus_only(&marked))
    }

    /// The *stimulus* chip of output `channel`'s row, as its hover says it.
    pub fn stimulus_tip(&self, channel: u16) -> String {
        if self.gives_sources() {
            format!(
                "S: new measurements play here; one can read it as {}",
                ac2_scene::meter::output_source_name(channel)
            )
        } else {
            "S: new measurements play here; opened for the stimulus".into()
        }
    }

    /// Another output device was chosen: its rows, with the stimulus outputs marked for
    /// it (none on a device never used) and the stream's output count clamped to it.
    fn change_output(&mut self, to: OutputDevice, prefs: RigPrefs<'_>) {
        self.out_device = to;
        self.detect = None;
        self.notice = None;
        self.error = None;
        self.load_outputs();
        let n_out = self.outputs.len() as u16;
        let stimulus: Vec<u16> = self
            .output_info()
            .and_then(|d| prefs.default_outputs_for(&d.id.0))
            .unwrap_or_default()
            .iter()
            .copied()
            .filter(|c| *c < n_out)
            .collect();
        let top_stim = stimulus.iter().map(|s| s + 1).max().unwrap_or(0);
        let wanted = if self.out_count == 0 {
            n_out.min(2)
        } else {
            self.out_count
        };
        self.out_count = wanted.max(top_stim).max(self.top_source()).min(n_out);
        for o in &mut self.outputs {
            o.stimulus = stimulus.contains(&o.channel);
        }
    }

    /// The device's roles as the stream open on it has them. What a stream does not carry,
    /// its stimulus outputs and the kind of an input nobody declared, is as `known`, the
    /// roles remembered for the device.
    fn roles_of_open_stream(&self, known: Option<&DeviceRoles>) -> Option<DeviceRoles> {
        if !self.is_open_device() {
            return None;
        }
        let open = self.open.as_ref()?;
        let c = &open.config;
        let declared: Vec<&InputSetup> = self
            .setup
            .iter()
            .filter(|s| c.input_channels.contains(&s.channel))
            .collect();
        let mut mic_names = known.map(|k| k.mic_names.clone()).unwrap_or_default();
        mic_names.extend(
            declared
                .iter()
                .filter_map(|s| Some((s.channel, s.mic()?.to_owned()))),
        );
        let reference = c.loopback.map(|l| l.input);
        Some(DeviceRoles {
            inputs: c.input_channels.clone(),
            spare_inputs: c.spare_inputs,
            outputs: c.output_channels,
            reference,
            mics: declared
                .iter()
                .filter(|s| matches!(s.kind, InputKind::Mic { .. }))
                .map(|s| s.channel)
                .filter(|m| Some(*m) != reference)
                .collect(),
            stimulus: known.map_or_else(
                || c.loopback.map(|l| vec![l.output]).unwrap_or_default(),
                |k| k.stimulus.clone(),
            ),
            mic_names,
            kinds: known
                .into_iter()
                .flat_map(|k| k.kinds.clone())
                .chain(declared.iter().map(|s| (s.channel, KindPref::of(&s.kind))))
                .collect(),
            pairs: self.setup_pairs.clone(),
            output_device: (open.output_device != open.input_device)
                .then(|| open.output_device.0.clone()),
        })
    }

    /// The remembered roles onto the rows. A row's kind is the remembered one (a mic gets
    /// its name back and the daemon's curve for it); the reference is a line input unless
    /// remembered digital. A pair whose rows are not both in the stream is dropped.
    fn apply_roles(&mut self, r: &DeviceRoles) {
        self.mic_names = r.mic_names.clone();
        for row in &mut self.inputs {
            let c = row.channel;
            row.in_stream = r.inputs.contains(&c) || r.reference == Some(c) || r.mics.contains(&c);
            row.reference = r.reference == Some(c);
            let mut kind = r.kind_of(c);
            if row.reference && kind == KindPref::Mic {
                kind = KindPref::Line;
            }
            row.kind = kind_of(kind, r.mic_names.get(&c).map(String::as_str));
        }
        let curves: Vec<Option<CurveChoice>> = self
            .inputs
            .iter()
            .map(|r| r.mic().map(|m| self.setup_curve(r.channel, m)))
            .collect();
        for (row, c) in self.inputs.iter_mut().zip(curves) {
            if let (InputKind::Mic { curve, .. }, Some(c)) = (&mut row.kind, c) {
                *curve = c;
            }
        }
        // A pair is two inputs of one kind, both in the stream; the prefs file may have
        // been edited by hand, so a pair that is not that is dropped here.
        let pairable = |c: u16| {
            self.inputs
                .iter()
                .find(|row| row.channel == c && row.in_stream)
                .map(|row| row.kind_pref())
        };
        self.pairs = r
            .pairs
            .iter()
            .filter(|p| pairable(p.left).is_some_and(|k| pairable(p.right) == Some(k)))
            .cloned()
            .collect();
        self.pairs.sort_by_key(|p| p.left);
        let n_out = self.outputs.len() as u16;
        let top_stim = r.stimulus.iter().map(|s| s + 1).max().unwrap_or(0);
        self.out_count = r.outputs.max(top_stim).max(self.top_source()).min(n_out);
        for o in &mut self.outputs {
            o.stimulus = r.stimulus.contains(&o.channel) && o.channel < self.out_count;
        }
    }

    /// ←/→ on the backend or device row: the next or previous one, stopping at the ends like
    /// every dialog stepper (an end press changes nothing, so the device is not reloaded).
    pub fn cycle(&mut self, d: i32, prefs: RigPrefs<'_>) {
        let step = |i: usize, n: usize| (i as i64 + i64::from(d)).clamp(0, n as i64 - 1) as usize;
        match self.focus {
            Row::Backend => {
                let n = self.backends.as_ref().map_or(0, Vec::len);
                if n > 0 && step(self.backend, n) != self.backend {
                    self.backend = step(self.backend, n);
                    self.device = 0;
                    self.load_device(prefs);
                }
            }
            Row::Device => {
                let choices = self.input_choices();
                let at = self.input_position();
                if let Some(&next) = choices.get(step(at, choices.len().max(1)))
                    && next != self.device
                {
                    self.device = next;
                    self.load_device(prefs);
                }
            }
            Row::OutputDevice => {
                let choices = self.output_choices();
                let at = self.output_position();
                if let Some(&next) = choices.get(step(at, choices.len().max(1)))
                    && next != self.out_device
                {
                    self.change_output(next, prefs);
                }
            }
            Row::Spares => {
                let n = (i32::from(self.spares) + d).clamp(0, i32::from(self.max_spares()));
                self.set_spares(n as u16);
            }
            _ => {}
        }
    }

    // ----- spare inputs --------------------------------------------------------------------

    /// The chosen device's physical inputs: spare inputs are numbered from here.
    pub fn physical_inputs(&self) -> u16 {
        self.device_info()
            .and_then(|d| d.input.as_ref())
            .map_or(0, |i| i.max_channels)
    }

    /// Spare inputs the chosen device opens; zero on every backend but JACK.
    pub fn max_spares(&self) -> u16 {
        self.device_info()
            .and_then(|d| d.input.as_ref())
            .map_or(0, |i| i.spare_channels)
    }

    /// The graph port of spare input `channel` in the open stream, when this device's
    /// stream has it open.
    pub fn spare_port(&self, channel: u16) -> Option<&str> {
        if !self.is_open_device() {
            return None;
        }
        self.open
            .as_ref()?
            .spare_ports
            .iter()
            .find(|p| p.input == channel)
            .map(|p| p.port.as_str())
    }

    /// The spare inputs row beside its count: which inputs they are and how they are fed.
    pub fn spares_text(&self) -> String {
        let max = self.max_spares();
        if self.spares == 0 {
            return format!(
                "none · ← → add up to {max} inputs that you connect other JACK sources to"
            );
        }
        let first = self.physical_inputs() + 1;
        let last = first + self.spares - 1;
        let which = if first == last {
            format!("input {first}")
        } else {
            format!("inputs {first}–{last}")
        };
        format!(
            "{which} · connect sources to them with your JACK tools (qjackctl, jack_connect); \
             a patchbay keeps them when JACK restarts"
        )
    }

    /// The stream opens `n` spare inputs: rows are added in the stream (a spare exists to
    /// be metered) or removed with their roles.
    pub fn set_spares(&mut self, n: u16) {
        self.notice = None;
        self.error = None;
        let n = n.min(self.max_spares());
        if n > self.spares {
            self.add_spare_rows(n - self.spares, true);
        } else {
            let first_gone = self.physical_inputs() + n;
            let gone: Vec<u16> = self
                .inputs
                .iter()
                .map(|r| r.channel)
                .filter(|&c| c >= first_gone)
                .collect();
            for c in gone {
                self.unpair(c);
                if self.pair_pick == Some(c) {
                    self.pair_pick = None;
                }
            }
            self.inputs.retain(|r| r.channel < first_gone);
            self.spares = n;
            self.keep_focus();
        }
    }

    /// Appends `n` spare input rows after the last one.
    fn add_spare_rows(&mut self, n: u16, in_stream: bool) {
        let first = self.physical_inputs() + self.spares;
        for channel in first..first + n {
            let device_name = Some(self.spare_port(channel).map_or_else(
                || ac2_scene::meter::spare_input_name(channel),
                str::to_owned,
            ));
            self.inputs.push(InputRow {
                channel,
                device_name,
                in_stream,
                reference: false,
                kind: InputKind::Line,
            });
        }
        self.spares += n;
    }
}
