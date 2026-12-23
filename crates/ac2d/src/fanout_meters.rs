//! The stream meters' running levels, updated from each block's statistics.

use std::sync::atomic::Ordering;

use super::{
    Block, CAL_FLOOR_DBFS, CLIP_FULL_SCALE, InputMeters, METER_AGREE_DB, METER_FAST_S, METER_SLOW_S,
};

/// Running per-input mean square, τ = 1 s and 0.2 s, the clip marks, and how
/// long the two mean squares have agreed.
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
