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
    i.late_log.frame(now, margin_s, servo);
}

/// What a negative arrival margin says, in each late line.
const MARGIN_SIGN: &str = "negative: the frame came that long after its first sample was wanted";

/// The joiner's once-a-second report: an episode of late frames that ended, or one still
/// going a while after it was last told.
pub(super) fn journal_late(i: &mut InputState, now: Instant) {
    if let Some(e) = i.late_log.end(now) {
        tracing::info!(
            "remote input {}: late frames ({}): {} in {:.1} s, worst arrival margin {:+.1} ms ({MARGIN_SIGN})",
            i.slot,
            e.path(),
            e.frames,
            e.span.as_secs_f64(),
            e.worst_s * 1e3
        );
    } else if let Some(e) = i.late_log.still(now) {
        tracing::info!(
            "remote input {}: frames arrive late ({}): {} in {:.0} s so far, worst arrival margin {:+.1} ms ({MARGIN_SIGN})",
            i.slot,
            e.path(),
            e.frames,
            e.span.as_secs_f64(),
            e.worst_s * 1e3
        );
    }
}

/// No late frame this long ends an episode of them.
pub(super) const LATE_QUIET: Duration = Duration::from_secs(10);
/// An episode that lasts is first told this long after it began: most are a frame or two
/// and are told once, when they are over.
pub(super) const LATE_FIRST: Duration = Duration::from_secs(30);
/// An episode that never goes quiet is told again this often, so it is not one line in
/// hours.
pub(super) const LATE_STILL: Duration = Duration::from_secs(600);

/// Late frames as the journal tells them: one line when an episode is over, and for one
/// that lasts a line [`LATE_FIRST`] after it began and every [`LATE_STILL`] from then on;
/// none per frame (a loaded link sends them by the hundred) and none where a short one
/// begins (an hour of a busy rig has a dozen of a frame or two).
#[derive(Debug, Default)]
pub(super) struct LateEpisode {
    open: Option<Open>,
}

#[derive(Debug, Clone, Copy)]
struct Open {
    /// The episode's first and last late frame, its frames and least margin, s.
    from: Instant,
    last: Instant,
    frames: u64,
    worst_s: f64,
    /// When it was last told; `None` before its first line.
    told: Option<Instant>,
    /// The clock servo places the column (else the count path): the first late frame's.
    servo: bool,
}

/// An episode of late frames, once over.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct LateEnded {
    pub(super) frames: u64,
    pub(super) span: Duration,
    pub(super) worst_s: f64,
    pub(super) servo: bool,
}

impl LateEnded {
    /// Which path placed the frames, in the line's words.
    pub(super) fn path(&self) -> &'static str {
        if self.servo {
            "on the clock servo"
        } else {
            "on the count path"
        }
    }
}

impl LateEpisode {
    /// A late frame; `servo`: the servo places its column.
    pub(super) fn frame(&mut self, now: Instant, margin_s: f64, servo: bool) {
        match &mut self.open {
            Some(o) => {
                o.last = now;
                o.frames += 1;
                o.worst_s = o.worst_s.min(margin_s);
            }
            None => {
                self.open = Some(Open {
                    from: now,
                    last: now,
                    frames: 1,
                    worst_s: margin_s,
                    told: None,
                    servo,
                });
            }
        }
    }

    /// The episode, once [`LATE_QUIET`] has passed without a late frame.
    pub(super) fn end(&mut self, now: Instant) -> Option<LateEnded> {
        let o = self.open?;
        if now.duration_since(o.last) < LATE_QUIET {
            return None;
        }
        self.open = None;
        Some(o.so_far())
    }

    /// The episode so far, once it has lasted [`LATE_FIRST`] untold or [`LATE_STILL`] has
    /// passed since it was last told.
    pub(super) fn still(&mut self, now: Instant) -> Option<LateEnded> {
        let o = self.open.as_mut()?;
        let due = match o.told {
            None => now.duration_since(o.from) >= LATE_FIRST,
            Some(t) => now.duration_since(t) >= LATE_STILL,
        };
        if !due {
            return None;
        }
        o.told = Some(now);
        Some(o.so_far())
    }
}

impl Open {
    fn so_far(&self) -> LateEnded {
        LateEnded {
            frames: self.frames,
            span: self.last.duration_since(self.from),
            worst_s: self.worst_s,
            servo: self.servo,
        }
    }
}

#[cfg(test)]
mod late_episode_tests {
    use super::{LATE_FIRST, LATE_QUIET, LATE_STILL, LateEpisode};
    use std::time::{Duration, Instant};

    #[test]
    fn a_short_episode_is_one_line_when_it_is_over() {
        let t0 = Instant::now();
        let mut e = LateEpisode::default();
        e.frame(t0, -0.004, false);
        e.frame(t0 + Duration::from_millis(40), -0.009, false);
        assert_eq!(e.still(t0 + Duration::from_secs(1)), None);
        assert_eq!(e.end(t0 + Duration::from_secs(5)), None);
        let over = e.end(t0 + Duration::from_millis(40) + LATE_QUIET);
        let over = over.unwrap_or_else(|| panic!("the episode is over"));
        assert_eq!(over.frames, 2);
        assert_eq!(over.worst_s, -0.009);
        assert_eq!(over.path(), "on the count path");
        assert_eq!(e.end(t0 + Duration::from_secs(60)), None, "told once");
    }

    #[test]
    fn an_episode_that_lasts_is_told_early_and_then_seldom() {
        let t0 = Instant::now();
        let mut e = LateEpisode::default();
        let mut told = Vec::new();
        for s in 0..=(LATE_FIRST + LATE_STILL).as_secs() + 5 {
            let now = t0 + Duration::from_secs(s);
            e.frame(now, -0.002, true);
            assert_eq!(e.end(now), None);
            if let Some(l) = e.still(now) {
                told.push((s, l.frames, l.path()));
            }
        }
        let first = LATE_FIRST.as_secs();
        assert_eq!(
            told.iter().map(|t| t.0).collect::<Vec<_>>(),
            [first, first + LATE_STILL.as_secs()]
        );
        assert_eq!(told[0].1, first + 1);
        assert_eq!(told[0].2, "on the clock servo");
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
    forget_reads(i);
    i.late_run = None;
    i.ahead_run = None;
    i.ring.clear();
    i.ring_start = released;
    if !quiet {
        slip_counted(i, by, !owned);
    }
}

/// Moves k by `by` with the ring: every sample it holds stays at its remote index, those the
/// move puts before `released` dropped (never played). Counted and marked as [`slip`].
pub(super) fn slip_held(i: &mut InputState, by: i64, released: u64, quiet: bool, owned: bool) {
    if by == 0 {
        return;
    }
    if let Some(k) = &mut i.k {
        *k += by;
    }
    forget_reads(i);
    i.late_run = None;
    i.ahead_run = None;
    let start = i.ring_start as i64 + by;
    let drop = usize::try_from(released as i64 - start).unwrap_or(0);
    i.ring.drain(..drop.min(i.ring.len()));
    i.ring_start = u64::try_from(start).unwrap_or(0).max(released);
    if i.ring.is_empty() {
        i.ring_start = released;
    }
    if !quiet {
        slip_counted(i, by, !owned);
    }
}

/// k moved: no frame is late against what was read through the old map.
fn forget_reads(i: &mut InputState) {
    if let Some(t) = &mut i.track {
        t.forget_reads();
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

/// Moves k to `to` with the ring, as [`realign`], for a block `[start, end)` the count path
/// places from it: only where the ring still holds the whole block on the new map. A move
/// forward leaves the block's first sample before what the ring holds (the sample k now puts
/// there was released with the block before): the first held sample stands in for it, one
/// sample repeated, as a move back skips one. A head the ring never held (a frame that never
/// came) is no move's to fill: refused, as a ring short of the block's end. Whether k moved.
pub(super) fn realign_held(i: &mut InputState, to: i64, start: u64, end: u64) -> bool {
    let Some(k) = i.k else {
        return false;
    };
    let by = to - k;
    let Some(first) = i.ring.front().copied() else {
        return false;
    };
    let held_from = i.ring_start.saturating_add_signed(by);
    let held_to = i.ring_end().saturating_add_signed(by);
    let unheld = held_from > start && (held_from > start + 1 || i.ring_start > start);
    if by == 0 || unheld || held_to < end {
        return false;
    }
    realign(i, to);
    while i.ring_start > start {
        i.ring.push_front(first);
        i.ring_start -= 1;
    }
    true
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
    fn a_burst_of_late_frames_is_one_episode_told_at_its_end() {
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut e = LateEpisode::default();
        let mut ends = Vec::new();
        // 200 late frames 5 ms apart, then quiet, checked as the joiner's report does.
        for k in 0..200u64 {
            e.frame(at(k * 5), -0.001 * (k % 7) as f64, false);
            ends.extend(e.end(at(k * 5)));
        }
        for s in 1..=12u64 {
            ends.extend(e.end(at(995 + s * 1000)));
        }
        assert_eq!(
            ends,
            [LateEnded {
                frames: 200,
                span: Duration::from_millis(995),
                worst_s: -0.006,
                servo: false,
            }]
        );
        // The next late frame begins a new episode.
        e.frame(at(20_000), -0.002, false);
        assert_eq!(e.end(at(20_000) + LATE_QUIET).map(|x| x.frames), Some(1));
    }

    /// An episode with no quiet in it is told early once, then every ten minutes, so far.
    #[test]
    fn an_episode_that_never_goes_quiet_is_told_early_then_every_ten_minutes() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let mut e = LateEpisode::default();
        let mut told = Vec::new();
        e.frame(at(0), -0.001, false);
        for s in 1..=1300u64 {
            e.frame(at(s), -0.001 * (s % 5) as f64, false);
            assert_eq!(e.end(at(s)), None);
            told.extend(e.still(at(s)).map(|x| (s, x.frames)));
        }
        assert_eq!(told, [(30, 31), (630, 631), (1230, 1231)]);
    }
}
