//! Key commands for the delay, polarity, offsets, averages, legend, phase, spectrum and SPL
//! views.

use crate::state::*;
use ac2_proto::DelayTrackArgs;
use ac2_proto::model::CurveRef;

impl AppState {
    /// The delay, offset, average, legend, spectrum and SPL [`CommandId`]s [`AppState::command`]
    /// routes here.
    pub(in crate::state) fn command_tf(&mut self, c: CommandId, out: &mut Vec<Request>) {
        use CommandId as C;
        use ac2_scene::legend::LegendCorner;
        match c {
            C::InsertDelay | C::InsertStrongest => {
                if let Some(m) = self.need_tf() {
                    let pick = if c == C::InsertDelay {
                        DelayPick::FirstArrival
                    } else {
                        DelayPick::Strongest
                    };
                    if matches!(self.overlay, Overlay::DelayPick(_)) {
                        self.overlay = Overlay::None;
                    }
                    out.push(Request::FindDelay {
                        meas: m.id,
                        pick,
                        band: self.rig.finder.band,
                        observation: self.rig.finder.observation,
                    });
                }
            }
            C::TypeDelay => {
                if let Some(m) = self.need_tf() {
                    let text = self
                        .delay(m.id)
                        .map(|d| format::delay_entry_ms(d.applied.0))
                        .unwrap_or_default();
                    self.prompt(PromptKind::Delay(m.id), text);
                }
            }
            C::DelayDown | C::DelayUp | C::DelayDownFine | C::DelayUpFine => {
                let step = match c {
                    C::DelayDown => -1.0,
                    C::DelayUp => 1.0,
                    C::DelayDownFine => -DELAY_FINE_STEP,
                    _ => DELAY_FINE_STEP,
                };
                self.step_delay(format::DelayStep::Samples(step), out);
            }
            C::TrackDelay => {
                if let Some(m) = self.need_tf() {
                    let enabled = !self.delay(m.id).is_some_and(|d| d.tracking);
                    let what = if enabled { "on" } else { "off" };
                    self.call(
                        out,
                        Command::DelayTrack(DelayTrackArgs {
                            meas: m.id,
                            enabled,
                        }),
                        format!("{}: tracking {what}", m.config.name),
                    );
                }
            }
            C::Invert => match self.transfer_trace_for_edit() {
                Err(()) => {}
                Ok(Some(t)) if t.kind == TraceKind::Target => {
                    self.warn(format!("{}: a target curve has no phase", trace_label(&t)));
                }
                Ok(Some(t)) => {
                    let mut edit = t.edit.clone();
                    edit.polarity = match edit.polarity {
                        Polarity::Normal => Polarity::Inverted,
                        Polarity::Inverted => Polarity::Normal,
                    };
                    let what = format!(
                        "{}: polarity {}",
                        trace_label(&t),
                        match edit.polarity {
                            Polarity::Normal => "normal",
                            Polarity::Inverted => "inverted",
                        }
                    );
                    self.call(out, Command::TraceUpdate { trace: t.id, edit }, what);
                }
                // Display only, kept by the daemon with the measurement: every pane and
                // every client draws its live curve so.
                Ok(None) => {
                    // On what was last asked: pressed again before the reply, it flips back.
                    if let Some(m) = self.need_tf().and_then(|m| self.meas_asked(m.id)) {
                        let polarity = match m.polarity {
                            Polarity::Normal => Polarity::Inverted,
                            Polarity::Inverted => Polarity::Normal,
                        };
                        let what = format!(
                            "{}: polarity {}",
                            m.config.name,
                            match polarity {
                                Polarity::Normal => "normal",
                                Polarity::Inverted => "inverted",
                            }
                        );
                        self.call(
                            out,
                            Command::MeasPolarity(ac2_proto::MeasPolarityArgs {
                                meas: m.id,
                                polarity,
                            }),
                            what,
                        );
                    }
                }
            },
            C::Offset => self.offset_prompt(),
            C::OffsetUp => self.step_offset(Some(1.0), out),
            C::OffsetDown => self.step_offset(Some(-1.0), out),
            C::OffsetUpCoarse => self.step_offset(Some(3.0), out),
            C::OffsetDownCoarse => self.step_offset(Some(-3.0), out),
            C::OffsetClear => self.step_offset(None, out),
            C::NudgeEarlier | C::NudgeLater => {
                let d = if c == C::NudgeEarlier {
                    -NUDGE_S
                } else {
                    NUDGE_S
                };
                // A trace's nudge in whole steps: repeated steps never accumulate float
                // error.
                let step = |v: f64| ((v + d) / NUDGE_S).round() * NUDGE_S;
                match self.transfer_trace_for_edit() {
                    Err(()) => {}
                    Ok(Some(t)) if t.kind == TraceKind::Target => {
                        self.warn(format!("{}: a target curve has no phase", trace_label(&t)));
                    }
                    Ok(Some(t)) => {
                        let mut edit = t.edit.clone();
                        edit.delay_nudge = Seconds(step(edit.delay_nudge.0));
                        let what =
                            format::trace_delay_toast(&trace_label(&t), d, edit.delay_nudge.0);
                        self.call(out, Command::TraceUpdate { trace: t.id, edit }, what);
                    }
                    // A measurement has one delay, the daemon's: the plain keys step it too.
                    Ok(None) => self.step_delay(format::DelayStep::Seconds(d), out),
                }
            }
            // The reference is the pane's measurement's, kept by the daemon: every client
            // draws that measurement's panes' phase against the same curve.
            C::PhaseReference => match self.transfer_trace_for_edit() {
                Err(()) => {}
                Ok(Some(t)) if !t.kind.carries_phase() => {
                    self.warn(format!("{}: a target curve has no phase", trace_label(&t)));
                }
                Ok(Some(t)) => {
                    if let Some(m) = self.need_tf() {
                        let what =
                            format!("{}: phase reference {}", m.config.name, trace_label(&t));
                        let reference = Some(CurveRef::Trace { trace: t.id });
                        self.call(
                            out,
                            Command::MeasPhaseReference(ac2_proto::MeasPhaseReferenceArgs {
                                meas: m.id,
                                reference,
                            }),
                            what,
                        );
                    }
                }
                Ok(None) => {
                    if let Some(m) = self.need_tf() {
                        let what = format!("{}: phase reference its live curve", m.config.name);
                        let reference = Some(CurveRef::Live { meas: m.id });
                        self.call(
                            out,
                            Command::MeasPhaseReference(ac2_proto::MeasPhaseReferenceArgs {
                                meas: m.id,
                                reference,
                            }),
                            what,
                        );
                    }
                }
            },
            C::EqEditor => self.open_eq(out),
            C::Target => self.open_target_chooser(),
            C::TargetFile => {
                self.prompt(PromptKind::ImportFile(ImportRole::Target), String::new());
            }
            C::TargetFlat => self.add_target(ac2_proto::model::TargetCurve::Flat, out),
            C::TargetTilt => {
                self.overlay = Overlay::Form(Box::new(crate::target_dialog::tilt_form()));
            }
            C::TargetLoudness => {
                self.overlay = Overlay::Form(Box::new(crate::target_dialog::loudness_form()));
            }
            C::Average => self.average(AverageMethod::Power, out),
            C::AverageComplex => self.average(AverageMethod::Complex, out),
            C::AverageCoherence => self.average(AverageMethod::CoherenceWeighted, out),
            // The mask is the pane's measurement's, kept by the daemon with it: the band and
            // the peak hold fold again once the mirror carries it.
            C::CoherenceMask => {
                // On what was last asked: pressed again before the reply, it steps on.
                if let Some(m) = self.need_tf().and_then(|m| self.meas_asked(m.id)) {
                    let cur = m.coherence_mask;
                    let i = COHERENCE_MASKS.iter().position(|b| *b == cur).unwrap_or(0);
                    let below = COHERENCE_MASKS[(i + 1) % COHERENCE_MASKS.len()];
                    let what = match below {
                        None => format!("{}: coherence mask off", m.config.name),
                        Some(t) => format!(
                            "{}: coherence mask: hide γ² < {}",
                            m.config.name,
                            format::coherence_readout(t)
                        ),
                    };
                    self.call(
                        out,
                        Command::MeasCoherenceMask(ac2_proto::MeasCoherenceMaskArgs {
                            meas: m.id,
                            below,
                        }),
                        what,
                    );
                }
            }
            C::CoherencePlacement => self.toggle_coherence_placement(self.layout.focus),
            C::LegendTopLeft
            | C::LegendTopRight
            | C::LegendBottomLeft
            | C::LegendBottomRight
            | C::LegendHide
                if self.ir_draws_one_curve(self.layout.focus) =>
            {
                // The IR view of one curve draws no legend: there is nothing to move or
                // hide, and a silent key would read as broken.
                self.warn("legend: the IR view of one curve has none (a stored trace drawn over it brings one)");
            }
            C::LegendTopLeft => self.snap_legend(LegendCorner::TopLeft),
            C::LegendTopRight => self.snap_legend(LegendCorner::TopRight),
            C::LegendBottomLeft => self.snap_legend(LegendCorner::BottomLeft),
            C::LegendBottomRight => self.snap_legend(LegendCorner::BottomRight),
            C::LegendHide => {
                let pane = self.legend_pane(self.layout.focus);
                let Some(v) = self.layout.view_mut(pane) else {
                    return;
                };
                let hidden = !v.modes.legend_hidden;
                v.modes.legend_hidden = hidden;
                self.toast(if hidden {
                    "legend hidden (Show/hide legend brings it back)"
                } else {
                    "legend shown"
                });
            }
            C::PhaseView => {
                let m = self.modes_mut();
                m.phase = m.phase.next();
                let name = m.phase.name();
                self.toast(name);
            }
            C::SpectrumStyle => self.step_spectrum_style(out),
            C::Peaks => self.step_peak_mode(out),
            C::MinMax => self.toggle_min_max(out),
            C::SpectrographSpan => self.step_spectrograph_span(out),
            C::SplShowMeter | C::SplShowLeq | C::SplShowMeterLeq | C::SplShowBands => {
                if self.focus_kind(PaneKind::Spl) {
                    let m = self.modes_mut();
                    m.spl = match c {
                        C::SplShowMeter => SplMode::Meter,
                        C::SplShowLeq => SplMode::Leq,
                        C::SplShowMeterLeq => SplMode::MeterLeq,
                        _ => SplMode::Bands,
                    };
                }
            }
            // Either shows the windows (a layout change is about them) and is remembered; the
            // band view draws the strip too, so the strip's command stays there.
            C::SplLeqStyle | C::SplLeqHistory => {
                // Only the SPL pane draws the windows: from another pane's focus (the
                // palette) the command goes to the SPL pane, as the other SPL commands do,
                // rather than change a layout nothing draws.
                if self.focus_kind(PaneKind::Spl) {
                    self.toggle_leq_layout(self.layout.focus, c == C::SplLeqHistory);
                    let m = self.modes_mut();
                    if c == C::SplLeqStyle || m.spl != SplMode::Bands {
                        m.spl = m.spl.with_leq();
                    }
                }
            }
            C::SplLogExport => self.ask_leq_export(false),
            C::SplLogExportPrevious => self.ask_leq_export(true),
            C::SplNewLog => match self.shown_of_kind(PaneKind::Spl).cloned() {
                Some(m) => {
                    let MeasKind::Spl { config } = &m.config.kind else {
                        return;
                    };
                    let zone = self.local_zone;
                    let run = self.leq_run(m.id).map(|r| {
                        ac2_scene::leq::run_text(&r, &config.leq, config.weighting, |t| {
                            zone.offset_s(t)
                        })
                    });
                    let key = self.new_log_key();
                    self.overlay = Overlay::NewLog(Box::new(NewLogPrompt {
                        meas: m.id,
                        meter: m.config.name.clone(),
                        confirm: ac2_scene::leq::new_log_confirm(
                            &m.config.name,
                            &config.leq,
                            run.as_ref(),
                            &key,
                        ),
                    }));
                }
                None => self.warn(self.no_spl_meter()),
            },
            C::SplTimeWeighting
            | C::SplWeighting
            | C::SplFast
            | C::SplSlow
            | C::SplImpulse
            | C::SplA
            | C::SplC
            | C::SplZ => self.spl_weightings(c, out),
            C::LeqWindows => match self.shown_of_kind(PaneKind::Spl) {
                Some(_) => self.open_settings(Page::Leq, out),
                None => self.warn(self.no_spl_meter()),
            },
            _ => unreachable!("{c:?} is not a transfer/view command: routed by command"),
        }
    }
}
