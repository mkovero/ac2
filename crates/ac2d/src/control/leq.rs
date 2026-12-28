//! SPL logs and Leq windows on the control thread: one log per SPL measurement (kept
//! across its job's restarts), the `spl_log` entity with each window's state and the
//! alarms, `spl.log_get`, `spl.history_get`, `spl.log_new` (`docs/design/leq.md`). The
//! autosave's thread keeps the logs on disk; this thread only tells it which logs exist.

use std::sync::{Arc, Mutex};

use ac2_proto::event::{Change, Patch};
use ac2_proto::model::{
    BAND_COUNT, BandLevelSource, BandTransferSet, BandWindowId, HistorySpan, LeqAlarm,
    LeqAlarmKind, LeqConfig, LeqJudgement, LogCurve, MeasKind, MeasScope, Measurement,
    PeakQuantity, SplLog, SplLogWhich,
};
use ac2_proto::spl_log::SplLogInfo;
use ac2_proto::units::{MeasId, Rev, WallNs};
use ac2_proto::{ProtoError, ReplyBody};
use ac2_traces::session::{SavedSplLog, SplLogOnDisk};

use super::Control;
use crate::autosave::{LogSpec, Resume};
use crate::band_history;
use crate::jobs::spl::LeqSetup;
use crate::leq_history;
use crate::leq_log::{self, Basis, LeqLog, LogHead, LogInput, NewLog, SharedLog};
use crate::route::Peer;
use crate::util::{internal, invalid, missing, wall_ns};

impl Control {
    fn spl_config(&self, id: MeasId) -> Option<(String, ac2_proto::model::SplConfig)> {
        self.store
            .state()
            .measurements
            .iter()
            .find(|m| m.id == id)
            .and_then(|m| match &m.config.kind {
                MeasKind::Spl { config } => Some((m.config.name.clone(), config.clone())),
                _ => None,
            })
    }

    /// Whether `input` of the open stream has a sensitivity calibration.
    fn input_calibrated(&self, input: u16) -> bool {
        self.stream
            .as_ref()
            .is_some_and(|rt| self.input_cal(rt, input).sensitivity.is_some())
    }

    fn spl_log_entity(&self, id: MeasId) -> Option<&SplLog> {
        self.store.state().spl_logs.iter().find(|l| l.meas == id)
    }

    fn commit_spl_log(&mut self, l: SplLog) {
        if self.spl_log_entity(l.meas) != Some(&l) {
            self.commit(Change::SplLog(Patch::Set(l)));
        }
    }

    /// Gives an SPL measurement its log (an empty one, or `rows` of a loaded session) when
    /// it has none, and its `spl_log` entity the windows of its configuration. `old` is
    /// the configuration before an update: windows configured as before keep their state.
    pub(super) fn ensure_spl_log(&mut self, m: &Measurement, old: Option<&LeqConfig>) {
        let MeasKind::Spl { config } = &m.config.kind else {
            self.drop_spl_log(m.id);
            return;
        };
        let log = self
            .logs
            .live
            .entry(m.id)
            .or_insert_with(|| Arc::new(Mutex::new(LeqLog::default())))
            .clone();
        let started_at = leq_log::lock(&log).started_at();
        let prev = self.spl_log_entity(m.id).cloned();
        let calibrated = self.input_calibrated(config.input);
        let now = WallNs(wall_ns());
        let windows = leq_log::window_states(
            &config.leq,
            old,
            prev.as_ref().map_or(&[][..], |p| &p.windows),
            calibrated,
            now,
        );
        let peaks = leq_log::peak_states(
            &config.leq,
            old,
            prev.as_ref().map(|p| p.peaks),
            calibrated,
            now,
        );
        self.commit_spl_log(SplLog {
            meas: m.id,
            started_at,
            windows,
            peaks,
            alarms: prev.map(|p| p.alarms).unwrap_or_default(),
        });
        // A new log is a change to the autosave (its file is named in the manifest).
        self.autosave_changed();
    }

    /// Loads `rows` as the log of SPL measurement `id` (a loaded session's).
    pub(super) fn set_spl_log(&mut self, id: MeasId, log: LeqLog) {
        self.logs.live.insert(id, Arc::new(Mutex::new(log)));
        self.autosave_changed();
    }

    /// Forgets a measurement's logs and its entity.
    pub(super) fn drop_spl_log(&mut self, id: MeasId) {
        let had = match self.logs.live.remove(&id) {
            Some(log) => {
                self.hand_over(id, log, None);
                true
            }
            None => false,
        };
        self.logs.ended.remove(&id);
        if self.spl_log_entity(id).is_some() {
            self.commit(Change::SplLog(Patch::Deleted(id)));
        }
        if had {
            self.autosave_changed();
        }
    }

    /// What a starting SPL job needs: the log and the judgements the entity holds.
    pub(super) fn leq_setup(&mut self, id: MeasId) -> LeqSetup {
        let log = match self.logs.live.get(&id) {
            Some(l) => l.clone(),
            None => {
                let l: SharedLog = Arc::new(Mutex::new(LeqLog::default()));
                self.logs.live.insert(id, l.clone());
                self.autosave_changed();
                l
            }
        };
        let entity = self.spl_log_entity(id);
        LeqSetup {
            log,
            to_control: self.s.to_self.clone(),
            judgements: entity
                .map(|l| l.windows.iter().map(|w| w.judgement).collect())
                .unwrap_or_default(),
            peak_judgements: PeakQuantity::ALL
                .map(|q| entity.map_or(LeqJudgement::NoLimit, |l| l.peaks.get(q).judgement)),
            host: self.clocks.host.clone(),
        }
    }

    /// A job reported its windows' and peak limits' judgements after a second (or a log's
    /// first row).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn leq_reported(
        &mut self,
        meas: MeasId,
        epoch: u64,
        config_rev: Rev,
        at: WallNs,
        judgements: &[LeqJudgement],
        peak_judgements: [LeqJudgement; 2],
        alarms: Vec<LeqAlarm>,
        judged: Vec<super::osc::Judged>,
    ) {
        let current = self
            .store
            .state()
            .measurements
            .iter()
            .find(|m| m.id == meas)
            .map(|m| m.config_rev);
        // A report from a job the configuration has moved on from describes other windows;
        // one from before `spl.log_new` belongs to the ended log.
        if current != Some(config_rev)
            || self
                .logs
                .live
                .get(&meas)
                .is_none_or(|l| leq_log::lock(l).epoch() != epoch)
        {
            return;
        }
        let (Some(prev), Some((name, _))) =
            (self.spl_log_entity(meas).cloned(), self.spl_config(meas))
        else {
            return;
        };
        self.rig.osc.reported(meas, judged);
        let mut l = prev;
        for (w, &j) in l.windows.iter_mut().zip(judgements) {
            if w.judgement != j {
                w.judgement = j;
                w.since = at;
            }
        }
        for (q, j) in PeakQuantity::ALL.into_iter().zip(peak_judgements) {
            let s = l.peaks.get_mut(q);
            if s.judgement != j {
                s.judgement = j;
                s.since = at;
            }
        }
        for a in &alarms {
            let corrected = match a.position {
                Some(p) => format!(" (corrected {:+.1} dB)", p.0),
                None => String::new(),
            };
            match a.kind {
                LeqAlarmKind::Over => tracing::warn!(
                    "SPL meter {meas} ({name}): {} over its limit: {:.1} dB > {:.1} dB{corrected}",
                    a.subject,
                    a.level.0,
                    a.limit.0
                ),
                LeqAlarmKind::Recovered => tracing::info!(
                    "SPL meter {meas} ({name}): {} back within its limit: {:.1} dB ≤ {:.1} dB{corrected}",
                    a.subject,
                    a.level.0,
                    a.limit.0
                ),
            }
        }
        l.alarms.extend(alarms);
        let over = l.alarms.len().saturating_sub(SplLog::MAX_ALARMS);
        l.alarms.drain(..over);
        if let Some(log) = self.logs.live.get(&meas) {
            l.started_at = leq_log::lock(log).started_at();
        }
        self.commit_spl_log(l);
    }

    /// `invalid` unless `meas` is an SPL meter.
    fn spl_meter(&self, meas: MeasId) -> Result<&Measurement, ProtoError> {
        let m = self.meas(meas)?;
        if !matches!(m.config.kind, MeasKind::Spl { .. }) {
            return Err(invalid(format!("measurement {meas} is not an SPL meter")));
        }
        Ok(m)
    }

    /// `spl.log_get`.
    pub(super) fn spl_log_get(
        &self,
        meas: MeasId,
        which: SplLogWhich,
        from: u64,
        max: u32,
    ) -> Result<ReplyBody, ProtoError> {
        self.spl_meter(meas)?;
        let page = match which {
            SplLogWhich::Current => match self.logs.live.get(&meas) {
                Some(l) => leq_log::lock(l).page(meas, from, max),
                None => LeqLog::default().page(meas, from, max),
            },
            SplLogWhich::Previous => {
                let l = self.logs.ended.get(&meas).ok_or_else(|| {
                    missing(format!(
                        "SPL meter {meas} has no previous log: none was ended since the \
                         daemon started"
                    ))
                })?;
                leq_log::lock(l).page(meas, from, max)
            }
        };
        Ok(ReplyBody::SplLogPage(page))
    }

    /// `spl.history_get`: the meter's windows over a span of its current log, replayed
    /// from rows copied out of it (the job goes on logging): the newest seconds, or a range
    /// anywhere in the log at a resolution, from the rows of the range and the longest
    /// window before it.
    pub(super) fn spl_history_get(
        &self,
        meas: MeasId,
        span: HistorySpan,
    ) -> Result<ReplyBody, ProtoError> {
        let m = self.spl_meter(meas)?;
        let MeasKind::Spl { config } = &m.config.kind else {
            return Err(internal("SPL meter without its config"));
        };
        leq_history::check_span("spl.history_get", &span).map_err(invalid)?;
        let log = self.logs.live.get(&meas);
        let extent = log.and_then(|l| leq_log::lock(l).extent());
        let mut h = match span {
            HistorySpan::Newest { seconds } => {
                let (rows, from_log_start) = match log {
                    Some(l) => {
                        leq_log::lock(l).tail(leq_history::rows_needed(&config.leq, seconds))
                    }
                    None => (Vec::new(), true),
                };
                leq_history::history(meas, &config.leq, &rows, from_log_start, seconds)
            }
            HistorySpan::Range { from, to, step_s } => {
                // The first second wanted is computed over the longest window before it.
                let back = leq_history::rows_needed(&config.leq, 0) as u64;
                let (rows, from_log_start) = match log {
                    Some(l) => leq_log::lock(l).rows_in(from.saturating_sub(back), to),
                    None => (Vec::new(), true),
                };
                leq_history::range_history(
                    meas,
                    &config.leq,
                    &rows,
                    from_log_start,
                    (from, to, step_s),
                )
            }
        };
        h.first_second = extent.map(|e| e.first);
        h.last_second = extent.map(|e| e.last);
        h.log_start = extent.map(|e| e.start);
        h.log_until = extent.map(|e| e.until);
        Ok(ReplyBody::SplHistory(Box::new(h)))
    }

    /// What rows a meter on `input` of the open stream logs now are measured on, and the
    /// mic curve they have in them; `None` without a stream or while a remote input's rig is
    /// not heard.
    fn log_basis(&self, input: u16) -> Option<(Basis, LogCurve)> {
        let rt = self.stream.as_ref()?;
        let cal = self.input_cal(rt, input);
        if !cal.known {
            return None;
        }
        let input = if ac2_proto::model::remote_slot(input).is_some() {
            let r = self.remote_input(input)?;
            LogInput::Remote(r.rig, r.channel)
        } else {
            LogInput::Own(rt.open.input_device.clone(), input)
        };
        let basis = Basis {
            input,
            sensitivity: cal.sensitivity,
        };
        Some((basis, cal.log_curve()))
    }

    /// Before SPL meter `m` logs on its input as it is calibrated now: when its rows are of
    /// another sensitivity, mic curve or input, ends the log.
    pub(super) fn settle_log(&mut self, m: &Measurement) {
        let MeasKind::Spl { config } = &m.config.kind else {
            return;
        };
        let Some((basis, curve)) = self.log_basis(config.input) else {
            return;
        };
        let why = self
            .logs
            .live
            .get(&m.id)
            .and_then(|l| leq_log::lock(l).refuses(&basis, &curve));
        let head = LogHead {
            input: config.input,
            mic: self.mic_as_declared(config.input),
            curve,
        };
        if let Some(why) = why {
            self.end_log(m, why, Some((basis.clone(), head.clone())));
        }
        if let Some(l) = self.logs.live.get(&m.id) {
            leq_log::lock(l).set_basis(basis, head);
        }
    }

    /// Starts SPL meter `m` a new log, unless its log is still empty; `on` is what the new
    /// one's rows are measured on, where it is not what the old one's were.
    pub(super) fn end_log(&mut self, m: &Measurement, why: NewLog, on: Option<(Basis, LogHead)>) {
        if self
            .logs
            .live
            .get(&m.id)
            .is_some_and(|l| !leq_log::lock(l).is_blank())
        {
            self.new_log(m, why, on);
        }
    }

    /// `spl.log_new`.
    pub(super) fn spl_log_new(&mut self, meas: MeasId) -> Result<ReplyBody, ProtoError> {
        let m = self.spl_meter(meas)?.clone();
        self.new_log(&m, NewLog::Asked, None);
        Ok(ReplyBody::Ack {
            rev: self.store.rev(),
        })
    }

    /// The current log becomes the previous one and an empty log starts; the entity's
    /// windows go back to their initial states and the alarms are cleared. A running job
    /// sees the new log at its next second and starts its windows over.
    fn new_log(&mut self, m: &Measurement, why: NewLog, on: Option<(Basis, LogHead)>) {
        let meas = m.id;
        let MeasKind::Spl { config } = &m.config.kind else {
            return;
        };
        let log = self
            .logs
            .live
            .entry(meas)
            .or_insert_with(|| Arc::new(Mutex::new(LeqLog::default())))
            .clone();
        let ended = {
            let mut l = leq_log::lock(&log);
            let mut next = l.next();
            // Before its file is started, whose header names them.
            if let Some((basis, head)) = on {
                next.set_basis(basis, head);
            }
            let mut ended = std::mem::replace(&mut *l, next);
            // Its rows waiting for their run's anchor are its last.
            ended.detach();
            ended
        };
        if let Some(run) = ended.run() {
            tracing::info!(
                "SPL meter {meas} ({}): new log ({why}); the one ended ran {:.0} s from {} ({} rows)",
                m.config.name,
                (run.until.0.saturating_sub(run.started_at.0)) as f64 / 1e9,
                ac2_proto::spl_log::utc_iso(run.started_at.0),
                ended.total()
            );
        }
        let ended = Arc::new(Mutex::new(ended));
        self.logs.ended.insert(meas, ended.clone());
        let next = self.log_info(m, &log).map(|info| LogSpec::new(info, log));
        self.hand_over(meas, ended, next);
        let calibrated = self.input_calibrated(config.input);
        let now = WallNs(wall_ns());
        let windows = leq_log::window_states(&config.leq, None, &[], calibrated, now);
        let peaks = leq_log::peak_states(&config.leq, None, None, calibrated, now);
        self.commit_spl_log(SplLog {
            meas,
            started_at: None,
            windows,
            peaks,
            alarms: Vec::new(),
        });
        self.autosave_changed();
    }

    /// Gives the log `ended` of meter `id` to the thread that keeps its files, which puts it
    /// on disk whole and sets it aside, whether or not it had a file; `next` is the log the
    /// meter goes on with. Called while the store still holds the meter as it logged.
    fn hand_over(&mut self, id: MeasId, ended: SharedLog, next: Option<LogSpec>) {
        leq_log::lock(&ended).detach();
        let st = self.store.state();
        let Some(mut info) = st
            .measurements
            .iter()
            .find(|m| m.id == id)
            .and_then(|m| self.log_info(m, &ended))
        else {
            return;
        };
        // The mic named now may be the one that ended it.
        if let Some(h) = leq_log::lock(&ended).head() {
            info.input = h.input;
            info.mic.clone_from(&h.mic);
            info.curve.clone_from(&h.curve);
        }
        let ended = LogSpec::new(info, ended);
        match self.meas_scope(id) {
            MeasScope::Session => {
                if let Some(a) = &self.autosave {
                    a.log_ended(ended, next);
                } else {
                    tracing::warn!(
                        "autosave is off: the ended SPL log is in memory only, as the \
                         previous log; export it to keep it"
                    );
                }
            }
            MeasScope::Rig => self.rig_log_ended(ended, next),
        }
    }

    /// Which log each SPL meter has, for the autosave's change check: a log's growth is
    /// not a change (the autosave appends it), another log is.
    pub(super) fn spl_log_ids(&self, scope: MeasScope) -> Vec<(MeasId, u64)> {
        let mut v: Vec<(MeasId, u64)> = self
            .logs
            .live
            .iter()
            .filter(|(id, _)| self.meas_scope(**id) == scope)
            .map(|(id, l)| (*id, leq_log::lock(l).id()))
            .collect();
        v.sort_by_key(|(id, _)| *id);
        v
    }

    /// The zone a log's header names: the zone's name when the host gives one, which reads
    /// every row's offset right across a change of daylight saving time; else the offset in
    /// force when the log started, the only one that stays true for the log.
    fn log_zone(&self, zone: &ac2_proto::model::TimeZone, started: WallNs) -> String {
        match &zone.name {
            Some(n) => n.clone(),
            None => ac2_proto::model::offset_label(self.s.local_clock.offset_s(started.0)),
        }
    }

    /// The mic `log`'s header names for `input`. A remote input's is known only while its rig
    /// is heard; until it is heard again the log keeps the one its rows were taken with.
    fn log_mic(&self, input: u16, log: &SharedLog) -> Option<String> {
        if ac2_proto::model::remote_slot(input).is_some() && self.remote_input_kind(input).is_none()
        {
            let log = leq_log::lock(log);
            let head = log.head().filter(|h| h.input == input)?;
            return head.mic.clone();
        }
        self.mic_as_declared(input)
    }

    /// What the header of `log`'s file names, `m` being its SPL meter.
    fn log_info(&self, m: &Measurement, log: &SharedLog) -> Option<SplLogInfo> {
        let MeasKind::Spl { config } = &m.config.kind else {
            return None;
        };
        let (started, curve) = {
            let l = leq_log::lock(log);
            (l.started(), l.curve())
        };
        Some(SplLogInfo {
            meas: m.id,
            name: m.config.name.clone(),
            input: config.input,
            mic: self.log_mic(config.input, log),
            curve,
            zone: self.log_zone(&self.store.state().rig.zone, started),
            started,
        })
    }

    /// Each SPL meter's log with what its file header names, by measurement.
    fn spl_log_infos(&self, scope: MeasScope) -> Vec<(SplLogInfo, &SharedLog)> {
        let st = self.store.state();
        let mut out: Vec<_> = self
            .logs
            .live
            .iter()
            .filter(|(id, _)| self.meas_scope(**id) == scope)
            .filter_map(|(id, log)| {
                let m = st.measurements.iter().find(|m| m.id == *id)?;
                Some((self.log_info(m, log)?, log))
            })
            .collect();
        out.sort_by_key(|(i, _)| i.meas);
        out
    }

    /// Every SPL meter's log as a session saves it.
    pub(super) fn saved_spl_logs(&self, scope: MeasScope) -> Vec<SavedSplLog> {
        self.spl_log_infos(scope)
            .into_iter()
            .map(|(info, log)| {
                let l = leq_log::lock(log);
                SavedSplLog {
                    info,
                    rows: l.rows(),
                    bands: l.band_rows(),
                    mark: l.exact_mark(),
                }
            })
            .collect()
    }

    /// Every SPL meter's log for the autosave to keep on disk; `resume` says where the
    /// files of restored logs stand.
    pub(super) fn spl_log_specs(&self, scope: MeasScope, resume: &[SplLogOnDisk]) -> Vec<LogSpec> {
        self.spl_log_infos(scope)
            .into_iter()
            .map(|(info, log)| {
                let on_disk = resume.iter().find(|r| r.meas == info.meas);
                LogSpec {
                    meas: info.meas,
                    log: log.clone(),
                    resume: on_disk.map(|r| Resume {
                        file: r.file.clone(),
                        rows: r.rows,
                        complete_len: r.complete_len,
                    }),
                    resume_bands: on_disk.and_then(|r| r.bands.as_ref()).map(|b| Resume {
                        file: b.file.clone(),
                        rows: b.rows,
                        complete_len: b.complete_len,
                    }),
                    info,
                }
            })
            .collect()
    }
}

impl Control {
    /// Band levels, dB SPL, per band (NaN where not measured) from `src`.
    fn band_levels(&self, src: &BandLevelSource) -> Result<[f64; BAND_COUNT], ProtoError> {
        match src {
            BandLevelSource::Levels { levels } => {
                if levels.len() != BAND_COUNT {
                    return Err(invalid(format!(
                        "band levels are {BAND_COUNT} values, 20 Hz … 10 kHz"
                    )));
                }
                if levels.iter().flatten().any(|l| !l.0.is_finite()) {
                    return Err(invalid("a band level must be finite"));
                }
                let mut out = [f64::NAN; BAND_COUNT];
                for (o, l) in out.iter_mut().zip(levels) {
                    if let Some(l) = l {
                        *o = l.0;
                    }
                }
                Ok(out)
            }
            BandLevelSource::Log { meas, from, until } => {
                if until <= from {
                    return Err(invalid("the span ends before it starts"));
                }
                let rows = self.band_rows_in(*meas, *from, *until)?;
                ac2_traces::band_log::span_average(&rows)
                    .levels()
                    .map_err(|g| invalid(format!("SPL meter {meas}: {g}")))
            }
        }
    }

    /// The band seconds of SPL meter `meas`'s current log starting in `[from, until)`.
    fn band_rows_in(
        &self,
        meas: MeasId,
        from: WallNs,
        until: WallNs,
    ) -> Result<Vec<ac2_traces::band_log::BandLogRow>, ProtoError> {
        let m = self.spl_meter(meas)?;
        let banded = matches!(&m.config.kind, MeasKind::Spl { config } if config.bands.is_some());
        let name = m.config.name.clone();
        let rows = self
            .logs
            .live
            .get(&meas)
            .map(|l| leq_log::lock(l).band_rows_in(from, until))
            .unwrap_or_default();
        // A band meter turned off keeps its log: only an empty span of a meter without one
        // says how to get a log.
        if rows.is_empty() && !banded {
            return Err(invalid(format!(
                "{name} has no band meter, so it logs no band levels: turn it on (Leq \
                 settings, or `ac2 spl bands set --preset finland-545-lf`), calibrate it, \
                 then measure the span again"
            )));
        }
        Ok(rows)
    }

    /// `spl.band_log_get`: a span of the meter's band log, averaged as a transfer takes it,
    /// with every `step`-th second.
    pub(super) fn spl_band_log_get(
        &self,
        meas: MeasId,
        from: WallNs,
        until: WallNs,
        step: Option<u32>,
    ) -> Result<ReplyBody, ProtoError> {
        let rows = self.band_rows_in(meas, from, until)?;
        ac2_traces::band_log::span_reply(meas, from, until, step, &rows)
            .map(|r| ReplyBody::SplBandLog(Box::new(r)))
            .map_err(invalid)
    }

    /// `spl.band_history_get`: chosen band windows over a span of the current band log,
    /// replayed from rows copied out of it (the job goes on logging).
    pub(super) fn spl_band_history_get(
        &self,
        meas: MeasId,
        ids: &[BandWindowId],
        span: HistorySpan,
    ) -> Result<ReplyBody, ProtoError> {
        let m = self.spl_meter(meas)?;
        let MeasKind::Spl { config } = &m.config.kind else {
            return Err(internal("SPL meter without its config"));
        };
        let Some(bands) = &config.bands else {
            return Err(invalid(format!("{} has no band meter", m.config.name)));
        };
        leq_history::check_span("spl.band_history_get", &span).map_err(invalid)?;
        let windows = band_history::chosen(bands, ids).map_err(invalid)?;
        let back = windows.iter().map(|w| w.seconds).max().unwrap_or(1);
        let (extent, (rows, from_log_start)) = match self.logs.live.get(&meas) {
            Some(l) => {
                let l = leq_log::lock(l);
                let rows = match span {
                    HistorySpan::Newest { seconds } => l.band_tail((seconds + back) as usize),
                    // The first second wanted is computed over the longest window before it.
                    HistorySpan::Range { from, to, .. } => {
                        l.band_rows_at(from.saturating_sub(u64::from(back)), to)
                    }
                };
                (l.band_extent(), rows)
            }
            None => (None, (Vec::new(), true)),
        };
        let mut h = band_history::history(meas, ids, &windows, &rows, from_log_start, span);
        h.first_second = extent.map(|e| e.first);
        h.last_second = extent.map(|e| e.last);
        h.log_start = extent.map(|e| e.start);
        h.log_until = extent.map(|e| e.until);
        Ok(ReplyBody::SplBandHistory(Box::new(h)))
    }

    /// `spl.band_transfer`: the transfer computed and stored in the band meter's
    /// configuration, applied as `meas.update` applies any change to it.
    pub(super) fn spl_band_transfer(
        &mut self,
        client: &Peer,
        meas: MeasId,
        foh: &BandLevelSource,
        at_place: &BandLevelSource,
        background: Option<&BandLevelSource>,
        place: &str,
    ) -> Result<ReplyBody, ProtoError> {
        BandTransferSet::check_place(place).map_err(invalid)?;
        let m = self.spl_meter(meas)?.clone();
        let MeasKind::Spl { config } = &m.config.kind else {
            return Err(invalid(format!("{meas} is not an SPL meter")));
        };
        if config.bands.is_none() {
            return Err(invalid(format!(
                "SPL meter {meas} has no band meter: enable it first"
            )));
        }
        let name = |id: MeasId| {
            self.spl_meter(id)
                .map_or_else(|_| format!("SPL meter {id}"), |m| m.config.name.clone())
        };
        if let Some(e) = ac2_proto::model::overlapping_spans(foh, at_place, background, place, name)
        {
            return Err(invalid(e));
        }
        let foh = self.band_levels(foh)?;
        let at_place = self.band_levels(at_place)?;
        let background = background.map(|b| self.band_levels(b)).transpose()?;
        let t = ac2_core::band_leq::Transfer::measure(&foh, &at_place, background.as_ref());
        let set = BandTransferSet {
            place: place.to_owned(),
            measured_at: WallNs(wall_ns()),
            origin: ac2_proto::model::TransferOrigin::Measured,
            bands: t.bands().map(crate::conv::band_transfer_band),
        };
        tracing::info!(
            "SPL meter {meas}: band transfer from {place} stored ({} of {BAND_COUNT} bands \
             measured)",
            set.bands
                .iter()
                .filter(|b| !matches!(b, ac2_proto::model::BandTransferBand::Missing))
                .count()
        );
        let mut config = m.config.clone();
        let base = m.edit_rev;
        if let MeasKind::Spl { config: c } = &mut config.kind
            && let Some(b) = &mut c.bands
        {
            b.transfer = Some(set);
        }
        self.execute(
            client,
            ac2_proto::Command::MeasUpdate { meas, base, config },
        )
    }
}
