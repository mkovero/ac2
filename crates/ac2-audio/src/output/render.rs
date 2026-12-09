//! The callback-side renderer: per generator slot fades, gain, limit and routes; one owner
//! per output channel; history and one tick per block.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use super::{
    CUT_SECONDS, FADE_SECONDS, OutputShared, OutputSource, OutputStamp, OutputState, OutputTick,
    RendererConfig, RendererParts,
};
use crate::generator::{ROUTE_QUEUE, Routing, SignalSource, SlotPort, clamp_trim};
use crate::history::{HistoryWriter, history};
use crate::level::Gain;

/// Tick records kept for the consumer: several seconds even at small blocks.
const TICK_CAPACITY: usize = 4096;
/// Mono render chunk; callbacks larger than this are rendered in pieces.
pub(super) const CHUNK: usize = 1024;
/// No slot carries the output channel.
const NO_OWNER: u16 = u16::MAX;

/// Callback side of one generator slot.
struct SlotRender {
    sources: rtrb::Consumer<Box<dyn SignalSource>>,
    retired: rtrb::Producer<Box<dyn SignalSource>>,
    source: Option<Box<dyn SignalSource>>,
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

impl SlotRender {
    fn new(port: SlotPort) -> Self {
        Self {
            sources: port.sources,
            retired: port.retired,
            source: None,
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
        if let Ok(next) = self.sources.pop()
            && let Some(old) = self.source.replace(next)
        {
            // Room was checked above; on failure the box would be dropped here, which is
            // still correct, only not allocation-free.
            let _ = self.retired.push(old);
        }
        false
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
        !self.route_changes.is_empty()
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
    /// Envelope step per sample of a cut: `fade_frames` over [`CUT_SECONDS`].
    cut_step: u32,
    gain_step: f32,
    history_scratch: Box<[f32]>,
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
            cut_step: fade_frames.div_ceil(cut_frames).max(1),
            gain_step: 1.0 / fade_frames as f32,
            history_scratch: vec![0.0; CHUNK].into_boxed_slice(),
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

    /// Takes each slot's queued changes and run state for this block.
    fn begin_block(&mut self) {
        let sh = &*self.shared;
        let stopping = sh.shutdown.load(Ordering::Acquire);
        let mut blocked = false;
        for (i, slot) in self.slots.iter_mut().enumerate() {
            slot.source_waiting = slot.service_source_queue();
            slot.route_waiting =
                slot.service_route_queue(i as u16, &mut self.owner, &mut self.trim);
            blocked |= slot.route_waiting;
        }
        if blocked {
            // A slot may have released an output this block that a lower-numbered slot
            // waited for: a second pass hands it over now rather than a block later.
            for (i, slot) in self.slots.iter_mut().enumerate() {
                if slot.route_waiting {
                    slot.route_waiting =
                        slot.service_route_queue(i as u16, &mut self.owner, &mut self.trim);
                }
            }
        }
        for (slot, ss) in self.slots.iter_mut().zip(sh.slots()) {
            let audible = ss.run.load(Ordering::Acquire)
                && !stopping
                && slot.source.is_some()
                && !slot.source_waiting
                && !slot.route_waiting;
            slot.env_target = if audible { self.fade_frames } else { 0 };
            slot.gain_target = Gain::from_bits(ss.gain_bits.load(Ordering::Acquire))
                .linear()
                .clamp(0.0, 1.0);
            if slot.env_pos == 0 {
                // Nothing audible: jump to the new gain, the fade-in provides the ramp.
                slot.gain = slot.gain_target;
            }
        }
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
        self.begin_block();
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
                match self.feed.get(self.history_channel) {
                    Some(&o) if o != NO_OWNER => {
                        let t = self.trim[self.history_channel];
                        for (d, &s) in buf.iter_mut().zip(&self.slots[usize::from(o)].scratch[..n])
                        {
                            *d = s * t;
                        }
                    }
                    _ => buf.fill(0.0),
                }
                h.write(stamp.start_sample + done as u64, buf);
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
                }
            }
            done += n;
        }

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
