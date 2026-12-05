//! The per-block path and the closing of seconds, minutes, hours and lines.

use std::fmt::Write as _;
use std::time::Instant;

use ac2_core::capture_line::{CaptureLine, CaptureLineState};

use super::rows::{self, At, Fit};
use super::{
    Acc, BREAK_GAP_S, Block, Bucket, End, Frozen, HOUR_S, HourSec, Line, MINUTE_S, Out, RING_S,
    Reason, Row, STEP_NS, Sec, Shadow, fit_of, stats,
};

const NS_PER_S: u64 = 1_000_000_000;

impl<O: Out> Shadow<O> {
    pub(super) fn new(rate: f64, fitter: Box<CaptureLine>, out: O) -> Self {
        Self {
            out,
            rate,
            nom_ns: 1e9 / rate,
            sec_frames: (rate.round() as u64).max(1),
            fitter,
            next_id: 1,
            line: None,
            expected: None,
            last_wall: None,
            acc: None,
            freeze: [(0.0, 0.0); MINUTE_S],
            freeze_n: 0,
            freeze_frame: 0,
            minute: [Sec::default(); MINUTE_S],
            minute_n: 0,
            min: Bucket::default(),
            ring: [Sec::default(); RING_S],
            ring_head: 0,
            ring_n: 0,
            anchor: u64::MAX,
            window: None,
            holdoff: 0,
            hour: vec![HourSec::default(); HOUR_S].into_boxed_slice(),
            hour_n: 0,
            hr: Bucket::default(),
            hour_events: 0,
            hour_shown: 0,
            limit_told: false,
            break_told_s: None,
            breaks_untold: 0,
            no_wake_since: None,
            no_wake_told: false,
            cost_sum_ns: 0,
            cost_max_ns: 0,
            cost_blocks: 0,
            rows_n: 0,
            rows_max_ns: 0,
            bytes: 0,
            text: String::with_capacity(2048),
            scratch: vec![0.0; HOUR_S].into_boxed_slice(),
        }
    }

    pub(super) fn block(&mut self, b: &Block) {
        let t0 = Instant::now();
        self.feed(b);
        let ns = u64::try_from(t0.elapsed().as_nanos()).unwrap_or(u64::MAX);
        self.cost_sum_ns = self.cost_sum_ns.saturating_add(ns);
        self.cost_max_ns = self.cost_max_ns.max(ns);
        self.cost_blocks += 1;
    }

    /// Writes `self.text` as a row of `kind`; times the write, which is where the shadow
    /// spends most of a pass that writes.
    pub(super) fn emit(&mut self, kind: Row) {
        self.bytes += self.text.len() as u64;
        let t0 = Instant::now();
        self.out.row(kind, &self.text);
        let ns = u64::try_from(t0.elapsed().as_nanos()).unwrap_or(u64::MAX);
        self.rows_max_ns = self.rows_max_ns.max(ns);
        self.rows_n = self.rows_n.saturating_add(1);
    }

    fn feed(&mut self, b: &Block) {
        // The flags carry what the backend knows; a sample index that runs backwards or
        // skips more than a second is a break the fitter would take as one too.
        let reason = if b.flags.breaks_continuity() {
            Some(Reason::Flag)
        } else {
            match self.expected {
                Some(e) if b.start_sample < e => Some(Reason::IndexBack),
                Some(e) if b.start_sample - e > self.sec_frames => Some(Reason::IndexGap),
                _ => None,
            }
        };
        self.expected = Some(b.start_sample.saturating_add(u64::from(b.frames)));
        if let Some(r) = reason
            && self.line.is_some()
        {
            self.discontinuity(r, b);
        }
        if b.callback_ns == 0 {
            self.no_wake(b.wall_ns);
            return;
        }
        self.no_wake_since = None;
        // The wall clock against the frames since the last block: a fan-out stall moves it
        // by a hand-off, a stepped clock by far more.
        let stepped = self.line.is_some()
            && self.last_wall.is_some_and(|(w, f)| {
                let dw = b.wall_ns.wrapping_sub(w) as i64 as f64;
                let df = b.start_sample.wrapping_sub(f) as i64 as f64 * self.nom_ns;
                (dw - df).abs() > STEP_NS
            });
        self.last_wall = Some((b.wall_ns, b.start_sample));
        let line = match self.line {
            Some(l) => l,
            None => self.open_line(b),
        };
        let wall_s = b.wall_ns / NS_PER_S;
        // Within a bucket the wall clock may read a little back (a late hand-off's wall
        // reading, then the next one's back-dated blocks): such a block stays in the
        // bucket, so buckets only move forward unless the clock stepped.
        let new_second = self.acc.is_none_or(|a| stepped || wall_s > a.wall_s);
        if new_second {
            self.close_second();
            let end = if stepped { End::Stepped } else { End::Turn };
            let minute = wall_s / 60;
            if stepped || self.min.key != Some(minute) {
                self.close_minute(end);
                self.min.key = Some(minute);
                self.min.at_ns = b.wall_ns;
            }
            let hour = wall_s / 3600;
            if stepped || self.hr.key != Some(hour) {
                self.close_hour(end);
                self.hr.key = Some(hour);
                self.hr.at_ns = b.wall_ns;
            }
        }
        let cb = self.residual(&line, b.start_sample, b.callback_ns);
        self.fitter.observe(b.start_sample, b.callback_ns as i64);
        if new_second {
            let fit = self
                .fitter
                .capture_ns(b.start_sample)
                .map_or(f64::NAN, |c| self.residual(&line, b.start_sample, c as u64));
            self.acc = Some(Acc {
                wall_s,
                at_ns: b.wall_ns,
                frame: b.start_sample,
                floor: f64::INFINITY,
                floor_x: 0.0,
                sum_x: 0.0,
                wake: 0.0,
                stamp: 0.0,
                stamp_x: 0.0,
                srv_cb: 0.0,
                fit,
                blocks: 0,
                stamped: 0,
            });
        }
        let host = b
            .capture_stamp
            .then(|| self.residual(&line, b.start_sample, b.host_ns));
        if let Some(a) = &mut self.acc {
            let x = b.start_sample.wrapping_sub(a.frame) as i64 as f64;
            if cb < a.floor {
                a.floor = cb;
                a.floor_x = x;
            }
            a.sum_x += x;
            a.wake += cb;
            a.blocks = a.blocks.saturating_add(1);
            if let Some(host) = host {
                a.stamp += host;
                a.stamp_x += x;
                a.srv_cb += b.host_ns.wrapping_sub(b.callback_ns) as i64 as f64;
                a.stamped = a.stamped.saturating_add(1);
            }
        }
        if let Some(l) = &mut self.line {
            l.stamped |= b.capture_stamp;
        }
        self.min.blocks = self.min.blocks.saturating_add(1);
    }

    fn open_line(&mut self, b: &Block) -> Line {
        let l = Line {
            id: self.next_id,
            frame: b.start_sample,
            ns: b.callback_ns,
            frozen: None,
            seq: 0,
            stamped: false,
        };
        self.next_id = self.next_id.saturating_add(1);
        self.line = Some(l);
        self.freeze_n = 0;
        l
    }

    /// A block without a wake time: skipped and counted; a whole minute of them is said
    /// once.
    fn no_wake(&mut self, wall_ns: u64) {
        self.min.no_wake = self.min.no_wake.saturating_add(1);
        let since = *self.no_wake_since.get_or_insert(wall_ns);
        if !self.no_wake_told && wall_ns.saturating_sub(since) >= 60 * NS_PER_S {
            self.no_wake_told = true;
            self.text.clear();
            self.text.push_str(
                "wake shadow: a whole minute of blocks without a wake time on this stream; \
                 they are skipped and counted in the minute rows",
            );
            self.emit(Row::Notice);
        }
    }

    /// `ns` at `frame` against the line's origin carried at the nominal rate.
    fn residual(&self, line: &Line, frame: u64, ns: u64) -> f64 {
        ns.wrapping_sub(line.ns) as i64 as f64
            - frame.wrapping_sub(line.frame) as i64 as f64 * self.nom_ns
    }

    fn discontinuity(&mut self, reason: Reason, b: &Block) {
        self.close_second();
        if let Some(w) = self.window.take()
            && let Some(l) = self.line
        {
            self.text.clear();
            let _ = write!(
                self.text,
                "wake shadow, second: window of line {} closed by a break ({reason}) at t+{}",
                l.id,
                l.seq.saturating_sub(w.trigger),
            );
            self.emit(Row::Second);
        }
        self.min.breaks = self.min.breaks.saturating_add(1);
        self.hr.breaks = self.hr.breaks.saturating_add(1);
        self.close_minute(End::Break(reason));
        if let Some(l) = self.line {
            self.break_notice(&l, reason, b);
        }
        self.fitter.reset();
        self.line = None;
        self.acc = None;
        self.last_wall = None;
        self.ring_n = 0;
        self.anchor = u64::MAX;
        self.holdoff = 0;
    }

    /// One notice per break, at most one per [`BREAK_GAP_S`] of wall time so a stream
    /// breaking every block cannot flood the journal; those between are counted in the
    /// next notice and the hourly row.
    fn break_notice(&mut self, l: &Line, reason: Reason, b: &Block) {
        let wall_s = b.wall_ns / NS_PER_S;
        if self
            .break_told_s
            .is_some_and(|t| wall_s >= t && wall_s - t < BREAK_GAP_S)
        {
            self.breaks_untold = self.breaks_untold.saturating_add(1);
            return;
        }
        self.break_told_s = Some(wall_s);
        let lived = b.start_sample.saturating_sub(l.frame) as f64 / self.rate;
        self.text.clear();
        let _ = write!(
            self.text,
            "wake shadow, break: line {} ended at {} frame {} after {} s, {}; {reason}",
            l.id,
            At(b.wall_ns),
            b.start_sample,
            rows::Secs(lived),
            if l.frozen.is_some() {
                "frozen"
            } else {
                "not frozen"
            },
        );
        if self.breaks_untold > 0 {
            let _ = write!(
                self.text,
                "; {} more since the last notice",
                self.breaks_untold
            );
            self.breaks_untold = 0;
        }
        self.emit(Row::Break);
    }

    pub(super) fn close_second(&mut self) {
        let Some(a) = self.acc.take() else {
            return;
        };
        let Some(mut line) = self.line else {
            return;
        };
        if a.blocks == 0 {
            return;
        }
        let n = f64::from(a.blocks);
        let k = f64::from(a.stamped);
        let (lag, unc, mode) = match self.fitter.state() {
            s @ CaptureLineState::Tracking(f) => (f.lag_ns, f.uncertainty_ns, fit_of(&s)),
            s => (f64::NAN, f64::NAN, fit_of(&s)),
        };
        let none = |v: f64| if a.stamped > 0 { v / k } else { f64::NAN };
        let sec = Sec {
            seq: line.seq,
            wall_s: a.wall_s,
            at_ns: a.at_ns,
            frame: a.frame,
            floor: a.floor,
            floor_x: a.floor_x,
            mean_x: a.sum_x / n,
            stamp_x: none(a.stamp_x),
            wake: a.wake / n,
            stamp: none(a.stamp),
            srv_cb: none(a.srv_cb),
            fit: a.fit,
            lag,
            unc,
            mode,
            blocks: a.blocks,
        };
        line.seq += 1;
        self.line = Some(line);
        if self.minute_n < MINUTE_S {
            self.minute[self.minute_n] = sec;
            self.minute_n += 1;
        }
        // A line's first second is cut short by where its first block fell; the freeze
        // takes whole seconds only.
        if line.frozen.is_none() && sec.seq > 0 {
            self.gather_freeze(&sec);
        }
        if let Some(l) = self.line
            && let Some(f) = l.frozen
        {
            self.events(&l, &f, &sec);
        }
        self.ring[self.ring_head] = sec;
        self.ring_head = (self.ring_head + 1) % RING_S;
        self.ring_n = (self.ring_n + 1).min(RING_S);
        if self.hour_n < HOUR_S {
            self.hour[self.hour_n] = HourSec {
                line: line.id,
                wall_s: sec.wall_s,
                frame: sec.frame,
                floor_x: sec.floor_x,
                stamp_x: sec.stamp_x,
                floor: sec.floor,
                stamp: sec.stamp,
                fit: sec.fit,
                settled: mode == Fit::Settled,
            };
            self.hour_n += 1;
        }
    }

    fn gather_freeze(&mut self, sec: &Sec) {
        if self.freeze_n == 0 {
            self.freeze_frame = sec.frame;
        }
        let x = sec.frame.wrapping_sub(self.freeze_frame) as i64 as f64 + sec.floor_x;
        self.freeze[self.freeze_n] = (x, sec.floor);
        self.freeze_n += 1;
        if self.freeze_n < MINUTE_S {
            return;
        }
        self.freeze_n = 0;
        let Some((a, b)) = stats::fit(self.freeze.iter().copied()) else {
            return;
        };
        let f = Frozen {
            frame0: self.freeze_frame,
            a,
            b,
        };
        let Some(line) = &mut self.line else {
            return;
        };
        line.frozen = Some(f);
        let line = *line;
        self.anchor = line.seq;
        self.text.clear();
        let _ = write!(
            self.text,
            "wake shadow, line {} frozen at {}: ",
            line.id,
            At(sec.at_ns)
        );
        rows::epoch(&mut self.text, &line, &f, self.nom_ns);
        if !line.stamped {
            self.text.push_str(
                "; no capture stamp of the backend's own on this stream (its stamp is the \
                 wake): stamp and srv-cb read -",
            );
        }
        self.emit(Row::Notice);
    }

    /// Ends the minute: writes its row once the line is frozen, else drops it.
    pub(super) fn close_minute(&mut self, end: End) {
        let min = std::mem::take(&mut self.min);
        let n = self.minute_n;
        self.minute_n = 0;
        let Some(line) = self.line else {
            return;
        };
        let Some(f) = line.frozen else {
            return;
        };
        if n == 0 {
            return;
        }
        self.text.clear();
        rows::minute(
            &mut self.text,
            &rows::MinuteIn {
                secs: &self.minute[..n],
                line: &line,
                frozen: &f,
                nom_ns: self.nom_ns,
                at_ns: min.at_ns,
                blocks: min.blocks,
                breaks: min.breaks,
                no_wake: min.no_wake,
                end,
            },
        );
        self.emit(Row::Minute);
    }

    pub(super) fn close_hour(&mut self, end: End) {
        let hr = std::mem::take(&mut self.hr);
        let n = self.hour_n;
        if n == 0 && hr.key.is_none() {
            return;
        }
        let settled = self.hour[..n].iter().filter(|s| s.settled).count();
        let mut spreads = [(f64::NAN, f64::NAN); 3];
        for (s, out) in spreads.iter_mut().enumerate() {
            *out = stats::hour_spread(&self.hour[..n], &mut self.scratch, |h| {
                [(h.floor_x, h.floor), (h.stamp_x, h.stamp), (0.0, h.fit)][s]
            });
        }
        self.text.clear();
        rows::hour(
            &mut self.text,
            &rows::HourIn {
                at_ns: hr.at_ns,
                seconds: n,
                spreads,
                events: self.hour_events,
                shown: self.hour_shown,
                breaks: hr.breaks,
                settled_share: settled as f64 / n.max(1) as f64,
                cost_mean_ns: self.cost_sum_ns / self.cost_blocks.max(1),
                cost_max_ns: self.cost_max_ns,
                rows: self.rows_n,
                rows_max_ns: self.rows_max_ns,
                bytes: self.bytes,
                end,
            },
        );
        self.emit(Row::Hour);
        self.hour_n = 0;
        self.hour_events = 0;
        self.hour_shown = 0;
        self.limit_told = false;
        self.cost_sum_ns = 0;
        self.cost_max_ns = 0;
        self.cost_blocks = 0;
        self.rows_n = 0;
        self.rows_max_ns = 0;
        self.bytes = 0;
    }

    /// The stream stops: the last partial second, minute and hour are written.
    pub(super) fn stop(&mut self) {
        self.close_second();
        if let Some(w) = self.window.take()
            && let Some(l) = self.line
        {
            self.text.clear();
            let _ = write!(
                self.text,
                "wake shadow, second: window of line {} closed: stream stopped at t+{}",
                l.id,
                l.seq.saturating_sub(w.trigger),
            );
            self.emit(Row::Second);
        }
        self.close_minute(End::Stop);
        if self.hr.key.is_some() {
            self.close_hour(End::Stop);
        }
    }
}
