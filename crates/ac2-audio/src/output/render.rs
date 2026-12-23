//! The callback-side renderer: per generator slot fades, gain, limit and routes; one owner
//! per output channel; history and one tick per block.

use std::sync::Arc;
use std::sync::atomic::Ordering;

#[cfg(test)]
use super::step::{self, Step};
use super::{
    CUT_SECONDS, FADE_SECONDS, NO_DEADLINE, OutputShared, OutputSource, OutputStamp, OutputState,
    OutputTaps, OutputTick, RendererConfig, RendererParts, SlotShared,
};
use crate::generator::{
    FIRE_QUEUE, Fire, QueuedSource, ROUTE_QUEUE, Routing, SignalSource, SlotPort, clamp_trim,
};
use crate::history::{HistoryWriter, history};
use crate::level::Gain;

/// Tick records kept for the consumer: several seconds even at small blocks.
const TICK_CAPACITY: usize = 4096;
/// Mono render chunk; callbacks larger than this are rendered in pieces.
pub(super) const CHUNK: usize = 1024;
/// No slot carries the output channel.
const NO_OWNER: u16 = u16::MAX;
/// How long a fire waits for its source to arrive before it is dropped: far longer than a
/// fade-out (the swap waits for one) and short enough that a fire never starts noticeably
/// later than it was given.
const FIRE_TIMEOUT_SECONDS: f64 = 0.100;

/// Callback side of one generator slot.
struct SlotRender {
    sources: rtrb::Consumer<QueuedSource>,
    retired: rtrb::Producer<Box<dyn SignalSource>>,
    source: Option<Box<dyn SignalSource>>,
    /// Generation of the installed source (or of the last one, once retired); 0 before any.
    generation: u64,
    /// The stop epochs the installed source was queued under: once either moved, the
    /// source is stopped for good.
    epoch: u64,
    global: u64,
    fires: rtrb::Consumer<Fire>,
    /// A fire for the installed source was taken: it may sound while its gate is open.
    fired: bool,
    /// Frames the fire at the front of the queue has waited for its source.
    fire_wait: u32,
    route_changes: rtrb::Consumer<Routing>,
    routing: Routing,
    /// Fade envelope position in samples, 0 (silent) ..= `fade_frames` (full). An integer
    /// position makes the end points exact: a fade-out reaches true zero after exactly
    /// `fade_frames` samples, with no float accumulation residue.
    env_pos: u32,
    env_target: u32,
    gain: f32,
    gain_target: f32,
    /// The slot rendered into `scratch` this chunk; when false its outputs get zeros.
    sounding: bool,
    /// This block, a source swap or routing change waits for the fade-out (or an output).
    source_waiting: bool,
    route_waiting: bool,
    scratch: Box<[f32]>,
}

/// The stop epochs and gate clock as read at the start of a block; the gate and its clock
/// again when a fire is taken ([`SlotRender::gate_for_fire`]).
#[derive(Clone, Copy)]
struct BlockClock {
    /// The slot's own stop epoch.
    epoch: u64,
    /// The generator's stop epoch.
    global: u64,
    now_ns: u64,
    deadline_ns: u64,
}

impl BlockClock {
    fn open(self) -> bool {
        self.deadline_ns == NO_DEADLINE || self.now_ns < self.deadline_ns
    }
}

impl SlotRender {
    fn new(port: SlotPort) -> Self {
        Self {
            sources: port.sources,
            retired: port.retired,
            source: None,
            generation: 0,
            epoch: 0,
            global: 0,
            fires: port.fires,
            fired: false,
            fire_wait: 0,
            route_changes: port.route_changes,
            routing: Routing::default(),
            env_pos: 0,
            env_target: 0,
            gain: 0.0,
            gain_target: 0.0,
            sounding: false,
            source_waiting: false,
            route_waiting: false,
            scratch: vec![0.0; CHUNK].into_boxed_slice(),
        }
    }

    /// The installed source was queued under the stop epochs in force, or later: no stop
    /// since. Epochs only grow, so one newer than this block's was read after a stop this
    /// block has not seen yet, and the source came after that stop.
    fn current(&self, clock: BlockClock) -> bool {
        self.source.is_some() && self.epoch >= clock.epoch && self.global >= clock.global
    }

    /// Takes a queued source when it can be swapped without a click. Returns true while a
    /// swap is still waiting for the fade-out.
    fn service_source_queue(&mut self) -> bool {
        if self.sources.is_empty() {
            return false;
        }
        if self.source.is_some() && self.env_pos > 0 {
            return true;
        }
        if self.source.is_some() && self.retired.is_full() {
            // The control side is not collecting; keep the current source rather than
            // dropping (deallocating) the old one here.
            return true;
        }
        if let Ok(next) = self.sources.pop() {
            self.generation = next.generation;
            self.epoch = next.epoch;
            self.global = next.global;
            self.fired = false;
            if let Some(old) = self.source.replace(next.source) {
                // Room was checked above; on failure the box would be dropped here, which
                // is still correct, only not allocation-free.
                let _ = self.retired.push(old);
            }
        }
        false
    }

    /// Hands a stopped source back once its fade-out ended. With the retired ring full it
    /// stays (silent) and is tried again next block, so nothing is freed on this thread.
    fn retire_stopped(&mut self, clock: BlockClock) {
        if self.source.is_some() && !self.current(clock) {
            self.fired = false;
            if self.env_pos == 0
                && !self.retired.is_full()
                && let Some(old) = self.source.take()
            {
                let _ = self.retired.push(old);
            }
        }
    }

    /// The gate as a fire for the installed source finds it, or `None` if that fire must not
    /// start. The control side stores the deadline, then queues the fire, so the deadline
    /// read at the start of the block may be older than the fire just seen: it is read
    /// again here, after the fire. What is read may by now belong to a later start:
    /// - after a stop, which closes the gate, moves an epoch and only then can the gate open
    ///   again. The epochs are read after the deadline, so a deadline from after the stop
    ///   comes with the moved epoch, and the fire is stale;
    /// - after a newer source, queued before its fire moves the gate: the queue is looked at
    ///   after the deadline too, and a fire whose source is already replaced is dropped.
    ///
    /// The clock is read last: a callback held up since the block began must not start a
    /// fire that expired meanwhile. `clock` holds the epochs the fire was issued under.
    fn gate_for_fire(
        &self,
        sh: &OutputShared,
        ss: &SlotShared,
        clock: BlockClock,
    ) -> Option<BlockClock> {
        #[cfg(test)]
        step::at(Step::FireSeen);
        let deadline_ns = ss.deadline_ns.load(Ordering::Acquire);
        #[cfg(test)]
        step::at(Step::GateReread);
        let stopped = ss.epoch.load(Ordering::Acquire) != clock.epoch
            || sh.epoch.load(Ordering::Acquire) != clock.global;
        let replaced = !self.sources.is_empty();
        #[cfg(test)]
        step::at(Step::EpochsReread);
        let gate = BlockClock {
            now_ns: sh.now_ns(),
            deadline_ns,
            ..clock
        };
        (!stopped && !replaced && self.current(gate) && gate.open()).then_some(gate)
    }

    /// Takes or drops the queued fires. A fire is taken only for the installed source,
    /// under the stop epochs in force and with the gate open as read after the fire
    /// ([`gate_for_fire`](Self::gate_for_fire)); `clock` then holds that gate for the rest
    /// of the block. One issued before a stop (older epochs) is stale. One issued after a
    /// stop this block has not seen yet (newer epochs), or for a source still on its way,
    /// waits: at least one block, then until `fire_timeout` frames have passed, so a block
    /// longer than the timeout still gives the source its next block to arrive. Every other
    /// fire is dropped and its generation reported, so the control side never believes a
    /// slot sounds that does not. At most a queue's worth per block: each fire taken makes
    /// room for another, so draining until empty would last as long as the control side
    /// keeps queuing.
    fn service_fires(
        &mut self,
        sh: &OutputShared,
        ss: &SlotShared,
        clock: &mut BlockClock,
        frames: u32,
        timeout: u32,
    ) {
        for _ in 0..FIRE_QUEUE {
            let Ok(f) = self.fires.peek().copied() else {
                return;
            };
            let stale = f.epoch < clock.epoch || f.global < clock.global;
            let ahead = f.epoch > clock.epoch || f.global > clock.global;
            let take = if stale {
                Some(false)
            } else if ahead || f.generation > self.generation {
                if self.fire_wait >= timeout {
                    Some(false)
                } else {
                    // A callback of no frames still counts, so a device that keeps
                    // calling with none cannot hold a fire forever.
                    self.fire_wait = self.fire_wait.saturating_add(frames.max(1));
                    None
                }
            } else if f.generation == self.generation {
                let gate = self.gate_for_fire(sh, ss, *clock);
                if let Some(gate) = gate {
                    *clock = gate;
                }
                Some(gate.is_some())
            } else {
                Some(false)
            };
            let Some(take) = take else {
                return;
            };
            let _ = self.fires.pop();
            self.fire_wait = 0;
            if take {
                self.fired = true;
            } else {
                ss.dropped.store(f.generation, Ordering::Release);
            }
        }
    }

    /// Fades out a sounding slot whose gate passed. A deadline that passed moves the slot's
    /// stop epoch, for good: its source is retired, no fire issued before now starts it
    /// again, and the trip is reported. A gate closed by a stop (deadline 0) only silences
    /// the slot: the stop moves the epoch itself, and a fire issued after it must still
    /// find its epochs current. The deadline is checked once per block, so a callback that
    /// stood still past its deadline fades out over [`FADE_SECONDS`] once it runs again.
    fn check_gate(&mut self, ss: &SlotShared, clock: BlockClock) {
        if self.fired && self.current(clock) && !clock.open() {
            self.fired = false;
            if clock.deadline_ns != 0 {
                ss.epoch.fetch_add(1, Ordering::AcqRel);
                ss.tripped.store(true, Ordering::Release);
            }
        }
    }

    /// Applies queued routing changes once this slot is silent and every output it takes is
    /// free (`owner` per output channel). Returns true while a change is waiting: a channel
    /// never starts or stops carrying the signal mid-waveform, and never carries two slots.
    ///
    /// A silent slot first lets go of the outputs its next routing leaves, so two slots
    /// handing outputs to each other cannot wait on one another; and a change blocked on
    /// another slot's output is skipped once a newer one is queued behind it, since only the
    /// latest routing is meant to sound.
    fn service_route_queue(&mut self, me: u16, owner: &mut [u16], trim: &mut [f32]) -> bool {
        for _ in 0..ROUTE_QUEUE {
            let Ok(next) = self.route_changes.peek() else {
                return false;
            };
            if *next != self.routing {
                if self.env_pos > 0 {
                    return true;
                }
                for (c, (o, t)) in owner.iter_mut().zip(trim.iter_mut()).enumerate() {
                    if *o == me && !next.set.contains(c) {
                        *o = NO_OWNER;
                        *t = 0.0;
                    }
                }
                self.routing.retain(&next.set);
                let taken = owner
                    .iter()
                    .enumerate()
                    .any(|(c, &o)| o != NO_OWNER && o != me && next.set.contains(c));
                if taken {
                    if self.route_changes.slots() > 1 {
                        let _ = self.route_changes.pop();
                        continue;
                    }
                    return true;
                }
                for (c, (o, t)) in owner.iter_mut().zip(trim.iter_mut()).enumerate() {
                    if next.set.contains(c) {
                        *o = me;
                        *t = next.trims.get(c).map_or(0.0, |&x| clamp_trim(x));
                    }
                }
                self.routing = *next;
            }
            let _ = self.route_changes.pop();
        }
        // Only a change that would alter the routing holds the slot silent; one equal to
        // the routing in force is popped next block without a fade.
        self.route_changes.peek().is_ok_and(|n| *n != self.routing)
    }

    /// Silent from this block with no fade, its fire forgotten: a slot the control side cut
    /// (it stood still past its fade's bound) never finishes that fade when the device
    /// resumes, and its queued routing is taken at once.
    fn cut(&mut self) {
        self.env_pos = 0;
        self.env_target = 0;
        self.fired = false;
    }

    fn state(&self) -> OutputState {
        match (self.env_pos, self.env_target) {
            (0, 0) => OutputState::Silent,
            (e, t) if e == t => OutputState::Active,
            (_, t) if t > 0 => OutputState::FadingIn,
            _ => OutputState::FadingOut,
        }
    }
}

/// Settings every slot renders with in one block.
#[derive(Clone, Copy)]
struct BlockLimits {
    /// Envelope step per sample of a fade-out (1, or a cut's step).
    down: u32,
    gain_step: f32,
    inv_fade: f32,
    max: f32,
}

/// Callback-side renderer. Never allocates, locks or blocks after construction.
pub(crate) struct OutputRenderer {
    shared: Arc<OutputShared>,
    slots: Box<[SlotRender]>,
    /// The slot carrying each stream output channel, or [`NO_OWNER`].
    owner: Box<[u16]>,
    /// Each output channel's trim (linear, 0..=1) on its owner's signal.
    trim: Box<[f32]>,
    /// Per output channel this chunk: the sounding slot to copy from, or [`NO_OWNER`].
    feed: Box<[u16]>,
    history_channel: usize,
    history: Option<HistoryWriter>,
    max: f32,
    fade_frames: u32,
    /// Frames a fire waits for its source ([`FIRE_TIMEOUT_SECONDS`]).
    fire_timeout: u32,
    /// Envelope step per sample of a cut: `fade_frames` over [`CUT_SECONDS`].
    cut_step: u32,
    gain_step: f32,
    history_scratch: Box<[f32]>,
    taps: OutputTaps,
    ticks: rtrb::Producer<OutputTick>,
}

impl std::fmt::Debug for OutputRenderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OutputRenderer")
            .field("slots", &self.slots.len())
            .field("owner", &self.owner)
            .finish_non_exhaustive()
    }
}

impl OutputRenderer {
    /// Builds the renderer. The history channel must have been validated against
    /// `output_channels`, and a generator made for as many outputs, by the caller.
    pub(crate) fn new(cfg: RendererConfig) -> (Self, RendererParts) {
        let (shared, slots) = match cfg.source {
            OutputSource::Silence => (Arc::new(OutputShared::new(0)), Vec::new()),
            OutputSource::Generator(port) => (port.shared, port.slots),
        };
        let (history_writer, history_reader, history_channel) = match cfg.history {
            Some((ch, frames)) => {
                let (w, r) = history(frames);
                (Some(w), Some(r), usize::from(ch))
            }
            None => (None, None, 0),
        };
        let (tp, tc) = rtrb::RingBuffer::new(TICK_CAPACITY);
        let fade_frames = (FADE_SECONDS * f64::from(cfg.sample_rate)).round().max(1.0) as u32;
        let cut_frames = (CUT_SECONDS * f64::from(cfg.sample_rate)).round().max(1.0) as u32;
        let outputs = usize::from(cfg.output_channels);
        let renderer = Self {
            shared: Arc::clone(&shared),
            slots: slots.into_iter().map(SlotRender::new).collect(),
            owner: vec![NO_OWNER; outputs].into_boxed_slice(),
            trim: vec![0.0; outputs].into_boxed_slice(),
            feed: vec![NO_OWNER; outputs].into_boxed_slice(),
            history_channel,
            history: history_writer,
            max: cfg.max_level.linear(),
            fade_frames,
            fire_timeout: (FIRE_TIMEOUT_SECONDS * f64::from(cfg.sample_rate)).round() as u32,
            cut_step: fade_frames.div_ceil(cut_frames).max(1),
            gain_step: 1.0 / fade_frames as f32,
            history_scratch: vec![0.0; CHUNK].into_boxed_slice(),
            taps: cfg.taps,
            ticks: tp,
        };
        (
            renderer,
            RendererParts {
                shared,
                ticks: tc,
                history: history_reader,
            },
        )
    }

    /// Takes each slot's queued sources, routes and fires, and its gate, for a block of
    /// `frames` frames. The gate clock is read once, here, for every slot, and again only
    /// for a fire that finds its source installed.
    fn begin_block(&mut self, frames: u32) {
        let sh = &*self.shared;
        if self.slots.is_empty() {
            return;
        }
        let global = sh.epoch.load(Ordering::Acquire);
        #[cfg(test)]
        step::at(Step::GlobalRead);
        let now_ns = sh.now_ns();
        let mut blocked = false;
        for (i, (slot, ss)) in self.slots.iter_mut().zip(sh.slots()).enumerate() {
            #[cfg(test)]
            step::at(Step::ClockRead);
            let epoch = ss.epoch.load(Ordering::Acquire);
            #[cfg(test)]
            step::at(Step::EpochRead);
            // After the epoch, which a cut moves once its flag is set: a block that reads
            // the moved epoch, and so may start what was fired after the cut, sees the flag
            // too and takes the cut first. With the flag seen but not yet the epoch, the
            // slot is silent and the gate below, closed before the flag was set, starts
            // nothing. Read plainly first: a block with nothing cut writes no shared cache
            // line.
            if ss.cut.load(Ordering::Relaxed) && ss.cut.swap(false, Ordering::AcqRel) {
                slot.cut();
            }
            #[cfg(test)]
            step::at(Step::CutRead);
            let mut clock = BlockClock {
                epoch,
                global,
                now_ns,
                deadline_ns: ss.deadline_ns.load(Ordering::Acquire),
            };
            #[cfg(test)]
            step::at(Step::GateRead);
            slot.source_waiting = slot.service_source_queue();
            slot.retire_stopped(clock);
            #[cfg(test)]
            step::at(Step::SourceTaken);
            slot.service_fires(sh, ss, &mut clock, frames, self.fire_timeout);
            #[cfg(test)]
            step::at(Step::FiresTaken);
            // After the fires: a routing queued before a fire is then always seen with it,
            // so a fire never starts on outputs its slot has already left.
            slot.route_waiting =
                slot.service_route_queue(i as u16, &mut self.owner, &mut self.trim);
            #[cfg(test)]
            step::at(Step::RoutesTaken);
            blocked |= slot.route_waiting;
            slot.check_gate(ss, clock);
            let audible = slot.fired
                && slot.current(clock)
                && clock.open()
                && !sh.shutdown.load(Ordering::Acquire)
                && !slot.source_waiting;
            // Route waiting is decided below, after every slot had its turn.
            slot.env_target = if audible { self.fade_frames } else { 0 };
        }
        if blocked {
            // A slot may have released an output this block that a lower-numbered slot
            // waited for: a second pass hands it over now rather than a block later. A
            // chain of hand-overs (C frees what B waits for, B what A waits for) completes
            // here too, since each silent slot lets go of what it leaves before it checks
            // what it takes; a slot still sounding releases only after its own fade, so the
            // chain moves on one block after each fade ends.
            for (i, slot) in self.slots.iter_mut().enumerate() {
                if slot.route_waiting {
                    slot.route_waiting =
                        slot.service_route_queue(i as u16, &mut self.owner, &mut self.trim);
                }
            }
        }
        #[cfg(test)]
        step::at(Step::AllRoutesTaken);
        for (slot, ss) in self.slots.iter_mut().zip(sh.slots()) {
            // The stop epochs once more, after every routing this block took: outputs
            // routed after a stop are only visible together with the stop, so a stopped
            // source never starts on them. One already sounding still has the outputs it
            // had (a routing waits for silence), and fades out there.
            let stopped = slot.epoch < ss.epoch.load(Ordering::Acquire)
                || slot.global < sh.epoch.load(Ordering::Acquire);
            #[cfg(test)]
            step::at(Step::StopsReread);
            if slot.route_waiting || stopped {
                slot.env_target = 0;
            }
            slot.gain_target = Gain::from_bits(ss.gain_bits.load(Ordering::Acquire))
                .linear()
                .clamp(0.0, 1.0);
            if slot.env_pos == 0 {
                // Nothing audible: jump to the new gain, the fade-in provides the ramp.
                slot.gain = slot.gain_target;
            }
        }
    }

    /// The output columns of the latest rendered block, for the same callback's capture.
    pub(crate) fn taps(&self) -> &OutputTaps {
        &self.taps
    }

    /// As [`taps`](Self::taps), for a backend that converts what it writes.
    #[cfg_attr(not(any(test, windows)), allow(dead_code))]
    pub(crate) fn taps_mut(&mut self) -> &mut OutputTaps {
        &mut self.taps
    }

    /// Renders one block of `stamp.frames` frames into a buffer with `channels` channels
    /// through `write(frame, channel, value)`. Channels no slot carries, and channels at or
    /// above the stream's output channel count (devices may have more), receive zeros.
    #[inline]
    pub(crate) fn render(
        &mut self,
        stamp: OutputStamp,
        channels: usize,
        mut write: impl FnMut(usize, usize, f32),
    ) {
        self.begin_block(stamp.frames);
        let sh = &*self.shared;
        let lim = BlockLimits {
            down: if sh.cut.load(Ordering::Acquire) {
                self.cut_step
            } else {
                1
            },
            gain_step: self.gain_step,
            inv_fade: 1.0 / self.fade_frames as f32,
            max: self
                .max
                .min(f32::from_bits(sh.limit_bits.load(Ordering::Acquire))),
        };

        let frames = stamp.frames as usize;
        let mut limited: u32 = 0;
        let mut done = 0usize;
        while done < frames {
            let n = (frames - done).min(CHUNK);
            for slot in self.slots.iter_mut() {
                limited = limited.saturating_add(render_slot(slot, n, lim));
            }
            for ((f, &o), &t) in self
                .feed
                .iter_mut()
                .zip(self.owner.iter())
                .zip(self.trim.iter())
            {
                *f = if o != NO_OWNER && t > 0.0 && self.slots[usize::from(o)].sounding {
                    o
                } else {
                    NO_OWNER
                };
            }
            if let Some(h) = self.history.as_mut() {
                let buf = &mut self.history_scratch[..n];
                let mut swept = false;
                match self.feed.get(self.history_channel) {
                    Some(&o) if o != NO_OWNER => {
                        let t = self.trim[self.history_channel];
                        swept = self.slots[usize::from(o)]
                            .source
                            .as_ref()
                            .is_some_and(|s| s.sweeps());
                        for (d, &s) in buf.iter_mut().zip(&self.slots[usize::from(o)].scratch[..n])
                        {
                            *d = s * t;
                        }
                    }
                    _ => buf.fill(0.0),
                }
                h.write(stamp.start_sample + done as u64, buf, swept);
            }
            for f in 0..n {
                for c in 0..channels {
                    let v = match self.feed.get(c) {
                        Some(&o) if o != NO_OWNER => {
                            self.slots[usize::from(o)].scratch[f] * self.trim[c]
                        }
                        _ => 0.0,
                    };
                    write(done + f, c, v);
                    self.taps.store(done + f, c, v);
                }
            }
            done += n;
        }

        self.taps.finish(stamp.start_sample, stamp.frames);
        let mut state = OutputState::Silent;
        let mut emitted = false;
        for (slot, ss) in self.slots.iter().zip(sh.slots()) {
            let s = slot.state();
            ss.set_state(s);
            state = state.loudest(s);
            emitted |= slot.env_pos > 0;
        }
        if emitted {
            sh.emitted.store(true, Ordering::Release);
        }
        sh.set_state(state);
        sh.frames_rendered
            .fetch_add(stamp.frames.into(), Ordering::Relaxed);
        if limited > 0 {
            sh.limited_samples
                .fetch_add(limited.into(), Ordering::Relaxed);
        }
        let tick = OutputTick {
            start_sample: stamp.start_sample,
            frames: stamp.frames,
            flags: stamp.flags,
            callback_ns: stamp.callback_ns,
            playback_ns: stamp.playback_ns,
            limited_samples: limited,
            state,
        };
        if self.ticks.push(tick).is_err() {
            sh.ticks_dropped.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// Renders `n` samples of one slot into its scratch: source, fade envelope, gain, then the
/// not-finite check and the peak clamp. Trims are applied when copying to outputs; they are
/// at most 1, so the clamp here bounds every output. Returns the samples limited. A silent
/// slot with nothing to fade costs one test.
fn render_slot(slot: &mut SlotRender, n: usize, lim: BlockLimits) -> u32 {
    if slot.env_pos == 0 && slot.env_target == 0 {
        slot.sounding = false;
        return 0;
    }
    slot.sounding = true;
    let buf = &mut slot.scratch[..n];
    match slot.source.as_mut() {
        Some(src) => src.fill(buf),
        None => buf.fill(0.0),
    }
    let mut limited: u32 = 0;
    for v in buf.iter_mut() {
        if slot.env_pos < slot.env_target {
            slot.env_pos += 1;
        } else if slot.env_pos > slot.env_target {
            slot.env_pos = slot.env_pos.saturating_sub(lim.down).max(slot.env_target);
        }
        slot.gain = step_toward(slot.gain, slot.gain_target, lim.gain_step);
        let x = *v * (slot.env_pos as f32 * lim.inv_fade) * slot.gain;
        *v = if !x.is_finite() {
            limited = limited.saturating_add(1);
            0.0
        } else if x.abs() > lim.max {
            limited = limited.saturating_add(1);
            x.clamp(-lim.max, lim.max)
        } else {
            x
        };
    }
    limited
}

/// One linear ramp step; snaps to the target when within a step so float residue never
/// leaves the ramp hanging just short of it.
#[inline]
fn step_toward(x: f32, target: f32, step: f32) -> f32 {
    if (target - x).abs() <= step {
        target
    } else if x < target {
        x + step
    } else {
        x - step
    }
}
