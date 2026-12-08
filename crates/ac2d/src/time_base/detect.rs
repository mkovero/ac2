//! Moves of the time base, told from a series of D = `CLOCK_MONOTONIC` − `CLOCK_MONOTONIC_RAW`
//! samples. No I/O: the sampler in the parent module feeds it, and the tests feed it scripts.
//!
//! D changes only when the kernel steers the system time, and it is read with no audio in
//! it, so a move of the time base is a move of D off its own line, as large as the move. The
//! line is the least-squares fit of D against raw time over the [`FIT_S`] before a sample;
//! a sample farther off it than the bound starts a disturbance, and the disturbance lasts
//! until D has held a line of its own for [`SETTLE_S`].

use std::collections::VecDeque;

use super::hour::Hour;
pub(crate) use super::hour::HourFigures;

/// D is kept this long: the settle window and the line before it, with room for gaps.
pub(crate) const RING_S: u64 = 80;
/// The line a sample is judged against is fitted over this long before it. Long enough that
/// the steering's own rate wander (seconds long) averages out of the slope, short enough that
/// a change of rate a few ppm large is followed within the window rather than read as a move.
pub(crate) const FIT_S: f64 = 16.0;
/// Fewer good samples than this in [`FIT_S`] fit no line worth judging by.
pub(crate) const MIN_FIT: usize = 8;
/// A disturbance ends only once D has held one line, within the bound, for this long after
/// the last sample that moved: a time base that is still being pulled back moves again well
/// inside a minute.
pub(crate) const SETTLE_S: f64 = 60.0;
/// The newest seconds of the settle window that must lie inside the bound of its line: a
/// line fitted over a minute hides a move begun in its last seconds in its residuals there.
pub(crate) const QUIET_S: f64 = 4.0;
/// The least bound, ns. A clean D, sampled once a second on a host whose time is steered by
/// a ppm or two every few seconds, lands off the line of its 16 s before by the steering it
/// got since. Measured on a steered host over 14 minutes: 0.26 µs as a rule, 3.8 µs at the
/// 99th percentile, 6.2 µs at worst, up to twenty times the window's robust scatter (whose
/// median is 0.2 µs), so the scatter alone would trip on ordinary steering. Above the worst
/// of that by half again, the bound still leaves the moves that matter, 50 µs and more, five
/// times over.
pub(crate) const FLOOR_NS: f64 = 10_000.0;
/// The bound is this many robust standard deviations of the line's residuals.
pub(crate) const SCATTER_K: f64 = 4.0;
/// The rate's slow change is the spread of this many one-minute fits.
pub(crate) const RATE_MINUTES: usize = 10;
const MINUTE_NS: u64 = 60_000_000_000;
const HOUR_NS: u64 = 3_600_000_000_000;

/// One sample: raw time (midpoint of the raw reads), ns, and D, ns; `None`: refused.
#[derive(Debug, Clone, Copy)]
struct Sample {
    at: u64,
    d: Option<f64>,
}

/// D against raw time: `d0` ns at `t0`, `slope` ns per s.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Line {
    t0: u64,
    d0: f64,
    slope: f64,
}

impl Line {
    pub(crate) fn at(&self, t: u64) -> f64 {
        self.d0 + self.slope * secs(self.t0, t)
    }

    /// D's rate, ppm: the time base's rate against the free-running clock.
    pub(crate) fn rate_ppm(&self) -> f64 {
        self.slope * 1e-3
    }
}

fn secs(from: u64, to: u64) -> f64 {
    (i128::from(to) - i128::from(from)) as f64 * 1e-9
}

/// Least squares over `pts`; `None` under two points or with no spread in time.
pub(crate) fn fit(pts: impl Iterator<Item = (u64, f64)> + Clone) -> Option<Line> {
    let t0 = pts.clone().next()?.0;
    let (mut n, mut sx, mut sy, mut sxx, mut sxy) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for (t, d) in pts {
        let x = secs(t0, t);
        (n, sx, sy, sxx, sxy) = (n + 1.0, sx + x, sy + d, sxx + x * x, sxy + x * d);
    }
    let den = n * sxx - sx * sx;
    if n < 2.0 || den <= 0.0 {
        return None;
    }
    let slope = (n * sxy - sx * sy) / den;
    Some(Line {
        t0,
        d0: (sy - slope * sx) / n,
        slope,
    })
}

/// The median of `v` (reordered).
fn median(v: &mut [f64]) -> f64 {
    v.sort_by(f64::total_cmp);
    let n = v.len();
    if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2.0
    }
}

/// The good samples of `ring`: raw time and D, ns.
fn good(ring: &VecDeque<Sample>) -> impl Iterator<Item = (u64, f64)> + Clone + '_ {
    ring.iter().filter_map(|s| s.d.map(|d| (s.at, d)))
}

/// What D says of the time base now.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum TimeBaseState {
    /// On its line: its rate against the free-running clock, the scatter about the line,
    /// the bound a move must pass, and how far the rate has wandered lately.
    Steady {
        rate_ppm: f64,
        scatter_ns: f64,
        bound_ns: f64,
        rate_change: Option<RateChange>,
    },
    /// Moved: `by_ns` the largest excursion, signed, from the line fitted before it began
    /// (raw time `since_ns`); Steady again in `settles_in_s` if it moves no more.
    /// `unsettled_s`: once the disturbance has outlasted a settle window, the seconds since
    /// its onset (a time base wandering for good rather than moved once).
    Unsteady {
        by_ns: f64,
        since_ns: u64,
        settles_in_s: u32,
        unsettled_s: Option<u32>,
    },
    CannotTell(CannotTell),
    NotMeasured(NotMeasured),
}

/// Why D gives no verdict yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CannotTell {
    /// `held` good samples in the line's window, `need` to fit one.
    FewSamples { held: usize, need: usize },
}

impl CannotTell {
    pub(crate) fn words(&self) -> String {
        match self {
            Self::FewSamples { held, need } => {
                format!("{held} good samples in the line's window of the {need} needed")
            }
        }
    }
}

/// Why D is not measured at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NotMeasured {
    /// The OS gives no free-running clock beside the steered one to read D from.
    NoFreeRunningClock,
}

impl NotMeasured {
    pub(crate) fn words(&self) -> &'static str {
        match self {
            Self::NoFreeRunningClock => "the OS gives no free-running clock beside the steered one",
        }
    }
}

/// The spread (most less least) of the one-minute rates over the last `minutes` of them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct RateChange {
    pub(crate) ppm: f64,
    pub(crate) minutes: usize,
}

/// One disturbance: raw time of its first sample beyond the bound, its largest excursion
/// (signed, ns), and seconds from the first to the largest.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Disturbance {
    pub(crate) at: u64,
    pub(crate) by_ns: f64,
    pub(crate) over_s: f64,
}

/// What the journal is told.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Told {
    /// The first sample after the onset that did not move: the move so far.
    Moved(Disturbance),
    /// Back on a line of its own: seconds from the onset, and the largest excursion.
    Settled { after_s: f64, by_ns: f64 },
    /// Still moving a settle window after the onset or the last such word: seconds from
    /// the onset, the size of the move, and the newest minute's largest distance from a
    /// line of its own.
    Unsettled {
        after_s: f64,
        by_ns: f64,
        within_ns: f64,
    },
}

impl Told {
    /// Into the journal; `in_hour` disturbances begun in the last hour, this one with them.
    pub(crate) fn log(&self, in_hour: usize) {
        let us = |ns: f64| (ns / 1e3).round() + 0.0;
        match self {
            Self::Moved(d) => tracing::info!(
                "time base moved {:+.0} µs against the free-running clock over {:.1} s",
                us(d.by_ns),
                d.over_s
            ),
            Self::Settled { after_s, by_ns } => tracing::info!(
                "time base settled after {after_s:.0} s (largest {:+.0} µs; {in_hour} move(s) begun in the last hour)",
                us(*by_ns)
            ),
            Self::Unsettled {
                after_s,
                by_ns,
                within_ns,
            } => tracing::info!(
                "time base still unsettled after {after_s:.0} s (largest {:+.0} µs from its line before the move; over the last minute up to {:.0} µs off a line of its own)",
                us(*by_ns),
                us(*within_ns)
            ),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Open {
    /// The line before the onset and its bound.
    line: Line,
    bound: f64,
    first: u64,
    last_move: u64,
    /// The residual of the last sample that moved: where the move left it.
    moved_to: f64,
    by: f64,
    by_at: u64,
    told: bool,
    /// Raw time of the newest word on it: the onset, or the newest still unsettled.
    told_at: u64,
}

/// The detector: D's samples in, the time base's state out.
#[derive(Debug)]
pub(crate) struct Detector {
    hour: Hour,
    ring: VecDeque<Sample>,
    open: Option<Open>,
    /// The line of the [`FIT_S`] before the newest sample, with its scatter, or why none.
    steady: Result<(Line, f64), CannotTell>,
    newest: Option<u64>,
    minutes: VecDeque<f64>,
    minute_from: Option<u64>,
    history: VecDeque<Disturbance>,
    scratch: Vec<f64>,
}

impl Default for Detector {
    fn default() -> Self {
        Self::new()
    }
}

impl Detector {
    pub(crate) fn new() -> Self {
        // One sample a second, with room for a sampler running a little fast.
        let cap = 2 * RING_S as usize;
        Self {
            hour: Hour::default(),
            ring: VecDeque::with_capacity(cap),
            open: None,
            steady: Err(CannotTell::FewSamples {
                held: 0,
                need: MIN_FIT,
            }),
            newest: None,
            minutes: VecDeque::with_capacity(RATE_MINUTES + 1),
            minute_from: None,
            // A disturbance lasts at least `SETTLE_S`, so an hour holds at most sixty.
            history: VecDeque::with_capacity(64),
            scratch: Vec::with_capacity(cap),
        }
    }

    /// A sample at raw time `at`, ns: D in ns, or `None` when the read was refused (a gap).
    pub(crate) fn push(&mut self, at: u64, d: Option<f64>) -> Option<Told> {
        while self
            .ring
            .front()
            .is_some_and(|s| at.saturating_sub(s.at) > RING_S * 1_000_000_000)
        {
            self.ring.pop_front();
        }
        while self
            .history
            .front()
            .is_some_and(|h| at.saturating_sub(h.at) > HOUR_NS)
            && self.history.len() > 1
        {
            self.history.pop_front();
        }
        self.newest = Some(at);
        let Some(d) = d else {
            self.hour.refused(at);
            self.ring.push_back(Sample { at, d: None });
            return None;
        };
        self.steady = self.fit_before(at);
        let told = match self.open {
            None => {
                if let Ok((line, scatter)) = self.steady {
                    let bound = (SCATTER_K * scatter).max(FLOOR_NS);
                    let r = d - line.at(at);
                    // A sample that opens a disturbance is the move, not the line's miss.
                    self.hour.read(at, (r.abs() <= bound).then_some(r.abs()));
                    if r.abs() > bound {
                        self.open = Some(Open {
                            line,
                            bound,
                            first: at,
                            last_move: at,
                            moved_to: r,
                            by: r,
                            by_at: at,
                            told: false,
                            told_at: at,
                        });
                        self.history.push_back(Disturbance {
                            at,
                            by_ns: r,
                            over_s: 0.0,
                        });
                        // A minute holding a move gives no rate of the time base.
                        self.minutes.clear();
                        self.minute_from = None;
                    }
                } else {
                    self.hour.read(at, None);
                }
                None
            }
            Some(o) => {
                self.hour.read(at, None);
                self.moving(o, at, d)
            }
        };
        self.ring.push_back(Sample { at, d: Some(d) });
        if self.open.is_none() {
            self.minute(at);
        }
        told
    }

    /// A sample during a disturbance.
    fn moving(&mut self, mut o: Open, at: u64, d: f64) -> Option<Told> {
        let r = d - o.line.at(at);
        let since = good(&self.ring)
            .filter(|&(t, _)| t >= o.last_move)
            .map(|(t, d)| (t, d - o.line.at(t)));
        // Enough samples since the last move fit a line of their own: the time base keeps
        // whatever rate it is steered at. Fewer are held to where the last move left it, at
        // the old line's rate, so a slow creep back is still moving however long it lasts.
        let expected = if since.clone().count() >= MIN_FIT {
            fit(since).map_or(r, |l| l.at(at))
        } else {
            o.moved_to
        };
        let moved = (r - expected).abs() > o.bound;
        if moved {
            (o.last_move, o.moved_to) = (at, r);
        }
        // The size is read where the move is, and only over the settle window after the
        // onset: later the line before it is far behind, its rate fitted to a fraction of a
        // ppm over 16 s, and a time base steered at a new rate runs off it too, neither of
        // which is the move. The size is that of the move up to then however long it lasts.
        if secs(o.first, at) <= SETTLE_S + 1e-6
            && (moved || secs(o.last_move, at) <= QUIET_S + 1e-6)
            && r.abs() > o.by.abs()
        {
            (o.by, o.by_at) = (r, at);
        }
        let mut told = None;
        if !moved && !o.told {
            o.told = true;
            told = Some(Told::Moved(self.record(&o)));
        }
        if secs(o.last_move, at) >= SETTLE_S - 1e-6 {
            if self.settled(&o, at, d) {
                *self.history.back_mut().expect("opened with one") = self.record(&o);
                self.open = None;
                return Some(Told::Settled {
                    after_s: secs(o.first, at),
                    by_ns: o.by,
                });
            }
            // The newest seconds left the window's own line: still moving. What follows is
            // read against the line of what is there now.
            if let Some(l) = fit(self.settle_window(&o, at, d)) {
                o.line = l;
            }
            (o.last_move, o.moved_to) = (at, d - o.line.at(at));
        }
        if told.is_none() && secs(o.told_at, at) >= SETTLE_S - 1e-6 {
            o.told_at = at;
            // The last minute, whatever moved in it, read against a line of its own; that
            // line is the one read against from here. A time base steered at a new rate
            // runs off the line before the onset a little more each second, and the few
            // samples after each move are held at that line's rate: past a ppm or so they
            // leave it within those few samples, every move is followed by another, and the
            // settle window never begins unless the line takes the new rate.
            let window = good(&self.ring)
                .chain([(at, d)])
                .filter(|&(t, _)| secs(t, at) <= SETTLE_S);
            let mut within = 0.0;
            if let Some(l) = fit(window.clone()) {
                within = window.map(|(t, d)| (d - l.at(t)).abs()).fold(0.0, f64::max);
                o.line = l;
                o.moved_to = d - l.at(at);
            }
            told = Some(Told::Unsettled {
                after_s: secs(o.first, at),
                by_ns: o.by,
                within_ns: within,
            });
        }
        *self.history.back_mut().expect("opened with one") = self.record(&o);
        self.open = Some(o);
        told
    }

    fn record(&self, o: &Open) -> Disturbance {
        Disturbance {
            at: o.first,
            by_ns: o.by,
            over_s: secs(o.first, o.by_at),
        }
    }

    /// The samples of the [`SETTLE_S`] ending with `(at, d)` after the last move.
    fn settle_window(
        &self,
        o: &Open,
        at: u64,
        d: f64,
    ) -> impl Iterator<Item = (u64, f64)> + Clone + '_ {
        let last = o.last_move;
        good(&self.ring)
            .chain([(at, d)])
            .filter(move |&(t, _)| t > last && secs(t, at) <= SETTLE_S)
    }

    /// The line of the [`SETTLE_S`] ending with `(at, d)`, all after the last move, has its
    /// newest [`QUIET_S`] inside the bound.
    fn settled(&self, o: &Open, at: u64, d: f64) -> bool {
        let window = self.settle_window(o, at, d);
        let Some(line) = fit(window.clone()) else {
            return false;
        };
        window
            .filter(|&(t, _)| secs(t, at) < QUIET_S)
            .all(|(t, d)| (d - line.at(t)).abs() <= o.bound)
    }

    /// The line over the [`FIT_S`] before `at` and the robust scatter of its residuals.
    fn fit_before(&mut self, at: u64) -> Result<(Line, f64), CannotTell> {
        let win = good(&self.ring).filter(move |&(t, _)| t < at && secs(t, at) <= FIT_S + 1e-6);
        let held = win.clone().count();
        let need = MIN_FIT;
        let line = (held >= need)
            .then(|| fit(win.clone()))
            .flatten()
            .ok_or(CannotTell::FewSamples { held, need })?;
        self.scratch.clear();
        self.scratch.extend(win.map(|(t, d)| d - line.at(t)));
        let m = median(&mut self.scratch);
        self.scratch.iter_mut().for_each(|r| *r = (*r - m).abs());
        // The median absolute deviation, scaled to a normal standard deviation.
        let scatter = 1.4826 * median(&mut self.scratch);
        Ok((line, scatter))
    }

    /// A one-minute fit's rate kept each full minute of steady samples.
    fn minute(&mut self, at: u64) {
        let from = *self.minute_from.get_or_insert(at);
        if at.saturating_sub(from) < MINUTE_NS {
            return;
        }
        let w = good(&self.ring).filter(|&(t, _)| t >= from && t <= at);
        let rate = (w.clone().count() >= MIN_FIT)
            .then(|| fit(w))
            .flatten()
            .map(|l| l.rate_ppm());
        if let Some(rate) = rate {
            self.minutes.push_back(rate);
            if self.minutes.len() > RATE_MINUTES {
                self.minutes.pop_front();
            }
        }
        self.minute_from = Some(at);
    }

    /// The state after the newest sample.
    pub(crate) fn state(&self) -> TimeBaseState {
        if let Some(o) = &self.open {
            let held = self.newest.map_or(0.0, |n| secs(o.last_move, n));
            return TimeBaseState::Unsteady {
                by_ns: o.by,
                since_ns: o.first,
                settles_in_s: (SETTLE_S - held).ceil().max(0.0) as u32,
                unsettled_s: self
                    .newest
                    .map(|n| secs(o.first, n))
                    .filter(|&s| s > SETTLE_S)
                    .map(|s| s as u32),
            };
        }
        match self.steady {
            Ok((line, scatter)) => TimeBaseState::Steady {
                rate_ppm: line.rate_ppm(),
                scatter_ns: scatter,
                bound_ns: (SCATTER_K * scatter).max(FLOOR_NS),
                rate_change: self.rate_change(),
            },
            Err(why) => TimeBaseState::CannotTell(why),
        }
    }

    fn rate_change(&self) -> Option<RateChange> {
        (self.minutes.len() >= 2).then(|| {
            let (lo, hi) = self
                .minutes
                .iter()
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), &r| {
                    (lo.min(r), hi.max(r))
                });
            RateChange {
                ppm: hi - lo,
                minutes: self.minutes.len(),
            }
        })
    }

    /// Disturbances begun in the hour before the newest sample, and the newest of them.
    pub(crate) fn last_hour(&self) -> (usize, Option<Disturbance>) {
        let now = self.newest.unwrap_or(0);
        let n = self
            .history
            .iter()
            .filter(|h| now.saturating_sub(h.at) <= HOUR_NS)
            .count();
        (n, self.history.back().copied())
    }

    /// The largest excursion (signed, ns) of the disturbances begun in the hour before the
    /// newest sample.
    pub(crate) fn largest_in_hour(&self) -> Option<f64> {
        let now = self.newest.unwrap_or(0);
        self.history
            .iter()
            .filter(|h| now.saturating_sub(h.at) <= HOUR_NS)
            .map(|h| h.by_ns)
            .max_by(|a, b| a.abs().total_cmp(&b.abs()))
    }

    /// The figures of the hour begun at its first sample, once that hour is over at `at`;
    /// the next hour then begins.
    pub(crate) fn take_hour(&mut self, at: u64) -> Option<HourFigures> {
        self.hour.take(at)
    }

    /// The line D is read against: the one before the open disturbance, else the newest.
    pub(crate) fn reference(&self) -> Option<Line> {
        self.open
            .map(|o| o.line)
            .or_else(|| self.steady.ok().map(|(l, _)| l))
    }

    /// The good samples held: raw time and D, ns.
    pub(crate) fn samples(&self) -> impl Iterator<Item = (u64, f64)> + '_ {
        good(&self.ring)
    }
}

#[cfg(test)]
#[path = "detect_tests.rs"]
mod tests;
