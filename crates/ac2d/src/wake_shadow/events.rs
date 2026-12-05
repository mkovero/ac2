//! Events: a series off its own recent trend, and the rows written around one.

use std::fmt::Write as _;

use super::rows::{self, At, Us};
use super::{
    AFTER_S, BEFORE_S, EVENT_NS, Frozen, Line, MAX_EVENTS_PER_HOUR, Out, RING_S, Row, Sec, Shadow,
    TREND_MIN_S, TREND_S, Window, stats,
};

/// The series an event is judged on, in order.
const SERIES: [&str; 3] = ["floor", "stamp", "fit"];

fn series(s: &Sec, f: &Frozen, k: usize) -> f64 {
    match k {
        0 => s.floor_r(f),
        1 => s.stamp_r(f),
        _ => s.fit_r(f),
    }
}

impl<O: Out> Shadow<O> {
    /// The `k`-th newest second in the ring before the one being judged (0: the newest).
    fn ring_back(&self, k: usize) -> &Sec {
        &self.ring[(self.ring_head + RING_S - 1 - k) % RING_S]
    }

    /// How far `sec` stands off the least-squares trend of the previous [`TREND_S`] (not
    /// before the anchor) of the first series that moved more than [`EVENT_NS`]. A trend,
    /// not a median: the frozen line and the host crystal part at a steady rate, which
    /// a level would read as a move.
    fn moved(&self, f: &Frozen, sec: &Sec) -> Option<(&'static str, f64)> {
        let mut pts = [(0.0, 0.0); TREND_S];
        for (k, name) in SERIES.iter().enumerate() {
            let v = series(sec, f, k);
            if !v.is_finite() {
                continue;
            }
            let mut n = 0;
            for back in 0..TREND_S.min(self.ring_n) {
                let p = self.ring_back(back);
                if p.seq < self.anchor {
                    break;
                }
                let y = series(p, f, k);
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
                let by = v - a;
                if by.abs() > EVENT_NS {
                    return Some((name, by));
                }
            }
        }
        None
    }

    pub(super) fn events(&mut self, line: &Line, f: &Frozen, sec: &Sec) {
        if let Some(w) = &mut self.window {
            let offset = sec.seq as i64 - w.trigger as i64;
            w.left = w.left.saturating_sub(1);
            if w.left == 0 {
                self.window = None;
            }
            self.text.clear();
            rows::second(&mut self.text, offset, sec, f);
            self.emit(Row::Second);
            return;
        }
        if self.holdoff > 0 {
            self.holdoff -= 1;
            return;
        }
        let Some((name, by)) = self.moved(f, sec) else {
            return;
        };
        self.hour_events = self.hour_events.saturating_add(1);
        // The next trend starts here, so a step is not judged again against a line drawn
        // half before and half after it.
        self.anchor = sec.seq;
        if self.hour_shown >= MAX_EVENTS_PER_HOUR {
            self.capped(line, sec, name, by);
            return;
        }
        self.hour_shown += 1;
        self.text.clear();
        let _ = write!(
            self.text,
            "wake shadow, second: event on line {} at {}: {name} moved {} µs off its trend of \
             the previous {TREND_S} s; rows in µs against the line, positive = later than it; \
             srv-cb = stamp minus wake",
            line.id,
            At(sec.at_ns),
            Us(by),
        );
        self.emit(Row::Second);
        for k in (0..BEFORE_S.min(self.ring_n)).rev() {
            let p = *self.ring_back(k);
            self.text.clear();
            rows::second(&mut self.text, p.seq as i64 - sec.seq as i64, &p, f);
            self.emit(Row::Second);
        }
        self.text.clear();
        rows::second(&mut self.text, 0, sec, f);
        self.emit(Row::Second);
        self.window = Some(Window {
            trigger: sec.seq,
            left: AFTER_S,
        });
    }

    /// Past the hour's shown windows: one line an event, then [`AFTER_S`] seconds unjudged,
    /// so at most one such line per that many seconds.
    fn capped(&mut self, line: &Line, sec: &Sec, name: &str, by: f64) {
        self.holdoff = AFTER_S;
        if !self.limit_told {
            self.limit_told = true;
            self.text.clear();
            let _ = write!(
                self.text,
                "wake shadow, second: {MAX_EVENTS_PER_HOUR} event windows this hour, the \
                 limit; further events are one line each, at most one per {AFTER_S} s"
            );
            self.emit(Row::Second);
        }
        self.text.clear();
        let _ = write!(
            self.text,
            "wake shadow, event: {name} {} µs off its trend at {} frame {} line {}",
            Us(by),
            At(sec.at_ns),
            sec.frame,
            line.id,
        );
        self.emit(Row::Event);
    }
}
