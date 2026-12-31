//! `trace.mic_curve`: a mic curve put on a stored trace after its capture, or taken off.

use ac2_proto::model::CalEntry;
use ac2_traces::mic::MicCurveError;

use super::*;

impl Control {
    /// Puts the curve the calibration store holds for `mic` on the trace (a display edit),
    /// or takes the applied one off (`None`): the trace's own, or that of `input`, an input
    /// of its sweep.
    pub(in crate::control) fn trace_mic_curve(
        &mut self,
        id: TraceId,
        input: Option<u16>,
        curve: Option<MicCurveId>,
    ) -> Result<ReplyBody, ProtoError> {
        let t = self.trace_meta(id)?.clone();
        let own = match t.source {
            TraceSource::Sweep {
                measurement_input, ..
            } => Some(measurement_input),
            _ => None,
        };
        match input {
            Some(i) if own != Some(i) => self.crosstalk_mic_curve(t, i, curve),
            _ => self.own_mic_curve(t, own, curve),
        }
    }

    /// `swept`: the measurement input of a sweep's trace.
    fn own_mic_curve(
        &mut self,
        mut t: TraceMeta,
        swept: Option<u16>,
        curve: Option<MicCurveId>,
    ) -> Result<ReplyBody, ProtoError> {
        let id = t.id;
        mic::check(&t).map_err(|e| refusal(&format!("trace {id}"), &e))?;
        let k = match curve {
            None if t.mic_curve.is_none() => {
                return Err(missing(format!(
                    "trace {id} has no mic curve applied after capture"
                )));
            }
            None => {
                t.mic_curve = None;
                tracing::info!("trace {id}: mic curve removed");
                None
            }
            Some(m) => {
                // Normalised where the trace's level calibration was read (the calibrator
                // tone was read uncorrected, so 0 dB there counts nothing twice), else where
                // the mic's newest calibration was, else at 1 kHz — the live rule (Q7 §3).
                // A sweep's level is no SPL and its trace names no calibration: its input's.
                let cal = match &t.cal {
                    CalState::Calibrated { key, .. } => {
                        let cals = &self.store.state().calibrations;
                        cals.iter().find(|e| e.key == *key).cloned()
                    }
                    CalState::Uncalibrated => swept.and_then(|i| self.mic_cal(i, &m)),
                };
                let (applied, k) = self.library_curve(&m, cal)?;
                tracing::info!(
                    "trace {id}: mic curve of {m:?} applied (0 dB at {} Hz)",
                    applied.f_norm.0
                );
                t.mic_curve = Some(applied);
                Some(k)
            }
        };
        self.traces.set_mic_curve(id, k);
        self.commit(Change::Trace(Patch::Set(t.clone())));
        // The curve corrects the trace's columns as a math trace combines them.
        self.restart_maths_naming(Operand::Trace { trace: id });
        Ok(ReplyBody::Trace(t))
    }

    /// The curve of an undriven input's mic, which its crosstalk is corrected by. No math
    /// trace combines crosstalk, so none is recomputed.
    fn crosstalk_mic_curve(
        &mut self,
        mut t: TraceMeta,
        input: u16,
        curve: Option<MicCurveId>,
    ) -> Result<ReplyBody, ProtoError> {
        let id = t.id;
        let words = ac2_proto::model::input_words(input);
        let Some((at, x)) = self.traces.sweep(id).and_then(|s| {
            s.crosstalk
                .iter()
                .enumerate()
                .find(|(_, x)| x.input == input)
        }) else {
            return Err(invalid(format!(
                "{words} is no crosstalk input of trace {id}"
            )));
        };
        let what = format!("trace {id}, crosstalk {}", x.name);
        mic::check_undriven(&t, x).map_err(|e| refusal(&what, &e))?;
        if curve.is_none() && x.mic_curve.is_none() {
            return Err(missing(format!(
                "{what} has no mic curve applied after capture"
            )));
        }
        let put = match curve {
            None => {
                tracing::info!("{what}: mic curve removed");
                None
            }
            Some(m) => {
                // As a run normalises it: where the calibration of the mic now on that input
                // was read. The trace's own calibration is the measurement input's.
                let cal = self.mic_cal(input, &m);
                let put = self.library_curve(&m, cal)?;
                tracing::info!(
                    "{what}: mic curve of {m:?} applied (0 dB at {} Hz)",
                    put.0.f_norm.0
                );
                Some(put)
            }
        };
        t.crosstalk_mic_rev = t.crosstalk_mic_rev.wrapping_add(1);
        self.traces.put_crosstalk_mic(id, at, put);
        self.commit(Change::Trace(Patch::Set(t.clone())));
        Ok(ReplyBody::Trace(t))
    }

    /// The calibration in use on `input`, when it is of the mic whose curve `m` is.
    fn mic_cal(&self, input: u16, m: &MicCurveId) -> Option<CalEntry> {
        let rt = self.stream.as_ref()?;
        let cal = self.input_cal(rt, input).spl_entry?;
        (cal.key.mic == m.mic).then_some(cal)
    }

    /// The curve `m` of the mic library as a trace takes it: 0 dB where `cal` was read, else
    /// where the mic's newest calibration was, else at 1 kHz.
    fn library_curve(
        &self,
        m: &MicCurveId,
        cal: Option<CalEntry>,
    ) -> Result<(Box<TraceMicCurve>, Correction), ProtoError> {
        let st = self.store.state();
        let curve = ac2_proto::cal::curve(&st.mics, &m.mic, &m.label)
            .ok_or_else(|| {
                let stored = ac2_proto::cal::mic(&st.mics, &m.mic).map_or_else(
                    || "none".to_owned(),
                    |x| {
                        x.curves
                            .iter()
                            .map(|c| c.label.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    },
                );
                missing(format!(
                    "no mic curve {:?} for mic {:?} in the mic library (stored: {stored}; \
                     import one with `ac2 cal curve import`)",
                    m.label, m.mic
                ))
            })?
            .clone();
        let Some(points) = self.cal.curve(&m.mic, &m.label).cloned() else {
            return Err(internal(format!(
                "the mic curve {:?} of {:?} has no points",
                m.label, m.mic
            )));
        };
        let newest = || {
            st.calibrations
                .iter()
                .filter(|e| e.key.mic == m.mic)
                .max_by_key(|e| e.spl.calibrated_at)
        };
        let f_norm = crate::calstore::f_norm(cal.as_ref().or_else(newest));
        let applied = Box::new(TraceMicCurve {
            mic: m.mic.clone(),
            curve,
            f_norm: Hz(f_norm),
        });
        Ok((applied, points.normalised(f_norm)))
    }
}

fn refusal(what: &str, e: &MicCurveError) -> ProtoError {
    let code = match e {
        MicCurveError::Target => ErrorCode::Invalid,
        MicCurveError::InColumns { .. } | MicCurveError::Locked => ErrorCode::Refused,
    };
    perr(code, format!("{what}: {e}"))
}
