//! The output path shared by every backend: renders silence or the generator, applies
//! fades, gain and the global level limit, records the generator history and emits one
//! [`OutputTick`] per callback.
//!
//! Safety contract (CLAUDE.md "Audio safety"): with [`OutputSource::Silence`] nothing but
//! zeros is ever written. With a generator, every change of audibility is a linear ramp
//! over [`FADE_SECONDS`] (decision 6b: never a hard cut), and every written sample is
//! bounded by the request's [`MaxLevel`]; limited samples are counted and flagged.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::block::BlockFlags;
use crate::generator::{GeneratorPort, Slot};
use crate::history::HistoryReader;
use crate::level::{Gain, MaxLevel};

mod render;
#[cfg(test)]
mod tests;

pub(crate) use render::OutputRenderer;

/// Fade length for start, stop and source swaps (decision 6b).
pub const FADE_SECONDS: f64 = 0.020;

/// Fade length when the device clock changed under the stream ([`OutputShared::cut`]):
/// short enough that next to nothing plays on a clock that may be wrong (another rate, a
/// slipping source), long enough not to be a step (a step is a broadband click at full
/// level).
pub const CUT_SECONDS: f64 = 0.002;

/// What the output callback emits.
#[derive(Debug, Default)]
pub enum OutputSource {
    /// Zeros on every channel. Never anything else.
    #[default]
    Silence,
    /// A lock-free controlled generator; see [`generator`](crate::generator()).
    Generator(GeneratorPort),
}

/// Audibility of the output or of one generator slot, as of the most recent rendered block.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputState {
    /// Only zeros are written.
    Silent,
    /// Ramping up.
    FadingIn,
    /// At the set gain.
    Active,
    /// Ramping down (stop, shutdown or source swap).
    FadingOut,
}

impl OutputState {
    fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::FadingIn,
            2 => Self::Active,
            3 => Self::FadingOut,
            _ => Self::Silent,
        }
    }

    /// The state of an output made of several slots: active while any slot is, then fading
    /// in, then fading out; silent only when every slot is.
    pub(crate) fn loudest(self, other: Self) -> Self {
        fn rank(s: OutputState) -> u8 {
            match s {
                OutputState::Silent => 0,
                OutputState::FadingOut => 1,
                OutputState::FadingIn => 2,
                OutputState::Active => 3,
            }
        }
        if rank(other) > rank(self) {
            other
        } else {
            self
        }
    }

    fn to_u8(self) -> u8 {
        match self {
            Self::Silent => 0,
            Self::FadingIn => 1,
            Self::Active => 2,
            Self::FadingOut => 3,
        }
    }
}

/// A gate deadline that never passes.
pub(crate) const NO_DEADLINE: u64 = u64::MAX;

/// State of one generator slot shared between the control side and the output callback.
#[derive(Debug)]
pub(crate) struct SlotShared {
    /// Moved by every stop of this slot and by a gate trip: a source or fire issued under
    /// an older epoch never sounds.
    pub(crate) epoch: AtomicU64,
    /// Gate deadline, ns since [`OutputShared::origin`]; 0 is closed, [`NO_DEADLINE`] open.
    pub(crate) deadline_ns: AtomicU64,
    /// The gate passed while the slot sounded; taken by the control side.
    pub(crate) tripped: AtomicBool,
    /// Generation of the latest fire the callback dropped; 0 for none. Taken by the control
    /// side.
    pub(crate) dropped: AtomicU64,
    pub(crate) gain_bits: AtomicU32,
    /// Silence the slot from the next block on, with no fade: set by the control side only
    /// for a slot whose callback stood still past its fade's bound, taken by the callback.
    pub(crate) cut: AtomicBool,
    state: AtomicU8,
}

impl Default for SlotShared {
    fn default() -> Self {
        Self {
            epoch: AtomicU64::new(0),
            deadline_ns: AtomicU64::new(0),
            tripped: AtomicBool::new(false),
            dropped: AtomicU64::new(0),
            gain_bits: AtomicU32::new(Gain::UNITY.to_bits()),
            cut: AtomicBool::new(false),
            state: AtomicU8::new(OutputState::Silent.to_u8()),
        }
    }
}

impl SlotShared {
    pub(crate) fn state(&self) -> OutputState {
        OutputState::from_u8(self.state.load(Ordering::Acquire))
    }

    pub(crate) fn set_state(&self, state: OutputState) {
        self.state.store(state.to_u8(), Ordering::Release);
    }
}

/// State shared between control threads and the output callback.
#[derive(Debug)]
pub(crate) struct OutputShared {
    /// One per generator slot; empty for a silent output.
    slots: Box<[SlotShared]>,
    /// Per output: the operator enabled it. A disabled output is written zeros whatever is
    /// routed to it; read once per output per chunk, so a flag, never a lock.
    enabled: Box<[AtomicBool]>,
    /// Zero of the gate clock: the callback reads `origin.elapsed()` once per block.
    pub(crate) origin: Instant,
    /// Moved by every stop of all slots: as each slot's own epoch, for all of them.
    pub(crate) epoch: AtomicU64,
    /// The stream is stopping: fade out and stay silent for good.
    pub(crate) shutdown: AtomicBool,
    /// The device clock changed: as `shutdown`, over [`CUT_SECONDS`].
    pub(crate) cut: AtomicBool,
    /// Sample-peak limit set while the stream runs (linear, `f32` bits): the callback
    /// enforces the lower of it and the limit the stream was opened with, so it can tighten
    /// the open limit but never loosen it.
    pub(crate) limit_bits: AtomicU32,
    /// The loudest slot's audibility (see [`OutputState::loudest`]).
    state: AtomicU8,
    /// Anything other than zeros was ever written.
    pub(crate) emitted: AtomicBool,
    pub(crate) limited_samples: AtomicU64,
    pub(crate) frames_rendered: AtomicU64,
    pub(crate) ticks_dropped: AtomicU64,
}

impl OutputShared {
    /// Whether output `c` may carry anything; outputs beyond the stream's never do.
    #[inline]
    pub(crate) fn output_on(&self, c: usize) -> bool {
        self.enabled
            .get(c)
            .is_some_and(|e| e.load(Ordering::Relaxed))
    }

    /// Enables or disables output `c`; outside the stream, nothing.
    pub(crate) fn set_output_on(&self, c: usize, on: bool) {
        if let Some(e) = self.enabled.get(c) {
            e.store(on, Ordering::Release);
        }
    }

    /// Shared state for `slots` generator slots, all silent.
    pub(crate) fn new(slots: u16) -> Self {
        Self {
            slots: (0..slots).map(|_| SlotShared::default()).collect(),
            enabled: (0..slots).map(|_| AtomicBool::new(true)).collect(),
            origin: Instant::now(),
            epoch: AtomicU64::new(0),
            shutdown: AtomicBool::new(false),
            cut: AtomicBool::new(false),
            limit_bits: AtomicU32::new(1.0f32.to_bits()),
            state: AtomicU8::new(OutputState::Silent.to_u8()),
            emitted: AtomicBool::new(false),
            limited_samples: AtomicU64::new(0),
            frames_rendered: AtomicU64::new(0),
            ticks_dropped: AtomicU64::new(0),
        }
    }

    pub(crate) fn slot(&self, slot: Slot) -> Option<&SlotShared> {
        self.slots.get(usize::from(slot.index()))
    }

    pub(crate) fn slots(&self) -> &[SlotShared] {
        &self.slots
    }

    pub(crate) fn state(&self) -> OutputState {
        OutputState::from_u8(self.state.load(Ordering::Acquire))
    }

    pub(crate) fn set_state(&self, state: OutputState) {
        self.state.store(state.to_u8(), Ordering::Release);
    }

    /// A gate deadline on the callback's clock: `None` never passes; an instant before
    /// the origin has passed already (but is not 0, which means closed by a stop).
    pub(crate) fn deadline_ns(&self, until: Option<Instant>) -> u64 {
        match until {
            None => NO_DEADLINE,
            Some(at) => u64::try_from(at.saturating_duration_since(self.origin).as_nanos())
                .unwrap_or(NO_DEADLINE - 1)
                .clamp(1, NO_DEADLINE - 1),
        }
    }

    /// Nanoseconds since [`origin`](Self::origin): the gate clock.
    pub(crate) fn now_ns(&self) -> u64 {
        u64::try_from(self.origin.elapsed().as_nanos()).unwrap_or(NO_DEADLINE - 1)
    }

    pub(crate) fn begin_shutdown(&self) {
        self.shutdown.store(true, Ordering::Release);
    }

    /// The device clock changed under the stream: fade out over [`CUT_SECONDS`] from the
    /// next rendered block and stay silent for good, like a shutdown. Lock-free, callable
    /// from a driver callback. Only the ASIO backend (Windows) reports clock events.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn cut(&self) {
        self.cut.store(true, Ordering::Release);
        self.shutdown.store(true, Ordering::Release);
    }

    pub(crate) fn has_emitted(&self) -> bool {
        self.emitted.load(Ordering::Acquire)
    }

    pub(crate) fn stats(&self) -> OutputStats {
        OutputStats {
            state: self.state(),
            frames_rendered: self.frames_rendered.load(Ordering::Relaxed),
            limited_samples: self.limited_samples.load(Ordering::Relaxed),
            ticks_dropped: self.ticks_dropped.load(Ordering::Relaxed),
        }
    }
}

/// Output-side counters.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputStats {
    /// Audibility as of the latest block.
    pub state: OutputState,
    /// Frames rendered since open.
    pub frames_rendered: u64,
    /// Samples that hit the [`MaxLevel`] limit or were not finite. Non-zero means a level
    /// computation upstream is wrong.
    pub limited_samples: u64,
    /// [`OutputTick`] records lost because nobody drained them.
    pub ticks_dropped: u64,
}

/// One output callback's timing.
///
/// Lets a consumer relate output sample indices to host time. The host's playback time is
/// an estimate that misses converter and external latency; the loopback correlation is the
/// truth (decision 3a). On single-callback backends (JACK, fake) `start_sample` is the same
/// index as the capture block of the same cycle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputTick {
    /// Output index of the first frame.
    pub start_sample: u64,
    /// Frames rendered.
    pub frames: u32,
    /// Continuity bits of the output index (gaps, xruns, config changes).
    pub flags: BlockFlags,
    /// When the callback ran (backend clock, ns).
    pub callback_ns: u64,
    /// Host estimate of when the first frame reaches the DAC, if any.
    pub playback_ns: Option<u64>,
    /// Samples in this block that were limited (see [`OutputStats::limited_samples`]).
    pub limited_samples: u32,
    /// Audibility at the end of this block.
    pub state: OutputState,
}

/// Index and timing of one output block, supplied by the backend.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OutputStamp {
    pub(crate) start_sample: u64,
    pub(crate) frames: u32,
    pub(crate) flags: BlockFlags,
    pub(crate) callback_ns: u64,
    pub(crate) playback_ns: Option<u64>,
}

/// Settings for [`OutputRenderer::new`].
#[derive(Debug)]
pub(crate) struct RendererConfig {
    pub(crate) source: OutputSource,
    /// Channels the stream exposes; the generator routes must be below this.
    pub(crate) output_channels: u16,
    pub(crate) sample_rate: u32,
    pub(crate) max_level: MaxLevel,
    /// Output channel to record and how many frames to keep.
    pub(crate) history: Option<(u16, usize)>,
}

/// What the stream keeps from the renderer.
#[derive(Debug)]
pub(crate) struct RendererParts {
    pub(crate) shared: Arc<OutputShared>,
    pub(crate) ticks: rtrb::Consumer<OutputTick>,
    pub(crate) history: Option<HistoryReader>,
}
