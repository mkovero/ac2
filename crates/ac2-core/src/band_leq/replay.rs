//! Replay of a band meter's logged seconds into one band window as its job computed it.

use super::{Period, weighting_db};
use crate::leq::{Judgement, Latch, LogReplay, RollingLeq, Slot, judge_window, mean_square};
use crate::weighting::Weighting;

const NS: u64 = 1_000_000_000;

/// One band's second: what one window sums, so a day-long window's ring stays small.
#[derive(Debug, Clone, Copy)]
struct OneBand {
    energy: f64,
    measured: f64,
}

impl Slot for OneBand {
    const GAP: Self = Self {
        energy: 0.0,
        measured: 0.0,
    };

    #[inline]
    fn slot_energy(&self, _: usize) -> f64 {
        self.energy
    }

    #[inline]
    fn slot_measured(&self) -> f64 {
        self.measured
    }
}

/// A band window as its history needs it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BandHistoryWindow {
    /// Its band, an index into [`super::NOMINAL_HZ`].
    pub band: usize,
    /// Length, s (≥ 1).
    pub seconds: u32,
    /// Its weighting, at the band's mid-band frequency.
    pub weighting: Weighting,
    /// Limit at the mic while no second in it is a night second, dB SPL.
    pub day: Option<f64>,
    /// Limit at the mic while one is.
    pub night: Option<f64>,
    /// The two sets are apart, so judging it needs the time of day.
    pub day_night: bool,
    /// Warn margin, dB.
    pub margin_db: f64,
}

/// A row of the band log as one window reads it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LoggedBand {
    /// The second's index in the log.
    pub second: u64,
    /// The row before it is of an earlier run: the job started here.
    pub restarted: bool,
    /// How long ago that run ended is not known: no window reaches across.
    pub apart: bool,
    /// Unweighted level of the window's band, dBFS.
    pub level_dbfs: f64,
    /// Time measured within the second, s.
    pub measured: f64,
    /// §13 correction in force, dB.
    pub correction_db: f64,
    /// Local time of day the second started at, s after midnight.
    pub local_s: u32,
    /// Its period as judged; `None`: the time of day was not known.
    pub period: Option<Period>,
    /// dB SPL of 0 dBFS in force, if calibrated.
    pub sensitivity_db: Option<f64>,
}

/// A window at one second, as the job's frame carried it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BandHistoryPoint {
    /// Weighted Leq: dB SPL with the row's sensitivity, else dBFS; NaN when nothing was
    /// measured in the window.
    pub level_db: f64,
    /// The limit it was judged against (the set in force for the window then), dB SPL;
    /// `None` when it was not judged: no limit, not calibrated, or the time of day unknown.
    pub limit_db: Option<f64>,
    /// Over that limit, with the job's hysteresis.
    pub over: bool,
}

/// One band window second by second as the band meter's job computed and judged it,
/// replayed from the band log ([`LogReplay`] with the rows' runs telling a lost second from
/// a restart), so a client that was not there gets the same values.
///
/// A second without a row takes the period of its own local time, counted back from the row
/// after it: the clocks change at night, so the newest night second before a day second is
/// found without the zone's rules.
#[derive(Debug, Clone)]
pub struct BandReplay {
    window: BandHistoryWindow,
    weighting_db: f64,
    replay: LogReplay<OneBand>,
    /// Slot of the newest night second.
    last_night: Option<u64>,
    /// Index of the newest second whose period was not known.
    cant_tell: Option<u64>,
    prev: Option<u64>,
    latch: Latch,
}

impl BandReplay {
    /// `window` on an empty log, or one whose first row given is not its first (then the
    /// replay [settles](Self::settled) only once the window holds rows given alone).
    pub fn new(window: BandHistoryWindow, from_log_start: bool) -> Self {
        Self {
            weighting_db: weighting_db(window.weighting, window.band),
            replay: LogReplay::of_ring(Self::ring(window.seconds), from_log_start),
            window,
            last_night: None,
            cant_tell: None,
            prev: None,
            latch: Latch::default(),
        }
    }

    /// The headroom is not replayed: its horizon does not matter.
    fn ring(seconds: u32) -> RollingLeq<OneBand> {
        RollingLeq::of_channels([(seconds, 0)], 1)
    }

    /// The window the replay is of.
    pub fn window(&self) -> &BandHistoryWindow {
        &self.window
    }

    /// Whether its points are what the job computed ([`LogReplay::settled`]).
    pub fn settled(&self) -> bool {
        self.replay.settled()
    }

    /// Adds the log's next row; the window at its end.
    pub fn push(&mut self, r: &LoggedBand) -> BandHistoryPoint {
        if r.apart {
            self.replay = LogReplay::of_ring(Self::ring(self.window.seconds), true);
            self.last_night = None;
            self.cant_tell = None;
            self.prev = None;
        }
        if r.apart || r.restarted {
            // The states of a job end with it.
            self.latch = Latch::default();
        }
        // A level of −∞ or NaN is no energy, as in the job's refill.
        let ms = mean_square(r.level_dbfs);
        let gain = 10f64.powf(r.correction_db / 10.0);
        let measured = r.measured.clamp(0.0, 1.0);
        let s = OneBand {
            energy: if ms.is_finite() {
                ms * measured * gain
            } else {
                0.0
            },
            measured,
        };
        self.replay.push_after(r.second * NS, s, r.restarted);
        let slot = self.replay.slots() - 1;
        let missing = self
            .prev
            .map_or(0, |p| r.second.saturating_sub(p).saturating_sub(1));
        if r.period == Some(Period::Night) {
            self.last_night = Some(slot);
        } else if missing > 0 && r.period.is_some() {
            let before = (r.local_s + 86_399) % 86_400;
            let back = u64::from(Period::since_night(before));
            if back < missing {
                self.last_night = Some(slot - 1 - back);
            }
        }
        if r.period.is_none() {
            self.cant_tell = Some(r.second);
        }
        self.prev = Some(r.second);
        self.point(r)
    }

    fn point(&mut self, r: &LoggedBand) -> BandHistoryPoint {
        let w = &self.window;
        let v = self.replay.windows().value(0);
        let off = r.sensitivity_db.unwrap_or(0.0) + self.weighting_db;
        let level_db = v.leq_dbfs + off;
        let night = self
            .last_night
            .is_some_and(|n| n >= self.replay.oldest_slot());
        let unknown = w.day_night
            && self
                .cant_tell
                .is_some_and(|c| r.second + 1 - c <= u64::from(w.seconds));
        let limit_db =
            if night { w.night } else { w.day }.filter(|_| r.sensitivity_db.is_some() && !unknown);
        let over = match limit_db {
            Some(l) => self
                .latch
                .judge(
                    judge_window(&v, off, l, w.margin_db),
                    level_db,
                    l,
                    w.margin_db,
                )
                .is_some_and(|v| v.judgement == Judgement::Over),
            None => {
                self.latch = Latch::default();
                false
            }
        };
        BandHistoryPoint {
            level_db,
            limit_db,
            over,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::band_leq::{BANDS, BandLimits, BandSecond, BandState, BandWindows, Placed};

    /// 63 Hz.
    const BAND: usize = 8;
    /// Local time of day at index 0: ten minutes before the night.
    const T0: u32 = Period::NIGHT_FROM_S - 600;

    /// Local time of day of index `second`, in a log that began at `t0`.
    fn local(t0: u32, second: u64) -> u32 {
        ((u64::from(t0) + second) % 86_400) as u32
    }

    fn window(seconds: u32, day_night: bool) -> BandHistoryWindow {
        BandHistoryWindow {
            band: BAND,
            seconds,
            weighting: Weighting::A,
            day: Some(if day_night { 60.0 } else { 52.0 }),
            night: Some(52.0),
            day_night,
            margin_db: 3.0,
        }
    }

    /// A log from `t0` on: lost seconds, stops of 40 and 200 s (one of them a restart into
    /// a window that began in the other), one of 700 s, partial seconds, two minutes
    /// without a known time of day, a correction switched on, silence. Its first second is
    /// `from`: 0, or later when the meter had logged before and all of it aged out.
    fn log(t0: u32, from: u64) -> Vec<LoggedBand> {
        let mut rows = Vec::new();
        let mut second = from;
        for k in 0..2600u64 {
            let stop = match k {
                500 => 40,
                560 => 200,
                1900 => 700,
                _ => 0,
            };
            second += stop + u64::from(k > 0) + u64::from(k % 97 == 50);
            let loud = if (300..360).contains(&k) || (1200..1500).contains(&k) {
                16.0
            } else {
                0.0
            };
            rows.push(LoggedBand {
                second,
                restarted: stop > 0 || k == 0,
                apart: false,
                level_dbfs: match k % 401 {
                    400 => f64::NEG_INFINITY,
                    j => -50.0 + (j * 7 % 11) as f64 + loud,
                },
                measured: if k % 53 == 0 { 0.4 } else { 1.0 },
                correction_db: if k > 1000 { -3.0 } else { 0.0 },
                local_s: local(t0, second),
                period: (!(2200..2320).contains(&k)).then(|| Period::at(local(t0, second))),
                sensitivity_db: Some(120.0),
            });
        }
        rows
    }

    /// What the band meter's job made of `rows`: windows refilled by index when it starts,
    /// a lost second pushed as a gap in the period of its own time.
    fn job(w: &BandHistoryWindow, t0: u32, rows: &[LoggedBand]) -> Vec<BandHistoryPoint> {
        let second_of = |r: &LoggedBand| {
            let mut levels = [f64::NEG_INFINITY; BANDS];
            levels[BAND] = r.level_dbfs;
            (
                BandSecond::from_levels(&levels, r.measured).corrected(r.correction_db),
                r.period.unwrap_or(Period::Day),
            )
        };
        let mut limits = BandLimits::always([None; BANDS]);
        limits.day[BAND] = w.day;
        limits.night[BAND] = w.night;
        let period_at = |ns: u64| Period::at(local(t0, ns / NS));
        let mut bw = BandWindows::new(w.seconds, &[BAND], w.weighting, 30);
        let mut latch = Latch::default();
        let mut cant_tell = None;
        let mut out = Vec::new();
        for (i, r) in rows.iter().enumerate() {
            if r.restarted {
                let placed = Placed::new(
                    rows[..i].iter().rev().map(|r| {
                        let (s, p) = second_of(r);
                        (r.second * NS, s, p)
                    }),
                    r.second * NS,
                    w.seconds,
                );
                bw.refill(placed.seconds(period_at));
                latch = Latch::default();
            } else {
                for lost in rows[i - 1].second + 1..r.second {
                    bw.push(BandSecond::GAP, period_at(lost * NS));
                }
            }
            let (s, p) = second_of(r);
            bw.push(s, p);
            if r.period.is_none() {
                cant_tell = Some(r.second);
            }
            let mut st = [BandState {
                value: bw.windows().value(0),
                level_db: 0.0,
                limit_db: None,
                verdict: None,
                headroom: None,
            }];
            bw.judge(&limits, 120.0, w.margin_db, Period::Day, &mut st);
            let unknown =
                w.day_night && cant_tell.is_some_and(|c| r.second + 1 - c <= u64::from(w.seconds));
            let limit_db = st[0].limit_db.filter(|_| !unknown);
            let over = match limit_db {
                Some(l) => latch
                    .judge(st[0].verdict, st[0].level_db, l, w.margin_db)
                    .is_some_and(|v| v.judgement == Judgement::Over),
                None => {
                    latch = Latch::default();
                    false
                }
            };
            out.push(BandHistoryPoint {
                level_db: st[0].level_db,
                limit_db,
                over,
            });
        }
        out
    }

    fn same(a: &BandHistoryPoint, b: &BandHistoryPoint) -> bool {
        let level = (a.level_db - b.level_db).abs() < 1e-6
            || a.level_db == b.level_db
            || (a.level_db.is_nan() && b.level_db.is_nan());
        level && a.limit_db == b.limit_db && a.over == b.over
    }

    /// Replayed from the log every second reads what the job said at it: through lost
    /// seconds, restarts within and beyond the window, into and out of the night, seconds
    /// without a known time of day, a correction switched on.
    #[test]
    fn replay_matches_the_band_meter_second_by_second() {
        for t0 in [T0, Period::NIGHT_UNTIL_S - 600] {
            let cases = [
                (10, true),
                (60, false),
                (300, true),
                (600, true),
                (1800, true),
            ];
            for ((seconds, day_night), from) in
                cases.into_iter().flat_map(|c| [(c, 86_400), (c, 0)])
            {
                let rows = log(t0, from);
                let w = window(seconds, day_night);
                let want = job(&w, t0, &rows);
                let mut r = BandReplay::new(w, true);
                for (row, want) in rows.iter().zip(&want) {
                    let got = r.push(row);
                    assert!(r.settled());
                    assert!(
                        same(&got, want),
                        "{seconds} s from {t0} at {}: {got:?}, the job {want:?}",
                        row.second
                    );
                }
                // The log exercises what it is for.
                assert!(want.iter().any(|p| p.over) && want.iter().any(|p| !p.over));
                if day_night {
                    let has = |l| want.iter().any(|p| p.limit_db == l);
                    assert!(has(None) && has(Some(60.0)) && has(Some(52.0)), "{seconds}");
                }
            }
        }
    }

    /// A stopped meter's night seconds keep a window that reaches back into them on the
    /// night limit though no night second was logged.
    #[test]
    fn a_night_nobody_logged_still_judges_the_window() {
        let w = window(3600, true);
        let row = |second: u64, restarted| LoggedBand {
            second,
            restarted,
            apart: false,
            level_dbfs: -60.0,
            measured: 1.0,
            correction_db: 0.0,
            // Index 0 is 06:50:00.
            local_s: Period::NIGHT_UNTIL_S - 600 + second as u32,
            period: Some(Period::Day),
            sensitivity_db: Some(120.0),
        };
        // Logged as day (a clock then thought ahead), stopped 06:50:01 to 07:10:00.
        let mut r = BandReplay::new(w, true);
        assert_eq!(r.push(&row(0, true)).limit_db, Some(60.0));
        assert_eq!(r.push(&row(1200, true)).limit_db, Some(52.0));
        // The last night second, 06:59:59, is index 599: out of the window at 599 + 3600.
        for s in 1201..599 + 3600 {
            assert_eq!(r.push(&row(s, false)).limit_db, Some(52.0), "{s}");
        }
        assert_eq!(r.push(&row(599 + 3600, false)).limit_db, Some(60.0));
    }

    /// No window reaches across a gap of unknown length: from there on the replay is that
    /// of a log beginning there.
    #[test]
    fn an_unknown_gap_starts_the_window_over() {
        let mut rows = log(T0, 86_400);
        rows[700].apart = true;
        rows[700].restarted = true;
        let w = window(300, true);
        let mut whole = BandReplay::new(w, true);
        let mut after = BandReplay::new(w, true);
        for r in &rows[..700] {
            whole.push(r);
        }
        for r in &rows[700..] {
            let (a, b) = (whole.push(r), after.push(r));
            assert!(same(&a, &b), "{}: {a:?} {b:?}", r.second);
        }
    }

    /// Without a sensitivity the level is dBFS and nothing is judged.
    #[test]
    fn an_uncalibrated_second_is_not_judged() {
        let mut rows = log(T0, 86_400);
        rows[5].sensitivity_db = None;
        let mut r = BandReplay::new(window(60, false), true);
        let p: Vec<_> = rows[..7].iter().map(|x| r.push(x)).collect();
        assert_eq!(p[5].limit_db, None);
        assert!(!p[5].over && (p[4].level_db - p[5].level_db - 120.0).abs() < 2.0);
        assert_eq!(p[6].limit_db, Some(52.0));
    }

    /// Begun part way through a log the replay is settled, and then the job's, within one
    /// window of rows.
    #[test]
    fn begun_part_way_it_settles_within_the_window() {
        let rows = log(T0, 86_400);
        let w = window(300, true);
        let want = job(&w, T0, &rows);
        let mut r = BandReplay::new(w, false);
        let mut settled = 0;
        for (i, row) in rows.iter().enumerate().skip(700) {
            let got = r.push(row);
            if r.settled() {
                settled += 1;
                assert!((got.level_db - want[i].level_db).abs() < 1e-6, "{i}");
                assert_eq!(got.limit_db, want[i].limit_db, "{i}");
            } else {
                assert!(row.second < rows[700].second + 300);
            }
        }
        assert!(settled > 1500);
    }
}
