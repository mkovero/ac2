//! The count path's ring: where each input's frames land at their k, and what the joiner
//! counts when they land late, behind or beyond it.

use std::time::{Duration, Instant};

use super::InputState;

/// A late frame; `margin_s`: its arrival margin, how far before the frame came the blocks
/// released had wanted its first sample (negative); `servo`: the servo places the column.
pub(super) fn late(i: &mut InputState, now: Instant, margin_s: f64, servo: bool) {
    i.late += 1;
    i.pending_late = true;
    match i.late_at.back_mut() {
        Some((t, n)) if now.duration_since(*t) < Duration::from_secs(1) => *n += 1,
        _ => i.late_at.push_back((now, 1)),
    }
    i.late_run.get_or_insert(now);
    if i.late_log.frame(now, margin_s) {
        let path = if servo {
            "on the clock servo"
        } else {
            "on the count path"
        };
        tracing::info!(
            "remote input {}: frames arrive late ({path}): arrival margin {:+.1} ms",
            i.slot,
            margin_s * 1e3
        );
    }
}

/// No late frame this long ends an episode of them.
pub(super) const LATE_QUIET: Duration = Duration::from_secs(10);

/// Late frames as the journal tells them: a line where an episode begins, one where it ends,
/// none per frame (a loaded link sends them by the hundred).
#[derive(Debug, Default)]
pub(super) struct LateEpisode {
    /// The episode's first and last late frame, its frames and least margin, s.
    open: Option<(Instant, Instant, u64, f64)>,
}

/// An episode of late frames, once over.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct LateEnded {
    pub(super) frames: u64,
    pub(super) span: Duration,
    pub(super) worst_s: f64,
}

impl LateEpisode {
    /// A late frame: true when it begins an episode.
    pub(super) fn frame(&mut self, now: Instant, margin_s: f64) -> bool {
        match &mut self.open {
            Some((_, last, n, worst)) => {
                *last = now;
                *n += 1;
                *worst = worst.min(margin_s);
                false
            }
            None => {
                self.open = Some((now, now, 1, margin_s));
                true
            }
        }
    }

    /// The episode, once [`LATE_QUIET`] has passed without a late frame.
    pub(super) fn end(&mut self, now: Instant) -> Option<LateEnded> {
        let (from, last, frames, worst_s) = self.open?;
        if now.duration_since(last) < LATE_QUIET {
            return None;
        }
        self.open = None;
        Some(LateEnded {
            frames,
            span: last.duration_since(from),
            worst_s,
        })
    }
}

/// A frame of the count path came after its samples were needed: late, or in `quiet` (the
/// servo places the column) only the run that a dry ring is told by. `margin_s` as for
/// [`late`].
pub(super) fn behind(i: &mut InputState, now: Instant, quiet: bool, margin_s: f64) {
    if quiet {
        i.late_run.get_or_insert(now);
    } else {
        late(i, now, margin_s, false);
    }
}

/// Moves k by `by` samples: the ring starts over at the new map, one gap. In `quiet` the
/// column is the servo's, so the move is neither counted nor marked; `owned`: the input's
/// map is the servo's, so the move is counted (audio lost to the count path's column) but
/// not marked.
pub(super) fn slip(i: &mut InputState, by: i64, released: u64, quiet: bool, owned: bool) {
    if by == 0 {
        return;
    }
    if let Some(k) = &mut i.k {
        *k += by;
    }
    i.late_run = None;
    i.ahead_run = None;
    i.ring.clear();
    i.ring_start = released;
    if !quiet {
        slip_counted(i, by, !owned);
    }
}

/// A move of the input's k by `by`, in its figures and the log; `mark`: on the next
/// released block too.
pub(super) fn slip_counted(i: &mut InputState, by: i64, mark: bool) {
    if by == 0 {
        return;
    }
    i.slips += 1;
    i.last_slip = Some(by);
    if mark {
        i.pending_slip += by;
    }
    tracing::warn!("remote input {} slipped {by} samples", i.slot);
}

/// Moves k to `to` with the ring: every sample it holds keeps its remote index, so the count
/// path stays where the servo places the input. The samples k moved by.
pub(super) fn realign(i: &mut InputState, to: i64) -> i64 {
    let Some(k) = i.k else {
        return 0;
    };
    let by = to - k;
    if by != 0 {
        i.k = Some(to);
        i.ring_start = i.ring_start.saturating_add_signed(by);
    }
    by
}

pub(super) fn margin_seen(i: &mut InputState, margin: f64, now: Instant) {
    match i.margins.back_mut() {
        Some((t, m)) if now.duration_since(*t) < Duration::from_secs(1) => *m = m.min(margin),
        _ => i.margins.push_back((now, margin)),
    }
}

/// Writes `samples` at local index `start` into the ring, skipping what was released.
pub(super) fn write(i: &mut InputState, start: i64, samples: &[f32], released: u64) {
    let skip = usize::try_from((released as i64 - start).max(0)).unwrap_or(usize::MAX);
    let Some(samples) = samples.get(skip..) else {
        return;
    };
    let at = u64::try_from(start.max(released as i64)).unwrap_or(0);
    if i.ring.is_empty() {
        i.ring_start = at;
    }
    while i.ring_start > at {
        i.ring.push_front(f32::NAN);
        i.ring_start -= 1;
    }
    while i.ring_end() < at {
        i.ring.push_back(f32::NAN);
    }
    let base = usize::try_from(at - i.ring_start).unwrap_or(usize::MAX);
    for (k, &v) in samples.iter().enumerate() {
        if let Some(slot) = i.ring.get_mut(base.saturating_add(k)) {
            *slot = v;
        } else {
            i.ring.push_back(v);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_burst_of_late_frames_is_one_start_and_one_end() {
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut e = LateEpisode::default();
        let mut starts = 0;
        let mut ends = Vec::new();
        // 200 late frames 5 ms apart, then quiet, checked as the joiner's report does.
        for k in 0..200u64 {
            starts += u32::from(e.frame(at(k * 5), -0.001 * (k % 7) as f64));
            ends.extend(e.end(at(k * 5)));
        }
        for s in 1..=12u64 {
            ends.extend(e.end(at(995 + s * 1000)));
        }
        assert_eq!(starts, 1);
        assert_eq!(
            ends,
            [LateEnded {
                frames: 200,
                span: Duration::from_millis(995),
                worst_s: -0.006,
            }]
        );
        // The next late frame begins a new episode.
        assert!(e.frame(at(20_000), -0.002));
    }
}
