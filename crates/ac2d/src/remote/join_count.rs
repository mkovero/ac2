//! The count path's ring: where each input's frames land at their k, and what the joiner
//! counts when they land late, behind or beyond it.

use std::time::{Duration, Instant};

use super::InputState;

pub(super) fn late(i: &mut InputState, now: Instant) {
    i.late += 1;
    i.pending_late = true;
    match i.late_at.back_mut() {
        Some((t, n)) if now.duration_since(*t) < Duration::from_secs(1) => *n += 1,
        _ => i.late_at.push_back((now, 1)),
    }
    i.late_run.get_or_insert(now);
}

/// A frame of the count path came after its samples were needed: late, or in `quiet` (the
/// servo places the column) only the run that a dry ring is told by.
pub(super) fn behind(i: &mut InputState, now: Instant, quiet: bool) {
    if quiet {
        i.late_run.get_or_insert(now);
    } else {
        late(i, now);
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
