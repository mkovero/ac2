//! The stream meters' running levels, updated from each block's statistics.

use std::sync::atomic::Ordering;

use super::{Block, CLIP_FULL_SCALE, InputMeters, METER_FAST_S, METER_SLOW_S};

/// Running per-input mean square, τ = 1 s and 0.2 s, and the clip marks.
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
    let alpha = |tau: f64| 1.0 - (-f64::from(block.frames) / (rate * tau)).exp();
    let (a_slow, a_fast) = (alpha(METER_SLOW_S), alpha(METER_FAST_S));
    for (ch, (m, st)) in ms.iter_mut().zip(&block.stats).enumerate().take(n) {
        let sq = st.sum_sq / frames as f64;
        if st.peak >= CLIP_FULL_SCALE {
            meters.clip_end[ch].store(block.end_sample(), Ordering::Release);
        }
        m.0 += a_slow * (sq - m.0);
        m.1 += a_fast * (sq - m.1);
        meters.ms[ch].store(m.0.to_bits(), Ordering::Release);
        meters.fast[ch].store(m.1.to_bits(), Ordering::Release);
    }
}
