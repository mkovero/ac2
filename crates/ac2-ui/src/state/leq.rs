//! The SPL meter and Leq: weightings, folding their frames, the Leq dialog, logs and alarms.

pub(super) mod band;
pub(super) mod export;
pub(super) mod strip;
pub(super) mod unread;

use super::*;

/// The SPL meters' Leq history, history strips, logs and alarms as this client follows them.
/// What the app keeps of one rig's SPL meters: their Leq history, the spans and logs it
/// was rebuilt from, their alarms. Keyed by the rig's measurement ids.
#[derive(Clone, Debug, Default)]
pub struct LeqUi {
    /// Each SPL meter's Leq windows over time, from the `leq` frames received (with the
    /// last frame folded in) over the history rebuilt from the meter's log.
    pub history: BTreeMap<MeasId, (Option<FoldedAt>, ac2_scene::leq::LeqHistory)>,
    /// Spans of each meter's log fetched for strips looking back, oldest first.
    pub spans: BTreeMap<MeasId, Vec<strip::LeqSpan>>,
    /// Band windows over time, each kept from when a strip first showed it.
    pub(super) bands: Vec<band::BandHistory>,
    /// The histories and spans that did not come, until they do.
    pub(super) unread: Vec<unread::Unread>,
    /// The span fetch under way.
    pub(super) span_pending: Option<strip::SpanAsk>,
    /// Number of the newest span fetch or band history rebuild.
    pub(super) span_ask: u64,
    /// Each meter's newest second index a history reply named, with that second's end
    /// (daemon wall clock, s): where a span looked at by time is asked for by index.
    pub(super) index_at: BTreeMap<MeasId, (u64, f64)>,
    /// Which log and windows each SPL meter's history was last rebuilt for.
    pub(super) logs: BTreeMap<MeasId, LeqLogSeen>,
    /// Number of the newest history rebuild asked for.
    pub(super) backfill_ask: u64,
    /// The newest over / recovered alarm of each meter already shown (`None`: none yet).
    pub(super) alarms_seen: BTreeMap<MeasId, Option<ac2_proto::model::LeqAlarm>>,
    /// The SPL / Leq page last applied, with what its call is named: a conflict brings it
    /// back with its edits.
    pub(super) sent: Option<(String, Box<LeqDialog>)>,
}

impl LeqUi {
    /// Keeps the newest second index `h` names, with its wall time.
    pub(super) fn note_index(&mut self, meas: MeasId, h: &ac2_proto::model::SplHistory) {
        if let (Some(s), Some(t)) = (h.last_second, h.log_until) {
            self.index_at.insert(meas, (s, t.0 as f64 / 1e9));
        }
    }
}

/// What the app keeps for the SPL panes' history strips and the Leq page, by pane: the
/// panes are the app's, whichever rig's meter they show.
#[derive(Clone, Debug)]
pub struct LeqPanes {
    /// The span (daemon wall clock, s) each SPL pane's history strip looks back at; a
    /// pane not here follows live.
    pub strips: BTreeMap<PaneId, (f64, f64)>,
    /// Each history strip's cursor, where a click or its keys put it (daemon wall clock,
    /// s); a pane not here has none.
    pub cursors: BTreeMap<PaneId, f64>,
    /// The band window each pane's strip shows in the band view, where the operator picked
    /// one or is looking back; a pane not here follows the worst band.
    pub(super) bands: BTreeMap<PaneId, band::BandShown>,
    /// Width of the strip last moved by the mouse, px: the resolution fetched at.
    pub strip_px: f32,
    /// The SPL / Leq page's cue fold as the operator last set it, for the app's run: Apply,
    /// closing and another meter keep it (a meter with a cue set opens shown anyway).
    pub(super) cues_shown: bool,
}

impl Default for LeqPanes {
    fn default() -> Self {
        Self {
            strips: BTreeMap::new(),
            cursors: BTreeMap::new(),
            bands: BTreeMap::new(),
            strip_px: 600.0,
            cues_shown: false,
        }
    }
}

impl AppState {
    /// F / Z in the SPL pane (or the palette's direct choices): the meter the pane shows
    /// takes the next (or the named) time or frequency weighting, in place — its Leq
    /// windows, log and interval carry on. The pane keeps showing what it showed.
    pub(super) fn spl_weightings(&mut self, c: CommandId, out: &mut Vec<Request>) {
        use CommandId as C;
        use ac2_proto::model::{TimeWeighting as T, Weighting as W};
        let Some(mut m) = self.shown_of_kind(PaneKind::Spl).cloned() else {
            self.warn(self.no_spl_meter());
            return;
        };
        let MeasKind::Spl { config } = &mut m.config.kind else {
            return;
        };
        match c {
            C::SplTimeWeighting => {
                config.time_weighting = match config.time_weighting {
                    T::Fast => T::Slow,
                    T::Slow => T::Impulse,
                    T::Impulse => T::Fast,
                }
            }
            C::SplWeighting => {
                config.weighting = match config.weighting {
                    W::A => W::C,
                    W::C => W::Z,
                    W::Z => W::A,
                }
            }
            C::SplFast => config.time_weighting = T::Fast,
            C::SplSlow => config.time_weighting = T::Slow,
            C::SplImpulse => config.time_weighting = T::Impulse,
            C::SplA => config.weighting = W::A,
            C::SplC => config.weighting = W::C,
            C::SplZ => config.weighting = W::Z,
            _ => return,
        }
        let what = format!(
            "{}: {}",
            m.config.name,
            ac2_scene::spl::metric_name(config.weighting, config.time_weighting)
        );
        // The pane keeps its view: the Leq windows do not follow the meter's weightings, so
        // switching to the meter would read as the windows having changed. The daemon's
        // reply names the new metric either way.
        self.focus_lead(PaneKind::Spl);
        let cmd = self.meas_update(m.id, m.config);
        self.call(out, cmd, what);
    }

    /// How long the SPL meter's number holds a reading under time weighting `t`: the
    /// preference when set, else the time weighting's own display period.
    pub fn spl_display_period_s(&self, t: ac2_proto::model::TimeWeighting) -> f64 {
        spl_display_period_s(self.prefs.spl_hold_ms, t)
    }

    /// [`RigState::follow_leq_logs`] on the active rig; the strips on a meter with a new log
    /// go back to live.
    pub(super) fn follow_leq_logs(&mut self, data: Option<&DataSnapshot>, out: &mut Vec<Request>) {
        for (meas, gone) in self.rig.follow_leq_logs(data, out) {
            self.forget_leq_strips(meas, gone);
        }
    }

    /// The run of SPL meter `meas`'s log, from its newest `leq` frame.
    pub(super) fn leq_run(&self, meas: MeasId) -> Option<ac2_proto::frame::LeqRun> {
        use ac2_proto::FrameData;
        self.rig
            .data
            .as_ref()
            .and_then(|d| {
                d.latest.get(&Topic::Data {
                    meas,
                    stream: Stream::Leq,
                })
            })
            .and_then(|f| match &f.frame.data {
                FrameData::Leq(l) => l.meta.run,
                _ => None,
            })
    }

    /// Whether SPL meter `meas` reads dB SPL (its newest frame says so).
    pub(super) fn leq_calibrated(&self, meas: MeasId) -> bool {
        use ac2_proto::FrameData;
        use ac2_proto::model::LevelScale;
        let scale = |s: Stream| {
            self.rig
                .data
                .as_ref()
                .and_then(|d| d.latest.get(&Topic::Data { meas, stream: s }))
                .and_then(|f| match &f.frame.data {
                    FrameData::Leq(l) => Some(l.meta.scale),
                    FrameData::Spl(l) => Some(l.meta.scale),
                    _ => None,
                })
        };
        scale(Stream::Leq).or_else(|| scale(Stream::Spl)) == Some(LevelScale::DbSpl)
    }

    pub(super) fn leq_msg(&mut self, m: LeqMsg, out: &mut Vec<Request>) {
        if m == LeqMsg::Submit {
            self.submit_leq(out);
            return;
        }
        let Some(d) = self.overlay.leq_mut() else {
            return;
        };
        match m {
            LeqMsg::Focus(f) => {
                d.focus = f;
                d.entered();
            }
            LeqMsg::Caret(f, n) => d.caret_at(f, n),
            LeqMsg::Cycle(f, step) => {
                d.focus = f;
                d.cycle(step);
            }
            LeqMsg::Add(f) => {
                d.focus = f;
                d.add_window();
            }
            LeqMsg::Remove(f) => {
                d.focus = f;
                d.remove_window();
            }
            LeqMsg::OpenRange => d.open_range(),
            LeqMsg::AddRange => d.add_range(),
            LeqMsg::CloseRange => d.close_range(),
            LeqMsg::Cancel => self.overlay = Overlay::None,
            LeqMsg::Step(m) => self.band_step_msg(m),
            LeqMsg::Submit => {}
        }
    }

    /// Enter on the Leq dialog: the meter's windows go out (applied in place: its log and
    /// windows carry on) and the SPL pane shows them; or the dialog says what is wrong.
    pub(super) fn submit_leq(&mut self, out: &mut Vec<Request>) {
        let Some(d) = self.overlay.leq_mut() else {
            return;
        };
        match d.command() {
            Ok(cmd) => {
                let what = format!("{}: Leq windows set", d.name);
                d.notice = None;
                self.rig.leq.sent = Some((what.clone(), Box::new(d.clone())));
                self.overlay = Overlay::None;
                if self.focus_lead(PaneKind::Spl) {
                    let m = self.modes_mut();
                    m.spl = m.spl.with_leq();
                }
                self.call(out, cmd, what);
            }
            Err(e) => d.error = Some(e),
        }
    }

    /// A meter's history rebuilt from its log: under the frames received, unless a newer
    /// rebuild was asked for meanwhile.
    pub(super) fn leq_backfilled(
        &mut self,
        meas: MeasId,
        ask: u64,
        result: Result<Box<ac2_proto::model::SplHistory>, String>,
        out: &mut Vec<Request>,
    ) {
        let of = strip::StripSource::leq(meas);
        if self.rig.leq.logs.get(&meas).is_none_or(|s| s.ask != ask) {
            return;
        }
        match result {
            Ok(h) => {
                self.rig.leq.note_index(meas, &h);
                self.rig.leq.history.entry(meas).or_default().1.backfill(&h);
                if self.rig.leq.read(of, false) {
                    self.want_spans_of(of, out);
                }
            }
            Err(e) => {
                if !self.rig.leq.read_failed(of, None, &e, self.now_s) {
                    return;
                }
                let name = self
                    .measurements()
                    .iter()
                    .find(|m| m.id == meas)
                    .map(|m| m.config.name.clone())
                    .unwrap_or_default();
                self.fault(format!("{name}: Leq history from the log: {e}"));
            }
        }
    }

    /// Toasts each window that went over its limit or came back since the last mirror; the
    /// alarms already there when the app connected are history, not news.
    pub(super) fn follow_leq_alarms(&mut self) {
        let Some(st) = self.daemon() else {
            return;
        };
        let names: BTreeMap<MeasId, String> = st
            .measurements
            .iter()
            .map(|m| (m.id, m.config.name.clone()))
            .collect();
        let mut news = Vec::new();
        let mut seen = BTreeMap::new();
        for l in &st.spl_logs {
            let newest = l.alarms.last().copied();
            match self.rig.leq.alarms_seen.get(&l.meas) {
                None => {}
                Some(prev) => {
                    let from = match prev {
                        None => 0,
                        Some(p) => l.alarms.iter().rposition(|a| a == p).map_or(0, |i| i + 1),
                    };
                    let name = names.get(&l.meas).cloned().unwrap_or_default();
                    news.extend(l.alarms[from..].iter().map(|a| (name.clone(), *a)));
                }
            }
            seen.insert(l.meas, newest);
        }
        self.rig.leq.alarms_seen = seen;
        for (name, a) in news {
            let (over, text) = ac2_scene::leq::alarm_text(&name, &a);
            self.leq_alarm(over, text);
        }
    }
}

/// How long an SPL meter's reading is held: the operator's hold (Settings), else its time
/// weighting's display period.
fn spl_display_period_s(hold_ms: Option<u32>, t: ac2_proto::model::TimeWeighting) -> f64 {
    hold_ms.map_or_else(
        || ac2_scene::spl::display_period_s(t),
        |ms| f64::from(ms) / 1e3,
    )
}

impl RigState {
    /// Takes each SPL meter's newest frame as its displayed reading when the display
    /// period has passed ([`ac2_scene::spl::SplHold`]).
    pub(super) fn fold_spl(&mut self, d: &DataSnapshot, fold: &Folding) {
        use ac2_proto::FrameData;
        if let Some(st) = self.daemon() {
            let ids: Vec<MeasId> = st.measurements.iter().map(|m| m.id).collect();
            self.folded.spl_hold.retain(|k, _| ids.contains(k));
        }
        for tf in d.latest.frames.values() {
            let FrameData::Spl(f) = &tf.frame.data else {
                continue;
            };
            let period = spl_display_period_s(fold.spl_hold_ms, f.meta.time_weighting);
            let mut held = self.folded.spl_hold.remove(&f.meas);
            ac2_scene::spl::SplHold::update(
                &mut held,
                f,
                tf.frame.stamp.capture_wall_ns.0,
                tf.frame.stamp.config_rev,
                period,
            );
            if let Some(h) = held {
                self.folded.spl_hold.insert(f.meas, h);
            }
        }
    }

    /// Folds the newest `leq` frame of each SPL meter into its history.
    /// Keeps, per Leq and band Leq topic, the frame a new one replaces, for its bars to
    /// ease from. A frame from another stream, daemon or configuration is not the same
    /// bars moving: none is kept, and the new one is drawn as received.
    pub(super) fn keep_bar_from(&mut self, d: &DataSnapshot) {
        let old = self.data.as_deref();
        self.folded
            .bar_from
            .retain(|t, _| d.latest.get(t).is_some());
        for tf in d.latest.frames.values() {
            let Topic::Data {
                stream: Stream::Leq | Stream::BandLeq,
                ..
            } = tf.topic
            else {
                continue;
            };
            let Some(prev) = old.and_then(|o| o.latest.get(&tf.topic)) else {
                continue;
            };
            let (a, b) = (&prev.frame.stamp, &tf.frame.stamp);
            if a.seq == b.seq {
                continue;
            }
            if a.stream_epoch == b.stream_epoch
                && a.daemon_incarnation == b.daemon_incarnation
                && a.config_rev == b.config_rev
            {
                self.folded.bar_from.insert(tf.topic, prev.frame.clone());
            } else {
                self.folded.bar_from.remove(&tf.topic);
            }
        }
    }

    pub(super) fn fold_leq(&mut self, d: &DataSnapshot) {
        use ac2_proto::FrameData;
        // Without a synced daemon state (a resync, a short drop) the meter list is unknown,
        // not empty: keep every history until the state says a meter is gone.
        if self.daemon().is_none() {
            return;
        }
        let cfgs: BTreeMap<MeasId, ac2_proto::model::LeqConfig> = self
            .measurements()
            .iter()
            .filter_map(|m| match &m.config.kind {
                MeasKind::Spl { config } => Some((m.id, config.leq.clone())),
                _ => None,
            })
            .collect();
        self.leq.history.retain(|k, _| cfgs.contains_key(k));
        self.fold_bands(d);
        for tf in d.latest.frames.values() {
            let FrameData::Leq(f) = &tf.frame.data else {
                continue;
            };
            let Some(cfg) = cfgs.get(&f.meas) else {
                continue;
            };
            let stamp = &tf.frame.stamp;
            let e = self.leq.history.entry(f.meas).or_default();
            // A restarted daemon's frames go on the same history: it is on the daemon's
            // wall clock, and what the new daemon's log holds is rebuilt under it.
            if FoldedAt::next(e.0, &tf.frame) != NextFrame::Seen {
                e.0 = Some(FoldedAt::of(&tf.frame));
                e.1.push(cfg, f, stamp.capture_wall_ns.0 as f64 / 1e9);
            }
        }
    }

    /// Rebuilds each SPL meter's history from its log when the app first sees the meter
    /// (connected, resynced, created), when its windows change and when a new log starts
    /// (from this app or any other client: the log empties, or its row count starts over);
    /// a new log first clears the history. The frames received go on folding in meanwhile.
    ///
    /// A change of its band meter forgets what was rebuilt of its band windows; they are
    /// asked for when a strip shows them.
    ///
    /// Returns the meters whose fetched spans were forgotten, and which: the strips looking
    /// back at them follow live again.
    #[must_use]
    pub(super) fn follow_leq_logs(
        &mut self,
        data: Option<&DataSnapshot>,
        out: &mut Vec<Request>,
    ) -> Vec<(MeasId, strip::SpansGone)> {
        use ac2_proto::FrameData;
        use strip::SpansGone;
        let mut forgot = Vec::new();
        let Some(st) = self.daemon() else {
            // Resyncing: the daemon may have restarted with other logs; ask again once synced.
            self.leq.logs.clear();
            self.leq.unread.clear();
            self.leq.bands.iter_mut().for_each(|b| b.ask = None);
            return forgot;
        };
        let mut logged: BTreeMap<MeasId, u64> = BTreeMap::new();
        if let Some(d) = data {
            for tf in d.latest.frames.values() {
                if let FrameData::Leq(f) = &tf.frame.data {
                    logged.insert(f.meas, f.meta.logged);
                }
            }
        }
        type Bands = Option<Box<ac2_proto::model::BandLeqConfig>>;
        let meters: Vec<(MeasId, ac2_proto::model::LeqConfig, Bands, Option<bool>)> = st
            .measurements
            .iter()
            .filter_map(|m| match &m.config.kind {
                MeasKind::Spl { config } => Some((
                    m.id,
                    config.leq.clone(),
                    config.bands.clone(),
                    st.spl_logs
                        .iter()
                        .find(|l| l.meas == m.id)
                        .map(|l| l.started_at.is_some()),
                )),
                _ => None,
            })
            .collect();
        self.leq
            .logs
            .retain(|k, _| meters.iter().any(|(id, ..)| id == k));
        self.leq
            .bands
            .retain(|b| meters.iter().any(|(id, ..)| *id == b.meas));
        self.leq
            .unread
            .retain(|u| meters.iter().any(|(id, ..)| *id == u.meas()));
        for (meas, config, bands, started) in meters {
            let logged = logged.get(&meas).copied();
            let seen = self.leq.logs.get(&meas);
            let new_log = seen.is_some_and(|s| {
                logged.is_some_and(|l| l < s.logged) || (s.started && started == Some(false))
            });
            if new_log && let Some((_, h)) = self.leq.history.get_mut(&meas) {
                h.clear();
            }
            if new_log {
                self.leq.bands.retain(|b| b.meas != meas);
            }
            if let Some(s) = self.leq.logs.get_mut(&meas)
                && s.bands != bands
            {
                s.bands.clone_from(&bands);
                self.leq.bands.retain(|b| b.meas != meas);
                self.forget_leq_spans(meas, SpansGone::Bands);
                forgot.push((meas, SpansGone::Bands));
            }
            match self.leq.logs.get_mut(&meas) {
                Some(s) if !new_log && s.config == config => {
                    s.logged = logged.unwrap_or(s.logged).max(s.logged);
                    s.started = started.unwrap_or(s.started);
                }
                seen => {
                    let gone = if new_log || seen.is_none() {
                        SpansGone::Log
                    } else {
                        SpansGone::Leq
                    };
                    self.forget_leq_spans(meas, gone);
                    forgot.push((meas, gone));
                    self.leq.logs.insert(
                        meas,
                        LeqLogSeen {
                            config,
                            bands,
                            logged: logged.unwrap_or(0),
                            started: started.unwrap_or(false),
                            ask: 0,
                        },
                    );
                    self.ask_leq_rebuild(meas, out);
                }
            }
        }
        forgot
    }

    /// Asks the daemon to rebuild meter `meas`'s history from its log; an answer to an
    /// earlier ask no longer counts.
    pub(super) fn ask_leq_rebuild(&mut self, meas: MeasId, out: &mut Vec<Request>) {
        self.leq.backfill_ask += 1;
        let ask = self.leq.backfill_ask;
        if let Some(s) = self.leq.logs.get_mut(&meas) {
            s.ask = ask;
            out.push(Request::LeqBackfill { meas, ask });
        }
    }
}
