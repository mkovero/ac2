//! The callback-side renderer: fades, gain, limit, routing and history per block.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use super::{
    CUT_SECONDS, FADE_SECONDS, OutputShared, OutputSource, OutputStamp, OutputState, OutputTick,
    RendererConfig, RendererParts,
};
use crate::generator::{RouteSet, SignalSource};
use crate::history::{HistoryWriter, history};
use crate::level::Gain;

/// Tick records kept for the consumer: several seconds even at small blocks.
const TICK_CAPACITY: usize = 4096;
/// Mono render chunk; callbacks larger than this are rendered in pieces.
pub(super) const CHUNK: usize = 1024;

/// Callback-side renderer. Never allocates, locks or blocks after construction.
pub(crate) struct OutputRenderer {
    shared: Arc<OutputShared>,
    sources: Option<rtrb::Consumer<Box<dyn SignalSource>>>,
    retired: Option<rtrb::Producer<Box<dyn SignalSource>>>,
    source: Option<Box<dyn SignalSource>>,
    route_changes: Option<rtrb::Consumer<RouteSet>>,
    routes: RouteSet,
    output_channels: usize,
    history_channel: usize,
    history: Option<HistoryWriter>,
    max: f32,
    /// Fade envelope position in samples, 0 (silent) ..= `fade_frames` (full). An integer
    /// position makes the end points exact: a fade-out reaches true zero after exactly
    /// `fade_frames` samples, with no float accumulation residue.
    env_pos: u32,
    fade_frames: u32,
    /// Envelope step per sample of a cut: `fade_frames` over [`CUT_SECONDS`].
    cut_step: u32,
    gain: f32,
    gain_step: f32,
    scratch: Box<[f32]>,
    zeros: Box<[f32]>,
    ticks: rtrb::Producer<OutputTick>,
}

impl std::fmt::Debug for OutputRenderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OutputRenderer")
            .field("routes", &self.routes)
            .field("env_pos", &self.env_pos)
            .finish_non_exhaustive()
    }
}

impl OutputRenderer {
    /// Builds the renderer. Routes and history channel must have been validated against
    /// `output_channels` by the caller.
    pub(crate) fn new(cfg: RendererConfig) -> (Self, RendererParts) {
        let (shared, sources, retired, route_changes, routes) = match cfg.source {
            OutputSource::Silence => (
                Arc::new(OutputShared::default()),
                None,
                None,
                None,
                RouteSet::default(),
            ),
            OutputSource::Generator(port) => (
                port.shared,
                Some(port.sources),
                Some(port.retired),
                Some(port.route_changes),
                port.set,
            ),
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
        let renderer = Self {
            shared: Arc::clone(&shared),
            sources,
            retired,
            source: None,
            route_changes,
            routes,
            output_channels: usize::from(cfg.output_channels),
            history_channel,
            history: history_writer,
            max: cfg.max_level.linear(),
            env_pos: 0,
            fade_frames,
            cut_step: fade_frames.div_ceil(cut_frames).max(1),
            gain: 0.0,
            gain_step: 1.0 / fade_frames as f32,
            scratch: vec![0.0; CHUNK].into_boxed_slice(),
            zeros: vec![0.0; CHUNK].into_boxed_slice(),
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

    fn is_routed(&self, channel: usize) -> bool {
        channel < self.output_channels && self.routes.contains(channel)
    }

    /// Applies a queued routing change once nothing is audible. Returns true while a change
    /// is waiting for the fade-out: a channel never starts or stops carrying the signal
    /// mid-waveform.
    fn service_route_queue(&mut self) -> bool {
        let Some(queue) = self.route_changes.as_mut() else {
            return false;
        };
        loop {
            let Ok(next) = queue.peek().copied() else {
                return false;
            };
            if next != self.routes && self.env_pos > 0 {
                return true;
            }
            self.routes = next;
            let _ = queue.pop();
        }
    }

    /// Takes a queued source when it can be swapped without a click. Returns true while a
    /// swap is still waiting for the fade-out.
    fn service_source_queue(&mut self) -> bool {
        let Some(queue) = self.sources.as_mut() else {
            return false;
        };
        if queue.is_empty() {
            return false;
        }
        if self.source.is_some() && self.env_pos > 0 {
            return true;
        }
        let Some(retired) = self.retired.as_mut() else {
            return false;
        };
        if self.source.is_some() && retired.is_full() {
            // The control side is not collecting; keep the current source rather than
            // dropping (deallocating) the old one here.
            return true;
        }
        if let Ok(next) = queue.pop()
            && let Some(old) = self.source.replace(next)
        {
            // Room was checked above; on failure the box would be dropped here, which is
            // still correct, only not allocation-free.
            let _ = retired.push(old);
        }
        false
    }

    /// Renders one block of `stamp.frames` frames into a buffer with `channels` channels
    /// through `write(frame, channel, value)`. Channels at or above the stream's output
    /// channel count (devices may have more) receive zeros.
    #[inline]
    pub(crate) fn render(
        &mut self,
        stamp: OutputStamp,
        channels: usize,
        mut write: impl FnMut(usize, usize, f32),
    ) {
        let swap_waiting = self.service_source_queue() | self.service_route_queue();
        let sh = &*self.shared;
        let audible = sh.run.load(Ordering::Acquire)
            && !sh.shutdown.load(Ordering::Acquire)
            && self.source.is_some()
            && !swap_waiting;
        let env_target = if audible { self.fade_frames } else { 0 };
        let down = if sh.cut.load(Ordering::Acquire) {
            self.cut_step
        } else {
            1
        };
        let gain_target = Gain::from_bits(sh.gain_bits.load(Ordering::Acquire))
            .linear()
            .clamp(0.0, 1.0);
        if self.env_pos == 0 {
            // Nothing audible: jump to the new gain, the fade-in provides the ramp.
            self.gain = gain_target;
        }
        let max = self
            .max
            .min(f32::from_bits(sh.limit_bits.load(Ordering::Acquire)));
        let inv_fade = 1.0 / self.fade_frames as f32;
        let history_routed = self.is_routed(self.history_channel);

        let frames = stamp.frames as usize;
        let mut limited: u32 = 0;
        let mut done = 0usize;
        while done < frames {
            let n = (frames - done).min(CHUNK);
            let buf = &mut self.scratch[..n];
            if self.env_pos == 0 && env_target == 0 {
                buf.fill(0.0);
            } else {
                match self.source.as_mut() {
                    Some(src) => src.fill(buf),
                    None => buf.fill(0.0),
                }
                for v in buf.iter_mut() {
                    if self.env_pos < env_target {
                        self.env_pos += 1;
                    } else if self.env_pos > env_target {
                        self.env_pos = self.env_pos.saturating_sub(down).max(env_target);
                    }
                    self.gain = step_toward(self.gain, gain_target, self.gain_step);
                    let x = *v * (self.env_pos as f32 * inv_fade) * self.gain;
                    *v = if !x.is_finite() {
                        limited = limited.saturating_add(1);
                        0.0
                    } else if x.abs() > max {
                        limited = limited.saturating_add(1);
                        x.clamp(-max, max)
                    } else {
                        x
                    };
                }
            }
            let buf = &self.scratch[..n];
            if let Some(h) = self.history.as_mut() {
                let start = stamp.start_sample + done as u64;
                h.write(
                    start,
                    if history_routed {
                        buf
                    } else {
                        &self.zeros[..n]
                    },
                );
            }
            for (f, &v) in buf.iter().enumerate() {
                for c in 0..channels {
                    let routed = c < self.output_channels && self.routes.contains(c);
                    write(done + f, c, if routed { v } else { 0.0 });
                }
            }
            done += n;
        }

        let state = match (self.env_pos, env_target) {
            (0, 0) => OutputState::Silent,
            (e, t) if e == t => OutputState::Active,
            (_, t) if t > 0 => OutputState::FadingIn,
            _ => OutputState::FadingOut,
        };
        if self.env_pos > 0 {
            sh.emitted.store(true, Ordering::Release);
        }
        sh.state.store(state.to_u8(), Ordering::Release);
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
