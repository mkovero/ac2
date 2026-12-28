//! The stream meters' running levels, updated from each block's statistics.

use std::sync::atomic::Ordering;

use super::{
    Block, CAL_FLOOR_DBFS, CLIP_FULL_SCALE, InputMeters, METER_AGREE_DB, METER_FAST_S, METER_SLOW_S,
};

/// The newest second of every captured channel. Whether a calibrator's tone stands out of
/// the noise is read from the audio the calibration itself was, so it has to be kept: nothing
/// says beforehand when one is asked for.
#[derive(Debug)]
pub(super) struct Recent {
    /// Interleaved as the blocks are, a ring of whole frames.
    data: Vec<f32>,
    channels: usize,
    /// The ring's next frame to write.
    at: usize,
    /// Frames written, up to the ring's length.
    held: usize,
}

impl Recent {
    pub(super) fn new(channels: usize, rate: u32) -> Self {
        Self {
            data: vec![0.0; channels * rate as usize],
            channels: channels.max(1),
            at: 0,
            held: 0,
        }
    }

    pub(super) fn push(&mut self, interleaved: &[f32]) {
        let len = self.data.len() / self.channels;
        if len == 0 {
            return;
        }
        let frames = interleaved.len() / self.channels;
        let mut from = frames.saturating_sub(len);
        while from < frames {
            let n = (len - self.at).min(frames - from);
            let (to, src) = (self.at * self.channels, from * self.channels);
            let k = n * self.channels;
            self.data[to..to + k].copy_from_slice(&interleaved[src..src + k]);
            self.at = (self.at + n) % len;
            self.held = (self.held + n).min(len);
            from += n;
        }
    }

    pub(super) fn of(&self, ch: usize) -> Vec<f64> {
        let len = self.data.len() / self.channels;
        (0..self.held)
            .filter_map(|i| {
                let frame = (self.at + len - self.held + i) % len;
                self.data.get(frame * self.channels + ch)
            })
            .map(|&v| f64::from(v))
            .collect()
    }
}

/// Running per-input mean square, τ = 1 s and 0.2 s, the clip marks, and how
/// long the two mean squares have agreed; keeps the samples ([`Recent`]).
pub(super) fn update_input_meters(
    meters: &InputMeters,
    ms: &mut [(f64, f64)],
    block: &Block,
    rate: f64,
) {
    let n = usize::from(block.channels).max(1);
    let frames = block.data.len() / n;
    if frames == 0 {
        return;
    }
    // Before the counts: a reader told that the level is steady finds the audio that says so.
    meters.recent().push(&block.data);
    let alpha = |tau: f64| 1.0 - (-f64::from(block.frames) / (rate * tau)).exp();
    let (a_slow, a_fast) = (alpha(METER_SLOW_S), alpha(METER_FAST_S));
    let power = |db: f64| 10f64.powf(db / 10.0);
    let agree = power(-METER_AGREE_DB)..=power(METER_AGREE_DB);
    // 0 dBFS is a full-scale sine, mean square ½.
    let floor = power(CAL_FLOOR_DBFS) / 2.0;
    for (ch, (m, st)) in ms.iter_mut().zip(&block.stats).enumerate().take(n) {
        let sq = st.sum_sq / frames as f64;
        if st.peak >= CLIP_FULL_SCALE {
            meters.clip_end[ch].store(block.end_sample(), Ordering::Release);
        }
        m.0 += a_slow * (sq - m.0);
        m.1 += a_fast * (sq - m.1);
        let agreed = if m.0 > floor && agree.contains(&(m.1 / m.0)) {
            // Audio lost before this block may have held anything: only what follows counts.
            let before = if block.flags.breaks_continuity() {
                0
            } else {
                meters.agreed[ch].load(Ordering::Relaxed)
            };
            before + u64::from(block.frames)
        } else {
            0
        };
        // Before the mean squares: a reader that takes them first never pairs a newer mean
        // square with an older count.
        meters.agreed[ch].store(agreed, Ordering::Release);
        meters.ms[ch].store(m.0.to_bits(), Ordering::Release);
    }
}
