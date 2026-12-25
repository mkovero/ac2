//! Delay finder and tracking for a transfer job (design Q1), on the raw, unaligned
//! reference / measurement pair: the finder's result is the absolute delay, never relative
//! to the delay the MTW currently applies.

use std::collections::VecDeque;

use ac2_core::delay::{
    Agreement, Band, Block as DBlock, Confidence, DelayStream, FinderConfig, FinderResult,
    NoEstimateReason, Outcome, Tracker, find, find_auto,
};

use crate::conv::FindBand;

/// Longest observation `delay.find` accepts (decision D2: the sub band's 8 s choice).
pub(crate) const MAX_OBSERVATION_S: f64 = 8.0;
/// Seconds of raw audio kept for `delay.find`: the longest observation plus the ±1 s search
/// span on both sides, with margin.
const HISTORY_S: f64 = MAX_OBSERVATION_S + 3.0;
/// Default observation of an auto-band run: the longest band default (sub), so that the sub
/// band, tried last, has its full observation when the higher bands refuse.
const AUTO_OBSERVATION_S: f64 = 4.0;

pub(crate) struct Finder {
    fs: f64,
    cap: usize,
    reference: VecDeque<f32>,
    measurement: VecDeque<f32>,
    start: u64,
    /// Band tracking runs in: the band of the last finding that was not refused.
    track_band: Band,
    tracking: Option<(DelayStream, Tracker)>,
    /// The stream above only watches: it follows the arrival and moves no delay.
    watching: bool,
    /// The arrival as the watch last saw it, samples.
    watched: Option<f64>,
    /// An ambiguous finding awaits the operator's pick (decision 1c): tracking observes
    /// nothing until it is resolved, so it cannot move the delay to one of the candidates
    /// on its own.
    paused: bool,
    /// The clocks between two rigs are apart: the delay slides with them, so tracking
    /// observes nothing and the held delay stays what the relock starts from. The history
    /// keeps filling, so a find right after has audio.
    clock_hold: bool,
    /// After a clock hold, tracking's first agreement (or ambiguity) is reported: the newest
    /// accepted delay, fractional samples, and the end of its window, not yet confirmed by
    /// the next one.
    relocking: Option<Option<(f64, u64)>>,
    /// The generator's last start or stop and the sample it is placed at: the newest one
    /// held when the job heard of it, never later than the audio it changed (that comes back
    /// through the output and the loop after the command).
    edge: Option<(GeneratorEdge, u64)>,
}

/// The generator started or stopped sounding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GeneratorEdge {
    Started,
    Stopped,
}

/// What `delay.find` came to.
#[derive(Debug)]
pub(crate) enum Found {
    /// The finder ran on the newest audio.
    Ran(Box<FinderResult>),
    /// The generator stopped within the audio a find of `band` would read: the reference is
    /// its tail and silence, and the correlation of the rest ranks noise peaks as arrivals.
    /// Said instead of running.
    GeneratorStopped { band: Band, observation_s: f64 },
}

/// A find made while the reference is below its floor: whatever stopped the finder (no
/// audio taken in, no peak in the noise), the silent reference is the cause, said first.
pub(crate) fn name_silent_reference(found: &mut Result<Found, String>) {
    if let Ok(Found::Ran(r)) = found
        && let Outcome::NoEstimate { reasons } = &mut r.outcome
        && !reasons.contains(&NoEstimateReason::NoReference)
    {
        reasons.insert(0, NoEstimateReason::NoReference);
    }
}

#[cfg(test)]
impl Found {
    pub(crate) fn ran(self) -> FinderResult {
        match self {
            Found::Ran(r) => *r,
            other => panic!("the finder did not run: {other:?}"),
        }
    }
}

/// Audio a find skips after the generator starts, seconds: its 20 ms fade-in, and the
/// output and capture latency between the edge's placement and its sound.
const START_SETTLE_S: f64 = 0.1;

/// What one block told tracking.
#[derive(Debug, Default)]
pub(crate) struct Pushed {
    /// A new tracked delay, samples.
    pub(crate) moved: Option<f64>,
    /// After a clock hold: tracking agreed again or found the delay ambiguous.
    pub(crate) relock: Option<RelockSeen>,
}

/// How tracking relocked after a clock hold.
#[derive(Debug)]
pub(crate) enum RelockSeen {
    /// Two windows agreed on the arrival (moved or not).
    Agreed,
    /// The full search found it ambiguous: tracking pauses for the operator's pick, as
    /// after an ambiguous `delay.find`.
    Ambiguous(Box<FinderResult>),
}

impl Finder {
    pub(crate) fn new(fs: f64) -> Self {
        Self {
            fs,
            cap: (HISTORY_S * fs) as usize,
            reference: VecDeque::new(),
            measurement: VecDeque::new(),
            start: 0,
            track_band: Band::FullRange,
            tracking: None,
            watching: false,
            watched: None,
            paused: false,
            clock_hold: false,
            relocking: None,
            edge: None,
        }
    }

    /// The generator started or stopped. With no audio held yet, everything that follows
    /// is after it, and an older edge is out of reach too.
    pub(crate) fn generator_edge(&mut self, edge: GeneratorEdge) {
        self.edge =
            (!self.reference.is_empty()).then(|| (edge, self.start + self.reference.len() as u64));
    }

    /// A stream gap: nothing before it can be spliced onto what follows.
    pub(crate) fn restart(&mut self) {
        self.reference.clear();
        self.measurement.clear();
        if let Some((s, t)) = &mut self.tracking {
            s.reset();
            t.reset();
        }
    }

    /// Appends a block; says whether tracking moved the delay (samples) or relocked.
    pub(crate) fn push(&mut self, start: u64, r: &[f32], m: &[f32]) -> Pushed {
        if self.reference.is_empty() || start != self.start + self.reference.len() as u64 {
            self.reference.clear();
            self.measurement.clear();
            self.start = start;
        }
        // Room is made before appending, so the history never outgrows the capacity reserved
        // for it (a deque past its capacity doubles it: 8 MB more per channel at 96 kHz).
        let keep = r.len().min(m.len()).min(self.cap);
        let excess = (self.reference.len() + keep).saturating_sub(self.cap);
        self.reference.drain(..excess);
        self.measurement.drain(..excess);
        self.start += excess as u64;
        if self.reference.is_empty() {
            self.start = start + (r.len() - keep) as u64;
        }
        self.reference
            .reserve_exact(self.cap - self.reference.len());
        self.measurement
            .reserve_exact(self.cap - self.measurement.len());
        self.reference.extend(&r[r.len() - keep..]);
        self.measurement.extend(&m[m.len() - keep..]);
        let mut out = Pushed::default();
        if self.paused || self.clock_hold {
            return out;
        }
        let Some((stream, tracker)) = self.tracking.as_mut() else {
            return out;
        };
        stream.push_ref(DBlock { start, samples: r });
        stream.push_meas(DBlock { start, samples: m });
        let agreement = Agreement::for_band(self.track_band, self.fs).samples;
        loop {
            match stream.poll_tracking(tracker.held()) {
                Ok(Some(res)) => {
                    let moved = tracker.observe(&res);
                    if self.watching {
                        self.watched = moved.or(self.watched);
                        continue;
                    }
                    if moved.is_some() {
                        out.moved = moved;
                    }
                    let held = tracker.held();
                    let Some(prev) = &mut self.relocking else {
                        continue;
                    };
                    match &res.outcome {
                        Outcome::Ambiguous { .. } => {
                            self.relocking = None;
                            self.paused = true;
                            out.relock = Some(RelockSeen::Ambiguous(Box::new(res)));
                            break;
                        }
                        Outcome::Accepted { first, .. } => {
                            // Agreed only as the tracker agrees: on two windows that share no
                            // samples, and on the delay it holds. Otherwise a pair the tracker
                            // refused would report the old delay as found again while the
                            // move it is about to make comes later.
                            let d = first.delay_frac;
                            let pair = prev.is_some_and(|(p, end)| {
                                res.meas_window.start >= end && (d - p).abs() <= agreement
                            });
                            let on_held = held.is_some_and(|h| (d - h as f64).abs() <= agreement);
                            if moved.is_some() || (pair && on_held) {
                                self.relocking = None;
                                out.relock = Some(RelockSeen::Agreed);
                            } else {
                                *prev = Some((d, res.meas_window.end));
                            }
                        }
                        // As the tracker: a window without an estimate breaks the pair.
                        Outcome::NoEstimate { .. } => *prev = None,
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    tracing::warn!("delay tracking: {e}");
                    break;
                }
            }
        }
        out
    }

    /// Holds tracking while the clocks between two rigs are apart, or releases it. On
    /// release tracking starts over from the held delay (the audio of the hold cannot be
    /// spliced onto what follows), and with `relock` its first agreement is reported.
    pub(crate) fn clock_hold(&mut self, hold: bool, relock: bool) {
        if self.clock_hold && !hold {
            if let Some((s, t)) = &mut self.tracking {
                s.reset();
                t.reset();
                if self.watching {
                    t.set_held(None);
                    self.watched = None;
                }
            }
            self.relocking = (relock && self.tracking()).then_some(None);
        }
        if hold {
            self.relocking = None;
        }
        self.clock_hold = hold;
    }

    /// Tracking is on.
    pub(crate) fn tracking(&self) -> bool {
        self.tracking.is_some() && !self.watching
    }

    /// Turns tracking on (from the held delay) or off, a watch with it.
    pub(crate) fn track(&mut self, enabled: bool, held: i64) {
        self.start_stream(enabled, Some(held));
        self.watching = false;
        self.watched = None;
    }

    /// With tracking off, follows the arrival without moving the delay: what the operator
    /// set stays, and [`Self::watched`] says where the audio arrives. It holds nothing at
    /// first: the applied delay need not be the arrival.
    pub(crate) fn watch(&mut self, on: bool) {
        if self.tracking() || on == self.watching {
            return;
        }
        self.start_stream(on, None);
        self.watching = on;
        self.watched = None;
    }

    /// The arrival a watch follows, samples, once two windows agreed on one.
    pub(crate) fn watched(&self) -> Option<f64> {
        self.watched
    }

    /// The remote input slipped by `by` samples: a watched arrival moved by exactly that.
    pub(crate) fn watch_slipped(&mut self, by: i64) {
        if let (true, Some((_, t))) = (self.watching, &mut self.tracking) {
            t.set_held(t.held().map(|h| h + by));
            self.watched = self.watched.map(|w| w + by as f64);
        }
    }

    fn start_stream(&mut self, enabled: bool, held: Option<i64>) {
        self.tracking = if enabled {
            match DelayStream::new(FinderConfig::new(self.fs, self.track_band)) {
                Ok(s) => {
                    let mut t = Tracker::new(Agreement::for_band(self.track_band, self.fs));
                    t.set_held(held);
                    Some((s, t))
                }
                Err(e) => {
                    tracing::warn!("delay tracking not started: {e}");
                    None
                }
            }
        } else {
            None
        };
    }

    /// Pauses tracking while an ambiguous finding awaits a pick, or resumes it. A resumed
    /// stream starts over: the audio skipped while paused cannot be spliced onto what
    /// follows, and a result pending from before the pause no longer compares.
    pub(crate) fn set_paused(&mut self, paused: bool) {
        if self.paused
            && !paused
            && let Some((s, t)) = &mut self.tracking
        {
            s.reset();
            t.reset();
        }
        self.paused = paused;
    }

    /// Tracking is paused (an ambiguous finding awaits a pick).
    #[cfg(test)]
    pub(crate) fn paused(&self) -> bool {
        self.paused
    }

    /// The operator set the delay.
    pub(crate) fn set_held(&mut self, held: i64) {
        if let (false, Some((_, t))) = (self.watching, &mut self.tracking) {
            t.set_held(Some(held));
        }
    }

    /// Runs the finder on the newest observation that has reference coverage for every lag
    /// of the ±1 s search. `observation` (seconds) asks for exactly that block; `None` takes
    /// what has been captured, up to the band's default. Too little audio is a refusal
    /// (`ObservationTooShort`), not an error; `Err` is a configuration the finder rejects.
    /// A finding that is not refused moves tracking to its band. A new finding resumes
    /// tracking unless it is ambiguous, which pauses it until the operator picks.
    pub(crate) fn find(
        &mut self,
        band: FindBand,
        observation: Option<f64>,
        held: i64,
    ) -> Result<Found, String> {
        let (core_band, default_s) = match band {
            FindBand::Auto => (Band::FullRange, AUTO_OBSERVATION_S),
            FindBand::Band(b) => (b, b.class().default_observation_s()),
        };
        let mut cfg = FinderConfig::new(self.fs, core_band);
        cfg.observation_s = observation;
        cfg.validate().map_err(|e| e.to_string())?;
        let lead = cfg.search.max.max(0) as usize;
        let tail = cfg.search.min.min(0).unsigned_abs() as usize;
        let total = self.measurement.len();
        let reach =
            (observation.unwrap_or(default_s) * self.fs).round() as u64 + (lead + tail) as u64;
        let end = self.start + total as u64;
        // A start leaves the window to the audio after it; a stop has nothing after it to
        // find against.
        let skip = match self.edge {
            Some((GeneratorEdge::Stopped, at)) if at + reach > end => {
                return Ok(Found::GeneratorStopped {
                    band: core_band,
                    observation_s: observation.unwrap_or(default_s),
                });
            }
            Some((GeneratorEdge::Started, at)) => {
                let settled = at + (START_SETTLE_S * self.fs).round() as u64;
                settled.saturating_sub(self.start).min(total as u64) as usize
            }
            _ => 0,
        };
        let room = (total - skip).saturating_sub(lead + tail);
        let (want, need) = match observation {
            Some(s) => {
                let n = (s * self.fs).round() as usize;
                (n, n.max(cfg.min_observation_len()))
            }
            None => (
                (default_s * self.fs).round() as usize,
                cfg.min_observation_len(),
            ),
        };
        if room < need {
            self.set_paused(false);
            return Ok(Found::Ran(Box::new(FinderResult {
                outcome: Outcome::NoEstimate {
                    reasons: vec![NoEstimateReason::ObservationTooShort],
                },
                candidates: Vec::new(),
                confidence: Confidence {
                    psr_db: f64::NAN,
                    psr_acq_db: f64::NAN,
                    band_snr_db: f64::NAN,
                    excited_fraction: f64::NAN,
                    pulse_width: f64::NAN,
                    nominal_width: f64::NAN,
                    period: None,
                    refinement_window: None,
                },
                band: core_band,
                meas_window: end - room as u64..end,
            })));
        }
        let lm = room.min(want);
        let m0 = total - tail - lm;
        let r0 = m0 - lead;
        let r: Vec<f32> = self.reference.range(r0..).copied().collect();
        let m: Vec<f32> = self.measurement.range(m0..m0 + lm).copied().collect();
        let rb = DBlock {
            start: self.start + r0 as u64,
            samples: &r,
        };
        let mb = DBlock {
            start: self.start + m0 as u64,
            samples: &m,
        };
        // Its plans and buffers are not kept for the next find: up to a third of a gigabyte
        // at 96 kHz, and an operator asks now and then.
        let res = match band {
            FindBand::Auto => find_auto(rb, mb, &cfg),
            FindBand::Band(_) => find(rb, mb, &cfg),
        }
        .map_err(|e| e.to_string())?;
        if !matches!(res.outcome, Outcome::NoEstimate { .. }) && res.band != self.track_band {
            self.track_band = res.band;
            if self.watching {
                self.start_stream(true, None);
                self.watched = None;
            } else if self.tracking() {
                self.track(true, held);
            }
        }
        self.set_paused(matches!(res.outcome, Outcome::Ambiguous { .. }));
        Ok(Found::Ran(Box::new(res)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(n: usize, seed: u64) -> Vec<f32> {
        let mut x = seed;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x as f64 / u64::MAX as f64 * 2.0 - 1.0) as f32 * 0.5
            })
            .collect()
    }

    #[test]
    fn naming_the_silent_reference_puts_it_first_once() {
        let mut f = Finder::new(48_000.0);
        let r = noise(48_000, 1);
        f.push(0, &r, &r);
        let mut found = f.find(FindBand::Auto, None, 0);
        name_silent_reference(&mut found);
        name_silent_reference(&mut found);
        assert_eq!(
            found.expect("valid config").ran().outcome,
            Outcome::NoEstimate {
                reasons: vec![
                    NoEstimateReason::NoReference,
                    NoEstimateReason::ObservationTooShort
                ]
            }
        );
    }

    #[test]
    fn too_little_audio_is_a_typed_refusal() {
        let mut f = Finder::new(48_000.0);
        let r = noise(48_000, 1);
        f.push(0, &r, &r);
        let res = f.find(FindBand::Auto, None, 0).expect("valid config").ran();
        assert_eq!(
            res.outcome,
            Outcome::NoEstimate {
                reasons: vec![NoEstimateReason::ObservationTooShort]
            }
        );
        // An explicit sub observation needs that much audio beyond the search span.
        let r = noise(48_000 * 5, 2);
        f.push(48_000, &r, &r);
        let res = f
            .find(FindBand::Band(Band::Sub), Some(8.0), 0)
            .expect("valid config")
            .ran();
        assert!(matches!(res.outcome, Outcome::NoEstimate { .. }));
    }

    #[test]
    fn finds_a_delay_in_the_requested_band_and_tracks_there() {
        let fs = 48_000.0;
        let mut f = Finder::new(fs);
        let d = 120;
        let r = noise(48_000 * 4, 3);
        let m: Vec<f32> = std::iter::repeat_n(0.0, d)
            .chain(r.iter().copied())
            .take(r.len())
            .collect();
        f.push(0, &r, &m);
        let res = f
            .find(FindBand::Band(Band::Mid), None, 0)
            .expect("valid config")
            .ran();
        let pick = res.pick().expect("an estimate");
        assert!((pick.delay_frac - d as f64).abs() < 1.0, "{res:?}");
        assert_eq!(res.band, Band::Mid);
        assert_eq!(f.track_band, Band::Mid);
        // Observation: the mid band's default.
        assert_eq!(res.meas_window.end - res.meas_window.start, 24_000);
    }

    /// `r` through paths `(delay samples, gain)`, plus noise 30 dB down.
    fn paths(r: &[f32], arrivals: &[(usize, f32)], seed: u64) -> Vec<f32> {
        let n = noise(r.len(), seed);
        (0..r.len())
            .map(|i| {
                arrivals
                    .iter()
                    .filter(|(d, _)| i >= *d)
                    .map(|(d, g)| g * r[i - d])
                    .sum::<f32>()
                    + 0.03 * n[i]
            })
            .collect()
    }

    #[test]
    fn an_ambiguous_finding_pauses_tracking_until_resolved() {
        let fs = 48_000.0;
        let mut f = Finder::new(fs);
        f.track(true, 0);
        // A direct arrival 12.3 dB under the strongest: within 2 dB of the first-arrival
        // threshold, so the finder will not choose for the operator.
        let r = noise(48_000 * 4, 5);
        let gain = 10f32.powf(-12.3 / 20.0);
        let m = paths(&r, &[(300, gain), (500, 1.0)], 6);
        assert_eq!(f.push(0, &r, &m).moved, None);
        let res = f
            .find(FindBand::Band(Band::FullRange), None, 0)
            .expect("valid config")
            .ran();
        assert!(
            matches!(res.outcome, Outcome::Ambiguous { .. }),
            "{:?}",
            res.outcome
        );
        assert!(f.paused());

        // The room changes to one clean arrival: tracking would lock onto it within two
        // windows, but it waits for the operator.
        let clean = |seed: u64| {
            let r = noise(48_000 * 2, seed);
            let m = paths(&r, &[(500, 1.0)], seed + 1);
            (r, m)
        };
        let mut start = r.len() as u64;
        for seed in [10, 20] {
            let (r, m) = clean(seed);
            assert_eq!(f.push(start, &r, &m).moved, None, "paused tracking moved");
            start += r.len() as u64;
        }

        // The operator picks (insert / set): tracking resumes and follows the room again.
        f.set_held(300);
        f.set_paused(false);
        let mut moved = None;
        for seed in [30, 40] {
            let (r, m) = clean(seed);
            moved = moved.or(f.push(start, &r, &m).moved);
            start += r.len() as u64;
        }
        assert_eq!(moved.map(f64::round), Some(500.0));
    }

    /// A stop inside the audio a find reads is said instead of searched; once the window has
    /// moved past it, the finder runs again.
    #[test]
    fn a_find_across_a_stop_says_so_and_one_after_it_runs() {
        let mut f = Finder::new(48_000.0);
        let r = noise(48_000 * 4, 7);
        let m = paths(&r, &[(120, 1.0)], 8);
        f.push(0, &r, &m);
        f.generator_edge(GeneratorEdge::Stopped);
        let quiet = vec![0.0; 48_000];
        f.push(r.len() as u64, &quiet, &quiet);
        let found = f
            .find(FindBand::Band(Band::FullRange), None, 0)
            .expect("valid config");
        assert!(
            matches!(
                found,
                Found::GeneratorStopped {
                    band: Band::FullRange,
                    ..
                }
            ),
            "{found:?}"
        );
        let r2 = noise(48_000 * 3, 9);
        let m2 = paths(&r2, &[(120, 1.0)], 10);
        f.push((r.len() + quiet.len()) as u64, &r2, &m2);
        let res = f
            .find(FindBand::Band(Band::FullRange), None, 0)
            .expect("valid config")
            .ran();
        assert_eq!(res.accepted().map(|a| a.delay), Some(120), "{res:?}");
    }

    /// After a start, a find reads only the audio after it: too little of it yet is too
    /// short an observation, not a search across the silence before.
    #[test]
    fn a_find_after_a_start_reads_only_what_follows_it() {
        let mut f = Finder::new(48_000.0);
        let quiet = vec![0.0; 48_000 * 4];
        f.push(0, &quiet, &quiet);
        f.generator_edge(GeneratorEdge::Started);
        let r = noise(48_000, 7);
        let m = paths(&r, &[(120, 1.0)], 8);
        f.push(quiet.len() as u64, &r, &m);
        let res = f
            .find(FindBand::Band(Band::FullRange), None, 0)
            .expect("valid config")
            .ran();
        assert_eq!(
            res.outcome,
            Outcome::NoEstimate {
                reasons: vec![NoEstimateReason::ObservationTooShort]
            }
        );
        let r2 = noise(48_000 * 2, 9);
        let m2 = paths(&r2, &[(120, 1.0)], 10);
        f.push((quiet.len() + r.len()) as u64, &r2, &m2);
        let res = f
            .find(FindBand::Band(Band::FullRange), None, 0)
            .expect("valid config")
            .ran();
        assert_eq!(res.accepted().map(|a| a.delay), Some(120), "{res:?}");
    }

    #[test]
    fn a_new_finding_that_is_not_ambiguous_resumes_tracking() {
        let mut f = Finder::new(48_000.0);
        f.track(true, 0);
        f.set_paused(true);
        let r = noise(48_000 * 4, 7);
        let m = paths(&r, &[(120, 1.0)], 8);
        f.push(0, &r, &m);
        let res = f
            .find(FindBand::Band(Band::FullRange), None, 0)
            .expect("valid config")
            .ran();
        assert!(matches!(res.outcome, Outcome::Accepted { .. }), "{res:?}");
        assert!(!f.paused());
    }

    /// Tracking follows a jump far outside the region it searches while holding a delay.
    #[test]
    fn tracking_relocks_after_a_far_jump() {
        let fs = 48_000.0;
        let mut f = Finder::new(fs);
        f.track(true, 0);
        let r = noise(48_000 * 6, 21);
        let change = 48_000 * 4;
        let near = paths(&r, &[(412, 1.0)], 22);
        let far = paths(&r, &[(30_000, 1.0)], 23);
        let m: Vec<f32> = (0..r.len())
            .map(|i| if i < change { near[i] } else { far[i] })
            .collect();
        let mut moves = Vec::new();
        for (i, (rc, mc)) in r.chunks(1024).zip(m.chunks(1024)).enumerate() {
            if let Some(d) = f.push(i as u64 * 1024, rc, mc).moved {
                moves.push((i * 1024, d));
            }
        }
        let ds: Vec<i64> = moves.iter().map(|&(_, d)| d.round() as i64).collect();
        assert_eq!(ds, vec![412, 30_000], "{moves:?}");
        assert!(moves[1].0 >= change);
    }

    /// Past its length the history slides without growing, and stays aligned: a finding on
    /// the newest audio after many seconds still reads the true delay.
    #[test]
    fn history_slides_in_its_reserved_capacity() {
        let fs = 48_000.0;
        let mut f = Finder::new(fs);
        let d = 77;
        let r = noise(48_000 * 13, 9);
        let m = paths(&r, &[(d, 1.0)], 10);
        for (i, (rc, mc)) in r.chunks(1000).zip(m.chunks(1000)).enumerate() {
            f.push(i as u64 * 1000, rc, mc);
        }
        assert_eq!(f.reference.len(), f.cap);
        assert_eq!(f.start, r.len() as u64 - f.cap as u64);
        assert!(
            f.reference.capacity() < f.cap + 1000,
            "{}",
            f.reference.capacity()
        );
        let res = f
            .find(FindBand::Band(Band::FullRange), None, 0)
            .expect("valid config")
            .ran();
        assert_eq!(res.accepted().map(|a| a.delay), Some(d as i64), "{res:?}");
        // a block longer than the whole history keeps its newest samples
        let long = noise(f.cap + 500, 11);
        let start = r.len() as u64;
        f.push(start, &long, &long);
        assert_eq!(f.start, start + 500);
        assert_eq!(f.reference.back(), long.last());
    }

    #[test]
    fn invalid_band_is_an_error() {
        let mut f = Finder::new(48_000.0);
        let bad = Band::Custom {
            lo_hz: 500.0,
            hi_hz: 100.0,
        };
        assert!(f.find(FindBand::Band(bad), None, 0).is_err());
    }
}
