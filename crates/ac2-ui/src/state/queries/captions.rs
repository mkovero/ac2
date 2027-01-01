//! Pane captions: the smoothing and mic-curve notes and the caption a pane's title carries.

use crate::state::*;

impl AppState {
    /// What a running transfer function's newest frame says about its average, read as
    /// `ac2 tf run` reads it ([`ac2_scene::settle::Average`]); `None` for any other
    /// measurement, a stopped one, or before its first frame.
    pub fn tf_settle(&self, m: &Measurement) -> Option<ac2_scene::settle::Average> {
        if !m.running || !m.config.kind.publishes_tf() {
            return None;
        }
        let stream = m.config.kind.stream()?;
        let f = self
            .rig
            .data
            .as_ref()?
            .latest
            .get(&Topic::Data { meas: m.id, stream })?;
        let ac2_proto::FrameData::Tf(x) = &f.frame.data else {
            return None;
        };
        let d = self.delay(m.id);
        let rev = d.map_or(m.config_rev, |d| d.rev.max(m.config_rev));
        let protection = f.frame.stamp.protection.0;
        Some(ac2_scene::settle::Average {
            filled: x.meta.filled,
            settling: x.meta.settling.is_some(),
            refused: protection & ac2_proto::frame::OperandStatus::REFUSING.0 != 0,
            current: f.frame.stamp.config_rev >= rev,
            stale: f.stale || f.broken,
            awaiting_pick: d.is_some_and(|d| d.awaiting_pick),
            old_part: !x.meta.stale.is_empty(),
        })
    }

    /// A pane's title caption: the selected stored trace with its smoothing when its curve
    /// is drawn there, else the smoothing of the pane's measurement — `smoothing 1/6 oct`,
    /// `slot 3 (Main L S3): smoothing off`, `Sweep 2: smoothing off`; a selected target
    /// curve is named alone; on a sweep pane the run it shows. Nothing for other curves
    /// smoothing does not apply to.
    pub fn smoothing_caption(&self, id: PaneId) -> Option<String> {
        let pane = self.layout.kind(id);
        if pane == PaneKind::Distortion {
            let t = SmoothTarget::Trace(self.shown_run(id)?.clone());
            return Some(format!("{}: {}", t.label(), t.caption()));
        }
        if !matches!(pane, PaneKind::Transfer | PaneKind::Spectrum) {
            return None;
        }
        let t = match self.caption_trace(id) {
            Some(t) => SmoothTarget::Trace(t.clone()),
            None => SmoothTarget::Meas(self.pane_meas(id)?.clone()),
        };
        if let SmoothTarget::Trace(_) = &t
            && t.kind() == Smoothable::No
        {
            return Some(t.label());
        }
        if !matches!(t.kind(), Smoothable::Transfer | Smoothable::Spectrum) {
            return None;
        }
        let c = t.caption();
        Some(match t {
            SmoothTarget::Trace(_) => format!("{}: {c}", t.label()),
            SmoothTarget::Meas(_) => c,
        })
    }

    /// The mic-curve note of a readout on `input` whose frame says the daemon applied a
    /// curve (`applied`) or not: `mic curve: MM1 34804 90°`, `mic curve off`,
    /// `no mic curve stored for MM1 34804` … (`ac2_scene::cal::curve_note`).
    pub fn curve_note(&self, input: u16, applied: bool) -> Option<String> {
        let s = self.daemon()?;
        ac2_scene::cal::curve_note(applied, &ac2_proto::cal::stream_input(s, input).curve)
    }

    /// The mic-curve part of pane `pane`'s title caption: the selected stored trace's curve
    /// when the pane draws it, else the shown measurement's (from its newest frame), else
    /// the shown sweep's.
    pub fn mic_curve_caption(&self, id: PaneId) -> Option<String> {
        use ac2_proto::topic::Topic;
        let pane = self.layout.kind(id);
        let stored =
            |t: &TraceMeta| ac2_scene::trace::curve_note(t.mic.as_ref(), t.mic_curve.as_deref());
        match pane {
            PaneKind::Transfer | PaneKind::Spectrum => {
                if let Some(t) = self.caption_trace(id) {
                    return stored(t);
                }
                let m = self.pane_meas(id)?;
                let stream = m.config.kind.stream()?;
                let applied = self
                    .rig
                    .data
                    .as_ref()
                    .and_then(|d| d.latest.get(&Topic::Data { meas: m.id, stream }))
                    .is_some_and(|f| match &f.frame.data {
                        ac2_proto::FrameData::Tf(x) => x.meta.mic_curve,
                        ac2_proto::FrameData::Spec(x) => x.meta.mic_curve,
                        ac2_proto::FrameData::Rta(x) => x.meta.mic_curve,
                        _ => false,
                    });
                meas_input(&m.config.kind).and_then(|i| self.curve_note(i, applied))
            }
            PaneKind::Distortion => self
                .pane_sweep(id)
                .and_then(|(d, _)| ac2_scene::trace::sweep_curve_note(&d.meta, d.sweep.as_ref())),
            PaneKind::Spl | PaneKind::Programme | PaneKind::Walk | PaneKind::Dynamics => None,
        }
    }

    /// The selected stored trace, when pane `id` (a transfer or spectrum pane) draws it: of
    /// the pane's group or compared into it, and shown. A title names only what its pane
    /// draws: a curve selected under another measurement, under Imported, or hidden would
    /// read as part of this plot.
    pub fn caption_trace(&self, id: PaneId) -> Option<&TraceMeta> {
        let kind = self.layout.kind(id);
        if !matches!(kind, PaneKind::Transfer | PaneKind::Spectrum) {
            return None;
        }
        let shown = self.pane_meas(id);
        // The IR view draws a stored trace only through its impulse response.
        if kind == PaneKind::Transfer && self.pane_modes(id).transfer.ir().is_some() {
            return self.stored_ir(Some(id)).map(|d| &d.meta);
        }
        self.selected_trace_meta().filter(|t| {
            SmoothTarget::Trace((*t).clone()).pane() == kind
                && (self.on_pane(kind, t, shown) || self.trace_compared_on(kind, t, id))
        })
    }

    /// The pane's title caption: smoothing and mic curve, `smoothing 1/6 oct · mic curve:
    /// MM1 34804 90°`.
    pub fn pane_caption(&self, id: PaneId) -> Option<String> {
        self.pane_caption_variants(id).into_iter().next()
    }

    /// The pane's title caption from the longest to the shortest, for a narrow title: all
    /// of it, then without the mic curve, then the selected stored trace's name alone (the
    /// one thing the title must keep: which curve the keys act on).
    pub fn pane_caption_variants(&self, id: PaneId) -> Vec<String> {
        let pane = self.layout.kind(id);
        let smoothing = self.smoothing_caption(id);
        let curve = self.mic_curve_caption(id);
        let trace = self.caption_trace(id).into_iter().flat_map(|t| {
            let name = trace_label(t);
            let clocks = ac2_scene::cross_rig::clocks_lost_tag(&t.clocks_lost);
            let said = clocks.map(|c| format!("{name} · {c}"));
            said.into_iter().chain([name])
        });
        let mut v: Vec<String> = Vec::new();
        let parts: Vec<&String> = [&smoothing, &curve].into_iter().flatten().collect();
        if !parts.is_empty() {
            v.push(
                parts
                    .iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join(" · "),
            );
        }
        v.extend(smoothing);
        // A transfer pane's own measurement says whether its average settled, while the
        // title is about its live curve (no stored trace named).
        let settle = self
            .pane_meas(id)
            .filter(|m| {
                pane == PaneKind::Transfer
                    && !self.meas_hidden(m)
                    && self.caption_trace(id).is_none()
            })
            .and_then(|m| self.tf_settle(m))
            .and_then(ac2_scene::settle::Average::state);
        if let Some(st) = settle {
            v = v.iter().map(|s| format!("{st} · {s}")).collect();
            v.push(st);
        }
        // The pane's own measurement hidden: said first and kept longest, or an empty plot
        // would read as a fault.
        let hidden = self
            .pane_meas(id)
            .filter(|m| {
                matches!(pane, PaneKind::Transfer | PaneKind::Spectrum) && self.meas_hidden(m)
            })
            .map(|m| format!("{} hidden", m.config.name));
        // The IR view draws no stopped IR: said as the hidden one is, so a plot holding only
        // its captures (or nothing) does not read as a fault. The response views keep the
        // stopped curve, tagged in the legend.
        let stopped = self
            .pane_meas(id)
            .filter(|m| {
                pane == PaneKind::Transfer
                    && self.pane_modes(id).transfer.ir().is_some()
                    && m.config.kind.publishes_tf()
                    && !m.running
                    && !self.meas_hidden(m)
            })
            .map(|m| format!("{} stopped", m.config.name));
        if let Some(h) = hidden.or(stopped) {
            v = v.iter().map(|s| format!("{h} · {s}")).collect();
            v.push(h);
        }
        // Across two rigs the clock relation is said next to the result, first: it says
        // whether the curve can be trusted at all.
        let clocks = self
            .pane_meas(id)
            .filter(|_| pane == PaneKind::Transfer)
            .and_then(|m| self.cross_rig(m.id))
            .and_then(|(x, r, _)| ac2_scene::cross_rig::caption(x, r));
        if let Some(c) = clocks {
            v = v.iter().map(|s| format!("{c} · {s}")).collect();
            v.push(c);
        }
        v.extend(trace);
        v.dedup();
        v
    }
}
