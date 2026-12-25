//! How often the link drains, wakes and keeps frames: meter and display pacing.

use super::*;

/// `old`'s `leq` frames that `new` replaces with a newer one or drops, as a snapshot of
/// their own; `None` when every one of them is still in `new`.
pub(super) fn leq_only(old: &DataSnapshot, new: &DataSnapshot) -> Option<DataSnapshot> {
    let frames: BTreeMap<Arc<str>, ac2_client::TopicFrame> = old
        .latest
        .frames
        .iter()
        .filter(|(k, f)| {
            matches!(
                f.topic,
                Topic::Data {
                    stream: Stream::Leq,
                    ..
                }
            ) && new
                .latest
                .frames
                .get(*k)
                .is_none_or(|n| n.frame.stamp.seq != f.frame.stamp.seq)
        })
        .map(|(k, f)| (k.clone(), f.clone()))
        .collect();
    (!frames.is_empty()).then(|| DataSnapshot {
        latest: Latest {
            frames,
            ..old.latest.clone()
        },
        grids: BTreeMap::new(),
        drained: old.drained,
    })
}

/// Whether two mirror views differ in anything the UI shows, keepalive time aside. The
/// daemon's silence is judged from `responding` flips, which wake the UI on their own.
pub fn mirror_differs(a: &MirrorView, b: &MirrorView) -> bool {
    let state = match (&a.state, &b.state) {
        (Some(x), Some(y)) => !Arc::ptr_eq(x, y),
        (None, None) => false,
        _ => true,
    };
    state
        || a.phase != b.phase
        || a.restoring != b.restoring
        || a.incarnation != b.incarnation
        || a.stream_epoch != b.stream_epoch
        || a.rev != b.rev
        || a.generator != b.generator
        || a.timing != b.timing
        || a.clock_offset_ns.is_some() != b.clock_offset_ns.is_some()
        || a.snapshots != b.snapshots
        || a.since_requests != b.since_requests
        || a.incarnation_changes != b.incarnation_changes
        || a.client_id != b.client_id
        || health_shown(a) != health_shown(b)
}

/// Host, whole-percent CPU, whole-percent callback load, xruns.
type HealthShown<'a> = (&'a str, Option<i64>, Option<i64>, Option<u64>);

/// What the health meter shows of the daemon's figures, in whole percent: the finer
/// figures behind it change with every keepalive and would wake the UI for nothing.
fn health_shown(v: &MirrorView) -> Option<HealthShown<'_>> {
    let pct = |x: f64| (x * 100.0).round() as i64;
    v.health.as_ref().map(|h| {
        (
            h.host.as_str(),
            h.cpu.map(pct),
            h.audio.and_then(|a| a.load).map(pct),
            h.audio.map(|a| a.xruns),
        )
    })
}

/// Equal frame bodies, a meter's NaN (no reading) equal to itself: an absent remote input's
/// columns are NaN in every levels frame and must not wake the UI each time.
fn same_data(a: &ac2_proto::FrameData, b: &ac2_proto::FrameData) -> bool {
    use ac2_proto::FrameData;
    use ac2_proto::frame::{HoldFrame, LevelsFrame, StreamLevelsFrame};
    let bits = |x: &[f32], y: &[f32]| {
        x.len() == y.len() && x.iter().zip(y).all(|(p, q)| p.to_bits() == q.to_bits())
    };
    match (a, b) {
        (FrameData::StreamLevels(x), FrameData::StreamLevels(y)) => {
            let StreamLevelsFrame {
                meta,
                peak,
                rms,
                clip,
                ppm,
                true_peak,
                max,
                overs,
                pair_levels,
                loudness,
            } = x;
            *meta == y.meta
                && *clip == y.clip
                && *overs == y.overs
                && *pair_levels == y.pair_levels
                && *loudness == y.loudness
                && bits(peak, &y.peak)
                && bits(rms, &y.rms)
                && bits(ppm, &y.ppm)
                && bits(true_peak, &y.true_peak)
                && bits(max, &y.max)
        }
        (FrameData::Levels(x), FrameData::Levels(y)) => {
            let LevelsFrame {
                meas,
                meta,
                peak,
                rms,
                clip,
            } = x;
            *meas == y.meas
                && *meta == y.meta
                && *clip == y.clip
                && bits(peak, &y.peak)
                && bits(rms, &y.rms)
        }
        // A column with no level yet is NaN.
        (FrameData::Hold(x), FrameData::Hold(y)) => {
            let HoldFrame { meas, meta, hi, lo } = x;
            *meas == y.meas
                && *meta == y.meta
                && bits(hi, &y.hi)
                && match (lo, &y.lo) {
                    (Some(p), Some(q)) => bits(p, q),
                    (p, q) => p.is_none() && q.is_none(),
                }
        }
        _ => a == b,
    }
}

/// Whether two frames of a topic draw the same: equal content, protection, grid and
/// configuration. A meter in steady silence sends such frames; showing them changes no
/// pixel.
pub fn same_picture(a: &ac2_proto::Frame, b: &ac2_proto::Frame) -> bool {
    a.stamp.protection == b.stamp.protection
        && a.stamp.grid_id == b.stamp.grid_id
        && a.stamp.config_rev == b.stamp.config_rev
        && same_data(&a.data, &b.data)
}

/// Input meters with a moving bar (an input with signal, or a change of state) redraw at
/// most this often: a bar reads as moving at ten steps a second.
pub(super) const METER_PERIOD: Duration = Duration::from_millis(100);
/// Input meters whose only change is the readout of a silent input (its noise floor)
/// redraw at most this often: a number that changes faster cannot be read anyway.
pub(super) const METER_QUIET_PERIOD: Duration = Duration::from_millis(500);

/// The meter states of an input-levels frame, per channel; `None` for any other frame.
pub(super) fn meter_states(f: &ac2_proto::Frame) -> Option<Vec<ac2_scene::meter::MeterState>> {
    use ac2_proto::FrameData;
    let (peak, rms, clip) = match &f.data {
        FrameData::StreamLevels(l) => (&l.peak, &l.rms, &l.clip),
        FrameData::PreviewLevels(l) => (&l.peak, &l.rms, &l.clip),
        _ => return None,
    };
    Some(
        peak.iter()
            .zip(rms)
            .zip(clip)
            .map(|((p, r), c)| {
                ac2_scene::meter::MeterReading::new(*p, *r, *c != ac2_proto::frame::ClipFlags::NONE)
                    .state
            })
            .collect(),
    )
}

/// How soon a change from `prev` to `new` on an input-meter topic needs drawing; `None`
/// for any other topic, which is drawn at once.
pub(super) fn meter_period(prev: &ac2_proto::Frame, new: &ac2_proto::Frame) -> Option<Duration> {
    use ac2_scene::meter::MeterState;
    let (a, b) = (meter_states(prev)?, meter_states(new)?);
    let quiet = a == b
        && b.iter()
            .all(|s| matches!(s, MeterState::Silent | MeterState::NoData));
    Some(if quiet {
        METER_QUIET_PERIOD
    } else {
        METER_PERIOD
    })
}

/// When the link drains the client's frames next.
///
/// Frames of different topics arrive on their own schedules (meters at 30 Hz, a long
/// spectrum every 85 ms or so). Draining only on a timer of the display period holds each
/// frame for up to a period, so evenly spaced frames reach the screen 32–133 ms apart and
/// the display stutters. A frame is drained as it arrives, [`GATHER`] later so the frames
/// of every topic the daemon hands on together go in one drain: any longer hold is that
/// much more delay between the sound and the picture. How often the UI draws is the
/// pacer's to bound ([`crate::pace::Pacer`]), not the drain's.
/// How long a drain waits after a frame's arrival for the frames the daemon handed on with
/// it (one hand-off sends every topic within a fraction of a millisecond).
pub(super) const GATHER: Duration = Duration::from_millis(1);

#[derive(Debug)]
pub(super) struct PollClock {
    /// When the next drain runs.
    pub(super) next: tokio::time::Instant,
    /// A frame arriving brings the next drain forward. Off between an arrival and the drain
    /// it brings (the client signals for as long as frames wait), and while the UI is not
    /// drawing, which is polled at [`IDLE_POLL`] only.
    pub(super) watch: bool,
}

impl PollClock {
    pub(super) fn new(now: tokio::time::Instant) -> Self {
        Self {
            next: now,
            watch: false,
        }
    }

    /// A drain ran at `now`; `active`: frames are flowing; `behind`: the UI is not drawing.
    /// While frames flow, a drain every display period still catches what an arrival does
    /// not announce (a meter change held back, a STALE flip).
    pub(super) fn polled(
        &mut self,
        now: tokio::time::Instant,
        active: bool,
        behind: bool,
        period: Duration,
    ) {
        self.next = now + if active && !behind { period } else { IDLE_POLL };
        self.watch = !behind;
    }

    /// A frame arrived at `now`: drain it once the frames handed on with it are in.
    pub(super) fn arrived(&mut self, now: tokio::time::Instant) {
        self.watch = false;
        self.next = self.next.min(now + GATHER);
    }

    /// Drain at once (a new stream's first frame).
    pub(super) fn poll_now(&mut self, now: tokio::time::Instant) {
        self.next = now;
    }
}

/// The data poll: what the UI was last given, per topic.
#[derive(Default)]
pub(super) struct DataPoll {
    pub(super) seen: HashMap<Arc<str>, (bool, Arc<ac2_proto::Frame>)>,
    pub(super) responding: bool,
    /// When a frame with a new `seq` last arrived.
    pub(super) last_new: Option<Instant>,
    /// When the UI was last woken for data.
    pub(super) last_wake: Option<Instant>,
    /// An input-meter change handed over without a wake, and how soon it needs drawing.
    pub(super) meter_due: Option<Duration>,
}

impl DataPoll {
    /// Drains the client's newest frames and hands them to the UI: waking it when the
    /// picture changes (new content, a topic coming or going, a STALE or liveness flip;
    /// input meters at their own rate), quietly when only `seq` and ages moved. `true`
    /// while frames are flowing.
    ///
    /// Polled: the client keeps only the newest frame per topic, so a poll at the display
    /// period loses nothing the screen could show.
    pub(super) async fn poll(&mut self, client: &Client, out: &Out) -> bool {
        let Ok(latest) = client.latest() else {
            return false;
        };
        let mut new_seq = false;
        let mut shows =
            latest.responding != self.responding || latest.frames.len() != self.seen.len();
        for (k, f) in &latest.frames {
            match self.seen.get(k) {
                Some((stale, prev)) => {
                    shows |= *stale != f.stale;
                    // The frame itself, not its `seq`: a stopped transfer's comes again with
                    // the group delay it was asked for.
                    if Arc::ptr_eq(prev, &f.frame) {
                        continue;
                    }
                    new_seq = true;
                    if same_picture(prev, &f.frame) {
                        continue;
                    }
                    match meter_period(prev, &f.frame) {
                        Some(p) => self.meter_due = Some(self.meter_due.map_or(p, |d| d.min(p))),
                        None => shows = true,
                    }
                }
                None => {
                    new_seq = true;
                    shows = true;
                }
            }
        }
        let now = Instant::now();
        if new_seq {
            self.last_new = Some(now);
        }
        let meters = self.meter_due.is_some_and(|due| {
            self.last_wake
                .is_none_or(|t| now.saturating_duration_since(t) >= due)
        });
        let wake = shows || meters;
        if wake {
            self.last_wake = Some(now);
            self.meter_due = None;
        }
        if shows || new_seq {
            self.seen = latest
                .frames
                .iter()
                .map(|(k, f)| (k.clone(), (f.stale, f.frame.clone())))
                .collect();
            self.responding = latest.responding;
            let mut grids = BTreeMap::new();
            for id in latest.grid_ids() {
                if let Ok(g) = client.grid(id).await {
                    grids.insert(id, g);
                }
            }
            let snapshot = DataSnapshot {
                latest,
                grids,
                drained: Instant::now(),
            };
            out.data(Arc::new(snapshot), wake);
        } else if wake {
            out.wake();
        }
        self.last_new
            .is_some_and(|t| now.saturating_duration_since(t) < ACTIVE_HOLD)
    }
}

/// The longest pause before connecting again after the daemon refused this app's data
/// connection.
pub(super) const REFUSED_PAUSE_MAX: Duration = Duration::from_secs(32);

/// The pause after each refusal of this app's data connection. Every try the daemon
/// admits holds two of the key's connections until it hears nothing from them for a few
/// seconds, so trying at a fixed rate could keep the key full for the other runs it is
/// shared with: the pause doubles with each refusal in a row, up to [`REFUSED_PAUSE_MAX`],
/// and starts over after a session that was served.
#[derive(Debug, Default)]
pub(super) struct RefusedBackoff {
    in_a_row: u32,
}

impl RefusedBackoff {
    /// A session ended refused, after frames were served in it or not: the pause before
    /// the next try.
    pub(super) fn refused(&mut self, served: bool) -> Duration {
        if served {
            self.in_a_row = 0;
        }
        let pause = RETRY_EVERY
            .saturating_mul(1 << self.in_a_row.min(16))
            .min(REFUSED_PAUSE_MAX);
        self.in_a_row = self.in_a_row.saturating_add(1);
        pause
    }

    /// A session ended for another reason: refusals are no longer in a row.
    pub(super) fn ended(&mut self) {
        self.in_a_row = 0;
    }
}
