//! Loopback detection: the burst that finds which input the stimulus returns on.

use super::*;

impl StreamDialog {
    // ----- loopback detection --------------------------------------------------------------

    /// The stimulus output, if one is marked (the lowest).
    pub fn stimulus_output(&self) -> Option<u16> {
        self.outputs
            .iter()
            .filter(|o| o.stimulus && o.channel < self.out_count)
            .map(|o| o.channel)
            .min()
    }

    /// The loopback Enter opens: the reference input, on the output its cable is known to
    /// come from (the open stream's or a detection's) while that output stays in the stream,
    /// else on the lowest stimulus output.
    pub(super) fn loopback_route(&self) -> Option<LoopbackRoute> {
        let input = self
            .inputs
            .iter()
            .find(|r| r.reference && r.in_stream)?
            .channel;
        let first = self.stimulus_output()?;
        let output = self.kept_output(input).unwrap_or(first);
        Some(LoopbackRoute { output, input })
    }

    /// The output the loopback cable into `input` is known to come from, while it stays in
    /// the stream.
    fn kept_output(&self, input: u16) -> Option<u16> {
        self.kept_loopback
            .filter(|l| l.input == input && l.output < self.out_count)
            .map(|l| l.output)
    }

    /// D: opens the confirmation (the burst plays only after the level is typed and Enter).
    /// The level field starts with the stimulus level the operator typed, if any; there is
    /// no default level.
    pub fn detect_start(&mut self, typed: Option<Dbfs>) -> Result<(), String> {
        self.finish_edit();
        if self.detecting() {
            return Err("the loopback detection is still playing; wait for its result".into());
        }
        if self
            .backend_info()
            .is_none_or(|b| b.availability != Availability::Available)
            || self.device_info().is_none()
        {
            return Err("pick an available device first".into());
        }
        let Some(output) = self.stimulus_output() else {
            return Err(
                "Pick the stimulus output first: S on the output that feeds your speakers and \
                 the loopback"
                    .into(),
            );
        };
        if self.inputs.is_empty() {
            return Err("this device has no inputs to listen on".into());
        }
        if self.output_info().is_none() {
            return Err("choose an output device first (Audio I/O page)".into());
        }
        self.detect = Some(DetectPanel {
            output,
            level: typed
                .map(|l| format::fixed(l.0, 1).replace(format::MINUS, "-"))
                .unwrap_or_default(),
            phase: DetectPhase::Confirm,
            error: None,
        });
        self.edit = Some(Edit::DetectLevel);
        Ok(())
    }

    /// Closes the confirmation without playing anything.
    pub fn detect_cancel(&mut self) {
        if self
            .detect
            .as_ref()
            .is_some_and(|d| d.phase != DetectPhase::Running)
        {
            self.detect = None;
        }
        if self.edit == Some(Edit::DetectLevel) {
            self.edit = None;
        }
    }

    /// Enter on the confirmation: the detection to run, or why not.
    pub fn detect_confirm(&mut self, ceiling: Option<Dbfs>) -> Option<DetectRequest> {
        let backend = self.backend_kind()?;
        let device = self.device_info()?.id.clone();
        let output_device = self.output_info()?.id.clone();
        let d = self.detect.as_mut()?;
        if d.phase != DetectPhase::Confirm {
            return None;
        }
        let level = match ac2_scene::unit_text::in_field::<ac2_scene::unit_text::LevelDbfs>(
            &d.level, "dbfs",
        )
        .map(|l| l.0.0)
        .map_err(String::from)
        {
            Err(_) if d.level.trim().is_empty() => {
                d.error = Some(
                    "type the burst level in dBFS (e.g. -30): there is no default level".into(),
                );
                return None;
            }
            Err(e) => {
                d.error = Some(e);
                return None;
            }
            Ok(v) => v,
        };
        if level > 0.0 {
            d.error = Some("the level must be at or below 0 dBFS".into());
            return None;
        }
        if let Some(c) = ceiling
            && level > c.0
        {
            d.error = Some(ac2_scene::stim_rows::above_max(c));
            return None;
        }
        d.phase = DetectPhase::Running;
        d.error = None;
        self.edit = None;
        Some(DetectRequest {
            backend,
            device,
            output_device,
            output: d.output,
            level: Dbfs(level),
        })
    }

    /// The daemon's answer: the loopback input becomes the Reference.
    pub fn detect_result(&mut self, r: Result<LoopbackDetection, String>) {
        let device = self.device_info().map(|x| x.id.clone());
        let output_device = self.output_info().map(|x| x.id.clone());
        let Some(d) = self.detect.as_mut() else {
            return;
        };
        match r {
            Err(e) => {
                d.phase = DetectPhase::Confirm;
                d.error = Some(e);
                self.edit = Some(Edit::DetectLevel);
            }
            Ok(det) => {
                let same = device.as_ref() == Some(&det.input_device)
                    && output_device.as_ref() == Some(&det.output_device);
                let found = det.loopback.filter(|_| same);
                let output = d.output;
                d.phase = DetectPhase::Done(Box::new(det.clone()));
                if let Some(input) = found
                    && let Some(i) = self.inputs.iter().position(|r| r.channel == input)
                {
                    for r in &mut self.inputs {
                        r.reference = false;
                    }
                    let row = &mut self.inputs[i];
                    row.reference = true;
                    row.in_stream = true;
                    // The loopback carries the stimulus back, not a mic.
                    if row.is_mic() {
                        row.kind = InputKind::Line;
                    }
                    self.focus = Row::Input(i);
                    self.kept_loopback = Some(LoopbackRoute { output, input });
                }
            }
        }
    }

    /// The result in plain words.
    pub fn detect_text(&self) -> Option<String> {
        let d = self.detect.as_ref()?;
        let out = self
            .outputs
            .iter()
            .find(|o| o.channel == d.output)
            .map_or_else(|| output_name(d.output, None), OutputRow::label);
        Some(match &d.phase {
            DetectPhase::Confirm => format!(
                "Detect loopback: plays a 0.5 s noise burst on output {} ({out}) at the level \
                 you type, then finds the input it returns on.",
                d.output + 1
            ),
            DetectPhase::Running => {
                format!("Playing the burst on output {} ({out})…", d.output + 1)
            }
            DetectPhase::Done(det) => {
                let name = |input: u16| {
                    self.inputs
                        .iter()
                        .find(|r| r.channel == input)
                        .map_or_else(|| input_name(input, None, None), InputRow::label)
                };
                match (det.loopback, det.ranked.first()) {
                    (Some(i), Some(best)) => format!(
                        "Loopback found on input {} ({}): {}, correlation {} — set as Reference.",
                        i + 1,
                        name(i),
                        format::ms(best.delay.0, 2),
                        format::fixed(best.correlation.abs(), 3)
                    ),
                    (None, Some(best)) => format!(
                        "No loopback found: the best match, input {} ({}), correlates only {}. \
                         Check the cable from output {} or raise the level.",
                        best.input + 1,
                        name(best.input),
                        format::fixed(best.correlation.abs(), 2),
                        d.output + 1
                    ),
                    _ => "No inputs answered.".into(),
                }
            }
        })
    }

    /// The default reference as its loopback pair, in words: which input the stimulus output
    /// returns on, and whether that is the open stream's already.
    pub fn reference_text(&self) -> String {
        let input = self.inputs.iter().find(|r| r.reference);
        let route = self.loopback_route();
        let output = route.and_then(|l| self.outputs.iter().find(|r| r.channel == l.output));
        match (input, output) {
            (Some(i), Some(o)) => {
                let now = self.is_open_output()
                    && self.open.as_ref().and_then(|s| s.config.loopback) == route;
                format!(
                    "{} (input {}) is the reference: it records what {} (output {}) plays.{}",
                    i.label(),
                    i.channel + 1,
                    o.label(),
                    o.channel + 1,
                    if now {
                        ""
                    } else {
                        " Applies when the audio I/O opens."
                    }
                )
            }
            // S no longer moves a loopback that is known: only R or a detection does.
            (Some(i), None) => match self.kept_output(i.channel) {
                Some(o) => format!(
                    "{} (input {}) is the reference, on the loopback from output {}: S on a \
                     stimulus output opens it. If the cable moved, R off and on, or D.",
                    i.label(),
                    i.channel + 1,
                    o + 1,
                ),
                None => format!(
                    "{} (input {}) is the reference: S on the output its loopback cable comes \
                     from.",
                    i.label(),
                    i.channel + 1,
                ),
            },
            (None, _) => "No reference: spectrum, RTA and SPL need none. For transfers and \
                          sweeps, R on the input the loopback cable returns on, or D finds it."
                .to_owned(),
        }
    }
}

/// Under the reference: why it matters, as the one choice on the page that is not obvious.
pub const REFERENCE_HELP: &str = "The reference is a copy of the stimulus fed straight back to \
     an input (a loopback cable or a console send). Transfer measurements compare each mic \
     against it; spectrum, RTA and SPL meters do not need one.";
