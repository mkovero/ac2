//! The joined feed (`docs/design/remote-inputs.md` §2.2, §4): this rig's device blocks held
//! back by the link offset, the remote inputs' samples merged in at the same sample index.
//!
//! Each remote input keeps a ring indexed by this rig's sample index through `local = remote
//! + k`. k is fixed when the stream starts (or restarts) and then moves only by a slip:
//!
//! - **On system time** when both rigs stamp capture, both system clocks are synced and both
//!   stamp maps are fitted: the remote block's capture stamp is put on system time through
//!   the source's map, back onto this rig's stamp clock through its own, and onto a sample
//!   index by the newest local block's stamp. k then pairs samples captured at the same
//!   system time, whatever the transit.
//! - **On arrival** otherwise, or when the system-time anchor would put the block outside
//!   the link offset of its arrival (the two system clocks disagree by more than the slack):
//!   a block is due one link offset after it arrives.
//!
//! A local block is released once this rig has captured a link offset past its end, with
//! whatever remote samples are there; a missing one is a gap, marked on that input's column
//! only (`ColumnMarks`), so a job reading another input carries on. Audio that
//! keeps arriving after it was needed for a second runs the ring dry, and audio that lands
//! more than a link offset ahead of the present runs it over: either slips k back to half
//! the link offset of slack, by a known number of samples.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::time::{Duration, Instant};

use ac2_audio::BlockFlags;
use ac2_core::clock_map::StampLine;
use ac2_core::clock_rate::ClockRate;
use ac2_proto::frame::{AudioFlags, AudioFrame, AudioHeader};
use ac2_proto::model::{
    Anchor, ArrivalReason, RemoteAudio, SourceState, StreamIncarnation, TimeCorrection,
};
use ac2_proto::units::{RigId, Seconds, StreamEpoch};
use ac2_resampler::servo::NotReady;
use ac2_resampler::{Kernel, Pos, Step};

use crate::control::ControlMsg;
use crate::fanout::Block;

use super::link::LinkFrame;
use super::track::{CrossWindows, FrameParts, RigTrack, local_of_system};
use super::track_input::InputTrack;
use super::{ColumnMarks, InputReport, RemoteMsg, RigReport};

/// Audio arriving after it was needed for this long: the ring ran dry.
const DRY_AFTER: Duration = Duration::from_secs(1);
/// The joiner reports to the control thread once a second.
const REPORT_EVERY: Duration = Duration::from_secs(1);
/// Late frames are counted over the last hour, arrival margins over the last minute.
const LATE_WINDOW: Duration = Duration::from_secs(3600);
const MARGIN_WINDOW: Duration = Duration::from_secs(60);
/// The cross-rig rate is fitted over a minute and over 40 s (§3.1), a point per 50 ms.
pub(crate) const CROSS_LONG_S: f64 = 60.0;
pub(crate) const CROSS_SHORT_S: f64 = 40.0;
pub(crate) const CROSS_STEP_S: f64 = 0.05;
/// The local blocks held back are bounded: past this the oldest go without remote audio.
const MAX_HELD_S: f64 = 1.0;

/// One remote input of the stream, in `remote_inputs` order.
pub(crate) struct JoinInput {
    pub(crate) slot: u16,
    pub(crate) rig: RigId,
    pub(crate) channel: u16,
}

/// What the joiner is made from.
pub(crate) struct JoinSetup {
    pub(crate) inputs: Vec<JoinInput>,
    /// Per remote rig, its name (for the journal) and the frames its link hands on.
    pub(crate) rigs: Vec<(RigId, String, Receiver<LinkFrame>)>,
    /// Columns of the local blocks.
    pub(crate) local_columns: usize,
    pub(crate) rate: u32,
    /// This rig's device period, frames.
    pub(crate) period: u32,
    /// The link offset set for the stream; `None`: the default.
    pub(crate) link_offset: Option<f64>,
    /// This rig's system clock is stated synced (kept current by the control thread).
    pub(crate) system_synced: Arc<AtomicBool>,
    pub(crate) to_control: Sender<ControlMsg>,
    pub(crate) epoch: StreamEpoch,
    /// This rig.
    pub(crate) own: RigId,
    /// The resampling kernel every remote input shares; the caller keeps a clone, so the
    /// table is never freed on the fan-out thread.
    pub(crate) kernel: Arc<Kernel>,
}

struct RigState {
    rig: RigId,
    rx: Receiver<LinkFrame>,
    source: Option<Box<SourceState>>,
    /// The remote rig's sample clock against this rig's, through both system clocks.
    windows: CrossWindows,
    /// A GAP came while its frames could not be placed: the windows' next point starts a
    /// new capture, as the GAP frame's own would have.
    window_gap: bool,
    /// When its stream started or re-anchored.
    since: Option<Instant>,
    /// The system-time anchor of its last start fell outside the link offset by this, s.
    disagree: Option<f64>,
    /// Its clock servo.
    track: RigTrack,
    /// Whether its inputs, on arrival for clocks that disagreed, may go back to system time.
    agree: place::Agreeing,
    /// Its inputs' anchor, decided once for all of them.
    deciding: anchor::Deciding,
    /// The stream and end of the last block whose stamps were fed.
    fed: Option<(StreamIncarnation, u64)>,
}

struct InputState {
    slot: u16,
    rig: usize,
    channel: u16,
    audio: RemoteAudio,
    /// `local = remote + k`.
    k: Option<i64>,
    anchor: Option<Anchor>,
    incarnation: Option<StreamIncarnation>,
    /// When the first frame of this run came, for the stamp-map and anchor waits.
    first: Option<Instant>,
    /// Samples at local indices `ring_start..`; NaN where none arrived.
    ring: VecDeque<f32>,
    ring_start: u64,
    late: u64,
    /// Late frames per second: (that second's first, count).
    late_at: VecDeque<(Instant, u32)>,
    /// Since when every frame arrived late.
    late_run: Option<Instant>,
    late_log: count::LateEpisode,
    /// Since when every frame landed more than a link offset ahead of this rig's newest block.
    ahead_run: Option<Instant>,
    slips: u32,
    last_slip: Option<i64>,
    /// A slip not yet marked on a released block.
    pending_slip: i64,
    /// A late frame not yet marked on a released block.
    pending_late: bool,
    /// Least arrival margin per second, s.
    margins: VecDeque<(Instant, f64)>,
    /// Its resampler; `None` where none could be made: its rig is never tracked.
    track: Option<InputTrack>,
    /// Restarted by its rig's stream bump within the source's stream this names: its next
    /// anchoring in it is part of that bump; in a later one of the source it starts the rig's
    /// stream itself.
    rejoin: Option<StreamIncarnation>,
    /// The outputs the block being joined takes from the resampler: `Some(n)`, the first
    /// `n` (the rest a gap); `None`: the input is not on the tracked path.
    pulled: Option<usize>,
    /// The outputs of those reading samples lost on the link.
    hole: Option<(usize, usize)>,
    /// The last block took this input from the count path though its rig is engaged: the
    /// servo did not place it (acquiring, or a pull that faulted), or it was the hand-over.
    counted: bool,
    /// This rig's index where the column last went to the count path.
    counted_from: u64,
    /// The last block was the hand-over: k is still the anchor's, so the first placed block
    /// moves the map by the drift since the anchor, a slip.
    handing: bool,
    /// Its k before its rig's inputs re-anchored on their own: the next anchor's move from
    /// it is a slip of the input, its remote index counting on.
    reanchored_from: Option<i64>,
    /// As [`InputReport::placed`].
    placed: u32,
    /// When a frame flagged GAP came while the servo placed the input. A source whose index
    /// counts on over a loss of unknown size (a device restarting its IO: Core Audio's sample
    /// time going back or valid again elsewhere, an ASIO driver's position restarting) sends
    /// the frames after it that much late on the count path's map: for a while after, frames
    /// behind the map are its loss, not late.
    gap_at: Option<Instant>,
}

impl InputState {
    fn restart(&mut self) {
        self.k = None;
        self.anchor = None;
        self.first = None;
        self.ring.clear();
        self.late_run = None;
        self.ahead_run = None;
        self.handing = false;
        self.reanchored_from = None;
        self.gap_at = None;
        if let Some(t) = &mut self.track {
            t.stop();
        }
    }

    fn ring_end(&self) -> u64 {
        self.ring_start + self.ring.len() as u64
    }

    /// The sample at local index `at`, if one arrived.
    fn sample(&self, at: u64) -> Option<f32> {
        let i = at.checked_sub(self.ring_start)?;
        self.ring
            .get(usize::try_from(i).ok()?)
            .copied()
            .filter(|v| !v.is_nan())
    }

    /// Drops what lies before local index `at`.
    fn release_to(&mut self, at: u64) {
        while self.ring_start < at && self.ring.pop_front().is_some() {
            self.ring_start += 1;
        }
        if self.ring.is_empty() {
            self.ring_start = self.ring_start.max(at);
        }
    }
}

/// The joined feed's state, on the fan-out thread.
pub(crate) struct Joiner {
    inputs: Vec<InputState>,
    rigs: Vec<RigState>,
    local_columns: usize,
    rate: f64,
    period: u32,
    set_offset: Option<f64>,
    link: u64,
    /// What late frames widened the link offset to, frames (0: never); it never shrinks.
    widened: u64,
    /// The link offset in force when the newest joined block was released, frames: what a
    /// late frame's lateness is read against.
    released_link: u64,
    system_synced: Arc<AtomicBool>,
    held: VecDeque<Block>,
    /// One past the newest local sample captured.
    latest: u64,
    /// Next local index to release.
    released: Option<u64>,
    /// The first local index of the stream: remote samples before it were never wanted.
    began: u64,
    /// The newest local block with a capture stamp: (start, stamp).
    reference: Option<(u64, u64)>,
    to_control: Sender<ControlMsg>,
    epoch: StreamEpoch,
    next_report: Instant,
    own: RigId,
    /// Per rig, where the block being joined falls in its samples (engaged rigs only).
    placing: Vec<Option<Result<(Pos, Step), NotReady>>>,
    /// This rig's stamp-clock map pairs, for the journal's split of a step.
    pairs: crate::capture_clock::PairTally,
}

impl Joiner {
    pub(crate) fn new(s: JoinSetup) -> Self {
        let rate = f64::from(s.rate);
        let rigs: Vec<RigState> = s
            .rigs
            .into_iter()
            .map(|(rig, name, rx)| RigState {
                rig,
                rx,
                source: None,
                windows: CrossWindows::new(rate),
                window_gap: false,
                since: None,
                disagree: None,
                track: RigTrack::new(s.rate, format!("{name} ({rig})")),
                agree: place::Agreeing::new(),
                deciding: anchor::Deciding::default(),
                fed: None,
            })
            .collect();
        let inputs = s
            .inputs
            .iter()
            .map(|i| InputState {
                slot: i.slot,
                rig: rigs.iter().position(|r| r.rig == i.rig).unwrap_or(0),
                channel: i.channel,
                audio: RemoteAudio::Waiting,
                k: None,
                anchor: None,
                incarnation: None,
                first: None,
                ring: VecDeque::new(),
                ring_start: 0,
                late: 0,
                late_at: VecDeque::new(),
                late_run: None,
                late_log: count::LateEpisode::default(),
                ahead_run: None,
                slips: 0,
                last_slip: None,
                pending_slip: 0,
                pending_late: false,
                margins: VecDeque::new(),
                track: InputTrack::new(Arc::clone(&s.kernel), s.rate, s.period)
                    .inspect_err(|e| tracing::warn!("remote input {}: no resampler: {e}", i.slot))
                    .ok(),
                rejoin: None,
                pulled: None,
                hole: None,
                counted: false,
                counted_from: 0,
                handing: false,
                reanchored_from: None,
                placed: 0,
                gap_at: None,
            })
            .collect();
        let mut j = Self {
            inputs,
            rigs,
            local_columns: s.local_columns,
            rate,
            period: s.period,
            set_offset: s.link_offset,
            link: 0,
            widened: 0,
            released_link: 0,
            system_synced: s.system_synced,
            held: VecDeque::new(),
            latest: 0,
            released: None,
            began: 0,
            reference: None,
            to_control: s.to_control,
            epoch: s.epoch,
            next_report: Instant::now(),
            own: s.own,
            placing: Vec::new(),
            pairs: Default::default(),
        };
        j.placing = vec![None; j.rigs.len()];
        j.link = j.link_frames();
        j.released_link = j.link;
        j
    }

    /// The link offset in frames: the set one, floored at the default from both periods and
    /// at what late frames widened it to.
    fn link_frames(&self) -> u64 {
        let period_s = |frames: u32| f64::from(frames) / self.rate;
        let theirs = self
            .rigs
            .iter()
            .filter_map(|r| r.source.as_ref()?.stream.as_ref())
            .map(|s| period_s(s.buffer_frames))
            .fold(period_s(self.period), f64::max);
        let s = super::link_offset(
            self.set_offset,
            period_s(self.period),
            theirs,
            super::tracking_margin(self.rate),
        );
        ((s * self.rate).round() as u64).max(self.widened)
    }

    /// Takes a hand-off's local blocks and whatever the links brought; returns the joined
    /// blocks now due. `line`: this rig's stamp clock on its system clock.
    pub(crate) fn push(
        &mut self,
        batch: &[Block],
        line: Option<StampLine>,
        now: Instant,
    ) -> Vec<Block> {
        for b in batch {
            if b.flags.breaks_continuity() {
                // This rig's index may have stepped, and every placed capture with it.
                let moved = b.flags.contains(BlockFlags::STAMPS_MOVED);
                for r in &mut self.rigs {
                    if moved {
                        r.track.own_stamps_moved(b.start_sample);
                        // The windows hold the move as a level step, which their fits would
                        // read as a rate.
                        r.windows = CrossWindows::new(self.rate);
                    } else {
                        r.track.reset_phase(b.start_sample);
                    }
                    r.agree.drop_run();
                }
            }
            if b.capture_stamp {
                self.reference = Some((b.start_sample, b.host_ns));
            }
            self.latest = b.end_sample();
            if self.released.is_none() {
                self.released = Some(b.start_sample);
                self.began = b.start_sample;
            }
            self.held.push_back(Block {
                start_sample: b.start_sample,
                frames: b.frames,
                channels: b.channels,
                flags: b.flags,
                wall_ns: b.wall_ns,
                host_ns: b.host_ns,
                capture_stamp: b.capture_stamp,
                callback_ns: b.callback_ns,
                marks: ColumnMarks::default(),
                data: b.data.clone(),
                stats: Vec::new(),
            });
        }
        self.take_links(line, now);
        let out = self.release(now);
        if now >= self.next_report {
            self.next_report = now + REPORT_EVERY;
            self.report(now);
        }
        out
    }

    fn take_links(&mut self, line: Option<StampLine>, now: Instant) {
        for r in 0..self.rigs.len() {
            loop {
                match self.rigs[r].rx.try_recv() {
                    Ok(LinkFrame::Source(s)) => self.source(r, s),
                    Ok(LinkFrame::Audio(a)) => self.audio(r, &a, line, now),
                    Err(TryRecvError::Empty | TryRecvError::Disconnected) => break,
                }
            }
        }
    }

    fn source(&mut self, r: usize, s: Box<SourceState>) {
        self.rigs[r].source = Some(s);
        let link = self.link_frames();
        if link != self.link {
            // A new offset moves every k: the streams start over on it.
            self.link = link;
            for i in &mut self.inputs {
                i.restart();
            }
        }
        let ours = self.rate as u32;
        for i in self.inputs.iter_mut().filter(|i| i.rig == r) {
            let fault = source_fault(self.rigs[r].source.as_deref(), i.channel, ours);
            i.audio = match fault {
                Some(f) => {
                    i.restart();
                    f
                }
                None if i.k.is_some() => RemoteAudio::Streaming,
                None => RemoteAudio::Starting,
            };
        }
    }

    /// Starts tracking `rig`'s stream `stream` (`FanoutMsg::Track`); a stale stream or a
    /// duplicate is ignored.
    pub(crate) fn track(&mut self, rig: RigId, stream: u32) {
        let Some(r) = self.rigs.iter().position(|x| x.rig == rig) else {
            return;
        };
        let inputs = || self.inputs.iter().filter(|i| i.rig == r);
        if inputs().any(|i| i.track.is_none()) {
            self.rigs[r].track.refuse(stream, self.latest);
            return;
        }
        if self.rigs[r].track.start(stream, self.latest) {
            tracing::info!("clock servo started for {rig}'s stream {stream}");
            for i in self.inputs.iter_mut().filter(|i| i.rig == r) {
                if let Some(t) = &mut i.track {
                    t.stop();
                }
            }
        }
    }

    /// This rig's sample index (fractional) captured at the same system time as the remote
    /// block `h`, from the source's capture on its system clock; else whose stamps are
    /// missing.
    fn local_of(
        &self,
        r: usize,
        h: &AudioHeader,
        line: Option<StampLine>,
    ) -> Result<f64, Option<RigId>> {
        let Some(system_ns) = h.capture_system_ns else {
            return Err(Some(self.rigs[r].rig));
        };
        let (Some(reference), Some(line)) = (self.reference, line) else {
            return Err(Some(self.own));
        };
        Ok(local_of_system(reference, line, self.rate, system_ns))
    }

    fn audio(&mut self, r: usize, a: &AudioFrame, line: Option<StampLine>, now: Instant) {
        let h = &a.header;
        let ours = self.rate as u32;
        let gap = h.flags.contains(AudioFlags::GAP);
        let placed = self.local_of(r, h, line);
        // The kernel's report against a fixed bound on how stale its last correction is
        // (`SystemClock::correction`), on either rig: each change of that judgement resets
        // the relation's phase here, and is a spell the standing judge cannot tell from
        // (the plain rule for a slow window after it).
        let synced = self.system_synced.load(Ordering::Relaxed)
            && self.rigs[r]
                .source
                .as_ref()
                .is_some_and(|s| s.clocks.system.correction() == TimeCorrection::Corrected);
        // The cross-rig rate and the servo's stamps from one frame per block of the rig, the
        // first channel's to bring it: every channel carries the same stamps, and any of them
        // may not be captured.
        let end_of = |f: &(StreamIncarnation, u64)| (f.0 == h.incarnation).then_some(f.1);
        if self.rigs[r]
            .fed
            .as_ref()
            .and_then(end_of)
            .is_none_or(|end| h.start_sample >= end)
        {
            let latest = self.latest;
            let rig = &mut self.rigs[r];
            rig.fed = Some((h.incarnation, h.start_sample + u64::from(h.frames)));
            if let Ok(local) = placed
                && local >= 0.0
            {
                let ns = (local * 1e9 / self.rate) as u64;
                let restart = gap || std::mem::take(&mut rig.window_gap);
                rig.windows.push(h.start_sample, ns, restart);
            } else if gap {
                rig.window_gap = true;
            }
            if gap && h.flags.contains(AudioFlags::STAMPS_MOVED) {
                // The remote rig's stamps moved against its count, declared seconds after
                // the move: the relation's stamps jumped with them, as when this rig's own
                // move. Its resamplers reset at their own frames, as on any gap.
                rig.track.remote_stamps_moved(latest);
            } else if gap {
                // Lost audio on the remote rig, or a break of its time line its backend
                // flagged: its index no longer counts from the same capture. Each input's
                // resampler resets at its own frame.
                rig.track.reset_phase(latest);
            }
            // An unsynced system clock may step: its stamps are not fed.
            let stamped = if synced { placed } else { Err(None) };
            let parts = FrameParts::of(h, self.reference, line, self.pairs);
            rig.track.frame(
                h.start_sample,
                h.frames,
                stamped,
                parts.as_ref(),
                &rig.windows,
                latest,
            );
            if rig.track.take_windows_stale() {
                // The windows read a stepped system clock's ramp as rate: they start over on
                // the clean stamps.
                rig.windows = CrossWindows::new(self.rate);
            }
        }
        // Every channel of the rig: its first may not be captured, and all carry the same
        // capture times.
        self.redecide(r, h.frames, placed.ok().filter(|_| synced), now);
        let local = placed.ok();
        let tracking = self.rigs[r].track.started();
        let (link, latest, began) = (self.link, self.latest, self.began);
        let period = u64::from(self.period);
        let has_source = self.rigs[r].source.is_some();
        let mut restarted = false;
        // The latest of the rig's frames that came after their samples were released, frames.
        let mut late_by = 0;
        for i in self
            .inputs
            .iter_mut()
            .filter(|i| i.rig == r && i.channel == a.channel)
        {
            if h.sample_rate_hz != ours {
                i.audio = RemoteAudio::RateMismatch {
                    theirs_hz: h.sample_rate_hz,
                    ours_hz: ours,
                };
                i.restart();
                continue;
            }
            if matches!(
                i.audio,
                RemoteAudio::NoStream
                    | RemoteAudio::NotCaptured
                    | RemoteAudio::Replaying
                    | RemoteAudio::OnThisRig
            ) {
                continue;
            }
            if i.incarnation != Some(h.incarnation) {
                // The source's capture restarted: its sample index means something new.
                i.incarnation = Some(h.incarnation);
                i.restart();
            }
            let end = h.start_sample + u64::from(h.frames);
            // Anchored before the source's state is read, the anchor could never become
            // system time; before this rig's first block, against no present at all.
            let Some(released) = self.released.filter(|_| has_source) else {
                i.audio = RemoteAudio::Starting;
                continue;
            };
            // On arrival only for want of a synced clock or a map: once both are there the
            // input moves to system time, or a delay measured across the rigs would include
            // the network's transit and the link offset.
            if matches!(
                i.anchor,
                Some(Anchor::Arrival {
                    reason: ArrivalReason::SystemClock | ArrivalReason::NoStampMap
                })
            ) && local.is_some()
                && synced
            {
                i.restart();
            }
            if i.k.is_none() {
                let frame = anchor::Frame {
                    stream: h.incarnation,
                    capture_stamped: h.capture_ns.is_some(),
                    local,
                    synced,
                    start: h.start_sample,
                    end,
                    latest,
                    link,
                    period,
                    rate: self.rate,
                    now,
                };
                let Some(anchor::Anchored {
                    mut anchor,
                    k,
                    standing,
                }) = anchor::anchor(&mut self.rigs[r].deciding, i, &frame)
                else {
                    i.audio = RemoteAudio::Starting;
                    continue;
                };
                let rig = &mut self.rigs[r];
                if !standing {
                    // Only a comparison of the clocks says anything of them: an input with
                    // no stamps or map compared nothing.
                    match anchor {
                        Anchor::Arrival {
                            reason: ArrivalReason::ClocksDisagree { by },
                        } => rig.disagree = Some(by.0),
                        Anchor::SystemTime => rig.disagree = None,
                        Anchor::Arrival { .. } => {}
                    }
                    rig.agree.anchored(&anchor, latest);
                } else if let (
                    Anchor::Arrival {
                        reason: ArrivalReason::ClocksDisagree { by },
                    },
                    Some(now_by),
                ) = (&mut anchor, rig.disagree)
                {
                    // The decision stands; how far apart the clocks are is read since.
                    *by = Seconds(now_by);
                }
                if let Some(was) = i.reanchored_from.take() {
                    slip_counted(i, k - was, true);
                } else {
                    i.placed += 1;
                }
                i.k = Some(k);
                i.anchor = Some(anchor);
                i.audio = RemoteAudio::Streaming;
                i.ring.clear();
                // An input restarted by its rig's bump anchors within that new stream.
                restarted |= i.rejoin.take() != Some(h.incarnation);
            }
            let Some(k) = i.k else { continue };
            // While the servo places the input, the count path below runs on quietly: its
            // ring is what the column falls back on in a block the servo does not place, so
            // audio that arrives is never lost to the servo's state.
            let mut quiet = false;
            // The servo owns the input's map, counted blocks included: what the count path
            // moves k by moves no relation across the rigs (§3.2), so it is not marked; while
            // the column is the count path's it is still audio lost to a use of the input
            // alone, so it is counted. In the hand-over stretch k is still the anchor's, which
            // the first placed block's slip moves from: a move of it is marked.
            let mut owned = false;
            // Once the input is on the servo, a frame is late only against a read released
            // from audio that the count path's map, as it stands now, says should have
            // arrived: the furthest any released block read of it, whichever path placed
            // that block (`InputTrack::read_to`). Whatever moves the map (a slip, a held
            // slip, a realign onto the servo, a re-anchor, a new stream, a resampler reset)
            // forgets the reads before it. The count path below only tells a dry ring by
            // it, so no frame counts twice.
            let mut on_track = false;
            let mut late_frame = None;
            if tracking
                && i.anchor == Some(Anchor::SystemTime)
                && let Some(t) = &mut i.track
            {
                // Late only for a frame that came after a block wanting it was released;
                // one that never came is loss, a gap.
                late_frame = t
                    .push(h.start_sample, &a.samples, gap)
                    .filter(|_| t.on_track);
                if gap && t.on_track {
                    i.gap_at = Some(now);
                }
                on_track = t.on_track;
                quiet = t.on_track && !i.counted;
                owned = t.on_track && !i.handing;
            }
            // Behind the count path's map for a while after the source's own gap: its loss,
            // not lateness (a restart of unknown size leaves that map behind; the servo's
            // resampler starts over at the gap).
            let lost = i
                .gap_at
                .is_some_and(|t| now.duration_since(t) < 2 * DRY_AFTER);
            if let Some(n) = late_frame.filter(|_| !(lost && i.counted)) {
                late(i, now, -(n as f64) / self.rate, true);
                late_by = late_by.max(n);
            }
            let start = h.start_sample as i64 + k;
            let stop = end as i64 + k;
            let shadow = on_track || lost;
            let margin = (start - released as i64) as f64 / self.rate;
            // Samples before the stream's first block were never wanted: not late.
            let wanted = start.max(began as i64);
            if !shadow && wanted < stop.min(released as i64) {
                late_by = late_by.max((released as i64 - wanted) as u64);
            }
            if stop <= released as i64 {
                // Not ahead: a run of frames ahead ends here.
                i.ahead_run = None;
                behind(i, now, shadow, margin);
                if i.late_run
                    .is_some_and(|t| now.duration_since(t) >= DRY_AFTER)
                {
                    // The ring ran dry: move the map so audio lands with half the slack.
                    let to = latest as i64 - link as i64 / 2;
                    slip(i, to - stop, released, quiet, owned);
                }
                continue;
            }
            if start < released as i64 {
                behind(i, now, shadow, margin);
            } else {
                i.late_run = None;
            }
            let ahead = stop - (latest as i64 + link as i64);
            if ahead > 0 {
                // Audio landing more than a link offset ahead of this rig's newest block: the
                // source's index moved ahead, or this rig's own hand-off fell behind (after a
                // stall its blocks come one by one, the source's frames already here), which
                // passes as its blocks catch up. So the ring holds such audio for as long as
                // it waits on late audio, and up to as much of it, before it moves the map;
                // beyond that it would run over. The map moves with the held audio, so only
                // what it moves before the released blocks is lost: an index that jumped by J
                // costs J of gap where it jumped and J of audio skipped here, the least a map
                // that follows the jump and comes back can cost.
                let since = *i.ahead_run.get_or_insert(now);
                if now.duration_since(since) >= DRY_AFTER {
                    let to = latest as i64 - link as i64 / 2;
                    let by = to - stop;
                    slip_held(i, by, released, quiet, owned);
                    write(i, start + by, &a.samples, released);
                    continue;
                }
                if ahead as f64 > DRY_AFTER.as_secs_f64() * self.rate {
                    let to = latest as i64 - link as i64 / 2;
                    slip(i, to - stop, released, quiet, owned);
                    continue;
                }
            } else {
                i.ahead_run = None;
            }
            if !quiet {
                let margin = (stop + link as i64 - latest as i64) as f64 / self.rate;
                margin_seen(i, margin, now);
            }
            write(i, start, &a.samples, released);
        }
        self.widen(r, late_by);
        if restarted {
            let rig = &mut self.rigs[r];
            rig.agree = place::Agreeing::new();
            rig.since = Some(now);
            rig.windows = CrossWindows::new(self.rate);
            rig.window_gap = false;
            // A new stream of the rig: its tracking is dropped, and every other input of it
            // re-anchors, so none keeps a k from before.
            rig.track.bump();
            for i in self.inputs.iter_mut().filter(|i| i.rig == r) {
                if i.channel != a.channel {
                    i.restart();
                    i.rejoin = Some(h.incarnation);
                } else if let Some(t) = &mut i.track {
                    t.stop();
                }
            }
        }
    }

    /// The held local blocks now a link offset old, joined.
    fn release(&mut self, now: Instant) -> Vec<Block> {
        let mut out = Vec::new();
        let max_held = (MAX_HELD_S * self.rate) as u64 + self.link;
        while let Some(front) = self.held.front() {
            let due = front.end_sample() + self.link <= self.latest
                || self.latest.saturating_sub(front.end_sample()) > max_held;
            if !due {
                break;
            }
            let Some(b) = self.held.pop_front() else {
                break;
            };
            out.push(self.join(b, now));
        }
        out
    }

    fn join(&mut self, b: Block, now: Instant) -> Block {
        let n = self.local_columns;
        let width = n + self.inputs.len();
        let frames = b.frames as usize;
        let mut data = Vec::with_capacity(frames * width);
        let mut marks = ColumnMarks::default();
        let column = |slot: usize| u16::try_from(n + slot).unwrap_or(u16::MAX);
        self.place(&b, now, &mut marks);
        for f in 0..frames {
            data.extend_from_slice(&b.data[f * n..(f + 1) * n]);
            let at = b.start_sample + f as u64;
            for (s, i) in self.inputs.iter().enumerate() {
                let v = match (i.pulled, &i.track) {
                    (Some(got), Some(t)) => {
                        (f < got && i.hole.is_none_or(|(a, b)| f < a || f >= b)).then(|| t.out[f])
                    }
                    _ => i.sample(at),
                };
                match v {
                    Some(v) => data.push(v),
                    None => {
                        marks.gap(column(s), f as u32);
                        data.push(0.0);
                    }
                }
            }
        }
        let end = b.end_sample();
        for (s, i) in self.inputs.iter_mut().enumerate() {
            i.release_to(end);
            let slip = std::mem::take(&mut i.pending_slip);
            if slip != 0 {
                marks.slip(column(s), slip);
            }
            if std::mem::take(&mut i.pending_late) {
                marks.late(column(s));
            }
        }
        self.released = Some(end);
        self.released_link = self.link;
        let mut j = Block {
            channels: u16::try_from(width).unwrap_or(u16::MAX),
            marks,
            data,
            stats: Vec::new(),
            ..b
        };
        j.compute_stats();
        j
    }

    fn report(&mut self, now: Instant) {
        let inputs = self
            .inputs
            .iter_mut()
            .map(|i| {
                count::journal_late(i, now);
                while i
                    .late_at
                    .front()
                    .is_some_and(|(t, _)| now.duration_since(*t) > LATE_WINDOW)
                {
                    i.late_at.pop_front();
                }
                while i
                    .margins
                    .front()
                    .is_some_and(|(t, _)| now.duration_since(*t) > MARGIN_WINDOW)
                {
                    i.margins.pop_front();
                }
                InputReport {
                    slot: i.slot,
                    audio: i.audio,
                    anchor: i.anchor,
                    placed: i.placed,
                    late_frames: i.late,
                    late_frames_hour: i.late_at.iter().map(|(_, n)| *n).sum(),
                    slips: i.slips,
                    last_slip: i.last_slip,
                    arrival_margin: i
                        .margins
                        .iter()
                        .map(|(_, m)| *m)
                        .reduce(f64::min)
                        .map(Seconds),
                }
            })
            .collect();
        let rigs = self
            .rigs
            .iter()
            .enumerate()
            .map(|(n, r)| RigReport {
                rig: r.rig,
                long: r.windows.long.rate().map(cross),
                short: r.windows.short.rate().map(cross),
                streaming_for: r.since.map(|t| now.duration_since(t)),
                // The last reading of the clocks, while an input is still on arrival for it.
                disagree: self.on_arrival_disagreeing(n).then(|| {
                    r.disagree
                        .map_or(super::Disagree::AgreeAgain, super::Disagree::By)
                }),
                tracking: r.track.report(self.latest, &r.windows),
            })
            .collect();
        let _ = self.to_control.send(ControlMsg::Remote(RemoteMsg::Joined {
            epoch: self.epoch,
            inputs,
            rigs,
            link_offset: Seconds(self.link_seconds()),
        }));
    }
}

/// The cross-rig figure of a window: ppm and the span it covers.
fn cross(r: ClockRate) -> (f64, f64) {
    (r.ppm, r.span_s)
}

/// Why `source` gives no audio on `channel` at `ours` Hz; `None` when it can.
fn source_fault(source: Option<&SourceState>, channel: u16, ours: u32) -> Option<RemoteAudio> {
    let Some(src) = source else {
        return Some(RemoteAudio::Waiting);
    };
    let Some(s) = &src.stream else {
        return Some(RemoteAudio::NoStream);
    };
    if s.replaying {
        return Some(RemoteAudio::Replaying);
    }
    if s.sample_rate_hz != ours {
        return Some(RemoteAudio::RateMismatch {
            theirs_hz: s.sample_rate_hz,
            ours_hz: ours,
        });
    }
    if !s.inputs.iter().any(|i| i.channel == channel) {
        return Some(RemoteAudio::NotCaptured);
    }
    None
}

#[path = "join_count.rs"]
mod count;
use count::{
    behind, late, margin_seen, realign, realign_held, slip, slip_counted, slip_held, write,
};

#[path = "join_anchor.rs"]
mod anchor;
#[path = "join_fanout.rs"]
mod fanout;

#[path = "join_place.rs"]
mod place;
#[path = "join_widen.rs"]
mod widen;

#[cfg(test)]
#[path = "join_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "join_track_tests.rs"]
mod track_tests;
