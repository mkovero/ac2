//! The per-block path and the closing of seconds, minutes, hours and lines.

use std::fmt::Write as _;
use std::time::Instant;

use ac2_core::capture_line::{CaptureLine, CaptureLineState};

use super::rows::{self, At, Fit};
use super::{
    Acc, BREAK_GAP_S, Block, Bucket, CARRY_S, End, Frozen, HOUR_S, HourSec, Line, MINUTE_S, Out,
    PIECE_S, RING_S, Reason, Row, Sec, Series, Shadow, fit_of, stats,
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
            elapsed: 0,
            opened_s: None,
            now_ns: 0,
            map: None,
            step_at: None,
            steps_untold: 0,
            budget_key: 0,
            budget_n: 0,
            withheld: 0,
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
            window_at: None,
            holdoff: 0,
            hour: vec![HourSec::default(); HOUR_S + CARRY_S].into_boxed_slice(),
            hour_n: 0,
            hour_carry: 0,
            hour_lost: 0,
            hr: Bucket::default(),
            hour_events: 0,
            series_events: [0; 3],
            hour_shown: 0,
            cap_shown: 0,
            limit_told: false,
            break_told_at: None,
            breaks_untold: 0,
            no_wake_since: None,
            no_wake_told: false,
            cost_sum_ns: 0,
            cost_max_ns: 0,
            cost_blocks: 0,
            closed_hour: false,
            close_ns: 0,
            rows_n: 0,
            rows_max_ns: 0,
            bytes: 0,
            text: String::with_capacity(2048),
            scratch: vec![0.0; HOUR_S + CARRY_S].into_boxed_slice(),
        }
    }

    pub(super) fn block(&mut self, b: &Block) {
        let t0 = Instant::now();
        self.closed_hour = false;
        self.feed(b);
        let ns = u64::try_from(t0.elapsed().as_nanos()).unwrap_or(u64::MAX);
        // The hour's close is its own figure: in the per-block maximum it would hide every
        // other block of the next hour.
        if self.closed_hour {
            self.close_ns = ns;
        } else {
            self.cost_sum_ns = self.cost_sum_ns.saturating_add(ns);
            self.cost_max_ns = self.cost_max_ns.max(ns);
            self.cost_blocks += 1;
        }
    }

    /// Writes `self.text` as a row of `kind`, unless the budget holds it back; times the
    /// write, which is where the shadow spends most of a pass that writes.
    pub(super) fn emit(&mut self, kind: Row) {
        if self.withhold(kind) {
            return;
        }
        self.bytes += self.text.len() as u64;
        let t0 = Instant::now();
        self.out.row(kind, &self.text);
        let ns = u64::try_from(t0.elapsed().as_nanos()).unwrap_or(u64::MAX);
        self.rows_max_ns = self.rows_max_ns.max(ns);
        self.rows_n = self.rows_n.saturating_add(1);
    }

    fn feed(&mut self, b: &Block) {
        self.elapsed = self.elapsed.saturating_add(u64::from(b.frames));
        self.roll_budget();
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
        if let Some(r) = reason {
            if self.line.is_some() {
                self.discontinuity(r, b);
            }
            // The frame index no longer carries the wall clock as before.
            self.map = None;
        }
        if b.callback_ns == 0 {
            self.no_wake(b.wall_ns);
            return;
        }
        self.no_wake_since = None;
        self.opened_s.get_or_insert(b.wall_ns / NS_PER_S);
        let end_frame = b.start_sample.saturating_add(u64::from(b.frames));
        let (wall, stepped) = self.place(b.wall_ns, end_frame);
        self.now_ns = wall;
        let line = match self.line {
            Some(l) => l,
            None => self.open_line(b),
        };
        let wall_s = wall / NS_PER_S;
        // Buckets only move forward unless wall time and frames disagree: a block placed a
        // little back (the map's lateness moving down) stays in the bucket.
        let new_second = stepped.is_some() || self.acc.is_none_or(|a| wall_s > a.wall_s);
        if new_second {
            self.close_second();
            let end = match stepped {
                Some(by_ns) => End::Stepped {
                    by_ns,
                    untold: std::mem::take(&mut self.steps_untold),
                },
                None => End::Turn,
            };
            let minute = wall_s / 60;
            if stepped.is_some() || self.min.key.is_none_or(|k| minute > k) {
                self.close_minute(end);
                self.min.key = Some(minute);
                self.min.at_ns = wall;
            }
            let hour = wall_s / 3600;
            if stepped.is_some() || self.hr.key.is_none_or(|k| hour > k) {
                self.close_hour(end, Some(hour));
                self.hr.key = Some(hour);
                self.hr.at_ns = wall;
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
                at_ns: wall,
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
            let _ = write!(
                self.text,
                "wake shadow: a whole minute of blocks without a wake time on this stream at \
                 {}; they are skipped and counted in the minute rows",
                At(wall_ns),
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
                "wake shadow, second: window of line {} closed by a break ({reason}) at {} t+{}",
                l.id,
                At(b.wall_ns),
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
        self.ring_n = 0;
        self.anchor = u64::MAX;
        self.holdoff = 0;
    }

    /// One notice per break, at most one per [`BREAK_GAP_S`] of audio so a stream
    /// breaking every block cannot flood the journal; those between are counted in the
    /// next notice and the hourly row.
    fn break_notice(&mut self, l: &Line, reason: Reason, b: &Block) {
        let gap = BREAK_GAP_S.saturating_mul(self.sec_frames);
        if self
            .break_told_at
            .is_some_and(|t| self.elapsed.saturating_sub(t) < gap)
        {
            self.breaks_untold = self.breaks_untold.saturating_add(1);
            return;
        }
        self.break_told_at = Some(self.elapsed);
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
        if self.hour_n >= self.hour_carry + HOUR_S {
            self.hour_lost = self.hour_lost.saturating_add(1);
        } else {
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
            "wake shadow, line {} of the stream opened at {} frozen at {}: ",
            line.id,
            self.opened_s.unwrap_or(0),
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
        // The wall minute's first second: a minute cut short still files its seconds in
        // their wall places, so two hosts' rows line up second by second.
        let first_s = min
            .key
            .map_or(self.minute[0].wall_s / 60, |k| k)
            .saturating_mul(60);
        self.text.clear();
        rows::seconds(
            &mut self.text,
            &rows::SecondsIn {
                first_s,
                line: line.id,
                opened_s: self.opened_s.unwrap_or(0),
                secs: &self.minute[..n],
                frozen: &f,
                end,
            },
        );
        self.emit(Row::Seconds);
    }

    /// Ends the hour; `next` is the wall hour the block that closed it falls in.
    pub(super) fn close_hour(&mut self, end: End, next: Option<u64>) {
        let hr = std::mem::take(&mut self.hr);
        let (c, n) = (self.hour_carry, self.hour_n);
        if n == c && hr.key.is_none() {
            return;
        }
        let settled = self.hour[c..n].iter().filter(|s| s.settled).count();
        let mut figures = [stats::HourFigures::NONE; 3];
        for s in Series::ALL {
            figures[s as usize] =
                stats::hour_figures(&self.hour[..n], c, &mut self.scratch, |h| s.hour(h));
        }
        self.text.clear();
        rows::hour(
            &mut self.text,
            &rows::HourIn {
                at_ns: hr.at_ns,
                seconds: n - c,
                lost: self.hour_lost,
                figures,
                events: self.hour_events,
                series_events: self.series_events,
                shown: self.hour_shown,
                withheld: self.withheld,
                breaks: hr.breaks,
                settled_share: settled as f64 / (n - c).max(1) as f64,
                cost_mean_ns: self.cost_sum_ns / self.cost_blocks.max(1),
                cost_max_ns: self.cost_max_ns,
                close_ns: self.close_ns,
                rows: self.rows_n,
                rows_max_ns: self.rows_max_ns,
                bytes: self.bytes,
                end,
            },
        );
        self.emit(Row::Hour);
        self.closed_hour = true;
        self.carry(c, n);
        self.hour_lost = 0;
        self.hour_events = 0;
        self.series_events = [0; 3];
        self.hour_shown = 0;
        self.withheld = 0;
        // The window cap and its notice belong to the wall hour: a wall clock that keeps
        // stepping must not open a fresh allowance at every close it causes, but one that
        // stepped into another wall hour is in that hour's allowance.
        if !matches!(end, End::Stepped { .. }) || hr.key != next {
            self.cap_shown = 0;
            self.limit_told = false;
        }
        self.cost_sum_ns = 0;
        self.cost_max_ns = 0;
        self.cost_blocks = 0;
        self.rows_n = 0;
        self.rows_max_ns = 0;
        self.bytes = 0;
    }

    /// Keeps the closing hour's last seconds, those in the piece 5 minutes off the wall's
    /// 10 minutes that runs on past the close, at most [`CARRY_S`], as the first of the
    /// next hour's store: that placement then fits the piece across the hour's edge whole,
    /// and a level step on the edge, taken up by the two pieces either side of it on the
    /// wall's 10 minutes, lies mid-piece there.
    fn carry(&mut self, c: usize, n: usize) {
        let off = |h: &HourSec| (h.line, h.wall_s.wrapping_add(PIECE_S / 2) / PIECE_S);
        let keep = match self.hour[c..n].last() {
            Some(last) => {
                let key = off(last);
                self.hour[c..n]
                    .iter()
                    .rev()
                    .take(CARRY_S)
                    .take_while(|h| off(h) == key)
                    .count()
            }
            None => 0,
        };
        self.hour.copy_within(n - keep..n, 0);
        self.hour_carry = keep;
        self.hour_n = keep;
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
                "wake shadow, second: window of line {} closed: stream stopped at {} t+{}",
                l.id,
                At(self.now_ns),
                l.seq.saturating_sub(w.trigger),
            );
            self.emit(Row::Second);
        }
        self.close_minute(End::Stop);
        if self.hr.key.is_some() {
            self.close_hour(End::Stop, None);
        }
    }
}
