//! Events: a series off its own recent trend, and the rows written around one.

use std::fmt::Write as _;

use super::rows::{self, At, Us};
use super::{
    AFTER_S, BEFORE_S, EVENT_NS, Frozen, Line, MAX_EVENTS_PER_HOUR, Out, RING_S, Row, Sec, Series,
    Shadow, TREND_MIN_S, TREND_S, WINDOW_GAP_S, Window, stats,
};

/// Each series' distance from its trend, ns, in [`Series::ALL`] order; NaN where it was
/// not judged.
type Off = [f64; 3];

/// The three distances as ` floor a stamp b fit c`, µs.
fn offs(out: &mut String, by: &Off) {
    for s in Series::ALL {
        let _ = write!(out, " {} {}", s.name(), Us(by[s as usize]));
    }
}

impl<O: Out> Shadow<O> {
    /// The `k`-th newest second in the ring before the one being judged (0: the newest).
    fn ring_back(&self, k: usize) -> &Sec {
        &self.ring[(self.ring_head + RING_S - 1 - k) % RING_S]
    }

    /// How far `sec` stands off the least-squares trend of the previous [`TREND_S`] (not
    /// before the anchor), every series; `None` unless one of them moved more than
    /// [`EVENT_NS`]. A trend, not a median: the frozen line and the host crystal part at
    /// a steady rate, which a level would read as a move.
    fn moved(&self, f: &Frozen, sec: &Sec) -> Option<Off> {
        let mut by = [f64::NAN; 3];
        let mut pts = [(0.0, 0.0); TREND_S];
        for s in Series::ALL {
            let v = s.of(sec, f);
            if !v.is_finite() {
                continue;
            }
            let mut n = 0;
            for back in 0..TREND_S.min(self.ring_n) {
                let p = self.ring_back(back);
                if p.seq < self.anchor {
                    break;
                }
                let y = s.of(p, f);
                if y.is_finite() {
                    // Seconds before `sec` by frames: the stamp clock's own spacing.
                    let x = -(sec.frame.wrapping_sub(p.frame) as i64 as f64) / self.rate;
                    pts[n] = (x, y);
                    n += 1;
                }
            }
            if n < TREND_MIN_S {
                continue;
            }
            if let Some((a, _)) = stats::fit(pts[..n].iter().copied()) {
                by[s as usize] = v - a;
            }
        }
        by.iter().any(|d| d.abs() > EVENT_NS).then_some(by)
    }

    pub(super) fn events(&mut self, line: &Line, f: &Frozen, sec: &Sec) {
        if let Some(w) = &mut self.window {
            let offset = sec.seq as i64 - w.trigger as i64;
            w.left = w.left.saturating_sub(1);
            if w.left == 0 {
                self.window = None;
            }
            self.text.clear();
            rows::second(&mut self.text, line.id, offset, sec, f);
            self.emit(Row::Second);
            return;
        }
        if self.holdoff > 0 {
            self.holdoff -= 1;
            return;
        }
        let Some(by) = self.moved(f, sec) else {
            return;
        };
        self.hour_events = self.hour_events.saturating_add(1);
        for s in Series::ALL {
            if by[s as usize].abs() > EVENT_NS {
                let n = &mut self.series_events[s as usize];
                *n = n.saturating_add(1);
            }
        }
        // The next trend starts here, so a step is not judged again against a line drawn
        // half before and half after it.
        self.anchor = sec.seq;
        let gap = WINDOW_GAP_S.saturating_mul(self.sec_frames);
        let spaced = self
            .window_at
            .is_none_or(|t| self.elapsed.saturating_sub(t) >= gap);
        if self.cap_shown >= MAX_EVENTS_PER_HOUR || !spaced {
            self.capped(line, sec, &by);
            return;
        }
        self.cap_shown += 1;
        self.hour_shown = self.hour_shown.saturating_add(1);
        self.window_at = Some(self.elapsed);
        self.text.clear();
        let _ = write!(
            self.text,
            "wake shadow, second: event on line {} at {}: µs off the trend of the previous \
             {TREND_S} s",
            line.id,
            At(sec.at_ns),
        );
        offs(&mut self.text, &by);
        self.text.push_str(
            "; rows in µs against the line, positive = later than it; srv-cb = stamp minus wake",
        );
        self.emit(Row::Second);
        for k in (0..BEFORE_S.min(self.ring_n)).rev() {
            let p = *self.ring_back(k);
            self.text.clear();
            rows::second(
                &mut self.text,
                line.id,
                p.seq as i64 - sec.seq as i64,
                &p,
                f,
            );
            self.emit(Row::Second);
        }
        self.text.clear();
        rows::second(&mut self.text, line.id, 0, sec, f);
        self.emit(Row::Second);
        self.window = Some(Window {
            trigger: sec.seq,
            left: AFTER_S,
        });
    }

    /// Past the hour's shown windows, or within [`WINDOW_GAP_S`] of the last: one line an
    /// event, then [`AFTER_S`] seconds unjudged, so at most one such line per that many
    /// seconds.
    fn capped(&mut self, line: &Line, sec: &Sec, by: &Off) {
        self.holdoff = AFTER_S;
        if self.cap_shown >= MAX_EVENTS_PER_HOUR && !self.limit_told {
            self.limit_told = true;
            self.text.clear();
            let _ = write!(
                self.text,
                "wake shadow, second: {MAX_EVENTS_PER_HOUR} event windows this wall hour at {}, \
                 the limit; further events are one line each, at most one per {AFTER_S} s",
                At(sec.at_ns),
            );
            self.emit(Row::Second);
        }
        self.text.clear();
        let _ = write!(
            self.text,
            "wake shadow, event: at {} frame {} line {}; µs off trend",
            At(sec.at_ns),
            sec.frame,
            line.id,
        );
        offs(&mut self.text, by);
        self.emit(Row::Event);
    }
}
